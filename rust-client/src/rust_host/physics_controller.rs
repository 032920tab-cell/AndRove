//! Local ControllerManager drives, resolved against the selected rigid assembly.
use super::*;
type V = [f64; 3];

pub(super) fn local(ctx: &world::WorldRef, manager: &str) -> bool {
    let w = ctx.borrow();
    w.nodes.server_owned(manager) != Some(true) || w.nodes.local_revision(manager).unwrap_or(0) != 0
}

pub(super) fn install(ctx: &world::WorldRef) {
    world::register_class_keyed_getter(ctx, "ControllerBase", "Active", |lua, ctx, id, _| {
        let Some(parent) = ctx.borrow().nodes.live_parent(id) else {
            return Ok(Some(Value::Boolean(false)));
        };
        let active = world::is_a(ctx, &parent, "ControllerManager")
            && read_ref(ctx, &parent, "ActiveController").as_deref() == Some(id)
            && Drive::read(lua, ctx, &parent)?.is_some();
        Ok(Some(Value::Boolean(active)))
    });
}

enum Mode {
    Air {
        force: f64,
        coast: bool,
        spin: bool,
        torque: f64,
    },
    Ground {
        normal: V,
        point: V,
        base: V,
        offset: f64,
        stand: f64,
        lift: f64,
        accel: f64,
        brake: f64,
        friction: f64,
    },
}
pub(super) struct Drive {
    pub(super) root: String,
    mode: Mode,
    up: V,
    facing: V,
    turn: f64,
    speed: f64,
    input: V,
    balance: f64,
    torque: f64,
}
fn bounded(v: V, max: f64) -> V {
    let length = len3(v);
    if length > max && length > 0. {
        scale3(v, max / length)
    } else {
        v
    }
}
fn plane(v: V, n: V) -> V {
    sub3(v, scale3(n, dot3(v, n)))
}

impl Drive {
    pub(super) fn read(lua: &Lua, ctx: &world::WorldRef, id: &str) -> mlua::Result<Option<Self>> {
        let Some(root) = read_ref(ctx, id, "RootPart") else {
            return Ok(None);
        };
        let Some(active) = read_ref(ctx, id, "ActiveController") else {
            return Ok(None);
        };
        let Some(scene) = joint_graph::world_root(ctx, id) else {
            return Ok(None);
        };
        if ctx.borrow().nodes.live_parent_str(&active).as_deref() != Some(id)
            || joint_graph::world_root(ctx, &root).as_ref() != Some(&scene)
            || read_bool(ctx, &root, "Anchored") != Some(false)
        {
            return Ok(None);
        }
        let prop = |key, default| read_number(ctx, &active, key).unwrap_or(default).max(0.);
        let up = normalize3(read_vec3_prop(ctx, id, "UpDirection").unwrap_or([0., 1., 0.]));
        if up == [0.; 3] {
            return Ok(None);
        }
        let mode = if world::is_a(ctx, &active, "AirController") {
            Mode::Air {
                force: prop("MoveMaxForce", 1000.),
                coast: read_bool(ctx, &active, "MaintainLinearMomentum") != Some(false),
                spin: read_bool(ctx, &active, "MaintainAngularMomentum") != Some(false),
                torque: prop("TurnMaxTorque", 10000.),
            }
        } else if world::is_a(ctx, &active, "GroundController") {
            let Some(sensor) = read_ref(ctx, id, "GroundSensor") else {
                return Ok(None);
            };
            if !world::is_a(ctx, &sensor, "ControllerPartSensor")
                || joint_graph::world_root(ctx, &sensor).as_ref() != Some(&scene)
            {
                return Ok(None);
            }
            part_sensor::update(lua, ctx, &sensor)?;
            let Some(floor) = read_ref(ctx, &sensor, "SensedPart") else {
                return Ok(None);
            };
            if floor == root || joint_graph::world_root(ctx, &floor).as_ref() != Some(&scene) {
                return Ok(None);
            }
            let Some((point, _)) = world::get_property(ctx, &sensor, "HitFrame")
                .ok()
                .and_then(|v| parse_cframe_json(&v))
            else {
                return Ok(None);
            };
            let normal = normalize3(read_vec3_prop(ctx, &sensor, "HitNormal").unwrap_or(up));
            if dot3(normal, up) <= 1e-6 {
                return Ok(None);
            }
            let base = support_motion(ctx, &floor, point, point).0;
            Mode::Ground {
                normal,
                point,
                base,
                offset: prop("GroundOffset", 1.),
                stand: prop("StandForce", 10000.),
                lift: prop("StandSpeed", 100.),
                accel: prop("AccelerationTime", 0.),
                brake: prop("DecelerationTime", 0.),
                friction: prop("Friction", 2.),
            }
        } else {
            return Ok(None);
        };
        let rigid = read_bool(ctx, &active, "BalanceRigidityEnabled") == Some(true);
        Ok(Some(Self {
            root,
            mode,
            up,
            input: bounded(
                read_vec3_prop(ctx, id, "MovingDirection").unwrap_or_default(),
                1.,
            ),
            facing: normalize3(plane(
                read_vec3_prop(ctx, id, "FacingDirection").unwrap_or_default(),
                up,
            )),
            turn: read_number(ctx, id, "BaseTurnSpeed").unwrap_or(8.).max(0.)
                * prop("TurnSpeedFactor", 1.),
            speed: read_number(ctx, id, "BaseMoveSpeed").unwrap_or(16.).max(0.)
                * prop("MoveSpeedFactor", 1.),
            balance: if rigid {
                f64::INFINITY
            } else {
                prop("BalanceSpeed", 100.)
            },
            torque: if rigid {
                f64::INFINITY
            } else {
                prop("BalanceMaxTorque", 10000.)
            },
        }))
    }

