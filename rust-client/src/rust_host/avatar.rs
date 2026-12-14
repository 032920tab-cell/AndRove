//! Local appearance authoring. Fetch and validate catalog data before
//! changing a rig. All Instance work stays on the owning VM thread.
use super::{
    playback, signals, values,
    world::{self, WorldRef},
};
use mlua::{Function, Lua, MultiValue, Value};
use std::rc::Rc;

#[path = "avatar_assets.rs"]
mod assets;
#[cfg(test)]
#[path = "avatar_tests.rs"]
mod tests;

fn load(lua: &Lua, ctx: &WorldRef) -> mlua::Result<mlua::Table> {
    let weak = Rc::downgrade(ctx);
    let current = move || {
        weak.upgrade()
            .ok_or_else(|| mlua::Error::runtime("world was released"))
    };
    let world = current.clone();
    let finished = lua.create_function(move |lua, (h, d): (Value, Value)| {
        let ctx = world()?;
        let id = world::instance_id_in(&h, &ctx)
            .ok_or_else(|| mlua::Error::runtime("invalid Humanoid"))?;
        signals::fire(
            lua,
            &ctx,
            &id,
            "ApplyDescriptionFinished",
            MultiValue::from_vec(vec![d]),
        )
    })?;
    let world = current.clone();
    let copy = lua.create_function(move |lua, d: Value| {
        let ctx = world()?;
        let id = world::instance_id_in(&d, &ctx)
            .filter(|id| world::is_a(&ctx, id, "HumanoidDescription"))
            .ok_or_else(|| mlua::Error::runtime("expected a HumanoidDescription"))?;
        world::clone_instance_tree(lua, &ctx, &id, false)
    })?;
    let world = current.clone();
    let readiness =
        lua.create_function(move |lua, uri: String| playback::emote_ready(lua, &world()?, &uri))?;
    let world = current.clone();
    let mesh = lua.create_function(move |_, (obj, uri): (Value, String)| {
        let ctx = world()?;
        let id = world::instance_id_in(&obj, &ctx)
            .filter(|id| world::is_a(&ctx, id, "MeshPart"))
            .ok_or_else(|| mlua::Error::runtime("expected a MeshPart"))?;
        world::set_engine_property(&ctx, &id, "MeshId", serde_json::json!(uri), None)?;
        Ok(())
    })?;
    let init = lua
        .load(include_str!("avatar.luau"))
        .set_name("Avatar")
        .eval::<Function>()?;
    init.call((
        lua.create_function(assets::load)?,
        finished,
        copy,
        readiness,
        mesh,
    ))
}
fn getter(lua: &Lua, ctx: &WorldRef, _: &str, name: &str) -> mlua::Result<Option<Value>> {
    const SLOT: &str = "Rove.Appearance";
    let library = match lua.named_registry_value::<Option<mlua::Table>>(SLOT)? {
        Some(v) => v,
        None => {
            let v = load(lua, ctx)?;
            lua.set_named_registry_value(SLOT, &v)?;
            v
        }
    };
    Ok(Some(Value::Function(library.get(name)?)))
}

pub(super) fn install(ctx: &WorldRef) {
    for name in [
        "ApplyDescription",
        "ApplyDescriptionAsync",
        "ApplyDescriptionReset",
        "ApplyDescriptionResetAsync",
        "PlayEmote",
        "PlayEmoteAsync",
    ] {
        world::register_class_keyed_getter(ctx, "Humanoid", name, getter);
    }
    for name in [
        "CreateHumanoidModelFromDescription",
        "CreateHumanoidModelFromDescriptionAsync",
    ] {
        world::register_class_keyed_getter(ctx, "Players", name, getter);
    }
}
