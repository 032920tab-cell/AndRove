//! Finite cylinders have a local X axis and a circular YZ section.
use super::*;
type V = [f64; 3];

pub(super) fn distance(delta: V, rot: &[f64; 9], half: V) -> (V, f64) {
    let axis = normalize3(col0(rot));
    let x = dot3(axis, delta);
    let radial = sub3(delta, scale3(axis, x));
    let len = len3(radial);
    let side = if len > 1e-10 {
        scale3(radial, 1. / len)
    } else {
        normalize3(col1(rot))
    };
    let cap = scale3(axis, x.signum());
    let dx = x.abs() - half[0];
    let dr = len - half[1].min(half[2]);
    if dx > 0. && dr > 0. {
        let gap = dx.hypot(dr);
        (
            scale3(add3(scale3(cap, dx), scale3(side, dr)), 1. / gap),
            gap,
        )
    } else if dx > dr {
        (cap, dx)
    } else {
        (side, dr)
    }
}

pub(super) fn parallel(a: &SimulatedAssembly, b: &SimulatedAssembly) -> bool {
    a.shape == 2 && b.shape == 2 && len3(cross3(col0(&a.rot), col0(&b.rot))) < 1e-7
}

fn dimensions(a: &SimulatedAssembly) -> (f64, f64) {
    let [x, y, z] = a.collision_half();
    (x, y.min(z))
}

// Parallel drums overlap only while both their axial intervals and
// projected discs overlap. Intersect these time windows before resolving.
pub(super) fn impact(a: &SimulatedAssembly, b: &SimulatedAssembly, limit: f64) -> Option<f64> {
    let axis = normalize3(col0(&a.rot));
    let (ha, ra) = dimensions(a);
    let (hb, rb) = dimensions(b);
    let delta = sub3(a.pos, b.pos);
    let v = sub3(a.lin_vel, b.lin_vel);
    let x = dot3(delta, axis);
    let speed = dot3(v, axis);
    let mut enter = f64::NEG_INFINITY;
    let mut exit = limit;
    if speed.abs() < 1e-10 {
        if x.abs() >= ha + hb {
            return None;
        }
    } else {
        let first = (-ha - hb - x) / speed;
        let last = (ha + hb - x) / speed;
        enter = first.min(last);
        exit = exit.min(first.max(last));
    }
    let d = sub3(delta, scale3(axis, x));
    let w = sub3(v, scale3(axis, speed));
    let ww = dot3(w, w);
    let gap = dot3(d, d) - (ra + rb).powi(2);
    if ww < 1e-18 {
        if gap >= 0. {
            return None;
        }
    } else {
        let close = -dot3(d, w);
        let disc = close * close - ww * gap;
        if disc <= 0. {
            return None;
        }
        enter = enter.max((close - disc.sqrt()) / ww);
        exit = exit.min((close + disc.sqrt()) / ww);
    }
    (enter >= -1e-10 && enter <= exit && exit > 0.).then_some(enter.max(0.))
}

pub(super) fn contact(
    a: &SimulatedAssembly,
    b: &SimulatedAssembly,
) -> Option<(summaries::Face, f64)> {
    let axis = normalize3(col0(&a.rot));
    let (ha, ra) = dimensions(a);
    let (hb, rb) = dimensions(b);
    let delta = sub3(a.pos, b.pos);
    let x = dot3(delta, axis);
    let radial = sub3(delta, scale3(axis, x));
    let len = len3(radial);
    let dx = ha + hb - x.abs();
    let dr = ra + rb - len;
    if dx.min(dr) < -1e-7 {
        return None;
    }
    let (normal, point, depth) = if dx < dr {
        let n = scale3(axis, x.signum());
        let base = sub3(a.pos, scale3(n, ha - dx * 0.5));
        let fraction = if len < 1e-10 {
            0.
        } else {
            ((len - rb).max(-ra) + (len + rb).min(ra)) / (2. * len)
        };
        (n, sub3(base, scale3(radial, fraction)), dx)
    } else {
        let n = if len > 1e-10 {
            scale3(radial, 1. / len)
        } else {
            col1(&a.rot)
        };
        let offset = ((-ha).max(-x - hb) + ha.min(-x + hb)) * 0.5;
        let p = add3(sub3(a.pos, scale3(n, ra - dr * 0.5)), scale3(axis, offset));
        (n, p, dr)
    };
    Some((
        summaries::Face {
            normal,
            point,
            area: 0.,
        },
        depth,
    ))
}

// On a broad flat face, use the center of the supporting line or disc,
// not an arbitrary extreme vertex from a convex distance query.
pub(super) fn fixed_face(
    body: &SimulatedAssembly,
    other: &geometry::PosedPrimitive,
    dir: V,
    limit: f64,
) -> Option<(f64, summaries::Face, f64)> {
    let (half, r) = dimensions(body);
    let axis = normalize3(col0(&body.rot));
    let rot = &other.rotation;
    let axes = [col0(rot), col1(rot), [rot[2], rot[5], rot[8]]];
    for (k, &side) in axes.iter().enumerate() {
        let x = dot3(sub3(body.pos, other.position), side);
        let n = scale3(side, x.signum());
        let closing = -dot3(dir, n);
        if closing <= 1e-8 {
            continue;
        }
        let axial = dot3(n, axis);
        let radial = sub3(n, scale3(axis, axial));
        let mut support = if axial.abs() > 1e-7 {
            scale3(axis, half * axial.signum())
        } else {
            [0.; 3]
        };
        let length = len3(radial);
        if length > 1e-7 {
            support = add3(support, scale3(radial, r / length));
        }
        let gap = x.abs() - other.size[k] * 0.5 - dot3(n, support);
        let d = gap.max(0.) / closing;
        if gap < -0.35 || d > limit + 1e-7 {
            continue;
        }
        let depth = (-gap).max(0.);
        let point = add3(
            sub3(add3(body.pos, scale3(dir, d)), support),
            scale3(n, depth),
        );
        let local = mul_mat_vec(&transpose_mat(rot), sub3(point, other.position));
        if (0..3).all(|j| j == k || local[j].abs() <= other.size[j] * 0.5 + 1e-8) {
            return Some((
                d,
                summaries::Face {
                    normal: n,
                    point,
                    area: 0.,
                },
                depth,
            ));
        }
    }
    None
}
