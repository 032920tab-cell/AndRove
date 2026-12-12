//! Joint offsets move a rooted branch; motor targets wait for the simulation phase.
use super::*;
use crate::rust_host::joint_graph::{Graph, Scope};
use sha2::Digest;

#[path = "joint_animation.rs"]
mod animation;
#[path = "joint_pose_received.rs"]
mod received;
#[path = "joint_pose_replay.rs"]
mod replay;
#[path = "joint_pose_solver.rs"]
mod solver;
#[path = "joint_pose_state.rs"]
mod state;
pub(crate) use animation::apply as animate;
pub(crate) use received::{before_received, received};
pub(crate) use replay::replay;
use solver::{Edits, Prepared, Transforms};
use state::{activations, finish, motor_field, motor_state, state, MOTOR};
pub(crate) use state::{preserve_received, received_property, received_property_ref, received_revision, remember_received_motor};

/// Keep the cached connectivity graph aligned with script and received
/// topology edits. Position/CFrame updates deliberately do not invalidate it.
pub(crate) fn changed(lua: &Lua, ctx: &WorldRef, id: &str, key: &str) -> mlua::Result<()> {
    if matches!(
        key,
        "Parent"
            | "Anchored"
            | "Enabled"
            | "Part0"
            | "Part1"
            | "Attachment0"
            | "Attachment1"
            | "Mode"
            | "RelativeTo"
            | "IsKinematic"
    ) {
        // A GUI or effect subtree holds no part or joint (see `leaf_instance`).
        crate::rust_host::joint_graph::invalidate_unless_leaf(ctx, id);
    }
    state::changed(lua, ctx, id, key)
}

const LIMIT: usize = 4096;

// These targets share a frame batch. Only Motor6D has writable C0/C1;
// AnimationConstraint uses live sockets and only drives a kinematic link.
fn animated(ctx: &WorldRef, id: &str) -> bool {
    matches!(ctx.borrow().nodes.class_name(id), Some("Motor6D" | "AnimationConstraint"))
}
fn drives_pose(ctx: &WorldRef, id: &str) -> bool {
    let w = ctx.borrow();
    match w.nodes.class_name(id) {
        Some("AnimationConstraint") => world::get_property_from_world(&w, id, "IsKinematic")
            .is_ok_and(|v| v == Json::Bool(true)),
        Some(class) => !crate::rust_host::joint_graph::offset_joint(class)
            && crate::rust_host::joint_graph::rigid_class(class),
        None => false,
    }
}

