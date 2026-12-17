//! Instance-based animation timelines use the same clip registry as AnimationTrack.
use super::*;

#[derive(Default)]
pub(super) struct Player {
    content: Json,
    pub(super) timeline: String,
    pub(super) graph: Option<animation_parameters::GraphSource>,
    pub(super) priority: Option<i32>,
    pub(super) posing: bool,
    pending: bool,
    playing: bool,
    ended: bool,
    failed: bool,
    images: Option<mlua::Table>,
}

impl Player {
    fn image_frames(&self, params: Option<&mlua::Table>) -> mlua::Result<Option<mlua::Table>> {
        let (Some(clips), Some(params)) = (&self.images, params) else {
            return Ok(None);
        };
        let Value::String(name) = params.raw_get::<Value>("Clip")? else {
            return Ok(None);
        };
        let Some(clip) = clips.raw_get::<Option<mlua::Table>>(name)? else {
            return Ok(None);
        };
        clip.raw_get("ends")
    }

    fn sources(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.timeline).chain(
            self.graph
                .as_ref()
                .and_then(|g| g.blend.as_ref())
                .into_iter()
                .flat_map(|b| b.stops.iter().skip(1).map(|(_, id)| id)),
        )
    }
}

// Run after the whole response batch has been committed, without holding
// a playback store borrow while publishing properties or firing signals.
pub(super) fn failed_inputs(lua: &Lua, ctx: &WorldRef) -> mlua::Result<()> {
    let mut store = ensure_store(lua);
    let Store {
        players,
        animation_errors,
        ..
    } = &mut *store;
    let mut stopped = Vec::new();
    for (id, player) in players {
        if player.images.is_some()
            || player.failed
            || !player.sources().any(|s| animation_errors.contains_key(s))
        {
            continue;
        }
        player.failed = true;
        player.pending = false;
        if player.posing {
            player.posing = false;
            player.playing = false;
            if ctx.borrow().nodes.is_live(id)
                && world::stored_property(ctx, id, "AnimationContent").unwrap_or_default()
                    == player.content
            {
                stopped.push(id.clone());
            }
        }
    }
    drop(store);
    stopped.sort_unstable();
    for id in stopped {
        publish(lua, ctx, &id, false, 0.)?;
        playback_event(lua, ctx, &id, "Stopped", vec![])?;
    }
    Ok(())
}

fn flag(ctx: &WorldRef, id: &str, key: &str, default: bool) -> bool {
    world::stored_property(ctx, id, key)
        .and_then(|v| v.as_bool())
        .unwrap_or(default)
}

fn number(ctx: &WorldRef, id: &str, key: &str, default: f64) -> f64 {
    world::stored_property(ctx, id, key)
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}

