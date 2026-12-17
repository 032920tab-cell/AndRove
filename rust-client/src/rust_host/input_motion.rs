//! Binding-local neutral holds, sampled from the same host inputs as UserInputService.
use super::*;
use std::collections::HashMap;

#[derive(Clone, Copy, Default)]
struct Neutral {
    pitch: f64,
    roll: f64,
    yaw: f64,
}

#[derive(Default)]
struct Calibration(HashMap<String, Neutral>);

pub(crate) fn forget(lua: &Lua, id: &str) {
    if let Some(mut data) = lua.app_data_mut::<Calibration>() {
        data.0.remove(id);
    }
}

struct Sample {
    tilt: Option<[f64; 2]>,
    rotation: Option<[f64; 9]>,
}

fn sample(ctx: &WorldRef) -> Option<Sample> {
    let world = ctx.borrow();
    let sensors = world.snapshot.get("client_api")?.get("sensors")?;
    let tilt = sensors["GetDeviceGravity"]["position"]
        .as_array()
        .and_then(|a| {
            let [x, y, z] = a.as_slice() else { return None };
            let (x, y, z) = (x.as_f64()?, y.as_f64()?, z.as_f64()?);
            let horizontal = x.hypot(y);
            // When gravity is normal to the screen, roll is undefined. Avoid
            // interpreting atan2(-0, -0) as a half turn.
            let roll = if horizontal > 1e-8 { (-x).atan2(-y) } else { 0. };
            (horizontal.hypot(z) > 1e-8).then(|| [z.atan2(horizontal), roll])
        });
    let rotation = sensors["GetDeviceRotation"]
        .get("rotation")
        .and_then(|v| crate::rust_host::movement::cframe_from_json_lenient(v).ok())
        .filter(|cf| cf.rotation_known && cf.rotation.iter().all(|n| n.is_finite()))
        .map(|cf| cf.rotation);
    (tilt.is_some() || rotation.is_some()).then_some(Sample { tilt, rotation })
}

pub(super) fn recalibrate(
    lua: &Lua,
    ctx: &WorldRef,
    id: &str,
    _: MultiValue,
) -> mlua::Result<MultiValue> {
    if let Some(s) = sample(ctx).filter(|_| ctx.borrow().nodes.is_live(id)) {
        if lua.app_data_ref::<Calibration>().is_none() {
            lua.set_app_data(Calibration::default());
        }
        let mut data = lua.app_data_mut::<Calibration>().unwrap();
        let zero = data.0.entry(id.to_owned()).or_default();
        if let Some([p, r]) = s.tilt {
            zero.pitch = p;
            zero.roll = r;
        }
        if let Some(r) = s.rotation {
            if r[2].hypot(r[8]) > 1e-8 {
                zero.yaw = r[2].atan2(r[8]);
            }
        }
    }
    Ok(MultiValue::new())
}

fn key(ctx: &WorldRef, id: &str, field: &str) -> Option<&'static str> {
    let v = world::stored_property(ctx, id, field)?;
    let item = &v["$enum"];
    if let Some(n) = item["value"].as_i64().or_else(|| v.as_i64()) {
        return enums::catalog_name("KeyCode", n);
    }
    let name = item["name"].as_str().or_else(|| v.as_str())?;
    enums::catalog_iter("KeyCode")?
        .find(|(k, _)| *k == name)
        .map(|(k, _)| k)
}

fn value(ctx: &WorldRef, id: &str, kind: i64, s: &Sample, zero: Neutral) -> Option<Json> {
    let axis = |field: &str| {
        let [pitch, roll] = s.tilt?;
        let angle = match key(ctx, id, field)? {
            "PitchTilt" => pitch - zero.pitch,
            "RollTilt" => roll - zero.roll,
            _ => return None,
        };
        Some(angle.sin().atan2(angle.cos()))
    };
    let scale = world::stored_property(ctx, id, "Scale")
        .and_then(|v| v.as_f64())
        .unwrap_or(1.);
    match kind {
        1 => Some(json!(axis("KeyCode")? * scale)),
        2 => {
            let mut v = [0.; 2];
            let mut found = false;
            for (field, dir) in DIRECTIONS {
                if let Some(n) = axis(field) {
                    found = true;
                    for i in 0..2 {
                        v[i] += dir[i] * n * scale;
                    }
                }
            }
            found.then(|| json!({"$vector2":v}))
        }
        5 if key(ctx, id, "KeyCode") == Some("SpatialOrientation") => {
            let mut r = s.rotation?;
            let (sin, cos) = zero.yaw.sin_cos();
            for i in 0..3 {
                let (x, z) = (r[i], r[6 + i]);
                r[i] = cos * x - sin * z;
                r[6 + i] = sin * x + cos * z;
            }
            Some(json!({"$cframe":{"position":[0.,0.,0.],"rotation":r}}))
        }
        _ => None,
    }
}

pub(crate) fn step(lua: &Lua, ctx: &WorldRef, held: impl Fn(&str) -> bool) -> mlua::Result<()> {
    let Some(s) = sample(ctx) else { return Ok(()) };
    let ids = ctx.borrow().nodes.class_ids("InputAction");
    for id in ids {
        let enabled =
            |node: &str| world::stored_property(ctx, node, "Enabled") != Some(json!(false));
        if !ctx.borrow().nodes.is_live(&id) || !enabled(&id) {
            continue;
        }
        let Some(parent) = ctx.borrow().nodes.live_parent(&id) else {
            continue;
        };
        if !world::is_a(ctx, &parent, "InputContext") || !enabled(&parent) {
            continue;
        }
        let kind = action_type(ctx, &id)?;
        if !matches!(kind, 1 | 2 | 5) {
            continue;
        }
        for binding in bindings(ctx, &id) {
            if action_type(ctx, &binding)? != 0 {
                continue;
            }
            let zero = lua
                .app_data_ref::<Calibration>()
                .and_then(|c| c.0.get(&binding).copied())
                .unwrap_or_default();
            let Some(mut next) = value(ctx, &binding, kind, &s, zero) else {
                continue;
            };
            if ["PrimaryModifier", "SecondaryModifier"]
                .iter()
                .filter_map(|field| key(ctx, &binding, field))
                .any(|k| k != "None" && !held(k))
            {
                next = empty_state(kind);
            }
            if next != read_state(ctx, &id)? {
                let encoded = crate::rust_host::values::from_json(lua, &next)?;
                write_state(ctx, &id, kind, next)?;
                signals::fire(
                    lua,
                    ctx,
                    &id,
                    "StateChanged",
                    MultiValue::from_vec(vec![encoded]),
                )?;
            }
            break;
        }
    }
    Ok(())
}