fn joint(ctx: &WorldRef, id: &str) -> bool {
    ctx.borrow().nodes.get(id).is_some_and(|n| {
        !crate::rust_host::joint_graph::offset_joint(&n.class_name)
            && crate::rust_host::joint_graph::rigid_class(&n.class_name)
    })
}
fn ack_edges(state: &Rc<RefCell<state::State>>, graph: &Graph, ids: &HashSet<String>) {
    let mut state = state.borrow_mut();
    for edge in &graph.edges {
        if !ids.contains(&edge.id) {
            continue;
        }
        if edge.active && !crate::rust_host::joint_graph::offset_joint(&edge.class) {
            state.active.insert(
                edge.id.clone(),
                (edge.a.clone().unwrap(), edge.b.clone().unwrap()),
            );
        } else {
            state.active.remove(&edge.id);
        }
    }
}
/// Roblox (checked on a server): C0, C1 and Transform writes on a destroyed
/// joint succeed and read back; nothing is attached any more, so the value is
/// just kept (Blox Fruits animates joints it has already destroyed).
fn store_detached_joint(ctx: &WorldRef, id: &str, key: &str, value: Frame) -> mlua::Result<bool> {
    {
        let world = ctx.borrow();
        if world.nodes.is_live(id) || !world.nodes.contains_key(id) {
            return Ok(false);
        }
    }
    world::set_engine_property(ctx, id, key, value.json(), None)?;
    Ok(true)
}
fn offset(lua: &Lua, ctx: &WorldRef, id: &str, key: &str, target: Frame) -> mlua::Result<()> {
    if store_detached_joint(ctx, id, key, target)? {
        return Ok(());
    }
    live(ctx, id)?;
    if frame(ctx, id, key).is_ok_and(|old| old == target) {
        return Ok(());
    }
    let graph = Graph::build(ctx, Scope::Rigid)?;
    let fields = serde_json::Map::from_iter([(key.into(), target.json())]);
    let edits = Edits::from([(id.into(), fields.clone())]);
    let mut prepared = solver::prepare(ctx, &graph, &edits, Transforms::Applied, &HashSet::new())?;
    let mut affected = prepared.members.clone();
    affected.push(id.into());
    let command = if world::uses_actor_namespace(ctx) {
        Some(
            json!({"kind":"joint_offset","id":id,"key":key,"target":target.json(),
            "fingerprint":solver::fingerprint(ctx,&graph,&[id.into()],&prepared.members,true)?,"affected":affected}),
        )
    } else {
        None
    };
    prepared.writes.push(world::PoseWrite {
        id: id.into(),
        fields,
    });
    let changes = world::apply_pose_command(ctx, &prepared.writes, false, command)?;
    ack_edges(&state(lua, ctx)?, &graph, &HashSet::from([id.into()]));
    world::pose_events(lua, ctx, changes)
}
fn target(lua: &Lua, ctx: &WorldRef, id: &str, target: Frame) -> mlua::Result<()> {
    if store_detached_joint(ctx, id, "Transform", target)? {
        return Ok(());
    }
    live(ctx, id)?;
    let state = state(lua, ctx)?;
    if state.borrow().pending.len() >= LIMIT && !state.borrow().pending.contains(id) {
        return Err(err("motor target batch exceeds 4096 joints"));
    }
    let prior = motor_state(ctx, id);
    let old = world::get_property(ctx, id, "Transform").unwrap_or(Json::Null);
    if prior.is_none() && Frame::decode(&old).is_ok_and(|cf| cf == target) {
        return Ok(());
    }
    let applied = prior
        .as_ref()
        .and_then(|v| v.get("applied"))
        .cloned()
        .unwrap_or(old);
    let command = if world::uses_actor_namespace(ctx) {
        let graph = Graph::build(ctx, Scope::Rigid)?;
        Some(
            json!({"kind":"joint_target","id":id,"target":target.json(),"affected":[id],
            "fingerprint":solver::fingerprint(ctx,&graph,&[id.into()],&[],false)?}),
        )
    } else {
        None
    };
    let changes = world::apply_pose_command(
        ctx,
        &[world::PoseWrite {
            id: id.into(),
            fields: serde_json::Map::from_iter([("Transform".into(), target.json())]),
        }],
        false,
        command,
    )?;
    ctx.borrow_mut()
        .nodes
        .get_mut(id)
        .unwrap()
        .properties
        .insert(
            MOTOR.into(),
            json!({"applied":applied,"pending":true,"source":0}),
        );
    state.borrow_mut().pending.insert(id.into());
    world::pose_events(lua, ctx, changes)
}
fn set(lua: &Lua, ctx: &WorldRef, id: &str, key: &str, value: Value) -> mlua::Result<bool> {
    // Roblox (checked) takes a NaN or infinite C0/C1/Transform without error;
    // the joint keeps its last usable offset here.
    if let Ok(cf) = cframe_arg(&value) {
        if cf.position.iter().chain(cf.rotation.iter()).any(|v| !v.is_finite() || v.abs() > f32::MAX as f64)
            && (key == "Transform" || joint(ctx, id))
        {
            return Ok(true);
        }
    }
    if key == "Transform" {
        if !animated(ctx, id) {
            return Ok(false);
        }
        target(lua, ctx, id, Frame::from_cf(&cframe_arg(&value)?)?)?;
    } else {
        if !joint(ctx, id) {
            return Ok(false);
        }
        offset(lua, ctx, id, key, Frame::from_cf(&cframe_arg(&value)?)?)?;
    }
    Ok(true)
}
fn report(ctx: &WorldRef, ids: &HashSet<String>, error: mlua::Error) {
    let mut ids = ids.iter().cloned().collect::<Vec<_>>();
    ids.sort();
    let mut w = ctx.borrow_mut();
    let rows = w
        .effects
        .entry("joint_pose_errors")
        .or_insert_with(|| json!([]));
    if let Some(rows) = rows.as_array_mut() {
        if rows.len() >= 128 {
            rows.remove(0);
        }
        rows.push(json!({"operation":"joint_pose_batch","joints":ids,"error":error.to_string()}));
    }
}
fn batch(ctx: &WorldRef, graph: &Graph, ids: &HashSet<String>) -> mlua::Result<Prepared> {
    let edits = ids
        .iter()
        .filter(|id| drives_pose(ctx, id))
        .map(|id| (id.clone(), serde_json::Map::new()))
        .collect();
    solver::prepare(ctx, graph, &edits, Transforms::Targets, &HashSet::new())
}
pub(crate) fn flush(lua: &Lua, ctx: &WorldRef) -> mlua::Result<()> {
    let state = state(lua, ctx)?;
    if !state.borrow().dirty && state.borrow().pending.is_empty() {
        return Ok(());
    }
    let graph = Graph::build(ctx, Scope::Rigid)?;
    let mut ids = state.borrow().pending.clone();
    ids.extend(activations(&mut state.borrow_mut(), &graph));
    if ids.is_empty() {
        return Ok(());
    }
    let result = (|| {
        let prepared = batch(ctx, &graph, &ids)?;
        let command = if world::uses_actor_namespace(ctx) {
            let mut keys = ids.iter().cloned().collect::<Vec<_>>();
            keys.sort();
            let mut affected = prepared.members.clone();
            affected.extend(keys.iter().cloned());
            Some(
                json!({"kind":"joint_flush","joints":keys,"affected":affected,
                "fingerprint":solver::fingerprint(ctx,&graph,&keys,&[],false)?}),
            )
        } else {
            None
        };
        let changes = world::apply_pose_command(ctx, &prepared.writes, false, command)?;
        finish(ctx, &state, &ids, true);
        world::pose_events(lua, ctx, changes)
    })();
    if let Err(error) = result {
        finish(ctx, &state, &ids, false);
        report(ctx, &ids, error);
    }
    Ok(())
}

