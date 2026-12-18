//! Public IKControl queries and an animator pass for articulated rigs.
//! Work on a temporary pose; joint_animation commits it with the other channels.
use super::*;
use movement::{compose as mul, inverse as inv};
use std::collections::HashMap;
type Point = [f64; 3];
type Pose = CFrameValue;
type Poses = BTreeMap<String, Pose>;
const MAX_CONTROLS: usize = 128;
const MAX_LINKS: usize = 128;
const EPS: f64 = 1e-8;

#[derive(Default)]
pub(super) struct Results {
    controls: HashMap<String, Solved>,
    rest: Poses,
}
impl Results {
    pub(super) fn rest(&self, id: &str) -> Option<Pose> {
        self.rest.get(id).cloned()
    }
}
struct Solved {
    rig: Rc<Rig>,
    root: String,
    end: String,
    target: String,
    nodes: Vec<Pose>,
    raw: Pose,
    smooth: Pose,
    velocity: [f64; 7],
    time: f64,
}
struct Link {
    joint: Rc<str>,
    parent: String,
    bone: bool,
    socket: bool,
}
// Compute this reverse index only for IK or explicit part targets. The
// animator cache already invalidates it on hierarchy or joint endpoint edits.
pub(super) struct Links(HashMap<String, Option<Link>>);
fn reference(ctx: &WorldRef, id: &str, key: &str) -> Option<String> {
    let id = world::ref_id(&world::get_property(ctx, id, key).ok()?)?;
    ctx.borrow().nodes.is_live(&id).then_some(id)
}
fn read(ctx: &WorldRef, id: &str, key: &str) -> Option<Pose> {
    let value = world::get_property(ctx, id, key).ok()?;
    let cf = movement::cframe_from_json_lenient(&value).ok()?;
    valid(&cf).then_some(cf)
}
fn valid(cf: &Pose) -> bool {
    cf.rotation_known
        && cf.position.iter().all(|v| v.is_finite() && v.abs() <= 1e8)
        && cf
            .rotation
            .iter()
            .all(|v| v.is_finite() && v.abs() <= 1.001)
}
fn truth(ctx: &WorldRef, id: &str, key: &str) -> bool {
    world::get_property(ctx, id, key)
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}
fn number(ctx: &WorldRef, id: &str, key: &str, fallback: f64) -> f64 {
    world::get_property(ctx, id, key)
        .ok()
        .and_then(|v| v.as_f64())
        .filter(|n| n.is_finite())
        .unwrap_or(fallback)
}
fn parent(ctx: &WorldRef, id: &str) -> Option<String> {
    ctx.borrow().nodes.live_parent(id)
}
fn links(ctx: &WorldRef, rig: &Rig) -> Links {
    let mut map = HashMap::<String, Option<Link>>::new();
    for id in rig.bindings.values().flat_map(|row| row.values()).flatten() {
        let bone = world::is_a(ctx, id, "Bone");
        let socket = world::is_a(ctx, id, "AnimationConstraint");
        let (a, b) = if bone {
            (parent(ctx, id), Some(id.to_string()))
        } else if socket {
            let endpoint = |key, driving| {
                socket_endpoint(ctx, reference(ctx, id, key)?, driving, |_, _| Some(()))
            };
            (endpoint("Attachment0", true), endpoint("Attachment1", false))
        } else {
            (reference(ctx, id, "Part0"), reference(ctx, id, "Part1"))
        };
        let (Some(parent), Some(child)) = (a, b) else {
            continue;
        };
        let link = Link {
            parent,
            joint: id.clone(),
            bone,
            socket,
        };
        // A socket may have both a bone path and a body path. Only two
        // distinct incoming joints make a parent ambiguous.
        map.entry(child)
            .and_modify(|entry| {
                if entry.as_ref().is_some_and(|l| l.joint != *id) {
                    *entry = None
                }
            })
            .or_insert(Some(link));
    }
    Links(map)
}

pub(super) fn incoming<'a>(ctx: &WorldRef, rig: &'a Rig, id: &str) -> Option<&'a Rc<str>> {
    let map = &rig.ik_links.get_or_init(|| links(ctx, rig)).0;
    Some(&map.get(id)?.as_ref()?.joint)
}

