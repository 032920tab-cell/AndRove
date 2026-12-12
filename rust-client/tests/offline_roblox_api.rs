#![cfg(feature = "rust-host")]
//! Run the same ordinary-gameplay fixture used by the offline release worker.
use headless_luau::runtime_owner::{successful, Runtime};
use serde_json::json;
use std::time::{Duration, Instant};

#[test]
fn gameplay_api_fixture_completes_across_heartbeats() {
    let mut runtime = runtime();
    assert_eq!(
        execute(
            &mut runtime,
            include_str!("fixtures/offline-roblox-api.luau")
        ),
        json!([119.0, 126.0]),
        "checksum and checks"
    );
}

fn runtime() -> Runtime {
    let snapshot = json!({
        "version":1, "sequence":0, "local_player":"player",
        "display":{"size":[800,600],"device_insets":[0,24,0,0],"core_insets":[0,24,0,0]},
        "services":{"Workspace":"ws","RunService":"run","Players":"players"},
        "nodes":[
            {"id":"game","class_name":"DataModel","name":"game","parent":null,"properties":{}},
            {"id":"ws","class_name":"Workspace","name":"Workspace","parent":"game",
                "properties":{"Gravity":196.2,"Terrain":{"$ref":"terrain"},"CurrentCamera":{"$ref":"camera"}}},
            {"id":"terrain","class_name":"Terrain","name":"Terrain","parent":"ws","received_creation_complete":true,"properties":{}},
            {"id":"camera","class_name":"Camera","name":"Camera","parent":"ws","received_creation_complete":true,
                "properties":{"ViewportSize":{"$vector2":[800,600]}}},
            {"id":"run","class_name":"RunService","name":"RunService","parent":"game","properties":{}},
            {"id":"players","class_name":"Players","name":"Players","parent":"game","properties":{"LocalPlayer":{"$ref":"player"}}},
            {"id":"player","class_name":"Player","name":"Tester","parent":"players","properties":{"UserId":1,"DisplayName":"Tester"}},
            {"id":"pg","class_name":"PlayerGui","name":"PlayerGui","parent":"player","properties":{}}
        ]
    });
    Runtime::new(snapshot, 32).unwrap()
}

fn execute(runtime: &mut Runtime, source: &str) -> serde_json::Value {
    let start = runtime
        .call(json!({
            "op": "execute",
            "source": source,
            "timeout_ms": 2000,
        }))
        .unwrap();
    successful(&start).unwrap();
    let job = start["job_id"].as_u64().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let result = runtime.status(job).unwrap();
        if result["completed"] == true {
            successful(&result).unwrap();
            return result["values"].clone();
        }
        assert!(Instant::now() < deadline, "gameplay API fixture stalled");
        let frame = runtime.poll().unwrap();
        successful(&frame).unwrap();
        for key in ["task_errors", "joint_pose_errors", "animation_pose_errors"] {
            assert!(
                frame[key].as_array().is_none_or(Vec::is_empty),
                "{key}: {}",
                frame[key]
            );
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn host_controller_updates_drive_the_live_player_gui() {
    let mut r = runtime();
    execute(
        &mut r,
        r#"
        local gui = game:GetService("GuiService")
        local ui = game:GetService("UserInputService")
        ui:SetNavigationGamepad(Enum.UserInputType.Gamepad1,true)
        local pg = game:GetService("Players").LocalPlayer.PlayerGui
        local screen = Instance.new("ScreenGui",pg)
        screen.Name = "Options"
        local function button(name,x,order)
            local b = Instance.new("TextButton",screen)
            b.Name,b.SelectionOrder = name,order
            b.Position,b.Size = UDim2.fromOffset(x,30),UDim2.fromOffset(45,30)
            return b
        end
        local a,b,c = button("First",20,1),button("Middle",90,2),button("Last",160,3)
        gui:AddSelectionTuple("Tabs",a,c)
        gui.SelectedObject = nil
    "#,
    );
    let mut seq = 0;
    let mut step = |events: serde_json::Value, expected: &str| {
        seq += 1;
        let result = r.call(json!({"op":"update","delta":{"version":1,"delta":true,
            "sequence":seq,"actions":[],"input_capabilities":{"GamepadEnabled":true,"KeyboardEnabled":true},
            "input_events":events}})).unwrap();
        successful(&result).unwrap();
        assert_eq!(
            execute(
                &mut r,
                r#"
            local selected = game:GetService("GuiService").SelectedObject
            return selected and selected.Name or "None"
        "#
            ),
            json!([expected]),
            "step {seq}"
        );
    };
    let tap = |device: &str, key: &str| {
        json!([
            {"input_type":device, "key_code":key, "phase":"begin"},
            {"input_type":device, "key_code":key, "phase":"end"}
        ])
    };
    step(tap("Gamepad1", "ButtonSelect"), "First");
    step(tap("Gamepad1", "DPadRight"), "Last");
    step(
        json!([
            {"input_type":"Gamepad1","key_code":"DPadLeft","phase":"begin","processed":true},
            {"input_type":"Gamepad1","key_code":"DPadLeft","phase":"end"}
        ]),
        "Last",
    );
    step(tap("Keyboard", "BackSlash"), "None");
    step(tap("Keyboard", "BackSlash"), "First");
    step(tap("Keyboard", "Right"), "Last");
    step(
        json!([{"input_type":"Gamepad1","phase":"change","key_code":"Thumbstick1","position":[-0.9,0,0]}]),
        "First",
    );
    step(
        json!([{"input_type":"Gamepad1","phase":"change","key_code":"Thumbstick1","position":[0,0,0]}]),
        "First",
    );
    step(
        json!([{"input_type":"Gamepad1","phase":"change","key_code":"Thumbstick1","position":[0.9,0,0]}]),
        "Last",
    );
    step(tap("Keyboard", "BackSlash"), "None");
    step(tap("Keyboard", "BackSlash"), "First");
    step(
        json!([{"input_type":"Gamepad1","phase":"change","key_code":"Thumbstick1","position":[0.95,0,0]}]),
        "First",
    );
}
