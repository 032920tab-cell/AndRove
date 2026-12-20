//! Intersect a rotated part with a liquid cell. Clip each face against
//! the opposing solid, then integrate the closed boundary about the part origin.
use super::*;
type V = [f64; 3];
const WORLD: [V; 3] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

#[derive(Clone, Copy, Debug)]
pub(super) struct Bounds {
    pub shape: u8,
    pub axes: [V; 3],
    pub half: V,
    pub center: V,
}

// A signed tetrahedron with one vertex at the common integration origin.
// Only the outer face contributes volume; the three radial faces cancel.
struct Cone {
    triangle: [V;3],
    planes: [(V,f64);4],
    triple: f64,
}

impl Cone {
    fn new([a,b,c]:[V;3]) -> Option<Self> {
        let triple = dot3(a,cross(b,c));
        if triple.abs() <= 8.*f64::EPSILON*length3(a)*length3(b)*length3(c) { return None; }
        let unit = |v:V| scale3(v,triple.signum()/length3(v));
        let normal = unit(cross(sub3(b,a),sub3(c,a)));
        let planes = [(normal,dot3(normal,a)),(unit(cross(c,b)),0.),
                      (unit(cross(a,c)),0.),(unit(cross(b,a)),0.)];
        Some(Self { triangle:[a,b,c], planes, triple })
    }

    fn add_water(&self, cut:&mut Cut, limits:&[(V,f64)], sign:f64) {
        let mut poly = [[0.;3];10];
        poly[..3].copy_from_slice(&self.triangle);
        cut.face(poly,3,self.planes[0].0,limits,sign,true);
    }
}

impl Bounds {
    pub(super) const BOX_FACES: [[usize; 4]; 6] = [
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ];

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
            _ => &Self::BOX_FACES,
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

    // Decompose a closed shoreline into signed tetrahedra with the
    // body origin as apex. Internal faces cancel, including across
    // concave corners. Only the outer triangle has nonzero height.
    pub(super) fn in_shell(mut self, shell: &PoolMesh, omega: Option<V>) -> Option<Immersion> {
        if shell.faces.len() > 512 || !matches!(self.shape, 1 | 3 | 4) { return None; }
        let center = self.center;
        self.center = [0.; 3];
        let points = self.corners();
        let planes = self.planes(&points);
        let limits = &planes[..self.faces().len()];
        let mut cut = Cut::with_spin(omega);
        let mut flux = 0.;
        for &tri in &shell.faces {
            let Some(cone) = Cone::new(tri.map(|p| sub3(p,center))) else { continue };
            let sign = cone.triple.signum()*shell.winding;
            cone.add_water(&mut cut,limits,sign);
            for (face,&(n,_)) in self.faces().iter().zip(limits) {
                let mut poly = [[0.;3];10];
                poly[..4].copy_from_slice(&face.map(|i| points[i]));
                // Measure the waterline via the opposite flux through
                // the body. This includes shore planes through the apex,
                // which contribute no tetrahedral volume themselves.
                let count = if face[2]==face[3] {3} else {4};
                let count = Cut::clip(&mut poly,count,&cone.planes);
                if count>=3 { flux += cut.integrate_face(&poly[..count],n,sign); }
            }
        }
        cut.slope = -flux;
        self.center = center;
        let mut wet = cut.finish(self);
        if wet.fraction >= 1.-1e-12 {
            wet.fraction = 1.;
            wet.gradient = 0.;
        }
        wet.shape_clipped = true;
        Some(wet)
    }

    fn cell(a: V, b: V) -> Self {
        Self {
            shape: 1,
            axes: WORLD,
            center: scale3(add3(a, b), 0.5),
            half: scale3(sub3(b, a), 0.5),
        }
    }

    // Extrude projected triangles into closed prisms. Layers may overlap:
    // each must be covered, and all prisms have the same winding.
    pub(super) fn shell_overhead(self, mesh:Option<&FixedGeometry>, top:f64, shore:&PoolMesh,
        slabs:&[Slab], ext:V)->Option<bool> {
        let center=[self.center[0],top+CELL_SIZE*0.5,self.center[2]];
        let ext=[ext[0],CELL_SIZE*0.5,ext[2]];
        let mut tiles:Vec<_>=slabs.iter().copied().filter(|&(a,b,_)|
            a[1]<top+CELL_SIZE && b[1]>top).collect();
        merge_slabs(&mut tiles,1);
        let combined=if tiles.is_empty() {None} else {Some(shore.corner_tiles(center,ext,&tiles)?)};
        let pool=combined.as_ref().unwrap_or(shore);
        if self.shape==2 {
            return tilted::shell_overhead(self,center,pool);
        }
        let mut faces=Vec::new();
        let mut prism=|tri:[V;3]|->Option<()> {
            let mut lower=tri.map(|[x,_,z]|[x,-CELL_SIZE*0.5,z]);
            let y=cross(sub3(lower[1],lower[0]),sub3(lower[2],lower[0]))[1];
            if y==0. {return Some(());}
            if y>0. {lower.swap(1,2);}
            if (faces.len()+8)*pool.faces.len()>16384 {return None;}
            let upper=lower.map(|[x,_,z]|[x,CELL_SIZE*0.5,z]);
            faces.extend([lower,[upper[0],upper[2],upper[1]]]);
            for i in 0..3 {
                let j=(i+1)%3;
                faces.extend([[lower[i],upper[i],upper[j]],[lower[i],upper[j],lower[j]]]);
            }
            Some(())
        };
        if let Some(mesh)=mesh {
            for tri in mesh.water_faces()? {
                prism(tri.map(|v|std::array::from_fn(|i|(0..3).map(|k|self.axes[k][i]*v[k]).sum())))?;
            }
        } else {
            let points=Self {center:[0.;3],..self}.corners();
            for (face,(normal,_)) in self.faces().iter().zip(self.planes(&points)) {
                if normal[1]<=0. {continue;}
                let [a,b,c,d]=face.map(|i|points[i]);
                prism([a,b,c])?;
                if c!=d {prism([a,c,d])?;}
            }
        }
        Some(mesh_shell(center,faces.into_iter(),pool,None)?.fraction>=1.-1e-9)
    }

    // The upward faces of a convex solid tile its horizontal silhouette.
    // Flatten them about the part origin to measure projected area.
    pub(super) fn overhead(self, top: f64, visit: impl FnOnce(&mut dyn FnMut(V, V, f64))) -> bool {
        let points = Self {
            center: [0.; 3],
            ..self
        }
        .corners();
        let planes = self.planes(&points);
        let area = |limits: &[(V, f64)]| {
            let mut projected = 0.;
            for (face, (normal, _)) in self.faces().iter().zip(planes) {
                if normal[1] <= 0. {
                    continue;
                }
                let mut poly = [[0.; 3]; 10];
                let n = if face[2] == face[3] { 3 } else { 4 };
                for i in 0..n {
                    let [x, _, z] = points[face[i]];
                    poly[i] = [x, 0., z];
                }
                let n = Cut::clip(&mut poly, n, limits);
                projected += projected_area(&poly[..n]);
            }
            projected
        };
        covered_projection(self.center, top, visit, area)
    }
}

