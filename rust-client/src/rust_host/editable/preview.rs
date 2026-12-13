//! Share a single small inline preview between all visible users of an
//! editable object. The normal asset URLs and download list do not change.
use super::*;
use std::collections::HashSet;
const CACHE_LIMIT: usize = 2 * 1024 * 1024;
const FRAME_LIMIT: usize = 448 * 1024;
const IMAGE_LIMIT: usize = 320 * 1024;

impl Assets {
    fn bound(&self, id: &str, key: &str) -> Option<&Object> {
        self.bindings.get(id)?.get(key)
    }
    pub(in crate::rust_host) fn has_image(&self, id: &str) -> bool {
        self.active()
            && ["ImageContent", "PressedImageContent", "HoverImageContent"]
                .into_iter()
                .any(|k| {
                    self.bound(id, k)
                        .is_some_and(|o| o.class() == "EditableImage")
                })
    }
    pub(in crate::rust_host) fn image_loaded(&self, id: &str) -> bool {
        self.active()
            && self.bound(id, "ImageContent").is_some_and(|o| {
                o.class() == "EditableImage"
                    && o.core().payload.try_borrow().is_ok_and(|p| p.is_some())
            })
    }
}
#[derive(Default)]
struct Pack {
    remaining: usize,
    seen: HashSet<String>,
    images: serde_json::Map<String, Json>,
    meshes: serde_json::Map<String, Json>,
    omitted: usize,
    work: usize,
}
impl Pack {
    fn add(&mut self, object: &Object, is_image: bool) -> Option<Json> {
        let id = object.id();
        let map = if is_image {
            &mut self.images
        } else {
            &mut self.meshes
        };
        if map.contains_key(id) {
            return Some(json!(id));
        }
        if !self.seen.insert(id.into()) {
            return None;
        }
        let core = object.core();
        let payload = core.payload.try_borrow().ok()?;
        let body = payload.as_ref()?;
        if matches!(body, Payload::Image(_)) != is_image {
            return None;
        }
        let mut cache = core.preview.borrow_mut();
        let mut uncached = None;
        if cache.is_none() {
            let weight = core.bytes.get();
            if self.work.saturating_add(weight) > 16 * 1024 * 1024 || self.remaining < 128 {
                self.omitted += 1;
                return None;
            }
            self.work += weight;
            let encoded = match body {
                Payload::Image(im) => im.preview(IMAGE_LIMIT),
                Payload::Mesh(g) => g.preview(FRAME_LIMIT - 128),
            };
            let Some(encoded) = encoded else {
                self.omitted += 1;
                return None;
            };
            let registry = core.registry.upgrade()?;
            let used = registry.preview_bytes.get() + encoded.len();
            if used <= CACHE_LIMIT {
                *cache = Some(encoded);
                registry.preview_bytes.set(used);
            } else {
                uncached = Some(encoded)
            }
        }
        let packet = cache.as_ref().or(uncached.as_ref())?;
        let cost = packet.len() + id.len() + 96;
        if cost > self.remaining {
            self.omitted += 1;
            return None;
        }
        self.remaining -= cost;
        let value = uncached.unwrap_or_else(|| cache.as_ref().unwrap().clone());
        map.insert(id.into(), Json::String(value));
        Some(json!(id))
    }
}

pub(in crate::rust_host) fn project(ctx: &WorldRef, frame: &mut Json) {
    let world = ctx.borrow();
    let mut pack = Pack {
        remaining: FRAME_LIMIT,
        ..Default::default()
    };
    if let Some(items) = frame["gui"].as_array_mut() {
        for item in items.iter_mut().rev() {
            if !matches!(item["class"].as_str(), Some("ImageLabel" | "ImageButton")) {
                continue;
            }
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            let Some(bindings) = world.assets.bindings.get(id) else {
                continue;
            };
            for (key, field) in [
                ("ImageContent", "localImage"),
                ("HoverImageContent", "localHover"),
                ("PressedImageContent", "localPressed"),
            ] {
                if let Some(o) = bindings.get(key) {
                    if let Some(reference) = pack.add(o, true) {
                        item[field] = reference;
                        if field != "localImage" {
                            item["interactive"] = json!(true);
                        }
                    }
                }
            }
        }
    }
    if let Some(parts) = frame["parts"].as_array_mut() {
        for item in parts {
            if let Some(decals) = item.get_mut("decals").and_then(Json::as_array_mut) {
                for decal in decals {
                    let Some(id) = decal["id"].as_str() else {
                        continue;
                    };
                    if let Some(asset) = world
                        .assets
                        .bound(id, "ColorMapContent")
                        .or_else(|| world.assets.bound(id, "TextureContent"))
                    {
                        decal["texture"] = json!("");
                        if let Some(reference) = pack.add(asset, true) {
                            decal["localTexture"] = reference;
                        }
                    }
                }
            }
            if item["class"] != "MeshPart" {
                continue;
            }
            if let Some(appearance) = item.get_mut("appearance").and_then(Json::as_object_mut) {
                if let Some(Json::String(id)) = appearance.remove("sourceId") {
                    let mut maps = serde_json::Map::new();
                    for (property, channel) in [
                        ("ColorMapContent", "color"),
                        ("MetalnessMapContent", "metalness"),
                        ("NormalMapContent", "normal"),
                        ("RoughnessMapContent", "roughness"),
                        ("EmissiveMaskContent", "emissive"),
                    ] {
                        if let Some(asset) = world.assets.bound(&id, property) {
                            if let Some(reference) = pack.add(asset, true) {
                                maps.insert(channel.into(), reference);
                            }
                        }
                    }
                    if !maps.is_empty() {
                        appearance.insert("localMaps".into(), Json::Object(maps));
                    }
                }
            }
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            let Some(bindings) = world.assets.bindings.get(id) else {
                continue;
            };
            if let Some(asset) = bindings.get("MeshContent") {
                if let Some(reference) = pack.add(asset, false) {
                    if let Some(center) = world::stored_property(ctx, id, "__EditableMeshCenter") {
                        item["mesh"]["localCenter"] = center;
                    }
                    item["mesh"]["localMesh"] = reference;
                    item["mesh"]["id"] = json!("");
                }
            }
            if let Some(asset) = bindings.get("TextureContent") {
                if let Some(reference) = pack.add(asset, true) {
                    item["mesh"]["localTexture"] = reference;
                    item["mesh"]["texture"] = json!("");
                }
            }
        }
    }
    if !pack.images.is_empty() {
        frame["localImages"] = Json::Object(pack.images)
    }
    if !pack.meshes.is_empty() {
        frame["localMeshes"] = Json::Object(pack.meshes)
    }
    if pack.omitted > 0 {
        frame["omittedEditableAssets"] = json!(pack.omitted)
    }
}
