//! Finite cylinders have a local X axis and a circular YZ section.
use super::*;
type V = [f64; 3];

// Intersect the cylinder's side contact line with each coplanar triangle.
// Union the intervals before taking moments: the line may run exactly along
// a shared edge, and a gap between supports must carry no load.
pub(super) fn mesh_side(
    part: &geometry::PosedPrimitive,
    normal: V,
    triangles: impl Iterator<Item = [V; 3]>,
) -> Option<summaries::Face> {
    let axis = normalize3(col0(&part.rotation));
    let axial = dot3(normal, axis);
    let n = normalize3(sub3(normal, scale3(axis, axial)));
    let (half, r) = posed_dimensions(part);
    let origin = sub3(part.position, scale3(n, r));
    let side = cross3(n, axis);
    let mut spans = Vec::new();
    for triangle in triangles {
        let local = triangle.map(|p| sub3(p, origin));
        if local
            .iter()
            .any(|&p| dot3(n, p).abs() > 2e-7 + len3(p) * axial.abs())
        {
            continue;
        }
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        let mut prev = local[2];
        let mut d = dot3(side, prev);
        for p in local {
            let next = dot3(side, p);
            if next.abs() <= 1e-8 {
                let x = dot3(axis, p);
                lo = lo.min(x);
                hi = hi.max(x);
            }
            if d * next < 0. {
                let x = dot3(axis, add3(prev, scale3(sub3(p, prev), d / (d - next))));
                lo = lo.min(x);
                hi = hi.max(x);
            }
            prev = p;
            d = next;
        }
        lo = lo.max(-half);
        hi = hi.min(half);
        if hi > lo {
            spans.push((lo, hi));
        }
    }
    spans.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut end = -half;
    let mut length = 0.;
    let mut moment = 0.;
    for (lo, hi) in spans {
        let start = lo.max(end);
        if hi <= start {
            continue;
        }
        length += hi - start;
        moment += (hi - start) * (hi + start) * 0.5;
        end = hi;
    }
    if length < 1e-8 {
        return None;
    }
    Some(summaries::Face {
        point: add3(origin, scale3(axis, moment / length)),
        normal: n,
        length,
        area: 0.,
    })
}

#[test]
fn mesh_side_counts_shared_edges_once_and_clips_to_caps() {
    let roller = geometry::PosedPrimitive {
        position: [0., 0., 1.],
        size: [10., 2., 2.],
        rotation: IDENTITY_ROT,
        shape: 2,
    };
    // [-7,-3] clips to [-5,-3] and is shared by two triangles.
    // [1,2] is shorter, so the weighted midpoint is (-8+1.5)/3.
    let mut triangles = [
        [[-7., 0., 0.], [-3., 0., 0.], [-5., 2., 0.]],
        [[-3., 0., 0.], [-7., 0., 0.], [-5., -2., 0.]],
        [[1., 0., 0.], [2., 0., 0.], [1., 1., 0.]],
        [[-3., 0., -1.], [1., 0., -1.], [0., 1., -1.]],
    ];
    for _ in 0..2 {
        let face = mesh_side(&roller, [0., 0., 1.], triangles.into_iter()).unwrap();
        assert!((face.length - 3.).abs() < 1e-10);
        assert!(len3(sub3(face.point, [-6.5 / 3., 0., 0.])) < 1e-10);
        triangles.reverse();
    }
}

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

