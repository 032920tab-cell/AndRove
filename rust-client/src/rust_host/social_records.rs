//! Convert public group and badge records field by field, without exposing
//! unrelated host metadata to scripts.
use super::*;
use crate::rust_host::{client_data, scoped_user, web_lookup};
use mlua::{Error, Result, Table};

pub(super) fn user(ctx: &WorldRef, arg: Option<&Value>, method: &str) -> Result<i64> {
    match scoped_user::argument(ctx, arg)? {
        Some(id) => Ok(id),
        None => service_i64_arg(arg, method, "userId"),
    }
}

pub(super) enum Award {
    Absent,
    Owned,
    Dated(i64),
}

fn parse_award(v: &Json, user: i64, badge: i64) -> Award {
    if let Some(flag) = v.as_bool() {
        return if flag { Award::Owned } else { Award::Absent };
    }
    for (key, expected) in [("badgeId", badge), ("BadgeId", badge), ("userId", user), ("UserId", user)] {
        if v.get(key).is_some_and(|id| id.as_i64() != Some(expected)) {
            return Award::Absent;
        }
    }
    let date = v
        .get("AwardedDate")
        .or_else(|| v.get("awardedDate"))
        .unwrap_or(v);
    crate::rust_host::temporal::award_millis(date).map_or(Award::Absent, Award::Dated)
}

pub(super) fn award(lua: &Lua, ctx: &WorldRef, service: &str, user: i64, badge: i64) -> Award {
    let local = local_player_id(ctx).is_some_and(|p| player_user_id(ctx, &p) == user);
    lookup_award(lua, ctx, service, user, local.then(|| user.to_string()).as_deref(), badge)
}

fn lookup_award(lua: &Lua, ctx: &WorldRef, service: &str, user: i64, local_key: Option<&str>, badge: i64) -> Award {
    if let Some(key) = local_key {
        let b = badge.to_string();
        if let Some(row) = ctx.borrow().snapshot["client_api"]["badges"]
            .get(key).and_then(|awards| awards.get(&b))
        {
            return parse_award(row, user, badge);
        }
        if let Some(row) = client_data::lookup(lua, "badges", Some(key), Some(&b)) {
            return parse_award(&row, user, badge);
        }
    }
    if bool_attribute_override(
        ctx,
        service,
        &format!("Badge_{user}_{badge}"),
        &format!("Badge_{badge}"),
    ) == Some(true)
    {
        Award::Owned
    } else {
        Award::Absent
    }
}

pub(super) fn batch(
    lua: &Lua,
    ctx: &WorldRef,
    service: &str,
    args: &[Value],
    method: &str,
) -> Result<Table> {
    let uid = user(ctx, args.first(), method)?;
    if local_player_id(ctx).is_none_or(|p| player_user_id(ctx, &p) != uid) {
        return Err(Error::runtime(
            "Badges may be checked only for the local player",
        ));
    }
    let Some(Value::Table(ids)) = args.get(1) else {
        return Err(Error::runtime("Expected badge ids"));
    };
    let details = method == "GetUserBadgesAsync";
    let limit = if details { 100 } else { 10 };
    if ids.raw_len() > limit {
        return Err(Error::runtime(format!(
            "Maximum {limit} badges per request"
        )));
    }
    let mut unique = Vec::with_capacity(ids.raw_len());
    for i in 1..=ids.raw_len() {
        let badge = service_i64_arg(Some(&ids.raw_get::<Value>(i)?), method, "badgeId")?;
        if !(1..=9_007_199_254_740_991).contains(&badge) {
            return Err(Error::runtime("Expected positive badge id"));
        }
        if !unique.contains(&badge) {
            unique.push(badge);
        }
    }
    let result = lua.create_table()?;
    let local_key = uid.to_string();
    for badge in unique {
        match lookup_award(lua, ctx, service, uid, Some(&local_key), badge) {
            Award::Absent => continue,
            _ if !details => result.raw_push(badge)?,
            Award::Owned => return Err(Error::runtime("Badge award date unavailable")),
            Award::Dated(ms) => {
                let row = lua.create_table_with_capacity(0, 2)?;
                row.raw_set("BadgeId", badge)?;
                row.raw_set(
                    "AwardedDate",
                    crate::rust_host::temporal::from_millis(lua, ms)?,
                )?;
                result.raw_push(row)?;
            }
        }
    }
    Ok(result)
}

