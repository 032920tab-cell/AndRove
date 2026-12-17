//! Transfer animation motion into separated assemblies. Sample only on
//! request: normal animation stepping keeps no per-joint velocity history.
use super::*;
use crate::rust_host::{geometry, joint_graph};

type V = [f64; 3];
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn endpoint(ctx: &WorldRef, id: &str, key: &str) -> Option<String> {
    let value = stored_ref(ctx, id, key)?;
    let part = value.get("$ref")?.as_str()?;
    (ctx.borrow().nodes.is_live(part) && world::is_a(ctx, part, "BasePart"))
        .then(|| part.to_owned())
}
fn frame(ctx: &WorldRef, id: &str, key: &str) -> mlua::Result<CFrameValue> {
    movement::cframe_from_json_lenient(&world::get_property(ctx, id, key)?)
}
fn model_scale(ctx: &WorldRef, animator: &str) -> f64 {
    let mut current = animator.to_owned();
    for _ in 0..256 {
        let Some(parent) = ctx.borrow().nodes.parent(&current).flatten() else {
            break;
        };
        if world::is_a(ctx, &parent, "Model") {
            return movement::model_scale_or_one(ctx, &parent);
        }
        current = parent;
    }
    1.
}

struct Joint {
    id: String,
    parent: String,
    child: String,
    source: Rc<str>,
    target: Rc<str>,
    samples: [Vec<Contribution>; 2],
}

/// One root selection per connected component for the entire motor list.
/// This is a call-local snapshot: the rig is often rewired before the next
/// call, and keeping all these IDs alive between frames would be wasteful.
fn assembly(
    ctx: &WorldRef,
    graph: &joint_graph::Graph,
    roots: &mut HashMap<String, Rc<str>>,
    id: &str,
) -> mlua::Result<Option<Rc<str>>> {
    if let Some(root) = roots.get(id) {
        return Ok(Some(root.clone()));
    }
    if joint_graph::container(ctx, id, false)?.is_none() {
        return Ok(None);
    }
    let members = graph.connected(id, true)?;
    let root: Rc<str> = geometry::mass_assembly_root(ctx, &members, id)?.into();
    for member in members {
        roots.insert(member, root.clone());
    }
    roots.insert(id.into(), root.clone());
    Ok(Some(root))
}

fn rate(t: &TrackState, store: &Store) -> f64 {
    t.speed
        * t.graph_source
            .as_ref()
            .map_or(1., |g| g.rate(t.parameters.as_deref(), &store.animation_clips))
}

// The requested joints may already be unparented. Walk backwards from
// Part0 using both the supplied motors and links still on the assembly.
fn ancestry(ctx: &WorldRef, graph: &joint_graph::Graph, joints: &[Joint]) -> Vec<Vec<String>> {
    let mut incoming = HashMap::new();
    for j in joints {
        incoming
            .entry(j.child.as_str())
            .and_modify(|parent| {
                if *parent != Some(j.parent.as_str()) {
                    *parent = None;
                }
            })
            .or_insert(Some(j.parent.as_str()));
    }
    let w = ctx.borrow();
    joints
        .iter()
        .map(|j| {
            let mut names = Vec::new();
            let mut part = j.parent.as_str();
            let mut seen = HashSet::new();
            while names.len() < 62 && seen.insert(part) {
                let mut parent = incoming.get(part).copied().unwrap_or(None);
                if incoming.get(part) == Some(&None) {
                    break;
                }
                for &slot in graph.incident.get(part).into_iter().flatten() {
                    let edge = &graph.edges[slot];
                    if edge.class != "Motor6D" || edge.b.as_deref() != Some(part) {
                        continue;
                    }
                    let Some(a) = edge.a.as_deref() else { continue };
                    if parent.is_some_and(|p| p != a) {
                        parent = None;
                        break;
                    }
                    parent = Some(a);
                }
                let Some(next) = parent else { break };
                if seen.contains(next) {
                    break;
                }
                let Some(name) = w.nodes.header_name(next) else {
                    break;
                };
                names.push(name.into_owned());
                part = next;
            }
            names
        })
        .collect()
}