// If a box edge is parallel to the drum, the solids are extrusions.
// In the transverse plane the closest point is on a rectangle, including
// at a corner. Center the impulse along the shared axial interval.
fn extruded(
    a: &geometry::PosedPrimitive,
    b: &geometry::PosedPrimitive,
) -> Option<(summaries::Face, f64)> {
    let axis = normalize3(col0(&a.rotation));
    let rot = orthonormalize(b.rotation);
    let local = mul_mat_vec(&transpose_mat(&rot), axis);
    let k = local.iter().position(|v| v.abs() > 1. - 1e-12)?;
    let (half, r) = posed_dimensions(a);
    let h = scale3(b.size, 0.5);
    let delta = mul_mat_vec(&transpose_mat(&rot), sub3(a.position, b.position));
    let mut nearest = std::array::from_fn(|i| delta[i].clamp(-h[i], h[i]));
    let dx = half + h[k] - delta[k].abs();
    nearest[k] = delta[k];
    let radial = sub3(delta, nearest);
    let len = len3(radial);
    let mut dr = r - len;
    let mut n = if len > 1e-10 {
        scale3(radial, 1. / len)
    } else {
        let mut i = (k + 1) % 3;
        let j = (k + 2) % 3;
        if h[i] - delta[i].abs() > h[j] - delta[j].abs() {
            i = j;
        }
        dr += h[i] - delta[i].abs();
        let mut v = [0.; 3];
        v[i] = delta[i].signum();
        v
    };
    let depth = dx.min(dr);
    let mut area = 0.;
    let mut point;
    if dx < dr {
        area = std::f64::consts::PI * r * r;
        n = [0.; 3];
        n[k] = delta[k].signum();
        point = delta;
        if dx >= -1e-6 && (0..3).any(|i| i != k && delta[i].abs() + r > h[i]) {
            let mut center = delta;
            center[k] = n[k] * h[k];
            let mut corners = [center; 4];
            for (p, (u, v)) in corners
                .iter_mut()
                .zip([(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)])
            {
                let i = (k + 1) % 3;
                let j = (k + 2) % 3;
                p[i] = u * h[i];
                p[j] = v * h[j];
            }
            (point, area) = poly::disc_patch(center, r, n, &corners).unwrap_or((nearest, 0.));
        }
        point[k] = n[k] * (h[k] - dx * 0.5);
    } else {
        point = sub3(delta, scale3(n, r - dr * 0.5));
        point[k] = ((delta[k] - half).max(-h[k]) + (delta[k] + half).min(h[k])) * 0.5;
    }
    Some((
        summaries::Face {
            length: 0.,
            normal: mul_mat_vec(&rot, n),
            point: add3(b.position, mul_mat_vec(&rot, point)),
            area,
        },
        depth,
    ))
}

// For skew axes, the common perpendicular locates a side/side
// contact only when its endpoints lie on both finite center lines.
fn crossed(
    a: &geometry::PosedPrimitive,
    b: &geometry::PosedPrimitive,
) -> Option<(summaries::Face, f64)> {
    let u = normalize3(col0(&a.rotation));
    let v = normalize3(col0(&b.rotation));
    let c = dot3(u, v);
    let denom = 1. - c * c;
    if denom < 1e-10 {
        return None;
    }
    let delta = sub3(b.position, a.position);
    let s = (dot3(u, delta) - c * dot3(v, delta)) / denom;
    let t = c * s - dot3(v, delta);
    let (ha, ra) = posed_dimensions(a);
    let (hb, rb) = posed_dimensions(b);
    if s.abs() > ha || t.abs() > hb {
        return None;
    }
    let p = add3(a.position, scale3(u, s));
    let q = add3(b.position, scale3(v, t));
    let d = len3(sub3(p, q));
    if d < 1e-9 {
        return None;
    }
    let normal = scale3(sub3(p, q), 1. / d);
    let depth = ra + rb - d;
    let point = sub3(p, scale3(normal, ra - depth * 0.5));
    Some((
        summaries::Face {
            length: 0.,
            point,
            normal,
            area: 0.,
        },
        depth,
    ))
}

pub(super) fn mixed_contact(
    a: &SimulatedAssembly,
    b: &SimulatedAssembly,
) -> Option<(summaries::Face, f64)> {
    if a.shape != 2 {
        if b.shape != 2 {
            return None;
        }
        let (mut face, d) = mixed_contact(b, a)?;
        face.normal = scale3(face.normal, -1.);
        return Some((face, d));
    }
    posed_contact(
        &precise::piece(a, 0),
        &precise::piece(b, 0),
        sub3(a.lin_vel, b.lin_vel),
        b.center(),
    )
}

