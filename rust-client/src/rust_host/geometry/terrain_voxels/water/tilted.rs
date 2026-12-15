//! Integrate circular sections normal to a tilted cylinder's axis.
use super::*;
use crate::rust_host::frame_phases::local_physics::disc_patch;
type V = [f64; 3];

fn section(body: box_cut::Bounds, lo: V, hi: V, t: f64) -> Option<(V, f64, f64)> {
    let [axis, u, v] = body.axes;
    let r = body.half[1];
    let center = scale3(axis, t);
    let mut poly = [[0.; 3]; 10];
    for (i, (x, y)) in [(-r, -r), (r, -r), (r, r), (-r, r)].into_iter().enumerate() {
        poly[i] = add3(center, add3(scale3(u, x), scale3(v, y)));
    }
    let mut n = 4;
    // Clip the enclosing square first. Clip Y last, measuring both water
    // boundary chords before any truncation by the other Y plane.
    let mut slope = 0.;
    for i in [0, 2, 1] {
        for (limit, side) in [(lo[i], -1.), (hi[i], 1.)] {
            let old = poly;
            let mut a = old[n - 1];
            let mut d = (a[i] - limit) * side;
            let count = n;
            n = 0;
            let mut start = None;
            for &b in &old[..count] {
                let next = (b[i] - limit) * side;
                if (d > 0.) != (next > 0.) {
                    let point = add3(a, scale3(sub3(b, a), d / (d - next)));
                    poly[n] = point;
                    n += 1;
                    if i == 1 {
                        if let Some(first) = start {
                            let edge = sub3(point, first);
                            let len = length3(edge);
                            let radial = (1. - axis[1] * axis[1]).max(0.).sqrt();
                            if len > 1e-12 && radial > 1e-9 {
                                let offset = sub3(center, first);
                                let mid = dot3(offset, edge) / len;
                                let width =
                                    (r * r - dot3(offset, offset) + mid * mid).max(0.).sqrt();
                                slope += side
                                    * ((mid + width).min(len) - (mid - width).max(0.)).max(0.)
                                    / radial;
                            }
                        } else {
                            start = Some(point);
                        }
                    }
                }
                if next <= 0. {
                    poly[n] = b;
                    n += 1;
                }
                a = b;
                d = next;
            }
            if n < 3 {
                return None;
            }
        }
    }
    let (centroid, area) = disc_patch(center, r, axis, &poly[..n])?;
    Some((centroid, area, slope))
}

pub(super) fn add(cut: &mut CylinderCut, body: box_cut::Bounds, a: V, b: V, sign: f64) {
    let axis = body.axes[0];
    let [h, r, _] = body.half;
    let lo = sub3(a, body.center);
    let hi = sub3(b, body.center);
    let mut start = -h;
    let mut end = h;
    // Six plane tangencies, eight corners, two roots per edge, one end.
    let mut cuts = [0.; 39];
    let mut n = 0;
    // Split at disk tangencies and projected cell corners. This keeps
    // narrow wet intervals from disappearing between integration nodes.
    for i in 0..3 {
        let span = r * (1. - axis[i] * axis[i]).max(0.).sqrt();
        if axis[i].abs() < 1e-12 {
            if hi[i] <= -span || lo[i] >= span {
                return;
            }
            continue;
        }
        let x = (lo[i] - span) / axis[i];
        let y = (hi[i] + span) / axis[i];
        start = start.max(x.min(y));
        end = end.min(x.max(y));
        for t in [(lo[i] + span) / axis[i], (hi[i] - span) / axis[i]] {
            cuts[n] = t;
            n += 1;
        }
    }
    if end <= start {
        return;
    }
    for k in 0..8 {
        let point = std::array::from_fn(|i| if k & (1 << i) == 0 { lo[i] } else { hi[i] });
        cuts[n] = dot3(axis, point);
        n += 1;
        // A grazing cell edge can enter and leave the curved side without
        // any vertex entering the cylinder. Solve its radial quadratic.
        for i in 0..3 {
            if k & (1 << i) != 0 {
                continue;
            }
            let along = dot3(axis, point);
            let qa = 1. - axis[i] * axis[i];
            if qa < 1e-12 {
                continue;
            }
            let qb = point[i] - axis[i] * along;
            let qc = dot3(point, point) - along * along - r * r;
            let disc = qb * qb - qa * qc;
            if disc <= 0. {
                continue;
            }
            for d in [(-qb - disc.sqrt()) / qa, (-qb + disc.sqrt()) / qa] {
                if d > 0. && d < hi[i] - lo[i] {
                    cuts[n] = along + d * axis[i];
                    n += 1;
                }
            }
        }
    }
    cuts[n] = end;
    cuts[..=n].sort_unstable_by(f64::total_cmp);
    let scale = sign / (2. * h * std::f64::consts::PI * r * r);
    for &stop in &cuts[..=n] {
        if stop <= start {
            continue;
        }
        if stop > end {
            break;
        }
        let half = (stop - start) * 0.5;
        let mid = start + half;
        for (node, w) in [
            (0.238619186083197, 0.467913934572691),
            (0.661209386466265, 0.360761573048139),
            (0.932469514203152, 0.171324492379170),
        ] {
            let weight = w * half * scale;
            for t in [mid - half * node, mid + half * node] {
                if let Some((p, area, slope)) = section(body, lo, hi, t) {
                    cut.fraction += weight * area;
                    cut.moment = add3(cut.moment, scale3(p, weight * area));
                    cut.slope += weight * slope;
                }
            }
        }
        start = stop;
    }
}

#[test]
fn partition_of_inclined_cylinder_preserves_volume_and_center() {
    for i in 1..17 {
        let (s, c) = (i as f64 * 0.21).sin_cos();
        let (u, v) = (i as f64 * 0.38).sin_cos();
        let body = box_cut::Bounds {
            axes: [[c * v, s * v, -u], [-s, c, 0.], [u * c, u * s, v]],
            center: [0.23, -0.13, 0.31],
            half: [1.65, 0.83, 0.83],
            shape: 2,
        };
        let mut cut = CylinderCut::default();
        for k in 0..8 {
            let a = std::array::from_fn(|i| if k & (1 << i) == 0 { -3. } else { 0. });
            add(&mut cut, body, a, a.map(|x| x + 3.), 1.);
        }
        assert!((cut.fraction - 1.).abs() < 1e-4, "{i}: {}", cut.fraction);
        assert!(length3(cut.moment) < 1e-4, "{i}: {:?}", cut.moment);
        assert!(cut.slope.abs() < 0.005, "{i}: {}", cut.slope);
    }
}
