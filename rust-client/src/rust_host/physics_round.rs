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
        let p = mul_mat_vec(&transpose_mat(&b.rot), delta);
        let h = b.collision_half();
        let nearest = std::array::from_fn(|k| p[k].clamp(-h[k], h[k]));
        let offset = sub3(p, nearest);
        let distance = len3(offset);
        if distance > 1e-10 {
            (
                mul_mat_vec(&b.rot, scale3(offset, 1. / distance)),
                r - distance,
            )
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
            (mul_mat_vec(&b.rot, n), r + gap(axis))
        }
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