fn covered_projection(
    center: V,
    top: f64,
    visit: impl FnOnce(&mut dyn FnMut(V, V, f64)),
    area: impl Fn(&[(V, f64)]) -> f64,
) -> bool {
    let total = area(&[]) * CELL_SIZE;
    let mut covered = 0.;
    visit(&mut |a, b, sign| {
        let h = b[1].min(top + CELL_SIZE) - a[1].max(top);
        if h <= 0. {
            return;
        }
        let lo = sub3(a, center);
        let hi = sub3(b, center);
        covered += sign
            * h
            * area(&[
                (WORLD[0], hi[0]),
                ([-1., 0., 0.], -lo[0]),
                (WORLD[2], hi[2]),
                ([0., 0., -1.], -lo[2]),
            ]);
    });
    total > 0. && covered >= total * (1. - 1e-9)
}

impl Bounds {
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
    omega: Option<V>,
    load: V,
}

// Vertical integrals about the body center for a constant-section column.
// Gaps affect the second moment and which faces touch water, not just depth.
#[derive(Default)]
pub(super) struct Column {
    pub(super) depth: f64,
    pub(super) first: f64,
    pub(super) second: f64,
    pub(super) slope: f64,
}

impl Column {
    pub(super) fn include(&mut self, low: f64, high: f64, center: f64, bottom: f64, top: f64, spin: bool) {
        let depth = high - low;
        let mid = (low - center) + depth * 0.5;
        self.depth += depth;
        self.first += depth * mid;
        if spin {
            self.second += depth * (mid * mid + depth * depth / 12.);
        }
        if low == bottom { self.slope += 1.; }
        if high == top { self.slope -= 1.; }
    }
}

impl Cut {
    pub(super) fn add_column(&mut self, column: Column, [dx, _, dz]: V, [x, z]: [f64; 2]) {
        if column.depth <= 0. { return; }
        let area = dx * dz;
        let volume = area * column.depth;
        self.volume += volume;
        self.slope += area * column.slope;
        self.moment = add3(self.moment, [x * volume, area * column.first, z * volume]);
        if let Some(w) = self.omega {
            let y = column.first / column.depth;
            let vx = dx * dx / 12.;
            let vy = (column.second / column.depth - y * y).max(0.);
            let vz = dz * dz / 12.;
            let intrinsic = [(vy+vz)*w[0], (vx+vz)*w[1], (vx+vy)*w[2]];
            let mid = [x, y, z];
            let shift = cross(mid, cross(w, mid));
            self.load = add3(self.load, scale3(add3(intrinsic, shift), volume));
        }
    }

    pub(super) fn with_spin(omega: Option<V>) -> Self {
        Self { omega, ..Self::default() }
    }

    // Intersect world-aligned boxes directly. Accumulate relative to the
    // body center just like the general polyhedron integrator.
    pub(super) fn add_aligned(&mut self, center: V, ext: V, a: V, b: V, sign: f64) {
        let low: V = std::array::from_fn(|i| (a[i] - center[i]).max(-ext[i]));
        let high: V = std::array::from_fn(|i| (b[i] - center[i]).min(ext[i]));
        let [dx, dy, dz] = sub3(high, low);
        if dx <= 0. || dy <= 0. || dz <= 0. {
            return;
        }
        let area = sign * dx * dz;
        let volume = area * dy;
        self.volume += volume;
        self.moment = add3(self.moment, scale3(add3(low, high), volume * 0.5));
        if let Some(w) = self.omega {
            let mid = scale3(add3(low, high), 0.5);
            let [x,y,z] = [dx,dy,dz].map(|d| d*d / 12.);
            let intrinsic = [(y+z)*w[0], (x+z)*w[1], (x+y)*w[2]];
            let shift = cross(mid, cross(w, mid));
            self.load = add3(self.load, scale3(add3(intrinsic, shift), volume));
        }
        if low[1] == -ext[1] {
            self.slope += area;
        }
        if high[1] == ext[1] {
            self.slope -= area;
        }
    }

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

    pub(super) fn clip(poly: &mut [V; 10], mut n: usize, limits: &[(V, f64)]) -> usize {
        for &(dir, limit) in limits {
            let old = *poly;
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
                return 0;
            }
        }
        n
    }

    fn face(
        &mut self,
        mut poly: [V; 10],
        n: usize,
        normal: V,
        limits: &[(V, f64)],
        sign: f64,
        water: bool,
    ) {
        let center = poly[0];
        // Only count coincident outward faces once.
        if water
            && limits.iter().any(|&(dir, limit)| {
                dot3(normal, dir) > 1. - 1e-12 && (dot3(dir, center) - limit).abs() < 1e-10
            })
        {
            return;
        }
        let n = Self::clip(&mut poly, n, limits);
        if n < 3 {
            return;
        }
        let flux = self.integrate_face(&poly[..n],normal,sign);
        if water { self.slope += flux; }
    }

    fn integrate_face(&mut self, poly:&[V], normal:V, sign:f64) -> f64 {
        let h = dot3(normal, poly[0]);
        let mut flux = 0.;
        for pair in poly[1..].windows(2) {
            let a = sub3(pair[0], poly[0]);
            let b = sub3(pair[1], poly[0]);
            let area = sign * dot3(cross(a, b), normal).abs() * 0.5;
            let dv = area * h / 3.;
            self.tetra(poly[0], pair[0], pair[1], dv);
            flux += area * normal[1];
        }
        flux
    }

    fn tetra(&mut self, a: V, b: V, c: V, dv: f64) {
        self.volume += dv;
        let sum = add3(a, add3(b, c));
        self.moment = add3(self.moment, scale3(sum, dv * 0.25));
        if let Some(w) = self.omega {
            let angular = |r| cross(r, cross(w, r));
            let load = add3(add3(angular(a), angular(sum)), add3(angular(b), angular(c)));
            self.load = add3(self.load, scale3(load, dv / 20.));
        }
    }

    pub(super) fn finish(self, body: Bounds) -> Immersion {
        let factor = match body.shape {
            3 => 4.,
            4 => 8. / 3.,
            _ => 8.,
        };
        let total = factor * body.half.into_iter().product::<f64>();
        self.result(body.center, total)
    }

    fn result(self, center: V, total: f64) -> Immersion {
        if self.volume <= total * 1e-12 {
            return Immersion::default();
        }
        let offset = scale3(self.moment, self.volume.recip());
        let spin_load = self.omega.and_then(|w| {
            let load = sub3(scale3(self.load, self.volume.recip()), cross(offset, cross(w, offset)));
            (dot3(w, load) >= 0. && load.iter().all(|v| v.is_finite())).then_some(load)
        });
        Immersion {
            spin_load,
            clip_plane: None,
            fraction: (self.volume / total).min(1.),
            center: add3(center, offset),
            gradient: self.slope.max(0.) / total,
            touches: true,
            submerged: false,
            shape_clipped: true,
        }
    }
}