fn posed_dimensions(p: &geometry::PosedPrimitive) -> (f64, f64) {
    (p.size[0] * 0.5, p.size[1].min(p.size[2]) * 0.5)
}

pub(super) fn posed_contact(
    a: &geometry::PosedPrimitive,
    b: &geometry::PosedPrimitive,
    v: V,
    target_center: V,
) -> Option<(summaries::Face, f64)> {
    if b.shape == 2 && len3(cross3(col0(&a.rotation), col0(&b.rotation))) < 1e-7 {
        return parallel_contact(a, a.position, b.position, posed_dimensions(b));
    }
    let analytic = match b.shape {
        1 => extruded(a, b),
        2 => crossed(a, b),
        _ => None,
    };
    if let Some((face, d)) = analytic {
        return (d >= -1e-6).then_some((face, d));
    }
    if b.shape != 2 {
        let dir = normalize3(sub3(target_center, a.position));
        if let Some((_, mut face, depth)) = fixed_face(a, b, dir, 1e-7) {
            face.point = sub3(face.point, scale3(face.normal, depth * 0.5));
            return Some((face, depth));
        }
    }
    // Recover the contact plane for rim contacts by casting from a
    // separated pose. The target stays in its current world frame.
    let mut moving = *a;
    let other = *b;
    // A retreat along velocity alone could cross an obstacle that the
    // drum has already left. Confirm overlap and retreat toward the
    // current separating side, even when the relative velocity reverses.
    if geometry::primitives_overlap(&moving, &other) == Some(false) {
        return None;
    }
    let delta = sub3(b.position, a.position);

    let dir = if dot3(v, delta) > 1e-8 {
        normalize3(v)
    } else if len3(delta) > 1e-8 {
        normalize3(delta)
    } else {
        col0(&a.rotation)
    };
    let retreat = len3(moving.size) + len3(other.size);
    moving.position = sub3(a.position, scale3(dir, retreat));
    let (travel, point, normal) = moving.sweep_direction(&other, dir, retreat).ok()??;
    if normal == [0.; 3] || travel > retreat + 1e-6 {
        return None;
    }
    let depth = (retreat - travel) * -dot3(dir, normal);
    let point = sub3(point, scale3(normal, 0.5 * depth));
    Some((
        summaries::Face {
            length: 0.,
            point,
            normal,
            area: 0.,
        },
        depth,
    ))
}

pub(super) fn mixed_impact(
    a: &SimulatedAssembly,
    b: &SimulatedAssembly,
    limit: f64,
) -> Option<f64> {
    let v = sub3(a.lin_vel, b.lin_vel);
    let speed = len3(v);
    if speed < 1e-9 {
        return None;
    }
    let dir = scale3(v, 1. / speed);
    let face = if a.shape == 2 && b.shape != 2 {
        fixed_face(
            &precise::piece(a, 0),
            &precise::piece(b, 0),
            dir,
            speed * limit,
        )
    } else if b.shape == 2 && a.shape != 2 {
        fixed_face(
            &precise::piece(b, 0),
            &precise::piece(a, 0),
            scale3(dir, -1.),
            speed * limit,
        )
    } else {
        None
    };
    let distance = if let Some((d, _, _)) = face {
        d
    } else {
        precise::piece(a, 0)
            .sweep_direction(&precise::piece(b, 0), dir, speed * limit)
            .ok()??
            .0
    };
    if distance <= 1e-8 {
        let (face, _) = mixed_contact(a, b)?;
        let at = |body: &SimulatedAssembly| {
            add3(
                body.lin_vel,
                cross3(body.ang_vel, sub3(face.point, body.center())),
            )
        };
        if dot3(sub3(at(a), at(b)), face.normal) >= -1e-7 {
            return None;
        }
    }
    Some(distance / speed)
}

