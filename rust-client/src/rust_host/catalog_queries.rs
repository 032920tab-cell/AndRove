//! Fixed, read-only public catalog routes. Local snapshots override web
//! requests, including a deliberately empty catalog. Public responses cannot
//! prove a player's ownership, spending eligibility, or editing permissions.
use super::{appearance_queries::session, *};
use crate::rust_host::{enums, values as codec};
use mlua::{LuaSerdeExt, Result};
use serde_json::json;

fn id(args: &MultiValue, at: usize) -> Result<i64> {
    let n = integer(args, at, "catalog", "id")?;
    if !(1..=9_007_199_254_740_991).contains(&n) {
        return Err(err("Invalid catalog id"));
    }
    Ok(n)
}
fn item_type(lua: &Lua, args: &MultiValue) -> Result<(&'static str, &'static str)> {
    match enums::cast_enum_arg(lua, "AvatarItemType", args.get(1), 2)? {
        1 => Ok(("Asset", "items")),
        2 => Ok(("Bundle", "bundles")),
        _ => Err(err("Invalid item type")),
    }
}
fn has_topic(ctx: &WorldRef, key: &str) -> bool {
    ctx.borrow()
        .snapshot
        .get("client_api")
        .and_then(|v| v.get(key))
        .is_some()
}
fn ready(lua: &Lua, v: Json) -> Result<Start> {
    Ok(Start::Ready(values(vec![codec::from_json(lua, &v)?])))
}
fn require(lua: &Lua, ctx: &WorldRef, key: &str, n: i64) -> Result<Start> {
    ready(
        lua,
        session(ctx, key, n).ok_or_else(|| err("Item not available in this session"))?,
    )
}
fn field_name(key: &str) -> String {
    let mut s = key.to_string();
    if let Some(first) = s.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    s
}

// Translate the catalog's lowerCamelCase dictionaries. Do not interpret
// arbitrary response fields as engine values or object references.
fn convert(lua: &Lua, v: &Json, depth: u8) -> Result<Value> {
    if depth > 16 {
        return Err(err("Catalog response too deeply nested"));
    }
    match v {
        Json::Array(a) => {
            let t = lua.create_table_with_capacity(a.len(), 0)?;
            for (i, row) in a.iter().enumerate() {
                t.raw_set(i + 1, convert(lua, row, depth + 1)?)?;
            }
            Ok(Value::Table(t))
        }
        Json::Object(map) => {
            let t = lua.create_table_with_capacity(0, map.len())?;
            for (key, value) in map {
                if value.is_null()
                    || matches!(
                        key.as_str(),
                        "owned" | "isPurchasable" | "isEditable" | "timedOptions"
                    )
                {
                    continue;
                }
                let enum_name = match key.as_str() {
                    "assetType" => Some("AssetType"),
                    "bundleType" => Some("BundleType"),
                    _ => None,
                };
                let field = field_name(key);
                if let Some(name) =
                    enum_name.and_then(|ty| enums::catalog_name(ty, value.as_i64()?))
                {
                    t.raw_set(field, name)?;
                } else if key == "bodyColors" && value.is_object() {
                    let colors = lua.create_table()?;
                    for (k, hex) in value.as_object().unwrap() {
                        if let Some(c) = color3_hex(hex.as_str()) {
                            colors.raw_set(field_name(k), codec::from_json(lua, &c)?)?;
                        }
                    }
                    t.raw_set(field, colors)?;
                } else {
                    t.raw_set(field, convert(lua, value, depth + 1)?)?;
                }
            }
            Ok(Value::Table(t))
        }
        _ => lua.to_value(v),
    }
}

fn check(v: &Json, n: i64) -> Result<()> {
    if v.get("id").and_then(Json::as_i64) != Some(n) {
        return Err(err("Catalog item unavailable"));
    }
    Ok(())
}

