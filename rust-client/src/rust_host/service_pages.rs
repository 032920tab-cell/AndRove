//! Snapshot-backed pages. Only public scalar fields enter Luau.
use super::*;
const PAGE: usize = 50;
pub(super) struct LocalPages {
    class_name: &'static str,
    rows: Vec<Json>,
    start: usize,
}

impl LocalPages {
    pub(super) fn empty(class_name: &'static str) -> Self {
        Self {
            class_name,
            rows: Vec::new(),
            start: 0,
        }
    }
    fn finished(&self) -> bool {
        self.start + PAGE >= self.rows.len()
    }
}
impl UserData for LocalPages {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "Instance");
        fields.add_field_method_get("IsFinished", |_, this| Ok(this.finished()));
        fields.add_field_method_get("ClassName", |lua, this| lua.create_string(this.class_name));
        fields.add_field_method_get("Name", |lua, this| lua.create_string(this.class_name));
        fields.add_field_method_get("Parent", |_, _| Ok(Value::Nil));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(this.class_name.to_owned())
        });
        methods.add_meta_method_mut(
            MetaMethod::NewIndex,
            |_, _, (key, _): (String, Value)| -> mlua::Result<()> {
                Err(mlua::Error::RuntimeError(format!(
                    "property '{key}' is read-only"
                )))
            },
        );
        methods.add_method("GetCurrentPage", |lua, this, args: MultiValue| {
            if !args.is_empty() {
                return Err(mlua::Error::RuntimeError(
                    "GetCurrentPage takes no arguments".into(),
                ));
            }
            let result = lua.create_table()?;
            for (index, row) in this.rows[this.start..].iter().take(PAGE).enumerate() {
                result.raw_set(index + 1, values::from_json(lua, row)?)?;
            }
            Ok(result)
        });
        methods.add_method_mut("AdvanceToNextPageAsync", |_, this, args: MultiValue| {
            if !args.is_empty() {
                return Err(mlua::Error::RuntimeError(
                    "AdvanceToNextPageAsync takes no arguments".into(),
                ));
            }
            if !this.finished() {
                this.start += PAGE;
            }
            Ok(())
        });
        methods.add_method("IsA", |_, this, class: String| {
            Ok(class == this.class_name
                || class == "Pages"
                || class == "Instance"
                || class == "Object")
        });
    }
}

use crate::rust_host::{client_data, scoped_user};

fn rows(lua: &Lua, ctx: &WorldRef, topic: &str, id: i64) -> mlua::Result<Vec<Json>> {
    let record = client_data::keyed_record(lua, ctx, topic, &id.to_string());
    match record {
        None | Some(Json::Null) => Ok(Vec::new()),
        Some(Json::Array(rows)) if rows.len() <= 10000 => Ok(rows),
        _ => Err(mlua::Error::runtime(format!("Invalid {topic} page data"))),
    }
}

pub(super) fn friend_id(row: &Json) -> Option<i64> {
    let id = row.as_i64().or_else(|| row["Id"].as_i64()).or_else(|| row["id"].as_i64())?;
    ((1..=9_007_199_254_740_991).contains(&id)
        && ["Id", "id", "UserId", "userId"].iter()
            .all(|key| row.get(*key).is_none_or(|v| v.as_i64() == Some(id))))
        .then_some(id)
}

pub(super) fn contains_friend(lua: &Lua, ctx: &WorldRef, uid: i64, target: i64) -> mlua::Result<Option<bool>> {
    let mut found = false;
    let supplied = client_data::visit_membership(lua, ctx, uid, "friendPages", "friendPageChunks", |row| {
        found = friend_id(row) == Some(target);
        Ok(!found)
    })?;
    Ok(supplied.then_some(found))
}

