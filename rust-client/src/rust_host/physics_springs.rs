//! Simultaneous implicit spring forces. A row is a signed pair of point
//! forces; the shared body scratch also accounts for off-center torques.
use super::*;

type V = [f64; 3];
#[derive(Clone, Copy, Default)]
struct Motion {
    linear: V,
    angular: V,
}

#[derive(Default)]
struct Row {
    index: usize,
    points: [V; 2],
    axis: V,
    compliance: f64,
    cap: f64,
    force: f64,
    residual: f64,
    direction: f64,
    product: f64,
}

#[derive(Default)]
pub(super) struct System {
    rows: Vec<Row>,
    motion: Vec<Motion>,
}

impl System {
    pub(super) fn prepare(joints: &[MechanicalConstraintSpec], count: usize) -> Self {
        let active = |mc: &MechanicalConstraintSpec| {
            matches!(mc.kind,
            ConstraintKind::Spring { stiffness, damping, max_force, .. }
            if max_force > 0. && (stiffness > 0. || damping > 0.))
        };
        let mut system = Self::default();
        if joints.iter().filter(|j| active(j)).nth(1).is_none() {
            return system;
        }
        let mut counts = vec![0u8; count];
        for mc in joints.iter().filter(|j| active(j)) {
            for i in [mc.ep0.body(), mc.ep1.body()].into_iter().flatten() {
                counts[i] = counts[i].saturating_add(1);
            }
        }
        for (index, mc) in joints.iter().enumerate() {
            if active(mc)
                && [mc.ep0.body(), mc.ep1.body()]
                    .into_iter()
                    .flatten()
                    .any(|i| counts[i] > 1)
            {
                system.rows.push(Row {
                    index,
                    ..Row::default()
                });
            }
        }
        if !system.rows.is_empty() {
            system.motion.resize(count, Motion::default());
        }
        system
    }

    pub(super) fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.rows.iter().map(|r| r.index)
    }

    pub(super) fn solve(
        &mut self,
        joints: &[MechanicalConstraintSpec],
        bodies: &mut [SimulatedAssembly],
        loads: &mut loads::Readings,
        h: f64,
    ) {
        if self.rows.is_empty() {
            return;
        }
        for row in &mut self.rows {
            let mc = &joints[row.index];
            let ConstraintKind::Spring {
                stiffness,
                damping,
                free_length,
                max_force,
                ..
            } = mc.kind
            else {
                unreachable!()
            };
            let (p, _, u, ..) = eval_endpoint(&mc.ep0, bodies);
            let (q, _, v, ..) = eval_endpoint(&mc.ep1, bodies);
            let d = sub3(q, p);
            let length = len3(d);
            let axis = if length > 1e-6 {
                scale3(d, 1. / length)
            } else {
                [0., 1., 0.]
            };
            let compliance = 1. / (damping + h * stiffness);
            *row = Row {
                index: row.index,
                points: [p, q],
                axis,
                compliance,
                cap: max_force,
                residual: -(stiffness * compliance * (length - free_length)
                    + dot3(axis, sub3(v, u))),
                ..Row::default()
            };
        }
        // Solve (compliance + h J M^-1 J^T) F = -extension*k/drag - Jv.
        // Restart conjugate gradients whenever a force hits a bound.
        let mut previous = 0.;
        for _ in 0..(self.rows.len() * 3).min(32) {
            let norm: f64 = self.rows.iter().map(|r| r.gradient().powi(2)).sum();
            if norm < 1e-24 || !norm.is_finite() {
                break;
            }
            let beta = if previous > 0. { norm / previous } else { 0. };
            let mut bound = f64::INFINITY;
            for r in &mut self.rows {
                r.direction = r.gradient() + beta * r.direction;
                if r.direction != 0. {
                    bound = bound.min((r.cap.copysign(r.direction) - r.force) / r.direction);
                }
                r.each(&joints[r.index], bodies, |i, axis, arm| {
                    let m = &mut self.motion[i];
                    m.linear = add3(m.linear, scale3(axis, r.direction / bodies[i].mass));
                    m.angular = add3(m.angular, bodies[i].spin(scale3(arm, r.direction)));
                });
            }
            let mut quadratic = 0.;
            for r in &mut self.rows {
                let mut product = r.compliance * r.direction;
                r.each(&joints[r.index], bodies, |i, axis, arm| {
                    let m = self.motion[i];
                    product += h * (dot3(axis, m.linear) + dot3(arm, m.angular));
                });
                r.product = product;
                quadratic += product * r.direction;
            }
            for r in &self.rows {
                let mc = &joints[r.index];
                for i in [mc.ep0.body(), mc.ep1.body()].into_iter().flatten() {
                    self.motion[i] = Motion::default();
                }
            }
            if quadratic <= 0. || !quadratic.is_finite() {
                break;
            }
            let step = (norm / quadratic).min(bound);
            if !step.is_finite() {
                break;
            }
            previous = if step == bound { 0. } else { norm };
            for r in &mut self.rows {
                // Snap the limiting row exactly to its bound. Rounding just
                // inside it would leave the same row active on the restart.
                let limit = r.cap.copysign(r.direction);
                r.force = if r.direction != 0. && (limit - r.force) / r.direction == step {
                    limit
                } else {
                    (r.force + step * r.direction).clamp(-r.cap, r.cap)
                };
                r.residual -= step * r.product;
            }
        }
        for r in &self.rows {
            let mc = &joints[r.index];
            let impulse = scale3(r.axis, h * r.force);
            loads::solve(
                loads.get_mut(r.index).map(|s| &mut s.1),
                mc,
                bodies,
                h,
                |b| {
                    mc.ep0.push(b, r.points[0], scale3(impulse, -1.));
                    mc.ep1.push(b, r.points[1], impulse);
                },
            );
        }
    }
}

impl Row {
    fn gradient(&self) -> f64 {
        if self.force.abs() >= self.cap && self.force * self.residual > 0. {
            0.
        } else {
            self.residual
        }
    }
    fn each(
        &self,
        mc: &MechanicalConstraintSpec,
        bodies: &[SimulatedAssembly],
        mut f: impl FnMut(usize, V, V),
    ) {
        for (ep, p, sign) in [
            (&mc.ep0, self.points[0], -1.),
            (&mc.ep1, self.points[1], 1.),
        ] {
            if let Some(i) = ep.body() {
                let axis = scale3(self.axis, sign);
                f(i, axis, cross3(sub3(p, bodies[i].center()), axis));
            }
        }
    }
}
