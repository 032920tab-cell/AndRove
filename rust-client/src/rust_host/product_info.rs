//! Read-only marketplace metadata. A product ID is not necessarily the
//! target asset ID. Never derive purchase rights from display records.
use super::*;
use crate::rust_host::{client_data, scoped_user};
use mlua::Table;

fn invalid() -> mlua::Error {
    mlua::Error::runtime("Product information unavailable")
}

fn positive(row: &Json, field: &str) -> Option<i64> {
    row[field]
        .as_i64()
        .filter(|n| (1..=9_007_199_254_740_991).contains(n))
}

fn public_info(lua: &Lua, row: &Json, kind: &str, id: i64) -> mlua::Result<Table> {
    let target = match kind {
        "Asset" => "AssetId",
        "Product" => "ProductId",
        "GamePass" => "GamePassId",
        "Bundle" => "BundleId",
        "Subscription" => "SubscriptionId",
        _ => return Err(invalid()),
    };
    if id <= 0
        || id > 9_007_199_254_740_991
        || row.get("InfoType").is_some_and(|v| v != kind)
        || [target, "TargetId"].iter().any(|&field| {
            row.get(field)
                .is_some_and(|_| positive(row, field) != Some(id))
        })
    {
        return Err(invalid());
    }
    let out = lua.create_table()?;
    out.raw_set("Name", row["Name"].as_str().ok_or_else(invalid)?)?;
    out.raw_set(target, id)?;
    out.raw_set("TargetId", id)?;
    for key in [
        "Description",
        "ProductType",
        "Created",
        "Updated",
        "CollectibleItemId",
        "CollectibleProductId",
        "SaleLocationType",
        "PriceStatus",
    ] {
        if let Some(value) = row[key].as_str() {
            out.raw_set(key, value)?;
        }
    }
    for key in [
        "AssetId",
        "ProductId",
        "DeveloperProductId",
        "AssetTypeId",
        "IconImageAssetId",
        "PriceInRobux",
        "PriceInTickets",
        "Sales",
        "Remaining",
        "MinimumMembershipLevel",
        "ContentRatingTypeId",
        "UserBasePriceInRobux",
        "PriceDiscountPercentage",
        "UniverseId",
    ] {
        if let Some(value) = row[key]
            .as_i64()
            .filter(|v| (0..=9_007_199_254_740_991).contains(v))
        {
            out.raw_set(key, value)?;
        }
    }
    for key in [
        "IsForSale",
        "IsPublicDomain",
        "IsLimited",
        "IsLimitedUnique",
        "IsNew",
        "IsContentDeleted",
        "IsRegionalPricingEnabled",
        "CanBeSoldInThisGame",
    ] {
        if let Some(value) = row[key].as_bool() {
            out.raw_set(key, value)?;
        }
    }
    if let Some(creator) = row.get("Creator").filter(|v| v.is_object()) {
        let author = lua.create_table()?;
        for key in ["Id", "CreatorTargetId"] {
            if let Some(value) = positive(creator, key) {
                author.raw_set(key, value)?;
            }
        }
        author.raw_set("Name", creator["Name"].as_str())?;
        author.raw_set("CreatorType", creator["CreatorType"].as_str())?;
        author.raw_set("HasVerifiedBadge", creator["HasVerifiedBadge"].as_bool())?;
        out.raw_set("Creator", author)?;
    }
    Ok(out)
}

pub(super) fn lookup(
    lua: &Lua,
    ctx: &WorldRef,
    kind: &str,
    id: i64,
) -> mlua::Result<Option<Table>> {
    let key = id.to_string();
    if let Some(data) = ctx.borrow().snapshot["client_api"].get("productInfo") {
        return public_info(lua, &data[kind][&key], kind, id).map(Some);
    }
    if let Some(row) = client_data::lookup(lua, "productInfo", Some(kind), Some(&key)) {
        return public_info(lua, &row, kind, id).map(Some);
    }
    if kind == "Product" {
        let game = scoped_user::experience(ctx);
        if let Some(data) =
            client_data::keyed_record(lua, ctx, "developerProducts", &game.to_string())
        {
            let rows = data
                .as_array()
                .filter(|rows| rows.len() <= 10000)
                .ok_or_else(invalid)?;
            let row = rows
                .iter()
                .find(|row| {
                    positive(row, "ProductId") == Some(id)
                        && row
                            .get("UniverseId")
                            .is_none_or(|v| v.as_i64() == Some(game))
                })
                .ok_or_else(invalid)?;
            return public_info(lua, row, kind, id).map(Some);
        }
    }
    Ok(None)
}