fn local_record(lua: &Lua, ctx: &WorldRef, topic: &str, id: i64) -> Option<Json> {
    client_data::keyed_record(lua, ctx, topic, &id.to_string())
        .filter(|v| {
            v.is_object()
                && ["Id", "id"].iter().all(|key| {
                    v.get(*key).is_none_or(|n| n.as_i64() == Some(id))
                })
        })
}

fn record(lua: &Lua, ctx: &WorldRef, topic: &str, id: i64) -> Result<Json> {
    local_record(lua, ctx, topic, id)
        .ok_or_else(|| Error::runtime(format!("{topic} unavailable for {id}")))
}

fn text<'a>(row: &'a Json, key: &str, alias: &str) -> Result<&'a str> {
    row.get(key)
        .or_else(|| row.get(alias))
        .and_then(Json::as_str)
        .ok_or_else(|| Error::runtime(format!("Missing {key} in host record")))
}

pub(super) fn badge(lua: &Lua, ctx: &WorldRef, id: i64) -> Result<Table> {
    let v = record(lua, ctx, "badgeInfo", id)?;
    let t = lua.create_table_with_capacity(0, 4)?;
    t.raw_set("Name", text(&v, "Name", "name")?)?;
    t.raw_set(
        "Description",
        text(&v, "Description", "description").unwrap_or_default(),
    )?;
    t.raw_set(
        "IconImageId",
        v.get("IconImageId")
            .or_else(|| v.get("iconImageId"))
            .and_then(Json::as_u64)
            .ok_or_else(|| Error::runtime("Missing badge icon"))?,
    )?;
    t.raw_set(
        "IsEnabled",
        v.get("IsEnabled")
            .or_else(|| v.get("enabled"))
            .and_then(Json::as_bool)
            .ok_or_else(|| Error::runtime("Missing badge enabled state"))?,
    )?;
    Ok(t)
}

pub(in crate::rust_host) fn group(lua: &Lua, id: i64, v: &Json) -> Result<Table> {
    if !v.is_object() || ["id", "Id"].iter().any(|k| v.get(*k).is_some_and(|n| n.as_i64() != Some(id))) {
        return Err(Error::runtime("Invalid group information"));
    }
    group_row(lua, id, v, false)
}

pub(in crate::rust_host) fn related_group(
    lua: &Lua,
    ctx: Option<&WorldRef>,
    row: &Json,
    sparse: bool,
) -> Result<Table> {
    let id = row.get("Id").or_else(|| row.get("id")).unwrap_or(row)
        .as_i64()
        .filter(|n| (1..=9_007_199_254_740_991).contains(n))
        .ok_or_else(|| Error::runtime("Invalid group id"))?;
    if row.get("id").is_some_and(|v| v.as_i64() != Some(id)) {
        return Err(Error::runtime("Conflicting group ids"));
    }
    // Only local relationship lists may use references. Never expand a
    // public response using session metadata, or replace an inline record.
    if let Some(ctx) = ctx {
        if row.is_number() || row.as_object().is_some_and(|m| {
            m.keys().all(|k| matches!(k.as_str(), "Id" | "id"))
        }) {
            let detail = local_record(lua, ctx, "groupInfo", id);
            return group_row(lua, id, detail.as_ref().unwrap_or(row), true);
        }
    }
    group_row(lua, id, row, sparse)
}

