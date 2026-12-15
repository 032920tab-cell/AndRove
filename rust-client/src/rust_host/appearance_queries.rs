//! Reuse the ordinary, public lookup driver and its coalescing and deadlines.
//! Session fixtures take precedence so offline replay does not require HTTP.
use super::*;
use mlua::{LuaSerdeExt, Result};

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
        || avatar_request(id),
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

struct RoleList {
    member: bool,
    seen: std::collections::HashSet<i64>,
    rows: mlua::Table,
}

impl RoleList {
    fn new(lua: &Lua) -> Result<Self> {
        Ok(Self { member: false, seen: Default::default(), rows: lua.create_table()? })
    }

    fn visit(&mut self, lua: &Lua, group: i64, item: &Json) -> Result<()> {
        if item["group"]["id"].as_i64() != Some(group) || item["isMember"] == false {
            return Ok(());
        }
        self.member = true;
        for role in public_roles(item) {
            let Some(id) = role["id"].as_i64().filter(|id| *id > 0) else { continue };
            if !self.seen.insert(id) { continue; }
            let row = lua.create_table_with_capacity(0, 3)?;
            row.raw_set("Id", id)?;
            row.raw_set("Name", role["name"].as_str())?;
            row.raw_set("Rank", role["rank"].as_i64())?;
            self.rows.raw_push(row)?;
        }
        Ok(())
    }

    fn finish(self, lua: &Lua) -> Result<MultiValue> {
        let result = lua.create_table_with_capacity(0, 2)?;
        result.raw_set("IsMember", self.member)?;
        result.raw_set("Roles", self.rows)?;
        Ok(values(vec![Value::Table(result)]))
    }
}

pub(super) fn roles(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<Start> {
    let user = positive(&args, 0, "userId")?;
    let group = positive(&args, 1, "groupId")?;
    Start::session_first(
        lua, ctx,
        move |lua, ctx| {
            let mut list = RoleList::new(lua)?;
            let supplied = crate::rust_host::client_data::visit_groups(lua, ctx, user, |row| {
                list.visit(lua, group, row)?;
                Ok(true)
            })?;
            supplied.then(|| list.finish(lua)).transpose()
        },
        || Ok(group_roles_request(user)),
        Rc::new(move |lua, json| {
            crate::rust_host::client_data::check_group_owner(json, user)?;
            let mut list = RoleList::new(lua)?;
            for row in json["data"].as_array().into_iter().flatten() {
                crate::rust_host::client_data::check_membership(row, user)?;
                list.visit(lua, group, row)?;
            }
            list.finish(lua)
        }),
    )
}
