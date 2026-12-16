//! Velocity constraints joining independently owned boxes. Integrate a connected
//! group transactionally: no partial impulse if any member loses authority.
use super::*;

pub(super) type Path = Vec<(PartFrame, [f64; 3], f64)>;
pub(super) struct Solved {
    pub frame: PartFrame,
    pub path: Path,
    pub loads: dynamics::Loads,
}
struct Member {
    id: Arc<str>,
    root: Arc<str>,
    size: [f64; 3],
    gravity: f64,
    inverse: [f64; 3],
    mass: f64,
    solved: Solved,
}

pub(super) fn prepare(
    scene: &Scene,
    bodies: &BTreeMap<String, Body>,
    owner: &OwnedPartPoses,
    view: &WorldView,
    parents: &HashMap<String, String>,
    scope: u64,
    now: f64,
) -> HashMap<Arc<str>, Result<Solved, &'static str>> {
    let mut pending = scene.reactions(view, bodies.keys(), |id| bodies.contains_key(id));
    let mut output = HashMap::new();
    while let Some(first) = pending.pop() {
        let mut ids = vec![first.first.clone(), first.second.clone()];
        let mut rows = vec![first];
        loop {
            let Some(i) = pending
                .iter()
                .position(|r| ids.contains(&r.first) || ids.contains(&r.second))
            else {
                break;
            };
            let row = pending.swap_remove(i);
            for id in [&row.first, &row.second] {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
            rows.push(row);
        }
        let mut failed = 0;
        let group = (|| {
            let at = bodies[ids[0].as_ref()].at;
            let dt = (now - at).min(0.25);
            if dt <= 0. {
                return Err("awaiting_physical_step");
            }
            let mut members = Vec::with_capacity(ids.len());
            for (index, id) in ids.iter().enumerate() {
                failed = index;
                let body = &bodies[id.as_ref()];
                owner.frame(view, parents, scope, id, &body.intent)?;
                if body.at != at {
                    return Err("reaction_time_mismatch");
                }
                if !scene::is_box(view, id) {
                    return Err("owned_shape_unsupported");
                }
                let root = scene::workspace(view, id).ok_or("workspace_unavailable")?;
                let gravity = view
                    .get_property(&root, "Gravity")
                    .and_then(|v| v.as_f64())
                    .filter(|v| (0.0..=1000.).contains(v))
                    .ok_or("received_gravity_unavailable")?;
                let size = scene::size(view, id).ok_or("body_size_unavailable")?;
                let mass = scene.body_mass(view, id, size)?;
                let inverse = std::array::from_fn(|i| {
                    12. / (mass * (size[(i + 1) % 3].powi(2) + size[(i + 2) % 3].powi(2)))
                });
                let loads = scene.independent_loads(view, id, size, &rows)?;
                members.push(Member {
                    id: id.clone(),
                    root,
                    size,
                    gravity,
                    inverse,
                    mass,
                    solved: Solved {
                        frame: body.frame.clone(),
                        path: Vec::new(),
                        loads,
                    },
                });
            }
            let links: Vec<_> = rows
                .iter()
                .map(|r| {
                    (
                        ids.iter().position(|x| x == &r.first).unwrap(),
                        ids.iter().position(|x| x == &r.second).unwrap(),
                    )
                })
                .collect();
            solve(scene, view, &mut members, &rows, &links, dt, &mut failed)?;
            Ok(members)
        })();
        match group {
            Ok(members) => {
                for member in members {
                    output.insert(member.id, Ok(member.solved));
                }
            }
            Err(reason) => {
                // Discard the scratch solution. Only followers depend on a
                // one-way reference, whereas two-way endpoints fail together.
                // Retry unaffected links from the original frames; isolated
                // survivors fall through to normal independent integration.
                output.insert(ids[failed].clone(), Err(reason));
                loop {
                    let mut changed = false;
                    for row in &rows {
                        if output.contains_key(&row.second) {
                            changed |= output.insert(row.first.clone(), Err(reason)).is_none();
                        } else if row.reacts && output.contains_key(&row.first) {
                            output.insert(row.second.clone(), Err(reason));
                            changed = true;
                        }
                    }
                    if !changed {
                        break;
                    }
                }
                pending.extend(
                    rows.into_iter()
                        .rev()
                        .filter(|row| !output.contains_key(&row.first)),
                );
            }
        }
    }
    output
}

