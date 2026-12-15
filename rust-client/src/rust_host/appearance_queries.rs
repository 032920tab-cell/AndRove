//! Reuse the ordinary, public lookup driver and its coalescing and deadlines.
//! Session fixtures take precedence so offline replay does not require HTTP.
use super::*;
use mlua::{LuaSerdeExt, Result};
use serde_json::json;

pub(super) fn session(ctx: &WorldRef, topic: &str, id: i64) -> Option<Json> {
    ctx.borrow()
        .snapshot
        .get("client_api")?
        .get(topic)?
        .get(id.to_string())
        .cloned()
}

fn positive(args: &MultiValue, index: usize, name: &str) -> Result<i64> {
    let n = integer(args, index, "lookup", name)?;
    if n <= 0 || n > 9_007_199_254_740_991 {
        return Err(err(format!("invalid {name}")));
    }
    Ok(n)
}

// Keep the shared HTTP cache independent of session overrides. A record
// may arrive (or be masked) while a coroutine waits for the public reply.
pub(super) fn lookup(
    lua: &Lua, ctx: &WorldRef,
    local: impl Fn(&Lua, &WorldRef) -> Result<Option<Json>> + 'static,
    request: impl FnOnce() -> Request, finish: Finish,
) -> Result<Start> {
    if let Some(data) = local(lua, ctx)? {
        return Ok(Start::Ready(finish(lua, &data)?));
    }
    let weak = Rc::downgrade(ctx);
    Ok(Start::Fetch(request(), Rc::new(move |lua, public| {
        let ctx = weak.upgrade().ok_or_else(|| err("world was released"))?;
        let current = local(lua, &ctx)?;
        match current {
            Some(row) => finish(lua, &row),
            None => finish(lua, public?),
        }
    })))
}

pub(super) fn avatar_lookup(lua: &Lua, ctx: &WorldRef, id: i64, finish: Finish) -> Result<Start> {
    lookup(
        lua, ctx, move |lua, ctx| avatar_record(lua, ctx, "appearance", id),
        || Request::Get(format!("https://avatar.roblox.com/v2/avatar/users/{id}/avatar")),
        finish,
    )
}

pub(super) fn avatar_record(lua: &Lua, ctx: &WorldRef, topic: &str, id: i64) -> Result<Option<Json>> {
    let Some(row) = crate::rust_host::client_data::keyed_record(lua, ctx, topic, &id.to_string()) else {
        return Ok(None);
    };
    if !row.is_object() || row.get("userId").is_some_and(|v| v.as_i64() != Some(id))
        || row.get("assets").is_some_and(|v| !v.is_array())
    {
        return Err(err("Invalid avatar record"));
    }
    Ok(Some(row))
}

pub(super) fn appearance(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<Start> {
    let id = positive(&args, 0, "userId")?;
    avatar_lookup(
        lua, ctx, id,
        Rc::new(|lua, json| {
            let row = lua.create_table()?;
            for key in [
                "assets",
                "bodyColors",
                "bodyColor3s",
                "defaultPantsApplied",
                "defaultShirtApplied",
                "emotes",
                "playerAvatarType",
                "scales",
            ] {
                if let Some(value) = json.get(key) {
                    row.raw_set(key, lua.to_value(value)?)?;
                }
            }
            if let Some(colors) = json.get("bodyColor3s").and_then(Json::as_object) {
                let palette = lua.create_table()?;
                for (k, v) in colors {
                    if let Some(c) = color3_hex(v.as_str().filter(|s| s.is_ascii())) {
                        palette
                            .raw_set(k.as_str(), crate::rust_host::values::from_json(lua, &c)?)?;
                    }
                }
                row.raw_set("bodyColor3s", palette)?;
            }
            Ok(values(vec![Value::Table(row)]))
        }),
    )
}

#[path = "outfit_records.rs"]
mod outfit_records;
pub(super) fn outfit_record(lua: &Lua, ctx: &WorldRef, id: i64) -> Result<Option<Json>> {
    outfit_records::record(lua, ctx, id)
}

pub(super) fn outfit(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<Start> {
    let id = positive(&args, 0, "outfitId")?;
    let weak = Rc::downgrade(ctx);
    lookup(
        lua, ctx, move |lua, ctx| outfit_record(lua, ctx, id),
        || Request::Get(format!("https://avatar.roblox.com/v4/outfits/{id}/details")),
        Rc::new(move |lua, json| {
            let ctx = weak.upgrade().ok_or_else(|| err("world released"))?;
            let json = json.get("outfitModel").unwrap_or(json);
            if !json.get("assets").is_some_and(Json::is_array) {
                return Err(err("Invalid outfit details"));
            }
            Ok(values(vec![humanoid_description(lua, &ctx, json)?]))
        }),
    )
}

pub(super) fn roles(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<Start> {
    let user = positive(&args, 0, "userId")?;
    let group = positive(&args, 1, "groupId")?;
    let parse: Finish = Rc::new(move |lua, json| {
        let mut roles = Vec::new();
        let mut member = false;
        let mut seen = std::collections::HashSet::new();
        for item in json
            .get("data")
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
        {
            if item.pointer("/group/id").and_then(Json::as_i64) != Some(group)
                || item["isMember"] == false
            {
                continue;
            }
            // A membership may have no non-base public roles. The ordered
            // list, when supplied, is authoritative; rank is legacy metadata.
            member = true;
            let ordered = item.get("roles").and_then(Json::as_array);
            for entry in ordered.into_iter().flatten().chain(item.get("role")) {
                let (Some(rank), Some(id), Some(name)) = (
                    entry.get("rank").and_then(Json::as_i64),
                    entry.get("id").and_then(Json::as_i64),
                    entry.get("name").and_then(Json::as_str),
                ) else {
                    continue;
                };
                if !(0..=255).contains(&rank)
                    || id <= 0
                    || entry["isPublic"] == false
                    || entry["isBaseRole"] == true
                    || !seen.insert(id)
                {
                    continue;
                }
                roles.push((rank, id, name));
            }
        }
        let entries: Vec<_> = roles
            .iter()
            .map(|(rank, id, name)| json!({"Rank":rank,"Id":id,"Name":name}))
            .collect();
        Ok(values(vec![
            lua.to_value(&json!({"IsMember":member,"Roles":entries}))?
        ]))
    });
    lookup(lua, ctx, move |lua, ctx| {
        let mut matches = Vec::new();
        let supplied = crate::rust_host::client_data::visit_groups(lua, ctx, user, |row| {
            if row.pointer("/group/id").and_then(Json::as_i64) == Some(group) {
                matches.push(row.clone());
            }
            Ok(true)
        })?;
        Ok(supplied.then(|| {
            let mut data = json!({});
            data["data"] = Json::Array(matches);
            data
        }))
    }, || group_roles_request(user), parse)
}
