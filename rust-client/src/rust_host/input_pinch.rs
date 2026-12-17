//! Track the first two slots independently of any extra touches.
use super::*;

#[derive(Default)]
pub(super) struct Tracker {
    points: [Option<[f64; 2]>; 2],
    start: Option<f64>,
    previous: f64,
    processed: [bool; 2],
}

pub(super) struct Sample {
    points: [[f64; 2]; 2],
    phase: &'static str,
    scale: f64,
    pub velocity: f64,
    processed: bool,
}

impl Tracker {
    pub(super) fn update(&mut self, index: usize, event: &Json, dt: f64) -> Option<Sample> {
        let point = self.points.get_mut(index)?;
        let end = matches!(event["phase"].as_str(), Some("end" | "cancel"));
        if event["phase"] == "begin" {
            self.processed[index] = false;
        }
        self.processed[index] |= event["processed"] == true;
        if let (Some(x), Some(y)) = (event["position"][0].as_f64(), event["position"][1].as_f64()) {
            *point = Some([x, y]);
        }
        let points = self.points;
        if end {
            self.points[index] = None;
        }
        let [Some(a), Some(b)] = points else {
            return None;
        };
        let distance = (a[0] - b[0]).hypot(a[1] - b[1]);
        let (phase, scale, velocity) = if end {
            let origin = self.start.take()?;
            (
                if event["phase"] == "cancel" {
                    "Cancel"
                } else {
                    "End"
                },
                distance / origin,
                0.,
            )
        } else if let Some(origin) = self.start {
            ("Change", distance / origin, (distance - self.previous) / dt)
        } else {
            if distance <= 1e-6 {
                return None;
            }
            self.start = Some(distance);
            ("Begin", 1., 0.)
        };
        self.previous = distance;
        Some(Sample {
            points: [a, b],
            phase,
            scale,
            velocity,
            processed: self.processed.contains(&true),
        })
    }
}

impl Sample {
    pub(super) fn emit(&self, lua: &Lua, ctx: &WorldRef, service: &str) -> mlua::Result<()> {
        use crate::rust_host::{enums, numeric, signals};
        if !signals::has_listeners(lua, ctx, service, "TouchPinch")? {
            return Ok(());
        }
        let positions = lua.create_table_with_capacity(2, 0)?;
        for [x, y] in self.points {
            positions.raw_push(numeric::push_vector2(lua, x, y)?)?;
        }
        signals::fire(
            lua,
            ctx,
            service,
            "TouchPinch",
            MultiValue::from_vec(vec![
                Value::Table(positions),
                Value::Number(self.scale),
                Value::Number(self.velocity),
                Value::UserData(enums::enum_item(lua, "UserInputState", self.phase)?),
                Value::Boolean(self.processed),
            ]),
        )
    }
}