fn sample(
    lua: &Lua,
    ctx: &WorldRef,
    animator: &str,
    joints: &mut [Joint],
    graph: &joint_graph::Graph,
) -> mlua::Result<f64> {
    // Never difference across a loop seam. Use a one-sided derivative at
    // the end of the clip, and bound the interval at high playback speeds.
    let store = ensure_store(lua);
    let scale = model_scale(ctx, animator);
    let mut dt = 1. / 1024_f64;
    for track in &store.tracks {
        let t = track.borrow();
        if t.animator == animator && t.active && t.playing && t.weight > 0. {
            dt = dt.min(1. / (1024. * rate(&t, &store).abs().max(1.)));
        }
    }
    let mut by_path = HashMap::<String, HashMap<String, Vec<usize>>>::new();
    let mut by_id = HashMap::<&str, Vec<usize>>::new();
    for (index, j) in joints.iter().enumerate() {
        let w = ctx.borrow();
        if let (Some(a), Some(b)) = (
            w.nodes.header_name(&j.parent),
            w.nodes.header_name(&j.child),
        ) {
            by_path
                .entry(a.into_owned())
                .or_default()
                .entry(b.into_owned())
                .or_default()
                .push(index);
        }
        for id in [&j.child, &j.id] {
            by_id.entry(id).or_default().push(index);
        }
    }
    let mut work = 0usize;
    let ancestors = std::cell::OnceCell::new();
    let mut samples: Vec<[Vec<Contribution>; 2]> =
        (0..joints.len()).map(|_| Default::default()).collect();
    for track in &store.tracks {
        let t = track.borrow();
        if t.animator != animator || !t.active || t.weight <= 0. {
            continue;
        }
        let end = t.length.unwrap_or(t.position).max(0.);
        let span = if t.playing { dt * rate(&t, &store) } else { 0. };
        let start = (t.position + span.min(0.)).clamp(0., (end - span.abs()).max(0.));
        let stop = (start + span.abs()).min(end);
        let times = if span < 0. {
            [stop, start]
        } else {
            [start, stop]
        };
        let blend = t.graph_source.as_ref().and_then(|g| g.blend.as_ref());
        if let Some(g) = &t.graph_source { g.prepare_masks(t.parameters.as_deref()); }
        let sources = blend.map_or_else(
            || [(t.timeline(), 1., t.graph_source.as_ref().map(|g| g.window).unwrap_or_default()),
                ("", 0., Default::default()), ("", 0., Default::default())],
            |b| b.samples(t.parameters.as_deref()),
        );
        let overlay = Overlay::new(&store,t.graph_source.as_deref(),sources[1],end);
        let mut folded = if let Some(g) = t.graph_source.as_ref().filter(|_| blend.is_some_and(|b| b.layers.is_some())) {
            let mut sample = |k| composite::Fold::sample(&store,g,t.parameters.as_deref(),t.position,end,&mut work,Some((span,k)));
            Some([sample(0)?,sample(1)?])
        } else { None };
        let inputs = sources.into_iter().chain(blend.into_iter().flat_map(|b| b.composite_inputs()));
        for (layer,(source, influence, window)) in inputs.enumerate() {
            let above = overlay.as_ref().filter(|_| layer==0);
            let base = overlay.as_ref().filter(|_| layer==1).and_then(|o| o.base);
            let parent_times = times;
            if influence == 0. {
                continue;
            }
            let Some(clip) = store.animation_clips.get(source) else {
                continue;
            };
            let full = clip["length"].as_f64().unwrap_or(end);
            let times = if let Some(g) = t.graph_source.as_ref().filter(|_| end > 0.) {
                let duration = window.duration(full);
                if window.once() {
                    let current = g.elapsed(window, t.position, end, duration);
                    if current >= duration || current < 0. {
                        [g.sample_time(window, t.position, end, duration); 2]
                    } else {
                        // Differentiate the actual motion, not the jump back to rest.
                        let next = g.elapsed(window, t.position + span, end, duration);
                        [current, next.clamp(0., duration)]
                    }
                } else if g.independent() && duration > 0. {
                    // Different inputs can reach a seam at different moments.
                    // Estimate velocity on one side, never across the pose reset.
                    let position = g.sample_time(window, t.position, end, duration);
                    let span = span * g.child_rate(window);
                    let a = (position + span.min(0.)).clamp(0., (duration - span.abs()).max(0.));
                    let z = (a + span.abs()).min(duration);
                    if span < 0. { [z, a] } else { [a, z] }
                } else {
                    times.map(|time| g.sample_time(window, time, end, duration))
                }
            } else {
                times
            };
            let times = times.map(|time| window.time(time, full));
            for channel in &clip.poses().channels {
                work += 1;
                if work > 65536 {
                    return Err(err("ApplyJointVelocities exceeds channel limit"));
                }
                let [.., a, b] = channel.path.as_slice() else {
                    continue;
                };
                let mask = t.graph_source.as_ref().map_or(1., |g| if above.is_some() || folded.is_some() {
                    g.output_mask(b)
                } else { g.mask_weight(window,b) });
                if base.is_some_and(|clip| clip.poses().channels.binary_search_by(|c| c.path.cmp(&channel.path)).is_ok()) {
                    continue;
                }
                if mask == 0. { continue; }
                let explicit = t.targets.as_ref().and_then(|m| m.get(b));
                let targets = if let Some(id) = explicit {
                    by_id.get(id.as_ref())
                } else {
                    by_path.get(a).and_then(|v| v.get(b))
                };
                let Some(targets) = targets else { continue };
                work += targets.len();
                if work > 65536 {
                    return Err(err("ApplyJointVelocities exceeds channel limit"));
                }
                let mut poses = [None, None];
                if let Some(f) = &mut folded {
                    let pair = f.each_mut().map(|sample| sample.joints.remove(&channel.path));
                    if pair.iter().all(Option::is_none) { continue; }
                    poses = pair.map(|p| {
                        let (frame,weight) = p.unwrap_or_else(|| (identity(),0.));
                        Some((CFrameValue::new(frame.position.map(|x| x*scale),frame.rotation),weight))
                    });
                }
                for &index in targets {
                    if explicit.is_none() && channel.path.len() > 2 {
                        let paths = ancestors.get_or_init(|| ancestry(ctx, graph, joints));
                        if paths[index]
                            .iter()
                            .zip(channel.path.iter().rev().skip(2))
                            .any(|(actual, requested)| actual != requested)
                        {
                            continue;
                        }
                    }
                    for (k, time) in times.into_iter().enumerate() {
                        if poses[k].is_none() {
                            let (mut pose, weight) = channel.sample(time)?;
                            if base.is_some() {
                                let extra = std::mem::replace(&mut pose,identity());
                                Overlay::delta(&mut pose,&extra,influence)?;
                            }
                            let weight = above.map_or(Ok(weight),|o| o.joint(&channel.path,parent_times[k],&mut pose,weight))?;
                            if scale != 1. {
                                pose = CFrameValue::new(
                                    pose.position.map(|v| v * scale),
                                    pose.rotation,
                                );
                            }
                            poses[k] = Some((pose, weight));
                        }
                        let (pose, weight) = poses[k].as_ref().unwrap();
                        samples[index][k].push(Contribution {
                            priority: if t.priority == 1000 { -1 } else { t.priority },
                            weight: weight * t.weight * (if base.is_some() { 1. } else { influence }) * mask,
                            frame: pose.clone(),
                        });
                    }
                }
            }
        }
    }
    for (joint, poses) in joints.iter_mut().zip(samples) {
        joint.samples = poses;
    }
    Ok(dt)
}

