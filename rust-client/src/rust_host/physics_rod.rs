//! Fixed separation and optional independent cones at the rod ends.
use super::*;

pub(super) fn limits(ctx: &world::WorldRef, id: &str) -> Option<[f64; 2]> {
    (read_bool(ctx, id, "LimitsEnabled") == Some(true)).then(|| {
        ["LimitAngle0", "LimitAngle1"].map(|key| {
            read_number(ctx, id, key)
                .unwrap_or(90.)
                .clamp(0., 180.)
                .to_radians()
        })
    })
}

pub(super) fn outside(delta: [f64; 3], a: &[f64; 9], b: &[f64; 9], angles: [f64; 2]) -> bool {
    let distance = len3(delta);
    distance > 1e-9
        && (dot3(col0(a), delta) < distance * (angles[0].cos() - 1e-8)
            || -dot3(col0(b), delta) < distance * (angles[1].cos() - 1e-8))
}

// A fixed end can only pivot the rod itself. At a movable end, rotate
// around the attachment rather than the part origin to preserve length.
fn cone_pose(
    end: &ConstraintEndpoint,
    other: &ConstraintEndpoint,
    bodies: &mut [SimulatedAssembly],
    limit: f64,
) {
    let (p, r, ..) = eval_endpoint(end, bodies);
    let (q, ..) = eval_endpoint(other, bodies);
    let dir = normalize3(sub3(q, p));
    let axis = col0(&r);
    let cosine = dot3(axis, dir);
    if cosine >= limit.cos() {
        return;
    }
    let cross = cross3(axis, dir);
    let len = len3(cross);
    let normal = if len > 1e-10 {
        scale3(cross, 1. / len)
    } else {
        col1(&r)
    };
    let excess = len.atan2(cosine) - limit;
    if let Some(i) = end.body() {
        let body = &mut bodies[i];
        let turn = axis_angle_matrix(normal, excess);
        body.pos = add3(p, mul_mat_vec(&turn, sub3(body.pos, p)));
        body.rot = orthonormalize(mul_mat(&turn, &body.rot));
        body.step_extents = world_extents(&body.rot, body.collision_half());
    } else if let Some(i) = other.body() {
        let target = mul_mat_vec(&axis_angle_matrix(normal, -excess), sub3(q, p));
        bodies[i].pos = add3(bodies[i].pos, sub3(target, sub3(q, p)));
    }
}

// Both impulses act on the same line of action. Measuring at the opposite
// endpoint includes rotation of the reference frame as well as translation.
fn constrain(
    end: &ConstraintEndpoint,
    other: &ConstraintEndpoint,
    bodies: &mut [SimulatedAssembly],
    q: [f64; 3],
    axis: [f64; 3],
    speed: f64,
) {
    if speed.abs() < 1e-10 {
        return;
    }
    let inverse = end.response(bodies, q, axis) + other.response(bodies, q, axis);
    if inverse > 0. {
        let impulse = scale3(axis, speed / inverse);
        end.push(bodies, q, impulse);
        other.push(bodies, q, scale3(impulse, -1.));
    }
}

fn cone_speed(
    end: &ConstraintEndpoint,
    other: &ConstraintEndpoint,
    bodies: &mut [SimulatedAssembly],
    limit: f64,
) {
    if limit >= std::f64::consts::PI {
        return;
    }
    let (p, r, v, w, ..) = eval_endpoint(end, bodies);
    let (q, _, u, ..) = eval_endpoint(other, bodies);
    let delta = sub3(q, p);
    let relative = sub3(sub3(u, v), cross3(w, delta));
    let (tangent, speed) = cone_rate(delta, &r, relative, limit);
    if speed > 0. {
        constrain(end, other, bodies, q, tangent, speed);
    }
}

// Use the same outward velocity test during wake detection and projection.
pub(super) fn cone_rate(
    delta: [f64; 3],
    r: &[f64; 9],
    relative: [f64; 3],
    limit: f64,
) -> ([f64; 3], f64) {
    let dir = normalize3(delta);
    let axis = col0(r);
    let cosine = dot3(axis, dir);
    if limit >= std::f64::consts::PI || cosine > limit.cos() + 1e-8 {
        return ([0.; 3], 0.);
    }
    let tangent = if limit < 1e-8 {
        normalize3(sub3(relative, scale3(dir, dot3(relative, dir))))
    } else {
        normalize3(sub3(scale3(dir, cosine), axis))
    };
    (tangent, dot3(relative, tangent))
}

pub(super) fn project(
    mc: &MechanicalConstraintSpec,
    bodies: &mut [SimulatedAssembly],
    length: f64,
    limits: Option<[f64; 2]>,
) {
    if length <= 1e-9 {
        physics_socket::pin(mc, bodies);
        return;
    }
    let (a, b) = (&mc.ep0, &mc.ep1);
    let (p, r, _, _, ma, _) = eval_endpoint(a, bodies);
    let (q, _, _, _, mb, _) = eval_endpoint(b, bodies);
    if ma + mb <= 0. {
        return;
    }
    let delta = sub3(q, p);
    let dist = len3(delta);
    let dir = if dist > 1e-9 {
        scale3(delta, 1. / dist)
    } else {
        col0(&r)
    };
    for (ep, weight) in [(a, ma), (b, -mb)] {
        if let Some(i) = ep.body() {
            let shift = scale3(dir, (dist - length) * weight / (ma + mb));
            bodies[i].pos = add3(bodies[i].pos, shift);
            if shift[1] > 1e-4 {
                bodies[i].grounded = false;
            }
        }
    }
    if let Some([lo, hi]) = limits {
        if b.body().is_none() {
            cone_pose(b, a, bodies, hi);
            cone_pose(a, b, bodies, lo);
        } else {
            cone_pose(a, b, bodies, lo);
            cone_pose(b, a, bodies, hi);
        }
        cone_speed(a, b, bodies, lo);
        cone_speed(b, a, bodies, hi);
    }
    let (p, _, v, ..) = eval_endpoint(a, bodies);
    let (q, _, u, ..) = eval_endpoint(b, bodies);
    let dir = normalize3(sub3(q, p));
    constrain(a, b, bodies, q, dir, dot3(sub3(u, v), dir));
}
