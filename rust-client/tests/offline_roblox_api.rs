#![cfg(feature = "rust-host")]
//! Run the same ordinary-gameplay fixture used by the offline release worker.
use headless_luau::runtime_owner::{successful, Runtime};
use serde_json::json;
use std::time::{Duration, Instant};

#[test]
fn gameplay_api_fixture_completes_across_heartbeats() {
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
    let mut runtime = Runtime::new(snapshot, 32).unwrap();
    let start = runtime
        .call(json!({
            "op": "execute",
            "source": include_str!("fixtures/offline-roblox-api.luau"),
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
            assert_eq!(
                result["values"],
                json!([119.0, 111.0]),
                "checksum and checks"
            );
            break;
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
