//! Legacy homing mover. TargetOffset is world-relative, including on
//! rotating targets. Use bounded velocity feedback and the gyro motor.
use super::*;

pub(super) fn install(ctx: &world::WorldRef) {
    for name in ["Fire", "fire", "Abort"] {
        world::register_method_closure(ctx, "RocketPropulsion", name, move |lua, ctx, id, _| {
            world::set_property(lua, ctx, id, "Active", json!(name != "Abort"))?;
            Ok(MultiValue::new())
        });
    }
}

#[derive(Clone)]
pub(super) struct Drive {
    id: String,
    pub offset: [f64; 3],
    pub rotation: [f64; 9],
    target: Option<String>,
    target_offset: [f64; 3],
    goal: [f64; 3],
    speed: f64,
    thrust: f64,
    radius: f64,
    p: f64,
    d: f64,
    turn: f64,
    damping: f64,
    torque: [f64; 3],
}

impl Drive {
    pub fn read(ctx: &world::WorldRef, id: &str) -> Option<Self> {
        if read_bool(ctx, id, "Active") != Some(true) {
            return None;
        }
        let target = read_ref(ctx, id, "Target");
        let target_offset = read_vec3_prop(ctx, id, "TargetOffset").unwrap_or_default();
        let goal = match &target {
            Some(part) => add3(read_part_frame(ctx, part)?.0, target_offset),
            None => target_offset,
        };
        let n = |key, default| read_number(ctx, id, key).unwrap_or(default).max(0.);
        let factor = n("CartoonFactor", 0.7).min(1.);
        Some(Self {
            id: id.into(),
            offset: [0.; 3],
            rotation: IDENTITY_ROT,
            target,
            target_offset,
            goal,
            speed: n("MaxSpeed", 30.),
            thrust: read_number_allow_inf(ctx, id, "MaxThrust")
                .unwrap_or(4000.)
                .max(0.),
            radius: n("TargetRadius", 4.),
            p: n("ThrustP", 5.),
            d: n("ThrustD", 0.001),
            turn: factor * n("TurnP", 3000.),
            damping: factor * n("TurnD", 500.),
            torque: read_vec3_allow_inf(ctx, id, "MaxTorque").unwrap_or([400000., 400000., 0.]),
        })
    }
}

pub(super) struct Bound {
    body: usize,
    mover: usize,
    target: Option<(usize, [f64; 3])>,
    previous: Cell<[f64; 3]>,
    reached: Cell<bool>,
}

pub(super) fn bind(bodies: &[SimulatedAssembly], lookup: &MemberLookup<'_>) -> Vec<Bound> {
    let mut list = Vec::new();
    for (body, b) in bodies.iter().enumerate() {
        for (mover, spec) in b.movers.iter().enumerate() {
            let MoverSpec::Rocket(d) = spec else { continue };
            let target = d
                .target
                .as_deref()
                .and_then(|id| lookup.get(id))
                .map(|&(i, k)| (i, bodies[i].members.get(k).map_or([0.; 3], |m| m.rel_pos)));
            let bound = Bound {
                body,
                mover,
                target,
                previous: Cell::default(),
                reached: Cell::default(),
            };
            bound.previous.set(bound.error(bodies, d));
            list.push(bound);
        }
    }
    list
}

impl Bound {
    fn drive<'a>(&self, bodies: &'a [SimulatedAssembly]) -> &'a Drive {
        let MoverSpec::Rocket(d) = &bodies[self.body].movers[self.mover] else {
            unreachable!()
        };
        d
    }
    fn error(&self, bodies: &[SimulatedAssembly], d: &Drive) -> [f64; 3] {
        let goal = self.target.map_or(d.goal, |(i, offset)| {
            let target = &bodies[i];
            add3(
                add3(target.pos, mul_mat_vec(&target.rot, offset)),
                d.target_offset,
            )
        });
        let b = &bodies[self.body];
        sub3(goal, add3(b.pos, mul_mat_vec(&b.rot, d.offset)))
    }
    pub fn apply(&self, bodies: &mut [SimulatedAssembly], h: f64) {
        let d = self.drive(bodies);
        let b = &bodies[self.body];
        let error = self.error(bodies, d);
        let desired = align::cap(scale3(error, d.p.min(1. / h)), d.speed);
        let change = sub3(desired, scale3(b.lin_vel, 1. + d.d * h));
        let velocity = add3(b.lin_vel, align::cap(change, d.thrust * h / b.mass));
        if d.turn > 0. && len3(error) > 1e-9 {
            let rot = mul_mat(&b.rot, &d.rotation);
            let forward = [-rot[2], -rot[5], -rot[8]];
            let wanted = normalize3(error);
            let axis = cross3(forward, wanted);
            let angle = len3(axis).atan2(dot3(forward, wanted));
            let axis = if len3(axis) < 1e-10 {
                [rot[1], rot[4], rot[7]]
            } else {
                normalize3(axis)
            };
            let motor = b.legacy_motor(
                &MoverSpec::BodyGyro {
                    target_rot: mul_mat(&axis_angle_matrix(axis, angle), &b.rot),
                    p: d.turn,
                    d: d.damping,
                    max_torque: d.torque,
                },
                h,
            );
            let inverse = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]].map(|axis| b.spin(axis));
            let impulse = motor.project(b, [0.; 3], 1., inverse);
            bodies[self.body].ang_vel = add3(b.ang_vel, b.spin(impulse));
        }
        bodies[self.body].lin_vel = velocity;
    }
    pub fn observe(&self, bodies: &[SimulatedAssembly]) {
        if self.reached.get() {
            return;
        }
        let d = self.drive(bodies);
        let now = self.error(bodies, d);
        let before = self.previous.replace(now);
        let delta = sub3(now, before);
        let t = (-dot3(before, delta) / dot3(delta, delta).max(1e-24)).clamp(0., 1.);
        self.reached
            .set(len3(add3(before, scale3(delta, t))) <= d.radius);
    }
    pub fn publish(
        &self,
        lua: &Lua,
        ctx: &world::WorldRef,
        bodies: &[SimulatedAssembly],
    ) -> mlua::Result<()> {
        let id = &self.drive(bodies).id;
        if self.reached.get() && ctx.borrow_mut().rocket_arrivals.insert(id.clone()) {
            signals::fire(lua, ctx, id, "ReachedTarget", MultiValue::new())?;
        }
        Ok(())
    }
}