pub(super) fn friends(
    lua: &Lua,
    ctx: &WorldRef,
    players: &str,
    args: MultiValue,
) -> mlua::Result<MultiValue> {
    let id = match scoped_user::argument(ctx, args.front())? {
        Some(uid) => uid,
        None => nonnegative_i64_arg(args.front(), "GetFriendsAsync", "userId")?,
    };
    let mut pages = LocalPages::empty("FriendPages");
    // Project each chunk before releasing it. Do not retain private fields
    // or duplicate the entire host list while resolving missing profiles.
    let mut rows = Vec::new();
    let mut collect = |row: &Json| {
        if let Some(uid) = friend_id(row).filter(|&uid| uid != id) {
            let name = row.get("Username").or_else(|| row.get("name"))
                .and_then(Json::as_str).filter(|s| !s.is_empty());
            let direct = name.map(|name| {
                let display = row.get("DisplayName").or_else(|| row.get("displayName"))
                    .and_then(Json::as_str).filter(|s| !s.is_empty()).unwrap_or(name);
                json!({"Id":uid,"Username":name,"DisplayName":display})
            });
            rows.push((uid, direct));
        }
        Ok(true)
    };
    if !client_data::visit_membership(lua, ctx, id, "friendPages", "friendPageChunks", &mut collect)? {
        let w = ctx.borrow();
        if id > 0 && w.snapshot["local_player"].as_str().is_some_and(|local| player_user_id(ctx, local) == id) {
            if let Some(list) = w.snapshot.get("friends").filter(|v| !v.is_null()) {
                for row in list.as_array().filter(|a| a.len() <= 10000)
                    .ok_or_else(|| mlua::Error::runtime("Invalid friends list"))? {
                    collect(row)?;
                }
            }
        }
    }
    let roster = (ctx.borrow().snapshot["offline_sandbox"] == true).then_some(players);
    let mut seen = std::collections::HashSet::new();
    let missing = rows.iter().filter_map(|(uid, direct)| {
        (direct.is_none() && seen.insert(*uid)).then_some(*uid)
    });
    let profiles = client_data::profiles(lua, ctx, missing, roster);
    seen.clear();
    for (uid, direct) in rows {
        if seen.contains(&uid) {
            continue;
        }
        let item = if let Some(item) = direct {
            item
        } else {
            let Some(profile) = profiles.get(&uid) else { continue };
            json!({"Id":uid,"Username":profile.username,"DisplayName":profile.display})
        };
        seen.insert(uid);
        pages.rows.push(item);
    }
    Ok(MultiValue::from_vec(vec![Value::UserData(
        lua.create_userdata(pages)?,
    )]))
}

pub(super) fn experience(lua: &Lua, ctx: &WorldRef, topic: &str) -> mlua::Result<Value> {
    let game = scoped_user::experience(ctx);
    let mut pages = LocalPages::empty("StandardPages");
    let place = topic == "gamePlaces";
    let (field, kind) = if place {
        ("PlaceId", "Asset")
    } else {
        ("ProductId", "Product")
    };
    let mut seen = std::collections::HashSet::new();
    for source in rows(lua, ctx, topic, game)? {
        let Some(id) = source.as_i64().or_else(|| source[field].as_i64()) else {
            continue;
        };
        let valid = |row: &Json| {
            product_info::validate_target(row, kind, id).is_ok()
                && row
                    .get("UniverseId")
                    .is_none_or(|v| v.as_i64() == Some(game))
                && row.get(field).is_none_or(|v| v.as_i64() == Some(id))
                && (!place || row.get("AssetTypeId").is_none_or(|v| v.as_i64() == Some(9)))
        };
        if seen.contains(&id) || !valid(&source) {
            continue;
        }
        let project = |row: &Json| {
            let name = row["Name"].as_str().filter(|s| !s.is_empty())?;
            if place {
                return Some(json!({"PlaceId":id,"Name":name}));
            }
            let mut item = json!({"ProductId":id,"Name":name});
            for key in ["PriceInRobux", "IconImageAssetId", "DeveloperProductId"] {
                if let Some(n) = row[key].as_u64().filter(|n| *n <= 9_007_199_254_740_991) {
                    item[key] = json!(n);
                }
            }
            if let Some(s) = row["Description"].as_str() {
                item["Description"] = json!(s);
            }
            Some(item)
        };
        let entry = if source.get("Name").is_some() {
            project(&source)
        } else {
            product_info::metadata(lua, ctx, kind, id, |record| {
                if !valid(record) || (place && record["AssetTypeId"].as_i64() != Some(9)) {
                    return None;
                }
                project(record)
            })
            .flatten()
        };
        if let Some(item) = entry {
            seen.insert(id);
            pages.rows.push(item);
        }
    }
    Ok(Value::UserData(lua.create_userdata(pages)?))
}

pub(super) fn places(
    lua: &Lua,
    ctx: &WorldRef,
    _: &str,
    _: MultiValue,
) -> mlua::Result<MultiValue> {
    Ok(MultiValue::from_vec(vec![experience(
        lua,
        ctx,
        "gamePlaces",
    )?]))
}
