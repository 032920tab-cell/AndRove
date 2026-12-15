//! Direct distance solve for open chains of distance joints. Neighbors
//! share one body, so the effective inverse mass matrix is tridiagonal.
use super::*;

#[derive(Default)]
pub(super) struct Chains {
    paths: Vec<Vec<usize>>,
    scratch: Vec<Row>,
    work: Vec<Equation>,
    solved: Vec<bool>,
    drives: bool,
}

struct Equation {
    diagonal: f64,
    coupling: f64,
    rhs: f64,
    pivot: f64,
    value: f64,
    lower: f64,
    upper: f64,
    active: bool,
}

// Fix released stops at zero and saturated winches at their impulse cap.
// Include those fixed impulses in both neighboring equations, then check
// whether any bound should release after the free rows have rebalanced.
fn solve_stops(work: &mut [Equation]) -> bool {
    for _ in 0..24 {
        let mut previous = (0., 0.);
        for eq in work.iter_mut() {
            if !eq.active {
                previous = (0., eq.value);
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
                next = eq.coupling * eq.value;
                continue;
            }
            eq.value -= next / eq.pivot;
            next = eq.coupling * eq.value;
            if eq.value < eq.lower || eq.value > eq.upper {
                eq.value = eq.value.clamp(eq.lower, eq.upper);
                eq.active = false;
                changed = true;
            }
        }
        if changed {
            continue;
        }
        for i in 0..work.len() {
            if work[i].active || work[i].lower == work[i].upper {
                continue;
            }
            let left = if i == 0 {
                0.
            } else {
                work[i].coupling * work[i - 1].value
            };
            let right = work.get(i + 1).map_or(0., |r| r.coupling * r.value);
            let eq = &work[i];
            let residual = eq.rhs - left - right - eq.diagonal * eq.value;
            if (eq.value == eq.lower && residual > 1e-10)
                || (eq.value == eq.upper && residual < -1e-10)
            {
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
    unilateral: bool,
    cap: f64,
}

fn bounds(mc: &MechanicalConstraintSpec) -> Option<(f64, f64)> {
    match mc.kind {
        ConstraintKind::Rod {
            length,
            limits: None,
        } if length > 1e-6 => Some((length, length)),
        ConstraintKind::Rope { length, .. } if length > 1e-6 => Some((0., length)),
        ConstraintKind::Spring {
            limits_enabled: true,
            min_length,
            max_length,
            ..
        } if max_length > 1e-6 => Some((min_length, max_length)),
        _ => None,
    }
}

// Orient the axis into the forbidden region. A positive reaction then
// pulls at a maximum and pushes at a minimum. Locked stops allow both.
fn stop(mc: &MechanicalConstraintSpec, distance: f64) -> Option<(f64, f64, bool)> {
    let (lo, hi) = bounds(mc)?;
    if lo == hi {
        Some((hi, 1., false))
    } else if distance >= hi - 1e-10 {
        Some((hi, 1., true))
    } else if lo > 0. && distance <= lo + 1e-10 {
        Some((lo, -1., true))
    } else {
        None
    }
}

fn ends(mc: &MechanicalConstraintSpec) -> [Option<usize>; 2] {
    [mc.ep0.body(), mc.ep1.body()]
}

fn motor(mc: &MechanicalConstraintSpec) -> Option<physics_winch::Winch> {
    match mc.kind {
        ConstraintKind::Rope { winch, .. } => winch,
        _ => None,
    }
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
            .filter(|&&i| bounds(&joints[i]).is_some())
            .nth(1)
            .is_none()
        {
            return result;
        }
        let mut adjacent = vec![[None; 2]; bodies.len()];
        for &i in linked {
            let mc = &joints[i];
            if bounds(mc).is_none() {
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
            result.drives |= path.iter().any(|&i| motor(&joints[i]).is_some());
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
        drive: bool,
    ) {
        if drive && !self.drives {
            return;
        }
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
                        if matches!(mc.kind, ConstraintKind::Rod { .. })
                            || (drive && motor(mc).is_some())
                        {
                            return false;
                        }
                        let p = eval_endpoint(&mc.ep0, bodies).0;
                        let q = eval_endpoint(&mc.ep1, bodies).0;
                        stop(mc, len3(sub3(q, p))).is_none()
                    })
                    .unwrap_or(path.len());
                if n >= 2
                    && (!drive || path[..n].iter().any(|&i| motor(&joints[i]).is_some()))
                    && Self::span(
                        &path[..n],
                        &mut self.scratch,
                        &mut self.work,
                        joints,
                        bodies,
                        readings,
                        h,
                        drive,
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
        drive: bool,
    ) -> bool {
        rows.clear();
        let mut previous = [None; 2];
        for &i in path {
            let mc = &joints[i];
            let (p, _, v, _, a, _) = eval_endpoint(&mc.ep0, bodies);
            let (q, _, u, _, b, _) = eval_endpoint(&mc.ep1, bodies);
            let delta = sub3(q, p);
            let dist = len3(delta);
            let command = motor(mc).filter(|_| drive).map(|m| m.command(dist, h));
            let Some((target, sign, unilateral)) = command
                .map(|_| (dist, 1., false))
                .or_else(|| stop(mc, dist))
            else {
                break;
            };
            let error = sign * (dist - target);
            if dist < 1e-8 {
                break;
            }
            let axis = scale3(delta, sign / dist);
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
            let desired = match (command, &mc.kind) {
                (Some((target, _)), _) => target,
                (_, ConstraintKind::Rope { restitution, .. })
                    if speed > BOUNCE_VELOCITY_THRESHOLD =>
                {
                    -speed * restitution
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
                shift: if drive { 0. } else { error },
                impulse: speed - desired,
                cap: command.map_or(f64::INFINITY, |(_, cap)| cap),
                slack: false,
                unilateral,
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
            if drive && !velocity {
                continue;
            }
            work.clear();
            for row in rows.iter() {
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
                    lower: if row.slack || row.unilateral {
                        0.
                    } else {
                        -row.cap
                    },
                    upper: if row.slack { 0. } else { row.cap },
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
                    // A neighboring correction can release a distance stop.
                    // Keep it out of the velocity solve until contact.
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
