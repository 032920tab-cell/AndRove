//! AnimationTrack parameter state. Keep it separate from Instance attributes
//! and from the keyframe player: parameters don't turn a sequence into a graph.
use super::*;

#[derive(serde::Serialize)]
pub(super) struct LocalGraph {
    pub name: String,
    pub properties: serde_json::Map<String, Json>,
    pub defaults: serde_json::Map<String, Json>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<GraphNode>,
}

#[derive(serde::Serialize)]
pub(super) struct GraphNode {
    pub name: String,
    pub properties: serde_json::Map<String, Json>,
    pub attributes: serde_json::Map<String, Json>,
    // Value nodes have no ordered pose inputs.
    pub pins: Option<Vec<String>>,
}

pub(super) fn add_methods<M: UserDataMethods<TrackHandle>>(m: &mut M) {
    m.add_method("GetParameter", |_, track, key: mlua::LuaString| {
        let parameters = track.state.borrow().parameters.clone();
        match parameters {
            Some(t) => t.raw_get::<Value>(key),
            None => Ok(Value::Nil),
        }
    });
    m.add_method(
        "SetParameter",
        |lua, track, (key, mut value): (mlua::LuaString, Value)| {
            if matches!(value, Value::Number(n) if !n.is_finite()) {
                let world = track.state.borrow().world.clone();
                super::super::source_helpers::engine_warning(
                    lua,
                    &world,
                    &format!(
                        "Non-finite animation parameter '{}' was set to 0",
                        key.to_string_lossy()
                    ),
                )?;
                value = Value::Number(0.);
            }
            // Attribute-like values only. Never keep closures, threads or track
            // handles in a table owned by the playback store.
            match &value {
                Value::Nil
                | Value::Boolean(_)
                | Value::Number(_)
                | Value::Integer(_)
                | Value::String(_)
                | Value::Vector(_) => {}
                Value::UserData(_)
                    if matches!(
                        world::luau_typeof(lua, &value).as_str(),
                        "Vector2" | "Color3" | "CFrame" | "EnumItem"
                    ) => {}
                _ => return Err(err("Unsupported animation parameter type")),
            }
            let existing = track.state.borrow().parameters.clone();
            let params = match existing {
                Some(t) => t,
                None if value.is_nil() => return Ok(()),
                None => {
                    let table = Rc::new(lua.create_table()?);
                    track.state.borrow_mut().parameters = Some(table.clone());
                    table
                }
            };
            params.raw_set(key, value)
        },
    );
    m.add_method("GetParameterDefaults", |lua, track, ()| {
        let track = track.state.borrow();
        let graph = lua
            .app_data_ref::<Store>()
            .and_then(|s| s.local_graphs.get(&track.reference).cloned());
        let Some(graph) = graph else {
            return lua.create_table();
        };
        let world = track.world.clone();
        drop(track);
        let out = lua.create_table_with_capacity(0, graph.defaults.len())?;
        for (name, value) in &graph.defaults {
            out.raw_set(name.as_str(), world::value_from_json(lua, &world, value)?)?;
        }
        Ok(out)
    });
}