fn animator(ctx: &WorldRef, id: &str) -> Option<String> {
    let controller = parent(ctx, id)?;
    if !matches!(
        ctx.borrow().nodes.class_name(&controller),
        Some("Humanoid" | "AnimationController")
    ) {
        return None;
    }
    world::children(ctx, &controller)
        .into_iter()
        .find(|child| world::is_a(ctx, child, "Animator"))
}

struct Segment<'a> {
    link: &'a Link,
    c0: Pose,
    c1: Pose,
    base: Pose,
}
struct Chain<'a> {
    root: String,
    end: String,
    target: String,
    // Includes the offset to an optional Attachment selected as the end.
    grip: Pose,
    root_joint: Option<Segment<'a>>,
    joints: Vec<Segment<'a>>,
    nodes: Vec<Pose>,
}
// The pose batch has not been committed yet. Include this frame's animation
// and pending releases, but preserve intervening script edits.
fn pending_pose(ctx: &WorldRef, id: &str, store: &Store, desired: &Poses) -> Option<Pose> {
    if let Some(v) = desired.get(id) {
        return Some(v.clone());
    }
    let prev = &store.animation_poses;
    if prev.owned.binary_search_by(|(key, _)| key.as_str().cmp(id))
        .is_ok_and(|i| current_is(ctx, id, &prev.owned[i].1))
    {
        return Some(prev.ik.rest(id).unwrap_or_else(identity));
    }
    read(ctx, id, "Transform")
}

fn socket_offset(ctx: &WorldRef, id: String, batch: Option<(&Store, &Poses)>) -> Option<(String, Pose)> {
    let mut offset = identity();
    let owner = socket_endpoint(ctx, id, batch.is_none(), |node, bone| {
        let mut frame = read(ctx, node, "CFrame")?;
        if bone {
            let (store, desired) = batch?;
            frame = mul(&frame, &pending_pose(ctx, node, store, desired)?);
        }
        offset = mul(&frame, &offset);
        valid(&offset).then_some(())
    })?;
    Some((owner, offset))
}

// A target, pole or chain parent can sit on a separate animated branch.
// Resolve its entire bone path before the batch is written to the world.
fn part_pose(ctx: &WorldRef, id: &str, store: &Store, desired: &Poses) -> Option<Pose> {
    if world::is_a(ctx, id, "Attachment") {
        return movement::animated_frame(ctx, id, |node| pending_pose(ctx, node, store, desired))
            .filter(valid);
    }
    movement::spatial_frame(ctx, id).filter(valid)
}
impl<'a> Segment<'a> {
    fn new(ctx: &WorldRef, link: &'a Link, store: &Store, desired: &Poses) -> Option<Self> {
        let id = &*link.joint;
        if !link.bone && !truth(ctx, id, "Enabled") {
            return None;
        }
        let (c0, c1) = if link.bone {
            (read(ctx, id, "CFrame")?, identity())
        } else if link.socket {
            let (_, c0) = socket_offset(ctx, reference(ctx, id, "Attachment0")?, None)?;
            let (_, c1) = socket_offset(ctx, reference(ctx, id, "Attachment1")?, Some((store, desired)))?;
            (c0, c1)
        } else {
            (read(ctx, id, "C0")?, read(ctx, id, "C1")?)
        };
        let base = pending_pose(ctx, id, store, desired).unwrap_or_else(identity);
        Some(Self { link, c0, c1, base })
    }
    fn relative(&self) -> Pose {
        mul(&mul(&self.c0, &self.base), &inv(&self.c1))
    }
    fn transform(&self, relative: &Pose) -> Pose {
        mul(&mul(&inv(&self.c0), relative), &self.c1).to_f32()
    }
}
fn resolve<'a>(
    ctx: &WorldRef,
    id: &str,
    rig: &'a Rig,
    store: &Store,
    desired: &Poses,
) -> Option<Chain<'a>> {
    let root = reference(ctx, id, "ChainRoot")?;
    let end = reference(ctx, id, "EndEffector")?;
    let target = reference(ctx, id, "Target")?;
    if !world::is_a(ctx, &root, "BasePart") && !world::is_a(ctx, &root, "Bone") {
        return None;
    }
    let index = &rig.ik_links.get_or_init(|| links(ctx, rig)).0;
    let mut current = end.clone();
    let mut grip = read(ctx, id, "EndEffectorOffset").unwrap_or_else(identity);
    if world::is_a(ctx, &end, "Attachment") && !world::is_a(ctx, &end, "Bone") {
        let (owner, offset) = socket_offset(ctx, current, None)?;
        current = owner;
        grip = mul(&offset, &grip);
    } else if world::is_a(ctx, &end, "Motor6D") {
        current = reference(ctx, &end, "Part1")?;
    }
    let mut joints = Vec::new();
    while current != root {
        if joints.len() >= MAX_LINKS {
            return None;
        }
        let link = index.get(&current)?.as_ref()?;
        joints.push(Segment::new(ctx, link, store, desired)?);
        current = link.parent.clone();
    }
    let root_joint = index
        .get(&root)
        .and_then(Option::as_ref)
        .and_then(|link| Segment::new(ctx, link, store, desired));
    if joints.is_empty() && root_joint.is_none() {
        return None;
    }
    let root_pose = if let Some(s) = &root_joint {
        mul(&part_pose(ctx, &s.link.parent, store, desired)?, &s.relative())
    } else {
        part_pose(ctx, &root, store, desired)?
    };
    joints.reverse();
    let mut nodes = Vec::with_capacity(joints.len() + 1);
    nodes.push(root_pose);
    for segment in &joints {
        let next = mul(nodes.last()?, &segment.relative());
        if !valid(&next) {
            return None;
        }
        nodes.push(next);
    }
    Some(Chain {
        root,
        end,
        target,
        grip,
        root_joint,
        joints,
        nodes,
    })
}

fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}
fn step(a: Point, d: Point, t: f64) -> Point {
    std::array::from_fn(|i| a[i] + d[i] * t)
}
fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn length(a: Point) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: Point, fallback: Point) -> Point {
    let d = length(a);
    if d > EPS {
        a.map(|v| v / d)
    } else {
        fallback
    }
}
fn perpendicular(axis: Point) -> Point {
    let v = if axis[1].abs() < 0.9 {
        [0., 1., 0.]
    } else {
        [1., 0., 0.]
    };
    unit(step(v, axis, -dot(v, axis)), [0., 0., 1.])
}
fn direction(axis: Point, hint: Point) -> Point {
    unit(step(hint, axis, -dot(hint, axis)), perpendicular(axis))
}
fn turn(cf: &mut Pose, a: Point, b: Point) {
    if length(a) <= EPS || length(b) <= EPS {
        return;
    }
    let a = unit(a, [1., 0., 0.]);
    let b = unit(b, a);
    let w = 1. + dot(a, b);
    let axis = if w < 1e-10 {
        perpendicular(a)
    } else {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    if let Ok(q) = cframe::quat_unit([axis[0], axis[1], axis[2], w]) {
        let rot = Pose::new([0.; 3], cframe::quat_matrix(q));
        cf.rotation = mul(&rot, cf).rotation;
    }
}
fn blend_pose(a: &Pose, b: &Pose, t: f64) -> Option<Pose> {
    if t <= 0. {
        return Some(a.clone());
    }
    if t >= 1. {
        return Some(b.clone());
    }
    Some(Pose::new(
        step(a.position, sub(b.position, a.position), t),
        cframe::slerp(a.rotation, b.rotation, t).ok()?,
    ))
}

// Closed-form critically damped spring. Align quaternion hemispheres so
// a turn through 180 degrees does not take the long way around.
fn smooth(
    previous: Option<&Solved>,
    target: &Pose,
    clock: f64,
    time: f64,
) -> Option<(Pose, [f64; 7])> {
    let Some(prev) = previous.filter(|_| time > EPS) else {
        return Some((target.clone(), [0.; 7]));
    };
    let dt = (clock - prev.time).max(0.);
    let w = 2. / time.max(1e-5);
    if w * dt > 50. {
        return Some((target.clone(), [0.; 7]));
    }
    let decay = (-w * dt).exp();
    let p = cframe::matrix_quat(prev.smooth.rotation).ok()?;
    let mut q = cframe::matrix_quat(target.rotation).ok()?;
    if p.iter().zip(q).map(|(a, b)| *a * b).sum::<f64>() < 0. {
        q = q.map(|v| -v)
    }
    let mut vel = prev.velocity;
    let mut evolve = |i: usize, x: f64, y: f64| {
        let delta = x - y;
        let v = vel[i] + w * delta;
        vel[i] = (vel[i] - w * v * dt) * decay;
        y + (delta + v * dt) * decay
    };
    let position = std::array::from_fn(|i| evolve(i, prev.smooth.position[i], target.position[i]));
    let rotation = cframe::quat_matrix(
        cframe::quat_unit(std::array::from_fn(|i| evolve(i + 3, p[i], q[i]))).ok()?,
    );
    Some((Pose::new(position, rotation), vel))
}
fn lengths(nodes: &[Pose]) -> Vec<f64> {
    nodes
        .windows(2)
        .map(|pair| length(sub(pair[1].position, pair[0].position)))
        .collect()
}

// Preserve the length of every link. Two-segment limbs have an exact
// solution. Use bounded forward/backward passes for longer spines and tails.
fn positions(nodes: &[Pose], target: Point, pole: Option<Point>) -> Vec<Point> {
    let mut points: Vec<_> = nodes.iter().map(|n| n.position).collect();
    let last = points.len() - 1;
    if last == 0 {
        return points;
    }
    let size = lengths(nodes);
    let total = size.iter().sum::<f64>();
    let origin = points[0];
    let goal = sub(target, origin);
    let d = length(goal);
    let axis = unit(goal, unit(sub(points[last], origin), [1., 0., 0.]));
    if d >= total - EPS || last == 1 {
        for i in 0..last {
            points[i + 1] = step(points[i], axis, size[i]);
        }
        return points;
    }
    let bend = direction(axis, sub(pole.unwrap_or(points[1]), origin));
    if last == 2 {
        let (a, b) = (size[0], size[1]);
        let reach = d.max((a - b).abs());
        let along = if reach > EPS {
            (a * a - b * b + reach * reach) / (2. * reach)
        } else {
            0.
        };
        let height = (a * a - along * along).max(0.).sqrt();
        points[1] = step(step(origin, axis, along), bend, height);
        points[2] = step(origin, axis, reach);
        return points;
    }
    // Seed a bend when the initial pose is perfectly straight. Otherwise
    // a target inside the reach sphere on that axis is a singular pose.
    if pole.is_some()
        || points.iter().all(|p| {
            let v = sub(*p, origin);
            length(step(v, axis, -dot(v, axis))) < 1e-5
        })
    {
        let mut dist = 0.;
        for i in 1..last {
            dist += size[i - 1];
            let f = dist / total;
            points[i] = step(
                step(origin, goal, f),
                bend,
                total * 0.35 * (f * std::f64::consts::PI).sin(),
            );
        }
    }

    for _ in 0..20 {
        points[last] = target;
        for i in (0..last).rev() {
            points[i] = step(
                points[i + 1],
                unit(sub(points[i], points[i + 1]), bend),
                size[i],
            );
        }
        points[0] = origin;
        for i in 0..last {
            points[i + 1] = step(
                points[i],
                unit(sub(points[i + 1], points[i]), axis),
                size[i],
            );
        }
        if length(sub(points[last], target)) < 1e-5 {
            break;
        }
    }
    points
}

impl Chain<'_> {
    fn solve(
        self,
        ctx: &WorldRef,
        id: &str,
        rig: Rc<Rig>,
        store: &Store,
        desired: &mut Poses,
        next: &mut Results,
    ) -> Option<Solved> {
        let mode = world::get_property(ctx, id, "Type").ok()?;
        let mode = mode["$enum"]["value"]
            .as_u64()
            .or_else(|| mode.as_u64())
            .unwrap_or(0);
        let weight = number(ctx, id, "Weight", 1.).clamp(0., 1.);
        let offset = read(ctx, id, "Offset").unwrap_or_else(identity);
        let goal = mul(&part_pose(ctx, &self.target, store, desired)?, &offset);
        let tip = self.nodes.last()?;
        let mut target = mul(&goal, &inv(&self.grip));
        match mode {
            1 => {
                // Position only: preserve the tip's orientation when
                // converting the selected grip point to an origin.
                target.rotation = tip.rotation;
                target.position = sub(
                    goal.position,
                    sub(mul(tip, &self.grip).position, tip.position),
                );
            }
            2 => target.position = tip.position,
            3 => target = goal,
            _ => {}
        }
        let raw = blend_pose(tip, &target, weight)?;
        let prev = store
            .animation_poses
            .ik
            .controls
            .get(id)
            .filter(|r| r.root == self.root && r.end == self.end && r.target == self.target);
        let (smoothed, velocity) =
            smooth(prev, &raw, store.clock, number(ctx, id, "SmoothTime", 0.05))?;
        if !valid(&raw) || !valid(&smoothed) {
            return None;
        }
        let mut nodes = self.nodes.clone();
        let last = nodes.len() - 1;
        if weight > 0. {
            if mode < 2 {
                let pole = reference(ctx, id, "Pole")
                    .and_then(|s| part_pose(ctx, &s, store, desired))
                    .map(|cf| cf.position);
                let points = positions(&nodes, smoothed.position, pole);
                for i in 0..last {
                    if i > 0 || self.root_joint.is_some() {
                        turn(
                            &mut nodes[i],
                            sub(self.nodes[i + 1].position, self.nodes[i].position),
                            sub(points[i + 1], points[i]),
                        );
                    }
                    nodes[i].position = points[i];
                }
                nodes[last].position = points[last];
            }
            if matches!(mode, 0 | 2) {
                nodes[last].rotation = smoothed.rotation
            }
            if mode == 3 {
                let grip = mul(tip, &self.grip);
                let forward = [-grip.rotation[2], -grip.rotation[5], -grip.rotation[8]];
                let mut turned = tip.clone();
                turn(&mut turned, forward, sub(smoothed.position, grip.position));
                nodes[last] = blend_pose(tip, &turned, weight)?;
            }
        }

        let mut edits = Vec::with_capacity(nodes.len());
        if weight > 0. {
            let root_frame = if let Some(s) = &self.root_joint {
                let parent = mul(&self.nodes[0], &inv(&s.relative()));
                Some((s, mul(&inv(&parent), &nodes[0])))
            } else {
                None
            };
            for (seg, rel) in root_frame.into_iter().chain(
                self.joints
                    .iter()
                    .zip(nodes.windows(2))
                    .map(|(s, pair)| (s, mul(&inv(&pair[0]), &pair[1]))),
            ) {
                let frame = seg.transform(&rel);
                if !valid(&frame) {
                    return None;
                }
                edits.push((seg, frame));
            }
        }
        for (segment, frame) in edits {
            let key = &*segment.link.joint;
            if !desired.contains_key(key) {
                next.rest.insert(key.to_string(), segment.base.clone());
            }
            desired.insert(key.to_string(), frame);
        }
        Some(Solved {
            rig,
            root: self.root,
            end: self.end,
            target: self.target,
            nodes,
            raw,
            smooth: smoothed,
            velocity,
            time: store.clock,
        })
    }
}

