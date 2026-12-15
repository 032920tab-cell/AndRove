//! Torsion springs act on the secondary axes only, without pinning the endpoints.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Spring {
    pub(super) stiffness: f64,
    pub(super) damping: f64,
    pub(super) cap: f64,
    limit: Option<f64>,
    restitution: f64,
}

pub(super) fn angle(a: &[f64; 9], b: &[f64; 9]) -> f64 {
    let (u, v) = (col1(a), col1(b));
    len3(cross3(u, v)).atan2(dot3(u, v))
}

pub(super) fn axis(a: &[f64; 9], b: &[f64; 9], relative: [f64; 3]) -> [f64; 3] {
    let u = col1(a);
    let cross = cross3(u, col1(b));
    if len3(cross) > 1e-10 {
        return normalize3(cross);
    }
    // At alignment, damp the swing but leave spin around the common axis free.
    let swing = sub3(relative, scale3(u, dot3(relative, u)));
    if len3(swing) > 1e-10 {
        normalize3(swing)
    } else {
        col0(a)
    }
}

impl Spring {
    pub(super) fn read(ctx: &world::WorldRef, id: &str) -> Self {
        let enabled = read_bool(ctx, id, "LimitsEnabled") == Some(true)
            || read_bool(ctx, id, "LimitEnabled") == Some(true);
        Self {
            stiffness: read_number(ctx, id, "Stiffness").unwrap_or(100.).max(0.),
            damping: read_number(ctx, id, "Damping").unwrap_or(0.01).max(0.),
            cap: read_number_allow_inf(ctx, id, "MaxTorque")
                .unwrap_or(f64::INFINITY)
                .max(0.),
            limit: enabled.then(|| {
                read_number(ctx, id, "MaxAngle")
                    .unwrap_or(45.)
                    .clamp(0., 180.)
                    .to_radians()
            }),
            restitution: read_number(ctx, id, "Restitution")
                .unwrap_or(0.)
                .clamp(0., 1.),
        }
    }

    pub(super) fn wants_wake(self, a: &[f64; 9], b: &[f64; 9]) -> bool {
        let displacement = angle(a, b);
        (self.cap > 0. && self.stiffness > 0. && displacement > 1e-5)
            || self.limit.is_some_and(|max| displacement > max + 1e-5)
    }

    pub(super) fn spin_load(self, a: &[f64; 9], b: &[f64; 9], relative: [f64; 3]) -> bool {
        let rate = dot3(axis(a, b, relative), relative);
        (self.cap > 0. && (self.damping > 0. || self.stiffness > 0.) && rate.abs() > 1e-6)
            || self.limit.is_some_and(|max| max < std::f64::consts::PI
                && angle(a, b) >= max - 1e-7 && rate > 1e-6)
    }

    pub(super) fn apply(
        self,
        mc: &MechanicalConstraintSpec,
        bodies: &mut [SimulatedAssembly],
        h: f64,
    ) {
        if self.cap == 0. || (self.stiffness == 0. && self.damping == 0.) {
            return;
        }
        let (_, a, _, wa, ..) = eval_endpoint(&mc.ep0, bodies);
        let (_, b, _, wb, ..) = eval_endpoint(&mc.ep1, bodies);
        let relative = sub3(wb, wa);
        let n = axis(&a, &b, relative);
        let rate = dot3(n, relative);
        let response =
            |ep: &ConstraintEndpoint| ep.body().map_or(0., |i| dot3(n, bodies[i].spin(n)));
        let inverse = response(&mc.ep0) + response(&mc.ep1);
        // Implicit spring and damper avoid injecting energy on light assemblies.
        let drag = self.damping + h * self.stiffness;
        let torque = (self.stiffness * angle(&a, &b) + drag * rate) / (1. + h * inverse * drag);
        if !torque.is_finite() {
            return;
        }
        let impulse = scale3(n, h * torque.clamp(-self.cap, self.cap));
        for (ep, sign) in [(&mc.ep0, 1.), (&mc.ep1, -1.)] {
            if let Some(i) = ep.body() {
                let body = &mut bodies[i];
                body.ang_vel = add3(body.ang_vel, body.spin(scale3(impulse, sign)));
            }
        }
    }

    pub(super) fn project(self, mc: &MechanicalConstraintSpec, bodies: &mut [SimulatedAssembly]) {
        let Some(max) = self.limit else { return };
        let (_, a, _, wa, ..) = eval_endpoint(&mc.ep0, bodies);
        let (_, b, _, wb, ..) = eval_endpoint(&mc.ep1, bodies);
        let error = angle(&a, &b) - max;
        if max == 0. {
            physics_socket::Socket::lock_swing(mc, bodies, axis(&a, &b, sub3(wb, wa)), error, col1);
        } else if max < std::f64::consts::PI && error >= -1e-7 {
            physics_socket::Socket::limit(
                mc,
                bodies,
                axis(&a, &b, sub3(wb, wa)),
                error.max(0.),
                self.restitution,
            );
        }
    }
}
