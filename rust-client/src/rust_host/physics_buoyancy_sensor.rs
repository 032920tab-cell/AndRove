//! BuoyancySensor samples its parent on demand, including anchored parts.
//! No per-frame scan of sensors or subscriptions to every moving part.
use super::*;

const OUTPUTS: [&str; 2] = ["TouchingSurface", "FullySubmerged"];

pub(super) fn install(ctx: &world::WorldRef) {
    for key in OUTPUTS {
        world::register_class_keyed_getter(ctx, "BuoyancySensor", key, get);
        world::register_keyed_setter(ctx, key, set);
    }
    world::register_method(ctx, "BuoyancySensor", "Sense", sense);
}

#[cfg(test)]
thread_local! {
    pub(super) static PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn probe(ctx: &world::WorldRef, id: &str) -> Option<[bool; 2]> {
    #[cfg(test)]
    PROBES.with(|n| n.set(n.get()+1));
    let w = ctx.borrow();
    let part = w.nodes.live_parent_str(id)?;
    if !world::is_a(ctx, &part, "BasePart") || w.nodes.class_name(&part) == Some("Terrain") {
        return None;
    }
    let mut cur = part.clone();
    for _ in 0..=w.nodes.len() {
        let (class, true, parent) = w.nodes.ancestry_header(&cur)? else {
            return None;
        };
        if matches!(class, "Workspace" | "WorldModel") {
            let mut out = [false; 2];
            for tid in w.nodes.class_ids("Terrain") {
                if w.nodes.live_parent_str(&tid).as_deref() == Some(cur.as_ref()) {
                    let wet = physics_water::probe_part(ctx, &tid, &part, true)?;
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
    // Reads and explicit Sense calls share one sample. Terrain edits,
    // reparenting and mode changes all invalidate the world stamp.
    if let Some(outputs) = SensorHistory::<[bool; 2]>::get(lua, ctx, id) {
        return Ok(outputs);
    }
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
    SensorHistory::record(lua, ctx, id, outputs);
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

#[test]
fn repeated_sense_reuses_reads_until_terrain_or_mode_changes() {
    let (lua, _, _) = tests::setup_world(Vec::new());
    lua.load(r#"
        local p = Instance.new("Part", workspace)
        p.Anchored = true
        p.Position = Vector3.new(2,22,2)
        s = Instance.new("BuoyancySensor", p)
        assert(not s.FullySubmerged)
    "#).exec().unwrap();
    PROBES.with(|n| n.set(0));
    lua.load(r#"
        for i=1,32 do s:Sense() end
        assert(not s.TouchingSurface)
    "#).exec().unwrap();
    assert_eq!(PROBES.with(|n| n.get()), 0);
    lua.load(r#"
        workspace.Terrain:FillBlock(CFrame.new(2,22,2), Vector3.one*12, Enum.Material.Water)
        s:Sense()
        assert(s.TouchingSurface and s.FullySubmerged)
        s.UpdateType = Enum.SensorUpdateType.Manual
        workspace.Terrain:Clear()
        s:Sense()
        assert(s.FullySubmerged)
        s.UpdateType = Enum.SensorUpdateType.OnRead
        s:Sense()
        assert(not s.TouchingSurface and not s.FullySubmerged)
    "#).exec().unwrap();
    assert_eq!(PROBES.with(|n| n.get()), 2);
}
