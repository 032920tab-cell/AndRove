//! Motorized rope behavior is separate from the unilateral maximum length.
//! An inactive or slack rope must not behave like a rod.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Winch {
    target: f64,
    speed: f64,
    force: f64,
    response: f64,
}

impl Winch {
    pub(super) fn read(ctx: &world::WorldRef, id: &str, length: f64) -> Option<Self> {
        if read_bool(ctx, id, "WinchEnabled") != Some(true) {
            return None;
        }
        let speed = read_number(ctx, id, "WinchSpeed").unwrap_or(2.);
        let force = read_number_allow_inf(ctx, id, "WinchForce").unwrap_or(10000.);
        let response = read_number(ctx, id, "WinchResponsiveness").unwrap_or(45.);
        let target = read_number(ctx, id, "WinchTarget").unwrap_or(5.);
        Self::new(length,target,speed,force,response)
    }

    pub(crate) fn new(length:f64,target:f64,speed:f64,force:f64,response:f64) -> Option<Self> {
        if speed <= 0. || force <= 0. || response <= 0. { return None; }
        let target = target.clamp(0.,length);
        Some(Self {
            target,
            speed,
            force,
            response,
        })
    }
    pub(super) fn holding_force(self, distance: f64) -> f64 {
        if self.target == distance { self.force } else { 0. }
    }

    // Only a stationary, centered load has no remaining swing or torque.
    pub(super) fn supported_body(
        self, mc: &MechanicalConstraintSpec, bodies: &[SimulatedAssembly], gravity: f64,
    ) -> Option<usize> {
        use ConstraintEndpoint::{Assembly, Static};
        let (anchor, endpoint) = match (&mc.ep0, &mc.ep1) {
            (Static { world_pos, velocity, angular, .. }, end @ Assembly { .. })
            | (end @ Assembly { .. }, Static { world_pos, velocity, angular, .. })
                if !non_zero_vec3(*velocity) && !non_zero_vec3(*angular) => (*world_pos, end),
            _ => return None,
        };
        let i = endpoint.body()?;
        let body = &bodies[i];
        if body.joint_count != 1 || body.humanoid_id.is_some() || body.grounded
            || non_zero_vec3(body.lin_vel) || non_zero_vec3(body.ang_vel)
        {
            return None;
        }
        let (point, ..) = eval_endpoint(endpoint, bodies);
        let delta = sub3(point, anchor);
        let arm = sub3(point, body.center());
        (delta[0] == 0. && delta[2] == 0. && delta[1] != 0.
            && arm[0] == 0. && arm[2] == 0.
            && self.holding_force(delta[1].abs()) >= gravity * body.mass).then_some(i)
    }

    pub(super) fn wants_wake(self, distance: f64) -> bool {
        (distance - self.target).abs() > 1e-4
    }

    pub(super) fn command(self, distance: f64, h: f64) -> (f64, f64) {
        let desired =
            ((self.target - distance) * self.response.min(1. / h)).clamp(-self.speed, self.speed);
        (desired, self.force * h)
    }

    pub(super) fn apply(
        self,
        mc: &MechanicalConstraintSpec,
        bodies: &mut [SimulatedAssembly],
        h: f64,
    ) {
        let (p0, _, v0, ..) = eval_endpoint(&mc.ep0, bodies);
        let (p1, _, v1, ..) = eval_endpoint(&mc.ep1, bodies);
        let diff = sub3(p1, p0);
        let distance = len3(diff);
        let axis = separation_axis(diff, distance, sub3(v1, v0));
        let inv = mc.ep0.response(bodies, p0, axis) + mc.ep1.response(bodies, p1, axis);
        if inv <= 0. {
            return;
        }
        // Slow down near the target without commanding a step past it.
        let (desired, cap) = self.command(distance, h);
        let current = dot3(sub3(v1, v0), axis);
        let impulse = scale3(axis, ((desired - current) / inv).clamp(-cap, cap));
        mc.ep0.push(bodies, p0, scale3(impulse, -1.));
        mc.ep1.push(bodies, p1, impulse);
    }
}
