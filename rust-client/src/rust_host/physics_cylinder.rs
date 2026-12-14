//! Independent spin about the inclined attachment frame of a sliding joint.
use super::*;

type Frame = [f64; 9];
fn inclination(ctx: &world::WorldRef, id: &str) -> Frame {
    let angle = read_number(ctx, id, "InclinationAngle")
        .unwrap_or(0.)
        .to_radians();
    axis_angle_matrix([0., 0., 1.], angle)
}

pub(super) fn world_axis(
    lua: &Lua,
    ctx: &world::WorldRef,
    id: &str,
    _: &str,
) -> mlua::Result<Option<Value>> {
    let Some((_, r)) =
        read_ref(ctx, id, "Attachment0").and_then(|att| read_attachment_world_frame(ctx, &att))
    else {
        return Ok(None);
    };
    let axis = col0(&mul_mat(&r, &inclination(ctx, id)));
    world::value_from_json(lua, ctx, &json!({"$vector3":axis})).map(Some)
}

#[derive(Clone)]
pub(super) struct Spin {
    incline: Frame,
    mode: i64,
    torque: f64,
    acceleration: f64,
    speed: f64,
    target: f64,
    gain: f64,
    limits: Option<(f64, f64, f64)>,
}

impl Spin {
    pub(super) fn read(ctx: &world::WorldRef, id: &str) -> Self {
        let n = |key, d| read_number(ctx, id, key).unwrap_or(d);
        let cap = |key, d| read_number_allow_inf(ctx, id, key).unwrap_or(d).max(0.);
        let mode = read_enum_val(ctx, id, "AngularActuatorType").unwrap_or(0);
        Self {
            incline: inclination(ctx, id),
            mode,
            torque: match mode {
                1 => cap("MotorMaxTorque", 0.),
                2 => cap("ServoMaxTorque", 0.),
                _ => 0.,
            },
            acceleration: cap("MotorMaxAngularAcceleration", 500000.),
            speed: if mode == 1 {
                n("AngularVelocity", 0.)
            } else {
                cap("AngularSpeed", 0.)
            },
            target: n("TargetAngle", 0.).to_radians(),
            gain: n("AngularResponsiveness", 45.).max(0.),
            limits: read_bool(ctx, id, "AngularLimitsEnabled")
                .unwrap_or(false)
                .then(|| {
                    let a = n("LowerAngle", -45.).to_radians();
                    let b = n("UpperAngle", 45.).to_radians();
                    (
                        a.min(b),
                        a.max(b),
                        n("AngularRestitution", 0.).clamp(0., 1.),
                    )
                }),
        }
    }

    pub(super) fn angle(&self, a: &Frame, b: &Frame) -> f64 {
        hinge_angle_rad(&mul_mat(a, &self.incline), b)
    }

    pub(super) fn wake(&self, a: &Frame, b: &Frame) -> bool {
        let angle = self.angle(a, b);
        len3(sub3(col0(&mul_mat(a, &self.incline)), col0(b))) > 1e-5
            || self
                .limits
                .is_some_and(|(lo, hi, _)| angle < lo - 1e-5 || angle > hi + 1e-5)
            || (self.torque > 0.
                && self.speed != 0.
                && (self.mode == 1 || (self.target - angle).abs() > 1e-5))
    }

    pub(super) fn drive(
        &self,
        mc: &MechanicalConstraintSpec,
        bodies: &mut [SimulatedAssembly],
        h: f64,
        a: &Frame,
        b: &Frame,
        relative: [f64; 3],
    ) {
        if self.torque == 0. {
            return;
        }
        let axis = col0(&mul_mat(a, &self.incline));
        let speed = dot3(relative, axis);
        let change = if self.mode == 1 {
            let cap = self.acceleration * h;
            (self.speed - speed).clamp(-cap, cap)
        } else {
            let wanted = (self.target - self.angle(a, b)) * self.gain.min(1. / h);
            wanted.clamp(-self.speed, self.speed) - speed
        };
        let response =
            |ep: &ConstraintEndpoint| ep.body().map_or(0., |i| dot3(axis, bodies[i].spin(axis)));
        let sum = response(&mc.ep0) + response(&mc.ep1);
        if sum <= 0. {
            return;
        }
        let cap = h * self.torque;
        let impulse = scale3(axis, (change / sum).clamp(-cap, cap));
        for (ep, sign) in [(&mc.ep0, -1.), (&mc.ep1, 1.)] {
            if let Some(i) = ep.body() {
                bodies[i].ang_vel = add3(bodies[i].ang_vel, bodies[i].spin(scale3(impulse, sign)));
            }
        }
    }

    pub(super) fn project(&self, mc: &MechanicalConstraintSpec, bodies: &mut [SimulatedAssembly]) {
        use physics_socket::Socket;
        let (_, a, ..) = eval_endpoint(&mc.ep0, bodies);
        let (_, b, ..) = eval_endpoint(&mc.ep1, bodies);
        let reference = mul_mat(&a, &self.incline);
        let (x, y) = (col0(&reference), col0(&b));
        let cross = cross3(x, y);
        let len = len3(cross);
        let error = len.atan2(dot3(x, y));
        if error > 1e-10 {
            let axis = if len < 1e-10 {
                col1(&reference)
            } else {
                scale3(cross, 1. / len)
            };
            Socket::rotate(mc, bodies, axis, error, 0.);
        }
        let (_, a, _, w0, ..) = eval_endpoint(&mc.ep0, bodies);
        let (_, b, _, w1, ..) = eval_endpoint(&mc.ep1, bodies);
        let axis = col0(&mul_mat(&a, &self.incline));
        let spin = scale3(axis, dot3(sub3(w1, w0), axis));
        // Remove only transverse relative rotation; keep the common rotation.
        if let Some(i) = mc.ep1.body() {
            physics_angular::drive(bodies, i, mc.ep0.body(), add3(w0, spin), f64::INFINITY);
        } else if let Some(i) = mc.ep0.body() {
            physics_angular::drive(bodies, i, None, sub3(w1, spin), f64::INFINITY);
        }
        if let Some((lo, hi, bounce)) = self.limits {
            let angle = self.angle(&a, &b);
            let error = angle - angle.clamp(lo, hi);
            if error.abs() > 1e-10 {
                Socket::limit(mc, bodies, axis, error, bounce);
            }
        }
    }
}
