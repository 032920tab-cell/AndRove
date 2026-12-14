//! Read-only, optional public gameplay data supplied by the host.
//! This namespace contains public client results, not internal session
//! state. Queries never read arbitrary snapshot keys or contact a server.
use super::*;
use crate::rust_host::{compat_members, services, web_lookup};
use serde_json::{json, Value as Json};

struct AdReward(i64);
impl mlua::UserData for AdReward {
    fn add_fields<F: mlua::UserDataFields<Self>>(f: &mut F) {
        f.add_meta_field("__type", "AdReward");
        f.add_field_method_get("DeveloperProductId", |_, v| Ok(v.0));
    }
}

// Bounded local effects for headless clients. This is not a transaction
// queue. No prompt here can spend money or change an account.
pub(super) fn output(lua: &Lua, ctx: &WorldRef) -> Result<Function> {
    let weak = std::rc::Rc::downgrade(ctx);
    lua.create_function(move |lua, (kind, data): (String, Table)| {
        let ctx = weak
            .upgrade()
            .ok_or_else(|| mlua::Error::runtime("world released"))?;
        let key = match kind.as_str() {
            "analytics" => "client_analytics",
            "ui" => "client_ui",
            _ => return Err(mlua::Error::runtime("Unknown effect")),
        };
        let row = values::to_json(lua, &Value::Table(data))?;
        if serde_json::to_vec(&row)
            .map_err(mlua::Error::external)?
            .len()
            > 8192
        {
            return Err(mlua::Error::runtime("Client event too large"));
        }
        if ctx
            .borrow()
            .effects
            .get(key)
            .and_then(Json::as_array)
            .is_some_and(|items| items.len() >= 64)
        {
            return Ok(false);
        }
        world::emit(&ctx, key, row);
        Ok(true)
    })
}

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
            if topic == "speech" {
                return super::super::playback::speech_clip(lua, &ctx, a, b);
            }
            if topic == "media.revision" {
                return Ok(Value::Integer(ctx.borrow().snapshot.client_api_revision() as i64));
            }
            let value = {
                let w = ctx.borrow();
                // A UI testing root alone must not opt a connected game
                // into virtual input. Require the offline host as well.
                if topic == "virtualInputRoot" && w.snapshot["offline_sandbox"] != true {
                    return Ok(Value::Nil);
                }
                let mut slot = w.snapshot.get("client_api").and_then(|t| t.get(&topic));
                for k in [a.as_ref(), b.as_ref()].into_iter().flatten() {
                    if k.len() > 512 {
                        return Err(mlua::Error::runtime("Invalid query key"));
                    }
                    slot = slot.and_then(|s| s.get(k));
                }
                slot.cloned()
            };
            let Some(value) = value.or_else(|| super::super::client_data::lookup(
                lua, &topic, a.as_deref(), b.as_deref()
            )) else { return Ok(Value::Nil) };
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
    world::register_method(
        ctx,
        "AdService",
        "CreateAdRewardFromDevProductId",
        |lua, _, _, args| {
            let id = match args.front() {
                Some(Value::Integer(i)) => *i,
                Some(Value::Number(x)) => *x as i64,
                _ => 0,
            };
            if id <= 0 {
                return Err(mlua::Error::runtime("Expected a positive product id"));
            }
            Ok(MultiValue::from_vec(vec![Value::UserData(
                lua.create_userdata(AdReward(id))?,
            )]))
        },
    );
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
