//! Intersect a rotated part with a liquid cell. Clip each face against
//! the opposing solid, then integrate the closed boundary about the part origin.
use super::*;
type V = [f64; 3];
const WORLD: [V; 3] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

#[derive(Clone, Copy)]
pub(super) struct Bounds {
    pub shape: u8,
    pub axes: [V; 3],
    pub half: V,
    pub center: V,
}

impl Bounds {
    // Faces index corners by positive X/Y/Z bits. A repeated last
    // index denotes a triangle. Normals point away from the solid.
    fn faces(self) -> &'static [[usize; 4]] {
        match self.shape {
            3 => &[
                [0, 1, 5, 4],
                [4, 5, 7, 6],
                [0, 4, 6, 6],
                [1, 7, 5, 5],
                [0, 6, 7, 1],
            ],
            4 => &[
                [0, 1, 5, 4],
                [0, 3, 1, 1],
                [1, 3, 5, 5],
                [5, 3, 4, 4],
                [4, 3, 0, 0],
            ],
            _ => &[
                [0, 1, 5, 4],
                [2, 6, 7, 3],
                [0, 2, 3, 1],
                [4, 5, 7, 6],
                [0, 4, 6, 2],
                [1, 3, 7, 5],
            ],
        }
    }

    fn corners(self) -> [V; 8] {
        std::array::from_fn(|i| {
            let mut p = self.center;
            for j in 0..3 {
                let h = if i & (1 << j) == 0 {
                    -self.half[j]
                } else {
                    self.half[j]
                };
                p = add3(p, scale3(self.axes[j], h));
            }
            p
        })
    }

    fn planes(self, points: &[V; 8]) -> [(V, f64); 6] {
        let mut planes = [([0.; 3], 0.); 6];
        for (slot, &[i, j, k, _]) in planes.iter_mut().zip(self.faces()) {
            let a = sub3(points[j], points[i]);
            let b = sub3(points[k], points[i]);
            let n = [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ];
            let normal = scale3(n, 1. / length3(n));
            *slot = (normal, dot3(normal, points[i]));
        }
        planes
    }

    fn cell(a: V, b: V) -> Self {
        Self {
            shape: 1,
            axes: WORLD,
            center: scale3(add3(a, b), 0.5),
            half: scale3(sub3(b, a), 0.5),
        }
    }

    pub(super) fn touches(self, a: V, b: V) -> bool {
        let cell = Self::cell(a, b);
        if self.shape != 1 {
            let primitive = |body: Self| PosedPrimitive {
                position: body.center,
                size: scale3(body.half, 2.),
                rotation: std::array::from_fn(|i| body.axes[i % 3][i / 3]),
                shape: body.shape as i64,
            };
            if let Some(hit) = primitives_overlap(&primitive(self), &primitive(cell)) {
                return hit;
            }
        }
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
        let points = body.corners();
        let planes = body.planes(&points);
        let water_points = cell.corners();
        let water_planes = cell.planes(&water_points);
        for (src, vertices, normals, limits, water) in [
            (body, &points, &planes, &water_planes[..], false),
            (
                cell,
                &water_points,
                &water_planes,
                &planes[..body.faces().len()],
                true,
            ),
        ] {
            for (&face, &(normal, _)) in src.faces().iter().zip(normals) {
                let mut poly = [[0.; 3]; 10];
                let n = if face[2] == face[3] { 3 } else { 4 };
                for i in 0..n {
                    poly[i] = vertices[face[i]];
                }
                self.face(poly, n, normal, limits, sign, water);
            }
        }
    }

    fn face(
        &mut self,
        mut poly: [V; 10],
        mut n: usize,
        normal: V,
        limits: &[(V, f64)],
        sign: f64,
        water: bool,
    ) {
        let center = poly[0];
        for &(dir, limit) in limits {
            // Only count coincident outward faces once.
            if water && dot3(normal, dir) > 1. - 1e-12 && (dot3(dir, center) - limit).abs() < 1e-10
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
        let factor = match body.shape {
            3 => 4.,
            4 => 8. / 3.,
            _ => 8.,
        };
        let total = factor * body.half.into_iter().product::<f64>();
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
    for (shape, factor, offset) in [
        (1, 8., [0.; 3]),
        (3, 4., [0., -0.85 / 3., 0.62 / 3.]),
        (4, 8. / 3., [1.1 / 4., -0.85 / 2., -0.62 / 4.]),
    ] {
        for i in 0..32 {
            let (s, c) = (i as f64 * 0.37).sin_cos();
            let (u, v) = (i as f64 * 0.13).sin_cos();
            let body = Bounds {
                shape,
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
            assert!((total.volume - factor * 1.1 * 0.85 * 0.62).abs() < 1e-9);
            let center = (0..3).fold([0.; 3], |p, j| add3(p, scale3(body.axes[j], offset[j])));
            assert!(length3(sub3(total.moment, scale3(center, total.volume))) < 1e-9);
            assert!(total.slope.abs() < 1e-9);
        }
    }
}
