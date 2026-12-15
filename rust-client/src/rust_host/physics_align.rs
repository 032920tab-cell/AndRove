//! Position alignment controls attachment velocity, while the requested
//! application point determines whether the force produces torque.
use super::*;

#[derive(Clone)]
pub(super) struct Position {
    pub frame: velocity::Frame,
    pub offset: [f64; 3],
    pub rotation: [f64; 9],
    pub target: [f64; 3],
    centered: bool,
    gain: f64,
    speed: f64,
    force: f64,
    axes: Option<([f64; 3], i64)>,
}

pub(super) struct Push {
    first: ConstraintEndpoint,
    second: Option<ConstraintEndpoint>,
    p: [f64; 3],
    q: [f64; 3],
    impulse: [f64; 3],
}

impl Push {
    pub(super) fn update(&mut self, previous: &mut [f64; 3]) {
        let old = std::mem::replace(previous, self.impulse);
        self.impulse = sub3(self.impulse, old);
    }

    pub(super) fn magnitude_squared(&self) -> f64 {
        dot3(self.impulse, self.impulse)
    }

    pub(super) fn measure(&self, bodies: &[SimulatedAssembly], i: usize, h: f64, sample: &mut loads::Sample) {
        let force = scale3(self.impulse, 1./h);
        let other = self.second.as_ref().and_then(ConstraintEndpoint::body);
        sample.record(force, cross3(sub3(self.p, bodies[i].center()), force), other.is_some());
        if let Some(j) = other {
            sample.other_torque = cross3(sub3(bodies[j].center(), self.q), force);
        }
    }

    pub(super) fn apply(self, bodies: &mut [SimulatedAssembly]) {
        self.first.push(bodies, self.p, self.impulse);
        if let Some(second) = self.second {
            second.push(bodies, self.q, scale3(self.impulse, -1.));
        }
    }
}

impl Position {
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
            velocity::ReferenceKind::Position,
        )?;
        let target = if two {
            read_attachment_world_frame(ctx, att?)?.0
        } else {
            read_vec3_prop(ctx, id, "Position").unwrap_or_default()
        };
        let rigid = read_bool(ctx, id, "RigidityEnabled") == Some(true);
        let axes = if !rigid && read_enum_val(ctx, id, "ForceLimitMode") == Some(1) {
            let relative = read_enum_val(ctx, id, "ForceRelativeTo").unwrap_or(2);
            let limits = read_vec3_allow_inf(ctx, id, "MaxAxesForce")
                .unwrap_or([10000.; 3])
                .map(|v| v.max(0.));
            if limits == [0.; 3] {
                return None;
            }
            Some((limits, relative))
        } else {
            None
        };
        let force = if rigid {
            f64::INFINITY
        } else {
            read_number_allow_inf(ctx, id, "MaxForce")
                .unwrap_or(10000.)
                .max(0.)
        };
        if axes.is_none() && force == 0. {
            return None;
        }
        Some(Self {
            frame,
            target,
            offset,
            rotation,
            axes,
            force,
            centered: read_bool(ctx, id, "ApplyAtCenterOfMass") == Some(true),
            gain: if rigid {
                f64::INFINITY
            } else {
                read_number(ctx, id, "Responsiveness")
                    .unwrap_or(10.)
                    .clamp(1., 200.)
                    * 0.8
            },
            speed: if rigid {
                f64::INFINITY
            } else {
                read_number_allow_inf(ctx, id, "MaxVelocity")
                    .unwrap_or(f64::INFINITY)
                    .max(0.)
            },
        })
    }

    pub(super) fn impulse(&self, bodies: &[SimulatedAssembly], i: usize, h: f64) -> Option<Push> {
        self.project(bodies, i, h, [0.; 3], 1., None)
    }

    pub(super) fn project(
        &self,
        bodies: &[SimulatedAssembly],
        i: usize,
        h: f64,
        previous: [f64; 3],
        relaxation: f64,
        effective_mass: Option<&mut [f64; 9]>,
    ) -> Option<Push> {
        let j = self.frame.bound_body();
        if j == Some(i) {
            return None;
        }
        let first = ConstraintEndpoint::Assembly {
            asm_idx: i,
            local_pos: self.offset,
            local_rot: self.rotation,
        };
        let (start, rot, v, ..) = eval_endpoint(&first, bodies);
        let p = if self.centered {
            bodies[i].center()
        } else {
            start
        };
        let (goal, velocity, second, q) = if let Some(j) = j {
            let ep = ConstraintEndpoint::Assembly {
                asm_idx: j,
                local_pos: self.target,
                local_rot: IDENTITY_ROT,
            };
            let (goal, _, vel, ..) = eval_endpoint(&ep, bodies);
            let q = if self.centered {
                bodies[j].center()
            } else {
                goal
            };
            (goal, vel, self.frame.reaction_part().map(|_| ep), q)
        } else {
            (self.target, self.frame.support_velocity(), None, self.target)
        };
        let desired = cap(scale3(sub3(goal, start), self.gain.min(1. / h)), self.speed);
        let delta = add3(desired, sub3(velocity, v));
        let mut impulse = if self.centered {
            scale3(
                delta,
                1. / (1. / bodies[i].mass
                    + second
                        .as_ref()
                        .and_then(|e| e.body())
                        .map_or(0., |j| 1. / bodies[j].mass)),
            )
        } else {
            let unit = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
            let response = || unit.map(|axis| {
                let dv = first.point_delta(bodies, p, axis);
                if let Some(other) = &second {
                    add3(dv, other.point_delta(bodies, q, axis))
                } else {
                    dv
                }
            });
            if let Some(matrix) = effective_mass {
                // Rotations and lever arms are constant for the substep.
                // Reuse the row's otherwise unused basis for the inverse.
                if *matrix == [0.; 9] {
                    let response = response();
                    let mut inverse = [0.; 9];
                    for (row, axis) in inverse.chunks_exact_mut(3).zip(unit) {
                        row.copy_from_slice(&geometry::assembly_inertia::solve(response, axis).ok()?);
                    }
                    *matrix = inverse;
                }
                mul_mat_vec(matrix, delta)
            } else {
                geometry::assembly_inertia::solve(response(), delta).ok()?
            }
        };
        impulse = add3(previous, scale3(impulse, relaxation));
        if let Some((limits, relative)) = self.axes {
            let basis = match relative {
                0 => rot,
                1 => self.frame.basis(&bodies[i].rot),
                _ => IDENTITY_ROT,
            };
            let mut local = mul_mat_vec(&transpose_mat(&basis), impulse);
            for (v, limit) in local.iter_mut().zip(limits) {
                *v = v.clamp(-limit * h, limit * h);
            }
            impulse = mul_mat_vec(&basis, local);
        } else {
            impulse = cap(impulse, self.force * h);
        }
        Some(Push {
            first,
            second,
            p,
            q,
            impulse,
        })
    }
}

pub(super) fn cap(v: [f64; 3], max: f64) -> [f64; 3] {
    let n = len3(v);
    if n > max {
        scale3(v, max / n)
    } else {
        v
    }
}
