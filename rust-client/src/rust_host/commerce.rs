//! Host-supplied public display data only. No checkout or entitlement changes.
use super::*;
use crate::rust_host::{client_data, scoped_user, services};
use serde_json::Value as Json;

fn unavailable() -> mlua::Error {
    mlua::Error::runtime("Commerce product information unavailable")
}

fn product_id(text: &str) -> Option<&str> {
    let id = text.strip_prefix("COM-").unwrap_or(text);
    (!id.is_empty()
        && id.len() <= 20
        && id.bytes().all(|v| v.is_ascii_digit())
        && id.parse::<u64>().ok()? > 0)
        .then_some(id)
}

fn display(lua: &Lua, row: &Json, benefit: bool) -> Result<Table> {
    if !row.is_object() {
        return Err(unavailable());
    }
    let out = lua.create_table()?;
    for key in ["Name", "Description", "DisplayPrice"] {
        if let Some(value) = row.get(key) {
            let text = value
                .as_str()
                .filter(|s| s.len() <= 16384)
                .ok_or_else(unavailable)?;
            out.raw_set(key, text)?;
        }
    }
    if let Some(value) = row.get("IsPurchasable") {
        out.raw_set("IsPurchasable", value.as_bool().ok_or_else(unavailable)?)?;
    }
    for key in [
        "IconImageAssetId",
        "AssetId",
        "DeveloperProductId",
        "ProductId",
        "BundleId",
    ] {
        if !benefit && key != "IconImageAssetId" {
            continue;
        }
        if let Some(value) = row.get(key) {
            out.raw_set(
                key,
                value
                    .as_i64()
                    .filter(|v| (0..=9_007_199_254_740_991).contains(v))
                    .ok_or_else(unavailable)?,
            )?;
        }
    }
    Ok(out)
}

fn product(lua: &Lua, ctx: &WorldRef, _: &str, args: MultiValue) -> Result<MultiValue> {
    let text = lua
        .coerce_string(args.front().cloned().unwrap_or(Value::Nil))?
        .ok_or_else(unavailable)?;
    let text = text.to_str()?;
    let id = product_id(&text).ok_or_else(unavailable)?;
    let game = scoped_user::experience(ctx);
    if game <= 0 {
        return Err(unavailable());
    }
    let key = game.to_string();
    let snapshot = ctx.borrow();
    // Snapshots may contain only some experiences or products. Explicit
    // nulls are tombstones and must not resurrect older provider records.
    let supplied = snapshot.snapshot["client_api"]["commerceProducts"]
        .get(&key)
        .and_then(|products| products.get(id));
    let provided;
    let row = if let Some(data) = supplied {
        data
    } else {
        drop(snapshot);
        provided = client_data::lookup(lua, "commerceProducts", Some(&key), Some(id))
            .ok_or_else(unavailable)?;
        &provided
    };
    if ["UniverseId", "universeId"]
        .iter()
        .any(|k| row.get(*k).is_some_and(|v| v.as_i64() != Some(game)))
        || ["CommerceProductId", "commerceProductId"].iter().any(|k| {
            row.get(*k).is_some_and(|v| {
                v.as_str().and_then(product_id) != Some(id)
                    && v.as_u64().is_none_or(|n| n.to_string() != id)
            })
        })
    {
        return Err(unavailable());
    }
    let result = lua.create_table()?;
    result.raw_set(
        "IsForSale",
        row["IsForSale"].as_bool().ok_or_else(unavailable)?,
    )?;
    result.raw_set("Item", display(lua, &row["Item"], false)?)?;
    let benefits = lua.create_table()?;
    if let Some(data) = row.get("Benefits") {
        for (index, value) in data
            .as_array()
            .filter(|v| v.len() <= 128)
            .ok_or_else(unavailable)?
            .iter()
            .enumerate()
        {
            benefits.raw_set(index + 1, display(lua, value, true)?)?;
        }
    }
    result.raw_set("Benefits", benefits)?;
    Ok(MultiValue::from_vec(vec![Value::Table(result)]))
}

pub(super) fn install(ctx: &WorldRef) {
    world::register_method(
        ctx,
        "CommerceService",
        "GetCommerceProductInfoAsync",
        product,
    );
    world::register_method(
        ctx,
        "CommerceService",
        "UserEligibleForRealWorldCommerceAsync",
        |lua, ctx, _, _| {
            let player = services::live_local_player(&ctx.borrow()).map(str::to_owned);
            let eligible = player
                .map(|p| services::player_user_id(ctx, &p))
                .filter(|id| *id > 0)
                .and_then(|id| {
                    client_data::keyed_record(lua, ctx, "commerceEligibility", &id.to_string())
                })
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            Ok(MultiValue::from_vec(vec![Value::Boolean(eligible)]))
        },
    );
}
