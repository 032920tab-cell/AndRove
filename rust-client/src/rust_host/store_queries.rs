//! Public Creator Store metadata. No asset delivery or account access. Search
//! text stays local unless a host explicitly enables public catalog search.
use super::*;
use crate::rust_host::{client_data, values as codec};
use mlua::{Result, Table};
const ROOT: &str = "https://apis.roblox.com/toolbox-service/v2";
const PAGE: usize = 50;

fn configured(ctx: &WorldRef, topic: &str) -> bool {
    let w = ctx.borrow();
    let api = &w.snapshot["client_api"];
    w.snapshot["offline_sandbox"] == true
        || api.get(topic).is_some()
        || api["publicStoreSearch"] != true
}

fn translate(lua: &Lua, item: &Json, expected: i64) -> Result<Option<Table>> {
    let asset = &item["asset"];
    let Some(id) = asset["id"]
        .as_i64()
        .filter(|id| (1..=9_007_199_254_740_991).contains(id))
    else {
        return Ok(None);
    };
    if asset["assetTypeId"].as_i64() != Some(expected) {
        return Ok(None);
    }
    let t = lua.create_table()?;
    let creator = &item["creator"];
    if expected != 3 {
        // Unknown prices and paid assets are never free results.
        if item
            .pointer("/creatorStoreProduct/purchasePrice/quantity/significand")
            .and_then(Json::as_i64)
            != Some(0)
        {
            return Ok(None);
        }
        let Some(name) = asset["name"].as_str() else {
            return Ok(None);
        };
        t.raw_set("AssetId", id)?;
        t.raw_set("Name", name)?;
        t.raw_set("CreatorName", creator["name"].as_str())?;
        // revisionId is an ordinal, not an asset version ID.
        t.raw_set("AssetVersionId", asset["assetVersionId"].as_i64())?;
        return Ok(Some(t));
    }
    t.raw_set("Id", id)?;
    for (src, key) in [
        ("title", "Title"),
        ("artist", "Artist"),
        ("audioType", "AudioType"),
        ("album", "Album"),
        ("description", "Description"),
        ("createTime", "CreateTime"),
        ("updateTime", "UpdateTime"),
    ] {
        if let Some(s) = asset[src].as_str().filter(|s| !s.is_empty()) {
            t.raw_set(key, s)?
        }
    }
    if !t.contains_key("Title")? {
        t.raw_set("Title", asset["name"].as_str().filter(|s| !s.is_empty()))?;
    }
    t.raw_set(
        "Duration",
        asset["durationSeconds"].as_f64().filter(|d| *d >= 0.),
    )?;
    let tags = lua.create_table()?;
    for s in asset["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Json::as_str)
        .take(64)
    {
        if !s.is_empty() {
            tags.raw_push(s)?;
        }
    }
    if tags.raw_len() == 0 {
        if let Some(s) = asset["genre"].as_str().filter(|s| !s.is_empty()) {
            tags.raw_push(s)?;
        }
    }
    if tags.raw_len() > 0 {
        t.raw_set("Tags", tags)?;
    }
    if let Some((id, kind)) = creator["groupId"]
        .as_i64()
        .map(|n| (n, 2))
        .or_else(|| creator["userId"].as_i64().map(|n| (n, 1)))
    {
        let author = lua.create_table()?;
        author.raw_set("Id", id)?;
        author.raw_set("Type", kind)?;
        author.raw_set("Name", creator["name"].as_str())?;
        author.raw_set("IsVerifiedCreator", creator["verified"].as_bool())?;
        t.raw_set("Creator", author)?;
    }
    Ok(Some(t))
}

pub(super) fn metadata(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<Start> {
    let id = integer(&args, 0, "GetAudioMetadataAsync", "id")?;
    if !(1..=9_007_199_254_740_991).contains(&id) {
        return Err(err("Invalid audio id"));
    }
    if let Some(row) = appearance_queries::session(ctx, "audioMetadata", id) {
        return Ok(Start::Ready(values(vec![codec::from_json(lua, &row)?])));
    }
    if ctx.borrow().snapshot["client_api"].get("audioMetadata").is_some() {
        return Ok(Start::Ready(values(vec![Value::Nil])));
    }
    if let Some(row) = client_data::lookup(lua, "audioMetadata", Some(&id.to_string()), None) {
        let result = if row["asset"]["id"].as_i64() == Some(id) {
            translate(lua, &row, 3)?.map_or(Value::Nil, Value::Table)
        } else {
            Value::Nil
        };
        return Ok(Start::Ready(values(vec![result])));
    }
    if ctx.borrow().snapshot["offline_sandbox"] == true {
        return Ok(Start::Ready(values(vec![Value::Nil])));
    }
    Ok(Start::Fetch(
        Request::Get(format!("{ROOT}/assets/{id}")),
        Rc::new(move |lua, row| {
            if row["asset"]["id"].as_i64() != Some(id) {
                return Ok(values(vec![Value::Nil]));
            }
            Ok(values(vec![
                translate(lua, row, 3)?.map_or(Value::Nil, Value::Table)
            ]))
        }),
    ))
}

fn search(
    lua: &Lua,
    ctx: &WorldRef,
    args: MultiValue,
    topic: &str,
    kind: &str,
    expected: i64,
) -> Result<Start> {
    if !matches!(args.get(1), Some(Value::String(_)))
        && ctx.borrow().snapshot["client_api"].get(topic).is_none()
    {
        if let Some(data) = client_data::lookup(lua, topic, None, None) {
            let rows = data.as_array().filter(|rows| rows.len() <= 10000)
                .ok_or_else(|| err("Invalid Creator Store catalog"))?;
            let out = lua.create_table()?;
            for row in rows {
                if let Some(item) = translate(lua, row, expected)? {
                    out.raw_push(item)?;
                }
            }
            return Ok(Start::Ready(values(vec![Value::Table(out), Value::Nil, Value::Boolean(true)])));
        }
    }
    if configured(ctx, topic) {
        let w = ctx.borrow();
        let rows = match w.snapshot["client_api"].get(topic) {
            Some(v) if v.is_array() => codec::from_json(lua, v)?,
            _ => Value::Table(lua.create_table()?),
        };
        return Ok(Start::Ready(values(vec![
            rows,
            Value::Nil,
            Value::Boolean(true),
        ])));
    }
    let Some(Value::String(query)) = args.front() else {
        return Err(err("Search text required"));
    };
    if query.as_bytes().len() > 256 {
        return Err(err("Search text too long"));
    }
    let mut url =
        url::Url::parse(&format!("{ROOT}/assets:search")).map_err(mlua::Error::external)?;
    {
        let mut fields = url.query_pairs_mut();
        fields
            .append_pair("searchCategoryType", kind)
            .append_pair("query", &query.to_str()?)
            .append_pair("maxPageSize", &PAGE.to_string());
        if let Some(Value::String(token)) = args.get(1) {
            if token.as_bytes().len() > 2048 {
                return Err(err("Search cursor too long"));
            }
            fields.append_pair("pageToken", &token.to_str()?);
        }
    }
    Ok(Start::Fetch(
        Request::Get(url.into()),
        Rc::new(move |lua, v| {
            let rows = v["creatorStoreAssets"]
                .as_array()
                .filter(|rows| rows.len() <= PAGE)
                .ok_or_else(|| err("Invalid Creator Store results"))?;
            let list = lua.create_table()?;
            for item in rows {
                if let Some(row) = translate(lua, item, expected)? {
                    list.raw_push(row)?;
                }
            }
            let next = match &v["nextPageToken"] {
                Json::Null => Value::Nil,
                Json::String(s) if s.is_empty() => Value::Nil,
                Json::String(s) if s.len() <= 2048 => Value::String(lua.create_string(s)?),
                _ => return Err(err("Invalid Creator Store cursor")),
            };
            Ok(values(vec![
                Value::Table(list),
                next,
                Value::Boolean(false),
            ]))
        }),
    ))
}
pub(super) fn audio(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<Start> {
    search(lua, ctx, args, "audioCatalog", "Audio", 3)
}
pub(super) fn models(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<Start> {
    search(lua, ctx, args, "freeModels", "Model", 10)
}
pub(super) fn decals(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<Start> {
    search(lua, ctx, args, "freeDecals", "Decal", 13)
}
