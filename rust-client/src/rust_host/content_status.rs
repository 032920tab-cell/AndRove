//! Report observed loader state. A lookup must never enqueue a download.
use super::*;
use crate::rust_host::{enums, signals};
use world::world_snapshot_meta::AssetKind;

pub(super) struct Cached {
    pub(super) status: Status,
    // A failed generic preload does not mean the audio decoder rejected this URI.
    pub(super) sound_decode_failed: bool,
    pub(super) kind: AssetKind,
    pub(super) revision: u64,
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub(super) enum Status {
    None,
    Loading,
    Success,
    Failure,
    TimedOut,
}

impl Status {
    pub(super) fn value(self, lua: &Lua) -> mlua::Result<Value> {
        let name = match self {
            Self::None => "None",
            Self::Loading => "Loading",
            Self::Success => "Success",
            Self::Failure => "Failure",
            Self::TimedOut => "TimedOut",
        };
        Ok(Value::UserData(enums::enum_item(
            lua,
            "AssetFetchStatus",
            name,
        )?))
    }
}

pub(super) fn revision(ctx: &WorldRef, kind: AssetKind, uri: &str) -> u64 {
    let w = ctx.borrow();
    if matches!(kind, AssetKind::Video) {
        return w.snapshot.video_revision(uri);
    }
    if matches!(kind, AssetKind::AnimatedImage) {
        if let Some(id) = crate::rust_host::engine_methods::asset_uri_id(uri) {
            return w.snapshot.animated_image_revision(&id.to_string());
        }
    }
    w.snapshot.asset_revision(kind)
}

fn state(store: &Store, ctx: &WorldRef, reference: &str) -> Status {
    if reference.is_empty() {
        return Status::None;
    }
    if store.animation_clips.contains_key(reference) || store.local_graphs.contains_key(reference) {
        return Status::Success;
    }
    if let Some(error) = store.animation_errors.get(reference) {
        return match error.as_str() {
            "timeout" | "timed_out" | "animation_timeout" => Status::TimedOut,
            _ => Status::Failure,
        };
    }
    if store.animation_requested.contains(reference) {
        return Status::Loading;
    }
    if let Some(status) = store.mixer.as_ref().and_then(|m|m.status(reference)) {
        return status;
    }
    if reference.starts_with("rbxasset://workspace/") {
        let key = world_key(ctx);
        let mut result = Status::None;
        for sound in &store.sounds {
            if sound.world_key != key || sound.asset != reference {
                continue;
            }
            if sound.loaded {
                return Status::Success;
            } else if sound.pending.is_some() {
                result = Status::Loading;
            } else if sound.decode_failed && result == Status::None {
                result = Status::Failure;
            }
        }
        if result != Status::None {
            return result;
        }
    }
    store.preloaded.get(reference)
        .filter(|entry| revision(ctx, entry.kind, reference) == entry.revision)
        .map_or(Status::None, |entry| entry.status)
}

pub(super) fn get(lua: &Lua, ctx: &WorldRef, reference: &str) -> Status {
    lua.app_data_ref::<Store>()
        .map_or(Status::None, |store| state(&store, ctx, reference))
}

fn key(reference: &str) -> String {
    format!("asset_status:{reference}")
}

fn reference(args: &MultiValue) -> mlua::Result<mlua::BorrowedStr> {
    let Some(Value::String(id)) = args.front() else {
        return Err(err("contentId must be a string"));
    };
    id.to_str()
}

// Count unique outstanding references, not every consumer or cached result.
pub(crate) fn queue_size(
    lua: &Lua,
    ctx: &WorldRef,
    _: &str,
    _: &str,
) -> mlua::Result<Option<Value>> {
    let Some(store) = lua.app_data_ref::<Store>() else {
        return Ok(Some(Value::Integer(0)));
    };
    let mut pending = HashSet::new();
    if let Some(mixer) = &store.mixer {
        pending.extend(mixer.pending_uris());
    }
    let key = world_key(ctx);
    for sound in &store.sounds {
        if sound.world_key == key && sound.pending.is_some() && !sound.asset.is_empty() {
            pending.insert(sound.asset.as_str());
        }
    }
    let audio_only = pending.iter().filter(|uri| !store.animation_requested.contains(**uri)).count();
    Ok(Some(Value::Integer((store.animation_requested.len() + audio_only) as _)))
}

pub(crate) fn query(
    lua: &Lua,
    ctx: &WorldRef,
    _: &str,
    args: MultiValue,
) -> mlua::Result<MultiValue> {
    #[cfg(test)]
    if let Some(store) = lua.app_data_ref::<Store>() {
        store.status_queries.set(store.status_queries.get() + 1);
    }
    let status = get(lua, ctx, &reference(&args)?);
    Ok(MultiValue::from_vec(vec![status.value(lua)?]))
}

pub(crate) fn changed(
    lua: &Lua,
    ctx: &WorldRef,
    id: &str,
    args: MultiValue,
) -> mlua::Result<MultiValue> {
    let signal = signals::signal(lua, ctx, id, &key(&reference(&args)?))?;
    Ok(MultiValue::from_vec(vec![signal]))
}

// Multiple Sound instances can share an asset. A failure is terminal only
// after the last pending decode; success is published on the first decode.
pub(super) fn decoded(lua: &Lua, ctx: &WorldRef, assets: Vec<(String, bool)>) -> mlua::Result<()> {
    for (i, (reference, _)) in assets.iter().enumerate() {
        if assets[..i].iter().any(|(id, _)| id == reference) {
            continue;
        }
        let status = get(lua, ctx, reference);
        if status == Status::Success {
            let added = assets[i..]
                .iter()
                .filter(|(id, ok)| *ok && id == reference)
                .count();
            let total = lua.app_data_ref::<Store>().map_or(0, |s| {
                s.sounds
                    .iter()
                    .filter(|sound| {
                        sound.world_key == world_key(ctx)
                            && sound.loaded
                            && sound.asset == *reference
                    })
                    .count()
            });
            if added == 0 || total != added {
                continue;
            }
        } else if status != Status::Failure {
            continue;
        }
        publish(lua, ctx, reference, status)?;
    }
    Ok(())
}

// Call after dropping Store borrows: a listener may query the status again.
pub(super) fn publish(
    lua: &Lua,
    ctx: &WorldRef,
    reference: &str,
    status: Status,
) -> mlua::Result<()> {
    let Some(service) = ctx.borrow().services.get("ContentProvider").cloned() else {
        return Ok(());
    };
    if lua.app_data_ref::<signals::SignalHubRef>().is_none() {
        return Ok(());
    }
    let signal = key(reference);
    if signals::has_receivers(lua, ctx, &service, &signal)? {
        playback_event(lua, ctx, &service, &signal, vec![status.value(lua)?])?;
    }
    if matches!(status, Status::Failure | Status::TimedOut)
        && signals::has_receivers(lua, ctx, &service, "AssetFetchFailed")?
    {
        playback_event(
            lua,
            ctx,
            &service,
            "AssetFetchFailed",
            vec![Value::String(lua.create_string(reference)?)],
        )?;
    }
    Ok(())
}
