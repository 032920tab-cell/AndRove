//! Direct distance solve for open chains of distance joints. Neighbors
//! share one body, so the effective inverse mass matrix is tridiagonal.
use super::*;

#[derive(Default)]
pub(super) struct Chains {
    paths: Vec<Vec<usize>>,
    scratch: Vec<Row>,
}

struct Row {
    axis: [f64; 3],
    inverse: [f64; 2],
    spins: [[f64; 3]; 2],
    velocity_diagonal: f64,
    velocity_coupling: f64,
    diagonal: f64,
    coupling: f64,
    shift: f64,
    impulse: f64,
}

fn length(mc: &MechanicalConstraintSpec) -> Option<f64> {
    match mc.kind {
        ConstraintKind::Rod {
            length,
            limits: None,
        }
        | ConstraintKind::Rope {
            length,
            winch: None,
            restitution: 0.,
        } if length > 1e-6 => Some(length),
        _ => None,
    }
}

fn ends(mc: &MechanicalConstraintSpec) -> [Option<usize>; 2] {
    [mc.ep0.body(), mc.ep1.body()]
}

impl Chains {
    pub(super) fn prepare(
        joints: &[MechanicalConstraintSpec],
        linked: &[usize],
        bodies: &[SimulatedAssembly],
    ) -> Self {
        let mut result = Self::default();
        if linked
            .iter()
            .filter(|&&i| length(&joints[i]).is_some())
            .nth(1)
            .is_none()
        {
            return result;
        }
        let mut adjacent = vec![[None; 2]; bodies.len()];
        for &i in linked {
            let mc = &joints[i];
            if length(mc).is_none() {
                continue;
            }
            if ends(mc)
                .into_iter()
                .flatten()
                .any(|id| bodies[id].joint_count > 2)
            {
                continue;
            }
            for id in ends(mc).into_iter().flatten() {
                let slots = &mut adjacent[id];
                slots[usize::from(slots[0].is_some())] = Some(i);
            }
        }
        let neighbors = |i: usize| {
            ends(&joints[i]).map(|id| {
                let [a, b] = adjacent[id?];
                if a == Some(i) {
                    b
                } else if b == Some(i) {
                    a
                } else {
                    None
                }
            })
        };
        let mut seen = vec![false; joints.len()];
        for &start in linked {
            if seen[start] {
                continue;
            }
            let [left, right] = neighbors(start);
            if left.is_some() == right.is_some() {
                continue;
            }
            let mut path = vec![start];
            seen[start] = true;
            let mut next = left.or(right);
            while let Some(i) = next {
                if seen[i] {
                    break;
                }
                seen[i] = true;
                path.push(i);
                next = neighbors(i).into_iter().flatten().find(|&n| !seen[n]);
            }
            result.paths.push(path);
        }
        result
    }

    pub(super) fn solve(
        &mut self,
        joints: &[MechanicalConstraintSpec],
        bodies: &mut [SimulatedAssembly],
        readings: &mut loads::Readings,
        h: f64,
    ) {
        for chain in &self.paths {
            // A slack link cuts the system in two. Keep solving both taut
            // spans instead of reverting the entire chain to iteration.
            let mut path = chain.as_slice();
            while !path.is_empty() {
                let n = path
                    .iter()
                    .position(|&i| {
                        let mc = &joints[i];
                        let ConstraintKind::Rope { length, .. } = mc.kind else {
                            return false;
                        };
                        let p = eval_endpoint(&mc.ep0, bodies).0;
                        let q = eval_endpoint(&mc.ep1, bodies).0;
                        len3(sub3(q, p)) < length - 1e-10
                    })
                    .unwrap_or(path.len());
                if n >= 2 {
                    Self::span(&path[..n], &mut self.scratch, joints, bodies, readings, h);
                }
                if n == path.len() {
                    break;
                }
                path = &path[n + 1..];
            }
        }
    }

