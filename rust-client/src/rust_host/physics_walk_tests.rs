//! Compare locally simulated Humanoids with the terrain cases in humanoid_motion.
use super::*;

fn run(body: &str) {
    let (lua, _world, _sched) = tests::setup_world(vec![]);
    let setup = r#"
        local v = Vector3.new
        local function block(x, y, z, sx, sy, sz, class)
            local p = Instance.new(class or "Part", workspace)
            p.Anchored = true
            p.Size = v(sx, sy, sz)
            p.CFrame = CFrame.new(x, y, z)
            return p
        end
        local rig = Instance.new("Model", workspace)
        local root = Instance.new("Part", rig)
        root.Name = "HumanoidRootPart"
        root.Size = v(2,2,1)
        root.CFrame = CFrame.new(0,3,0)
        local h = Instance.new("Humanoid", rig)
        h.HipHeight = 2
        h.WalkSpeed = 16
        local function walk()
            h:Move(v(1,0,0), false)
        end
        local function steps(n)
            for i=1,n do workspace:StepPhysics(1/60) end
        end
        local function ramp()
            local p = block(12,5,0,20,10,20,"WedgePart")
            p.CFrame = p.CFrame * CFrame.Angles(0,math.pi/2,0)
            return p
        end
    "#;
    lua.load(format!("{setup}\n{body}"))
        .set_name("walk")
        .exec()
        .unwrap();
}