pub(super) fn projected_area(poly: &[V]) -> f64 {
    let Some((&origin, tail)) = poly.split_first() else {
        return 0.;
    };
    tail.windows(2)
        .map(|pair| {
            let a = sub3(pair[0], origin);
            let b = sub3(pair[1], origin);
            (a[0] * b[2] - a[2] * b[0]).abs() * 0.5
        })
        .sum()
}

pub(super) fn cross(a: V, b: V) -> V {
    std::array::from_fn(|i| {
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        a[j] * b[k] - a[k] * b[j]
    })
}

use crate::rust_host::geometry::fluid_surface::{Surface,received_skin,rotated};

pub(super) struct MeshProbe {
    center: V,
    triangles: Vec<[V; 3]>,
}

impl MeshProbe {
    pub(super) fn touches_shell(&self,shell:&PoolMesh) -> Option<bool> {
        part_queries::shell_contact(&shell.faces,part_queries::ShellProbe::Mesh(self.center,&self.triangles))
    }

    pub(super) fn new(
        w: &crate::rust_host::world::World,
        id: &str,
        center: V,
        rotation: [f64; 9],
        half: V,
        cost: u64,
    ) -> Option<Self> {
        let fits=|count:usize| cost.max(1).saturating_mul(count as u64)<=16384;
        let triangles = if let Some(surface)=Surface::new(w,id,rotation,half) {
            if !fits(surface.triangles.len()) {return None;}
            surface.triangles.iter().map(|tri| surface.triangle(tri)).collect::<Option<_>>()?
        } else {
            let skin=received_skin(w,id,scale3(half,2.))?;
            let faces=skin.faces.as_deref()?;
            if !fits(faces.len()) {return None;}
            rotated(faces,rotation).collect::<Option<_>>()?
        };
        Some(Self { center, triangles })
    }

    pub(super) fn in_shell(&self, shell:&PoolMesh, omega:Option<V>) -> Option<Immersion> {
        mesh_shell(self.center,self.triangles.iter().copied(),shell,omega)
    }

    pub(super) fn plane(&self, normal: V, height: f64, top: f64, omega: Option<V>) -> Option<Immersion> {
        mesh_plane(self.center, self.triangles.iter().copied(), normal, height, top, omega)
    }
}

pub(super) fn mesh_shell(center:V, triangles:impl ExactSizeIterator<Item=[V;3]>,
    shell:&PoolMesh, omega:Option<V>) -> Option<Immersion> {
    if triangles.len().checked_mul(shell.faces.len())? > 16384 { return None; }
    let mut cut = Cut::with_spin(omega);
    let mut total = 0.;
    let mut flux = 0.;
    for triangle in triangles {
        let body = Cone::new(triangle);
        if let Some(body) = &body { total += body.triple/6.; }
        for &face in &shell.faces {
            let Some(water) = Cone::new(face.map(|p|sub3(p,center))) else { continue };
            let sign = shell.winding*water.triple.signum();
            if let Some(body) = &body {
                water.add_water(&mut cut,&body.planes,sign*body.triple.signum());
            }
            // A face through the apex contributes no volume but still
            // changes the vertical flux. Preserve its original winding.
            let mut poly = [[0.;3];10];
            poly[..3].copy_from_slice(&triangle);
            let n = Cut::clip(&mut poly,3,&water.planes);
            if n<3 { continue; }
            for pair in poly[1..n].windows(2) {
                let area = cross(sub3(pair[0],poly[0]),sub3(pair[1],poly[0]));
                flux += sign*area[1]*0.5;
                cut.tetra(poly[0],pair[0],pair[1],sign*dot3(poly[0],area)/6.);
            }
        }
    }
    cut.slope = -flux;
    let mut wet = mesh_result(cut,center,total)?;
    wet.shape_clipped = true;
    if wet.fraction>=1.-1e-12 { wet.fraction=1.; wet.gradient=0.; }
    Some(wet)
}

// Place the integration origin on the shore plane. The closing cap
// then has zero tetrahedral volume, and its area is the negative
// projected area of the remaining oriented surface.
pub(super) fn mesh_plane(center: V, triangles: impl Iterator<Item=[V;3]>, normal: V,
    height: f64, top: f64, omega: Option<V>) -> Option<Immersion> {
    let origin = scale3(normal, height);
    let mut cut = Cut::with_spin(omega);
    let mut total = 0.;
    let mut nearest = f64::INFINITY;
    let mut farthest = f64::NEG_INFINITY;
    let mut rim = f64::NEG_INFINITY;
    for tri in triangles {
        for p in tri {
            let d = dot3(p, normal);
            nearest = nearest.min(d);
            farthest = farthest.max(d);
            rim = rim.max(p[0]*normal[0] + p[2]*normal[2]);
        }
        let [a,b,c] = tri.map(|p| sub3(p, origin));
        total += dot3(a, cross(b, c)) / 6.;
        let mut poly = [[0.;3];10];
        poly[..3].copy_from_slice(&[a,b,c]);
        let n = Cut::clip(&mut poly, 3, &[(normal,0.)]);
        if n < 3 { continue; }
        for pair in poly[1..n].windows(2) {
            let [a,b,c] = [poly[0],pair[0],pair[1]];
            let area = cross(sub3(b,a), sub3(c,a));
            cut.slope -= 0.5 * dot3(area,normal) * normal[1];
            cut.tetra(a,b,c,dot3(a,area)/6.);
        }
    }
    let mut wet = mesh_result(cut, add3(center,origin), total)?;
    wet.shape_clipped = true;
    wet.touches = nearest <= height + 1e-7;
    wet.submerged = farthest <= height && rim + (top-center[1])*normal[1]
        + CELL_SIZE*normal[1].max(0.) <= height;
    if farthest <= height { wet.gradient = 0.; }
    Some(wet)
}

