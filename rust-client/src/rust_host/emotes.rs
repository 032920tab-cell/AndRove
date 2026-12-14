//! Local HumanoidDescription emotes. Keep detached data on the instance so
//! clones inherit it, and never retain a script's table across calls.
use super::signals;
use super::world::{self, WorldRef};
use mlua::{Lua, LuaSerdeExt, MultiValue, Result, Table, Value};
use serde_json::{json, Value as Json};

const EMOTES: &str = "__RoveEmotes";
const EQUIPPED: &str = "__RoveEquippedEmotes";

fn err(message: &str) -> mlua::Error {
    mlua::Error::RuntimeError(message.into())
}

fn name(value: &Value) -> Result<String> {
    match value {
        Value::String(s) => Ok(s.to_str()?.to_string()),
        _ => Err(err("Expected an emote name")),
    }
}

fn integer(value: &Value) -> Result<i64> {
    match value {
        Value::Integer(n) => Ok(*n),
        Value::Number(n)
            if n.is_finite()
                && n.fract() == 0.0
                && *n >= i64::MIN as f64
                && *n < -(i64::MIN as f64) =>
        {
            Ok(*n as i64)
        }
        _ => Err(err("Expected an integer emote id or slot")),
    }
}

fn list(value: &Value) -> Result<&Table> {
    let Value::Table(t) = value else {
        return Err(err("Expected an emote array"));
    };
    let len = t.raw_len();
    let mut count = 0;
    t.for_each::<Value, Value>(|key, _| {
        let i = integer(&key)?;
        if i < 1 || i as usize > len {
            return Err(err("Expected a dense emote array"));
        }
        count += 1;
        Ok(())
    })?;
    if count != len {
        return Err(err("Expected a dense emote array"));
    }
    Ok(t)
}

fn emotes(input: &Value) -> Result<Json> {
    let Value::Table(t) = input else {
        return Err(err("Expected an emote dictionary"));
    };
    let mut entries = serde_json::Map::new();
    t.for_each::<Value, Value>(|key, value| {
        let ids = list(&value)?;
        if ids.raw_len() == 0 {
            return Err(err("Expected at least one emote asset id"));
        }
        let mut assets = Vec::with_capacity(ids.raw_len());
        for i in 1..=ids.raw_len() {
            assets.push(Json::from(integer(&ids.raw_get(i)?)?));
        }
        entries.insert(name(&key)?, Json::Array(assets));
        Ok(())
    })?;
    Ok(Json::Object(entries))
}

fn equipped(input: &Value) -> Result<Json> {
    let t = list(input)?;
    let mut records = Vec::with_capacity(t.raw_len());
    for i in 1..=t.raw_len() {
        let (slot, emote) = match t.raw_get::<Value>(i)? {
            Value::Table(record) => (
                integer(&record.raw_get("Slot")?)?,
                name(&record.raw_get("Name")?)?,
            ),
            v => (i as i64, name(&v)?),
        };
        records.push(json!({"Slot":slot, "Name":emote}));
    }
    Ok(Json::Array(records))
}

// Emote names are arbitrary string keys, not tagged Roblox datatypes.
fn snapshot(lua: &Lua, data: &Json) -> Result<Value> {
    lua.to_value_with(
        data,
        mlua::serde::SerializeOptions::new().set_array_metatable(false),
    )
}

fn store(lua: &Lua, ctx: &WorldRef, id: &str, key: &str, data: Json) -> Result<MultiValue> {
    let signal = if key == EMOTES {
        "EmotesChanged"
    } else {
        "EquippedEmotesChanged"
    };
    let payload = signals::has_receivers(lua, ctx, id, signal)?
        .then(|| snapshot(lua, &data))
        .transpose()?;
    world::set_engine_property(ctx, id, key, data, None)?;
    if let Some(value) = payload {
        signals::fire(lua, ctx, id, signal, MultiValue::from_vec(vec![value]))?;
    }
    Ok(MultiValue::new())
}

// The avatar response lists equipped assets, whereas HumanoidDescription
// stores a name-to-assets dictionary and a separate ordered slot list.
pub(super) fn load_avatar(ctx: &WorldRef, id: &str, rows: &[Json]) -> Result<()> {
    let mut slots = std::collections::BTreeMap::new();
    for row in rows {
        let (Some(slot), Some(name), Some(asset)) = (
            row["slot"].as_u64().filter(|n| (1..=8).contains(n)),
            row["name"].as_str().filter(|s| !s.is_empty()),
            row["assetId"].as_i64().filter(|n| *n > 0),
        ) else { continue };
        slots.entry(slot).or_insert((name, asset));
    }
    if slots.is_empty() {
        return Ok(());
    }
    let mut by_name = std::collections::BTreeMap::new();
    let mut equipped = Vec::with_capacity(slots.len());
    for (slot, (name, asset)) in slots {
        let ids = by_name.entry(name).or_insert_with(Vec::new);
        if !ids.contains(&asset) {
            ids.push(asset);
        }
        equipped.push(json!({"Name": name, "Slot": slot}));
    }
    world::set_engine_property(ctx, id, EMOTES, json!(by_name), None)?;
    world::set_engine_property(ctx, id, EQUIPPED, Json::Array(equipped), None)
}

pub(super) fn install(ctx: &WorldRef) {
    const CLASS: &str = "HumanoidDescription";
    for (method, key) in [("GetEmotes", EMOTES), ("GetEquippedEmotes", EQUIPPED)] {
        world::register_method_closure(ctx, CLASS, method, move |lua, ctx, id, _| {
            let result = match world::stored_property(ctx, id, key) {
                Some(data) => snapshot(lua, &data)?,
                None => Value::Table(lua.create_table()?),
            };
            Ok(MultiValue::from_vec(vec![result]))
        });
    }
    world::register_method(ctx, CLASS, "SetEmotes", |lua, ctx, id, args| {
        store(
            lua,
            ctx,
            id,
            EMOTES,
            emotes(args.front().unwrap_or(&Value::Nil))?,
        )
    });
    world::register_method(ctx, CLASS, "SetEquippedEmotes", |lua, ctx, id, args| {
        store(
            lua,
            ctx,
            id,
            EQUIPPED,
            equipped(args.front().unwrap_or(&Value::Nil))?,
        )
    });
    world::register_method(ctx, CLASS, "AddEmote", |lua, ctx, id, args| {
        let emote = name(args.front().unwrap_or(&Value::Nil))?;
        let asset = Json::from(integer(args.get(1).unwrap_or(&Value::Nil))?);
        let mut data = world::stored_property(ctx, id, EMOTES).unwrap_or_else(|| json!({}));
        let entries = data
            .as_object_mut()
            .ok_or_else(|| err("Expected an emote dictionary"))?;
        let ids = entries
            .entry(emote)
            .or_insert_with(|| Json::Array(Vec::new()));
        let ids = ids
            .as_array_mut()
            .ok_or_else(|| err("Expected an emote array"))?;
        ids.push(asset);
        store(lua, ctx, id, EMOTES, data)
    });
    world::register_method(ctx, CLASS, "RemoveEmote", |lua, ctx, id, args| {
        let emote = name(args.front().unwrap_or(&Value::Nil))?;
        let Some(mut data) = world::stored_property(ctx, id, EMOTES) else {
            return Ok(MultiValue::new());
        };
        if data
            .as_object_mut()
            .and_then(|t| t.remove(&emote))
            .is_none()
        {
            return Ok(MultiValue::new());
        }
        store(lua, ctx, id, EMOTES, data)
    });
}