// Parallel drums overlap only while both their axial intervals and
// projected discs overlap. Intersect these time windows before resolving.
pub(super) fn impact(a: &SimulatedAssembly, b: &SimulatedAssembly, limit: f64) -> Option<f64> {
    let axis = normalize3(col0(&a.rot));
    let delta = sub3(a.pos, b.pos);
    let v = sub3(a.lin_vel, b.lin_vel);
    parallel_time(axis, dimensions(a), dimensions(b), delta, v, limit)
}

fn parallel_time(
    axis: V,
    (ha, ra): (f64, f64),
    (hb, rb): (f64, f64),
    delta: V,
    v: V,
    limit: f64,
) -> Option<f64> {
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
    parallel_contact(&precise::piece(a, 0), a.pos, b.pos, dimensions(b))
}

pub(super) fn fixed_parallel(
    a: &geometry::PosedPrimitive,
    b: &geometry::PosedPrimitive,
    dir: V,
    limit: f64,
) -> Option<(f64, summaries::Face, f64)> {
    let axis = normalize3(col0(&a.rotation));
    let size = (b.size[0] * 0.5, b.size[1].min(b.size[2]) * 0.5);
    let d = parallel_time(
        axis,
        (a.size[0] * 0.5, a.size[1].min(a.size[2]) * 0.5),
        size,
        sub3(a.position, b.position),
        dir,
        limit,
    )
    .unwrap_or(0.);
    // A sweep beginning inside has no entry time. Resolve its current
    // penetration only if the body is moving deeper into the obstacle.
    let (mut face, depth) =
        parallel_contact(a, add3(a.position, scale3(dir, d)), b.position, size)?;
    if dot3(dir, face.normal) >= -1e-7 {
        return None;
    }
    let depth = depth.max(0.);
    face.point = add3(face.point, scale3(face.normal, depth * 0.5));
    Some((d, face, depth))
}

// Fraction along the line of centers, and area of the common lens.
// The segments' first moments about their own centers cancel because
// the shared chord gives them identical heights perpendicular to that line.
fn lens(ra: f64, rb: f64, d: f64) -> (f64, f64) {
    use std::f64::consts::PI;
    if d <= rb - ra {
        return (0., PI * ra * ra);
    }
    if d <= ra - rb {
        return (1., PI * rb * rb);
    }
    if d >= ra + rb {
        return (ra / (ra + rb), 0.);
    }
    let x = 0.5 * (d + (ra - rb) * (ra + rb) / d);
    let y = d - x;
    let h = ((ra - x) * (ra + x)).max(0.).sqrt();
    let segment = |r: f64, t: f64| {
        let angle = h.atan2(t);
        if angle < 1e-3 {
            r * r * angle.powi(3) * (2. / 3. - 2. * angle * angle / 15.)
        } else {
            r * r * angle - t * h
        }
    };
    let left = segment(ra, x);
    let right = segment(rb, y);
    let area = left + right;
    if area <= 0. {
        return (ra / (ra + rb), 0.);
    }
    (right / area, area)
}

#[test]
fn cap_lens_is_symmetric_and_stable_near_tangency() {
    use std::f64::consts::PI;
    assert_eq!(lens(1., 2., 0.5), (0., PI));
    assert_eq!(lens(2., 1., 0.5), (1., PI));
    assert_eq!(lens(1., 2., 3.).1, 0.);
    for d in [1.00000001, 1.6, 2., 2.99999999] {
        let (f, area) = lens(1., 2., d);
        let (g, other) = lens(2., 1., d);
        assert!(area > 0. && (area - other).abs() < 1e-10);
        assert!((f + g - 1.).abs() < 1e-7);
        assert!(f * d >= d - 2. - 1e-7 && f * d <= 1. + 1e-7);
    }
}