impl MeshProbe {
    pub(super) fn overhead(&self, top: f64, visit: impl FnOnce(&mut dyn FnMut(V, V, f64))) -> bool {
        // Coverage must hold for every projected face. Overlapping layers
        // count equally on both sides of the comparison, so no polygon
        // union is needed and a vertical through-hole stays empty.
        covered_projection(self.center, top, visit, |limits| {
            let mut area = 0.;
            for tri in &self.triangles {
                let mut poly = [[0.; 3]; 10];
                poly[..3].copy_from_slice(tri);
                let n = Cut::clip(&mut poly, 3, limits);
                area += projected_area(&poly[..n]);
            }
            area
        })
    }

    pub(super) fn touches(&self, a: V, b: V, work: &mut usize) -> bool {
        let cell = Bounds::cell(sub3(a, self.center), sub3(b, self.center));
        // Triangle-box separating axes include the face normals and all
        // edge cross products. Equality is contact, even at zero volume.
        for tri in &self.triangles {
            let points = tri.map(|p| sub3(p, cell.center));
            let separate = |axis: V| {
                let radius = dot3(axis.map(f64::abs), cell.half) + 1e-9 * length3(axis);
                let d = points.map(|p| dot3(p, axis));
                d.iter().all(|&v| v > radius) || d.iter().all(|&v| v < -radius)
            };
            if WORLD.into_iter().any(separate) {
                continue;
            }
            let [p, q, r] = points;
            let edges = [sub3(q, p), sub3(r, q), sub3(p, r)];
            if separate(cross(edges[0], edges[1])) {
                continue;
            }
            if !edges
                .into_iter()
                .any(|e| WORLD.into_iter().any(|axis| separate(cross(e, axis))))
            {
                return true;
            }
        }
        // A cell entirely inside a solid never intersects its surface.
        crate::rust_host::geometry::mesh_contains(&self.triangles, cell.center, work)
            .unwrap_or(true)
    }
}

// Each oriented triangle spans a signed tetrahedron with the part origin.
// Intersect those solids with each cell; negative terms remove cavities.
pub(super) fn mesh(
    w: &crate::rust_host::world::World,
    id: &str,
    center: V,
    rotation: [f64; 9],
    half: V,
    omega: Option<V>,
    visit: impl FnOnce(&mut dyn FnMut(V, V, f64)),
) -> Option<Immersion> {
    if let Some(surface)=Surface::new(w,id,rotation,half) {
        return integrate(center, surface.triangles.iter().map(|tri|surface.triangle(tri)), omega, visit);
    }
    let skin=received_skin(w,id,scale3(half,2.))?;
    integrate(center,rotated(skin.faces.as_deref()?,rotation),omega,visit)
}

// Visit a bounded number of raw slabs before charging the more expensive
// tetrahedron intersections. Preserve signed snapshot edits and dry gaps.
pub(super) fn slab_budget(faces: usize) -> usize {
    (16384 / faces.max(1)).max(512)
}

pub(super) type Slab = (V,V,f64);

// Subtract whole edited cell footprints before adding back their liquid.
// Each intersecting box leaves at most two disjoint strips per axis.
pub(super) fn replace_slabs(
    water: Vec<Slab>,
    mut edits: Vec<Slab>,
    mut liquid: Vec<Slab>,
) -> Option<Vec<Slab>> {
    merge_slabs(&mut edits, 1);
    liquid.extend(subtract_slabs(water, &mut edits)?);
    merge_slabs(&mut liquid, 1);
    Some(liquid)
}

// For additive pools the edit mask is the incoming water itself. Borrow
// the merged regions while cutting, then reuse their allocation for output.
pub(super) fn union_slabs(water: Vec<Slab>, mut incoming: Vec<Slab>) -> Option<Vec<Slab>> {
    merge_slabs(&mut incoming, 1);
    if water.is_empty() { return Some(incoming); }
    let remaining = subtract_slabs(water, &mut incoming)?;
    if !remaining.is_empty() {
        incoming.extend(remaining);
        merge_slabs(&mut incoming, 1);
    }
    Some(incoming)
}

fn subtract_slabs(mut water: Vec<Slab>, edits: &mut [Slab]) -> Option<Vec<Slab>> {
    merge_slabs(&mut water, 1);
    let mut next = Vec::new();
    let mut work = 32768usize;
    // For large walks sweep along the axis with the narrowest relative
    // edit spans. A fragment can only shrink, so once its upper edge is
    // behind the sweep it cannot intersect a later edit.
    let mut pending = Vec::new();
    let mut finished = Vec::new();
    let sweep = water.len().saturating_mul(edits.len()) > 4096;
    let mut axis = 0;
    if sweep {
        if water.len() > 8192 { return None; }
        let mut best = 0.;
        for i in 0..3 {
            let mut lo = f64::INFINITY;
            let mut hi = f64::NEG_INFINITY;
            let mut span = 0.;
            for &(a,b,_) in edits.iter() {
                lo = lo.min(a[i]);
                hi = hi.max(b[i]);
                span += b[i] - a[i];
            }
            let score = (hi - lo) / span;
            if score > best { best = score; axis = i; }
        }
        edits.sort_unstable_by(|a,b| a.0[axis].total_cmp(&b.0[axis]));
        water.sort_unstable_by(|a,b| b.0[axis].total_cmp(&a.0[axis]));
        pending = std::mem::take(&mut water);
    }
    for (index, &(min, max, _)) in edits.iter().enumerate() {
        if sweep {
            // Lower edges advance monotonically, but the upper edge can
            // retreat after a wide layer. Defer distant fragments again
            // instead of charging them against every subsequent strip.
            if index > 0 && max[axis] < edits[index-1].1[axis] {
                let before = pending.len();
                water.retain(|s| {
                    if s.0[axis] < max[axis] { return true; }
                    pending.push(*s);
                    false
                });
                if pending.len() != before {
                    // The old prefix is already sorted. Only fragments
                    // reaching past the previous edge can overlap it.
                    let farthest = pending[before..].iter()
                        .map(|s| s.0[axis]).fold(f64::NEG_INFINITY, f64::max);
                    let start = pending[..before].partition_point(|s| s.0[axis] > farthest);
                    pending[start..].sort_unstable_by(|a,b| b.0[axis].total_cmp(&a.0[axis]));
                }
            }
            while pending.last().is_some_and(|s| s.0[axis] < max[axis]) {
                water.push(pending.pop().unwrap());
            }
        }
        work = work.checked_sub(water.len())?;
        for (mut a, mut b, sign) in water.drain(..) {
            if sweep && b[axis] <= min[axis] {
                finished.push((a,b,sign));
                continue;
            }
            if (0..3).any(|i| b[i] <= min[i] || a[i] >= max[i]) {
                next.push((a, b, sign));
                continue;
            }
            for i in 0..3 {
                if a[i] < min[i] {
                    let mut end = b;
                    end[i] = min[i];
                    next.push((a, end, sign));
                    a[i] = min[i];
                }
                if b[i] > max[i] {
                    let mut start = a;
                    start[i] = max[i];
                    next.push((start, b, sign));
                    b[i] = max[i];
                }
            }
        }
        if next.len() + finished.len() + pending.len() > 8192 {
            return None;
        }
        std::mem::swap(&mut water, &mut next);
        if water.is_empty() && pending.is_empty() {
            break;
        }
    }
    if sweep {
        pending.extend(finished);
        pending.extend(water);
        return Some(pending);
    }
    Some(water)
}

