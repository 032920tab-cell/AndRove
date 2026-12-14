//! Non-kinematic animation joints. Kinematic links stay in the rigid pose graph.
use super::*;

#[derive(Clone)]
struct Spring {
    omega: f64,
    damping: f64,
    limit: f64,
}

impl Spring {
    fn read(ctx: &world::WorldRef, id: &str, strength: &str, damping: &str, limit: &str) -> Self {
        let frequency = read_number(ctx, id, strength).unwrap_or(1.).max(0.) * 60.;
        Self {
            omega: std::f64::consts::TAU * frequency,
            damping: read_number(ctx, id, damping).unwrap_or(1.).max(0.),
            limit: read_number_allow_inf(ctx, id, limit)
                .unwrap_or(10000.)
                .max(0.),
        }
    }

    fn active(&self) -> bool {
        self.omega > 0. && self.limit > 0.
    }

    // Backward Euler for a damped oscillator in relative coordinates.
    // Strength is frequency / 60 Hz, damping is the critical damping ratio.
    fn delta(&self, error: [f64; 3], relative: [f64; 3], h: f64) -> [f64; 3] {
        let x = h * self.omega;
        let drag = x * (2. * self.damping + x);
        scale3(
            sub3(scale3(error, x * self.omega), scale3(relative, drag)),
            1. / (1. + drag),
        )
    }
}

#[derive(Clone)]
pub(super) struct Drive {
    pos: [f64; 3],
    rot: [f64; 9],
    linear: Spring,
    angular: Spring,
}

impl Drive {
    pub(super) fn enabled(ctx: &world::WorldRef, id: &str) -> bool {
        read_bool(ctx, id, "IsKinematic") != Some(true)
    }

    pub(super) fn read(ctx: &world::WorldRef, id: &str) -> Option<Self> {
        if !Self::enabled(ctx, id) {
            return None;
        }
        let linear = Spring::read(ctx, id, "LinearStrength", "LinearDamping", "MaxForce");
        let angular = Spring::read(ctx, id, "AngularStrength", "AngularDamping", "MaxTorque");
        if !linear.active() && !angular.active() {
            return None;
        }
        let (pos, rot) = read_cframe_prop(ctx, id, "Transform").unwrap_or(([0.; 3], IDENTITY_ROT));
        Some(Self {
            pos,
            rot,
            linear,
            angular,
        })
    }

    pub(super) fn wants_wake(&self, p: [f64; 3], r: [f64; 9], q: [f64; 3], s: [f64; 9]) -> bool {
        let (goal, basis) = compose_frame(p, r, self.pos, self.rot);
        (self.linear.active() && len3(sub3(goal, q)) > 1e-4)
            || (self.angular.active()
                && slider::rotation_error(&s, &basis).is_some_and(|(_, a)| a > 1e-4))
    }

    pub(super) fn apply(
        &self,
        mc: &MechanicalConstraintSpec,
        bodies: &mut [SimulatedAssembly],
        h: f64,
    ) {
        let (p, r, v, w, ..) = eval_endpoint(&mc.ep0, bodies);
        let (q, s, u, ..) = eval_endpoint(&mc.ep1, bodies);
        let (goal, basis) = compose_frame(p, r, self.pos, self.rot);
        if self.linear.active() {
            let velocity = add3(v, cross3(w, sub3(goal, p)));
            let delta = self.linear.delta(sub3(goal, q), sub3(u, velocity), h);
            let response = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]].map(|axis| {
                add3(
                    mc.ep0.point_delta(bodies, goal, axis),
                    mc.ep1.point_delta(bodies, q, axis),
                )
            });
            if let Ok(raw) = geometry::assembly_inertia::solve(response, delta) {
                let impulse = align::cap(raw, self.linear.limit * h);
                mc.ep0.push(bodies, goal, scale3(impulse, -1.));
                mc.ep1.push(bodies, q, impulse);
            }
        }
        if self.angular.active() {
            let error =
                slider::rotation_error(&s, &basis).map_or([0.; 3], |(axis, a)| scale3(axis, a));
            let a = mc.ep0.body();
            let b = mc.ep1.body();
            let spin = |i: Option<usize>| i.map_or([0.; 3], |j| bodies[j].ang_vel);
            let delta = self.angular.delta(error, sub3(spin(b), spin(a)), h);
            let cap = self.angular.limit * h;
            if let Some(j) = b {
                physics_angular::drive(bodies, j, a, add3(spin(b), delta), cap);
            } else if let Some(i) = a {
                physics_angular::drive(bodies, i, None, sub3(spin(a), delta), cap);
            }
        }
    }
}
