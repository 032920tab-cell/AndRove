//! Oriented box contacts. Test face and edge axes, then clip the opposing
//! face to the reference rectangle to find the center of pressure.
use super::*;
type V = [f64; 3];

struct BoxPose {
    center: V,
    axes: [V; 3],
    half: V,
}

impl BoxPose {
    fn new(b: &SimulatedAssembly) -> Self {
        let r = &b.rot;
        Self {
            center: b.pos,
            axes: [col0(r), col1(r), [r[2], r[5], r[8]]].map(normalize3),
            half: b.collision_half(),
        }
    }
    fn radius(&self, n: V) -> f64 {
        (0..3)
            .map(|k| self.half[k] * dot3(self.axes[k], n).abs())
            .sum()
    }
    fn edge(&self, k: usize, n: V) -> V {
        let mut p = self.center;
        for i in 0..3 {
            if i != k {
                p = add3(
                    p,
                    scale3(self.axes[i], self.half[i].copysign(dot3(self.axes[i], n))),
                );
            }
        }
        p
    }
}

// A clipped quadrilateral gains at most one vertex per plane.
fn clip(poly: &mut [V; 10], count: usize, normal: V, limit: f64) -> usize {
    if count == 0 {
        return 0;
    }
    let old = *poly;
    let mut prev = old[count - 1];
    let mut d = dot3(prev, normal) - limit;
    let mut len = 0;
    for &p in &old[..count] {
        let next = dot3(p, normal) - limit;
        if (d > 0.) != (next > 0.) {
            poly[len] = add3(prev, scale3(sub3(p, prev), d / (d - next)));
            len += 1;
        }
        if next <= 0. {
            poly[len] = p;
            len += 1;
        }
        prev = p;
        d = next;
    }
    len
}

fn patch(reference: &BoxPose, k: usize, incident: &BoxPose, outward: V, depth: f64) -> (V, f64) {
    let origin = add3(reference.center, scale3(outward, reference.half[k]));
    let facing = |i: usize| dot3(incident.axes[i], outward).abs();
    let mut j = 0;
    for i in 1..3 {
        if facing(i) > facing(j) {
            j = i;
        }
    }
    let axis = incident.axes[j];
    let center = sub3(
        sub3(incident.center, origin),
        scale3(axis, incident.half[j].copysign(dot3(axis, outward))),
    );
    let side = |i: usize| scale3(incident.axes[i], incident.half[i]);
    let u = side((j + 1) % 3);
    let v = side((j + 2) % 3);
    let mut poly = [[0.; 3]; 10];
    poly[..4].copy_from_slice(&[
        add3(add3(center, u), v),
        add3(sub3(center, u), v),
        sub3(sub3(center, u), v),
        sub3(add3(center, u), v),
    ]);
    let mut count = 4;
    for i in 0..3 {
        if i == k {
            continue;
        }
        for sign in [-1., 1.] {
            count = clip(
                &mut poly,
                count,
                scale3(reference.axes[i], sign),
                reference.half[i],
            );
        }
    }
    count = clip(&mut poly, count, outward, 1e-8);
    let mut area = 0.;
    let mut sum = [0.; 3];
    for i in 2..count {
        let (a, b, c) = (poly[0], poly[i - 1], poly[i]);
        let weight = 0.5 * dot3(outward, cross3(sub3(b, a), sub3(c, a))).abs();
        sum = add3(sum, scale3(add3(a, add3(b, c)), weight / 3.));
        area += weight;
    }
    let p = if area > 1e-12 {
        scale3(sum, 1. / area)
    } else {
        poly[0]
    };
    let mid = sub3(p, scale3(outward, dot3(p, outward) + depth * 0.5));
    (add3(origin, mid), area)
}

fn edges(a: &BoxPose, b: &BoxPose, i: usize, j: usize, n: V) -> V {
    let p = a.edge(i, scale3(n, -1.));
    let q = b.edge(j, n);
    let (u, v) = (a.axes[i], b.axes[j]);
    let delta = sub3(q, p);
    let c = dot3(u, v);
    let x = dot3(delta, u);
    let y = dot3(delta, v);
    let s = ((x - c * y) / (1. - c * c)).clamp(-a.half[i], a.half[i]);
    let t = (c * s - y).clamp(-b.half[j], b.half[j]);
    let s = (x + c * t).clamp(-a.half[i], a.half[i]);
    scale3(add3(add3(p, scale3(u, s)), add3(q, scale3(v, t))), 0.5)
}

pub(super) fn contact(
    left: &SimulatedAssembly,
    right: &SimulatedAssembly,
) -> Option<(summaries::Face, f64)> {
    if left.rot == IDENTITY_ROT && right.rot == IDENTITY_ROT {
        let a = left.contact_bounds();
        let b = right.contact_bounds();
        let delta = sub3(left.pos, right.pos);
        let extent = add3(left.step_extents, right.step_extents);
        let penetration = |k: usize| extent[k] - delta[k].abs();
        let mut axis = 0;
        for k in 1..3 {
            if penetration(k) < penetration(axis) {
                axis = k;
            }
        }
        let depth = penetration(axis);
        if depth <= 0. {
            return None;
        }
        let sign = delta[axis].signum();
        let mut face = summaries::Face::between(a, b, axis, sign);
        face.point[axis] -= sign * depth * 0.5;
        return Some((face, depth));
    }
    let a = BoxPose::new(left);
    let b = BoxPose::new(right);
    let delta = sub3(a.center, b.center);
    let mut depth = f64::INFINITY;
    let mut n = [0.; 3];
    let mut feature = 0;
    for k in 0..15 {
        let axis = match k {
            0..=2 => a.axes[k],
            3..=5 => b.axes[k - 3],
            _ => {
                let v = cross3(a.axes[(k - 6) / 3], b.axes[k % 3]);
                let len = len3(v);
                if len < 1e-7 {
                    continue;
                }
                scale3(v, 1. / len)
            }
        };
        let distance = dot3(axis, delta);
        let overlap = a.radius(axis) + b.radius(axis) - distance.abs();
        if overlap <= 0. {
            return None;
        }
        // Prefer faces when a nearly parallel edge axis gives the same depth.
        if overlap + 1e-8 < depth {
            depth = overlap;
            feature = k;
            n = scale3(axis, distance.signum());
        }
    }
    let (point, area) = match feature {
        0..=2 => patch(&a, feature, &b, scale3(n, -1.), depth),
        3..=5 => patch(&b, feature - 3, &a, n, depth),
        _ => (edges(&a, &b, (feature - 6) / 3, feature % 3, n), 0.),
    };
    Some((
        summaries::Face {
            point,
            normal: n,
            area,
        },
        depth,
    ))
}