#[test]
fn alternating_water_widths_preserve_split_fragments() {
    let water: Vec<_> = (0..240).map(|i| {
        let x = i as f64 * 4.;
        ([x,0.,0.], [x+3.,2.,1.], 1.)
    }).collect();
    let mut edits = Vec::new();
    for i in 0..40 {
        let x = i as f64 * 24.;
        edits.push(([x,1.,0.], [x+18.,2.,1.], 1.));
        edits.push(([x+1.,0.,0.], [x+2.,1.,1.], 1.));
        edits.push(([x+18.,0.,0.], [x+19.,1.,1.], 1.));
    }
    let remaining = subtract_slabs(water, &mut edits).unwrap();
    for x in 0..960 {
        for y in 0..2 {
            let p = [x as f64+0.5, y as f64+0.5, 0.5];
            let count = remaining.iter().filter(|(a,b,_)|
                (0..3).all(|i| a[i] <= p[i] && p[i] < b[i])).count();
            let cut = if y == 1 { x%24 < 18 } else { matches!(x%24, 1 | 18) };
            assert_eq!(count, usize::from(x%4 < 3 && !cut), "at {p:?}");
        }
    }
}

#[test]
fn wide_water_layer_does_not_exhaust_the_strip_sweep() {
    for reverse in [false, true] {
        let mut pool = OwnedPool::default();
        for shift in if reverse { [0.5, 0.] } else { [0., 0.5] } {
            let mut runs: Vec<_> = (0..300).map(|i| {
                let x = 2. * i as f64 + shift;
                ([x,0.,0.], [x+1.,1.,1.])
            }).collect();
            if shift != 0. {
                runs.push(([-1.,1.,0.], [601.,2.,1.]));
            }
            pool.add_grid(runs);
        }
        let wet = pool.owned(&Default::default(), 1, [300.,1.,0.5], &IDENTITY_ROT,
            [600.,2.,1.], None, None).expect("wide layer lost map water");
        // A full upper layer over a lower layer with 75% coverage.
        assert!((wet.fraction - 0.875).abs() < 1e-10);
        assert!((wet.center[1] - 15./14.).abs() < 1e-10);
    }
}

#[test]
fn dense_water_strips_preserve_buoyancy_across_overlapping_grids() {
    for axis in [0, 2] {
        for reverse in [false, true] {
            let mut pool = OwnedPool::default();
            for shift in if reverse { [0.5, 0.] } else { [0., 0.5] } {
                pool.add_grid((0..200).map(|i| {
                    let mut lo = [0.; 3];
                    lo[axis] = 2. * i as f64 + shift;
                    (lo, add3(lo, [1.; 3]))
                }).collect());
            }
            let mut center = [0.5; 3];
            center[axis] = 200.;
            let mut size = [1.; 3];
            size[axis] = 400.;
            let wet = pool.owned(&Default::default(), 1, center, &IDENTITY_ROT, size,
                None, Some([0., 1., 0.])).expect("sparse overlap lost map water");
            center[axis] -= 0.25;
            assert!((wet.fraction - 0.75).abs() < 1e-10);
            assert!(length3(sub3(wet.center, center)) < 1e-9);
            assert!(wet.spin_load.unwrap()[1] > 0.);
        }
    }
}

#[test]
fn additive_water_preserves_volume_and_reuses_the_first_pool() {
    let incoming = vec![([1.;3], [2.,3.,3.], 1.), ([2.,1.,1.], [3.;3], 1.)];
    let allocation = incoming.as_ptr();
    let first = union_slabs(Vec::new(), incoming).unwrap();
    assert_eq!(first.as_ptr(), allocation);
    assert_eq!(first, vec![([1.;3], [3.;3], 1.)]);
    let combined = union_slabs(vec![([0.;3], [2.;3], 1.)], first).unwrap();
    let volume = |slabs: &[Slab]| slabs.iter().map(|&(a,b,s)|
        s * sub3(b,a).into_iter().product::<f64>()).sum::<f64>();
    assert_eq!(volume(&combined), 15.);
    let repeated = union_slabs(combined, vec![([1.;3], [3.;3], 1.)]).unwrap();
    assert_eq!(volume(&repeated), 15.);
}

#[test]
fn water_partial_refill_preserves_disjoint_snapshot_remainders() {
    let slabs = replace_slabs(
        vec![([0.; 3], [6.; 3], 1.)],
        vec![([1.; 3], [5.; 3], 1.)],
        vec![([1.; 3], [5., 3., 5.], 1.)],
    )
    .unwrap();
    for x in 0..6 {
        for y in 0..6 {
            for z in 0..6 {
                let p = [x, y, z].map(|v| f64::from(v) + 0.5);
                let count = slabs
                    .iter()
                    .filter(|(a, b, _)| (0..3).all(|i| a[i] <= p[i] && p[i] < b[i]))
                    .count();
                let dry = (1..5).contains(&x) && (3..5).contains(&y) && (1..5).contains(&z);
                assert_eq!(count, usize::from(!dry), "at {p:?}");
            }
        }
    }
}

pub(super) fn merge_slabs(slabs: &mut Vec<Slab>, limit: usize) {
    // Joining along Z can make previously staggered X sections identical.
    // Revisit only invalidated axes. Bound the extra sorting work even
    // when a staircase of edits exposes just one new join per pass.
    let mut dirty = 0b111u8;
    let mut budget = slabs.len().saturating_mul(6);
    // Finish the original X/Y/Z pass before spending work on retries.
    for axis in (0usize..3).cycle() {
        if dirty == 0 || slabs.len() <= limit || slabs.len() > budget { break; }
        if dirty & (1 << axis) == 0 { continue; }
        dirty &= !(1 << axis);
        let before = slabs.len();
        budget -= before;
        let u = (axis+1)%3;
        let v = (axis+2)%3;
        let section = |&(lo,hi,sign): &Slab| [sign,lo[u],hi[u],lo[v],hi[v]];
        slabs.sort_unstable_by(|a,b| section(a).partial_cmp(&section(b))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0[axis].total_cmp(&b.0[axis])));
        slabs.dedup_by(|next,prev| {
            if prev.1[axis] != next.0[axis] || section(prev) != section(next) {
                return false;
            }
            prev.1[axis] = next.1[axis];
            true
        });
        if slabs.len() < before {
            dirty |= 0b111 & !(1 << axis);
        }
    }
}

