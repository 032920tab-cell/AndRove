//! ApplyMesh snapshots visible mesh properties and the geometry used by
//! raycasts, overlap tests, mass and inertia. No asset request is made.
use super::*;
use crate::rust_host::reflection;

const VISIBLE: &[&str] = &[
    "MeshContent",
    "MeshId",
    "TextureContent",
    "TextureID",
    "RenderFidelity",
    "CollisionFidelity",
    "FluidFidelity",
    "MeshSize",
];
const GEOMETRY: &[&str] = &[
    "PhysicsData",
    "PhysicalConfigData",
    "AeroMeshData",
    "UnscaledVolume",
    "UnscaledCofm",
    "UnscaledVolInertiaDiags",
    "UnscaledVolInertiaOffDiags",
    "InertiaMigrated",
    "CollisionGeometry",
    "__EditableMeshCenter",
    "__MeshCovariance",
];

fn read(ctx: &WorldRef, id: &str, key: &str) -> mlua::Result<Json> {
    let value = match key {
        "MeshSize" => world::stored_property(ctx, id, "MeshSize")
            .or_else(|| world::stored_property(ctx, id, "InitialSize")),
        "FluidFidelity" => world::stored_property(ctx, id, "FluidFidelity")
            .or_else(|| world::stored_property(ctx, id, "FluidFidelityInternal")),
        _ => world::get_property(ctx, id, key).ok(),
    };
    let value = value
        .or_else(|| world::instance_new_default("MeshPart", key))
        .ok_or_else(|| err("MeshPart property is unavailable"))?;
    Ok(reflection::declared(
        &ctx.borrow(),
        id,
        "MeshPart",
        key,
        value,
    ))
}

// Received triangle vertices are in the source's original world space.
// Store a dimensionless local copy so edits to either part, and clones
// of the target, never require looking up the source again.
pub(super) fn local_geometry(ctx: &WorldRef, source: &str, data: &mut Json) -> mlua::Result<()> {
    if data.is_null() {
        return Ok(());
    }
    if data["kind"] != "triangle_mesh" {
        return Err(err("ApplyMesh requires decoded triangle geometry"));
    }
    let points = data["vertices"]
        .as_array()
        .filter(|points| !points.is_empty() && points.len() <= 65_536)
        .ok_or_else(|| err("ApplyMesh has invalid vertex data"))?;
    let faces = data["triangles"]
        .as_array()
        .filter(|faces| !faces.is_empty() && faces.len() <= 131_072)
        .ok_or_else(|| err("ApplyMesh has invalid triangles"))?;
    for face in faces {
        if !face.as_array().is_some_and(|f| {
            f.len() == 3
                && f.iter()
                    .all(|i| i.as_u64().is_some_and(|v| v < points.len() as u64))
        }) {
            return Err(err("ApplyMesh triangle index outside mesh"));
        }
    }
    if data["local_scaled"] == true {
        return Ok(());
    }
    let cf = read_frame(&world::get_property(ctx, source, "CFrame")?)?;
    let size = point(&world::get_property(ctx, source, "Size")?)?;
    let local_points = mesh_local_points(ctx, source, points, false, &cf, size)?;
    for (point, local) in data["vertices"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(local_points)
    {
        *point = json!([local[0] / size[0], local[1] / size[1], local[2] / size[2]]);
    }
    data["local_scaled"] = json!(true);
    Ok(())
}

pub(super) fn apply(
    lua: &Lua,
    ctx: &WorldRef,
    id: &str,
    args: MultiValue,
) -> mlua::Result<MultiValue> {
    let source = args
        .front()
        .filter(|value| world::instance_belongs_to(value, ctx))
        .and_then(world::instance_id)
        .filter(|node| ctx.borrow().nodes.is_live(node) && world::is_a(ctx, node, "MeshPart"))
        .ok_or_else(|| err("ApplyMesh expects a live MeshPart"))?;
    if !ctx.borrow().nodes.is_live(id) {
        return Err(err("ApplyMesh target is destroyed"));
    }
    if source == id {
        return Ok(MultiValue::new());
    }
    let mut changes = Vec::new();
    let mut fields = serde_json::Map::new();
    for &key in VISIBLE {
        let value = read(ctx, &source, key)?;
        let before = read(ctx, id, key)?;
        if !world::attribute_value_eq(&before, &value) {
            changes.push(key);
            fields.insert(key.to_owned(), value.clone());
        }
        let alias = match key {
            "FluidFidelity" => "FluidFidelityInternal",
            "MeshSize" => "InitialSize",
            _ => continue,
        };
        if world::stored_property(ctx, id, alias).as_ref() != Some(&value) {
            fields.insert(alias.to_owned(), value);
        }
    }
    for &key in GEOMETRY {
        let mut value = world::stored_property(ctx, &source, key).unwrap_or_default();
        if key == "CollisionGeometry" {
            local_geometry(ctx, &source, &mut value)?;
            // Applying geometry never copies the source part's material.
            if let Some(data) = value.as_object_mut() {
                data.remove("material");
            }
        }
        if world::stored_property(ctx, id, key).unwrap_or_default() != value {
            fields.insert(key.to_owned(), value);
        }
    }
    if !fields.is_empty() {
        world::commit_mesh(ctx, id, fields)?;
        world::live_collections::refresh(lua, ctx)?;
        for key in changes {
            world::emit_property_changed_direct(lua, ctx, id, key)?;
        }
        world::refresh_derived_properties(lua)?;
    }
    Ok(MultiValue::new())
}
