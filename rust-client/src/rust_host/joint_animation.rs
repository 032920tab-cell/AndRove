//! One Animator evaluation commits all Motor6D, Bone and AnimationConstraint
//! targets together.
use super::*;

enum Applied {
    Original(Json),
    Numeric([f64; 3], [f64; 9]),
}

pub(crate) fn apply(
    lua: &Lua,
    ctx: &WorldRef,
    targets: &[(String, CFrameValue)],
    guards: &[String],
) -> mlua::Result<()> {
    if targets.is_empty() {
        return Ok(());
    }
    if targets.len() > LIMIT || guards.len() > LIMIT * 2 {
        return Err(err("animation rig target limit exceeded"));
    }
    let state = state(lua, ctx)?;
    let numeric = ctx.borrow().numeric_poses();
    let mut frames = Vec::new();
    let mut writes = Vec::new();
    let mut motors = Vec::new();
    let mut seen = HashSet::<&str, foldhash::fast::RandomState>::with_capacity_and_hasher(
        targets.len(), Default::default(),
    );
    for (id, cf) in targets {
        if !seen.insert(id) {
            return Err(err("duplicate animation target"));
        }
        live(ctx, id)?;
        let motor = animated(ctx, id);
        if !motor && !world::is_a(ctx, id, "Bone") {
            return Err(err("animation target must be Motor6D, Bone or AnimationConstraint"));
        }
        let target = Frame::from_cf(cf)?;
        // Keep unmodified animation targets numerical. A changed motor
        // still remembers its exact old value until the simulation flush.
        let packed = world::local_fields(&ctx.borrow(), id)
            .and_then(|f| f.packed_matrix("Transform"));
        if let Some((p, r)) = packed {
            let old = CFrameValue::new(p, r);
            if Frame::from_cf(&old).is_ok_and(|v| v == target) {
                continue;
            }
            if motor {
                let applied = match motor_field(ctx, id, "applied") {
                    Some(value) => Applied::Original(value),
                    None => Applied::Numeric(p, r),
                };
                motors.push((id.clone(), applied));
            }
        } else {
            let old = world::get_property(ctx, id, "Transform").unwrap_or(Json::Null);
            if Frame::decode(&old).is_ok_and(|v| v == target) {
                continue;
            }
            if motor {
                motors.push((id.clone(), Applied::Original(motor_field(ctx, id, "applied").unwrap_or(old))));
            }
        }
        if numeric {
            frames.push(world::FramePose {
                id: id.clone(), position: target.p, rotation: target.r,
            });
            continue;
        }
        let mut fields = serde_json::Map::with_capacity(1);
        fields.insert("Transform".into(), target.json());
        writes.push(world::PoseWrite {
            id: id.clone(),
            fields,
        });
    }
    if writes.is_empty() && frames.is_empty() {
        return Ok(());
    }
    {
        let state = state.borrow();
        if state.pending.len() + motors.len() > LIMIT
            && state.pending.len() + motors.iter().filter(|(id, _)| !state.pending.contains(id)).count() > LIMIT
        {
            return Err(err("animation motor batch exceeds 4096 joints"));
        }
    }
    let command = if world::uses_actor_namespace(ctx) {
        let graph = Graph::build(ctx, Scope::Rigid)?;
        let ids = writes.iter().map(|w| w.id.clone()).collect::<Vec<_>>();
        Some(
            json!({"kind":"joint_animation","joints":ids,"guards":guards,"affected":ids,
            "targets":writes.iter().map(|w|json!({"id":w.id,"frame":w.fields["Transform"]})).collect::<Vec<_>>(),
            "fingerprint":solver::fingerprint(ctx,&graph,&ids,guards,false)?}),
        )
    } else {
        None
    };
    let changes = if numeric {
        let all_motors = frames.len() == motors.len();
        world::apply_animated_transforms(lua, ctx, frames, all_motors)?
    } else {
        world::apply_pose_command(ctx, writes, false, command)?
    };
    for (id, applied) in motors {
        // A private property, never a header field: keep the record's header
        // (and every rig cached against it) as it was.
        let mut w = ctx.borrow_mut();
        let data = w.nodes.pose_data_mut(&id).unwrap();
        match applied {
            Applied::Numeric(p, r) => data.properties.insert_pending_motor(MOTOR, p, r),
            Applied::Original(value) => {
                let mut marker = serde_json::Map::with_capacity(3);
                marker.insert("applied".into(), value);
                marker.insert("pending".into(), Json::Bool(true));
                marker.insert("source".into(), Json::from(0));
                data.properties.insert(MOTOR.into(), Json::Object(marker));
            }
        }
        state.borrow_mut().pending.insert(id);
    }
    world::pose_events(lua, ctx, changes)
}