fn sync(lua: &Lua, ctx: &WorldRef, id: &str) -> mlua::Result<()> {
    let content = world::stored_property(ctx, id, "AnimationContent").unwrap_or_default();
    if ensure_store(lua)
        .players
        .get(id)
        .is_some_and(|p| p.content == content)
    {
        return Ok(());
    }
    let reference = if let Some(s) = content.as_str() {
        s.to_owned()
    } else if content["$content"]["source_type"] == 1 {
        let value = world::value_from_json(lua, ctx, &content)?;
        crate::rust_host::misc_values::content_uri(lua, Some(&value))?
            .map(|s| s.to_string_lossy())
            .unwrap_or_default()
    } else {
        String::new()
    };
    // A bad host record must not abort the frame pump or turn an image
    // into a request to the skeletal clip loader.
    let (images, invalid_image) =
        match crate::rust_host::engine_methods::animated_image_clips(lua, ctx, &reference) {
            Ok(images) => (images, false),
            Err(mlua::Error::RuntimeError(message)) => {
                crate::rust_host::source_helpers::engine_warning(lua, ctx, &message)?;
                (None, true)
            }
            Err(error) => return Err(error),
        };
    let mut store = ensure_store(lua);
    let graph = store.local_graphs.get(&reference).and_then(|g| g.source());
    let priority = store
        .local_graphs
        .get(&reference)
        .and_then(|g| g.properties.get("Priority")?["$enum"]["value"].as_i64())
        .and_then(|v| i32::try_from(v).ok());
    let timeline = graph.as_ref().map_or(reference, |g| g.id.clone());
    let mut player = Player {
        content,
        timeline,
        graph,
        priority,
        images,
        ..Player::default()
    };
    let failed = player.images.is_none()
        && player
            .sources()
            .any(|s| store.animation_errors.contains_key(s));
    player.failed = invalid_image || failed;
    player.pending = !player.failed && player.images.is_none();
    player.playing =
        !player.failed && !player.timeline.is_empty() && flag(ctx, id, "AutoPlay", true);
    player.posing = player.playing && player.images.is_none();
    let replaced = store.players.insert(id.to_owned(), player).is_some();
    drop(store);
    if replaced && number(ctx, id, "CurrentFrame", 0.) != 0. {
        world::set_engine_property(ctx, id, "CurrentFrame", json!(0), None)?;
        world::emit_property_changed(lua, ctx, id, "CurrentFrame")?;
    }
    if replaced && number(ctx, id, "TimePosition", 0.) != 0. {
        world::set_engine_property(ctx, id, "TimePosition", json!(0.), None)?;
        world::emit_property_changed(lua, ctx, id, "TimePosition")?;
    }
    Ok(())
}

fn publish(lua: &Lua, ctx: &WorldRef, id: &str, playing: bool, position: f64) -> mlua::Result<()> {
    let changed = flag(ctx, id, "IsPlaying", false) != playing;
    let moved = number(ctx, id, "TimePosition", 0.) != position;
    if moved {
        world::set_engine_property(ctx, id, "TimePosition", json!(position), None)?;
    }
    if changed {
        world::set_engine_property(ctx, id, "IsPlaying", json!(playing), None)?;
    }
    if changed {
        world::emit_property_changed(lua, ctx, id, "IsPlaying")?;
    }
    if moved {
        world::emit_property_changed(lua, ctx, id, "TimePosition")?;
    }
    Ok(())
}

pub(super) fn install(ctx: &WorldRef) {
    for method in ["Play", "Pause", "Stop"] {
        world::register_method_closure(ctx, "AnimationPlayer", method, move |lua, ctx, id, _| {
            if !ctx.borrow().nodes.is_live(id) {
                return Ok(MultiValue::new());
            }
            sync(lua, ctx, id)?;
            let mut position = number(ctx, id, "TimePosition", 0.);
            let mut store = ensure_store(lua);
            let Some(p) = store.players.get(id) else {
                return Ok(MultiValue::new());
            };
            let stopped = method == "Stop" && !p.ended && (p.playing || position != 0.);
            if method == "Play" && p.ended {
                let frames = p.image_frames(store.player_parameters.get(id))?;
                let duration = frames
                    .as_ref()
                    .map(|t| t.raw_get::<f64>(t.raw_len()))
                    .transpose()?;
                if let Some(length) = duration.or_else(|| {
                    store
                        .animation_clips
                        .get(&p.timeline)
                        .and_then(|clip| clip.get("length").and_then(Json::as_f64))
                }) {
                    let speed = number(ctx, id, "Speed", 1.);
                    if speed > 0. && position >= length {
                        position = 0.;
                    }
                    if speed < 0. && position <= 0. {
                        position = length;
                    }
                }
            }
            let p = store.players.get_mut(id).unwrap();
            if method != "Pause" {
                p.ended = false;
            }
            p.playing = method == "Play" && !p.failed;
            if method != "Pause" {
                p.posing = p.playing && p.images.is_none();
            }
            let active = p.playing && flag(ctx, id, "Enabled", true);
            drop(store);
            publish(
                lua,
                ctx,
                id,
                active,
                if method == "Stop" { 0. } else { position },
            )?;
            if stopped {
                playback_event(lua, ctx, id, "Stopped", vec![])?;
            }
            Ok(MultiValue::new())
        });
    }
}

