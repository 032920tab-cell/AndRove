//! Direct distance solve for open chains of distance joints. Neighbors
//! share one body, so the effective inverse mass matrix is tridiagonal.
use super::*;

#[derive(Default)]
pub(super) struct Chains {
    paths: Vec<Vec<usize>>,
    scratch: Vec<Row>,
    work: Vec<Equation>,
    solved: Vec<bool>,
}

struct Equation {
    diagonal: f64,
    coupling: f64,
    rhs: f64,
    pivot: f64,
    value: f64,
    rope: bool,
    active: bool,
}

// A released rope has zero tension and a nonpositive remaining extension
// (or separation speed). Solve the remaining tridiagonal blocks together,
// rechecking released neighbors after each change of the active set.
fn solve_stops(work: &mut [Equation]) -> bool {
    for _ in 0..24 {
        let mut previous = (0., 0.);
        for eq in work.iter_mut() {
            if !eq.active {
                eq.value = 0.;
                previous = (0., 0.);
                continue;
            }
            eq.pivot = eq.diagonal - eq.coupling * eq.coupling * previous.0;
            if eq.pivot <= eq.diagonal * 1e-10 {
                return false;
            }
            eq.value = (eq.rhs - eq.coupling * previous.1) / eq.pivot;
            previous = (eq.pivot.recip(), eq.value);
        }
        let mut next = 0.;
        let mut changed = false;
        for eq in work.iter_mut().rev() {
            if !eq.active {
                next = 0.;
                continue;
            }
            eq.value -= next / eq.pivot;
            next = eq.coupling * eq.value;
            if eq.rope && eq.value < 0. {
                eq.active = false;
                changed = true;
            }
        }
        if changed {
            continue;
        }
        for i in 0..work.len() {
            if work[i].active || !work[i].rope {
                continue;
            }
            let left = if i == 0 {
                0.
            } else {
                work[i].coupling * work[i - 1].value
            };
            let right = work.get(i + 1).map_or(0., |r| r.coupling * r.value);
            if work[i].rhs - left - right > 1e-10 {
                work[i].active = true;
                changed = true;
            }
        }
        if !changed {
            return true;
        }
    }
    false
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
    slack: bool,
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
            ..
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
        if !result.paths.is_empty() {
            result.solved.resize(joints.len(), false);
        }
        result
    }

    pub(super) fn solved(&self, index: usize) -> bool {
        self.solved.get(index).copied().unwrap_or(false)
    }

    pub(super) fn solve(
        &mut self,
        joints: &[MechanicalConstraintSpec],
        bodies: &mut [SimulatedAssembly],
        readings: &mut loads::Readings,
        h: f64,
    ) {
        self.solved.fill(false);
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
                if n >= 2
                    && Self::span(
                        &path[..n],
                        &mut self.scratch,
                        &mut self.work,
                        joints,
                        bodies,
                        readings,
                        h,
                    )
                {
                    for &i in &path[..n] {
                        self.solved[i] = true;
                    }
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
        work: &mut Vec<Equation>,
        joints: &[MechanicalConstraintSpec],
        bodies: &mut [SimulatedAssembly],
        readings: &mut loads::Readings,
        h: f64,
    ) -> bool {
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
            // Restitution targets are relative to the incoming speed, not
            // the speed left after another link's reaction. Subsequent
            // geometric cleanup must not apply this bounce a second time.
            let speed = dot3(sub3(u, v), axis);
            let rebound = match mc.kind {
                ConstraintKind::Rope { restitution, .. } if speed > BOUNCE_VELOCITY_THRESHOLD => {
                    speed * restitution
                }
                _ => 0.,
            };
            let mut row = Row {
                axis,
                inverse: [a, b],
                spins,
                velocity_diagonal: response,
                velocity_coupling: 0.,
                diagonal: a + b,
                coupling: 0.,
                shift: error,
                impulse: speed + rebound,
                slack: false,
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
            }
            rows.push(row);
            previous = current;
        }
        // Fall back to regular projection on singular paths or if a stop
        // set does not converge. Do not apply a partial solution.
        if rows.len() != path.len() {
            return false;
        }
        for velocity in [false, true] {
            work.clear();
            for (&i, row) in path.iter().zip(rows.iter()) {
                let (diagonal, coupling, rhs) = if velocity {
                    (row.velocity_diagonal, row.velocity_coupling, row.impulse)
                } else {
                    (row.diagonal, row.coupling, row.shift)
                };
                work.push(Equation {
                    diagonal,
                    coupling,
                    rhs,
                    pivot: 0.,
                    value: 0.,
                    rope: !row.slack && matches!(joints[i].kind, ConstraintKind::Rope { .. }),
                    active: !row.slack,
                });
            }
            if !solve_stops(work) {
                return false;
            }
            for (k, (eq, row)) in work.iter().zip(rows.iter_mut()).enumerate() {
                if velocity {
                    row.impulse = eq.value;
                } else {
                    row.shift = eq.value;
                    // A neighboring correction can shorten a previously taut
                    // rope. Keep it out of the velocity solve until contact.
                    if !eq.active {
                        let left = if k == 0 {
                            0.
                        } else {
                            eq.coupling * work[k - 1].value
                        };
                        let right = work.get(k + 1).map_or(0., |r| r.coupling * r.value);
                        row.slack = eq.rhs - left - right < -1e-10;
                    }
                }
            }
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
        true
    }
}
