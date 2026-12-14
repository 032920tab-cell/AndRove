//! Sweep about a translating assembly mass center. Time is measured in seconds.
use super::*;
use geometry::PosedPrimitive as Solid;

fn cast(
    part: Solid,
    target: Solid,
    center: [f64; 3],
    angular: [f64; 3],
    linear: [f64; 3],
    reach: f64,
    limit: f64,
) -> Result<Option<(f64, summaries::Face)>, ()> {
    let speed = len3(angular);
    let axis = scale3(angular, 1. / speed);
    let bound = speed * reach + len3(linear);
    let mut time = 0.;
    let mut pose = part;
    for _ in 0..64 {
        let gap = pose.separating_gap(&target).ok_or(())?;
        if gap < 1e-6 {
            if let Some((face, _)) = round::member_contact(&pose, &target, [0.; 3]) {
                let pivot = add3(center, scale3(linear, time));
                let velocity = add3(linear, cross3(angular, sub3(face.point, pivot)));
                if dot3(velocity, face.normal) >= -1e-9 {
                    return Err(());
                }
                return Ok(Some((time, face)));
            }
        }
        // No point moves faster than the sum of translation and tip speed. Nudge through
        // numerical tangency so the contact solver can construct a patch.
        if time >= limit || gap > bound * (limit - time) + 1e-8 {
            return Ok(None);
        }
        time = (time + gap.max(1e-8) / bound).min(limit);
        let step = axis_angle_matrix(axis, speed * time);
        pose.position = add3(
            add3(center, scale3(linear, time)),
            mul_mat_vec(&step, sub3(part.position, center)),
        );
        pose.rotation = mul_mat(&step, &part.rotation);
    }
    Err(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn impact(
    ctx: &world::WorldRef,
    body: &mut SimulatedAssembly,
    axis: [f64; 3],
    limit: f64,
    colliders: Colliders<'_>,
    surfaces: &[SurfaceProps],
    ignore: &HashMap<String, HashSet<String>>,
    contacts: &mut BTreeSet<(String, String)>,
    mut frame: Option<&mut summaries::Frame>,
) -> Option<f64> {
    let center = body.center();
    let speed = len3(body.ang_vel);
    let mut best = limit;
    let mut clear = true;
    let mut selected = None;
    let mut hits = SweepContacts::default();
    let mark = frame.as_deref().map_or(0, summaries::Frame::mark);
    for (member, touch, part, _) in round::solids(body) {
        let reach = len3(sub3(part.position, center)) + 0.5 * len3(part.size);
        if part.shape > 4 {
            clear = false;
            continue;
        }
        let ext = world_extents(&part.rotation, scale3(part.size, 0.5));
        let bounds = Aabb3::from_center_extents(
            part.position,
            ext.map(|x| x + reach * (speed * best).min(2.)),
        )
        .swept(scale3(body.lin_vel, best));
        let excluded = ignore.get(member);
        for (index, col) in colliders.nearby(bounds) {
            if !round::eligible(body, col, bounds, excluded) {
                continue;
            }
            if col.shape & precise::MESH != 0 {
                clear = false;
                continue;
            }
            let Some(target) = precise::posed(ctx, &col.id, col.shape, col.bounds) else {
                clear = false;
                continue;
            };
            let (time, face) = match cast(
                part,
                target,
                center,
                body.ang_vel,
                body.lin_vel,
                reach,
                best,
            ) {
                Ok(Some(hit)) => hit,
                Ok(None) => continue,
                Err(()) => {
                    clear = false;
                    continue;
                }
            };
            let closer = time < best - 1e-10;
            hits.consider(member, touch, col, closer);
            if let Some(f) = frame.as_deref_mut() {
                if closer {
                    f.rollback(mark);
                }
                f.fixed(
                    member,
                    summaries::Motion::of(body).translated(scale3(body.lin_vel, time)),
                    col,
                    face,
                );
            }
            if selected.is_none() || time < best {
                best = time;
                selected = Some((index, face, member));
            }
        }
    }
    // A partial result cannot rule out an earlier hit on the linear path.
    if !clear && body.lin_vel != [0.; 3] {
        if let Some(f) = frame {
            f.rollback(mark);
        }
        return None;
    }
    let before = body.rot;
    let Some((index, face, member)) = selected else {
        if body.lin_vel == [0.; 3] {
            return None;
        }
        body.rot = orthonormalize(mul_mat(&axis_angle_matrix(axis, speed * limit), &before));
        body.keep_center(before);
        body.pos = add3(body.pos, scale3(body.lin_vel, limit));
        return Some(limit);
    };
    hits.finish(contacts);
    let material = if body.compound() {
        read_surface_props(ctx, member)
    } else {
        body.surface
    };
    body.rot = orthonormalize(mul_mat(&axis_angle_matrix(axis, speed * best), &before));
    body.keep_center(before);
    body.pos = add3(body.pos, scale3(body.lin_vel, best));
    body.ensure_inertia(ctx);
    round::fixed_impulse(
        ctx,
        body,
        colliders.get(index),
        index,
        surfaces,
        material,
        face,
    );
    Some(best)
}