fn group_row(lua: &Lua, id: i64, v: &Json, sparse: bool) -> Result<Table> {
    let t = lua.create_table_with_capacity(0, 6)?;
    t.raw_set("Id", id)?;
    if !sparse || v.get("Name").or_else(|| v.get("name")).is_some() {
        t.raw_set("Name", text(v, "Name", "name")?)?;
    }
    t.raw_set(
        "Description",
        text(v, "Description", "description").unwrap_or_default(),
    )?;
    t.raw_set(
        "EmblemUrl",
        text(v, "EmblemUrl", "emblemUrl").unwrap_or_default(),
    )?;
    if let Some(o) = v
        .get("Owner")
        .or_else(|| v.get("owner"))
        .filter(|o| !o.is_null())
    {
        let owner = lua.create_table_with_capacity(0, 2)?;
        owner.raw_set(
            "Id",
            o.get("Id")
                .or_else(|| o.get("userId"))
                .and_then(Json::as_u64)
                .ok_or_else(|| Error::runtime("Invalid group owner"))?,
        )?;
        owner.raw_set("Name", text(o, "Name", "username")?)?;
        t.raw_set("Owner", owner)?;
    }
    let roles = lua.create_table()?;
    for r in v
        .get("Roles")
        .or_else(|| v.get("roles"))
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
    {
        if r["isPublic"] == false || r["IsPublic"] == false {
            continue;
        }
        let Some(rank) = r
            .get("Rank")
            .or_else(|| r.get("rank"))
            .and_then(Json::as_u64)
            .filter(|n| *n <= 255)
        else {
            continue;
        };
        let role = lua.create_table_with_capacity(0, 2)?;
        role.raw_set("Name", text(r, "Name", "name")?)?;
        role.raw_set("Rank", rank)?;
        roles.raw_push(role)?;
    }
    t.raw_set("Roles", roles)?;
    Ok(t)
}

pub(in crate::rust_host) enum GroupSource<'a> {
    Session(&'a WorldRef, i64),
    Public(&'a Json),
}

pub(in crate::rust_host) fn groups(lua: &Lua, source: GroupSource<'_>) -> Result<Option<Table>> {
    let out = lua.create_table()?;
    // Retain the output index only until the first public role is known.
    let mut seen = std::collections::HashMap::<i64, Option<usize>>::new();
    let mut visit = |item: &Json| -> Result<bool> {
        let g = &item["group"];
        let Some(id) = g["id"].as_i64().filter(|id| *id > 0) else {
            return Ok(true);
        };
        if item["isMember"] == false {
            return Ok(true);
        }
        if let Some(pending) = seen.get_mut(&id) {
            if let Some(index) = *pending {
                if let Some(role) = web_lookup::public_role(item) {
                    let t: Table = out.raw_get(index)?;
                    t.raw_set("Rank", role["rank"].as_i64())?;
                    t.raw_set("Role", role["name"].as_str())?;
                    *pending = None;
                }
            }
            return Ok(true);
        }
        let role = web_lookup::public_role(item);
        let t = lua.create_table_with_capacity(0, 8)?;
        t.raw_set("Id", id)?;
        t.raw_set("Name", g["name"].as_str().unwrap_or_default())?;
        t.raw_set("EmblemUrl", g["emblemUrl"].as_str().unwrap_or_default())?;
        t.raw_set("EmblemId", g["emblemId"].as_u64().unwrap_or_default())?;
        t.raw_set("IsPrimary", item.get("isPrimary").unwrap_or(&item["isPrimaryGroup"]) == true)?;
        t.raw_set("IsInClan", false)?;
        t.raw_set("Rank", role.and_then(|r| r["rank"].as_i64()).unwrap_or(0))?;
        t.raw_set(
            "Role",
            role.and_then(|r| r["name"].as_str()).unwrap_or("Member"),
        )?;
        out.raw_push(t)?;
        seen.insert(id, role.is_none().then_some(out.raw_len()));
        Ok(true)
    };
    if let GroupSource::Session(ctx, user) = source {
        if !client_data::visit_groups(lua, ctx, user, &mut visit)?
            && ctx.borrow().snapshot["offline_sandbox"] != true && user > 0
        {
            return Ok(None);
        }
    } else if let GroupSource::Public(public) = source {
        for row in public["data"].as_array().into_iter().flatten() {
            visit(row)?;
        }
    }
    Ok(Some(out))
}
