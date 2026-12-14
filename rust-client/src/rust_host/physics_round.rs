//! Analytic contacts for free balls. Normals point from B into A.
use super::*;

fn radius(body: &SimulatedAssembly) -> f64 {
    let [x, y, z] = body.collision_half();
    x.min(y).min(z)
}

pub(super) fn contact(
    a: &SimulatedAssembly,
    b: &SimulatedAssembly,
) -> Option<(summaries::Face, f64)> {
    if a.shape != 0 {
        let (mut face, depth) = contact(b, a)?;
        face.normal = scale3(face.normal, -1.);
        return Some((face, depth));
    }
    let r = radius(a);
    let delta = sub3(a.pos, b.pos);
    let (normal, depth) = if b.shape == 0 {
        let distance = len3(delta);
        let normal = if distance > 1e-10 {
            scale3(delta, 1. / distance)
        } else {
            let relative = sub3(b.lin_vel, a.lin_vel);
            if len3(relative) > 1e-10 {
                normalize3(relative)
            } else {
                [1., 0., 0.]
            }
        };
        (normal, r + radius(b) - distance)
    } else {
        let (normal, gap) = box_distance(delta, &b.rot, b.collision_half());
        (normal, r - gap)
    };
    if depth < 0. {
        return None;
    }
    let point = add3(a.pos, scale3(normal, depth * 0.5 - r));
    Some((
        summaries::Face {
            point,
            normal,
            area: 0.,
        },
        depth,
    ))
}

fn box_distance(delta: [f64; 3], rot: &[f64; 9], h: [f64; 3]) -> ([f64; 3], f64) {
    let p = mul_mat_vec(&transpose_mat(rot), delta);
    let nearest = std::array::from_fn(|k| p[k].clamp(-h[k], h[k]));
    let offset = sub3(p, nearest);
    let distance = len3(offset);
    if distance > 1e-10 {
        (mul_mat_vec(rot, scale3(offset, 1. / distance)), distance)
    } else {
        // Inside the box: leave through the closest face.
        let gap = |k: usize| h[k] - p[k].abs();
        let mut axis = 0;
        for k in 1..3 {
            if gap(k) < gap(axis) {
                axis = k;
            }
        }
        let mut n = [0.; 3];
        n[axis] = p[axis].signum();
        (mul_mat_vec(rot, n), -gap(axis))
    }
}

pub(super) fn cast_simple(
    body: &SimulatedAssembly,
    other: &geometry::PosedPrimitive,
    dir: [f64; 3],
    limit: f64,
) -> Option<(f64, [f64; 3], f64)> {
    let start = sub3(body.pos, other.position);
    let half = scale3(other.size, 0.5);
    let r = radius(body);
    let mut travel = 0.;
    // Advance to the separating plane at the closest point. One step for
    // a face, more for a rounded edge or corner; never jump past contact.
    for _ in 0..32 {
        let delta = add3(start, scale3(dir, travel));
        let (normal, distance) = if other.shape == 0 {
            let d = len3(delta);
            let n = if d > 1e-10 {
                scale3(delta, 1. / d)
            } else {
                scale3(dir, -1.)
            };
            (n, d - half[0].min(half[1]).min(half[2]))
        } else {
            box_distance(delta, &other.rotation, half)
        };
        let closing = -dot3(dir, normal);
        if closing <= 1e-8 {
            return None;
        }
        let gap = distance - r;
        if gap <= 1e-8 {
            return Some((travel, normal, (-gap).max(0.)));
        }
        travel += gap / closing;
        if travel > limit + 1e-7 {
            return None;
        }
    }
    None
}

struct ContactArm {
    arm: [f64; 3],
    inverse: f64,
}

