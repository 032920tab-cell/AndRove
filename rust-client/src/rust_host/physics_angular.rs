//! Angular impulse response in assembly coordinates. Keep a tensor only
//! for bodies that need one; unconstrained single boxes have no extra
//! matrices to allocate or maintain.
use super::*;
use geometry::assembly_inertia;

impl SimulatedAssembly {
    // Evaluate damping at the end of the step so stiff motors stay stable.
    // Solve (Id + h*damping*inverse_inertia) J = h*torque with box limits
    // on world impulse J. A saturated axis still affects the other axes.
    pub(super) fn motor_velocity(
        &self,
        torque: [f64; 3],
        damping: f64,
        limits: [f64; 3],
        h: f64,
    ) -> [f64; 3] {
        if torque == [0.; 3] {
            return self.ang_vel;
        }
        let response = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]].map(|a| self.spin(a));
        let mut impulse = [0.; 3];
        let mut delta = [0.; 3];
        let k = damping * h;
        for _ in 0..8 {
            let mut largest: f64 = 0.;
            for i in 0..3 {
                let cap = limits[i].max(0.) * h;
                if cap == 0. {
                    continue;
                }
                let residual = h * torque[i] - impulse[i] - k * delta[i];
                let correction = residual / (1. + k * response[i][i]);
                let next = (impulse[i] + correction).clamp(-cap, cap);
                let change = next - impulse[i];
                impulse[i] = next;
                delta = add3(delta, scale3(response[i], change));
                largest = largest.max(change.abs());
            }
            if largest < 1e-10 {
                break;
            }
        }
        add3(self.ang_vel, delta)
    }

    pub(super) fn ensure_inertia(&mut self, ctx: &world::WorldRef) {
        if self.inertia.is_some() || !self.members.is_empty() {
            return;
        }
        let shape = geometry::part_mass_properties::shape(ctx, &self.root_id).unwrap_or(1);
        let mut acc = assembly_inertia::Accumulator::default();
        let size = scale3(self.half_size, 2.);
        if acc
            .add(self.mass, size, shape, [0.; 3], IDENTITY_ROT)
            .is_ok()
        {
            self.inertia = acc.finish().ok().map(Box::new);
        }
    }

    pub(super) fn center(&self) -> [f64; 3] {
        self.inertia.as_ref().map_or(self.pos, |mass| {
            add3(self.pos, mul_mat_vec(&self.rot, mass.center))
        })
    }

    pub(super) fn keep_center(&mut self, old_rotation: [f64; 9]) {
        if let Some(mass) = &self.inertia {
            if mass.center != [0.; 3] && old_rotation != self.rot {
                self.pos = add3(
                    self.pos,
                    sub3(
                        mul_mat_vec(&old_rotation, mass.center),
                        mul_mat_vec(&self.rot, mass.center),
                    ),
                );
            }
        }
    }

    pub(super) fn spin(&self, impulse: [f64; 3]) -> [f64; 3] {
        let Some(mass) = &self.inertia else {
            return [0.; 3];
        };
        let local = mul_mat_vec(&transpose_mat(&self.rot), impulse);
        let dw = assembly_inertia::solve(mass.tensor, local).unwrap_or_default();
        mul_mat_vec(&self.rot, dw)
    }

    pub(super) fn momentum(&self, delta: [f64; 3]) -> [f64; 3] {
        let Some(mass) = &self.inertia else {
            return [0.; 3];
        };
        let local = mul_mat_vec(&transpose_mat(&self.rot), delta);
        mul_mat_vec(&self.rot, assembly_inertia::multiply(mass.tensor, local))
    }
}

pub(super) fn drive(
    bodies: &mut [SimulatedAssembly],
    i: usize,
    other: Option<usize>,
    target: [f64; 3],
    cap: f64,
) {
    let delta = sub3(target, bodies[i].ang_vel);
    let mut impulse = if let Some(j) = other {
        // For coupled motors the effective inverse inertia is I0^-1 + I1^-1.
        let axes = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let inverse = axes.map(|axis| add3(bodies[i].spin(axis), bodies[j].spin(axis)));
        assembly_inertia::solve(inverse, delta).unwrap_or_default()
    } else {
        bodies[i].momentum(delta)
    };
    let amount = len3(impulse);
    if amount > cap {
        impulse = scale3(impulse, cap / amount);
    }
    bodies[i].ang_vel = add3(bodies[i].ang_vel, bodies[i].spin(impulse));
    if let Some(j) = other {
        bodies[j].ang_vel = sub3(bodies[j].ang_vel, bodies[j].spin(impulse));
    }
}

impl MoverSpec {
    pub(super) fn needs_inertia(&self) -> bool {
        matches!(
            self,
            Self::Force {
                location: Some(_),
                ..
            } | Self::Torque { .. }
                | Self::AngularVelocity(_)
                | Self::BodyGyro { .. }
                | Self::BodyAngularVelocity { .. }
                | Self::AlignPosition(_)
                | Self::AlignOrientation(_)
        )
    }

    pub(super) fn rebase(&mut self, p: [f64; 3], r: [f64; 9]) {
        let position = |v: &mut [f64; 3]| *v = add3(p, mul_mat_vec(&r, *v));
        match self {
            Self::BodyGyro { target_rot, .. } => {
                *target_rot = mul_mat(target_rot, &transpose_mat(&r));
            }
            Self::LinearVelocity(d) | Self::AngularVelocity(d) => d.frame.rebase(&r),
            Self::Force {
                frame, location, ..
            } => {
                frame.rebase(&r);
                if let Some(v) = location {
                    position(v);
                }
            }
            Self::Torque { frame, .. } => frame.rebase(&r),
            Self::BodyPosition(s) => s.offset = p,
            Self::AlignPosition(d) => {
                position(&mut d.offset);
                d.rotation = mul_mat(&r, &d.rotation);
            }
            Self::AlignOrientation(d) => {
                position(&mut d.offset);
                d.rotation = mul_mat(&r, &d.rotation);
            }
            _ => {}
        }
    }
}
