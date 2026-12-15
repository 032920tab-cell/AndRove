use super::*;

// Normalize only outfit schema keys. Arbitrary dictionary keys (e.g. names)
// must not be lowercased, and an explicit snapshot wins over a provider.
pub(super) fn record(lua: &Lua, ctx: &WorldRef, id: i64) -> Result<Option<Json>> {
    let key = id.to_string();
    let snapshot = ["outfitDetails", "outfitAvatar"]
        .iter()
        .any(|t| ctx.borrow().snapshot["client_api"].get(*t).is_some());
    let read = |topic| {
        if snapshot {
            session(ctx, topic, id)
        } else {
            crate::rust_host::client_data::lookup(lua, topic, Some(&key), None)
        }
    };
    let details = read("outfitDetails");
    let summary = details.is_some();
    let Some(mut row) = details.or_else(|| read("outfitAvatar")) else {
        return if snapshot {
            Err(err("Outfit not available in this session"))
        } else {
            Ok(None)
        };
    };
    normalize_record(&mut row, id)?;
    if summary && row.get("assets").is_none() {
        if let Some(mut full) = read("outfitAvatar") {
            normalize_record(&mut full, id)?;
            for (k, v) in full.as_object_mut().unwrap().iter_mut() {
                if row.get(k).is_none() {
                    row[k] = v.take();
                }
            }
        }
    }
    Ok(Some(row))
}

fn normalize_record(row: &mut Json, id: i64) -> Result<()> {
    if let Some(inner) = row.get_mut("outfitModel") {
        *row = inner.take();
    }
    fn normalize(row: &mut Json, keys: &[&str]) -> Result<()> {
        let fields = row
            .as_object_mut()
            .ok_or_else(|| err("Invalid outfit record"))?;
        for &key in keys {
            let mut alias = key.to_owned();
            alias[..1].make_ascii_uppercase();
            if let Some(value) = fields.remove(&alias) {
                if fields.get(key).is_some_and(|v| v != &value) {
                    return Err(err("Conflicting outfit fields"));
                }
                fields.insert(key.to_owned(), value);
            }
        }
        Ok(())
    }
    normalize(
        row,
        &[
            "id",
            "name",
            "assets",
            "scale",
            "scales",
            "bodyColors",
            "bodyColor3s",
            "emotes",
        ],
    )?;
    if row.get("id").is_some_and(|v| v.as_i64() != Some(id)) {
        return Err(err("Unexpected outfit id"));
    }
    row["id"] = id.into();
    for key in ["scale", "scales"] {
        if let Some(scale) = row.get_mut(key) {
            normalize(
                scale,
                &["width", "height", "head", "depth", "proportion", "bodyType"],
            )?;
        }
    }
    for key in ["bodyColors", "bodyColor3s"] {
        if let Some(colors) = row.get_mut(key) {
            normalize(
                colors,
                &[
                    "headColor",
                    "torsoColor",
                    "leftArmColor",
                    "rightArmColor",
                    "leftLegColor",
                    "rightLegColor",
                    "headColor3",
                    "torsoColor3",
                    "leftArmColor3",
                    "rightArmColor3",
                    "leftLegColor3",
                    "rightLegColor3",
                ],
            )?;
        }
    }
    if let Some(assets) = row.get_mut("assets") {
        for item in assets
            .as_array_mut()
            .filter(|a| a.len() <= 10000)
            .ok_or_else(|| err("Invalid outfit assets"))?
        {
            normalize(item, &["id", "name", "assetType", "meta"])?;
            if let Some(meta) = item.get_mut("meta").filter(|v| v.is_object()) {
                normalize(
                    meta,
                    &["order", "puffiness", "position", "rotation", "scale"],
                )?;
            }
            if let Some(ty) = item.get_mut("assetType") {
                if ty.is_object() {
                    normalize(ty, &["id", "name"])?;
                }
                let code = ty.as_i64().or_else(|| ty["id"].as_i64()).or_else(|| {
                    let name = ty.as_str().or_else(|| ty["name"].as_str())?;
                    crate::rust_host::enums::catalog_iter("AssetType")?
                        .find(|(n, _)| *n == name)
                        .map(|(_, v)| i64::from(v))
                });
                if let Some(code) = code {
                    let name = crate::rust_host::enums::catalog_name("AssetType", code)
                        .or_else(|| ty["name"].as_str());
                    *ty = serde_json::json!({"id":code,"name":name});
                }
            }
        }
    }
    if let Some(emotes) = row.get_mut("emotes").and_then(Json::as_array_mut) {
        for emote in emotes {
            normalize(emote, &["name", "assetId", "slot"])?;
        }
    }
    Ok(())
}
