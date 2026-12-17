//! Oriented box contacts. Test face and edge axes, then clip the opposing
//! face to the reference rectangle to find the center of pressure.
use super::*;
type V = [f64; 3];

#[derive(Clone, Copy)]
struct BoxPose {
    center: V,
    axes: [V; 3],
    half: V,
}

impl BoxPose {
    fn new(b: &SimulatedAssembly) -> Self {
        Self::from_frame(b.pos, b.rot, b.collision_half())
    }
    fn from_frame(center: V, rot: [f64; 9], half: V) -> Self {
        // Input CFrames are stored at float precision. Normalize the basis
        // as a whole so parallel faces agree on their support plane.
        let r = &orthonormalize(rot);
        Self {
            center,
            axes: [col0(r), col1(r), [r[2], r[5], r[8]]].map(normalize3),
            half,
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
pub(super) fn clip(poly: &mut [V; 10], count: usize, normal: V, limit: f64) -> usize {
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

// Remove previously covered portions of coplanar convex supports. A
// triangle minus another triangle splits into at most three convex
// strips. Triangulate each strip before the next subtraction so the
// clipping scratch stays bounded, even for repeated overlapping hulls.
fn unique_support(
    mesh: &geometry::FixedGeometry, point: V, normal: V,
) -> Option<Vec<[V;3]>> {
    let mut covered = Vec::new();
    let mut result = Vec::new();
    let mut pending = Vec::new();
    let mut next = Vec::new();
    let mut budget = 65536usize;
    for tri in mesh.contact_triangles(point,normal) {
        let local = tri.map(|p| sub3(p,point));
        pending.push(local);
        for planes in &covered {
            if pending.is_empty() { break; }
            budget = budget.checked_sub(pending.len())?;
            for fragment in pending.drain(..) {
                let planes: &[(V,f64);3] = planes;
                if planes.iter().any(|&(axis,d)|
                    fragment.iter().all(|&v| dot3(axis,v) >= d-1e-10))
                {
                    next.push(fragment);
                    continue;
                }
                let mut inside = [[0.;3];10];
                inside[..3].copy_from_slice(&fragment);
                let mut count = 3;
                for &(axis,d) in planes {
                    let mut outside = inside;
                    let len = clip(&mut outside,count,scale3(axis,-1.),-d);
                    for i in 2..len {
                        let [a,b,c] = [outside[0],outside[i-1],outside[i]];
                        if dot3(normal,cross3(sub3(b,a),sub3(c,a))).abs()>1e-12 {
                            next.push([a,b,c]);
                        }
                    }
                    count = clip(&mut inside,count,axis,d);
                    if count < 3 { break; }
                }
                if next.len()>4096 { return None; }
            }
            std::mem::swap(&mut pending,&mut next);
        }
        if pending.is_empty() { continue; }
        if result.len()+pending.len()>4096 { return None; }
        result.extend(pending.drain(..).map(|tri| tri.map(|p| add3(p,point))));
        covered.push(std::array::from_fn(|i| {
            let a = local[i];
            let mut axis = normalize3(cross3(sub3(local[(i+1)%3],a),normal));
            if dot3(axis,sub3(local[(i+2)%3],a))>0. { axis = scale3(axis,-1.); }
            (axis,dot3(axis,a))
        }));
    }
    Some(result)
}

fn support_triangles(mesh: &geometry::FixedGeometry, point: V, normal: V)
    -> impl Iterator<Item=[V;3]> + '_
{
    let compound = mesh.compound_hulls();
    let unique = compound.then(|| unique_support(mesh,point,normal)).flatten();
    unique.into_iter().flatten().chain(
        (!compound).then(|| mesh.contact_triangles(point,normal)).into_iter().flatten()
    )
}

// Intersect the coplanar support triangles, keeping disconnected pieces
// separate. The pressure centroid may lie in the gap between two feet.
pub(super) fn mesh_pair_face(source:&geometry::FixedGeometry,target:&geometry::FixedGeometry,
    point:V,normal:V)->summaries::Face {
    translated_mesh_pair_face(source,target,point,normal,[0.;3])
}

// Work relative to the contact point in each pose. This translates
// the contact plane back to the start without copying mesh vertices.
pub(super) fn translated_mesh_pair_face(
    source: &geometry::FixedGeometry, target: &geometry::FixedGeometry,
    point: V, normal: V, translation: V,
) -> summaries::Face {
    let fallback=summaries::Face{point,normal,area:0.,length:0.};
    let mut fixed=Vec::new();
    for tri in support_triangles(target,point,normal) {
        if fixed.len()>=4096 {return fallback;}
        fixed.push(tri.map(|p|sub3(p,point)));
    }
    if fixed.is_empty() {return fallback;}
    let mut budget=65536usize;
    let mut area=0.;
    let mut moment=[0.;3];
    let start_point = sub3(point,translation);
    for tri in support_triangles(source,start_point,scale3(normal,-1.)) {
        let tri=tri.map(|p|sub3(p,start_point));
        if tri.iter().any(|&p|dot3(p,normal).abs()>2e-6) {continue;}
        if budget<fixed.len() {return fallback;}
        budget-=fixed.len();
        for clipper in &fixed {
            if clipper.iter().any(|&p|dot3(p,normal).abs()>2e-6) {continue;}
            let mut poly=[[0.;3];10];
            poly[..3].copy_from_slice(&tri);
            let mut count=3;
            for i in 0..3 {
                let a=clipper[i];
                let edge=sub3(clipper[(i+1)%3],a);
                let mut out=cross3(edge,normal);
                let side=dot3(out,sub3(clipper[(i+2)%3],a));
                if side.abs()<1e-14 {count=0;break;}
                if side>0. {out=scale3(out,-1.);}
                count=clip(&mut poly,count,out,dot3(out,a));
                if count<3 {break;}
            }
            for i in 2..count {
                let (a,b,c)=(poly[0],poly[i-1],poly[i]);
                let weight=0.5*dot3(normal,cross3(sub3(b,a),sub3(c,a))).abs();
                moment=add3(moment,scale3(add3(a,add3(b,c)),weight/3.));
                area+=weight;
            }
        }
    }
    if area<=1e-12 {return fallback;}
    summaries::Face{point:add3(point,scale3(moment,area.recip())),area,..fallback}
}

// A convex sweep gives one witness, which need not be near the center
// of a broad contact. Integrate the clipped coplanar triangles in face-local
// coordinates so seams and arbitrary triangle diagonals don't add torque.
pub(super) fn mesh_face(
    part: &geometry::PosedPrimitive,
    mesh: &geometry::FixedGeometry,
    point: V,
    normal: V,
) -> summaries::Face {
    let fallback = summaries::Face {
        point,
        normal,
        area: 0.,
        length: 0.,
    };
    let triangles = support_triangles(mesh, point, normal);
    let half = scale3(part.size, 0.5);
    if part.shape == 2 && dot3(col0(&part.rotation), normal).abs() < 4e-6 {
        return drum::mesh_side(part, normal, triangles).unwrap_or(fallback);
    }
    let mut planes = [([0.; 3], 0.); 4];
    let (origin, n, sides) = match part.shape {
        1 | 2 => {
            let pose = BoxPose::from_frame(part.position, part.rotation, half);
            let Some(k) = pose
                .axes
                .iter()
                .position(|&axis| len3(cross3(axis, normal)) < 4e-6)
            else {
                if part.shape == 1 {
                    return poly::mesh_edge(part, normal, triangles).unwrap_or(fallback);
                }
                return fallback;
            };
            if part.shape == 2 && k != 0 {
                return fallback;
            }
            let n = scale3(pose.axes[k], dot3(pose.axes[k], normal).signum());
            for j in 0..2 {
                let i = (k + j + 1) % 3;
                planes[2 * j] = (pose.axes[i], half[i]);
                planes[2 * j + 1] = (scale3(pose.axes[i], -1.), half[i]);
            }
            (sub3(pose.center, scale3(n, half[k])), n, 4)
        }
        3 | 4 => {
            let Some(face) = poly::mesh_planes(part, normal, &mut planes) else {
                return poly::mesh_edge(part, normal, triangles).unwrap_or(fallback);
            };
            face
        }
        _ => return fallback,
    };
    let tolerance = 2e-7 + len3(half) * len3(cross3(n, normal));
    let mut area = 0.;
    let mut sum = [0.; 3];
    for triangle in triangles {
        let local = triangle.map(|v| sub3(v, origin));
        if local.iter().any(|&v| dot3(v, n).abs() > tolerance) {
            continue;
        }
        if part.shape == 2 {
            if let Some((center, weight)) =
                poly::disc_patch([0.; 3], half[1].min(half[2]), n, &local)
            {
                sum = add3(sum, scale3(center, weight));
                area += weight;
            }
            continue;
        }
        let mut poly = [[0.; 3]; 10];
        poly[..3].copy_from_slice(&local);
        let mut count = 3;
        for &(axis, limit) in &planes[..sides] {
            count = clip(&mut poly, count, axis, limit);
        }
        for i in 2..count {
            let (a, b, c) = (poly[0], poly[i - 1], poly[i]);
            let weight = 0.5 * dot3(n, cross3(sub3(b, a), sub3(c, a))).abs();
            sum = add3(sum, scale3(add3(a, add3(b, c)), weight / 3.));
            area += weight;
        }
    }
    if area <= 1e-12 {
        return fallback;
    }
    summaries::Face {
        point: add3(origin, scale3(sum, 1. / area)),
        normal: n,
        area,
        length: 0.,
    }
}

#[test]
fn overlapping_supports_count_shared_area_once_in_either_order() {
    let rect = |lo:f64, hi:f64, y:f64| (0..8).map(|i| [
        if i&1==0 {lo} else {hi}, if i&2==0 {0.} else {y},
        if i&4==0 {-1.} else {1.},
    ]).collect::<Vec<_>>();
    let feet = geometry::FixedGeometry::from_hulls(vec![
        rect(-3.,1.,1.),rect(-1.,2.,1.),rect(-3.,1.,1.),
    ]);
    let deck = geometry::FixedGeometry::from_hulls(vec![
        rect(-2.,1.,-1.),rect(0.,3.,-1.),
    ]);
    // Union of the feet spans [-3,2], deck spans [-2,3].
    for (shape,expected) in [(1,4.),(2,std::f64::consts::PI)] {
        let part = geometry::PosedPrimitive {
            position:[0.,1.,0.], size:[2.;3], shape,
            rotation:[0.,-1.,0.,1.,0.,0.,0.,0.,1.],
        };
        let face = mesh_face(&part,&deck,[0.;3],[0.,1.,0.]);
        assert!((face.area-expected).abs()<1e-7,"shape {shape}: {}",face.area);
        assert!(len3(face.point)<1e-7);
    }
    for (a,b,n) in [(&feet,&deck,[0.,1.,0.]),(&deck,&feet,[0.,-1.,0.])] {
        let face = mesh_pair_face(a,b,[1.,0.,0.],n);
        assert!((face.area-8.).abs()<1e-8, "area {}",face.area);
        assert!(len3(face.point)<1e-8, "{:?}",face.point);
    }
}

#[test]
fn mesh_pair_clips_partial_feet_without_bridging_the_gap() {
    let rect=|lo:f64,hi:f64,y:f64| (0..8).map(|i|[
        if i&1==0 {lo} else {hi},if i&2==0 {0.} else {y},
        if i&4==0 {-1.} else {1.}
    ]).collect::<Vec<_>>();
    let feet=geometry::FixedGeometry::from_hulls(vec![rect(-4.,-2.,1.),rect(1.,4.,1.)]);
    let deck=geometry::FixedGeometry::from_hulls(vec![rect(-3.,3.,-1.)]);
    // Widths 1 and 2, centered at -2.5 and 2.0. The centroid lies
    // inside the empty gap, but the area must exclude that gap.
    for (a,b,n) in [(&feet,&deck,[0.,1.,0.]),(&deck,&feet,[0.,-1.,0.])] {
        let face=mesh_pair_face(a,b,[2.,0.,0.],n);
        assert!((face.area-6.).abs()<1e-9);
        assert!(len3(sub3(face.point,[0.5,0.,0.]))<1e-9);
    }
    let post=geometry::FixedGeometry::from_hulls(vec![rect(-1.,0.,-1.)]);
    assert_eq!(mesh_pair_face(&feet,&post,[0.;3],[0.,1.,0.]).area,0.);
}

#[test]
fn hull_support_uses_face_boundaries_not_vertex_order() {
    let mut supports = Vec::new();
    for (lo, hi) in [(-5., -3.), (1., 2.)] {
        // Deliberately unordered point clouds, including duplicates,
        // edge points and an interior point on the support plane.
        let mid = (lo + hi) * 0.5;
        supports.push(vec![
            [lo, -2., 0.],
            [hi, 2., 0.],
            [mid, 0., 0.],
            [hi, -2., 0.],
            [lo, 2., 0.],
            [lo, -2., 0.],
            [mid, 2., 0.],
            [mid, 0., -1.],
        ]);
    }
    // A recessed support inside the gap must not contribute.
    supports.push(vec![
        [-3., -2., -0.2],
        [1., -2., -0.2],
        [1., 2., -0.2],
        [-3., 2., -0.2],
        [0., 0., -1.],
    ]);
    let mesh = geometry::FixedGeometry::from_hulls(supports);
    let mut part = geometry::PosedPrimitive {
        position: [0., 0., 1.],
        rotation: IDENTITY_ROT,
        size: [10., 2., 2.],
        shape: 1,
    };
    for shape in [1, 2] {
        part.shape = shape;
        let face = mesh_face(&part, &mesh, [-4., 0., 0.], [0., 0., 1.]);
        assert!((face.area - if shape == 1 { 6. } else { 0. }).abs() < 1e-9);
        assert!((face.length - if shape == 2 { 3. } else { 0. }).abs() < 1e-9);
        assert!(len3(sub3(face.point, [-6.5 / 3., 0., 0.])) < 1e-9);
    }
}

fn clipped_face(reference: &BoxPose, k: usize, incident: &BoxPose, outward: V, margin: f64) -> (V, [V; 10], usize) {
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
    // Nearly parallel faces can differ by a few microradians after an
    // f32 world-space CFrame round trip. Include the full face thickness
    // from that tilt rather than selecting a single corner at first touch.
    let tilt = len3(cross3(axis, outward));
    let tolerance = if tilt < 4e-6 {
        margin + 2. * tilt * (len3(u) + len3(v))
    } else {
        margin
    };
    count = clip(&mut poly, count, outward, tolerance);
    (origin, poly, count)
}

pub(super) fn face_points(
    center: V, normal: V, member: &geometry::PosedPrimitive,
    tile: &geometry::PosedPrimitive, mut visit: impl FnMut(V),
) -> bool {
    let floor = BoxPose::from_frame(tile.position, tile.rotation, scale3(tile.size, 0.5));
    if !floor.axes.iter().any(|a| dot3(*a, normal).abs() > 1. - 1e-12) { return false; }
    let base = BoxPose::from_frame(member.position, member.rotation, scale3(member.size, 0.5));
    let Some(k) = base.axes.iter().position(|a| dot3(*a, normal).abs() > 1. - 1e-12) else { return false };
    // Use the actual face normal so the clipping tolerance accounts
    // for float roundoff in quarter-turn CFrames on either part.
    let outward = scale3(base.axes[k], -dot3(base.axes[k], normal).signum());
    // These contacts already passed the sweep. Match its coplanar tie
    // tolerance so float rounding cannot discard an accepted panel.
    let (origin, poly, count) = clipped_face(&base, k, &floor, outward, 2e-6);
    if count < 3 { return false; }
    let offset = sub3(origin, center);
    for &p in &poly[..count] {
        visit(add3(p, offset));
    }
    true
}

fn patch(reference: &BoxPose, k: usize, incident: &BoxPose, outward: V, depth: f64) -> (V, f64) {
    let (origin, poly, count) = clipped_face(reference, k, incident, outward, 1e-7);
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

fn axis(a: &BoxPose, b: &BoxPose, k: usize) -> Option<V> {
    match k {
        0..=2 => Some(a.axes[k]),
        3..=5 => Some(b.axes[k - 3]),
        _ => {
            let v = cross3(a.axes[(k - 6) / 3], b.axes[k % 3]);
            let len = len3(v);
            (len >= 1e-7).then(|| scale3(v, 1. / len))
        }
    }
}

// Intersection of the time intervals in which each projected pair overlaps.
// Orientations are held at the substep pose, as in the fixed geometry sweep.
pub(super) fn impact(
    left: &SimulatedAssembly,
    right: &SimulatedAssembly,
    limit: f64,
) -> Option<f64> {
    let a = BoxPose::new(left);
    let b = BoxPose::new(right);
    let velocity = sub3(left.lin_vel, right.lin_vel);
    let enter = entry(&a, &b, velocity, limit)?;
    if enter < -1e-10 || enter > limit {
        return None;
    }
    if enter <= 1e-10 {
        let (face, _) = contact(left, right)?;
        let at = |body: &SimulatedAssembly| {
            add3(
                body.lin_vel,
                cross3(body.ang_vel, sub3(face.point, body.pos)),
            )
        };
        if dot3(sub3(at(left), at(right)), face.normal) >= -1e-8 {
            return None;
        }
    }
    Some(enter.max(0.))
}

pub(super) fn fixed(
    body: &geometry::PosedPrimitive,
    target: &geometry::PosedPrimitive,
    dir: V,
    limit: f64,
) -> Option<(f64, summaries::Face, f64)> {
    let mut a = BoxPose::from_frame(body.position, body.rotation, scale3(body.size, 0.5));
    let b = BoxPose::from_frame(target.position, target.rotation, scale3(target.size, 0.5));
    let travel = entry(&a, &b, dir, limit + 1e-7)?.max(0.);
    a.center = add3(a.center, scale3(dir, travel));
    let (mut face, depth) = oriented_contact(a, b)?;
    if dot3(face.normal, dir) >= -1e-8 || depth > 0.35 {
        return None;
    }
    face.point = add3(face.point, scale3(face.normal, depth * 0.5));
    Some((travel, face, depth.max(0.)))
}

fn entry(a: &BoxPose, b: &BoxPose, velocity: V, limit: f64) -> Option<f64> {
    let delta = sub3(a.center, b.center);
    let mut enter = f64::NEG_INFINITY;
    let mut exit = limit;
    let count = if a.axes == b.axes { 3 } else { 15 };
    for k in 0..count {
        let Some(n) = axis(a, b, k) else {
            continue;
        };
        let reach = a.radius(n) + b.radius(n);
        let distance = dot3(n, delta);
        let speed = dot3(n, velocity);
        if speed.abs() < 1e-10 {
            if distance.abs() >= reach {
                return None;
            }
            continue;
        }
        let t0 = (-reach - distance) / speed;
        let t1 = (reach - distance) / speed;
        enter = enter.max(t0.min(t1));
        exit = exit.min(t0.max(t1));
        if enter > exit || exit <= 0. {
            return None;
        }
    }
    Some(enter)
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
        if depth < -1e-7 {
            return None;
        }
        let sign = delta[axis].signum();
        let mut face = summaries::Face::between(a, b, axis, sign);
        face.point[axis] -= sign * depth * 0.5;
        return Some((face, depth));
    }
    oriented_contact(BoxPose::new(left), BoxPose::new(right))
}

#[test]
fn rotated_box_hull_patch_uses_local_center_and_rejects_missing_corner() {
    let vertices = |offset: f64| (0..8).map(|i| [
        offset + if i & 1 == 0 { -0.5 } else { 0.5 },
        if i & 2 == 0 { -0.5 } else { 0.5 },
        if i & 4 == 0 { -0.5 } else { 0.5 },
    ]).collect::<Vec<_>>();
    let pose = geometry::PosedPrimitive {
        position:[0.,-1.25,0.], rotation:[0.,-1.,0.,1.,0.,0.,0.,0.,1.],
        size:[6.;3], shape:1,
    };
    let target = geometry::FixedGeometry::from_hulls(vec![vertices(0.)]);
    let source = geometry::FixedGeometry::from_hulls(vec![vertices(2.)]);
    let (face,depth) = mesh_boxes(&pose,&source,&target).unwrap();
    assert!((depth-0.25).abs()<1e-8);
    assert!((face.area-1.).abs()<1e-8);
    assert!(len3(sub3(face.point,[0.,0.5,0.]))<1e-8);
    let mut missing = vertices(2.);
    missing[7] = missing[0];
    let partial = geometry::FixedGeometry::from_hulls(vec![missing]);
    assert!(mesh_boxes(&pose,&partial,&target).is_none());
}

// Local mesh vertices can form an exact box even when the instance is
// rotated. Use the actual hull center, not the part pivot or visual size.
pub(super) fn mesh_boxes(
    pose: &geometry::PosedPrimitive,
    source: &geometry::FixedGeometry,
    target: &geometry::FixedGeometry,
) -> Option<(summaries::Face, f64)> {
    let local = source.box_hull()?;
    let fixed = target.box_hull()?;
    let (a,b) = mesh_poses(pose,&local,&fixed);
    separated_patch(a,b)
}

fn mesh_poses(
    pose: &geometry::PosedPrimitive,
    local: &geometry::PosedPrimitive,
    fixed: &geometry::PosedPrimitive,
) -> (BoxPose,BoxPose) {
    let center = add3(pose.position,mul_mat_vec(&pose.rotation,local.position));
    let a = BoxPose::from_frame(center,pose.rotation,scale3(local.size,0.5));
    let b = BoxPose::from_frame(fixed.position,fixed.rotation,scale3(fixed.size,0.5));
    (a,b)
}

pub(super) fn sweep_mesh_boxes(
    pose: &geometry::PosedPrimitive,
    local: &geometry::PosedPrimitive,
    fixed: &geometry::PosedPrimitive,
    dir: V,
    distance: f64,
) -> Option<(f64,summaries::Face,f64)> {
    let (mut a,b) = mesh_poses(pose,local,fixed);
    if let Some((face,depth)) = separated_patch(a,b) {
        return (depth > 1e-7 || dot3(face.normal,dir) < -1e-8)
            .then_some((0.,face,depth.max(0.)));
    }
    if distance <= 0. { return None; }
    let travel = entry(&a,&b,dir,distance+1e-7)?;
    if travel < 0. || travel > distance+1e-7 { return None; }
    a.center = add3(a.center,scale3(dir,travel));
    let (face,_) = oriented_contact(a,b)?;
    (dot3(face.normal,dir) < -1e-8).then_some((travel,face,0.))
}

fn separated_patch(mut a: BoxPose,b: BoxPose) -> Option<(summaries::Face,f64)> {
    let (face,depth) = oriented_contact(a,b)?;
    // Measure the patch after separation: clipping the penetrating
    // pose can give a broad face where only an edge will remain.
    a.center = add3(a.center,scale3(face.normal,depth));
    let (corrected,_) = oriented_contact(a,b)?;
    Some((corrected,depth))
}

fn oriented_contact(a: BoxPose, b: BoxPose) -> Option<(summaries::Face, f64)> {
    let delta = sub3(a.center, b.center);
    let mut depth = f64::INFINITY;
    let mut n = [0.; 3];
    let mut feature = 0;
    for k in 0..15 {
        let Some(axis) = axis(&a, &b, k) else {
            continue;
        };
        let distance = dot3(axis, delta);
        let overlap = a.radius(axis) + b.radius(axis) - distance.abs();
        if overlap < -1e-7 {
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
            length: 0.,
            point,
            normal: n,
            area,
        },
        depth,
    ))
}