    fn span(
        path: &[usize],
        rows: &mut Vec<Row>,
        joints: &[MechanicalConstraintSpec],
        bodies: &mut [SimulatedAssembly],
        readings: &mut loads::Readings,
        h: f64,
    ) {
        rows.clear();
        let mut previous = [None; 2];
        for &i in path {
            let mc = &joints[i];
            let (p, _, v, _, a, _) = eval_endpoint(&mc.ep0, bodies);
            let (q, _, u, _, b, _) = eval_endpoint(&mc.ep1, bodies);
            let delta = sub3(q, p);
            let dist = len3(delta);
            let error = dist - length(mc).unwrap();
            if dist < 1e-8 || (matches!(mc.kind, ConstraintKind::Rope { .. }) && error < -1e-10) {
                break;
            }
            let axis = scale3(delta, dist.recip());
            let current = ends(mc);
            // Pose projection translates the centers. Velocity impulses at
            // the actual attachments also rotate each body. Cache I^-1(r×n)
            // for both adjacent rows and for the final angular update.
            let mut moments = [[0.; 3]; 2];
            let mut spins = [[0.; 3]; 2];
            let mut response = a + b;
            for (side, point) in [p, q].into_iter().enumerate() {
                if let Some(id) = current[side] {
                    let body = &bodies[id];
                    let moment = cross3(sub3(point, body.center()), axis);
                    if moment != [0.; 3] {
                        moments[side] = moment;
                        spins[side] = body.spin(moment);
                        response += dot3(moment, spins[side]);
                    }
                }
            }
            let mut row = Row {
                axis,
                inverse: [a, b],
                spins,
                velocity_diagonal: response,
                velocity_coupling: 0.,
                diagonal: a + b,
                coupling: 0.,
                shift: error,
                impulse: dot3(sub3(u, v), axis),
            };
            if let Some(last) = rows.last() {
                // Reversing either attachment order reverses the shared
                // endpoint sign as well as that link's direction.
                for (side, id) in current.iter().enumerate() {
                    if id.is_none() {
                        continue;
                    }
                    if let Some(other) = previous.iter().position(|x| x == id) {
                        let sign = if side == other { 1. } else { -1. };
                        row.coupling = sign * row.inverse[side] * dot3(axis, last.axis);
                        row.velocity_coupling =
                            row.coupling + sign * dot3(moments[side], last.spins[other]);
                    }
                }
                let factor = row.coupling / last.diagonal;
                row.diagonal -= factor * row.coupling;
                row.shift -= factor * last.shift;
                let velocity_factor = row.velocity_coupling / last.velocity_diagonal;
                row.velocity_diagonal -= velocity_factor * row.velocity_coupling;
                row.impulse -= velocity_factor * last.impulse;
            }
            if row.diagonal <= (a + b) * 1e-10 || row.velocity_diagonal <= response * 1e-10 {
                break;
            }
            rows.push(row);
            previous = current;
        }
        // Leave singular paths and unilateral releases to the regular
        // projection. No bodies or readings have been changed yet.
        if rows.len() != path.len() {
            return;
        }
        let mut next = (0., 0.);
        for (&i, row) in path.iter().zip(rows.iter_mut()).rev() {
            row.shift = (row.shift - next.0) / row.diagonal;
            row.impulse = (row.impulse - next.1) / row.velocity_diagonal;
            if matches!(joints[i].kind, ConstraintKind::Rope { .. })
                && (row.shift < 0. || row.impulse < 0.)
            {
                return;
            }
            next = (
                row.coupling * row.shift,
                row.velocity_coupling * row.impulse,
            );
        }
        for (&i, row) in path.iter().zip(rows.iter()) {
            let mc = &joints[i];
            loads::solve(readings.get_mut(i).map(|r| &mut r.1), mc, bodies, h, |b| {
                for (side, id) in ends(mc).into_iter().enumerate() {
                    if let Some(id) = id {
                        let sign = if side == 0 { 1. } else { -1. };
                        let weight = sign * row.inverse[side];
                        let shift = scale3(row.axis, weight * row.shift);
                        b[id].pos = add3(b[id].pos, shift);
                        if shift[1] > 1e-4 {
                            b[id].grounded = false;
                        }
                        b[id].lin_vel = add3(b[id].lin_vel, scale3(row.axis, weight * row.impulse));
                        b[id].ang_vel =
                            add3(b[id].ang_vel, scale3(row.spins[side], sign * row.impulse));
                    }
                }
            });
        }
    }
}