    pub(super) fn apply(&self, b: &mut SimulatedAssembly, h: f64) {
        let up = self.up;
        let desired = scale3(plane(self.input, up), self.speed);
        let (turn_limit, keep_spin) = match self.mode {
            Mode::Air {
                force,
                coast,
                spin,
                torque,
            } => {
                if !coast || desired != [0.; 3] {
                    let diff = sub3(desired, plane(b.lin_vel, up));
                    b.lin_vel = add3(b.lin_vel, bounded(diff, force * h / b.mass));
                }
                (torque, spin)
            }
            Mode::Ground {
                normal,
                point,
                base,
                offset,
                stand,
                lift,
                accel,
                brake,
                friction,
            } => {
                let relative = sub3(b.lin_vel, base);
                let vertical = dot3(sub3(b.pos, point), normal) / dot3(normal, up);
                let time = if desired == [0.; 3] { brake } else { accel };
                let limit = if time > 0. {
                    self.speed * h / time
                } else {
                    f64::INFINITY
                };
                let change = bounded(
                    sub3(desired, plane(relative, up)),
                    limit.min(friction * stand * h / b.mass),
                );
                // Predict the floor height under the next footprint, so
                // climbing a ramp does not lag a full substep behind it.
                let lateral = add3(plane(relative, up), change);
                let slope_rate = -dot3(lateral, normal) / dot3(normal, up);
                let rise = ((offset - vertical) / h + slope_rate).clamp(-lift, lift);
                let dv = (rise - dot3(relative, up)).clamp(0., stand * h / b.mass);
                b.lin_vel = add3(b.lin_vel, add3(change, scale3(up, dv)));
                (self.torque, false)
            }
        };
        let current_up = [b.rot[1], b.rot[4], b.rot[7]];
        let mut axis = cross3(current_up, up);
        let angle = len3(axis).atan2(dot3(current_up, up));
        if angle > 3. && len3(axis) < 1e-9 {
            axis = [b.rot[0], b.rot[3], b.rot[6]];
        }
        let tilt = scale3(normalize3(axis), (angle / h).min(self.balance));
        let mut impulse = bounded(
            b.momentum(sub3(tilt, plane(b.ang_vel, up))),
            self.torque * h,
        );
        if !keep_spin || self.facing != [0.; 3] {
            let look = normalize3(plane([-b.rot[2], -b.rot[5], -b.rot[8]], up));
            let yaw = dot3(up, cross3(look, self.facing)).atan2(dot3(look, self.facing));
            let rate = (yaw / h).clamp(-self.turn, self.turn);
            let change = scale3(up, rate - dot3(b.ang_vel, up));
            impulse = add3(impulse, bounded(b.momentum(change), turn_limit * h));
        }
        b.ang_vel = add3(b.ang_vel, b.spin(impulse));
    }
}