pub(super) fn integrate(
    center: V,
    triangles: impl ExactSizeIterator<Item=Option<[V;3]>>,
    omega: Option<V>,
    visit: impl FnOnce(&mut dyn FnMut(V, V, f64)),
) -> Option<Immersion> {
    integrate_complete(center, triangles, omega, |add| {
        visit(add);
        Some(())
    })
}

// A truncated terrain walk must stop before clipping any triangles.
pub(super) fn integrate_complete(
    center: V,
    triangles: impl ExactSizeIterator<Item=Option<[V;3]>>,
    omega: Option<V>,
    visit: impl FnOnce(&mut dyn FnMut(V, V, f64)) -> Option<()>,
) -> Option<Immersion> {
    let mut slabs = Vec::new();
    let mut first = None;
    let mut cells = Vec::new();
    let prepare = |a,b,sign| {
        let cell = Bounds::cell(sub3(a, center), sub3(b, center));
        let corners = cell.corners();
        (corners, cell.planes(&corners), sign)
    };
    // Bound work for dense meshes and large snapshot/local edit overlaps.
    const MAX_CLIPS: usize = 16384;
    let limit = MAX_CLIPS / triangles.len().max(1);
    let budget = slab_budget(triangles.len());
    visit(&mut |a, b, sign| {
        if (0..3).all(|i| b[i] > a[i]) {
            // Small surfaces already accept the whole visit budget. Avoid
            // a second buffer there, and on the common single-slab path.
            if budget == limit {
                if cells.len() <= limit { cells.push(prepare(a,b,sign)); }
            } else if first.is_none() && slabs.is_empty() {
                first = Some((a,b,sign));
            } else if slabs.len() <= budget {
                slabs.extend(first.take());
                slabs.push((a,b,sign));
            }
        }
    })?;
    // Small surfaces store one extra cell as an overflow marker, never
    // integrate that truncated prefix even if it fits the AABB budget.
    if slabs.len() > budget || cells.len() > limit { return None; }
    merge_slabs(&mut slabs,limit);
    // A sparse shoreline can exceed the Cartesian product limit while
    // touching very few tetrahedra. Bound the cheap AABB checks separately
    // and charge only possible intersections against the clipping budget.
    let max_checks = 4 * MAX_CLIPS / triangles.len().max(1);
    if slabs.len() > max_checks { return None; }
    if let Some((a,b,sign)) = first { cells.push(prepare(a,b,sign)); }
    cells.extend(slabs.into_iter().map(|(a,b,sign)| prepare(a,b,sign)));
    if cells.is_empty() {
        return Some(Immersion::default());
    }
    if limit == 0 || cells.len() > max_checks { return None; }
    let mut total = 0.;
    let mut cut = Cut::with_spin(omega);
    let mut remaining = MAX_CLIPS;
    for tri in triangles {
        let [a, b, c] = tri?;
        let dv = dot3(a, cross(b, c)) / 6.;
        // Faces through the origin have zero signed volume. Rotation
        // roundoff can leave a tiny triple product even if two vertices
        // are exactly opposite, making a side normal undefined.
        let scale = length3(a) * length3(b) * length3(c);
        if dv.abs() <= 8. * f64::EPSILON * scale {
            continue;
        }
        total += dv;
        let points = [[0.; 3], a, b, c];
        let faces = [[1, 2, 3], [0, 3, 2], [0, 1, 3], [0, 2, 1]];
        let planes = faces.map(|face| {
            let [p, q, r] = face.map(|i| points[i]);
            let n = cross(sub3(q, p), sub3(r, p));
            let normal = scale3(n, dv.signum() / length3(n));
            (normal, dot3(normal, p))
        });
        let low = std::array::from_fn::<_, 3, _>(|i| a[i].min(b[i]).min(c[i]).min(0.));
        let high = std::array::from_fn::<_, 3, _>(|i| a[i].max(b[i]).max(c[i]).max(0.));
        for (corners, limits, weight) in &cells {
            if (0..3).any(|i| high[i] <= corners[0][i] || low[i] >= corners[7][i]) {
                continue;
            }
            remaining = remaining.checked_sub(1)?;
            let sign = weight * dv.signum();
            for (face, (normal, _)) in faces.iter().zip(planes) {
                let mut poly = [[0.; 3]; 10];
                poly[..3].copy_from_slice(&face.map(|i| points[i]));
                cut.face(poly, 3, normal, limits, sign, false);
            }
            for (face, &(normal, _)) in Bounds::BOX_FACES.iter().zip(limits) {
                let mut poly = [[0.; 3]; 10];
                poly[..4].copy_from_slice(&face.map(|i| corners[i]));
                cut.face(poly, 4, normal, &planes, sign, true);
            }
        }
    }
    mesh_result(cut, center, total)
}

fn mesh_result(mut cut: Cut, center: V, total: f64) -> Option<Immersion> {
    if total == 0. || !total.is_finite() || !cut.volume.is_finite()
        || !cut.moment.iter().all(|v| v.is_finite()) || !cut.slope.is_finite() {
        return None;
    }
    cut.volume *= total.signum();
    cut.load = scale3(cut.load, total.signum());
    cut.moment = scale3(cut.moment, total.signum());
    cut.slope *= total.signum();
    Some(cut.result(center, total.abs()))
}

#[test]
fn uniform_water_bounds_respect_cavities_and_crossing_faces() {
    let mut pool = PoolMesh {
        low:[-10.;3], high:[10.;3], winding:1., drained:vec![], index:vec![], faces:vec![],
    };
    for radius in [10.,2.] {
        let points = Bounds::cell([-radius;3],[radius;3]).corners();
        for face in Bounds::BOX_FACES {
            let [a,b,c,d] = face.map(|i|points[i]);
            if radius==10. { pool.faces.extend([[a,b,c],[a,c,d]]); }
            else { pool.faces.extend([[a,c,b],[a,d,c]]); }
        }
    }
    let region = |p:V|pool.boundary(p,sub3(p,[0.5;3]),add3(p,[0.5;3]));
    assert!(matches!(region([0.;3]),Boundary::Uniform(false)));
    assert!(matches!(region([0.,-5.,0.]),Boundary::Uniform(true)));
    assert!(matches!(region([0.,2.,0.]),Boundary::Plane(_, _)));
    assert!(matches!(region([2.,2.,0.]),Boundary::Multiple));
}

