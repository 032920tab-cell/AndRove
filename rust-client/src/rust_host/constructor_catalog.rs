//! Keep the constructor catalog encoded until a class is actually requested.
//! The encoded bytes are static; decoded classes are shared across VM/Actors.
use serde::Deserialize;
use serde_json::{value::RawValue, Value};
use std::{collections::HashMap, sync::OnceLock};

#[derive(Deserialize)]
struct Encoded<'a> {
    #[serde(borrow)]
    classes: HashMap<&'a str, &'a RawValue>,
}
struct Entry {
    raw: &'static RawValue,
    decoded: OnceLock<Value>,
}
struct Catalog {
    entries: HashMap<&'static str, Entry>,
}
impl Catalog {
    fn new(source: &'static str) -> Self {
        let encoded: Encoded<'static> =
            serde_json::from_str(source).expect("pinned constructor catalog");
        Self {
            entries: encoded
                .classes
                .into_iter()
                .map(|(name, raw)| {
                    (
                        name,
                        Entry {
                            raw,
                            decoded: OnceLock::new(),
                        },
                    )
                })
                .collect(),
        }
    }
    fn get(&self, class: &str) -> Option<&Value> {
        let entry = self.entries.get(class)?;
        Some(entry.decoded.get_or_init(|| {
            serde_json::from_str(entry.raw.get()).expect("pinned constructor entry")
        }))
    }
}
static CATALOG: OnceLock<Catalog> = OnceLock::new();
pub(super) fn class(name: &str) -> Option<&'static Value> {
    // The old catalog measured these from an ordinary script and only
    // recorded the required capability. Keep that gate and populate the
    // data properties from the same 751 schema used for received objects.
    static RULES: OnceLock<Value> = OnceLock::new();
    static MACHINE: OnceLock<Value> = OnceLock::new();
    static STREAM: OnceLock<Value> = OnceLock::new();
    static VIDEO_INPUT: OnceLock<Value> = OnceLock::new();
    let restricted = match name {
        "AvatarAbilityRules" => Some(&RULES),
        "StateMachineDefinition" => Some(&MACHINE),
        "TrackerStreamAnimation" => Some(&STREAM),
        "VideoDeviceInput" => Some(&VIDEO_INPUT),
        _ => None,
    };
    if let Some(slot) = restricted {
        let class = super::super::reflection::class(name)?;
        return Some(slot.get_or_init(|| {
            let mut record = serde_json::json!({
                "name":name,"creatable":true,"create_capability":"RobloxScript",
                "properties":{"archivable":{"value":true,"writable":true}}
            });
            for property in class.properties() {
                if let Some(value) = property.default_value() {
                    record["properties"][property.name] = serde_json::json!({
                        "value":value,"writable":!property.read_only()
                    });
                }
            }
            // Active requests capture; it does not establish that a camera
            // supplied a frame. Readiness is runtime-only and not serialized.
            if name == "VideoDeviceInput" {
                record["properties"]["IsReady"] = serde_json::json!({"value":false,"writable":false});
            }
            record
        }));
    }
    // 751 data objects absent from the measured 745 constructor table.
    // Keep each record lazy and shared, including its typed defaults.
    if matches!(name, "AudioStreamReader" | "AudioStreamWriter") {
        static READER: OnceLock<Value> = OnceLock::new();
        static WRITER: OnceLock<Value> = OnceLock::new();
        let slot = if name == "AudioStreamReader" { &READER } else { &WRITER };
        return Some(slot.get_or_init(|| serde_json::json!({
            "name":name,"creatable":true,"properties":{
                "archivable":{"value":true,"writable":true},
                "Layout":{"value":{"$enum":{"type":"AudioChannelLayout","name":"Mono","value":0}},"writable":true},
                "WindowSize":{"value":{"$enum":{"type":"AudioWindowSize","name":"Medium","value":1}},"writable":true},
                "SampleFormat":{"value":{"$enum":{"type":"AudioSampleFormat","name":"Float32","value":1}},"writable":false},
                "SampleRate":{"value":48000,"writable":false}
            }
        })));
    }
    if name == "CustomFaceControls" {
        static CUSTOM_FACE: OnceLock<Value> = OnceLock::new();
        return Some(CUSTOM_FACE.get_or_init(|| {
            // Share one inherited channel catalog across local instances.
            let mut record = class("FaceControls").expect("FaceControls catalog").clone();
            record["name"] = name.into();
            record["parent"] = "FaceControls".into();
            record["create_capability"] = "RobloxScript".into();
            record["properties"]["CustomControlNames"] =
                serde_json::json!({"value":"","writable":true});
            record
        }));
    }
    if name == "AnimationBinding" {
        static BINDING: OnceLock<Value> = OnceLock::new();
        return Some(BINDING.get_or_init(|| serde_json::json!({
            "name":name,"creatable":true,"properties":{
                "archivable":{"value":true,"writable":true},
                "SlotName":{"value":""},"Target":{"value":null}
            }
        })));
    }
    if matches!(name, "FollowRotationBoneBehavior" | "FollowTwistBoneBehavior") {
        static ROTATION: OnceLock<Value> = OnceLock::new();
        static TWIST: OnceLock<Value> = OnceLock::new();
        let twist = name == "FollowTwistBoneBehavior";
        let slot = if twist { &TWIST } else { &ROTATION };
        return Some(slot.get_or_init(|| {
            let mut properties = serde_json::json!({
                "archivable":{"value":true,"writable":true},
                "CounterRotate":{"value":false,"writable":true},
                "Driver":{"value":null,"writable":true},
                "Weight":{"value":0.5,"writable":true}
            });
            if twist {
                properties["Axis"] = serde_json::json!({
                    "value":{"$enum":{"type":"Axis","name":"X","value":0}},"writable":true
                });
                properties["AxisMode"] = serde_json::json!({
                    "value":{"$enum":{"type":"FollowTwistBoneAxisMode","name":"Local","value":0}},"writable":true
                });
                for key in ["StartBone","EndBone"] {
                    properties[key] = serde_json::json!({"value":null,"writable":true});
                }
            }
            serde_json::json!({"name":name,"creatable":true,"properties":properties})
        }));
    }
    if name == "AvatarEffectDescription" {
        static EFFECT: OnceLock<Value> = OnceLock::new();
        return Some(EFFECT.get_or_init(|| serde_json::json!({
            "name":name,"creatable":true,"properties":{
                "archivable":{"value":true,"writable":true},
                "AssetId":{"value":0,"writable":true},
                "EffectType":{"value":{"$enum":{"type":"AvatarEffectType","name":"None","value":0}},"writable":true}
            }
        })));
    }
    if name == "PlayerRole" {
        static ROLE: OnceLock<Value> = OnceLock::new();
        return Some(ROLE.get_or_init(|| serde_json::json!({
            "name":name,"creatable":true,"properties":{
                "archivable":{"value":true,"writable":true},
                "Text":{"value":"","writable":true},"Priority":{"value":0,"writable":true},
                "Color":{"value":{"$color3":[57./255.,59./255.,61./255.]},"writable":true}
            }
        })));
    }
    if name == "NavigationGenerator" {
        static GENERATOR: OnceLock<Value> = OnceLock::new();
        return Some(GENERATOR.get_or_init(|| serde_json::json!({
            "name":name, "creatable":true, "properties":{
                "Archivable":{"value":true}, "Enabled":{"value":true}, "Radius":{"value":200},
                "GenerationScope":{"value":{"$enum":{"type":"NavigationGenerationScope","name":"All","value":0}}},
                "CFrame":{"value":{"$cframe":{"position":[0,0,0],"rotation":[1,0,0,0,1,0,0,0,1]}}}
            }
        })));
    }
    if name == "NavigationMeshConfiguration" {
        static CONFIG: OnceLock<Value> = OnceLock::new();
        return Some(CONFIG.get_or_init(|| serde_json::json!({
            "name":name, "creatable":true, "properties":{
                "Archivable":{"value":true}, "AgentHeight":{"value":5}, "AgentRadius":{"value":1.5},
                "AgentMaxStepHeight":{"value":2}, "AgentMaxSlopeAngle":{"value":45.5},
                "SupportedMaterials":{"value":""}
            }
        })));
    }
    // The 751 reflection schema adds navigation classes after the pinned catalog.
    if name == "NavigationModifier" {
        static MODIFIER: OnceLock<Value> = OnceLock::new();
        return Some(MODIFIER.get_or_init(|| serde_json::json!({
            "name":name, "creatable":true, "properties":{
                "Archivable":{"value":true}, "ClearanceScale":{"value":0},
                "Label":{"value":""}, "Mode":{"value":{"$enum":{"type":"NavigationModifierMode","value":0}}}
            }
        })));
    }
    if name == "NavigationLink" {
        static LINK: OnceLock<Value> = OnceLock::new();
        return Some(LINK.get_or_init(|| serde_json::json!({
            "name":"NavigationLink", "creatable":true, "properties":{
                "Archivable":{"value":true}, "Bidirectional":{"value":true},
                "StartAttachment":{"value":null}, "EndAttachment":{"value":null},
                "Label":{"value":"Jump"}, "TraversalType":{"value":"Jump"}
            }
        })));
    }
    CATALOG
        .get_or_init(|| Catalog::new(include_str!("../../../runtime/class-constructors-745.json")))
        .get(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lazy_catalog_preserves_every_class_default_without_decoding_other_classes() {
        let source = include_str!("../../../runtime/class-constructors-745.json");
        let catalog = Catalog::new(source);
        assert!(catalog
            .entries
            .values()
            .all(|entry| entry.decoded.get().is_none()));
        assert!(catalog.get("Part").is_some());
        assert_eq!(
            catalog
                .entries
                .values()
                .filter(|entry| entry.decoded.get().is_some())
                .count(),
            1
        );
        let original: Value = serde_json::from_str(source).unwrap();
        for (name, expected) in original["classes"].as_object().unwrap() {
            assert_eq!(catalog.get(name), Some(expected), "{name}");
            let default = expected["name"].as_str().filter(|s| !s.is_empty()).unwrap_or(name);
            assert_eq!(rove_client_core::default_names::default_name(name), default, "{name}");
        }
        assert!(catalog.get("NotARealClass").is_none());
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    assert!(std::ptr::eq(
                        catalog.get("Part").unwrap(),
                        catalog.get("Part").unwrap()
                    ))
                });
            }
        });
    }
}