pub(super) fn evaluate(
    ctx: &WorldRef,
    store: &Store,
    targets: &mut Vec<(String, Pose)>,
    mut get_rig: impl FnMut(&str) -> Option<Rc<Rig>>,
) -> Results {
    let mut result = Results::default();
    let mut controls = {
        let w = ctx.borrow();
        if w.nodes.class_count(&["IKControl"]) == 0 {
            return result;
        }
        let (ids, _) = w
            .nodes
            .live_class_subset(&["IKControl"], MAX_CONTROLS, |id| truth(ctx, id, "Enabled"));
        ids.into_iter()
            .filter(|id| truth(ctx, id, "Enabled"))
            .map(|id| (number(ctx, id, "Priority", 0.) as i32, id.to_owned()))
            .collect::<Vec<_>>()
    };
    if controls.is_empty() {
        return result;
    }
    // Only active controls need random access and ordered insertions.
    // Move the blends, then restore the sorted slice for normal playback.
    let mut desired: Poses = targets.drain(..).collect();
    controls.sort_unstable();
    let mut remaining = 4096;
    for (_, id) in controls {
        let Some(animator) = animator(ctx, &id) else {
            continue;
        };
        let Some(rig) = get_rig(&animator) else {
            continue;
        };
        let Some(chain) = resolve(ctx, &id, &rig, store, &desired) else {
            continue;
        };
        if chain.nodes.len() > remaining {
            continue;
        }
        remaining -= chain.nodes.len();
        if let Some(value) = chain.solve(ctx, &id, rig.clone(), store, &mut desired, &mut result) {
            result.controls.insert(id, value);
        }
    }
    targets.extend(desired);
    result
}

