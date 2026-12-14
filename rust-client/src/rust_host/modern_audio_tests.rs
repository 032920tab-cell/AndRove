use super::*;
use crate::animation_assets::{AnimationBackend, AssetError};
use crate::rust_host::{self, scheduler};
use std::sync::Arc;

fn tone() -> Vec<u8> {
    let samples = 48_000u32;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + samples * 2).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(48_000u32.to_le_bytes());
    bytes.extend(96_000u32.to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend((samples * 2).to_le_bytes());
    for i in 0..samples {
        let angle = std::f64::consts::TAU * (i % 32) as f64 / 32.;
        bytes.extend(((angle.sin() * 16384.) as i16).to_le_bytes());
    }
    bytes
}
struct Fixture;
impl AnimationBackend for Fixture {
    fn load(&self, _: &str) -> Result<Json, AssetError> {
        Err(AssetError::LocalUnavailable)
    }
    fn content_bytes(&self, reference: &str) -> Result<Vec<u8>, AssetError> {
        if reference == "rbxassetid://1500" {
            Ok(tone())
        } else {
            Err(AssetError::LocalUnavailable)
        }
    }
}
fn setup() -> (Lua, WorldRef, scheduler::SchedulerRef) {
    let lua = Lua::new();
    let ctx=Rc::new(RefCell::new(world::World::from_snapshot(&json!({"version":1,"sequence":0,
        "services":{"Workspace":"ws","SoundService":"ss"},"nodes":[
         {"id":"game","name":"game","class_name":"DataModel","parent":null,"properties":{}},
         {"id":"ws","name":"Workspace","class_name":"Workspace","parent":"game","properties":{}},
         {"id":"ss","name":"SoundService","class_name":"SoundService","parent":"game","properties":{}}
    ]}),None).unwrap()));
    let scheduler = Rc::new(RefCell::new(scheduler::Scheduler::new()));
    scheduler::install(&lua, &scheduler).unwrap();
    rust_host::install_bindings(&lua, &ctx).unwrap();
    lua.set_app_data(Arc::new(Fixture) as Arc<dyn AnimationBackend>);
    lua.load(
        r#"
        audio=game:GetService("SoundService")
        p=Instance.new("AudioPlayer",audio)
        p.Asset="rbxassetid://1500"
        task.spawn(function() samples=p:GetWaveformAsync(NumberRange.new(0,32/48000),32) end)
    "#,
    )
    .exec()
    .unwrap();
    for _ in 0..300 {
        super::super::step(&lua, &ctx, 0.).unwrap();
        pump(&lua, &scheduler);
        if lua.globals().get::<bool>("samples").unwrap() {
            break;
        }
        thread::sleep(Duration::from_millis(2));
    }
    lua.load(
        r#"
        assert(samples and #samples==32)
        assert(math.abs(samples[9]-0.5)<0.001 and math.abs(samples[25]+0.5)<0.001)
        assert(p.IsReady and math.abs(p.TimeLength-1)<0.001)
        assert(not p.IsPlaying and p.TimePosition==0)
    "#,
    )
    .exec()
    .unwrap();
    (lua, ctx, scheduler)
}
fn pump(lua: &Lua, s: &scheduler::SchedulerRef) {
    let report = scheduler::step(
        lua,
        s,
        Instant::now() + Duration::from_millis(100),
        Duration::from_millis(100),
    );
    assert!(report.errors.is_empty(), "{:?}", report.errors);
}

#[test]
fn luau_transport_regions_cancel_and_asset_replacement() {
    let (lua, ctx, s) = setup();
    lua.load(
        r#"
        local now=audio:GetMixerTime()
        local early=p:Play(now+0.05)
        assert(p.IsPlaying and p:Cancel(early) and not p:Cancel(early) and not p.IsPlaying)
        first=p:Play(now+0.20)
        last=p:Stop(now+0.80)
        assert(first~=last and type(first)=="number")
        assert(not p:Cancel() and not pcall(p.Play,p,math.huge))
    "#,
    )
    .exec()
    .unwrap();
    super::super::step(&lua, &ctx, 1.).unwrap();
    lua.load(
        r#"
        assert(not p.IsPlaying and math.abs(p.TimePosition-0.6)<0.00001,tostring(p.TimePosition))
        assert(not p:Cancel(last) and audio:GetMixerTime()==1)
        p.PlaybackRegion=NumberRange.new(0.2,0.9)
        p.LoopRegion=NumberRange.new(0.3,0.5)
        p.TimePosition=0
        p.Looping=true
        loops,ended=0,0
        p.Looped:Connect(function() loops+=1 end)
        p.Ended:Connect(function() ended+=1 end)
        p:Play()
    "#,
    )
    .exec()
    .unwrap();
    super::super::step(&lua, &ctx, 0.75).unwrap();
    pump(&lua, &s);
    lua.load("assert(loops==3 and ended==0,tostring(loops));assert(math.abs(p.TimePosition-0.35)<1e-5,tostring(p.TimePosition));p.Looping=false").exec().unwrap();
    super::super::step(&lua, &ctx, 1.).unwrap();
    pump(&lua, &s);
    lua.load(
        r#"
        assert(ended==1 and not p.IsPlaying)
        p.AssetId="rbxassetid://789"
        assert(not p.IsReady and p.TimeLength==0 and p.TimePosition==0)
        assert(p.Asset=="rbxassetid://789")
        assert(not pcall(function() p.IsReady=true end))
    "#,
    )
    .exec()
    .unwrap();
}

#[test]
fn idle_audio_drops_samples_and_the_last_destroyed_player_releases_the_cache() {
    let (lua, ctx, _) = setup();
    lua.load(
        r#"
        local duplicate=Instance.new("AudioPlayer",audio)
        duplicate.AudioContent=Content.fromUri("rbxassetid://1500")
        assert(duplicate.IsReady and duplicate.Asset==p.Asset and duplicate.AssetId==p.Asset)
        duplicate:Destroy()
    "#,
    )
    .exec()
    .unwrap();
    super::super::step(&lua, &ctx, 6.).unwrap();
    {
        let store = ensure_store(&lua);
        let mixer = store.mixer.as_ref().unwrap();
        assert_eq!(mixer.players.len(), 1);
        assert_eq!(mixer.assets.len(), 1);
        let asset = &mixer.assets["rbxassetid://1500"];
        assert!(asset.duration > 0. && asset.samples.is_none());
    }
    lua.load("p:Destroy()").exec().unwrap();
    super::super::step(&lua, &ctx, 0.01).unwrap();
    assert!(ensure_store(&lua).mixer.is_none());
}

#[test]
fn waveform_wires_and_fft_use_real_audio() {
    let (lua, ctx, _) = setup();
    lua.load(
        r#"
        a=Instance.new("AudioAnalyzer",audio)
        f=Instance.new("AudioFader",audio)
        f.Volume=0.5
        function wire(s,t)
            local w=Instance.new("Wire",audio)
            w.SourceInstance=s;w.TargetInstance=t
            assert(w.Connected)
            return w
        end
        w=wire(p,f);wire(f,a)
        p:Play()
    "#,
    )
    .exec()
    .unwrap();
    super::super::step(&lua, &ctx, 0.125).unwrap();
    lua.load(
        r#"
        assert(math.abs(a.PeakLevel-0.25)<0.002,tostring(a.PeakLevel))
        assert(math.abs(a.RmsLevel-0.25/math.sqrt(2))<0.002)
        local spec=a:GetSpectrum()
        assert(#spec==512,tostring(#spec))
        local max=1
        for i=2,#spec do if spec[i]>spec[max] then max=i end end
        assert(max==33,tostring(max))
        a.SpectrumEnabled=false
        assert(#a:GetSpectrum()==0 and a.RmsLevel>0)
        a.SpectrumEnabled=true
        wire(Instance.new("AudioDeviceInput",audio),a)
        assert(#a:GetSpectrum()==0)
    "#,
    )
    .exec()
    .unwrap();
}
#[test]
fn scheduled_actions_are_sample_clocked_even_in_a_single_tick() {
    let mut p = Player {
        speed: 1.,
        play_range: [0., 3.],
        loop_range: [0., 3.],
        ..Default::default()
    };
    p.actions.push(Action {
        at: 0.8,
        id: 2,
        play: false,
    });
    p.actions.push(Action {
        at: 0.2,
        id: 1,
        play: true,
    });
    p.tick(0., 1., 3., &mut vec![]);
    assert!(!p.active());
    assert!((p.position - 0.6).abs() < 1e-9);
}