fn transfer(lua: &Lua, ctx: &WorldRef, mut j: Joint, dt: f64) -> mlua::Result<()> {
    if j.samples[0].is_empty() {
        return Ok(());
    }
    let parent = frame(ctx, &j.parent, "CFrame")?;
    let base = movement::compose(&parent, &frame(ctx, &j.id, "C0")?);
    let offset = movement::inverse(&frame(ctx, &j.id, "C1")?);
    let local = |s: &mut [Contribution]| -> mlua::Result<_> {
        Ok(movement::compose(
            &movement::compose(&base, &blend(s)?),
            &offset,
        ))
    };
    let a = local(&mut j.samples[0])?;
    let b = local(&mut j.samples[1])?;
    let delta = movement::compose(&b, &movement::inverse(&a));
    let [x, y, z, w] = cframe::matrix_quat(delta.rotation)?;
    let sine = (x * x + y * y + z * z).sqrt();
    let rate = if sine < 1e-14 {
        0.
    } else {
        2. * sine.atan2(w.abs()) * w.signum() / (dt * sine)
    };
    let relative = [x * rate, y * rate, z * rate];
    let linear = geometry::current_motion_or_zero(ctx, &j.source, "AssemblyLinearVelocity")?;
    let angular = geometry::current_motion_or_zero(ctx, &j.source, "AssemblyAngularVelocity")?;
    let position = frame(ctx, &j.child, "CFrame")?.position;
    let child_center = geometry::assembly_center_for_motion(ctx, &j.target).unwrap_or(position);
    let parent_center =
        geometry::assembly_center_for_motion(ctx, &j.source).unwrap_or(parent.position);
    let inherited = cross(angular, sub(child_center, parent_center));
    let spin = cross(relative, sub(child_center, position));
    let dv = sub(b.position, a.position);
    let velocity: V = std::array::from_fn(|i| linear[i] + inherited[i] + dv[i] / dt + spin[i]);
    let omega: V = std::array::from_fn(|i| angular[i] + relative[i]);
    if velocity
        .iter()
        .chain(omega.iter())
        .any(|v| !v.is_finite() || v.abs() > f32::MAX as f64)
    {
        return Err(err("ApplyJointVelocities produced non-finite velocity"));
    }
    movement::set_linear_velocity_vec(lua, ctx, &j.target, velocity)?;
    world::set_property(
        lua,
        ctx,
        &j.target,
        "AssemblyAngularVelocity",
        json!({"$vector3":omega}),
    )
}