// Before the first pass, or for a disabled control, inspect its current rig
// without writing anything. Reuse the previous solve only while its exact
// hierarchy, links and endpoint identities still match.
enum Query {
    Count,
    Length,
    Local,
    World,
    Raw,
    Smoothed,
}
fn query(
    lua: &Lua,
    ctx: &WorldRef,
    id: &str,
    args: MultiValue,
    query: Query,
) -> mlua::Result<MultiValue> {
    let index = if matches!(query, Query::Local | Query::World) {
        let n = number_value(
            args.front()
                .ok_or_else(|| err("IKControl node index expected"))?,
        )?;
        (n as usize).checked_sub(1)
    } else {
        None
    };
    let store = ensure_store(lua);
    let mut resolved = None;
    let rig = animator(ctx, id).and_then(|name| {
        let mut cache = store.animation_poses.rigs.borrow_mut();
        let cursor = ctx.borrow().nodes.sync_cursor();
        if cache.len() >= MAX_CONTROLS && !cache.contains_key(&name) {
            return super::rig(ctx, &name, &mut Vec::new(), &mut RigWatch::default())
                .ok()
                .flatten()
                .map(Rc::new);
        }
        // Several node queries in the same render pass need just one
        // endpoint verification, even on a rig with hundreds of joints.
        let hold = cache
            .get(&name)
            .is_some_and(|entry| entry.refs_checked == Some(cursor));
        cached_rig(ctx, &mut cache, &name, hold, cursor)
            .ok()
            .flatten()
    });
    if let Some(rig) = rig {
        let prior = store.animation_poses.ik.controls.get(id).filter(|p| {
            Rc::ptr_eq(&p.rig, &rig)
                && truth(ctx, id, "Enabled")
                && reference(ctx, id, "ChainRoot").as_deref() == Some(&*p.root)
                && reference(ctx, id, "EndEffector").as_deref() == Some(&*p.end)
                && reference(ctx, id, "Target").as_deref() == Some(&*p.target)
        });
        if let Some(s) = prior {
            return answer(lua, &query, index, Some(s));
        }
        let mut pose = Poses::new();
        if let Some(chain) = resolve(ctx, id, &rig, &store, &pose) {
            if !matches!(query, Query::Raw | Query::Smoothed) {
                let nodes = if part_pose(ctx, &chain.target, &store, &pose).is_some() {
                    &chain.nodes[..]
                } else {
                    &[]
                };
                return node_answer(lua, &query, index, nodes);
            }
            let mut temp = Results::default();
            resolved = chain.solve(ctx, id, rig.clone(), &store, &mut pose, &mut temp);
        }
    }
    answer(lua, &query, index, resolved.as_ref())
}

