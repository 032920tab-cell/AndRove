use super::*;

struct Source {
    class: String,
    name: String,
    pose: CFrameValue,
    size: V,
    properties: serde_json::Map<String, Json>,
    attributes: serde_json::Map<String, Json>,
    tags: Vec<String>,
    // Keep nested geometry alive, not the source instance.
    _asset: Option<Object>,
}

pub(in crate::rust_host::editable::mesh) struct History {
    sources: Vec<Source>,
    depth: usize,
    pub(in crate::rust_host::editable::mesh) bytes: usize,
}

fn asset(ctx: &WorldRef, id: &str) -> Option<Object> {
    let content = world::stored_property(ctx, id, "MeshContent")?;
    ctx.borrow().assets.find(object_id(&content)?)
}

fn read(object: &Object) -> Option<Rc<History>> {
    Mesh(object.clone())
        .read(|g| Ok(g.history.clone()))
        .ok()
        .flatten()
}

impl History {
    pub(super) fn capture(ctx: &WorldRef, inputs: &[Input]) -> Option<Rc<Self>> {
        let mut sources = Vec::with_capacity(inputs.len());
        let mut bytes = 0;
        let mut depth = 1;
        for input in inputs {
            let id = &input.id;
            let class = ctx.borrow().nodes.class_name(id)?.to_owned();
            let name = ctx.borrow().nodes.header_name(id)?.into_owned();
            let tags = crate::rust_host::services::read_tags(ctx, id).ok()?;
            let attributes: serde_json::Map<String, Json> = ctx
                .borrow()
                .nodes
                .get(id)?
                .attributes
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let mut properties = fields(ctx, id);
            for key in [
                "Shape",
                "PivotOffset",
                "CollisionFidelity",
                "RenderFidelity",
                "FluidFidelity",
                "MeshContent",
                "MeshSize",
                "InitialSize",
                "VertexCount",
                "CollisionGeometry",
                "__MeshCovariance",
                "__AeroGeometry",
                "__AeroHull",
                "__EditableMeshCenter",
                "UnscaledVolume",
                "UnscaledCofm",
                "UsePartColor",
            ] {
                if let Some(value) = world::stored_property(ctx, id, key) {
                    properties.insert(key.into(), value);
                }
            }
            let object = asset(ctx, id);
            if let Some(parent) = object.as_ref().and_then(read) {
                depth = depth.max(parent.depth + 1);
            }
            bytes += 512
                + name.len()
                + 4 * serde_json::to_vec(&(&properties, &attributes, &tags))
                    .ok()?
                    .len();
            if bytes > 4 * 1024 * 1024 || depth > 32 {
                return None;
            }
            sources.push(Source {
                class,
                name,
                properties,
                attributes,
                tags,
                pose: input.cf.clone(),
                size: input.size,
                _asset: object,
            });
        }
        Some(Rc::new(Self {
            sources,
            depth,
            bytes,
        }))
    }
}

pub(super) fn attach(ctx: &WorldRef, result: &Value, history: &Rc<History>) {
    let Some(object) = world::instance_id(result).and_then(|id| asset(ctx, &id)) else {
        return;
    };
    let _ = Mesh(object).write(|g, core| {
        if core.reserve(g.cost() + history.bytes) {
            g.history = Some(history.clone());
        }
        Ok(())
    });
}

pub(super) fn separate(lua: &Lua, ctx: &WorldRef, args: MultiValue) -> Result<Table> {
    let parts = table(args.front())?;
    if !(1..=128).contains(&parts.raw_len()) {
        return Err(err("Expected 1..128 parts"));
    }
    let mut pending = Vec::new();
    let mut count = 0;
    let mut bytes = 0;
    for i in 1..=parts.raw_len() {
        let id = world::instance_id_in(&parts.raw_get::<Value>(i)?, ctx)
            .filter(|id| world::is_a(ctx, id, "PartOperation"))
            .ok_or_else(|| err("PartOperation expected"))?;
        let input = Input::new(ctx, &id)?;
        let history = asset(ctx, &id)
            .as_ref()
            .and_then(read)
            .ok_or_else(|| err("Solid operation history is unavailable"))?;
        count += history.sources.len();
        // Repeated references share history, but each restored instance
        // receives its own property map, including any collision triangles.
        bytes += history.bytes;
        if count > 256 || bytes > 16 * 1024 * 1024 {
            return Err(err("Too many separated parts"));
        }
        let size = prop(ctx, &id, "MeshSize")?;
        let center = vec3(&world::get_property(ctx, &id, "__EditableMeshCenter")?)?;
        let scale: V = std::array::from_fn(|i| input.size[i] / size[i].max(0.001));
        let inverse = movement::inverse(&history.sources[0].pose);
        pending.push((input, history, center, scale, inverse));
    }
    let list = lua.create_table_with_capacity(count, 0)?;
    for (input, history, center, scale, inverse) in pending {
        for source in &history.sources {
            let mut local = movement::compose(&inverse, &source.pose);
            local.position = std::array::from_fn(|i| (local.position[i] - center[i]) * scale[i]);
            let pose = movement::compose(&input.cf, &local);
            let mut props = source.properties.clone();
            let size: V = std::array::from_fn(|i| {
                let axis: V = std::array::from_fn(|j| local.rotation[3 * j + i] * scale[j]);
                source.size[i] * length(axis)
            });
            props.insert("Size".into(), json!({"$vector3":size}));
            for (key, value) in movement::part_fields(&pose) {
                props.insert(key.into(), value);
            }
            match world::create_with_tags(
                lua,
                ctx,
                &source.class,
                None,
                Some((&source.name, props)),
                Some(&source.attributes),
                &source.tags,
            ) {
                Ok(part) => list.raw_push(part)?,
                Err(e) => {
                    for item in list.sequence_values::<Value>().flatten() {
                        if let Some(id) = world::instance_id(&item) {
                            let _ = world::destroy_instance(lua, ctx, &id);
                        }
                    }
                    return Err(e);
                }
            }
        }
    }
    Ok(list)
}