#[test]
fn shoreline_corners_match_box_intersections_in_both_windings() {
    let lo = [-2.,-3.,-4.];
    let hi = [2.,3.,4.];
    let corners = Bounds::cell(lo,hi).corners();
    let mut shell = PoolMesh {
        low:lo, high:hi, winding:1., drained:vec![], index:vec![],
        faces:Bounds::BOX_FACES.into_iter().flat_map(|face| {
            let [a,b,c,d] = face.map(|i| corners[i]);
            [[a,b,c],[a,c,d]]
        }).collect(),
    };
    let omega = Some([1.,-2.,3.]);
    for _ in 0..2 {
        for offset in [[0.;3],[-0.4,0.2,-0.1],[0.5,-0.2,0.4],[-0.8,-0.7,0.1],[0.9,0.9,0.]] {
            let radius = 1.5;
            let center = add3(hi,scale3(offset,radius));
            let mut reference = sphere::Cut::default();
            reference.omega = omega;
            reference.add(center,radius,lo,hi,1.);
            let expected = reference.finish(center,radius);
            let wet = sphere::shell(&shell,center,radius,omega).unwrap();
            assert!((wet.fraction-expected.fraction).abs()<2e-5,"{offset:?} {wet:?} {expected:?}");
            assert!((wet.gradient-expected.gradient).abs()<1e-10,"{offset:?} {wet:?} {expected:?}");
            if expected.fraction==0. { continue; }
            assert!(length3(sub3(wet.center,expected.center))<0.0001,"{offset:?} {wet:?} {expected:?}");
            assert!(length3(sub3(wet.spin_load.unwrap(),expected.spin_load.unwrap()))<0.0005,
                "{offset:?} {wet:?} {expected:?}");
        }
        for i in 0..20 {
            let (s,c) = (i as f64 * 0.31).sin_cos();
            let body = Bounds {
                center:[2.+s,3.-c,3.7], half:[1.,0.9,0.9], shape:2,
                axes:[[c,s,0.],[-s,c,0.],[0.,0.,1.]],
            };
            let mut reference = CylinderCut {omega,..Default::default()};
            tilted::add(&mut reference,body,lo,hi,1.);
            let expected=reference.finish(body.center);
            let wet=tilted::shell(&shell,body.center,body.axes[0],1.,0.9,omega).unwrap();
            assert!((wet.fraction-expected.fraction).abs()<1e-6,"{i} {wet:?} {expected:?}");
            if expected.fraction<1e-5 {continue;}
            assert!((wet.gradient-expected.gradient).abs()<1e-5,"{i} {wet:?} {expected:?}");
            assert!(length3(sub3(wet.center,expected.center))<1e-5,"{i} {wet:?} {expected:?}");
            assert!(length3(sub3(wet.spin_load.unwrap(),expected.spin_load.unwrap()))<1e-4,"{i} {wet:?} {expected:?}");
        }
        for shape in [1,3,4] {
            for i in 0..20 {
                let (s,c) = (i as f64 * 0.31).sin_cos();
                let body = Bounds {
                    center:[2.+s,3.-c,3.7], half:[1.,1.3,0.9], shape,
                    axes:[[c,s,0.],[-s,c,0.],[0.,0.,1.]],
                };
                let mut reference = Cut::with_spin(omega);
                reference.add(body,lo,hi,1.);
                let expected = reference.finish(body);
                let wet = body.in_shell(&shell,omega).unwrap();
                let points = Bounds {center:[0.;3],..body}.corners();
                let mut triangles = Vec::new();
                for face in body.faces() {
                    let [a,b,c,d] = face.map(|j| points[j]);
                    triangles.push([a,b,c]);
                    if c!=d { triangles.push([a,c,d]); }
                }
                let mesh = mesh_shell(body.center,triangles.into_iter(),&shell,omega).unwrap();
                for wet in [wet,mesh] {
                    assert!((wet.fraction-expected.fraction).abs()<1e-10,"{body:?} {wet:?} {expected:?}");
                    if expected.fraction<1e-7 { continue; }
                    assert!((wet.gradient-expected.gradient).abs()<1e-9,"{body:?} {wet:?} {expected:?}");
                    assert!(length3(sub3(wet.center,expected.center))<1e-8);
                    assert!(length3(sub3(wet.spin_load.unwrap(),expected.spin_load.unwrap()))<1e-8);
                }
            }
        }
        for tri in &mut shell.faces { tri.swap(1,2); }
        shell.winding *= -1.;
    }
}

#[test]
fn mixed_pool_projected_mesh_gap_needs_no_water() {
    let body=Bounds::cell([-3.,-1.,-1.],[3.,1.,1.]);
    let mesh=FixedGeometry::from_hulls([-2.,2.].map(|x|
        Bounds::cell([x-1.,-1.,-1.],[x+1.,1.,1.]).corners().to_vec()).to_vec());
    let low=[-4.,-2.,-2.];
    let high=[-0.5,6.,2.];
    let points=Bounds::cell(low,high).corners();
    let mut shore=PoolMesh {low,high,winding:1.,faces:vec![],index:vec![],drained:vec![]};
    for face in Bounds::BOX_FACES {
        let [a,b,c,d]=face.map(|i|points[i]);
        shore.faces.extend([[a,b,c],[a,c,d]]);
    }
    for x in [0.5,1.1] {
        let slabs=[([x,-2.,-2.],[4.,6.,2.],1.)];
        assert_eq!(body.shell_overhead(Some(&mesh),1.,&shore,&slabs,body.half),Some(x<1.));
        assert_eq!(body.shell_overhead(None,1.,&shore,&slabs,body.half),Some(false));
    }
}

#[test]
fn mesh_water_plane_preserves_spin_gradient_and_reversed_winding() {
    let mesh = crate::rust_host::geometry::FixedGeometry::from_hulls(vec![
        (0..8).map(|i| std::array::from_fn(|j| if i & (1<<j) == 0 { -1. } else { 1. })).collect()
    ]);
    let mut probe = MeshProbe {
        center: [1e6, 3., -1e6],
        triangles: mesh.water_faces().unwrap().to_vec(),
    };
    for _ in 0..2 {
        let wet = probe.plane(WORLD[1], 0., 4., Some([1.,2.,3.])).unwrap();
        assert!((wet.fraction-0.5).abs() < 1e-12);
        assert!((wet.gradient-0.5).abs() < 1e-12);
        assert_eq!(wet.center, [1e6,2.5,-1e6]);
        // The submerged box is 2 x 1 x 2, centered at y = 2.5.
        assert!(length3(sub3(wet.spin_load.unwrap(), [5./12.,4./3.,1.25])) < 1e-12);
        let wall = probe.plane(WORLD[0], -1., 4., None).unwrap();
        assert!(wall.touches && wall.fraction == 0. && wall.gradient == 0.);
        assert!(!probe.plane(WORLD[1], 4.99, 4., None).unwrap().submerged);
        assert!(probe.plane(WORLD[1], 5., 4., None).unwrap().submerged);
        for tri in &mut probe.triangles { tri.swap(1,2); }
    }
}