impl ContactArm {
    fn velocity(&self, body: &SimulatedAssembly) -> [f64; 3] {
        add3(body.lin_vel, cross3(body.ang_vel, self.arm))
    }
    fn response(&self, body: &SimulatedAssembly, axis: [f64; 3]) -> f64 {
        if self.inverse == 0. {
            return 0.;
        }
        let moment = cross3(self.arm, axis);
        self.inverse + dot3(moment, body.spin(moment))
    }
    fn push(&self, body: &mut SimulatedAssembly, impulse: [f64; 3]) {
        if self.inverse == 0. {
            return;
        }
        body.lin_vel = add3(body.lin_vel, scale3(impulse, self.inverse));
        body.ang_vel = add3(body.ang_vel, body.spin(cross3(self.arm, impulse)));
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn advance(
    ctx: &world::WorldRef,
    body: &mut SimulatedAssembly,
    colliders: Colliders<'_>,
    surfaces: &[SurfaceProps],
    ignore: &HashMap<String, HashSet<String>>,
    mut remaining: f64,
    contacts: &mut BTreeSet<(String, String)>,
    mut summaries: Option<&mut summaries::Frame>,
) {
    body.grounded = false;
    let r = radius(body);
    body.step_extents = [r; 3];
    let excluded = ignore.get(body.root_id.as_ref());
    // Bound the work for a ball trapped between simultaneous contacts.
    for _ in 0..6 {
        let speed = len3(body.lin_vel);
        let distance = speed * remaining;
        if distance < 1e-10 {
            break;
        }
        let dir = scale3(body.lin_vel, 1. / speed);
        let path = scale3(body.lin_vel, remaining);
        let bounds = body.contact_bounds().swept(path);
        let mark = summaries.as_deref().map_or(0, summaries::Frame::mark);
        let mut hits = SweepContacts::default();
        let mut best = distance;
        let mut selected = None;
        for (index, col) in colliders.nearby(bounds) {
            if !col.can_collide
                || !bounds.overlaps(&col.bounds, 1e-6)
                || (body.character_id.is_some() && body.character_id == col.character_ancestor)
                || excluded.is_some_and(|ids| ids.contains(col.id.as_ref()))
            {
                continue;
            }
            let Some((d, n, depth)) = precise::ball_cast(ctx, colliders.scene, body, col, dir, best)
            else {
                continue;
            };
            if d > best + 1e-7 {
                continue;
            }
            let closer = d < best - 1e-7;
            let point = sub3(add3(body.pos, scale3(dir, d)), scale3(n, r - depth));
            hits.consider(&body.root_id, body.can_touch, col, closer);
            if let Some(frame) = summaries.as_deref_mut() {
                if closer {
                    frame.rollback(mark);
                }
                frame.fixed(
                    &body.root_id,
                    summaries::Motion::of(body),
                    col,
                    summaries::Face {
                        point,
                        normal: n,
                        area: 0.,
                    },
                );
            }
            if selected.is_none() || d < best {
                best = d;
                selected = Some((index, n, point));
            }
        }
        hits.finish(contacts);
        let Some((index, n, point)) = selected else {
            body.pos = add3(body.pos, path);
            break;
        };
        body.pos = add3(point, scale3(n, r));
        remaining = (remaining - best.max(0.) / speed).max(0.);
        let col = colliders.get(index);
        let (mu, bounce) = combine_surface_props(body.surface, col.surface(surfaces));
        let surface = summaries::Motion::fixed(ctx, col).at(point);
        let arm = ContactArm {
            arm: scale3(n, -r),
            inverse: 1. / body.mass,
        };
        let approach = -dot3(sub3(body.lin_vel, surface), n);
        let restitution = if approach > BOUNCE_VELOCITY_THRESHOLD {
            bounce
        } else {
            0.
        };
        let dv = approach.max(0.) * (1. + restitution);
        body.lin_vel = add3(body.lin_vel, scale3(n, dv));
        if n[1] > 0.7 && restitution == 0. {
            body.grounded = true;
            body.floor_index = Some(index);
        }
        if mu > 0. && !body.horizontal_drive {
            let slip = sub3(arm.velocity(body), surface);
            let tangent = sub3(slip, scale3(n, dot3(slip, n)));
            let speed = len3(tangent);
            if speed > 1e-7 {
                body.ensure_inertia(ctx);
                let axis = scale3(tangent, 1. / speed);
                let drag = (speed / arm.response(body, axis)).min(mu * dv * body.mass);
                arm.push(body, scale3(axis, -drag));
            }
        }
        // Anchored conveyor velocity changes impulses but not geometry.
        let inward = dot3(body.lin_vel, n).min(0.);
        body.lin_vel = sub3(body.lin_vel, scale3(n, inward));
    }
}

pub(super) fn resolve(
    ctx: &world::WorldRef,
    a: &mut SimulatedAssembly,
    b: &mut SimulatedAssembly,
    i: usize,
    j: usize,
    face: summaries::Face,
    depth: f64,
) {
    let n = face.normal;
    let support_a = a.grounded && n[1] < -0.99999;
    let support_b = b.grounded && n[1] > 0.99999;
    if support_a {
        b.grounded = true;
        b.resting_on = Some(i);
    } else if support_b {
        a.grounded = true;
        a.resting_on = Some(j);
    }
    let half = scale3(n, depth * 0.5);
    let left = ContactArm {
        arm: sub3(sub3(face.point, half), a.pos),
        inverse: if support_a { 0. } else { 1. / a.mass },
    };
    let right = ContactArm {
        arm: sub3(add3(face.point, half), b.pos),
        inverse: if support_b { 0. } else { 1. / b.mass },
    };
    let correction = scale3(n, depth / (left.inverse + right.inverse));
    a.pos = add3(a.pos, scale3(correction, left.inverse));
    b.pos = sub3(b.pos, scale3(correction, right.inverse));
    let vn = dot3(sub3(left.velocity(a), right.velocity(b)), n);
    if vn >= 0. {
        return;
    }
    a.ensure_inertia(ctx);
    b.ensure_inertia(ctx);
    let (friction, bounce) = combine_surface_props(a.surface, b.surface);
    let restitution = if -vn > BOUNCE_VELOCITY_THRESHOLD {
        bounce
    } else {
        0.
    };
    let impulse = -(1. + restitution) * vn / (left.response(a, n) + right.response(b, n));
    left.push(a, scale3(n, impulse));
    right.push(b, scale3(n, -impulse));
    if friction <= 0. {
        return;
    }
    let relative = sub3(left.velocity(a), right.velocity(b));
    let tangent = sub3(relative, scale3(n, dot3(relative, n)));
    let speed = len3(tangent);
    if speed > 1e-6 {
        let dir = scale3(tangent, 1. / speed);
        let drag =
            (speed / (left.response(a, dir) + right.response(b, dir))).min(friction * impulse);
        left.push(a, scale3(dir, -drag));
        right.push(b, scale3(dir, drag));
    }
}
