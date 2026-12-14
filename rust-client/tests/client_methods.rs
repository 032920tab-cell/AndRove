//! Integration tests through the same Runtime used by the embedded worker.
//! Everything here is an explicitly supplied, synthetic offline record.
#![cfg(feature = "rust-host")]
use headless_luau::{
    runtime_owner::{successful, Runtime},
    rust_host::capture_host::Outcome,
};
use serde_json::{json, Value};

fn snapshot() -> Value {
    json!({
        "version":1,"sequence":0,"offline_sandbox":true,"initial_replication_complete":true,
        "services":{"Workspace":"ws","Players":"players"},"local_player":"player",
        "display":{"size":[320,240],"device_insets":[0,0,0,0],"core_insets":[0,0,0,0]},
        "nodes":[
            {"id":"game","name":"game","class_name":"DataModel","properties":{"GameId":12}},
            {"id":"ws","name":"Workspace","class_name":"Workspace","parent":"game"},
            {"id":"players","name":"Players","class_name":"Players","parent":"game"},
            {"id":"player","name":"Tester","class_name":"Player","parent":"players","properties":{"UserId":4}}
        ],
        "client_api":{
            "items":{"2":{"Id":2,"Name":"Jacket"}},
            "inventoryAccess":true,"headShapes":["round"],
            "speech":{"v":{"Test":{"Rate":4,"Samples":[0,1,0,-1]}}},
            "canChat":{"4":true},"localGalleryAccess":true,
            "upcomingEvents":[{"Id":"demo","Title":"Workshop","StartTime":4102444800_i64,"EndTime":4102531200_i64}]
        }
    })
}
fn call(vm: &mut Runtime, command: Value) -> Value {
    let reply = vm.call(command).unwrap();
    successful(&reply).unwrap_or_else(|e| panic!("{e}: {reply}"));
    assert!(
        reply["task_errors"].as_array().is_none_or(Vec::is_empty),
        "{reply}"
    );
    reply["values"].clone()
}
fn run(vm: &mut Runtime, source: &str) -> Value {
    call(vm, json!({"op":"execute","source":source,"timeout_ms":500}))
}
#[test]
fn session_snapshots_support_client_methods_and_keep_sessions_independent() {
    let mut vm = Runtime::new(snapshot(), 32).unwrap();
    let mut other = snapshot();
    other["client_api"] = json!({"items":{}});
    let mut guest = Runtime::new(other, 32).unwrap();
    let source = r#"
        local e=game:GetService("AvatarEditorService")
        local items=e:GetBatchItemDetailsAsync({2},Enum.AvatarItemType.Asset)
        local s=game:GetService("SocialService")
        local profile=game.Players.LocalPlayer.User
        local voice=Instance.new("AudioTextToSpeech")
        voice.VoiceId="v"
        voice.Text="Test"
        return #items, items[1] and items[1].Name or "-", pcall(e.GetHeadShapesAsync,e),
            #s:GetUpcomingExperienceEventsAsync(),profile.DomainId,
            game:GetService("TextChatService"):CanUserChatAsync(profile),
            voice:LoadAsync()==Enum.AssetFetchStatus.Success
    "#;
    let expected = json!([1.0, "Jacket", true, 1.0, 12.0, true, true]);
    assert_eq!(run(&mut vm, source), expected);
    assert_eq!(
        run(&mut guest, source),
        json!([0.0, "-", false, 0.0, 12.0, false, false])
    );
    assert_eq!(run(&mut vm, source), expected);
    run(
        &mut vm,
        r#"
        kept=Instance.new("AudioTextToSpeech")
        kept.VoiceId,kept.Text="v","Test"
        assert(kept:LoadAsync()==Enum.AssetFetchStatus.Success and kept.TimeLength==1)
    "#,
    );
    call(
        &mut vm,
        json!({"op":"update","timeout_ms":500,"delta":{
            "version":1,"delta":true,"sequence":1,"actions":[],
            "client_api":{"speech":{"v":{"Test":{"Rate":4,"Samples":[0.5,0.5]}}}}
        }}),
    );
    assert_eq!(
        run(
            &mut vm,
            r#"
        local fresh=Instance.new("AudioTextToSpeech")
        fresh.VoiceId,fresh.Text="v","Test"
        assert(fresh:LoadAsync()==Enum.AssetFetchStatus.Success)
        assert(kept:LoadAsync()==Enum.AssetFetchStatus.Success)
        return kept.TimeLength,fresh.TimeLength
    "#
        ),
        json!([0.5, 0.5])
    );
    call(
        &mut vm,
        json!({"op":"update","timeout_ms":500,"delta":{
            "version":1,"delta":true,"sequence":2,"actions":[],"client_api":{"items":{}}
        }}),
    );
    assert_eq!(
        run(
            &mut vm,
            "return kept:LoadAsync()==Enum.AssetFetchStatus.Failure,kept.IsLoaded"
        ),
        json!([true, false])
    );
    assert_eq!(
        run(&mut vm, source),
        json!([0.0, "-", false, 0.0, 12.0, false, false])
    );
}

#[test]
fn saved_preview_requires_explicit_review_on_the_runtime_owner() {
    let mut vm = Runtime::new(snapshot(), 32).unwrap();
    assert!(vm.take_capture_review().unwrap().is_none());
    run(
        &mut vm,
        r#"
        c=game:GetService("CaptureService")
        c:TakeScreenshotCaptureAsync(function(_,v) saved=v end)
    "#,
    );
    for _ in 0..4 {
        call(&mut vm, json!({"op":"poll","timeout_ms":100}));
    }
    assert_eq!(
        run(
            &mut vm,
            r#"
        c:PromptSaveCapturesToGallery({saved},function() end)
        return c:StartUploadCaptureAsync(saved).Name
    "#
        ),
        json!(["IneligibleCapture"])
    );
    vm.set_capture_review(true).unwrap();
    assert_eq!(
        run(
            &mut vm,
            r#"
        local status,id=c:StartUploadCaptureAsync(saved)
        handle=id
        return status.Name,c:CheckUploadCaptureStatusAsync(handle).Name
    "#
        ),
        json!(["Success", "UploadPending"])
    );
    let review = vm.take_capture_review().unwrap().unwrap();
    assert_eq!(review.capture.frames[0].rgba.len(), 320 * 240 * 4);
    assert!(review.complete(Outcome::Moderated));
    assert_eq!(
        run(
            &mut vm,
            "return c:CheckUploadCaptureStatusAsync(handle).Name"
        ),
        json!(["CaptureModerated"])
    );
    vm.set_capture_review(false).unwrap();
    assert!(vm.take_capture_review().unwrap().is_none());
    vm.close();
    assert!(vm.set_capture_review(true).is_err());
}