#[test]
fn steps_onto_ledge_lower_than_the_hips() {
    run(r#"
        block(12,0.75,0,16,1.5,10)
        walk()
        steps(45)
        assert(root.Position.X > 10 and math.abs(root.Position.Y-4.5)<0.05, tostring(root.Position))
    "#);
}

#[test]
fn tall_wall_blocks_a_walking_character() {
    run(r#"
        block(12,1.5,0,16,3,10)
        walk()
        steps(45)
        assert(root.Position.X > 2 and root.Position.X < 4 and math.abs(root.Position.Y-3)<0.05, tostring(root.Position))
    "#);
}

#[test]
fn short_rig_cannot_step_through_a_wall_above_its_hips() {
    run(r#"
        h.HipHeight = 0.5
        root.CFrame = CFrame.new(0,1.5,0)
        block(12,0.55,0,16,1.1,10)
        walk()
        steps(45)
        assert(root.Position.X < 4 and math.abs(root.Position.Y-1.5)<0.05, tostring(root.Position))
    "#);
}

#[test]
fn short_steps_down_keep_running() {
    run(r#"
        for i=0,4 do block(3*i, (5-i)/2, 0, 3,5-i,10) end
        root.CFrame = CFrame.new(0,8,0)
        walk()
        for i=1,64 do
            steps(1)
            assert(h:GetState() == Enum.HumanoidStateType.Running, i..": "..tostring(root.Position).." "..h:GetState().Name)
        end
        assert(root.Position.X > 15 and math.abs(root.Position.Y-3)<0.05, tostring(root.Position))
    "#);
}

#[test]
fn ascends_oriented_wedge_instead_of_its_bounding_box() {
    run(r#"
        ramp()
        h.MaxSlopeAngle = 50
        walk()
        steps(45)
        local p = root.Position
        assert(p.X>10 and math.abs(p.Y-(3+0.5*(p.X-2)))<0.6, tostring(p))
        assert(h:GetState()==Enum.HumanoidStateType.Running)
    "#);
}

#[test]
fn steep_wedge_sheds_a_character_below_its_slope_limit() {
    run(r#"
        ramp()
        h.MaxSlopeAngle = 20
        root.CFrame = CFrame.new(12,8.5,0)
        h:Move(v(0,0,0), false)
        steps(120)
        assert(root.Position.X < 11, tostring(root.Position))
    "#);
}

#[test]
fn rotated_box_does_not_fill_its_bounding_box() {
    run(r#"
        local p=block(6,2.5,6,8,5,8)
        p.CFrame = p.CFrame*CFrame.Angles(0,math.pi/4,0)
        root.CFrame=CFrame.new(1,10,1)
        steps(60)
        assert(math.abs(root.Position.Y-3)<0.05, tostring(root.Position))
    "#);
}

#[test]
fn curved_shapes_use_their_real_tops() {
    run(r#"
        local p=block(0,5,0,10,10,10)
        p.Shape = Enum.PartType.Ball
        root.CFrame=CFrame.new(0,15,0)
        steps(50)
        assert(math.abs(root.Position.Y-13)<0.05,tostring(root.Position))
        root.CFrame=CFrame.new(4.9,15,4.9)
        steps(55)
        assert(math.abs(root.Position.Y-3)<0.05,tostring(root.Position))
        p.Shape=Enum.PartType.Cylinder
        root.CFrame=CFrame.new(0,15,3)
        steps(55)
        assert(math.abs(root.Position.Y-12)<0.06,tostring(root.Position))
    "#);
}

#[test]
fn jump_can_leave_the_floor_but_not_from_a_stale_ground_flag() {
    run(r#"
        walk()
        steps(3)
        root.CFrame = CFrame.new(0,30,0)
        h.Jump = true
        steps(2)
        assert(root.AssemblyLinearVelocity.Y<0,tostring(root.AssemblyLinearVelocity))
        steps(50)
        h.Jump = true
        steps(1)
        assert(h:GetState()==Enum.HumanoidStateType.Jumping)
        steps(6)
        assert(root.AssemblyLinearVelocity.Y>0)
        assert(h:GetState()==Enum.HumanoidStateType.Freefall,h:GetState().Name)
    "#);
}

#[test]
fn collision_filters_still_exclude_solids_and_sensors() {
    run(r#"
        local wall=block(4,6,0,1,12,10)
        local filter=Instance.new("NoCollisionConstraint",root)
        filter.Part0,filter.Part1=root,wall
        block(7,6,0,1,12,10).CanCollide = false
        block(11,6,0,1,12,10)
        walk()
        steps(54)
        assert(math.abs(root.Position.X-9.75)<0.01,tostring(root.Position))
    "#);
}

#[test]
fn climbing_trusses_respects_state_enablement() {
    run(r#"
        block(4,12,0,2,24,2,"TrussPart")
        h:SetStateEnabled(Enum.HumanoidStateType.Climbing,false)
        walk()
        steps(25)
        assert(math.abs(root.Position.Y-3)<0.01,tostring(root.Position))
        h:SetStateEnabled(Enum.HumanoidStateType.Climbing,true)
        steps(30)
        assert(h:GetState()==Enum.HumanoidStateType.Climbing, h:GetState().Name)
        assert(root.Position.Y>7,tostring(root.Position))
        assert(math.abs(root.AssemblyLinearVelocity.Y-11.2)<0.01)
        local y = root.Position.Y
        h:Move(v(0,0,0),false)
        steps(18)
        assert(h:GetState()==Enum.HumanoidStateType.Climbing)
        assert(math.abs(root.Position.Y-y)<0.05,tostring(root.Position))
        h:Move(v(-1,0,0),false)
        steps(8)
        assert(root.Position.Y<y-1 and h:GetState()==Enum.HumanoidStateType.Climbing,tostring(root.Position))
    "#);
}

#[test]
fn walks_turn_gradually_unless_auto_rotate_is_off() {
    run(r#"
        h.AutoRotate=false
        walk()
        steps(15)
        assert(root.CFrame.LookVector.Z < -0.99)
        h.AutoRotate=true
        steps(1)
        assert(root.CFrame.LookVector.X>0 and root.CFrame.LookVector.X<0.5)
        steps(45)
        assert(root.CFrame.LookVector.X>0.99,tostring(root.CFrame.LookVector))
    "#);
}

#[test]
fn low_ceiling_stops_steps_without_trapping_a_character() {
    run(r#"
        block(12,0.75,0,16,1.5,10)
        local roof=block(9,5.5,0,22,0.2,10)
        walk()
        steps(45)
        assert(root.Position.X <= 4.01 and math.abs(root.Position.Y-3)<0.05,tostring(root.Position))
        h:Move(v(-1,0,0),false)
        steps(18)
        assert(root.Position.X<0,tostring(root.Position))
        roof:Destroy()
        walk()
        steps(45)
        assert(root.Position.X>9 and math.abs(root.Position.Y-4.5)<0.05,tostring(root.Position))
    "#);
}

#[test]
fn fast_walking_does_not_skip_thin_walls() {
    run(r#"
        block(5,5,0,0.1,10,10)
        h.WalkSpeed=200
        walk()
        steps(4)
        assert(math.abs(root.Position.X-4.20)<0.02,tostring(root.Position))
    "#);
}

#[test]
fn floor_material_tracks_support_and_takeoff() {
    run(r#"
        local wedge=ramp()
        wedge.Material=Enum.Material.Slate
        walk()
        steps(36)
        assert(h.FloorMaterial==Enum.Material.Slate, tostring(h.FloorMaterial))
        wedge.Material=Enum.Material.Brick
        steps(1)
        assert(h.FloorMaterial==Enum.Material.Brick,tostring(h.FloorMaterial))
        h.Jump=true
        steps(1)
        assert(h.FloorMaterial==Enum.Material.Air,tostring(h.FloorMaterial))
    "#);
}

#[test]
fn jumping_from_trusses_separates_before_regripping() {
    run(r#"
        block(4,15,0,2,30,2,"TrussPart")
        walk()
        steps(30)
        assert(h:GetState()==Enum.HumanoidStateType.Climbing)
        h.Jump=true
        steps(3)
        assert(h:GetState()~=Enum.HumanoidStateType.Climbing,h:GetState().Name)
        assert(root.AssemblyLinearVelocity.Y>20,tostring(root.AssemblyLinearVelocity))
    "#);
}

#[test]
fn floor_material_follows_the_actual_terrain_cell() {
    run(r#"
        local t=workspace.Terrain
        t:FillBlock(CFrame.new(-2,2,-2),v(4,4,4),Enum.Material.Grass)
        t:FillBlock(CFrame.new(2,2,-2),v(4,4,4),Enum.Material.Rock)
        root.CFrame=CFrame.new(-2,7,-2)
        walk()
        steps(5)
        assert(h.FloorMaterial==Enum.Material.Grass,tostring(h.FloorMaterial))
        steps(10)
        assert(h.FloorMaterial==Enum.Material.Rock,tostring(h.FloorMaterial))
    "#);
}

#[test]
fn climbing_signal_tracks_hanging_and_reversing() {
    let (lua, ctx, sched) = tests::hero_world();
    let step = |n| tests::pump_frames(&lua, &ctx, &sched, n, 1. / 60.);
    lua.load(
        r#"
        h=workspace.Hero.Humanoid
        speeds={}
        h.Climbing:Connect(function(s) table.insert(speeds,s) end)
        local p=Instance.new("TrussPart", workspace)
        p.Size=Vector3.new(2,32,2)
        p.CFrame=CFrame.new(4,16,0)
        p.Anchored=true
        h:Move(Vector3.xAxis,false)
    "#,
    )
    .exec()
    .unwrap();
    step(35);
    lua.load(
        r#"
        assert(#speeds==1 and math.abs(speeds[1]-14)<0.01,table.concat(speeds,","))
        h:Move(Vector3.zero,false)
    "#,
    )
    .exec()
    .unwrap();
    step(10);
    lua.load(
        r#"
        assert(#speeds==2 and speeds[2]==0,table.concat(speeds,","))
        h:Move(-Vector3.xAxis,false)
    "#,
    )
    .exec()
    .unwrap();
    step(8);
    lua.load(
        r#"
        assert(#speeds==3 and math.abs(speeds[3]+14)<0.01,table.concat(speeds,","))
    "#,
    )
    .exec()
    .unwrap();
}

#[test]
fn sleeping_character_senses_floor_changes_once_and_can_jump() {
    let (lua, ctx, sched) = tests::hero_world();
    let step = |n| tests::pump_frames(&lua, &ctx, &sched, n, 1. / 60.);
    lua.load(
        r#"
        h=workspace.Hero.Humanoid
        materials={}
        h:GetPropertyChangedSignal("FloorMaterial"):Connect(function()
            table.insert(materials, h.FloorMaterial.Name)
        end)
        workspace.Baseplate.Material=Enum.Material.Brick
        h:Move(Vector3.xAxis,false)
    "#,
    )
    .exec()
    .unwrap();
    step(10);
    lua.load("h:Move(Vector3.zero,false)").exec().unwrap();
    step(8);
    let state = ensure_state(&lua);
    let before = state.borrow().runs;
    step(10);
    assert_eq!(before, state.borrow().runs);
    lua.load(
        r#"
        assert(table.concat(materials,",")=="Brick",table.concat(materials,","))
        workspace.Baseplate.Material=Enum.Material.Slate
    "#,
    )
    .exec()
    .unwrap();
    step(4);
    lua.load(
        r#"
        assert(table.concat(materials,",")=="Brick,Slate",table.concat(materials,","))
        h.Jump=true
    "#,
    )
    .exec()
    .unwrap();
    step(6);
    lua.load(
        r#"
        assert(table.concat(materials,",")=="Brick,Slate,Air",table.concat(materials,","))
    "#,
    )
    .exec()
    .unwrap();
    step(60);
    lua.load(
        r#"
        assert(table.concat(materials,",")=="Brick,Slate,Air,Slate",table.concat(materials,","))
    "#,
    )
    .exec()
    .unwrap();
}
