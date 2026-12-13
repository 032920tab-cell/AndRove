//! Ordinary in-world movers, stepped through the public Luau API.
use super::*;

fn run(scenario: &str) {
    let (lua, _ctx, _sched) = tests::setup_world(Vec::new());
    let setup = r#"
        workspace.Gravity = 0
        local function body(x)
            local p = Instance.new("Part",workspace)
            p.CanCollide = false
            p.CFrame = CFrame.new(x, 50, 0)
            p.Size = Vector3.new(2,2,2)
            p.CustomPhysicalProperties = PhysicalProperties.new(1,0,0)
            return p,Instance.new("Attachment",p)
        end
        local function step()
            workspace:StepPhysics(1/60)
        end
        local function near(value, target, label)
            assert((value-target).Magnitude < .001, (label or "motion")..": "..tostring(value).." expected "..tostring(target))
        end
        local p,a = body(0)
        local v = Vector3.new
        local function linear()
            local lv = Instance.new("LinearVelocity",p)
            lv.Attachment0 = a
            lv.ForceLimitsEnabled = false
            return lv
        end
    "#;
    lua.load(format!("{setup}\n{scenario}"))
        .set_name("physics movers")
        .exec()
        .unwrap();
}

#[test]
fn plane_drives_two_axes_but_preserves_normal_velocity_and_gravity() {
    run(r#"
        workspace.Gravity = 60
        local d = linear()
        d.VelocityConstraintMode = Enum.VelocityConstraintMode.Plane
        d.PrimaryTangentAxis = v(1,0,0)
        d.SecondaryTangentAxis = v(0,0,1)
        d.PlaneVelocity = Vector2.new(-3,6)
        d.VectorVelocity = v(100,100,100)
        p.AssemblyLinearVelocity = v(2,10,3)
        step()
        near(p.AssemblyLinearVelocity,v(-3,9,6))
        near(p.Position,v(-.05,50.15,.1))
        d.Enabled = false
        step()
        near(p.AssemblyLinearVelocity,v(-3,8,6))
    "#);
}

#[test]
fn magnitude_limits_a_single_impulse_including_gravity_and_changes_of_direction() {
    run(r#"
        local d = linear()
        d.ForceLimitsEnabled = true
        d.MaxForce = p:GetMass() * 60
        d.VectorVelocity = v(30,40,0)
        step()
        near(p.AssemblyLinearVelocity,v(.6,.8,0), "one force budget")
        workspace.Gravity = 60
        p.AssemblyLinearVelocity = v(0,0,0)
        d.VectorVelocity = v(0,0,0)
        step()
        near(p.AssemblyLinearVelocity,v(0,0,0), "hold height")
        d.MaxForce = p:GetMass() * 30
        step()
        near(p.AssemblyLinearVelocity,v(0,-.5,0), "insufficient lift")
        d.ForceLimitsEnabled = false
        d.MaxForce = 0
        d.VectorVelocity = v(-10,15,20)
        step()
        near(p.AssemblyLinearVelocity,v(-10,15,20), "unlimited")
    "#);
}

#[test]
fn planar_and_vector_limits_follow_rotated_attachment_axes() {
    run(r#"
        a.CFrame = CFrame.Angles(0,0,math.pi/2)
        local d = linear()
        d.ForceLimitsEnabled = true
        d.ForceLimitMode = Enum.ForceLimitMode.PerAxis
        d.RelativeTo = Enum.ActuatorRelativeTo.Attachment0
        d.VelocityConstraintMode = Enum.VelocityConstraintMode.Plane
        d.PlaneVelocity = Vector2.new(10,20)
        local unit = p:GetMass()*60
        d.MaxPlanarAxesForce = Vector2.new(unit*2,0)
        d.MaxAxesForce = v(0,unit*3,0)
        p.AssemblyLinearVelocity = v(1,0,5)
        step()
        near(p.AssemblyLinearVelocity,v(1,2,5), "rotated plane")
        d.VelocityConstraintMode = Enum.VelocityConstraintMode.Vector
        d.VectorVelocity = v(10,20,0)
        step()
        near(p.AssemblyLinearVelocity,v(-2,2,5), "rotated vector")
    "#);
}

#[test]
fn relative_drive_reads_moving_frame_and_conserves_linear_momentum_on_reaction() {
    run(r#"
        local q,b = body(10)
        b.CFrame = CFrame.Angles(0,0,math.pi/2)
        local d = linear()
        d.Attachment1 = b
        d.RelativeTo = Enum.ActuatorRelativeTo.Attachment1
        d.VectorVelocity = v(4,0,0)
        d.ReactionForceEnabled = false
        q.AssemblyLinearVelocity = v(0,6,0)
        step()
        near(p.AssemblyLinearVelocity,v(0,10,0), "moving reference")
        near(q.AssemblyLinearVelocity,v(0,6,0), "no reaction")
        p.AssemblyLinearVelocity = v(0,0,0)
        q.AssemblyLinearVelocity = v(0,0,0)
        d.ReactionForceEnabled = true
        step()
        near(p.AssemblyLinearVelocity,v(0,2,0), "reaction on first")
        near(q.AssemblyLinearVelocity,v(0,-2,0), "reaction on second")
    "#);
}

#[test]
fn changing_mass_and_shape_recomputes_the_next_impulse() {
    run(r#"
        local d = linear()
        d.VectorVelocity = v(60,0,0)
        d.ForceLimitsEnabled = true
        d.MaxForce = 480
        local function accelerate()
            local before = p.AssemblyLinearVelocity
            local m = p:GetMass()
            step()
            near(p.AssemblyLinearVelocity - before, v(8 / m,0,0))
        end
        accelerate()
        accelerate()
        p.Size = v(4,4,4)
        accelerate()
        p.CustomPhysicalProperties = PhysicalProperties.new(.25,0,0)
        accelerate()
        p.Shape = Enum.PartType.Ball
        accelerate()
        p.Shape = Enum.PartType.Cylinder
        accelerate()
        p.CustomPhysicalProperties = nil
        p.Material = Enum.Material.Metal
        accelerate()
    "#);
}
