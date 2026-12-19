//! Build a single outward-facing water boundary at scene load. Internal
//! faces must disappear: they otherwise add buoyancy twice and create
//! artificial waterlines for the angular drag solver.
use super::{add3, box_cut::cross, dot3, scale3, sub3, OwnedPool, PoolBranch, PoolMesh, Vector};

type Face = [Vector; 3];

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