fn answer(
    lua: &Lua,
    q: &Query,
    index: Option<usize>,
    s: Option<&Solved>,
) -> mlua::Result<MultiValue> {
    let target = match q {
        Query::Raw => s.map(|s| s.raw.clone()),
        Query::Smoothed => s.map(|s| s.smooth.clone()),
        _ => return node_answer(lua, q, index, s.map_or(&[][..], |s| s.nodes.as_slice())),
    }
    .unwrap_or_else(identity);
    Ok(MultiValue::from_vec(vec![Value::UserData(
        cframe::new_userdata(lua, target.to_f32())?,
    )]))
}
fn node_answer(
    lua: &Lua,
    q: &Query,
    index: Option<usize>,
    nodes: &[Pose],
) -> mlua::Result<MultiValue> {
    let value = match q {
        Query::Count => Value::Integer(nodes.len().saturating_sub(1) as _),
        Query::Length => Value::Number(
            nodes
                .windows(2)
                .map(|p| length(sub(p[1].position, p[0].position)))
                .sum(),
        ),
        _ => {
            let frame = match q {
                Query::World => index.and_then(|i| nodes.get(i)).cloned(),
                Query::Local => index.and_then(|i| {
                    let frame = nodes.get(i)?;
                    Some(if i == 0 {
                        frame.clone()
                    } else {
                        mul(&inv(&nodes[i - 1]), frame)
                    })
                }),
                _ => None,
            }
            .unwrap_or_else(identity);
            Value::UserData(cframe::new_userdata(lua, frame.to_f32())?)
        }
    };
    Ok(MultiValue::from_vec(vec![value]))
}
pub(in crate::rust_host::playback) fn install(ctx: &WorldRef) {
    macro_rules! method {
        ($name:literal,$op:ident) => {
            world::register_method(ctx, "IKControl", $name, |lua, ctx, id, args| {
                query(lua, ctx, id, args, Query::$op)
            })
        };
    }
    method!("GetChainCount", Count);
    method!("GetChainLength", Length);
    method!("GetNodeLocalCFrame", Local);
    method!("GetNodeWorldCFrame", World);
    method!("GetRawFinalTarget", Raw);
    method!("GetSmoothedFinalTarget", Smoothed);
}
