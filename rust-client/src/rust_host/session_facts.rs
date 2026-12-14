//! Read-only, optional public gameplay data supplied by the host.
//! This namespace contains public client results, not internal session
//! state. Queries never read arbitrary snapshot keys or contact a server.
use super::*;
use crate::rust_host::{compat_members, services, web_lookup};
use serde_json::{json, Value as Json};

pub(super) fn reader(lua: &Lua, ctx: &WorldRef) -> Result<Function> {
    let weak = std::rc::Rc::downgrade(ctx);
    lua.create_function(
        move |lua, (topic, a, b): (String, Option<String>, Option<String>)| {
            let ctx = weak
                .upgrade()
                .ok_or_else(|| mlua::Error::runtime("world released"))?;
            if topic == "runtime.memory" {
                let heap = lua.used_memory() as f64 / 1048576.;
                let rss = compat_members::resident_mb();
                return values::from_json(lua, &json!([heap, (rss - heap).max(0.)]));
            }
            let value = {
                let w = ctx.borrow();
                let mut slot = w.snapshot.get("client_api").and_then(|t| t.get(&topic));
                for k in [a, b].into_iter().flatten() {
                    if k.len() > 512 {
                        return Err(mlua::Error::runtime("Invalid query key"));
                    }
                    slot = slot.and_then(|s| s.get(&k));
                }
                match slot {
                    None => return Ok(Value::Nil),
                    Some(v) => v.clone(),
                }
            };
            values::from_json(lua, &value)
        },
    )
}

fn player_data(lua: &Lua, ctx: &WorldRef, id: &str, _: MultiValue) -> Result<MultiValue> {
    // A PlayerData object is a handle to a player, not the player's records.
    // Access to persistent records is not a client operation.
    let cached =
        world::stored_property(ctx, id, "__LocalPlayerData").and_then(|v| world::ref_id(&v));
    if let Some(data) = cached.filter(|d| ctx.borrow().nodes.is_live(d)) {
        return Ok(MultiValue::from_vec(vec![world::instance(
            lua, ctx, &data,
        )?]));
    }
    let data = world::create_internal_node(
        lua,
        ctx,
        "PlayerData",
        None,
        serde_json::Map::from_iter([("__Player".to_owned(), json!({"$ref":id}))]),
    )?;
    let did =
        world::instance_id(&data).ok_or_else(|| mlua::Error::runtime("Invalid player data"))?;
    world::set_engine_property(ctx, id, "__LocalPlayerData", json!({"$ref":did}), None)?;
    Ok(MultiValue::from_vec(vec![data]))
}

pub(super) fn install(ctx: &WorldRef) {
    world::register_method(ctx, "Player", "GetData", player_data);
    world::register_method(ctx, "PlayerData", "GetPlayer", |lua, ctx, id, _| {
        let owner = world::stored_property(ctx, id, "__Player").and_then(|v| world::ref_id(&v));
        let value = match owner.filter(|p| ctx.borrow().nodes.is_live(p)) {
            Some(p) => world::instance(lua, ctx, &p)?,
            None => Value::Nil,
        };
        Ok(MultiValue::from_vec(vec![value]))
    });
    world::register_method(
        ctx,
        "Player",
        "ClearCachedAvatarAppearance",
        |lua, ctx, id, _| {
            web_lookup::clear_appearance(lua, services::player_user_id(ctx, id));
            Ok(MultiValue::new())
        },
    );
}
