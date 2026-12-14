//! Additional gameplay bindings. Cold modules are loaded only when used.
//! State stays on the owning Instance or in a bounded per-VM service.
use super::{
    signals, values,
    world::{self, WorldRef},
};
use mlua::{Function, Lua, MultiValue, Result, Table, Value};

type Methods = &'static [(&'static str, &'static [&'static str])];

pub(super) fn install(ctx: &WorldRef) {
    local_methods(
        ctx,
        "Rove.Controls",
        include_str!("control_state.luau"),
        &[
            (
                "ControlState",
                &[
                    "AddBoolField",
                    "AddCFrameField",
                    "AddInstanceField",
                    "AddIntField",
                    "AddNumberField",
                    "AddUnitVector3Field",
                    "AddVector2Field",
                    "AddVector3Field",
                    "GetChangedState",
                    "GetReplicationWeight",
                    "GetState",
                    "SetField",
                    "UpdateFields",
                    "HasField",
                ],
            ),
            (
                "VRService",
                &["SetTouchpadMode", "GetTouchpadMode", "RequestNavigation"],
            ),
            ("Chat", &["RegisterChatCallback", "InvokeChatCallback"]),
            ("Controller", &["BindButton", "UnbindButton", "GetButton"]),
        ],
    );
    local_methods(
        ctx,
        "Rove.Authoring",
        include_str!("authoring.luau"),
        &[
            ("Tween", &["Play", "Pause", "Cancel"]),
            ("Seat", &["Sit"]),
            ("VehicleSeat", &["Sit"]),
            ("Workspace", &["PGSIsEnabled"]),
            (
                "HumanoidRigDescription",
                &[
                    "GetJoint",
                    "GetR15JointLabels",
                    "SetJoint",
                    "SetTposeAdjustment",
                ],
            ),
            ("DigitsRigDescription", &["SetJoint"]),
            (
                "AnimationRigData",
                &[
                    "LoadFromModel",
                    "GetNames",
                    "GetParents",
                    "GetTransforms",
                    "GetPreTransforms",
                    "GetPostTransforms",
                    "GetLabels",
                ],
            ),
            (
                "AnimationNodeDefinition",
                &[
                    "AddInputPin",
                    "RemoveInputPin",
                    "GetOrderedInputPinNames",
                    "SetOrderedInputPinNames",
                ],
            ),
            ("DataStoreIncrementOptions", &["GetMetadata", "SetMetadata"]),
            ("DataStoreSetOptions", &["GetMetadata", "SetMetadata"]),
            ("DataStoreOptions", &["SetExperimentalFeatures"]),
            (
                "AudioDeviceInput",
                &["GetUserIdAccessList", "SetUserIdAccessList"],
            ),
            (
                "WireframeHandleAdornment",
                &["AddLine", "AddLines", "AddPath", "AddText", "Clear"],
            ),
            ("GeneratedFolder", &["SetPrimaryPart"]),
            ("FeatureMatchingTable", &["GetSchema"]),
        ],
    );
}

fn local_methods(ctx: &WorldRef, slot: &'static str, source: &'static str, groups: Methods) {
    for &(class, names) in groups {
        for &name in names {
            world::register_method_closure(ctx, class, name, move |lua, ctx, id, mut args| {
                let module = library(lua, ctx, slot, source)?;
                let f = module.raw_get::<Function>(name)?;
                args.push_front(world::instance(lua, ctx, id)?);
                f.call(args)
            });
        }
    }
}

const STATE: &str = "Rove.Engine.InstanceState";
struct Stateful;
pub(super) fn forget(lua: &Lua, id: &str) {
    if lua.app_data_ref::<Stateful>().is_some() {
        if let Ok(objects) = lua.named_registry_value::<Table>(STATE) {
            let _ = objects.raw_remove(id);
        }
    }
}
fn library(lua: &Lua, ctx: &WorldRef, slot: &str, source: &str) -> Result<Table> {
    if let Some(table) = lua.named_registry_value::<Option<Table>>(slot)? {
        return Ok(table);
    }
    let weak = std::rc::Rc::downgrade(ctx);
    let current = move |obj: &Value| {
        let w = weak
            .upgrade()
            .ok_or_else(|| mlua::Error::runtime("world released"))?;
        let id = world::instance_id_in(obj, &w)
            .filter(|id| w.borrow().nodes.is_live(id))
            .ok_or_else(|| mlua::Error::runtime("expected a live Instance"))?;
        Ok::<_, mlua::Error>((w, id))
    };
    let owner = current.clone();
    let fire = lua.create_function(move |lua, (obj, key, args): (Value, String, MultiValue)| {
        let (ctx, id) = owner(&obj)?;
        signals::fire(lua, &ctx, &id, &key, args)
    })?;
    let owner = current.clone();
    let set = lua.create_function(move |lua, (obj, key, value): (Value, String, Value)| {
        let (ctx, id) = owner(&obj)?;
        let value = values::to_json(lua, &value)?;
        if world::get_property(&ctx, &id, &key).ok().as_ref() != Some(&value) {
            world::set_engine_property(&ctx, &id, &key, value, None)?;
            world::emit_property_changed(lua, &ctx, &id, &key)?;
        }
        Ok(())
    })?;
    let owner = current.clone();
    let state = lua.create_function(move |lua, obj: Value| {
        let (_, id) = owner(&obj)?;
        let objects = match lua.named_registry_value::<Option<Table>>(STATE)? {
            Some(t) => t,
            None => {
                let t = lua.create_table()?;
                lua.set_named_registry_value(STATE, &t)?;
                lua.set_app_data(Stateful);
                t
            }
        };
        if let Some(t) = objects.raw_get::<Option<Table>>(id.as_str())? {
            return Ok(t);
        }
        let t = lua.create_table()?;
        objects.raw_set(id, t.clone())?;
        Ok(t)
    })?;
    let local = lua.create_function(move |_, obj: Value| {
        let (ctx, id) = current(&obj)?;
        let local = ctx.borrow().nodes.get(&id).is_some_and(|n| !n.server_owned);
        Ok(local)
    })?;
    let table: Table = lua
        .load(source)
        .set_name(slot)
        .call((fire, set, local, state))?;
    lua.set_named_registry_value(slot, &table)?;
    Ok(table)
}

#[cfg(test)]
#[path = "engine_methods_tests.rs"]
mod tests;
