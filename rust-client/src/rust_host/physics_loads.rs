//! World-space loads from the last solver substep, keyed by constraint.
use super::*;

pub(super) type Readings = [(Arc<str>, Sample)];

#[derive(Default)]
pub(super) struct Sample {
    pub applied: bool,
    force: [f64; 3],
    torque: [f64; 3],
    reaction: bool,
    pub other_torque: [f64; 3],
}

impl Sample {
    pub fn record(&mut self, force: [f64; 3], torque: [f64; 3], reaction: bool) {
        self.applied = true;
        self.force = force;
        self.torque = torque;
        self.reaction = reaction;
        self.other_torque = scale3(torque, -1.);
    }
}

fn read(
    lua: &Lua,
    ctx: &world::WorldRef,
    id: &str,
    args: MultiValue,
    torque: bool,
) -> mlua::Result<MultiValue> {
    let second = match args.front() {
        Some(Value::Integer(0) | Value::Number(0.)) => false,
        Some(Value::Integer(1) | Value::Number(1.)) => true,
        _ => return Err(err("constraint bodyId must be 0 or 1")),
    };
    if !matches!(
        ctx.borrow().nodes.class_name(id),
        Some(
            "VectorForce"
                | "Torque"
                | "AlignPosition"
                | "AlignOrientation"
                | "LinearVelocity"
                | "AngularVelocity"
        )
    ) {
        return Err(err("constraint does not expose solver loads"));
    }
    let state = ensure_state(lua);
    let st = state.borrow();
    let value = st
        .loads
        .get(id)
        .filter(|s| {
            st.world_uid == ctx.borrow().uid
                && (!second || s.reaction)
                && read_bool(ctx, id, "Enabled") != Some(false)
        })
        .map_or([0.; 3], |s| match (torque, second) {
            (true, true) => s.other_torque,
            (true, false) => s.torque,
            (false, true) => scale3(s.force, -1.),
            (false, false) => s.force,
        });
    let [x, y, z] = value.map(|v| v as f32);
    Ok(MultiValue::from_vec(vec![Value::Vector(
        mlua::Vector::new(x, y, z),
    )]))
}

pub(super) fn install(ctx: &world::WorldRef) {
    world::register_method(ctx, "Constraint", "GetDebugAppliedForce", |l, c, i, a| {
        read(l, c, i, a, false)
    });
    world::register_method(ctx, "Constraint", "GetDebugAppliedTorque", |l, c, i, a| {
        read(l, c, i, a, true)
    });
}
