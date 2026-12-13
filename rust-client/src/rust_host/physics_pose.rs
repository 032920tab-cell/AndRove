//! Publish one canonical transform and two velocities. Derived values
//! come from CFrame unless an independent received value would win.
use super::{json, world, Json};
use crate::rust_host::movement::{independent_part_alias, part_euler_angles};
use crate::rust_host::small_map::SmallMap;

#[derive(Clone, Copy)]
pub(super) struct Motion {
    pub position: [f64; 3],
    pub rotation: [f64; 9],
    pub linear: [f64; 3],
    pub angular: [f64; 3],
}

impl Motion {
    pub(super) fn publish(
        &self,
        ctx: &world::WorldRef,
        id: &str,
        cache: Option<&super::DynamicPart>,
    ) -> mlua::Result<()> {
        let mut w = ctx.borrow_mut();
        let mask = cache.and_then(|p| p.aliases.get()).unwrap_or_else(|| {
            let mask = explicit_aliases(&w, id);
            if let Some(p) = cache {
                p.aliases.set(Some(mask));
            }
            mask
        });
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
        // A preceding script move may have left explicit, now stale aliases.
        for (i, key) in ALIASES.into_iter().enumerate() {
            if mask & (1 << i) == 0 {
                fields.remove(key);
            } else {
                vector(
                    fields,
                    key,
                    if i == 0 {
                        self.position
                    } else {
                        part_euler_angles(self.rotation, i == 1)
                    },
                );
            }
        }
        vector(fields, "AssemblyLinearVelocity", self.linear);
        vector(fields, "AssemblyAngularVelocity", self.angular);
        Ok(())
    }
}

const ALIASES: [&str; 3] = ["Position", "Orientation", "Rotation"];

fn explicit_aliases(w: &world::World, id: &str) -> u8 {
    let data = world::local_data(w, id);
    let projected = w.nodes.projected(id);
    let mut mask = 0;
    for (i, key) in ALIASES.into_iter().enumerate() {
        if independent_part_alias(data, projected, key) {
            mask |= 1 << i;
        }
    }
    mask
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
