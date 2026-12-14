use crate::rust_host::editable_tests::setup;
use crate::rust_host::scheduler;
use mlua::Result;
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

fn scheduler_for(lua: &mlua::Lua) -> Result<scheduler::SchedulerRef> {
    let s = Rc::new(RefCell::new(scheduler::Scheduler::new()));
    scheduler::install(lua, &s)?;
    Ok(s)
}
fn tick(lua: &mlua::Lua, s: &scheduler::SchedulerRef) {
    let report = scheduler::step(lua, s, Instant::now(), Duration::from_millis(60));
    assert!(report.errors.is_empty(), "{:?}", report.errors);
}

#[test]
fn authors_rigs_and_orders_pins() -> Result<()> {
    let (lua, _world) = setup()?;
    lua.load(
        r#"
        local d=Instance.new("HumanoidRigDescription")
        local j=Instance.new("Motor6D")
        local n=Enum.RigLabel.Neck
        d:SetJoint(n,j)
        assert(d:GetJoint(n)==j and d.Neck==j and #d:GetR15JointLabels()==15)
        d:SetTposeAdjustment(n,CFrame.new(1,2,3))
        assert(d.NeckTposeAdjustment==CFrame.new(1,2,3))
        local fingers=Instance.new("DigitsRigDescription")
        fingers:SetJoint(Enum.RigLabel.Thumb1,j)
        assert(fingers.Thumb1==j)
        local node=Instance.new("AnimationNodeDefinition")
        node.NodeType=Enum.AnimationNodeType.Blend1DNode
        node:AddInputPin("a")
        node:AddInputPin("b")
        assert(not pcall(node.AddInputPin,node,"a"))
        node:SetOrderedInputPinNames({"b","a"})
        node:RemoveInputPin("b")
        assert(table.concat(node:GetOrderedInputPinNames(),",")=="a")
        local m=Instance.new("Model")
        local a,b=Instance.new("Part",m),Instance.new("Part",m)
        b.Name="Head"
        j.Name,j.Part0,j.Part1,j.Parent="Neck",a,b,m
        local rig=Instance.new("AnimationRigData")
        assert(rig:LoadFromModel(m) and rig:GetNames()[1]=="Head")
    "#,
    )
    .exec()
}

#[test]
fn state_is_private_and_copies_arrays() -> Result<()> {
    let (lua, _world) = setup()?;
    lua.load(
        r#"
        local a,b=Instance.new("DataStoreSetOptions"), Instance.new("DataStoreIncrementOptions")
        local t={id=1,ok=true}
        a:SetMetadata(t)
        b:SetMetadata({id=5})
        a:GetMetadata().id=7
        t.id=8
        assert(a:GetMetadata().id==1 and b:GetMetadata().id==5)
        assert(not pcall(a.SetMetadata,a,{a=function() end}))
        Instance.new("DataStoreOptions"):SetExperimentalFeatures({v2=true})
        local input=Instance.new("AudioDeviceInput")
        input:SetUserIdAccessList({1,4,4})
        local copy=input:GetUserIdAccessList()
        assert(#copy==2 and copy[2]==4)
        table.clear(copy)
        assert(#input:GetUserIdAccessList()==2)
        local w=Instance.new("WireframeHandleAdornment")
        local v=Vector3.one
        w:AddLine(v,v*2)
        w:AddLines({v,v*3})
        w:AddPath({v,v*3,v*4},true)
        w:AddText(v,"ok")
        assert(not pcall(w.AddLines,w,{v}))
        w:Clear()
        w:Destroy()
        assert(not pcall(w.AddText,w,v,"gone"))
        local f=Instance.new("GeneratedFolder")
        f:SetPrimaryPart(Instance.new("Part",f))
        assert(not pcall(f.SetPrimaryPart,f,Instance.new("Part")))
    "#,
    )
    .exec()
}

#[test]
fn query_layer_and_route_video() -> Result<()> {
    let (lua, _world) = setup()?;
    lua.load(r#"
        local pg=game.Players.LocalPlayer.PlayerGui
        for _,class in {"ScreenGui","SurfaceGui","BillboardGui","AdGui"} do
            local l=Instance.new(class,pg)
            if class=="BillboardGui" then l.Size=UDim2.fromOffset(300,300) end
            local box=Instance.new("Frame",l)
            box.Size=UDim2.fromOffset(200,200)
            assert(l:GetGuiObjectsAtPosition(50,100)[1]==box,class)
            box.Visible=false
            assert(#l:GetGuiObjectsAtPosition(50,100)==0)
        end
        local a,b,w=Instance.new("VideoPlayer"),Instance.new("VideoDisplay"),Instance.new("Wire")
        w.SourceInstance=a
        w.TargetInstance=b
        assert(w.Connected and a:GetConnectedWires("Output")[1]==w and b:GetConnectedWires("Input")[1]==w)
        w.SourceInstance=Instance.new("AudioWindSynthesizer")
        assert(not w.Connected)
        w.TargetInstance=Instance.new("AudioAnalyzer")
        assert(w.Connected and w.SourceInstance:GetOutputPins()[1]=="Output")
    "#).exec()
}

#[test]
fn local_seating_creates_a_real_weld() -> Result<()> {
    let (lua, _world) = setup()?;
    let s = scheduler_for(&lua)?;
    lua.load(
        r#"
        seated={}
        for _,class in {"Seat","VehicleSeat"} do
            local seat=Instance.new(class,workspace)
            local m=Instance.new("Model",workspace)
            local h=Instance.new("Humanoid",m)
            local root=Instance.new("Part",m)
            root.Name="HumanoidRootPart"
            seat:Sit(h)
            assert(seat.Occupant==h and h.SeatPart==seat and h.Sit)
            assert(seat.SeatWeld.Part1==root)
            seat.SeatWeld:Destroy()
            table.insert(seated,{h,seat})
        end
    "#,
    )
    .exec()?;
    tick(&lua, &s);
    lua.load(
        r#"
        for _,pair in seated do
            local h,seat=unpack(pair)
            assert(not h.Sit and seat.Occupant==nil and h.SeatPart==nil)
        end
    "#,
    )
    .exec()
}

#[test]
fn new_tween_shares_the_playback_clock() -> Result<()> {
    let (lua, world) = setup()?;
    let s = scheduler_for(&lua)?;
    lua.load(
        r#"
        tw=Instance.new("Tween")
        events={}
        tw.Completed:Connect(function(state) table.insert(events,state) end)
        tw:Play()
        assert(tw.PlaybackState==Enum.PlaybackState.Playing)
        tw:Pause()
        assert(tw.PlaybackState==Enum.PlaybackState.Paused)
        tw:Cancel()
        assert(tw.PlaybackState==Enum.PlaybackState.Cancelled)
    "#,
    )
    .exec()?;
    tick(&lua, &s);
    lua.load("assert(events[1]==Enum.PlaybackState.Cancelled); tw:Play()")
        .exec()?;
    super::super::playback::step(&lua, &world, 1.1)?;
    tick(&lua, &s);
    lua.load(
        "assert(tw.PlaybackState==Enum.PlaybackState.Completed and events[2]==tw.PlaybackState)",
    )
    .exec()
}
