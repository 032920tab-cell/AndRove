//! One local state per controller actually reported by the host. Capabilities
//! alone do not tell us which slots or keys are available.
use super::*;
use crate::rust_host::{arg_cast, enums};
use mlua::Result;

#[derive(Default)]
pub(super) struct Pad {
    pub inputs: BTreeMap<i32, String>,
    pub sticks: [[f64;2];2],
    pub playback_sticks: [bool; 2],
    pub driving: bool,
    stick: Option<&'static str>,
}

impl Pad {
    /// Analog sticks send Change events directly. Use a dead zone and latch
    /// the direction until centered so frame rate does not control menu speed.
    pub(super) fn direction(&mut self, event: &Json, phase: &str) -> Option<&'static str> {
        let x = event["position"][0].as_f64().unwrap_or(0.);
        let y = event["position"][1].as_f64().unwrap_or(0.);
        if matches!(phase, "Cancel" | "End") || x.abs().max(y.abs()) < 0.35 {
            self.stick = None;
            return None;
        }
        if x.abs().max(y.abs()) < 0.6 {
            return None;
        }
        let key = if x.abs() > y.abs() {
            if x > 0. {
                "DPadRight"
            } else {
                "DPadLeft"
            }
        } else if y > 0. {
            "DPadUp"
        } else {
            "DPadDown"
        };
        (self.stick.replace(key) != Some(key)).then_some(key)
    }
}
pub(super) fn slot(name: &str) -> Option<u8> {
    match name.as_bytes() {
        [b'G', b'a', b'm', b'e', b'p', b'a', b'd', n @ b'1'..=b'8'] => Some(n - b'1'),
        _ => None,
    }
}
pub(super) fn code(lua: &Lua, key: &str) -> Result<i32> {
    let code = enums::enum_item_value(&enums::enum_item(lua, "KeyCode", key)?)?;
    if !(1000..=1017).contains(&code) {
        return Err(mlua::Error::RuntimeError(
            "gamepad input requires a controller KeyCode".into(),
        ));
    }
    Ok(code)
}

pub(super) fn connection(
    lua: &Lua,
    ctx: &WorldRef,
    service: &str,
    name: &str,
    connected: bool,
) -> Result<()> {
    let Some(index) = slot(name) else { return Ok(()) };
    let data = state(lua)?;
    if data.borrow().gamepads.contains_key(&index) == connected {
        return Ok(());
    }
    if connected {
        data.borrow_mut().gamepads.insert(index, Pad::default());
    } else {
        // Cancel while the pad is still present so releases keep their
        // InputObject identities and cannot reconnect a removed device.
        cancel_devices(lua, ctx, |cap| cap == "GamepadEnabled", Some(index), false)?;
        if data.borrow().gamepads.len() == 1 {
            disconnect_all(lua, ctx, service)?;
            return update_vehicle(lua, ctx);
        }
        data.borrow_mut().gamepads.remove(&index);
    }
    update_vehicle(lua, ctx)?;
    crate::rust_host::signals::fire(
        lua, ctx, service,
        if connected { "GamepadConnected" } else { "GamepadDisconnected" },
        MultiValue::from_vec(vec![Value::UserData(enums::enum_item(lua, "UserInputType", name)?)]),
    )
}

pub(super) fn disconnect_all(lua: &Lua, ctx: &WorldRef, service: &str) -> Result<()> {
    let data = state(lua)?;
    let (disconnected, preferred_changed) = {
        let mut state = data.borrow_mut();
        let changed = state.preferred == "Gamepad";
        if changed {
            state.preferred = if state.capabilities.get("TouchEnabled") == Some(&true)
                && state.capabilities.get("KeyboardEnabled") != Some(&true)
            {
                "Touch"
            } else {
                "KeyboardAndMouse"
            }
            .into();
        }
        (std::mem::take(&mut state.gamepads), changed)
    };
    if preferred_changed {
        crate::rust_host::styling::query::preferred(ctx, &data.borrow().preferred);
        world::emit_property_changed(lua, ctx, service, "PreferredInput")?;
    }
    for pad in disconnected.keys() {
        let item = enums::enum_item(lua, "UserInputType", &format!("Gamepad{}", pad + 1))?;
        crate::rust_host::signals::fire(
            lua,
            ctx,
            service,
            "GamepadDisconnected",
            MultiValue::from_vec(vec![Value::UserData(item)]),
        )?;
    }
    Ok(())
}

pub(super) fn query(
    lua: &Lua,
    ctx: &WorldRef,
    args: &MultiValue,
    method: &str,
) -> Result<MultiValue> {
    let data = state(lua)?;
    let state = &mut *data.borrow_mut();
    let ret = |v| Ok(MultiValue::from_vec(vec![v]));
    if matches!(method, "GetConnectedGamepads" | "GetNavigationGamepads") {
        let list = lua.create_table()?;
        for &p in state.gamepads.keys() {
            if method == "GetConnectedGamepads" || state.navigation_gamepads & (1 << p) != 0 {
                list.raw_push(enums::enum_item(
                    lua,
                    "UserInputType",
                    &format!("Gamepad{}", p + 1),
                )?)?;
            }
        }
        return ret(Value::Table(list));
    }
    let input = enums::cast_enum_arg(lua, "UserInputType", args.front(), 1)?;
    let slot = if (12..=19).contains(&input) {
        (input - 12) as u8
    } else {
        u8::MAX
    };
    let bit = 1u8.checked_shl(slot.into()).unwrap_or(0);
    let pad = state.gamepads.get(&slot);
    match method {
        "GetGamepadConnected" => ret(Value::Boolean(pad.is_some())),
        "IsNavigationGamepad" => ret(Value::Boolean(state.navigation_gamepads & bit != 0)),
        "SetNavigationGamepad" => {
            if arg_cast::check_boolean(lua, args, 1, method)? {
                state.navigation_gamepads |= bit;
            } else {
                state.navigation_gamepads &= !bit;
            }
            Ok(MultiValue::new())
        }
        "IsGamepadButtonDown" | "GamepadSupports" => {
            let key = enums::cast_enum_arg(lua, "KeyCode", args.get(1), 2)?;
            let yes = pad.and_then(|p| p.inputs.get(&key)).is_some_and(|id| {
                method == "GamepadSupports"
                    || state.contacts.values().any(|contact| &contact.id == id)
            });
            ret(Value::Boolean(yes))
        }
        _ => {
            let list = lua.create_table()?;
            if let Some(pad) = pad {
                for (&key, id) in &pad.inputs {
                    if method == "GetGamepadState" {
                        list.raw_push(world::instance(lua, ctx, id)?)?;
                    } else if let Some(item) = enums::enum_item_by_value(lua, "KeyCode", key)? {
                        list.raw_push(item)?;
                    }
                }
            }
            ret(Value::Table(list))
        }
    }
}
