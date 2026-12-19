//! Build a single outward-facing water boundary at scene load. Internal
//! faces must disappear: they otherwise add buoyancy twice and create
//! artificial waterlines for the angular drag solver.
use super::{add3, box_cut::cross, dot3, scale3, sub3, OwnedPool, PoolBranch, PoolMesh, Vector};

type Face = [Vector; 3];

impl PoolMesh {
    // A corner cannot be represented by one half-space. Keep the original
    // closed shore and remove only shared surfaces with the nearby tiles.
    // Bound work per step and never rebuild the scene's spatial index.
    pub(super) fn corner_tiles(
        &self,
        center: Vector,
        ext: Vector,
        tiles: &[super::box_cut::Slab],
    ) -> Option<Self> {
        if self.faces.len() > 512 || tiles.len() > 30 {
            return None;
        }
        let padding = scale3(ext, 1.25);
        let mut budget = 65536usize;
        let mut result: Option<Self> = None;
        let mut spare = Vec::new();
        let mut tile = Self {
            low: [0.; 3],
            high: [0.; 3],
            faces: Vec::with_capacity(12),
            winding: self.winding,
            index: Vec::new(),
            drained: Vec::new(),
        };
        for &(a, b, _) in tiles {
            tile.low = std::array::from_fn(|i| a[i].max(center[i] - padding[i]));
            tile.high = std::array::from_fn(|i| b[i].min(center[i] + padding[i]));
            tile.faces.clear();
            let points: [Vector; 8] = std::array::from_fn(|j| {
                std::array::from_fn(|i| {
                    if j & (1 << i) == 0 {
                        tile.low[i]
                    } else {
                        tile.high[i]
                    }
                })
            });
            for [a, b, c, d] in super::box_cut::Bounds::BOX_FACES {
                let (b, d) = if self.winding > 0. { (b, d) } else { (d, b) };
                tile.faces.push([points[a], points[b], points[c]]);
                tile.faces.push([points[a], points[c], points[d]]);
            }
            let old = result.as_ref().unwrap_or(self);
            spare.clear();
            exterior(old, &tile, true, &mut spare, &mut budget)?;
            exterior(&tile, old, false, &mut spare, &mut budget)?;
            if spare.is_empty() || spare.len() > 512 {
                return None;
            }
            let low = std::array::from_fn(|i| old.low[i].min(tile.low[i]));
            let high = std::array::from_fn(|i| old.high[i].max(tile.high[i]));
            let next = Self {
                low,
                high,
                faces: spare,
                winding: self.winding,
                index: Vec::new(),
                drained: Vec::new(),
            };
            spare = result
                .replace(next)
                .map(|prev| prev.faces)
                .unwrap_or_default();
        }
        result
    }

    // Build a local integration surface, not a query index. The shore and
    // each disjoint dry tile have opposite caps, so shared flux cancels.
    pub(super) fn with_tiles(
        center: Vector,
        ext: Vector,
        n: Vector,
        d: f64,
        tiles: &[super::box_cut::Slab],
    ) -> Option<Self> {
        if tiles.len() > 30 {
            return None;
        }
        // Keep artificial walls outside the body even on a flush contact.
        let padding = scale3(ext, 1.25);
        let mut faces = Vec::with_capacity(16 * (1 + tiles.len()));
        let low = scale3(padding, -1.);
        clipped_box(&mut faces, low, padding, n, d);
        for &(a, b, _) in tiles {
            let l = std::array::from_fn(|i| (a[i] - center[i]).max(low[i]));
            let h = std::array::from_fn(|i| (b[i] - center[i]).min(padding[i]));
            clipped_box(&mut faces, l, h, scale3(n, -1.), -d);
        }
        for face in &mut faces {
            for p in face {
                *p = add3(*p, center);
            }
        }
        Some(Self {
            low: add3(center, low),
            high: add3(center, padding),
            faces,
            winding: 1.,
            index: Vec::new(),
            drained: Vec::new(),
        })
    }
}

