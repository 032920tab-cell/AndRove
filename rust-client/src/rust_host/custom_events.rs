//! Legacy numeric event wiring. Read the receiver's Source directly so
//! cloning and snapshot references do not require a parallel connection map.
use super::{
    signals,
    world::{self, WorldRef},
};
use mlua::{Lua, MultiValue, Result, Value};
use serde_json::{json, Value as Json};

const EVENT: &str = "CustomEvent";
const RECEIVER: &str = "CustomEventReceiver";
const CURRENT: &str = "PersistedCurrentValue";

fn event(ctx: &WorldRef, v: &Json) -> Option<String> {
    world::ref_id(v).filter(|id| ctx.borrow().nodes.live_class_name(id) == Some(EVENT))
}

fn source(ctx: &WorldRef, id: &str) -> Option<String> {
    event(ctx, &world::get_property(ctx, id, "Source").ok()?)
}

fn receivers(ctx: &WorldRef, id: &str) -> Vec<String> {
    let mut ids = ctx.borrow().nodes.class_ids(RECEIVER);
    ids.retain(|r| ctx.borrow().nodes.is_live(r) && source(ctx, r).as_deref() == Some(id));
    ids
}

fn current(ctx: &WorldRef, id: &str) -> f64 {
    world::stored_property(ctx, id, CURRENT)
        .and_then(|v| v.as_f64())
        .unwrap_or_default()
}

fn fire(lua: &Lua, ctx: &WorldRef, id: &str, key: &str, other: &str) -> Result<()> {
    signals::fire(
        lua,
        ctx,
        id,
        key,
        MultiValue::from_vec(vec![world::instance(lua, ctx, other)?]),
    )
}

pub(super) fn changed(
    lua: &Lua,
    ctx: &WorldRef,
    id: &str,
    old: Option<&Json>,
    new: &Json,
) -> Result<()> {
    let before = old.and_then(|v| event(ctx, v));
    let after = event(ctx, new);
    if before == after {
        return Ok(());
    }
    if let Some(src) = before {
        fire(lua, ctx, &src, "ReceiverDisconnected", id)?;
        fire(lua, ctx, id, "EventDisconnected", &src)?;
    }
    if let Some(src) = after {
        fire(lua, ctx, &src, "ReceiverConnected", id)?;
        fire(lua, ctx, id, "EventConnected", &src)?;
    }
    Ok(())
}

pub(super) fn destroying(
    lua: &Lua,
    ctx: &WorldRef,
    removed: &std::collections::HashSet<String>,
) -> Result<()> {
    let ids = {
        let w = ctx.borrow();
        // Only removing a source needs a reverse lookup. Removing individual
        // receivers must not rescan all the other receivers in the world.
        if removed
            .iter()
            .any(|id| w.nodes.class_name(id) == Some(EVENT))
        {
            w.nodes.class_ids(RECEIVER)
        } else {
            removed
                .iter()
                .filter(|id| w.nodes.class_name(id) == Some(RECEIVER))
                .cloned()
                .collect()
        }
    };
    for id in ids {
        let Some(src) = source(ctx, &id) else {
            continue;
        };
        if removed.contains(&id) {
            if !removed.contains(&src) {
                fire(lua, ctx, &src, "ReceiverDisconnected", &id)?;
            }
        } else if removed.contains(&src) {
            world::set_engine_property(ctx, &id, "Source", Json::Null, None)?;
            fire(lua, ctx, &id, "EventDisconnected", &src)?;
            world::emit_property_changed_direct(lua, ctx, &id, "Source")?;
        }
    }
    Ok(())
}

pub(super) fn install(ctx: &WorldRef) {
    world::register_method(ctx, RECEIVER, "GetCurrentValue", |_, ctx, id, _| {
        let value = source(ctx, id).map_or(0., |src| current(ctx, &src));
        Ok(MultiValue::from_vec(vec![Value::Number(value)]))
    });
    world::register_method(ctx, EVENT, "GetAttachedReceivers", |lua, ctx, id, _| {
        let ids = receivers(ctx, id);
        let list = lua.create_table_with_capacity(ids.len(), 0)?;
        for r in ids {
            list.raw_push(world::instance(lua, ctx, &r)?)?;
        }
        Ok(MultiValue::from_vec(vec![Value::Table(list)]))
    });
    world::register_method(ctx, EVENT, "SetValue", |lua, ctx, id, args| {
        let value = lua
            .coerce_number(args.front().cloned().unwrap_or_default())?
            .map(|n| n as f32)
            .filter(|n| n.is_finite())
            .ok_or_else(|| mlua::Error::RuntimeError("SetValue expects a finite number".into()))?
            as f64;
        if current(ctx, id) != value {
            world::set_engine_property(ctx, id, CURRENT, json!(value), None)?;
            for r in receivers(ctx, id) {
                signals::fire(
                    lua,
                    ctx,
                    &r,
                    "SourceValueChanged",
                    MultiValue::from_vec(vec![Value::Number(value)]),
                )?;
            }
        }
        Ok(MultiValue::new())
    });
}
