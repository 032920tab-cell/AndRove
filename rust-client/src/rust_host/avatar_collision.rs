//! Single-collider masks follow parts across local hierarchy changes.
use super::world::{self, WorldRef};
use mlua::{Function, Lua, Result, Value};
use serde_json::Value as Json;
use std::collections::HashMap;

const KEYS: [&str; 3] = ["CanCollide", "CanTouch", "CanQuery"];
struct Rig {
    humanoid: String,
    collider: String,
    detect: bool,
    original: HashMap<String, [bool; 3]>,
}
#[derive(Default)]
struct Rigs(HashMap<String, Rig>);

fn write(lua: &Lua, ctx: &WorldRef, id: &str, flags: [bool; 3]) -> Result<()> {
    for (key, value) in KEYS.into_iter().zip(flags) {
        if world::get_property(ctx, id, key).ok() != Some(Json::Bool(value)) {
            world::set_property(lua, ctx, id, key, Json::Bool(value))?;
        }
    }
    Ok(())
}

fn enter(lua: &Lua, ctx: &WorldRef, model: &str, id: &str, saved: Option<[bool; 3]>) -> Result<()> {
    let detect = {
        let mut rigs = lua.app_data_mut::<Rigs>().unwrap();
        let Some(rig) = rigs.0.get_mut(model) else {
            return Ok(());
        };
        if rig.collider == id || rig.original.contains_key(id) {
            return Ok(());
        }
        let flags = saved.unwrap_or_else(|| {
            KEYS.map(|key| {
                world::get_property(ctx, id, key)
                    .ok()
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true)
            })
        });
        rig.original.insert(id.to_owned(), flags);
        rig.detect
    };
    write(lua, ctx, id, [false, !detect, !detect])
}

fn release(lua: &Lua, ctx: &WorldRef, model: &str) -> Result<()> {
    let Some(rig) = lua
        .app_data_mut::<Rigs>()
        .and_then(|mut r| r.0.remove(model))
    else {
        return Ok(());
    };
    for (part, flags) in rig.original {
        if ctx.borrow().nodes.is_live(&part) {
            write(lua, ctx, &part, flags)?;
        }
    }
    Ok(())
}

pub(super) fn binding(lua: &Lua, ctx: &WorldRef) -> Result<Function> {
    let weak = std::rc::Rc::downgrade(ctx);
    lua.create_function(
        move |lua, (model, h, collider, detect): (Value, Value, Value, Option<bool>)| {
            let ctx = weak
                .upgrade()
                .ok_or_else(|| mlua::Error::runtime("world released"))?;
            let id = |v: &Value| {
                world::instance_id_in(v, &ctx)
                    .ok_or_else(|| mlua::Error::runtime("Expected instance"))
            };
            let model = id(&model)?;
            let humanoid = id(&h)?;
            if collider.is_nil() {
                if lua
                    .app_data_ref::<Rigs>()
                    .is_some_and(|r| r.0.get(&model).is_some_and(|rig| rig.humanoid == humanoid))
                {
                    release(lua, &ctx, &model)?;
                }
                return Ok(());
            }
            let collider = id(&collider)?;
            if lua.app_data_ref::<Rigs>().is_none() {
                lua.set_app_data(Rigs::default());
            }
            release(lua, &ctx, &model)?;
            lua.app_data_mut::<Rigs>().unwrap().0.insert(
                model.clone(),
                Rig {
                    humanoid,
                    collider,
                    detect: detect.unwrap_or(false),
                    original: HashMap::new(),
                },
            );
            for part in world::descendants(&ctx, &model) {
                if world::is_a(&ctx, &part, "BasePart") {
                    enter(lua, &ctx, &model, &part, None)?;
                }
            }
            Ok(())
        },
    )
}

pub(super) fn moved(
    lua: &Lua,
    ctx: &WorldRef,
    id: &str,
    old: Option<&str>,
    new: Option<&str>,
) -> Result<()> {
    let (from, to) = {
        let Some(rigs) = lua.app_data_ref::<Rigs>() else {
            return Ok(());
        };
        if rigs.0.is_empty() {
            return Ok(());
        }
        let w = ctx.borrow();
        let owner = |parent: Option<&str>| {
            let mut cursor = parent;
            for _ in 0..256 {
                let key = cursor?;
                if rigs.0.contains_key(key) {
                    return Some(key.to_owned());
                }
                cursor = w.nodes.ancestry_ref(key)?.2;
            }
            None
        };
        (owner(old), owner(new))
    };
    if from == to {
        return Ok(());
    }
    let children = world::descendants(ctx, id);
    for part in std::iter::once(id).chain(children.iter().map(String::as_str)) {
        if !world::is_a(ctx, part, "BasePart") {
            continue;
        }
        // Transfer the initial flags without a transient restore between rigs.
        let flags = from.as_ref().and_then(|model| {
            lua.app_data_mut::<Rigs>()
                .and_then(|mut r| r.0.get_mut(model)?.original.remove(part))
        });
        if let Some(model) = &to {
            enter(lua, ctx, model, part, flags)?;
        } else if let Some(flags) = flags {
            write(lua, ctx, part, flags)?;
        }
    }
    Ok(())
}

pub(super) fn destroying(lua: &Lua, ctx: &WorldRef, ids: &[String]) -> Result<()> {
    let release_ids = {
        let Some(mut rigs) = lua.app_data_mut::<Rigs>() else {
            return Ok(());
        };
        if rigs.0.is_empty() {
            return Ok(());
        }
        let mut release_ids = Vec::new();
        for (model, rig) in &mut rigs.0 {
            if ids.contains(model) || ids.contains(&rig.humanoid) || ids.contains(&rig.collider) {
                release_ids.push((model.clone(), rig.humanoid.clone()));
            }
            for id in ids {
                rig.original.remove(id);
            }
        }
        release_ids
    };
    for (model, humanoid) in release_ids {
        release(lua, ctx, &model)?;
        if !ids.contains(&humanoid) && ctx.borrow().nodes.is_live(&humanoid) {
            world::set_engine_property(
                ctx,
                &humanoid,
                "UsesAvatarCollider",
                Json::Bool(false),
                None,
            )?;
            world::emit_property_changed_direct(lua, ctx, &humanoid, "UsesAvatarCollider")?;
        }
    }
    Ok(())
}