pub(super) fn step(lua: &Lua, ctx: &WorldRef, elapsed: f64) -> mlua::Result<()> {
    if ctx.borrow().nodes.static_class_count(&["AnimationPlayer"]) == 0 {
        return Ok(());
    }
    let ids = ctx.borrow().nodes.class_ids("AnimationPlayer");
    for id in ids {
        if !ctx.borrow().nodes.is_live(&id) {
            continue;
        }
        sync(lua, ctx, &id)?;
        let mut store = ensure_store(lua);
        let Some(p) = store.players.get(&id) else {
            continue;
        };
        let active = p.playing && flag(ctx, &id, "Enabled", true);
        let mut requested = Vec::new();
        if active && p.pending {
            requested = p
                .sources()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 512
                        && !store.animation_requested.contains(*s)
                        && !store.animation_clips.contains_key(*s)
                        && !store.local_graphs.contains_key(*s)
                })
                .cloned()
                .collect::<Vec<_>>();
            let mut retry = false;
            // Keep only newly queued sources. Multiple graph inputs or
            // players can share a clip, and full queues retry next tick.
            requested.retain(|source| {
                if request_animation(&mut store, ctx, source) {
                    return true;
                }
                retry |= !store.animation_requested.contains(source);
                false
            });
            store.players.get_mut(&id).unwrap().pending = retry;
        }
        let p = &store.players[&id];
        let mut position = number(ctx, &id, "TimePosition", 0.);
        let mut ended = false;
        let frames = p.image_frames(store.player_parameters.get(&id))?;
        if active && !p.timeline.is_empty() {
            let length = if let Some(ends) = &frames {
                Some(ends.raw_get::<f64>(ends.raw_len())?)
            } else if p.images.is_some() {
                None
            } else {
                store.animation_clips.get(&p.timeline).and_then(|clip| {
                    clip.touch(store.clock);
                    clip.get("length").and_then(Json::as_f64)
                })
            };
            if let Some(length) = length.filter(|n| *n > 0.) {
                let rate = p
                    .graph
                    .as_ref()
                    .map_or(1., |g| g.rate(store.player_parameters.get(&id)));
                let delta = elapsed * number(ctx, &id, "Speed", 1.) * rate;
                let next = position + delta;
                if next.is_finite() && delta != 0. {
                    if flag(ctx, &id, "Loop", true) {
                        position = next.rem_euclid(length);
                    } else {
                        ended = if delta > 0. {
                            next >= length
                        } else {
                            next <= 0.
                        };
                        position = next.clamp(0., length);
                    }
                }
            }
        }
        let image = p.images.is_some();
        if ended {
            let p = store.players.get_mut(&id).unwrap();
            p.playing = false;
            p.ended = true;
            p.posing = false;
        }
        drop(store);
        if image {
            let mut index = 0;
            if let Some(ends) = frames {
                index = 1;
                let mut hi = ends.raw_len();
                while index < hi {
                    let mid = (index + hi) / 2;
                    if position < ends.raw_get::<f64>(mid)? {
                        hi = mid;
                    } else {
                        index = mid + 1;
                    }
                }
            }
            if number(ctx, &id, "CurrentFrame", 0.) != index as f64 {
                world::set_engine_property(ctx, &id, "CurrentFrame", json!(index), None)?;
                world::emit_property_changed(lua, ctx, &id, "CurrentFrame")?;
            }
        }
        for source in requested {
            content_status::publish(lua, ctx, &source, content_status::Status::Loading)?;
        }
        publish(lua, ctx, &id, active && !ended, position)?;
        if ended {
            playback_event(lua, ctx, &id, "Ended", vec![])?;
        }
    }
    Ok(())
}
