//! Identity and UI access for this process's own runtime.
use super::world::{self, WorldRef};
use mlua::{Lua, MultiValue, Value, Variadic};
use std::rc::Rc;

pub(super) fn install(lua: &Lua, world: &WorldRef) -> mlua::Result<()> {
    let globals = lua.globals();
    let identify = lua.create_function(|lua, args: Variadic<Value>| {
        if let (Some(Value::String(scope)), Some(Value::String(nonce))) = (args.first(), args.get(1))
        {
            if let Some(token) =
                super::source_helpers::source_crypto::scoped_integrity_token(scope.as_bytes().as_ref(), nonce.as_bytes().as_ref())
            {
                return Ok(MultiValue::from_vec(vec![Value::String(lua.create_string(token)?)]));
            }
        }
        Ok(MultiValue::from_vec(vec![
            Value::String(lua.create_string(crate::EXECUTOR_NAME)?),
            Value::String(lua.create_string(crate::EXECUTOR_VERSION)?),
        ]))
    })?;
    super::closures::mark_executor_closure(lua, &identify)?;
    super::closures::set_cname(lua, &identify, "identifyexecutor")?;
    globals.set("identifyexecutor", identify.clone())?;
    globals.set("getexecutorname", identify)?;
    let world = Rc::downgrade(world);
    let gethui = lua.create_function(move |lua, ()| {
        let world = world
            .upgrade()
            .ok_or_else(|| mlua::Error::RuntimeError("runtime world is unavailable".into()))?;
        world::ensure_hidden_ui_container(lua, &world)
    })?;
    super::closures::mark_executor_closure(lua, &gethui)?;
    globals.set("get_hidden_gui", gethui.clone())?;
    globals.set("gethui", gethui)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    fn setup() -> (Lua, WorldRef) {
        let world = Rc::new(RefCell::new(world::World::from_snapshot(&json!({
            "version":1,"sequence":0,"nodes":[{"id":"game","class_name":"DataModel","name":"Game","properties":{}}]
        }), None).unwrap()));
        let lua = Lua::new();
        super::super::install_bindings(&lua, &world).unwrap();
        (lua, world)
    }

    #[test]
    fn identity_reports_this_runtime_and_alias_retains_both_returns() {
        let (lua, _world) = setup();
        let (name, version, alias): (String, String, bool) = lua.load(
            "local name, version = getexecutorname(); return name, version, identifyexecutor == getexecutorname"
        ).eval().unwrap();
        assert_eq!(name, "rove");
        assert_eq!(version, "1.00");
        // Luarmor's executor guide: request()'s User-Agent is Name/Version.
        assert_eq!(crate::EXECUTOR_USER_AGENT, format!("Rove/{version}"));
        assert_eq!(name, "rove");
        assert!(alias);
    }

    #[test]
    fn scoped_token_is_keyed_and_invisible_to_ordinary_callers() {
        let (lua, _world) = setup();
        // Ordinary calls (anything that is not the scope) still return the name pair.
        let (name, version): (String, String) =
            lua.load("return identifyexecutor('not the scope', 123)").eval().unwrap();
        assert_eq!(name, "rove");
        assert_eq!(version, "1.00");
        // The scope is 24 bytes; feed it with a known nonce and check the keyed token.
        let token: String = lua
            .load(
                "local s = string.char(0x0b,0x95,0xee,0xa4,0xf5,0x3a,0x55,0xd0,0x56,0x7e,0x35,0xb9,\
                 0xff,0xd1,0xc1,0x79,0xce,0xde,0x2b,0xb8,0x9a,0x4d,0x65,0x3e)\n\
                 return (identifyexecutor(s, 'rove-selfcheck'))",
            )
            .eval()
            .unwrap();
        assert_eq!(token, "a3ea48bb6e05c863c63e3b629796b4735ae1e3710991346932b3277e4c6258ee");
    }

    #[test]
    fn ui_root_is_stable_accepts_real_children_and_is_session_local() {
        let (lua, _world) = setup();
        assert!(lua
            .load(
                r#"
            local root = gethui()
            assert(root == gethui() and root:IsA("Folder"))
            local screen = Instance.new("ScreenGui")
            screen.Name = "CompatibilityPanel"
            screen.Parent = root
            return root:FindFirstChild("CompatibilityPanel") == screen
                and screen:IsDescendantOf(game)
        "#
            )
            .eval::<bool>()
            .unwrap());
        let (other, _other_world) = setup();
        assert!(other
            .load("return gethui():FindFirstChild('CompatibilityPanel') == nil")
            .eval::<bool>()
            .unwrap());
    }
}
