//! Intersect a rotated part with a liquid cell. Clip each face against
//! the other box, then integrate the closed boundary about the part origin.
use super::*;
type V = [f64; 3];
const WORLD: [V; 3] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

#[derive(Clone, Copy)]
pub(super) struct Bounds {
    pub axes: [V; 3],
    pub half: V,
    pub center: V,
}

impl Bounds {
    fn cell(a: V, b: V) -> Self {
        Self {
            axes: WORLD,
            center: scale3(add3(a, b), 0.5),
            half: scale3(sub3(b, a), 0.5),
        }
    }

    pub(super) fn touches(self, a: V, b: V) -> bool {
        let cell = Self::cell(a, b);
        boxes_overlap_with_axes(
            self.center,
            self.axes,
            self.half,
            cell.center,
            WORLD,
            cell.half,
        )
    }
}

#[derive(Default)]
pub(super) struct Cut {
    volume: f64,
    moment: V,
    slope: f64,
}

impl Cut {
    pub(super) fn add(&mut self, mut body: Bounds, a: V, b: V, sign: f64) {
        let mut cell = Bounds::cell(a, b);
        cell.center = sub3(cell.center, body.center);
        body.center = [0.; 3];
        if !boxes_overlap_with_axes(
            body.center,
            body.axes,
            body.half,
            cell.center,
            WORLD,
            cell.half,
        ) {
            return;
        }
        for axis in 0..3 {
            for side in [-1., 1.] {
                self.face(body, cell, axis, side, sign, false);
                self.face(cell, body, axis, side, sign, true);
            }
        }
    }

    fn face(&mut self, src: Bounds, dst: Bounds, axis: usize, side: f64, sign: f64, water: bool) {
        let normal = scale3(src.axes[axis], side);
        let center = add3(src.center, scale3(normal, src.half[axis]));
        let span = |i: usize| scale3(src.axes[i], src.half[i]);
        let u = span((axis + 1) % 3);
        let v = span((axis + 2) % 3);
        let mut poly = [[0.; 3]; 10];
        poly[..4].copy_from_slice(&[
            sub3(sub3(center, u), v),
            add3(sub3(center, v), u),
            add3(add3(center, u), v),
            add3(sub3(center, u), v),
        ]);
        let mut n = 4;
        for i in 0..3 {
            for s in [-1., 1.] {
                let dir = scale3(dst.axes[i], s);
                let limit = dot3(dir, dst.center) + dst.half[i];
                // Only count coincident outward faces once.
                if water
                    && dot3(normal, dir) > 1. - 1e-12
                    && (dot3(dir, center) - limit).abs() < 1e-10
                {
                    return;
                }
                let old = poly;
                let mut prev = old[n - 1];
                let mut d = dot3(dir, prev) - limit;
                let count = n;
                n = 0;
                for &p in &old[..count] {
                    let next = dot3(dir, p) - limit;
                    if (d > 0.) != (next > 0.) {
                        poly[n] = add3(prev, scale3(sub3(p, prev), d / (d - next)));
                        n += 1;
                    }
                    if next <= 0. {
                        poly[n] = p;
                        n += 1;
                    }
                    prev = p;
                    d = next;
                }
                if n < 3 {
                    return;
                }
            }
        }
        let h = dot3(normal, center);
        for pair in poly[1..n].windows(2) {
            let a = sub3(pair[0], poly[0]);
            let b = sub3(pair[1], poly[0]);
            let cross = [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ];
            let area = sign * dot3(cross, normal).abs() * 0.5;
            let dv = area * h / 3.;
            self.volume += dv;
            let sum = add3(poly[0], add3(pair[0], pair[1]));
            self.moment = add3(self.moment, scale3(sum, dv * 0.25));
            if water {
                self.slope += area * normal[1];
            }
        }
    }

    pub(super) fn finish(self, body: Bounds) -> Immersion {
        let total = 8. * body.half.into_iter().product::<f64>();
        if self.volume <= total * 1e-12 {
            return Immersion::default();
        }
        Immersion {
            fraction: (self.volume / total).min(1.),
            center: add3(body.center, scale3(self.moment, self.volume.recip())),
            gradient: self.slope.max(0.) / total,
            touches: true,
            submerged: false,
            shape_clipped: true,
        }
    }
}

#[test]
fn voxel_partition_conserves_tilted_volume_and_moments() {
    for i in 0..32 {
        let (s, c) = (i as f64 * 0.37).sin_cos();
        let (u, v) = (i as f64 * 0.13).sin_cos();
        let body = Bounds {
            axes: [[c, s, 0.], [-s * v, c * v, u], [s * u, -c * u, v]],
            center: [0.27, -0.32, 0.15],
            half: [1.1, 0.85, 0.62],
        };
        let mut total = Cut::default();
        for k in 0..8 {
            let low = std::array::from_fn(|i| if k & (1 << i) == 0 { -3. } else { 0. });
            let high = low.map(|x| x + 3.);
            let mut cell = Cut::default();
            cell.add(body, low, high, 1.);
            assert!(cell.volume >= -1e-10);
            total.add(body, low, high, 1.);
        }
        assert!((total.volume - 8. * 1.1 * 0.85 * 0.62).abs() < 1e-9);
        assert!(total.moment.iter().all(|v| v.abs() < 1e-9));
        assert!(total.slope.abs() < 1e-9);
    }
}
