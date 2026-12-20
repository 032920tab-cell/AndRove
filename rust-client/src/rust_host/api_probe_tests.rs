// API probe: checks every scriptable member Roblox documents for client
// scripts against Rove. Opt-in (it's a report, not a pass/fail test):
//
//   cargo test --manifest-path rust-client/Cargo.toml --lib api_probe -- --ignored --nocapture
//
// Writes ~/artifacts/api-probe.json (or $ROVE_PROBE_OUT) and prints a summary.
// Surface coverage, NOT behavior coverage. Do not invoke arbitrary game
// methods: they may prompt, make requests or mutate the world. Exclude the
// reflection layer's always-failing method stand-ins even if typeof is function.
use serde_json::{json, Value as Json};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

fn dump() -> Json {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../vendor/roblox-player-scripts-751/API-Dump.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect("API dump")).expect("API dump json")
}

fn scriptable(member: &Json) -> bool {
    let tags: Vec<&str> = member["Tags"]
        .as_array()
        .map(|t| t.iter().filter_map(Json::as_str).collect())
        .unwrap_or_default();
    if tags.iter().any(|t| {
        matches!(
            *t,
            "Deprecated" | "Hidden" | "NotScriptable" | "NotBrowsable"
        )
    }) {
        return false;
    }
    let security = match &member["Security"] {
        Json::String(s) => s.clone(),
        Json::Object(o) => o
            .get("Read")
            .and_then(Json::as_str)
            .unwrap_or("None")
            .to_owned(),
        _ => "None".into(),
    };
    security == "None"
}

