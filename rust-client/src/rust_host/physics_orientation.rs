//! Angular velocity feedback for orientation constraints. Restrict only the
//! angular degrees of freedom selected by AlignType.
use super::*;

#[derive(Clone)]
pub(super) struct Drive {
    pub frame: velocity::Frame,
    pub rotation: [f64; 9],
    pub offset: [f64; 3],
    goal: [f64; 9],
    look: Option<[f64; 3]>,
    kind: i64,
    gain: f64,
    speed: f64,
    torque: f64,
}

impl Drive {
    pub(super) fn read(
        ctx: &world::WorldRef,
        id: &str,
        offset: [f64; 3],
        rotation: [f64; 9],
        att: Option<&str>,
        in_scope: &impl Fn(&str) -> bool,
    ) -> Option<Self> {
        let two = read_enum_val(ctx, id, "Mode").unwrap_or(1) == 1;
        let frame = velocity::Frame::read(
            ctx,
            id,
            rotation,
            att,
            in_scope,
            if two { 1 } else { 2 },
            velocity::ReferenceKind::Angular,
        )?;
        let rigid = read_bool(ctx, id, "RigidityEnabled") == Some(true);
        let torque = if rigid {
            f64::INFINITY
        } else {
            read_number_allow_inf(ctx, id, "MaxTorque").unwrap_or(10000.)
        };
        if torque <= 0. {
            return None;
        }
        let mut kind = read_enum_val(ctx, id, "AlignType").unwrap_or(5);
        if kind == 5 && read_bool(ctx, id, "PrimaryAxisOnly") == Some(true) {
            kind = 2;
        }
        let look = if kind == 4 && !two {
            Some(read_vec3_prop(ctx, id, "LookAtPosition").unwrap_or_default())
        } else {
            None
        };
        let mut goal = read_cframe_prop(ctx, id, "CFrame").map_or(IDENTITY_ROT, |(_, r)| r);
        if !two && look.is_none() {
            let axis = |key: &str| {
                world::stored_property(ctx, id, key).and_then(|_| read_vec3_prop(ctx, id, key))
            };
            let x = axis("PrimaryAxis");
            let y = axis("SecondaryAxis");
            if x.is_some() || y.is_some() {
                let x = normalize3(x.unwrap_or(col0(&goal)));
                if x == [0.; 3] {
                    return None;
                }
                let mut z = cross3(x, y.unwrap_or(col1(&goal)));
                if len3(z) < 1e-9 {
                    z = cross3(
                        x,
                        if x[2].abs() < 0.9 {
                            [0., 0., 1.]
                        } else {
                            [0., 1., 0.]
                        },
                    );
                }
                let z = normalize3(z);
                let y = cross3(z, x);
                goal = [x[0], y[0], z[0], x[1], y[1], z[1], x[2], y[2], z[2]];
            }
        }
        Some(Self {
            frame,
            offset,
            rotation,
            goal,
            look,
            kind,
            torque,
            gain: if rigid {
                f64::INFINITY
            } else {
                read_number(ctx, id, "Responsiveness")
                    .unwrap_or(10.)
                    .clamp(1., 200.)
                    * 0.5
            },
            speed: if rigid {
                f64::INFINITY
            } else {
                read_number_allow_inf(ctx, id, "MaxAngularVelocity")
                    .unwrap_or(f64::INFINITY)
                    .max(0.)
            },
        })
    }

    pub(super) fn command(
        &self,
        bodies: &[SimulatedAssembly],
        i: usize,
        h: f64,
    ) -> Option<(Option<usize>, [f64; 3], f64)> {
        let body = &bodies[i];
        let bound = self.frame.bound_body();
        if bound == Some(i) {
            return None;
        }
        let other = bound.filter(|_| self.frame.reaction_part().is_some());
        let reference = bound.map_or([0.; 3], |j| bodies[j].ang_vel);
        let relative = sub3(body.ang_vel, reference);
        let from = mul_mat(&body.rot, &self.rotation);
        let goal = if self.frame.has_reference() {
            self.frame.basis(&body.rot)
        } else {
            self.goal
        };
        let rate = |angle: f64| (angle * self.gain.min(1. / h)).clamp(-self.speed, self.speed);
        let desired = if self.kind == 5 {
            slider::rotation_error(&from, &goal)
                .map_or([0.; 3], |(axis, angle)| scale3(axis, rate(angle)))
        } else {
            let x = col0(&from);
            let y = if let Some(point) = self.look {
                let vector = sub3(point, add3(body.pos, mul_mat_vec(&body.rot, self.offset)));
                if len3(vector) < 1e-9 {
                    return None;
                }
                normalize3(vector)
            } else {
                col0(&goal)
            };
            let cross = cross3(x, y);
            let sine = len3(cross);
            let axis = if sine < 1e-9 {
                col1(&from)
            } else {
                scale3(cross, 1. / sine)
            };
            let angle = sine.atan2(dot3(x, y));
            if matches!(self.kind, 1 | 3) {
                // Only the rate changing the angle between the axes is constrained.
                let speed = rate(angle - std::f64::consts::FRAC_PI_2);
                add3(relative, scale3(axis, speed - dot3(relative, axis)))
            } else {
                add3(scale3(x, dot3(relative, x)), scale3(axis, rate(angle)))
            }
        };
        Some((other, add3(reference, desired), self.torque * h))
    }
}
