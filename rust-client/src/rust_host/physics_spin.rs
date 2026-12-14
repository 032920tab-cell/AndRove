//! Rotation-only sweep about the assembly's mass center.
use super::*;
use geometry::PosedPrimitive as Solid;

fn cast(
    part: Solid,
    target: Solid,
    center: [f64; 3],
    axis: [f64; 3],
    reach: f64,
    limit: f64,
) -> Option<(f64, summaries::Face)> {
    let mut angle = 0.;
    let mut pose = part;
    for _ in 0..64 {
        let gap = pose.separating_gap(&target)?;
        if gap < 1e-6 {
            if let Some((face, _)) = round::member_contact(&pose, &target, [0.; 3]) {
                let velocity = cross3(axis, sub3(face.point, center));
                return (dot3(velocity, face.normal) < -1e-9).then_some((angle, face));
            }
        }
        // No point travels farther than reach * angle. Nudge through
        // numerical tangency so the contact solver can construct a patch.
        angle += gap.max(1e-8) / reach;
        if angle > limit {
            break;
        }
        let step = axis_angle_matrix(axis, angle);
        pose.position = add3(center, mul_mat_vec(&step, sub3(part.position, center)));
        pose.rotation = mul_mat(&step, &part.rotation);
    }
    None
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
    let mut best = limit.min(std::f64::consts::TAU);
    let mut selected = None;
    let mut hits = SweepContacts::default();
    let mark = frame.as_deref().map_or(0, summaries::Frame::mark);
    for (member, touch, part, _) in round::solids(body) {
        let reach = len3(sub3(part.position, center)) + 0.5 * len3(part.size);
        if reach * best < 1e-8 || part.shape > 4 {
            continue;
        }
        let ext = world_extents(&part.rotation, scale3(part.size, 0.5));
        let bounds =
            Aabb3::from_center_extents(part.position, ext.map(|x| x + reach * best.min(2.)));
        let excluded = ignore.get(member);
        for (index, col) in colliders.nearby(bounds) {
            if col.shape & precise::MESH != 0 || !round::eligible(body, col, bounds, excluded) {
                continue;
            }
            let Some(target) = precise::posed(ctx, &col.id, col.shape, col.bounds) else {
                continue;
            };
            let Some((angle, face)) = cast(part, target, center, axis, reach, best) else {
                continue;
            };
            let closer = angle < best - 1e-8;
            hits.consider(member, touch, col, closer);
            if let Some(f) = frame.as_deref_mut() {
                if closer {
                    f.rollback(mark);
                }
                f.fixed(member, summaries::Motion::of(body), col, face);
            }
            if selected.is_none() || angle < best {
                best = angle;
                selected = Some((index, face, member));
            }
        }
    }
    let (index, face, member) = selected?;
    hits.finish(contacts);
    let material = if body.compound() {
        read_surface_props(ctx, member)
    } else {
        body.surface
    };
    let before = body.rot;
    body.rot = orthonormalize(mul_mat(&axis_angle_matrix(axis, best), &before));
    body.keep_center(before);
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
