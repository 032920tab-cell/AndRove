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

fn store_id(v: &Json) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|id| (1..=9_007_199_254_740_991).contains(id))
}
fn asset_reference(row: &Json) -> Option<i64> {
    store_id(row).or_else(|| {
        let fields = row.as_object()?;
        if fields.len() != 1 {
            return None;
        }
        store_id(fields.get("Id").or_else(|| fields.get("AssetId"))?)
    })
}

fn local_audio(lua: &Lua, row: &Json, expected: Option<i64>) -> Result<Option<Table>> {
    if !row.is_object() {
        return Ok(None);
    }
    let mut id = expected;
    for field in [row.get("Id"), row.get("AssetId"), row["asset"].get("id")]
        .into_iter()
        .flatten()
    {
        let Some(n) = store_id(field) else {
            return Ok(None);
        };
        if id.is_some_and(|v| v != n) {
            return Ok(None);
        }
        id = Some(n);
    }
    if row
        .get("AssetTypeId")
        .is_some_and(|v| v.as_i64() != Some(3))
    {
        return Ok(None);
    }
    if row.get("asset").is_some() {
        return translate(lua, row, 3);
    }
    let result = lua.create_table()?;
    result.raw_set("Id", id)?;
    for k in [
        "Title",
        "Name",
        "Artist",
        "Album",
        "Description",
        "CreateTime",
        "UpdateTime",
        "Created",
    ] {
        if let Some(s) = row[k].as_str() {
            result.raw_set(k, s)?;
        }
    }
    for k in ["Duration", "DurationInSeconds", "TrendScore", "Uses"] {
        if let Some(n) = row[k].as_f64().filter(|n| *n >= 0.) {
            result.raw_set(k, n)?;
        }
    }
    for k in ["AudioType", "AudioSubType"] {
        if row[k].is_string() || row[k].is_i64() {
            result.raw_set(k, codec::from_json(lua, &row[k])?)?;
        }
    }
    if let Some(s) = row["Tags"].as_str() {
        result.raw_set("Tags", s)?;
    } else if let Some(tags) = row["Tags"].as_array() {
        let list = lua.create_table()?;
        for s in tags.iter().filter_map(Json::as_str).take(64) {
            list.raw_push(s)?;
        }
        result.raw_set("Tags", list)?;
    }
    if let Some(creator) = row["Creator"].as_object() {
        let author = lua.create_table()?;
        for k in ["Id", "Type", "Name", "IsVerifiedCreator"] {
            if let Some(v) = creator
                .get(k)
                .filter(|v| v.is_string() || v.is_boolean() || v.is_i64())
            {
                author.raw_set(k, codec::from_json(lua, v)?)?;
            }
        }
        result.raw_set("Creator", author)?;
    }
    Ok(Some(result))
}

// None means no local source. A missing or invalid row in a supplied
// snapshot stays nil and cannot fall through to a provider or web request.
fn audio_record(lua: &Lua, ctx: &WorldRef, id: i64) -> Result<Option<Value>> {
    let key = id.to_string();
    let world = ctx.borrow();
    let provider;
    let row = if let Some(rows) = world.snapshot["client_api"].get("audioMetadata") {
        &rows[&key]
    } else {
        let Some(record) = client_data::lookup(lua, "audioMetadata", Some(&key), None) else {
            return Ok(None);
        };
        provider = record;
        &provider
    };
    Ok(Some(
        local_audio(lua, row, Some(id))?.map_or(Value::Nil, Value::Table),
    ))
}

fn audio_list(lua: &Lua, ctx: &WorldRef, rows: &Json) -> Result<Start> {
    let rows = rows
        .as_array()
        .filter(|a| a.len() <= 10000)
        .ok_or_else(|| err("Invalid audio catalog"))?;
    let mut seen = std::collections::HashSet::new();
    let out = lua.create_table()?;
    for row in rows {
        let item = if let Some(id) = asset_reference(row) {
            if seen.contains(&id) {
                continue;
            }
            let Some(Value::Table(item)) = audio_record(lua, ctx, id)? else {
                continue;
            };
            item
        } else {
            let Some(item) = local_audio(lua, row, None)? else {
                continue;
            };
            item
        };
        if let Some(id) = item.raw_get::<Option<i64>>("Id")? {
            if !seen.insert(id) {
                continue;
            }
        }
        out.raw_push(item)?;
    }
    Ok(Start::Ready(values(vec![
        Value::Table(out),
        Value::Nil,
        Value::Boolean(true),
    ])))
}