fn clipped_box(out: &mut Vec<Face>, lo: Vector, hi: Vector, n: Vector, d: f64) {
    let corners: [Vector; 8] = std::array::from_fn(|j| {
        std::array::from_fn(|i| if j & (1 << i) == 0 { lo[i] } else { hi[i] })
    });
    let dist = corners.map(|p| dot3(p, n) - d);
    if dist.iter().all(|&v| v >= 0.) {
        return;
    }
    let mut cap = [[0.; 3]; 12];
    let mut count = 0;
    let mut fan = |poly: &[Vector]| {
        if poly.len() < 3 {
            return;
        }
        for pair in poly[1..].windows(2) {
            let u = sub3(pair[0], poly[0]);
            let v = sub3(pair[1], poly[0]);
            if length(cross(u, v)) > 1e-14 * length(u) * length(v) {
                out.push([poly[0], pair[0], pair[1]]);
            }
        }
    };
    for face in super::box_cut::Bounds::BOX_FACES {
        let mut poly = [[0.; 3]; 6];
        let mut len = 0;
        let mut prev = face[3];
        for i in face {
            if (dist[prev] > 0.) != (dist[i] > 0.) {
                // Interpolate each shared edge in the same direction.
                let (a, b) = if dist[prev] > 0. {
                    (i, prev)
                } else {
                    (prev, i)
                };
                let p = add3(
                    corners[a],
                    scale3(sub3(corners[b], corners[a]), dist[a] / (dist[a] - dist[b])),
                );
                if !cap[..count].contains(&p) {
                    cap[count] = p;
                    count += 1;
                }
                if dist[a] != 0. {
                    poly[len] = p;
                    len += 1;
                }
            }
            if dist[i] <= 0. {
                poly[len] = corners[i];
                len += 1;
            }
            prev = i;
        }
        fan(&poly[..len]);
    }
    if count >= 3 {
        let cap = &mut cap[..count];
        let mid = scale3(cap.iter().copied().fold([0.; 3], add3), 1. / count as f64);
        let u = sub3(cap[0], mid);
        let v = cross(n, u);
        let angle = |p: Vector| dot3(v, sub3(p, mid)).atan2(dot3(u, sub3(p, mid)));
        cap.sort_unstable_by(|&a, &b| angle(a).total_cmp(&angle(b)));
        fan(cap);
    }
}

impl OwnedPool {
    pub(crate) fn add_shell(&mut self, mut next: PoolMesh) -> Option<()> {
        let Some(old) = &mut self.shell else {
            self.shell = Some(next);
            return Some(());
        };
        if old.faces.len() + next.faces.len() > 32768 {
            return None;
        }
        if next.winding != old.winding {
            for face in &mut next.faces {
                face.swap(1, 2);
            }
            next.winding = old.winding;
        }
        // A common wall has zero volume but is still an internal boundary.
        if (0..3).all(|i| old.low[i] <= next.high[i] && old.high[i] >= next.low[i]) {
            let mut faces = Vec::new();
            let mut budget = 2_000_000usize;
            exterior(old, &next, true, &mut faces, &mut budget)?;
            exterior(&next, old, false, &mut faces, &mut budget)?;
            if faces.is_empty() {
                return None;
            }
            old.faces = faces;
        } else {
            old.faces.append(&mut next.faces);
        }
        for i in 0..3 {
            old.low[i] = old.low[i].min(next.low[i]);
            old.high[i] = old.high[i].max(next.high[i]);
        }
        old.index.clear();
        if old.faces.len() > PoolBranch::LEAF {
            PoolBranch::build(&mut old.index, &mut old.faces, 0);
        }
        Some(())
    }
}

fn length(v: Vector) -> f64 {
    dot3(v, v).sqrt()
}

