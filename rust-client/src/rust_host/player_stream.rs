//! A scheduled LocalPlayer request, never a change of ReplicationFocus.
use super::{local_player_id, world, WorldRef};
use crate::stream_prefetch::Prefetch;
use mlua::{Lua, Value};
use std::{rc::Rc, sync::Arc, time::Instant};

pub(super) fn getter(lua: &Lua, ctx: &WorldRef, id: &str) -> mlua::Result<Option<Value>> {
    if !world::is_a(ctx, id, "Player") {
        return Ok(None);
    }
    const KEY: &str = "Rove.Player.RequestStreamAroundAsync";
    if let Some(f) = lua.named_registry_value::<Option<mlua::Function>>(KEY)? {
        return Ok(Some(Value::Function(f)));
    }
    let weak = Rc::downgrade(ctx);
    let start = lua.create_function(
        move |lua, (receiver, position, timeout, yieldable): (Value, Value, Value, bool)| {
            let ctx = weak
                .upgrade()
                .ok_or_else(|| mlua::Error::runtime("world was released"))?;
            let local = local_player_id(&ctx);
            if local.is_none() || local != world::instance_id_in(&receiver, &ctx) {
                return Err(mlua::Error::runtime(
                    "RequestStreamAroundAsync requires the local Player",
                ));
            }
            let Value::Vector(v) = position else {
                return Err(mlua::Error::runtime("position must be a Vector3"));
            };
            let pos = [v.x(), v.y(), v.z()];
            if pos.iter().any(|n| !n.is_finite()) {
                return Err(mlua::Error::runtime("position must be finite"));
            }
            let timeout = match timeout {
                Value::Nil => 0.,
                Value::Integer(v) => v as f64,
                Value::Number(v) => v,
                _ => return Err(mlua::Error::runtime("timeOut must be a number")),
            };
            if !timeout.is_finite() || timeout < 0. {
                return Err(mlua::Error::runtime(
                    "timeOut must be finite and nonnegative",
                ));
            }
            let Some(queue) = lua.app_data_ref::<Arc<Prefetch>>().map(|q| q.clone()) else {
                return Ok(None);
            };
            let ws = ctx.borrow().services.get("Workspace").cloned();
            let property = |key: &str| {
                ws.as_ref()
                    .and_then(|ws| world::get_property(&ctx, ws, key).ok())
            };
            // A missing flag is not proof that streaming is disabled: the
            // receive owner may already have observed stream regions.
            let enabled = ws
                .as_ref()
                .and_then(|ws| world::stored_property(&ctx, ws, "StreamingEnabled"))
                .and_then(|v| v.as_bool());
            if enabled == Some(false) {
                return Ok(None);
            }
            if !yieldable {
                return Err(mlua::Error::runtime(
                    "RequestStreamAroundAsync requires a yieldable thread",
                ));
            }
            let radius = property("StreamingMinRadius")
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite())
                .unwrap_or(64.)
                .clamp(1., 512.);
            let Some(ticket) =
                queue.request(pos, radius, timeout, enabled == Some(true), Instant::now())
            else {
                return Ok(None);
            };
            lua.create_function(move |_, ()| Ok(ticket.done(Instant::now())))
                .map(Some)
        },
    )?;
    let factory: mlua::Function = lua
        .load(
            r#"
        return function(start)
            local canYield, wait = coroutine.isyieldable, task and task.wait
            return function(self, position, timeout)
                local done = start(self, position, timeout, wait ~= nil and canYield())
                while done and not done() do wait(0.05) end
            end
        end
    "#,
        )
        .eval()?;
    let f = factory.call::<mlua::Function>(start)?;
    lua.set_named_registry_value(KEY, &f)?;
    Ok(Some(Value::Function(f)))
}