fn solve(
    scene: &Scene,
    view: &WorldView,
    members: &mut [Member],
    rows: &[scene::Reaction],
    links: &[(usize, usize)],
    mut dt: f64,
    failed: &mut usize,
) -> Result<(), &'static str> {
    let mut old = vec![[0.; 3]; rows.len()];
    let mut changes = vec![[[0.; 3]; 2]; members.len()];
    let mut degree = vec![[0usize; 2]; members.len()];
    for (row, &(i, j)) in rows.iter().zip(links) {
        let axis = usize::from(
            row.angular.is_some()
                || matches!(row.alignment, Some(scene::Alignment::Orientation(_))),
        );
        degree[i][axis] += 1;
        degree[j][axis] += usize::from(row.reacts);
        if matches!(&row.alignment,Some(scene::Alignment::Position(d)) if !d.centered) {
            degree[i][1] += 1;
            degree[j][1] += usize::from(row.reacts);
        }
    }
    while dt > 1e-12 {
        let h = dt.min(1. / 240.);
        old.fill([0.; 3]);
        for _ in 0..96 {
            let mut largest = 0_f64;
            changes.fill([[0.; 3]; 2]);
            for ((row, &(i, j)), previous) in rows.iter().zip(links).zip(&mut old) {
                *failed = i;
                let (a, b) = (&members[i], &members[j]);
                let (p, q) = (&a.solved.frame, &b.solved.frame);
                // A one-way drive follows the live reference pose and velocity,
                // but the reference contributes no compliance or recoil to this row.
                let (mass_b, inv_b) = if row.reacts {
                    (b.mass, b.inverse)
                } else {
                    (f64::INFINITY, [0.; 3])
                };
                let axis = usize::from(
                    row.angular.is_some()
                        || matches!(row.alignment, Some(scene::Alignment::Orientation(_))),
                );
                let relax = 1. / degree[i][axis].max(degree[j][axis]) as f64;
                let (next, da, db) = if let Some(scene::Alignment::Position(d)) = &row.alignment {
                    let relax = if d.centered {
                        relax
                    } else {
                        relax.min(1. / degree[i][1].max(degree[j][1]) as f64)
                    };
                    let (next, wa, wb) = d.solve_point(
                        p,
                        a.mass,
                        a.inverse,
                        h,
                        0.,
                        *previous,
                        relax,
                        Some((q, mass_b, inv_b)),
                        row.reference_axes,
                    )?;
                    for k in 0..3 {
                        changes[i][1][k] += wa[k];
                        changes[j][1][k] -= wb[k];
                        largest = largest.max(wa[k].abs()).max(wb[k].abs());
                    }
                    let impulse: [f64; 3] = std::array::from_fn(|k| next[k] - previous[k]);
                    (
                        next,
                        impulse.map(|x| x / a.mass),
                        impulse.map(|x| x / mass_b),
                    )
                } else if let Some(scene::Alignment::Orientation(d)) = &row.alignment {
                    d.pair(p, a.inverse, q, inv_b, h, *previous, relax)?
                } else if let Some(d) = &row.linear {
                    let inv = 1. / a.mass + 1. / mass_b;
                    let relative = std::array::from_fn(|k| p.linear[k] - q.linear[k]);
                    let next = d.project(&q.rotation, relative, h * inv, *previous, relax);
                    let impulse: [f64; 3] = std::array::from_fn(|k| (next[k] - previous[k]) / inv);
                    (
                        next,
                        impulse.map(|x| x / a.mass),
                        impulse.map(|x| x / mass_b),
                    )
                } else if let Some((target, limit)) = row.angular {
                    crate::rust_host::frame_phases::local_physics::pair_spin(
                        (&p.rotation, a.inverse, p.angular),
                        (&q.rotation, inv_b, q.angular),
                        target,
                        limit * h,
                        *previous,
                        relax,
                    )?
                } else {
                    continue;
                };
                *previous = next;
                for k in 0..3 {
                    changes[i][axis][k] += da[k];
                    changes[j][axis][k] -= db[k];
                    largest = largest.max(da[k].abs()).max(db[k].abs());
                }
            }
            for (m, change) in members.iter_mut().zip(&changes) {
                for k in 0..3 {
                    m.solved.frame.linear[k] += change[0][k];
                    m.solved.frame.angular[k] += change[1][k];
                }
            }
            if largest < 1e-11 {
                break;
            }
        }
        for (index, m) in members.iter_mut().enumerate() {
            *failed = index;
            let Solved { frame, path, loads } = &mut m.solved;
            let geometry = scene.motion_geometry(
                view,
                &m.id,
                &m.root,
                frame.position,
                frame.linear,
                m.size,
                h,
                m.gravity,
                loads,
            )?;
            scene.contacts(view, &m.id, &geometry, loads);
            *frame = dynamics::step_traced(
                frame,
                m.size,
                h,
                m.gravity,
                loads,
                &geometry,
                &mut |start, end, duration| {
                    if !scene.listeners.is_empty() {
                        path.push((start.clone(), end, duration));
                    }
                },
            )?;
        }
        dt -= h;
    }
    Ok(())
}