pub(super) fn metadata(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<Start> {
    let id = integer(&args, 0, "GetAudioMetadataAsync", "id")?;
    if !(1..=9_007_199_254_740_991).contains(&id) {
        return Err(err("Invalid audio id"));
    }
    if let Some(row) = audio_record(lua, ctx, id)? {
        return Ok(Start::Ready(values(vec![row])));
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

fn free_row(
    lua: &Lua,
    row: &Json,
    expected: i64,
    reference: Option<i64>,
    legacy: bool,
) -> Result<Option<Table>> {
    if !row.is_object()
        || row
            .get("AssetTypeId")
            .is_some_and(|v| v.as_i64() != Some(expected))
        || row.get("InfoType").is_some_and(|v| v != "Asset")
        || row["IsForSale"] == false
        || row["IsOffSale"] == true
        || row["IsContentDeleted"] == true
        || row["PriceStatus"] == "Off Sale"
        || row["IsFree"] == false
    {
        return Ok(None);
    }
    let mut id = reference;
    for field in [
        row.get("Id"),
        row.get("AssetId"),
        row.get("TargetId"),
        row["asset"].get("id"),
    ]
    .into_iter()
    .flatten()
    {
        let Some(n) = store_id(field) else {
            return Ok(None);
        };
        if id.is_some_and(|v| v != n) {
            return Ok(None);
        }
        id = Some(n);
    }
    let priced = row.get("PriceInRobux").is_some() || row.get("Price").is_some();
    for price in [
        row.get("PriceInRobux"),
        row.get("Price"),
        row.get("PriceInTickets"),
    ]
    .into_iter()
    .flatten()
    {
        if price.as_f64() != Some(0.) {
            return Ok(None);
        }
    }
    if row.get("asset").is_some() {
        return translate(lua, row, expected);
    }
    // Named snapshot entries predate typed store metadata and are already
    // curated. For all other sources require explicit type and zero price.
    if !legacy && (!priced || id.is_none() || row["AssetTypeId"].as_i64() != Some(expected)) {
        return Ok(None);
    }
    let Some(name) = row
        .get("Name")
        .or_else(|| row.get("AssetName"))
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let t = lua.create_table()?;
    t.raw_set("Name", name)?;
    t.raw_set("AssetId", id)?;
    if row.get("Id").is_some() {
        t.raw_set("Id", id)?;
    }
    t.raw_set("AssetName", row["AssetName"].as_str())?;
    t.raw_set(
        "CreatorName",
        row["CreatorName"]
            .as_str()
            .or_else(|| row["Creator"]["Name"].as_str()),
    )?;
    t.raw_set("AssetVersionId", store_id(&row["AssetVersionId"]))?;
    Ok(Some(t))
}

fn free_list(lua: &Lua, ctx: &WorldRef, data: &Json, expected: i64, legacy: bool) -> Result<Start> {
    let rows = data
        .as_array()
        .filter(|a| a.len() <= 10000)
        .ok_or_else(|| err("Invalid Creator Store catalog"))?;
    let out = lua.create_table()?;
    let mut seen = std::collections::HashSet::new();
    for row in rows {
        let item = if let Some(id) = asset_reference(row) {
            if seen.contains(&id) {
                continue;
            }
            crate::rust_host::services::product_info::metadata(lua, ctx, "Asset", id, |record| {
                free_row(lua, record, expected, Some(id), false)
            })
            .transpose()?
            .flatten()
        } else {
            free_row(lua, row, expected, None, legacy)?
        };
        let Some(item) = item else { continue };
        if let Some(id) = item.raw_get::<Option<i64>>("AssetId")? {
            if !seen.insert(id) {
                continue;
            }
        }
        out.raw_push(item)?;
    }
    Ok(Start::Ready(values(vec![
        Value::Table(out),
        Value::Nil,
        Value::Boolean(true),
    ])))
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
            if expected == 3 {
                return audio_list(lua, ctx, &data);
            }
            return free_list(lua, ctx, &data, expected, false);
        }
    }
    if configured(ctx, topic) {
        let w = ctx.borrow();
        let rows = match w.snapshot["client_api"].get(topic) {
            Some(v) if expected == 3 && v.is_array() => return audio_list(lua, ctx, v),
            Some(v) if v.is_array() => return free_list(lua, ctx, v, expected, true),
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