fn normal([a, b, c]: Face) -> Vector {
    let n = cross(sub3(b, a), sub3(c, a));
    scale3(n, length(n).recip())
}

fn exterior(
    source: &PoolMesh,
    other: &PoolMesh,
    keep_equal: bool,
    out: &mut Vec<Face>,
    budget: &mut usize,
) -> Option<()> {
    for &face in &source.faces {
        let [a, b, c] = face;
        if (0..3).any(|i| {
            a[i].min(b[i]).min(c[i]) > other.high[i] || a[i].max(b[i]).max(c[i]) < other.low[i]
        }) {
            out.push(face);
            continue;
        }
        let n = normal(face);
        let eps = 1e-10 * length(sub3(b, a)).max(length(sub3(c, a)));
        let mut pieces = vec![face.to_vec()];
        *budget = budget.checked_sub(other.faces.len())?;
        for &triangle in &other.faces {
            if (0..3).any(|i| {
                let [x, y, z] = triangle.map(|p| p[i]);
                a[i].min(b[i]).min(c[i]) > x.max(y).max(z) + eps
                    || a[i].max(b[i]).max(c[i]) < x.min(y).min(z) - eps
            }) {
                continue;
            }
            let axis = normal(triangle);
            if face
                .iter()
                .all(|&p| dot3(axis, sub3(p, triangle[0])).abs() <= eps)
            {
                // A coplanar patch can cover just part of this face.
                for i in 0..3 {
                    let edge = sub3(triangle[(i + 1) % 3], triangle[i]);
                    let side = cross(axis, edge);
                    split(
                        &mut pieces,
                        triangle[i],
                        scale3(side, length(side).recip()),
                        eps,
                        budget,
                    )?;
                }
            } else {
                split(&mut pieces, triangle[0], axis, eps, budget)?;
            }
        }
        for poly in pieces {
            *budget = budget.checked_sub(other.faces.len())?;
            let p = add3(
                a,
                scale3(
                    poly.iter().fold([0.; 3], |s, &v| add3(s, sub3(v, a))),
                    1. / poly.len() as f64,
                ),
            );
            if !outside(p, n, other, eps, keep_equal) {
                continue;
            }
            for pair in poly[1..].windows(2) {
                let area = cross(sub3(pair[0], poly[0]), sub3(pair[1], poly[0]));
                if length(area) > eps * eps {
                    out.push([poly[0], pair[0], pair[1]]);
                    if out.len() > 32768 {
                        return None;
                    }
                }
            }
        }
    }
    Some(())
}

// Splitting convex polygons keeps the centroid strictly within each
// fragment. Both sides share the exact same intersection vertices.
fn split(
    pieces: &mut Vec<Vec<Vector>>,
    origin: Vector,
    n: Vector,
    eps: f64,
    budget: &mut usize,
) -> Option<()> {
    let distance = |v| dot3(n, sub3(v, origin));
    for i in 0..pieces.len() {
        let poly = &pieces[i];
        *budget = budget.checked_sub(poly.len())?;
        if !poly.iter().any(|&p| distance(p) > eps) || !poly.iter().any(|&p| distance(p) < -eps) {
            continue;
        }
        let mut pos = Vec::new();
        let mut neg = Vec::new();
        let mut a = *poly.last()?;
        let mut da = distance(a);
        for &b in poly {
            let db = distance(b);
            if (da > eps && db < -eps) || (da < -eps && db > eps) {
                let point = add3(a, scale3(sub3(b, a), da / (da - db)));
                pos.push(point);
                neg.push(point);
            }
            if db >= -eps {
                pos.push(b);
            }
            if db <= eps {
                neg.push(b);
            }
            a = b;
            da = db;
        }
        pieces[i] = pos;
        pieces.push(neg);
    }
    Some(())
}

