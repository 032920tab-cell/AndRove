//! Publish the six fields of a simulated member as one pose-only write.
//! No header, property revision or ownership changes are made here.
use super::{euler_angles_deg, json, world, Json};
use crate::rust_host::small_map::SmallMap;

#[derive(Clone, Copy)]
pub(super) struct Motion {
    pub position: [f64; 3],
    pub rotation: [f64; 9],
    pub linear: [f64; 3],
    pub angular: [f64; 3],
}

impl Motion {
    pub(super) fn publish(&self, ctx: &world::WorldRef, id: &str) -> mlua::Result<()> {
        let mut w = ctx.borrow_mut();
        let data = w.nodes.pose_data_mut(id).ok_or_else(|| {
            mlua::Error::RuntimeError("engine update references an unknown instance".into())
        })?;
        let fields = &mut data.local_overrides;
        let reused = fields
            .get_mut("CFrame")
            .and_then(|v| single_tag(v, "$cframe"))
            .and_then(Json::as_object_mut)
            .is_some_and(|cf| {
                cf.len() == 2
                    && fill(cf.get_mut("position"), self.position)
                    && fill(cf.get_mut("rotation"), self.rotation)
            });
        if !reused {
            fields.insert(
                "CFrame".into(),
                json!({"$cframe": {
                    "position": self.position, "rotation": self.rotation
                }}),
            );
        }
        vector(fields, "Position", self.position);
        vector(fields, "Orientation", euler_angles_deg(self.rotation, true));
        vector(fields, "Rotation", euler_angles_deg(self.rotation, false));
        vector(fields, "AssemblyLinearVelocity", self.linear);
        vector(fields, "AssemblyAngularVelocity", self.angular);
        Ok(())
    }
}

// Only reuse the exact shape we would have emitted. Received and script
// values can carry compressed rotations, metadata, or other encodings.
fn single_tag<'a>(value: &'a mut Json, tag: &str) -> Option<&'a mut Json> {
    let map = value.as_object_mut()?;
    if map.len() == 1 {
        map.get_mut(tag)
    } else {
        None
    }
}

fn fill<const N: usize>(value: Option<&mut Json>, xyz: [f64; N]) -> bool {
    let Some(items) = value.and_then(Json::as_array_mut).filter(|a| a.len() == N) else {
        return false;
    };
    for (item, n) in items.iter_mut().zip(xyz) {
        *item = Json::from(n);
    }
    true
}

fn vector(fields: &mut SmallMap, key: &'static str, values: [f64; 3]) {
    let item = fields.get_mut(key).and_then(|v| single_tag(v, "$vector3"));
    if !fill(item, values) {
        fields.insert(key.into(), json!({"$vector3": values}));
    }
}
