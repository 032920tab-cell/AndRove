//! One-shot local Explosion effects, processed before the physics step.
use super::*;
use crate::rust_host::{joint_graph, signals};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct Fired {
    uid: u64,
    ages: HashMap<String, f64>,
}

pub(in crate::rust_host) fn step(lua: &Lua, ctx: &WorldRef, dt: f64) -> mlua::Result<()> {
    if ctx.borrow().nodes.static_class_count(&["Explosion"]) == 0 {
        lua.remove_app_data::<Fired>();
        return Ok(());
    }
    if world::uses_actor_namespace(ctx) {
        return Ok(());
    }
    let mut state = lua.remove_app_data::<Fired>().unwrap_or_default();
    let mut start = Vec::new();
    let mut expire = Vec::new();
    {
        let w = ctx.borrow();
        if state.uid != w.uid {
            state = Fired {
                uid: w.uid,
                ..Default::default()
            }
        }
        state.ages.retain(|id, _| w.nodes.is_live(id));
        for id in w.nodes.class_ids("Explosion") {
            // The host owns received effects. Never replay them on a snapshot.
            if w.nodes.server_owned(&id) != Some(false) || !world::in_data_model(&w, &id) {
                continue;
            }
            if let Some(age) = state.ages.get_mut(&id) {
                if *age < 3. {
                    *age += dt;
                    if *age >= 3. {
                        expire.push(id)
                    }
                }
            } else {
                state.ages.insert(id.clone(), 0.);
                start.push(id);
            }
        }
    }
    lua.set_app_data(state);
    for id in start {
        if let Some(root) =
            joint_graph::world_root(ctx, &id).filter(|r| world::is_a(ctx, r, "Workspace"))
        {
            detonate(lua, ctx, &id, &root)?;
        }
    }
    for id in expire {
        if ctx.borrow().nodes.is_live(&id) {
            world::set_property(lua, ctx, &id, "Parent", Json::Null)?;
        }
    }
    Ok(())
}

fn break_links(lua: &Lua, ctx: &WorldRef, parts: &HashSet<&str>) -> mlua::Result<()> {
    if parts.is_empty() {
        return Ok(());
    }
    let remove = {
        let w = ctx.borrow();
        let shields: HashSet<_> = w
            .nodes
            .class_ids("ForceField")
            .iter()
            .filter_map(|id| w.nodes.live_parent(id))
            .collect();
        let protected = |part: &str| {
            if shields.is_empty() {
                return false;
            }
            let mut current = Some(part.to_owned());
            while let Some(node) = current {
                if w.nodes.class_name(&node) == Some("Workspace") {
                    break;
                }
                if shields.contains(&node)
                    && (node == part
                        || world::class_is_a_pub(w.nodes.class_name(&node).unwrap_or(""), "Model"))
                {
                    return true;
                }
                current = w.nodes.live_parent(&node);
            }
            false
        };
        let mut remove = Vec::new();
        for jid in w
            .nodes
            .matching_class_ids(joint_graph::breakable_joint_class)
        {
            if !w.nodes.is_live(jid) || w.nodes.live_parent(jid).is_none() {
                continue;
            }
            let endpoint = |k| {
                joint_graph::property_in_world(&w, jid, k)
                    .ok()?
                    .get("$ref")?
                    .as_str()
                    .map(str::to_owned)
            };
            let (Some(a), Some(b)) = (endpoint("Part0"), endpoint("Part1")) else {
                continue;
            };
            if (parts.contains(a.as_str()) || parts.contains(b.as_str()))
                && !(protected(&a) && protected(&b))
            {
                remove.push(jid.to_owned());
            }
        }
        remove
    };
    for joint in remove {
        if ctx.borrow().nodes.is_live(&joint) {
            world::destroy_instance(lua, ctx, &joint)?;
        }
    }
    Ok(())
}

fn detonate(lua: &Lua, ctx: &WorldRef, id: &str, root: &str) -> mlua::Result<()> {
    let prop = |k| world::get_property(ctx, id, k).ok();
    let number = |k, d| {
        prop(k)
            .and_then(|v| v.as_f64())
            .filter(|n| n.is_finite())
            .unwrap_or(d)
    };
    let Some(center) =
        prop("Position").and_then(|p| part_velocity::motion_vector(&p, "Position").ok())
    else {
        return Ok(());
    };
    let radius = number("BlastRadius", 4.).clamp(0., 100.);
    let pressure = number("BlastPressure", 500000.).max(0.);
    let cut = radius * number("DestroyJointRadiusPercent", 1.).clamp(0., 1.);
    let report = signals::has_receivers(lua, ctx, id, "Hit")?;
    if radius == 0. || (!report && pressure == 0.) {
        return Ok(());
    }
    let hits = {
        let w = ctx.borrow();
        let cache = RayCache::navigation_rows(&w);
        let mut hits = Vec::new();
        for part in
            cache.navigation_candidates(sub3(center, [radius; 3]), add3(center, [radius; 3]))
        {
            if w.nodes.class_name(part) == Some("Terrain")
                || joint_graph::world_root(ctx, part).as_deref() != Some(root)
            {
                continue;
            }
            let Ok(nearest) = nearest_part_point(ctx, part, center) else {
                continue;
            };
            let distance = length3(sub3(nearest, center));
            if distance > radius {
                continue;
            }
            let Ok(frame) = world::get_property(ctx, part, "CFrame").and_then(|cf| read_frame(&cf))
            else {
                continue;
            };
            hits.push((part.to_owned(), distance, frame.position));
        }
        hits
    };
    if pressure > 0. {
        let craters = prop("ExplosionType")
            .and_then(|v| v["$enum"]["value"].as_i64().or_else(|| v.as_i64()))
            != Some(0);
        if craters {
            let terrain = ctx.borrow().nodes.class_ids("Terrain");
            for t in terrain {
                if joint_graph::world_root(ctx, &t).as_deref() == Some(root) {
                    terrain_voxels::crater(ctx, &t, center, radius)?;
                }
            }
        }
        if cut > 0. {
            let affected = hits
                .iter()
                .filter(|(_, d, _)| *d <= cut)
                .map(|(p, _, _)| p.as_str())
                .collect();
            break_links(lua, ctx, &affected)?;
        }
        for (part, _, position) in &hits {
            let delta = sub3(*position, center);
            let len = length3(delta);
            if len <= 1e-8 || !ctx.borrow().nodes.is_live(part) {
                continue;
            }
            // Local impulse model: one reference tick of uniform pressure.
            let impulse = scale3(delta, pressure / (60. * len));
            let _ = part_velocity::impulse_at(lua, ctx, part, impulse, *position);
        }
    }
    if report {
        for (part, distance, _) in hits {
            if !ctx.borrow().nodes.is_live(id) {
                break;
            }
            if ctx.borrow().nodes.is_live(&part) {
                signals::fire(
                    lua,
                    ctx,
                    id,
                    "Hit",
                    MultiValue::from_vec(vec![
                        world::instance(lua, ctx, &part)?,
                        Value::Number(distance),
                    ]),
                )?;
            }
        }
    }
    Ok(())
}