/// Classes and their scriptable members, inherited ones included.
fn plan(dump: &Json) -> Vec<(String, bool, Vec<(String, String)>)> {
    let classes: BTreeMap<String, &Json> = dump["Classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["Name"].as_str().unwrap().to_owned(), c))
        .collect();
    let mut out = Vec::new();
    for (name, class) in &classes {
        let tags: Vec<&str> = class["Tags"]
            .as_array()
            .map(|t| t.iter().filter_map(Json::as_str).collect())
            .unwrap_or_default();
        let service = tags.contains(&"Service");
        if tags.contains(&"Deprecated") || (tags.contains(&"NotCreatable") && !service) {
            continue;
        }
        // Internal services with nothing of their own to script are noise.
        if service && !class["Members"].as_array().unwrap().iter().any(scriptable) {
            continue;
        }
        let mut members = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut cursor = Some(name.clone());
        while let Some(c) = cursor {
            let Some(class) = classes.get(&c) else { break };
            for m in class["Members"].as_array().unwrap() {
                let member = m["Name"].as_str().unwrap().to_owned();
                if scriptable(m) && seen.insert(member.clone()) {
                    members.push((member, m["MemberType"].as_str().unwrap().to_owned()));
                }
            }
            cursor = class["Superclass"]
                .as_str()
                .filter(|s| *s != "<<<ROOT>>>")
                .map(str::to_owned);
        }
        out.push((name.clone(), service, members));
    }
    out
}

const PROBE: &str = r#"
local className, isService, members, isStandIn = ...
local ok, obj = pcall(function()
    if isService then return game:GetService(className) end
    return Instance.new(className)
end)
if not ok or obj == nil then return { __create = tostring(obj) } end
local result = {}
for _, m in members do
    local name, kind = m[1], m[2]
    local good, why = pcall(function()
        if kind == "Property" then
            local _ = obj[name]
        elseif kind == "Function" then
            local f = obj[name]
            if type(f) ~= "function" then error("not a function: " .. typeof(f)) end
            if isStandIn(f) then error("unimplemented method (reflection stand-in)", 0) end
        elseif kind == "Event" then
            local c = obj[name]:Connect(function() end)
            c:Disconnect()
        elseif kind == "Callback" then
            obj[name] = function() end
            obj[name] = nil
        end
    end)
    if not good then result[name] = kind .. ": " .. tostring(why) end
end
return result
"#;

fn setup() -> (mlua::Lua, super::world::WorldRef, mlua::Function, mlua::Function) {
    let snapshot = json!({"version":1,"sequence":1,"services":{"Workspace":"ws","Players":"players"},"nodes":[
        {"id":"game","class_name":"DataModel","name":"game","parent":null,"properties":{},"server_owned":true},
        {"id":"ws","class_name":"Workspace","name":"Workspace","parent":"game","properties":{},"server_owned":true},
        {"id":"players","class_name":"Players","name":"Players","parent":"game","properties":{},"server_owned":true},
        {"id":"player","class_name":"Player","name":"Tester","parent":"players","received_creation_complete":true,"properties":{"UserId":1},"server_owned":true}
    ]});
    let world = Rc::new(RefCell::new(
        super::world::World::from_snapshot(&snapshot, None).unwrap(),
    ));
    let lua = mlua::Lua::new();
    let sched = Rc::new(RefCell::new(super::scheduler::Scheduler::new()));
    super::scheduler::install(&lua, &sched).unwrap();
    super::install_bindings(&lua, &world).unwrap();
    // A session also installs actor routing after the generic bindings.
    // Otherwise even SendMessage is incorrectly counted as a stand-in.
    let pool = lua.app_data_ref::<super::shared_tables::SharedTableRegistry>().unwrap().clone();
    super::actors::install(&lua, &world, pool).unwrap();
    let probe: mlua::Function = lua.load(PROBE).into_function().unwrap();
    let check = lua.create_function(|lua, f: mlua::Function| Ok(super::reflection::is_stand_in(lua, &f))).unwrap();
    (lua, world, probe, check)
}

#[test]
fn video_input_configuration_does_not_imply_camera_readiness() {
    let (lua, _world, _, _) = setup();
    lua.load(r#"
        local folder = Instance.new("Folder")
        local input = Instance.new("VideoDeviceInput", folder)
        assert(input.Active == false and input.CameraId == "" and input.IsReady == false)
        assert(input.CaptureQuality == Enum.VideoDeviceCaptureQuality.Default)
        input.CameraId = "offline-test"
        input.CaptureQuality = Enum.VideoDeviceCaptureQuality.High
        input.Active = true
        assert(input.Active and input.IsReady == false)
        assert(not pcall(function() input.IsReady = true end))
        local copy = folder:Clone().VideoDeviceInput
        assert(copy.CameraId == "offline-test" and copy.Active and copy.IsReady == false)
        assert(copy.CaptureQuality == Enum.VideoDeviceCaptureQuality.High)
        for _,key in {"CameraId","CaptureQuality","Active"} do
            input:ResetPropertyToDefault(key)
            assert(not input:IsPropertyModified(key))
        end
        assert(input.CameraId == "" and not input.Active)
        assert(input.CaptureQuality == Enum.VideoDeviceCaptureQuality.Default)
        assert(copy.CameraId == "offline-test" and copy.Active)
    "#).exec().unwrap();
}

#[test]
fn custom_face_controls_inherit_facial_defaults_and_clone_independently() {
    let (lua, _world, _, _) = setup();
    lua.load(r#"
        local head = Instance.new("MeshPart")
        local face = Instance.new("CustomFaceControls", head)
        assert(face.Name == "CustomFaceControls" and face:IsA("FaceControls"))
        assert(face.Parent == head and face.ClassName == "CustomFaceControls")
        assert(face.JawDrop == 0 and face.EyesLookLeft == 0)
        face.JawDrop = 0.75
        local copy = head:Clone().CustomFaceControls
        assert(copy.ClassName == face.ClassName and copy.JawDrop == 0.75)
        face:ResetPropertyToDefault("JawDrop")
        assert(face.JawDrop == 0 and not face:IsPropertyModified("JawDrop"))
        assert(copy.JawDrop == 0.75)
        assert(Instance.new("CustomFaceControls").JawDrop == 0)
    "#).exec().unwrap();
}

#[test]
fn restricted_animation_data_uses_pinned_defaults_and_resets() {
    let (lua, _world, _, _) = setup();
    lua.load(r#"
        local folder = Instance.new("Folder")
        local rules = Instance.new("AvatarAbilityRules",folder)
        local state = Instance.new("StateMachineDefinition",folder)
        Instance.new("TrackerStreamAnimation",folder)
        assert(state.NodeId == "")
        state.NodeId = "walking"
        assert(rules.CharacterControllerMode == Enum.AvatarSettingsCharacterControllerMode.LegacyHumanoid)
        assert(rules.HighFidelityMotionEnabled == false)
        for _,key in {"Climbing","Crouching","FallingDown","GettingUp","Holding","Jumping",
            "Reaching","Running","Sitting","Sprinting","Swimming","Turning"} do
            assert(rules["Enable"..key] == true,key)
        end
        rules.EnableSwimming = false
        rules.CharacterControllerMode = Enum.AvatarSettingsCharacterControllerMode.LuaCharacterController
        local copy = folder:Clone()
        assert(copy.TrackerStreamAnimation:IsA("TrackerStreamAnimation"))
        assert(copy.StateMachineDefinition.NodeId == "walking")
        assert(copy.AvatarAbilityRules.EnableSwimming == false)
        rules:ResetPropertyToDefault("EnableSwimming")
        rules:ResetPropertyToDefault("CharacterControllerMode")
        assert(rules.EnableSwimming and not rules:IsPropertyModified("CharacterControllerMode"))
        assert(not copy.AvatarAbilityRules.EnableSwimming)
    "#).exec().unwrap();
}

#[test]
fn bone_follow_defaults_and_clones_preserve_rig_references() {
    let (lua, _world, _, _) = setup();
    lua.load(r#"
        local rig = Instance.new("Folder")
        local driver = Instance.new("Bone",rig)
        driver.Name = "DriverBone"
        local follower = Instance.new("Bone",rig)
        follower.Name = "Follower"
        local external = Instance.new("Bone")
        local rotation = Instance.new("FollowRotationBoneBehavior",follower)
        local twist = Instance.new("FollowTwistBoneBehavior",follower)
        for _,b in {rotation,twist} do
            assert(b.Driver == nil and b.CounterRotate == false and b.Weight == .5)
            b.Driver,b.CounterRotate,b.Weight = driver,true,.75
        end
        assert(twist.StartBone == nil and twist.EndBone == nil)
        assert(twist.Axis == Enum.Axis.X and twist.AxisMode == Enum.FollowTwistBoneAxisMode.Local)
        twist.StartBone,twist.EndBone = driver,external
        twist.Axis,twist.AxisMode = Enum.Axis.Z,Enum.FollowTwistBoneAxisMode.StartToEndBone
        local copy = rig:Clone()
        local t = copy.Follower.FollowTwistBoneBehavior
        assert(t.Axis == Enum.Axis.Z and t.AxisMode == Enum.FollowTwistBoneAxisMode.StartToEndBone)
        assert(t.StartBone == copy.DriverBone and t.EndBone == external)
        for _,b in {t,copy.Follower.FollowRotationBoneBehavior} do
            assert(b.Driver == copy.DriverBone and b.Driver ~= driver and b.CounterRotate and b.Weight == .75)
            b.Driver = nil
            assert(b.Driver == nil)
        end
        assert(rotation.Driver == driver and twist.Driver == driver)
    "#).exec().unwrap();
}

#[test]
fn animation_and_avatar_constructors_preserve_defaults_and_clone_state() {
    use super::scheduler;
    use std::time::{Duration,Instant};
    let (lua, _world, _, _) = setup();
    let script = lua.load(r#"
        -- Exercise the access checks as a normal game script.
        setthreadidentity(2)
        for _,class in {"AvatarAbilityRules","StateMachineDefinition","TrackerStreamAnimation","VideoDeviceInput","CustomFaceControls"} do
            local ok,why = pcall(Instance.new,class)
            assert(not ok and string.find(tostring(why),"lacking capability RobloxScript",1,true))
        end
        local folder=Instance.new("Folder")
        local binding=Instance.new("AnimationBinding",folder)
        assert(binding.Name=="AnimationBinding" and binding.Archivable)
        assert(not pcall(function() return binding.SlotName end))
        assert(not pcall(function() binding.Target=folder end))
        for _,class in {"FollowRotationBoneBehavior","FollowTwistBoneBehavior"} do
            local behavior=Instance.new(class)
            local ok,why=pcall(function() return behavior.Weight end)
            assert(not ok and string.find(tostring(why),"InternalTest",1,true))
            assert(not pcall(function() behavior.Driver=folder end))
            local reset,reason=pcall(function() behavior:ResetPropertyToDefault("Weight") end)
            assert(not reset and string.find(tostring(reason),"InternalTest",1,true))
        end
        local effect=Instance.new("AvatarEffectDescription",folder)
        assert(effect.AssetId==0 and effect.EffectType==Enum.AvatarEffectType.None)
        effect.AssetId=4294967311
        effect.EffectType=Enum.AvatarEffectType.Spawn
        local role=Instance.new("PlayerRole",folder)
        assert(role.Text=="" and role.Priority==0)
        assert(math.abs(role.Color.R-57/255)<1e-6)
        role.Text,role.Priority,role.Color="Pilot",5,Color3.new(1,0,0)
        local copy=folder:Clone()
        assert(copy.AnimationBinding:IsA("AnimationBinding"))
        assert(copy.AvatarEffectDescription.AssetId==4294967311)
        assert(copy.AvatarEffectDescription.EffectType==Enum.AvatarEffectType.Spawn)
        assert(copy.PlayerRole.Text=="Pilot" and copy.PlayerRole.Priority==5)
        assert(copy.PlayerRole.Color==Color3.new(1,0,0))
        assert(Instance.new("PlayerRole").Text=="")
    "#).into_function().unwrap();
    let sched = lua.app_data_ref::<scheduler::SchedulerRef>().unwrap().clone();
    let root = scheduler::enqueue_with_policy(&lua,script,mlua::MultiValue::new(),
        scheduler::TaskPolicy::default()).unwrap();
    let report = scheduler::step(&lua,&sched,Instant::now(),Duration::from_millis(100));
    assert!(report.errors.is_empty(),"{:?}",report.errors);
    assert!(matches!(scheduler::take_outcome(&sched,&root),Some(scheduler::TaskOutcome::Completed(_))));
}

#[test]
fn callable_method_stand_ins_are_not_implementations() {
    let (lua, world, probe, check) = setup();
    let members: mlua::Table = lua.load(r#"return {{"IsA","Function"},{"Clone","Function"},{"GetTouchingParts","Function"}}"#).eval().unwrap();
    let report: mlua::Table = probe.call(("Part", false, members.clone(), check.clone())).unwrap();
    assert!(report.is_empty());
    let topics: mlua::Table = lua.load(r#"return {{"SendMessage","Function"},{"BindToMessage","Function"},{"BindToMessageParallel","Function"}}"#).eval().unwrap();
    let actor: mlua::Table = probe.call(("Actor", false, topics, check.clone())).unwrap();
    assert!(actor.is_empty());
    // Exercise a real fallback without assuming any particular API stays missing.
    let fallback = super::reflection::member_fallback(
        &lua, &world, "ws", "IsA", mlua::Error::RuntimeError("unavailable in snapshot".into()),
    ).unwrap();
    let mlua::Value::Function(fallback) = fallback else { panic!("expected stand-in") };
    assert!(check.call::<bool>(fallback.clone()).unwrap());
    let check_fallback = lua.create_function(move |lua, _: mlua::Function| Ok(super::reflection::is_stand_in(lua, &fallback))).unwrap();
    let report: mlua::Table = probe.call(("Part", false, members, check_fallback)).unwrap();
    assert!(report.get::<String>("IsA").unwrap().contains("reflection stand-in"));
    let f: mlua::Function = lua.load("return Instance.new('Part').IsA").eval().unwrap();
    assert!(!check.call::<bool>(f).unwrap());
}

#[test]
#[ignore]
fn api_probe() {
    let (lua, _world, probe, check) = setup();

    let dump = dump();
    let mut report = serde_json::Map::new();
    let (mut classes, mut uncreatable, mut members, mut broken) = (0, 0, 0, 0);
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    let mut stand_ins = 0usize;
    let mut probe_errors = 0usize;
    for (class, service, list) in plan(&dump) {
        classes += 1;
        members += list.len();
        let table = lua.create_table().unwrap();
        for (i, (name, kind)) in list.iter().enumerate() {
            let pair = lua.create_table().unwrap();
            pair.set(1, name.as_str()).unwrap();
            pair.set(2, kind.as_str()).unwrap();
            table.set(i + 1, pair).unwrap();
        }
        let result: mlua::Table = match probe.call((class.as_str(), service, table, check.clone())) {
            Ok(t) => t,
            Err(e) => {
                probe_errors += 1;
                broken += list.len();
                report.insert(class.clone(), json!({"__probe": e.to_string()}));
                continue;
            }
        };
        let mut failures = serde_json::Map::new();
        for pair in result.pairs::<String, String>() {
            let (k, v) = pair.unwrap();
            if k == "__create" {
                uncreatable += 1;
                broken += list.len();
            } else {
                broken += 1;
                if v.contains("reflection stand-in") { stand_ins += 1; }
                *by_kind.entry(v.split(':').next().unwrap_or("").to_owned()).or_default() += 1;
            }
            failures.insert(k, Json::String(v.chars().take(200).collect()));
        }
        if !failures.is_empty() {
            report.insert(class, Json::Object(failures));
        }
        // Keep each class's leftovers from piling up.
        let _ = lua.gc_collect();
    }
    let summary = json!({"classes":classes,"uncreatable":uncreatable,"members":members,"broken":broken,"broken_by_kind":by_kind,
        "method_stand_ins":stand_ins,"probe_errors":probe_errors,"check":"surface only; behavior not exercised"});
    let out = std::env::var("ROVE_PROBE_OUT").unwrap_or_else(|_| format!("{}/artifacts/api-probe.json", std::env::var("HOME").unwrap()));
    std::fs::write(&out, serde_json::to_string_pretty(&json!({"summary":summary,"failures":report})).unwrap()).unwrap();
    println!("API PROBE {summary}\nreport: {out}");
}

#[test]
fn metadata_0751_enum_additions_are_exposed() {
    let lua = mlua::Lua::new();
    super::enums::install(&lua).unwrap();
    for (chunk, expected) in [
        ("return Enum.AccountLinkAvailability.Available.Value", 0),
        ("return Enum.AnimationNodeType.CompositeNode.Value", 15),
        ("return Enum.ConnectionError.ServerOutOfMemory.Value", 289),
        ("return Enum.NavigationPathStatus.Complete.Value", 0),
        ("return Enum.TestCaseStatus.Unsupported.Value", 5),
        ("return Enum.TextInputType.AlphanumericCode.Value", 11),
    ] {
        assert_eq!(lua.load(chunk).eval::<i32>().unwrap(), expected, "{chunk}");
    }
}