// Signed solid angles handle nonconvex pools, cavities and reversed winding.
// Retain a shared outward face once, and discard opposite internal faces.
fn outside(p: Vector, n: Vector, other: &PoolMesh, eps: f64, keep_equal: bool) -> bool {
    let mut angle = 0.;
    for &face in &other.faces {
        let [a, b, c] = face.map(|v| sub3(v, p));
        let axis = normal(face);
        if dot3(a, axis).abs() <= eps {
            if [(a, b), (b, c), (c, a)]
                .iter()
                .all(|&(u, v)| dot3(cross(u, v), axis) >= -eps * length(sub3(v, u)))
            {
                return keep_equal && dot3(axis, n) > 0.;
            }
            continue;
        }
        let [x, y, z] = [a, b, c].map(length);
        angle += dot3(a, cross(b, c))
            .atan2(x * y * z + dot3(a, b) * z + dot3(b, c) * x + dot3(c, a) * y);
    }
    angle.abs() < std::f64::consts::PI
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_host::geometry::FixedGeometry;

    fn ramp(x: f64, reverse: bool) -> PoolMesh {
        let points = vec![
            [x, 0., 0.],
            [x + 4., 0., 0.],
            [x + 4., 4., 0.],
            [x, 0., 4.],
            [x + 4., 0., 4.],
            [x + 4., 4., 4.],
        ];
        let mut faces = vec![
            [0, 2, 1],
            [3, 4, 5],
            [0, 1, 4],
            [0, 4, 3],
            [1, 2, 5],
            [1, 5, 4],
            [2, 0, 3],
            [2, 3, 5],
        ];
        if reverse {
            for f in &mut faces {
                f.swap(1, 2);
            }
        }
        PoolMesh::from_shell(&FixedGeometry::test_triangles(points, faces)).unwrap()
    }

    #[test]
    fn mixed_shore_corner_preserves_dry_quadrants_and_spin() {
        let s = std::f64::consts::FRAC_1_SQRT_2;
        let around_z = [s, -s, 0., s, s, 0., 0., 0., 1.];
        let along_z = [0., 0., -1., 0., 1., 0., 1., 0., 0.];
        for reverse in [false, true] {
            let mut pool = OwnedPool::default();
            pool.add_shell(ramp(0., reverse)).unwrap();
            pool.add_grid(vec![([0., 0., -4.], [2., 4., 4.])]);
            // The tile fills the left half. The ramp fills only the
            // positive-Z half of the remaining region below y=x.
            for (shape, r, size, expected) in [
                (0, around_z, [2.; 3], 11. / 16.),
                (2, along_z, [2.; 3], 11. / 16.),
                (1, around_z, [1., 2., 2.], 23. / 32.),
            ] {
                let wet = pool
                    .owned(
                        &Default::default(),
                        shape,
                        [2., 2., 0.],
                        &r,
                        size,
                        None,
                        Some([0., 0., 1.]),
                    )
                    .unwrap();
                assert!((wet.fraction - expected).abs() < 1e-7, "{shape}: {wet:?}");
                if shape == 1 {
                    // In box coordinates (u,v) the left tile covers v>u
                    // at both depths; the ramp adds v<min(0,u) at z>0.
                    // Their combined first moments are (-1/8,7/16,7/16)
                    // for volume 23/8. The long axis tilts up to the left.
                    let expected = [2. - 9. * s / 46., 2. + 5. * s / 46., 7. / 46.];
                    assert!(length(sub3(wet.center, expected)) < 1e-9, "{wet:?}");
                } else {
                    assert!(
                        wet.center[0] < 2. && wet.center[1] < 2. && wet.center[2] > 0.,
                        "{shape}: {wet:?}"
                    );
                }
                assert!(wet.spin_load.is_some_and(|v| v[2] > 0.), "{shape}: {wet:?}");
                assert!(wet.gradient > 0., "{shape}: {wet:?}");
            }
        }
    }

    #[test]
    fn mixed_shore_uses_body_shape_and_wet_inertia() {
        let mut pool = OwnedPool::default();
        pool.add_shell(ramp(0., false)).unwrap();
        pool.add_grid(vec![([0.; 3], [2., 4., 4.])]);
        let s = std::f64::consts::FRAC_1_SQRT_2;
        let around_z = [s, -s, 0., s, s, 0., 0., 0., 1.];
        let along_z = [0., 0., -1., 0., 1., 0., 1., 0., 0.];
        // Dry if x>0 and y>x relative to the center: 45 degrees of
        // the ball or round section. In rotated box coordinates this
        // is the triangle 0<v<u<0.5, area 1/8 out of a total of 2.
        for (shape, r, size, expected) in [
            (0, around_z, [2.; 3], 0.875),
            (2, along_z, [2.; 3], 0.875),
            (1, around_z, [1., 2., 2.], 0.9375),
        ] {
            let wet = pool
                .owned(
                    &Default::default(),
                    shape,
                    [2.; 3],
                    &r,
                    size,
                    None,
                    Some([0., 0., 1.]),
                )
                .unwrap();
            assert!((wet.fraction - expected).abs() < 1e-7, "{shape}: {wet:?}");
            assert!(
                wet.center[0] < 2. && wet.center[1] < wet.center[0],
                "{shape}: {wet:?}"
            );
            assert!(wet.spin_load.is_some_and(|v| v[2] > 0.), "{shape}: {wet:?}");
            assert!(wet.gradient > 0., "{shape}: {wet:?}");
        }
    }

    #[test]
    fn owned_lake_union_drops_internal_wall() {
        let mut pool = OwnedPool::default();
        pool.add_shell(ramp(0., false)).unwrap();
        let mut right = ramp(0., true);
        for face in &mut right.faces {
            for p in face {
                p[0] = 8. - p[0];
            }
        }
        right.low[0] = 4.;
        right.high[0] = 8.;
        right.winding *= -1.;
        pool.add_shell(right).unwrap();
        let shell = pool.shell.as_ref().unwrap();
        assert!(!shell
            .faces
            .iter()
            .any(|face| face.iter().all(|p| p[0] == 4.)));
        assert!((shell.fraction([0.; 3], [8., 4., 4.]) - 0.5).abs() < 1e-10);
    }

    #[test]
    fn owned_lake_union_removes_shared_slopes_and_preserves_gaps() {
        for (offset, area) in [(0., 8.), (2., 14.), (6., 16.)] {
            for reverse in [false, true] {
                let mut pool = OwnedPool::default();
                pool.add_shell(ramp(if reverse { offset } else { 0. }, false))
                    .unwrap();
                pool.add_shell(ramp(if reverse { 0. } else { offset }, true))
                    .unwrap();
                let shell = pool.shell.as_ref().unwrap();
                let columns = shell.columns::<true>([0.; 3], [10., 4., 4.]);
                assert!(
                    (columns.volume - 4. * area).abs() < 1e-8,
                    "{offset} {}",
                    columns.volume
                );
                let sample = |x, width| {
                    pool.owned(
                        &Default::default(),
                        1,
                        [x, 2., 2.],
                        &[1., 0., 0., 0., 1., 0., 0., 0., 1.],
                        [width, 6., 6.],
                        None,
                        Some([0., 0., 1.]),
                    )
                    .unwrap_or_default()
                };
                let wet = sample(5., 12.);
                assert!(
                    (wet.fraction - area / 108.).abs() < 1e-8,
                    "{offset} {wet:?}"
                );
                assert!(wet.spin_load.is_some());
                if offset == 6. {
                    assert_eq!(sample(5., 1.).fraction, 0.);
                    assert!((wet.center[0] - 17. / 3.).abs() < 1e-8);
                }
                if offset == 2. {
                    // Three studs of average depth over four of six studs in Z.
                    assert!((sample(3., 1.).fraction - 1. / 3.).abs() < 1e-8);
                }
            }
        }
    }
}