#[test]
fn staggered_water_columns_match_one_pool_for_dense_meshes() {
    let mesh = FixedGeometry::from_hulls(vec![
        (0..8).map(|i| std::array::from_fn(|j| if i & (1<<j) == 0 { -1. } else { 1. })).collect()
    ]);
    let faces = mesh.water_faces().unwrap();
    // Subdivide each triangle without changing its winding or volume.
    let mut triangles = faces.to_vec();
    for _ in 0..3 {
        triangles = triangles.into_iter().flat_map(|[a,b,c]| {
            let ab = scale3(add3(a,b),0.5);
            let bc = scale3(add3(b,c),0.5);
            let ca = scale3(add3(c,a),0.5);
            [[a,ab,ca],[ab,b,bc],[ca,bc,c],[ab,bc,ca]]
        }).collect();
    }
    let sample = |split: bool| integrate([0.;3], triangles.iter().copied().map(Some),
        Some([1.,2.,3.]), |add| {
            if !split { return add([-1.;3], [1.,0.,1.], 1.); }
            for i in 0..160 {
                let x = |j| j as f64 / 80. - 1.;
                let z = if i%2 == 0 { -0.25 } else { 0.25 };
                add([x(i),-1.,-1.], [x(i+1),0.,z], 1.);
                add([x(i),-1.,z], [x(i+1),0.,1.], 1.);
            }
        }).unwrap();
    let whole = sample(false);
    let split = sample(true);
    assert!((split.fraction - 0.5).abs() < 1e-10);
    assert!(length3(sub3(split.center, whole.center)) < 1e-10);
    assert!((split.gradient - whole.gradient).abs() < 1e-10);
    assert!(length3(sub3(split.spin_load.unwrap(),whole.spin_load.unwrap())) < 1e-10);
}

#[test]
fn mesh_water_rejects_truncated_and_dense_intersections() {
    let mesh = crate::rust_host::geometry::FixedGeometry::from_hulls(vec![
        (0..8).map(|i| std::array::from_fn(|j| if i & (1<<j) == 0 { -1. } else { 1. })).collect()
    ]);
    let faces = mesh.water_faces().unwrap();
    // The extra (dry) cells must not turn overflow into a partial result.
    let partial = integrate([0.;3],faces.iter().copied().map(Some),None,|add| {
        add([-2.;3],[2.;3],1.);
        for i in 0..slab_budget(faces.len())+1 {
            let x = 4.+i as f64;
            add([x,0.,0.],[x+1.,1.,1.],1.);
        }
    });
    assert!(partial.is_none());
    // All pairs overlap. The AABB budget allows them but the clipping
    // limit must still reject the result.
    let repeated = (0..faces.len()*16).map(|i| Some(faces[i%faces.len()]));
    let dense = integrate([0.;3],repeated,None,|add| {
        for _ in 0..100 { add([-2.;3],[2.;3],1.); }
    });
    assert!(dense.is_none());
}

#[test]
fn sparse_water_clips_only_intersecting_mesh_sections() {
    // 128 separate two-stud cubes, every eighth one submerged. The full
    // face/slab product exceeds the budget but most pairs are disjoint.
    let parts = (0..128).map(|i| {
        (0..8).map(|j| [
            4.*(i as f64-63.5)+if j&1==0 {-1.} else {1.},
            if j&2==0 {-1.} else {1.}, if j&4==0 {-1.} else {1.}
        ]).collect()
    }).collect();
    let mesh = crate::rust_host::geometry::FixedGeometry::from_hulls(parts);
    let faces = mesh.water_faces().unwrap();
    assert!(faces.len()*16 > 16384);
    let wet = integrate([0.;3],faces.iter().copied().map(Some),Some([1.;3]),|add| {
        for i in 0..16 {
            let x = 32.*i as f64 - 256.;
            add([x,-2.,-2.],[x+4.,2.,2.],1.);
        }
    }).unwrap();
    assert!((wet.fraction-0.125).abs()<1e-9,"{wet:?}");
    assert!(length3(sub3(wet.center,[-14.,0.,0.]))<1e-8);
    let variance = 32.*32.*(16.*16.-1.)/12.;
    let spin = [2./3.,2./3.+variance,2./3.+variance];
    assert!(length3(sub3(wet.spin_load.unwrap(),spin))<1e-6);
}

#[test]
fn fragmented_water_preserves_mesh_displacement_and_spin() {
    let parts=(0..128).map(|i| {
        (0..8).map(|j| [
            4.*(i as f64-63.5)+if j&1==0 {-1.} else {1.},
            if j&2==0 {-1.} else {1.}, if j&4==0 {-1.} else {1.}
        ]).collect()
    }).collect();
    let mesh=crate::rust_host::geometry::FixedGeometry::from_hulls(parts);
    let faces=mesh.water_faces().unwrap();
    let sample=|split:bool| integrate([0.;3],faces.iter().copied().map(Some),Some([1.,2.,3.]),|add| {
        if split {
            for z in [-1.,0.] {
                for x in (0..64).rev() {
                    let x=x as f64*4.;
                    for y in [-1.,0.] {
                        add([x,y,z],[x+4.,y+1.,z+1.],1.);
                    }
                }
            }
        } else {
            add([0.,-1.,-1.],[256.,1.,1.],1.);
        }
        // A local edit removes a block from the positive snapshot.
        add([0.,-1.,-1.],[4.,1.,1.],-1.);
    }).unwrap();
    let reference=sample(false);
    let wet=sample(true);
    assert!((wet.fraction-63./128.).abs()<1e-9,"{wet:?}");
    assert!(length3(sub3(wet.center,reference.center))<1e-8);
    assert!(length3(sub3(wet.spin_load.unwrap(),reference.spin_load.unwrap()))<1e-7);
    assert!((wet.gradient-reference.gradient).abs()<1e-9);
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
            let omega = [0.6, -0.9, 1.3];
            let mut total = Cut::with_spin(Some(omega));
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
            let local = body.axes.map(|axis| dot3(axis, omega));
            let (_, tensor) = crate::rust_host::geometry::assembly_inertia::unit_primitive(
                scale3(body.half, 2.), shape.into()).unwrap();
            let expected = tensor.map(|row| dot3(row, local));
            let load = total.finish(body).spin_load.unwrap();
            assert!(length3(sub3(body.axes.map(|axis| dot3(axis, load)), expected)) < 1e-9);
        }
    }
}