pub(crate) fn apply(
    lua: &Lua,
    ctx: &WorldRef,
    animator: &str,
    args: MultiValue,
) -> mlua::Result<MultiValue> {
    let Some(Value::Table(motors)) = args.front() else {
        return Err(err("ApplyJointVelocities expects an array of Motor6Ds"));
    };
    let count = motors.raw_len();
    if count > 4096 {
        return Err(err("ApplyJointVelocities exceeds 4096 motors"));
    }
    let mut ids = Vec::with_capacity(count);
    for i in 1..=count {
        let id = world::instance_id_in(&motors.raw_get::<Value>(i)?, ctx)
            .filter(|id| world::is_a(ctx, id, "Motor6D"))
            .ok_or_else(|| err("ApplyJointVelocities expects an array of Motor6Ds"))?;
        ids.push(id);
    }
    // Validate the array even with no clip. An idle animator doesn't need
    // to inspect any physical assembly or materialize the joint graph.
    if ids.is_empty()
        || !lua.app_data_ref::<Store>().is_some_and(|store| {
            store.tracks.iter().any(|t| {
                let t = t.borrow();
                t.animator == animator
                    && t.active
                    && t.weight > 0.
                    && t.clip_ids()
                        .any(|id| store.animation_clips.contains_key(id))
            })
        })
    {
        return Ok(MultiValue::new());
    }
    let graph = joint_graph::Graph::build(ctx, joint_graph::Scope::Rigid)?;
    let mut roots = HashMap::new();
    let mut joints = Vec::new();
    for id in ids {
        if graph
            .edge(&id)
            .is_some_and(|edge| edge.active && edge.rigid)
        {
            continue;
        }
        let (Some(parent), Some(child)) =
            (endpoint(ctx, &id, "Part0"), endpoint(ctx, &id, "Part1"))
        else {
            continue;
        };
        let (Some(source), Some(target)) = (
            assembly(ctx, &graph, &mut roots, &parent)?,
            assembly(ctx, &graph, &mut roots, &child)?,
        ) else {
            continue;
        };
        if source == target
            || world::get_property(ctx, &target, "Anchored")?.as_bool() == Some(true)
        {
            continue;
        }
        joints.push(Joint {
            id,
            parent,
            child,
            source,
            target,
            samples: Default::default(),
        });
    }
    drop(roots);
    if !joints.is_empty() {
        let dt = sample(lua, ctx, animator, &mut joints, &graph)?;
        drop(graph);
        for j in joints {
            transfer(lua, ctx, j, dt)?;
        }
    }
    Ok(MultiValue::new())
}
