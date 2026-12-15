//! BuoyancySensor samples its parent on demand, including anchored parts.
//! No per-frame scan of sensors or subscriptions to every moving part.
use super::*;
use geometry::terrain_voxels::water;

const OUTPUTS: [&str; 2] = ["TouchingSurface", "FullySubmerged"];

// A game commonly reads both fields, sometimes from several consumers.
// One memo per Luau VM suffices; don't grow a table with the number of
// sensors. A terrain edit or transform write advances the node epoch.
struct Sample {
    id: Arc<str>,
    uid: u64,
    epoch: u64,
    outputs: [bool; 2],
}

type Last = RefCell<Option<Sample>>;

pub(super) fn install(ctx: &world::WorldRef) {
    for key in OUTPUTS {
        world::register_class_keyed_getter(ctx, "BuoyancySensor", key, get);
        world::register_keyed_setter(ctx, key, set);
    }
    world::register_method(ctx, "BuoyancySensor", "Sense", sense);
}

fn probe(ctx: &world::WorldRef, id: &str) -> Option<[bool; 2]> {
    let w = ctx.borrow();
    let part = w.nodes.live_parent_str(id)?;
    if !world::is_a(ctx, &part, "BasePart") || w.nodes.class_name(&part) == Some("Terrain") {
        return None;
    }
    let aabb = physics_water::bounds(ctx, &part)?;
    let mut cur = part;
    for _ in 0..=w.nodes.len() {
        let (class, true, parent) = w.nodes.ancestry_header(&cur)? else {
            return None;
        };
        if matches!(class, "Workspace" | "WorldModel") {
            let mut out = [false; 2];
            for tid in w.nodes.class_ids("Terrain") {
                if w.nodes.live_parent_str(&tid).as_deref() == Some(cur.as_ref()) {
                    let wet = water::sample(ctx, &tid, aabb.min, aabb.max, true);
                    out[0] |= wet.touches;
                    out[1] |= wet.submerged;
                }
            }
            return Some(out);
        }
        cur = parent?;
    }
    None
}

fn update(lua: &Lua, ctx: &world::WorldRef, id: &str) -> mlua::Result<[bool; 2]> {
    if read_enum_val(ctx, id, "UpdateType") == Some(1) {
        return Ok(OUTPUTS.map(|key| read_bool(ctx, id, key).unwrap_or(false)));
    }
    let outputs = probe(ctx, id).unwrap_or_default();
    let changed = std::array::from_fn::<_, 2, _>(|i| {
        read_bool(ctx, id, OUTPUTS[i]).unwrap_or(false) != outputs[i]
    });
    // Publish both before invoking listeners: a read inside a callback
    // must observe one consistent sample and not re-signal the same edge.
    for (i, key) in OUTPUTS.iter().enumerate() {
        if changed[i] {
            world::set_engine_property(ctx, id, key, json!(outputs[i]), None)?;
        }
    }
    // Never hold a borrow across a signal or mark a listener's mutation
    // as observed. A subsequent read must see the latest world.
    if let Some(last) = lua.app_data_ref::<Last>() {
        let w = ctx.borrow();
        *last.borrow_mut() = w.nodes.shared_id(id).map(|id| Sample {
            id,
            uid: w.uid,
            epoch: w.nodes.epoch(),
            outputs,
        });
    }
    for (i, key) in OUTPUTS.iter().enumerate() {
        if changed[i] && ctx.borrow().nodes.is_live(id) {
            world::emit_property_changed_direct(lua, ctx, id, key)?;
        }
    }
    if changed.contains(&true) && ctx.borrow().nodes.is_live(id) {
        signals::fire(lua, ctx, id, "OnSensorOutputChanged", MultiValue::new())?;
    }
    Ok(outputs)
}

fn get(lua: &Lua, ctx: &world::WorldRef, id: &str, key: &str) -> mlua::Result<Option<Value>> {
    let i = usize::from(key == OUTPUTS[1]);
    if let Some(last) = lua.app_data_ref::<Last>() {
        if let Some(sample) = last.borrow().as_ref() {
            let w = ctx.borrow();
            if sample.uid == w.uid && sample.epoch == w.nodes.epoch() && sample.id.as_ref() == id {
                return Ok(Some(Value::Boolean(sample.outputs[i])));
            }
        }
    }
    Ok(Some(Value::Boolean(update(lua, ctx, id)?[i])))
}

fn set(lua: &Lua, ctx: &world::WorldRef, id: &str, key: &str, value: Value) -> mlua::Result<bool> {
    if !world::is_a(ctx, id, "BuoyancySensor") {
        return Ok(false);
    }
    let Value::Boolean(value) = value else {
        return Err(err("BuoyancySensor output expects a boolean"));
    };
    let old = read_bool(ctx, id, key).unwrap_or(false);
    world::set_property(lua, ctx, id, key, json!(value))?;
    if old != value && ctx.borrow().nodes.is_live(id) {
        signals::fire(lua, ctx, id, "OnSensorOutputChanged", MultiValue::new())?;
    }
    Ok(true)
}

fn sense(lua: &Lua, ctx: &world::WorldRef, id: &str, _: MultiValue) -> mlua::Result<MultiValue> {
    update(lua, ctx, id)?;
    Ok(MultiValue::new())
}

pub(super) fn init(lua: &Lua) {
    lua.set_app_data(Last::default());
}