#[cfg(test)]
mod checks {
    use super::*;
    const SETUP: &str = r#"
        local v=Vector3.new
        local p=Instance.new("Part",workspace)
        p.Size=v(2,2,2)
        p.Position=v(0,3,0)
        local m=Instance.new("ControllerManager",workspace)
        m.RootPart=p
        m.FacingDirection=v(0,0,-1)
        m.MovingDirection=v(1,0,0)
        m.BaseMoveSpeed=12
        local a=Instance.new("AirController",m)
        local g=Instance.new("GroundController",m)
        local s=Instance.new("ControllerPartSensor",p)
        s.SearchDistance=5
        m.GroundSensor=s
        g.GroundOffset=3
        g.MoveSpeedFactor=.5
    "#;
    fn run(body: &str) {
        let (lua, _, _) = tests::setup_world(vec![]);
        lua.load(format!("{SETUP}\n{body}")).exec().unwrap();
    }
    #[test]
    fn manager_automatic_steps_turn_accelerate_and_release() {
        let (lua, ctx, sched) = tests::setup_world(vec![]);
        lua.load(format!("{SETUP}\n manager=m; ground=g; body=p; m.ActiveController=g; g.AccelerationTime=.5; m.FacingDirection=Vector3.xAxis; m.BaseTurnSpeed=2")).exec().unwrap();
        let step = |n| tests::pump_frames(&lua, &ctx, &sched, n, 1. / 60.);
        step(15);
        lua.load(r#"
            assert(math.abs(body.AssemblyLinearVelocity.X-3)<.01,tostring(body.AssemblyLinearVelocity))
            assert(math.abs(body.CFrame.LookVector.X-math.sin(.5))<.01,tostring(body.CFrame))
            manager.MovingDirection=Vector3.zero
            ground.DecelerationTime=.5
        "#).exec().unwrap();
        step(16);
        lua.load(
            r#"
            assert(body.AssemblyLinearVelocity.Magnitude<.01,tostring(body.AssemblyLinearVelocity))
            manager.ActiveController=nil
        "#,
        )
        .exec()
        .unwrap();
        step(10);
        lua.load("assert(not ground.Active and body.Position.Y<2,tostring(body.Position))")
            .exec()
            .unwrap();
    }
    #[test]
    fn manager_ground_conveyor_support_and_manual_sensor() {
        run(r#"
            m.ActiveController=g
            m.MovingDirection=Vector3.zero
            workspace.Baseplate.AssemblyLinearVelocity=v(5,0,0)
            s.UpdateType=Enum.SensorUpdateType.Manual
            assert(not g.Active)
            s.SensedPart=workspace.Baseplate
            s.HitFrame=CFrame.new(0,0,0)
            s.HitNormal=Vector3.yAxis
            workspace:StepPhysics(.4)
            assert(g.Active)
            assert((p.Position-v(2,3,0)).Magnitude<.01,tostring(p.Position))
            local elsewhere=Instance.new("WorldModel",workspace)
            m.Parent=elsewhere
            assert(not g.Active)
        "#)
    }
    #[test]
    fn manager_ground_and_air_switch() {
        run(r#"
            m.ActiveController=g
            workspace:StepPhysics(.5)
            assert(g.Active and not a.Active)
            assert((p.Position-v(3,3,0)).Magnitude<.01,tostring(p.Position))
            s.SearchDistance=1
            assert(not g.Active and m.ActiveController==g)
            workspace:StepPhysics(.05)
            assert(p.Position.Y<2.9,tostring(p.Position))
            m.ActiveController=a
            a.MoveMaxForce=10000
            workspace:StepPhysics(.05)
            assert(a.Active and not g.Active)
            assert(math.abs(p.AssemblyLinearVelocity.X-12)<.01,tostring(p.AssemblyLinearVelocity))
            m.ActiveController=nil
            assert(not a.Active)
        "#)
    }
    #[test]
    fn manager_air_respects_force_and_momentum() {
        run(r#"
            workspace.Gravity=0
            m.ActiveController=a
            a.MoveMaxForce=p.AssemblyMass*10
            workspace:StepPhysics(.2)
            assert(math.abs(p.AssemblyLinearVelocity.X-2)<.01,tostring(p.AssemblyLinearVelocity))
            m.MovingDirection=Vector3.zero
            workspace:StepPhysics(.2)
            assert(math.abs(p.AssemblyLinearVelocity.X-2)<.01)
            a.MaintainLinearMomentum=false
            workspace:StepPhysics(.2)
            assert(p.AssemblyLinearVelocity.Magnitude<.01)
        "#)
    }
}