pub(super) fn bundle(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<Start> {
    let n = id(&args, 0)?;
    if has_topic(ctx, "bundles") {
        return require(lua, ctx, "bundles", n);
    }
    Ok(Start::Fetch(
        Request::Get(format!("https://catalog.roblox.com/v1/bundles/{n}/details")),
        Rc::new(move |lua, v| {
            check(v, n)?;
            let t = lua.create_table()?;
            for k in ["id", "name", "description", "bundleType", "items"] {
                if let Some(value) = v.get(k) {
                    t.raw_set(field_name(k), convert(lua, value, 0)?)?;
                }
            }
            Ok(values(vec![Value::Table(t)]))
        }),
    ))
}

pub(super) fn recommendations(
    lua: &Lua,
    ctx: &WorldRef,
    _: &str,
    args: MultiValue,
) -> Result<Start> {
    let n = integer(&args, 0, "GetRecommendedBundlesAsync", "bundleId")?;
    if !(0..=9_007_199_254_740_991).contains(&n) {
        return Err(err("Invalid bundle id"));
    }
    if has_topic(ctx, "recommendedBundles") {
        return ready(
            lua,
            session(ctx, "recommendedBundles", n).unwrap_or(json!([])),
        );
    }
    Ok(Start::Fetch(
        Request::Get(format!(
            "https://catalog.roblox.com/v1/bundles/{n}/recommendations?limit=10"
        )),
        Rc::new(|lua, v| {
            let rows = v
                .get("data")
                .filter(|v| v.is_array())
                .ok_or_else(|| err("Bundle recommendations unavailable"))?;
            Ok(values(vec![convert(lua, rows, 0)?]))
        }),
    ))
}

pub(super) fn item(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<Start> {
    let n = id(&args, 0)?;
    let (kind, key) = item_type(lua, &args)?;
    if has_topic(ctx, key) {
        return require(lua, ctx, key, n);
    }
    Ok(Start::Fetch(
        Request::Get(format!(
            "https://catalog.roblox.com/v1/catalog/items/{n}/details?itemType={kind}"
        )),
        Rc::new(move |lua, v| {
            check(v, n)?;
            if v["itemType"] != kind {
                return Err(err("Unexpected item type"));
            }
            Ok(values(vec![convert(lua, v, 0)?]))
        }),
    ))
}

pub(super) fn batch(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<Start> {
    let Some(Value::Table(ids)) = args.front() else {
        return Err(err("Expected item ids"));
    };
    let (kind, key) = item_type(lua, &args)?;
    if ids.raw_len() > 100 {
        return Err(err("Expected at most 100 ids"));
    }
    let mut selected = Vec::with_capacity(ids.raw_len());
    for i in 1..=ids.raw_len() {
        let n = ids.raw_get::<f64>(i)?;
        if !(1.0..=9_007_199_254_740_991.).contains(&n) || n.fract() != 0. {
            return Err(err("Invalid catalog id"));
        }
        selected.push(n as i64);
    }
    if selected.is_empty() || has_topic(ctx, key) {
        let out: Vec<_> = selected
            .iter()
            .filter_map(|n| session(ctx, key, *n))
            .collect();
        return ready(lua, Json::Array(out));
    }
    let items: Vec<_> = selected
        .iter()
        .map(|n| json!({"itemType":kind,"id":n}))
        .collect();
    let body = json!({"items":items}).to_string();
    Ok(Start::Fetch(
        Request::PostJson(
            "https://catalog.roblox.com/v1/catalog/items/details".into(),
            body,
        ),
        Rc::new(move |lua, v| {
            let rows = v
                .get("data")
                .and_then(Json::as_array)
                .ok_or_else(|| err("Catalog unavailable"))?;
            let by_id: HashMap<_, _> = rows
                .iter()
                .filter(|v| v["itemType"] == kind)
                .filter_map(|v| Some((v.get("id")?.as_i64()?, v)))
                .collect();
            let out = lua.create_table_with_capacity(selected.len(), 0)?;
            for id in &selected {
                if let Some(row) = by_id.get(id) {
                    out.raw_push(convert(lua, row, 0)?)?;
                }
            }
            Ok(values(vec![Value::Table(out)]))
        }),
    ))
}

pub(super) fn outfit(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<Start> {
    let n = id(&args, 0)?;
    if has_topic(ctx, "outfitDetails") {
        return require(lua, ctx, "outfitDetails", n);
    }
    let finish: Finish = Rc::new(move |lua, v| {
        let data = v.get("outfitModel").unwrap_or(v);
        check(data, n)?;
        let t = convert(lua, data, 0)?;
        if let Value::Table(row) = &t {
            row.raw_set("IsEditable", false)?;
        }
        Ok(values(vec![t]))
    });
    if let Some(row) = session(ctx, "outfitAvatar", n) {
        return Ok(Start::Ready(finish(lua, &row)?));
    }
    Ok(Start::Fetch(
        Request::Get(format!("https://avatar.roblox.com/v4/outfits/{n}/details")),
        finish,
    ))
}

// V1 returns bundle details rather than marketplace search rows. Project
// only the documented fields present in the response. A public price does
// not imply availability or ownership for the current player.
fn bundle_summary(lua: &Lua, row: &Json) -> Result<mlua::Table> {
    let id = row["id"]
        .as_i64()
        .filter(|id| *id > 0)
        .ok_or_else(|| err("Invalid bundle"))?;
    let entry = lua.create_table()?;
    entry.raw_set("Id", id)?;
    entry.raw_set("ItemType", "Bundle")?;
    for key in ["name", "description", "bundleType", "isRecolorable"] {
        if let Some(value) = row.get(key) {
            entry.raw_set(field_name(key), convert(lua, value, 0)?)?;
        }
    }
    for (source, key, target) in [
        (row, "items", "BundledItems"),
        (&row["creator"], "id", "CreatorTargetId"),
        (&row["creator"], "name", "CreatorName"),
        (&row["creator"], "type", "CreatorType"),
        (
            &row["creator"],
            "hasVerifiedBadge",
            "CreatorHasVerifiedBadge",
        ),
        (&row["product"], "id", "ProductId"),
        (&row["product"], "priceInRobux", "Price"),
        (&row["product"], "noPriceText", "PriceStatus"),
        (
            &row["collectibleItemDetail"],
            "collectibleItemId",
            "CollectibleItemId",
        ),
    ] {
        if let Some(v) = source.get(key).filter(|v| !v.is_null()) {
            entry.raw_set(target, convert(lua, v, 0)?)?;
        }
    }
    Ok(entry)
}

pub(super) fn bundles_by_asset(
    lua: &Lua,
    ctx: &WorldRef,
    _: &str,
    args: MultiValue,
) -> Result<Start> {
    let n = id(&args, 0)?;
    let limit = integer(&args, 1, "GetBundlesByAssetIdAsync", "limit")?;
    if !matches!(limit, 10 | 25 | 50 | 100) {
        return Err(err("Expected a page size of 10, 25, 50 or 100"));
    }
    if has_topic(ctx, "bundlesByAsset") {
        let input = session(ctx, "bundlesByAsset", n).unwrap_or_else(|| json!([]));
        let mut records = Vec::new();
        for row in input.as_array().ok_or_else(|| err("Invalid bundle list"))? {
            if let Some(key) = row.as_i64() {
                if let Some(bundle) = session(ctx, "bundles", key) {
                    records.push(bundle)
                }
            } else if row.is_object() {
                records.push(row.clone())
            }
        }
        return ready(lua, Json::Array(records));
    }
    let mut url =
        format!("https://catalog.roblox.com/v1/assets/{n}/bundles?limit={limit}&sortOrder=Asc");
    if let Some(Value::String(s)) = args.get(2) {
        let bytes = s.as_bytes();
        if bytes.len() > 2048 {
            return Err(err("Catalog cursor too long"));
        }
        url.push_str("&cursor=");
        url.extend(url::form_urlencoded::byte_serialize(&bytes));
    }
    Ok(Start::Fetch(
        Request::Get(url),
        Rc::new(move |lua, v| {
            let list = v["data"]
                .as_array()
                .filter(|a| a.len() <= limit as usize)
                .ok_or_else(|| err("Invalid bundle page"))?;
            let rows = lua.create_table_with_capacity(list.len(), 0)?;
            for row in list {
                rows.raw_push(bundle_summary(lua, row)?)?
            }
            let cursor = match &v["nextPageCursor"] {
                Json::Null => Value::Nil,
                Json::String(s) if s.is_empty() => Value::Nil,
                Json::String(s) if s.len() <= 2048 => Value::String(lua.create_string(s)?),
                _ => return Err(err("Invalid bundle cursor")),
            };
            Ok(values(vec![Value::Table(rows), cursor]))
        }),
    ))
}