/// The parts a Position/Orientation write on the assembly root `id` carries:
/// everything rigidly joined beyond each kinematic AnimationConstraint on it.
fn carried_by_animation_constraints(ctx: &WorldRef, graph: &Graph, id: &str) -> mlua::Result<Vec<String>> {
    let mut carried = Vec::new();
    let mut seen = HashSet::from([id.to_owned()]);
    let mut queue = VecDeque::new();
    let kinematic = |edge: &crate::rust_host::joint_graph::Edge| {
        edge.class == "AnimationConstraint" && edge.active && edge.rigid
    };
    if !graph.incident.get(id).into_iter().flatten().any(|index| kinematic(&graph.edges[*index]))
        || graph.root(ctx, id)?.as_deref() != Some(id)
    {
        return Ok(carried);
    }
    for index in graph.incident.get(id).into_iter().flatten() {
        let edge = &graph.edges[*index];
        if kinematic(edge) {
            if let Some(b) = [&edge.a, &edge.b].into_iter().flatten().find(|p| p.as_str() != id) {
                if seen.insert(b.clone()) {
                    queue.push_back(b.clone());
                }
            }
        }
    }
    while let Some(part) = queue.pop_front() {
        if carried.len() >= LIMIT {
            return Err(err("joint rebase exceeds 4096 parts"));
        }
        let anchored = world::get_property(ctx, &part, "Anchored").ok().and_then(|v| v.as_bool()) != Some(false);
        if !anchored {
            carried.push(part.clone());
        }
        for index in graph.incident.get(&part).into_iter().flatten() {
            let edge = &graph.edges[*index];
            if !edge.active || !edge.rigid {
                continue;
            }
            for other in edge.a.iter().chain(edge.b.iter()) {
                if seen.insert(other.clone()) {
                    queue.push_back(other.clone());
                }
            }
        }
    }
    Ok(carried)
}
/// Position/angle setters move one part and rebase its incident offsets.
pub(crate) fn rebase(
    lua: &Lua,
    ctx: &WorldRef,
    id: &str,
    target: &CFrameValue,
) -> mlua::Result<bool> {
    let graph = Graph::build(ctx, Scope::Rigid)?;
    let next = Frame::from_cf(target)?;
    let mut writes = Vec::new();
    if let Some(write) = solver::part_write(ctx, id, next) {
        writes.push(write);
    } else {
        return Ok(true);
    }
    let mut ids = Vec::new();
    let mut members = HashSet::from([id.to_owned()]);
    // Parts held to the assembly root by kinematic AnimationConstraints keep
    // their place relative to it, so moving the root carries them (and what is
    // joined to them) instead of rebasing (Roblox, checked on a server:
    // HumanoidRootPart.Position on an R15 rig with the avatar joint upgrade
    // moves the whole body; a Weld to the root is rebased and its part stays;
    // UpperTorso.Position, not the root, moves only the UpperTorso).
    let carried = carried_by_animation_constraints(ctx, &graph, id)?;
    if !carried.is_empty() {
        let delta = next.mul(frame(ctx, id, "CFrame")?.inv())?;
        for part in &carried {
            if let Some(write) = solver::part_write(ctx, part, delta.mul(frame(ctx, part, "CFrame")?)?) {
                writes.push(write);
            }
            members.insert(part.clone());
        }
    }
    for index in graph.incident.get(id).into_iter().flatten() {
        let edge = &graph.edges[*index];
        if let Some(error) = &edge.error {
            return Err(err(format!("joint rebase unavailable: {error}")));
        }
        if !edge.active || crate::rust_host::joint_graph::offset_joint(&edge.class) {
            continue;
        }
        // A joint between the part and a part it carries keeps its offset.
        if edge.a.iter().chain(edge.b.iter()).any(|p| carried.contains(p)) {
            continue;
        }
        let key = if edge.a.as_deref() == Some(id) {
            "C0"
        } else {
            "C1"
        };
        let offset = next
            .inv()
            .mul(frame(ctx, id, "CFrame")?)?
            .mul(frame(ctx, &edge.id, key)?)?;
        writes.push(world::PoseWrite {
            id: edge.id.clone(),
            fields: serde_json::Map::from_iter([(key.into(), offset.json())]),
        });
        ids.push(edge.id.clone());
        members.extend(edge.a.iter().cloned());
        members.extend(edge.b.iter().cloned());
    }
    let members = members.into_iter().collect::<Vec<_>>();
    let command = if world::uses_actor_namespace(ctx) {
        let affected = writes.iter().map(|w| w.id.clone()).collect::<Vec<_>>();
        Some(
            json!({"kind":"joint_rebase","id":id,"target":next.json(),"joints":ids,"members":members,"affected":affected,
            "fingerprint":solver::fingerprint(ctx,&graph,&ids,&members,true)?}),
        )
    } else {
        None
    };
    let movement = character_transform::prepare_batch(lua, ctx, &writes)?;
    let changes = world::apply_pose_command(ctx, &writes, false, command)?;
    for movement in movement { queue_intent(lua, ctx, movement)?; }
    world::pose_events(lua, ctx, changes)?;
    Ok(true)
}
pub(crate) fn install(lua: &Lua, ctx: &WorldRef) -> mlua::Result<()> {
    // Existing received poses are authoritative. Only later registrations snap.
    state(lua, ctx)?;
    for key in ["C0", "C1", "Transform"] {
        world::register_keyed_setter(ctx, key, set);
    }
    Ok(())
}
