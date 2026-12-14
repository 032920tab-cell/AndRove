//! Locale selection and session-local dictionary lookups for service translators.
use super::*;
use crate::rust_host::client_data;

fn tag(value: Json) -> Option<String> {
    let s = value.as_str()?;
    if !(2..=63).contains(&s.len())
        || !s.split('-').all(|part| {
            !part.is_empty() && part.len() <= 8 && part.bytes().all(|b| b.is_ascii_alphanumeric())
        })
    {
        return None;
    }
    Some(s.to_ascii_lowercase())
}

fn setting(lua: &Lua, ctx: &WorldRef, key: &str) -> Option<String> {
    client_data::keyed_record(lua, ctx, "clientSettings", key).and_then(tag)
}

pub(super) fn player_locale(lua: &Lua, ctx: &WorldRef, player: Option<&str>) -> String {
    if let Some(id) = player {
        if let Some(locale) = world::stored_property(ctx, id, "LocaleId").and_then(tag) {
            return locale;
        }
        let uid = player_user_id(ctx, id);
        if uid > 0 {
            if let Some(locale) =
                client_data::keyed_record(lua, ctx, "playerLocales", &uid.to_string()).and_then(tag)
            {
                return locale;
            }
        }
        if local_player_id(ctx).as_deref() != Some(id) {
            return "en-us".into();
        }
    }
    let service = ctx
        .borrow()
        .nodes
        .first_live_id_of_class("LocalizationService");
    service
        .and_then(|id| world::stored_property(ctx, &id, "RobloxLocaleId"))
        .and_then(tag)
        .or_else(|| setting(lua, ctx, "RobloxLocaleId"))
        .unwrap_or_else(|| "en-us".into())
}

pub(in crate::rust_host) fn locale_property(
    lua: &Lua,
    ctx: &WorldRef,
    id: &str,
    key: &str,
) -> mlua::Result<Option<Value>> {
    if world::stored_property(ctx, id, key).is_some() {
        return Ok(None);
    }
    let locale = if key == "LocaleId" {
        Some(player_locale(lua, ctx, Some(id)))
    } else {
        setting(lua, ctx, key)
    };
    locale
        .map(|s| lua.create_string(s).map(Value::String))
        .transpose()
}

pub(super) fn applies(context: &str, path: Option<&str>) -> bool {
    context.is_empty()
        || path.is_some_and(|path| {
            path == context
                || path
                    .strip_prefix(context)
                    .is_some_and(|tail| tail.starts_with('.'))
        })
}

pub(super) fn translation(
    lua: &Lua,
    ctx: &WorldRef,
    id: &str,
    locale: &str,
    kind: &str,
    text: &str,
    path: Option<&str>,
) -> Option<String> {
    if world::stored_property(ctx, id, "__LocalizationTable").is_some() || text.len() > 65536 {
        return None;
    }
    let key = format!("{kind}:{text}");
    let locale = tag(json!(locale))?;
    let w = ctx.borrow();
    let host;
    let value = if let Some(rows) = w.snapshot["client_api"].get("translations") {
        rows.get(&locale)?.get(&key)?
    } else {
        drop(w);
        host = client_data::lookup(lua, "translations", Some(&locale), Some(&key))?;
        &host
    };
    let result = match value {
        Json::String(s) => s.as_str(),
        Json::Object(rows) => rows
            .iter()
            .filter(|(context, v)| {
                applies(context, path) && v.as_str().is_some_and(|s| !s.is_empty())
            })
            .max_by_key(|(context, _)| context.len())?
            .1
            .as_str()?,
        _ => return None,
    };
    (!result.is_empty()).then(|| result.to_owned())
}
