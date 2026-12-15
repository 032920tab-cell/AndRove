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
        let displacement = angle(&a, &b);
        if displacement == 0. && rate == 0. {
            return;
        }
        let response = |axis| {
            let spin =
                |ep: &ConstraintEndpoint| ep.body().map_or([0.; 3], |i| bodies[i].spin(axis));
            add3(spin(&mc.ep0), spin(&mc.ep1))
        };
        let along = response(n);
        let inverse = dot3(n, along);
        // Implicit spring and damper avoid injecting energy on light assemblies.
        let drag = self.damping + h * self.stiffness;
        let drive = self.stiffness * displacement + drag * rate;
        let diagonal = 1. + h * inverse * drag;
        if !drive.is_finite() || !diagonal.is_finite() {
            return;
        }
        let mut impulse = scale3(n, h * (drive / diagonal).clamp(-self.cap, self.cap));
        if displacement < 1e-10 {
            // At alignment n follows the initial swing. An asymmetric inertia
            // can turn the final swing away from n during this very step.
            let tangent = normalize3(cross3(col1(&a), n));
            let coupling = h * drag * dot3(tangent, along);
            if coupling.abs() > 1e-12 * diagonal {
                let transverse = 1. + h * drag * dot3(tangent, response(tangent));
                let [x, y] = swing_torque(diagonal, transverse, coupling, [drive, 0.], self.cap);
                impulse = add3(scale3(n, h * x), scale3(tangent, h * y));
            }
        }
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

// Solve the implicit two-axis damper with a single circular torque limit.
// A nonnegative diagonal shift keeps torque opposite the final swing even
// when saturated. Both callers supply a positive definite response.
pub(super) fn swing_torque(a: f64, c: f64, b: f64, drive: [f64; 2], cap: f64) -> [f64; 2] {
    let magnitude = drive[0].hypot(drive[1]);
    if b == 0. && a == c {
        let scale = 1. / a.max(magnitude / cap);
        return [drive[0] * scale, drive[1] * scale];
    }
    let solve = |shift: f64| {
        let ratio = -b / (c + shift);
        let x = (drive[0] + ratio * drive[1]) / (a + shift + b * ratio);
        [x, (drive[1] - b * x) / (c + shift)]
    };
    let [x, y] = solve(0.);
    if x.hypot(y) <= cap {
        return [x, y];
    }
    let mut lo = 0.;
    let mut hi = magnitude / cap;
    for _ in 0..40 {
        let mid = (lo + hi) * 0.5;
        let [x, y] = solve(mid);
        if x.hypot(y) > cap {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    solve(hi)
}