fn parallel_contact(
    a: &geometry::PosedPrimitive,
    pos: V,
    target: V,
    (hb, rb): (f64, f64),
) -> Option<(summaries::Face, f64)> {
    let axis = normalize3(col0(&a.rotation));
    let (ha, ra) = (a.size[0] * 0.5, a.size[1].min(a.size[2]) * 0.5);
    let delta = sub3(pos, target);
    let x = dot3(delta, axis);
    let radial = sub3(delta, scale3(axis, x));
    let len = len3(radial);
    let dx = ha + hb - x.abs();
    let dr = ra + rb - len;
    if dx.min(dr) < -1e-7 {
        return None;
    }
    let (normal, point, depth, area) = if dx < dr {
        let n = scale3(axis, x.signum());
        let base = sub3(pos, scale3(n, ha - dx * 0.5));
        let (fraction, area) = lens(ra, rb, len);
        (n, sub3(base, scale3(radial, fraction)), dx, area)
    } else {
        let n = if len > 1e-10 {
            scale3(radial, 1. / len)
        } else {
            col1(&a.rotation)
        };
        let offset = ((-ha).max(-x - hb) + ha.min(-x + hb)) * 0.5;
        let p = add3(sub3(pos, scale3(n, ra - dr * 0.5)), scale3(axis, offset));
        (n, p, dr, 0.)
    };
    Some((
        summaries::Face {
            length: 0.,
            normal,
            point,
            area,
        },
        depth,
    ))
}

// On a broad flat face, use the center of the supporting line or disc,
// not an arbitrary extreme vertex from a convex distance query.
pub(super) fn fixed_face(
    body: &geometry::PosedPrimitive,
    other: &geometry::PosedPrimitive,
    dir: V,
    limit: f64,
) -> Option<(f64, summaries::Face, f64)> {
    let (half, r) = (body.size[0] * 0.5, body.size[1].min(body.size[2]) * 0.5);
    let axis = normalize3(col0(&body.rotation));
    if matches!(other.shape, 3 | 4) {
        return poly::drum_face(body.position, axis, half, r, other, dir, limit);
    }
    let rot = &other.rotation;
    let axes = [col0(rot), col1(rot), [rot[2], rot[5], rot[8]]];
    'side: for (k, &side) in axes.iter().enumerate() {
        let x = dot3(sub3(body.position, other.position), side);
        let n = scale3(side, x.signum());
        let closing = -dot3(dir, n);
        if closing <= 1e-8 {
            continue;
        }
        let (support, line, cap) = face_support(axis, half, r, n);
        let gap = x.abs() - other.size[k] * 0.5 - dot3(n, support);
        let d = gap.max(0.) / closing;
        if gap < -0.35 || d > limit + 1e-7 {
            continue;
        }
        let depth = (-gap).max(0.);
        let point = add3(
            sub3(add3(body.position, scale3(dir, d)), support),
            scale3(n, depth),
        );
        let local = mul_mat_vec(&transpose_mat(rot), sub3(point, other.position));
        let mut partial = false;
        for j in 0..3 {
            if j == k {
                continue;
            }
            let span = if cap {
                r
            } else {
                line * dot3(axis, axes[j]).abs()
            };
            let excess = local[j].abs() - other.size[j] * 0.5;
            if excess > span + 1e-8 {
                continue 'side;
            }
            partial |= excess + span > 1e-8;
        }
        if partial {
            return poly::drum_face(body.position, axis, half, r, other, dir, limit);
        }
        return Some((
            d,
            summaries::Face {
                length: 2. * line,
                normal: n,
                point,
                area: if cap {
                    std::f64::consts::PI * r * r
                } else {
                    0.
                },
            },
            depth,
        ));
    }
    None
}

pub(super) fn face_support(axis: V, half: f64, r: f64, n: V) -> (V, f64, bool) {
    let axial = dot3(n, axis);
    let radial = sub3(n, scale3(axis, axial));
    // CFrames round-trip through f32. A nearly parallel cap should not
    // acquire a full-radius lever arm from that rounding error.
    const ALIGNMENT_EPS: f64 = 2e-6;
    let line = axial.abs() <= ALIGNMENT_EPS;
    let mut support = if line {
        [0.; 3]
    } else {
        scale3(axis, half * axial.signum())
    };
    let length = len3(radial);
    if length > ALIGNMENT_EPS {
        support = add3(support, scale3(radial, r / length));
    }
    (
        support,
        if line { half } else { 0. },
        length <= ALIGNMENT_EPS,
    )
}
