//! Read sparse edits and snapshot cells in-place. Water is not a solid contact.
//! Keep just two counters per terrain, not another map of voxel positions.
use super::*;

#[derive(Default)]
pub(super) struct Counts {
    liquid: u32,
    pure: u32,
}

impl Counts {
    pub(super) fn add(&mut self, v: Voxel) {
        self.liquid += u32::from(v.material == MATERIAL_WATER || v.liquid != 0);
        self.pure += u32::from(v.material == MATERIAL_WATER);
    }

    pub(super) fn remove(&mut self, v: Voxel) {
        self.liquid -= u32::from(v.material == MATERIAL_WATER || v.liquid != 0);
        self.pure -= u32::from(v.material == MATERIAL_WATER);
    }

    pub(super) fn only_water(&self, len: usize) -> bool {
        self.pure as usize == len
    }

    pub(super) fn replace_material(&mut self, voxel: &mut Voxel, material: i32) {
        self.remove(*voxel);
        voxel.material = material;
        self.add(*voxel);
    }
}

struct Lake<'a> {
    grid: SnapshotGrid<'a>,
    common: i64,
}

impl<'a> Lake<'a> {
    fn read(w: &'a world::World, id: &str) -> Option<Self> {
        let node = w.nodes.get(id)?;
        let data = node
            .local_overrides
            .get("CollisionGeometry")
            .or_else(|| node.properties.get("CollisionGeometry"))?;
        if data["kind"] != "voxel_grid" {
            return None;
        }
        let common = data
            .get("material")
            .and_then(|m| material_value(m).ok())
            .unwrap_or(256);
        let grid = snapshot_grid(data).ok()?;
        (grid.materials.is_some() || common == i64::from(MATERIAL_WATER))
            .then_some(Self { grid, common })
    }

    fn wet(&self, i: usize) -> bool {
        self.grid.occupancy[i].as_bool() == Some(true)
            && self
                .grid
                .materials
                .and_then(|m| material_value(&m[i]).ok())
                .unwrap_or(self.common)
                == i64::from(MATERIAL_WATER)
    }

    fn range(&self, low: [f64; 3], high: [f64; 3]) -> [std::ops::Range<usize>; 3] {
        let g = &self.grid;
        std::array::from_fn(|i| {
            let index = |v: f64| (v - g.origin[i]) / g.cell_size[i];
            (index(low[i]).floor() as usize).min(g.shape[i])
                ..(index(high[i]).ceil() as usize).min(g.shape[i])
        })
    }

    fn visit(&self, ranges: [std::ops::Range<usize>; 3], mut emit: impl FnMut([f64; 3], [f64; 3])) {
        let g = &self.grid;
        let [xs, ys, zs] = ranges;
        for x in xs {
            for y in ys.clone() {
                for z in zs.clone() {
                    if !self.wet((x * g.shape[1] + y) * g.shape[2] + z) {
                        continue;
                    }
                    let a =
                        std::array::from_fn(|i| g.origin[i] + [x, y, z][i] as f64 * g.cell_size[i]);
                    emit(a, std::array::from_fn(|i| a[i] + g.cell_size[i]));
                }
            }
        }
    }
}

pub(crate) fn present(ctx: &WorldRef, id: &str) -> bool {
    if with_grid(ctx, id, |grid| grid.is_some_and(|g| g.water.liquid > 0)) {
        return true;
    }
    let w = ctx.borrow();
    let Some(lake) = Lake::read(&w, id) else {
        return false;
    };
    // Avoid rescanning a dry snapshot on every frame.
    thread_local! {
        static LAST: RefCell<Option<(u64,String,u64,bool)>> = const { RefCell::new(None) };
    }
    let rev = world::get_property_revision(ctx, id, "CollisionGeometry").unwrap_or(0);
    LAST.with(|last| {
        let mut last = last.borrow_mut();
        if let Some((uid, key, r, wet)) = last.as_ref() {
            if *uid == w.uid && key == id && *r == rev {
                return *wet;
            }
        }
        let wet = (0..lake.grid.occupancy.len()).any(|i| lake.wet(i));
        *last = Some((w.uid, id.to_owned(), rev, wet));
        wet
    })
}

pub(crate) fn only_water(ctx: &WorldRef, id: &str) -> bool {
    with_grid(ctx, id, |grid| {
        // Snapshot solids already have their own static colliders.
        grid.is_none_or(|g| g.water.only_water(g.len()))
    })
}

#[derive(Default, Debug)]
pub(crate) struct Immersion {
    pub fraction: f64,
    /// Loss in immersed fraction per stud of upward travel.
    pub gradient: f64,
    pub center: [f64; 3],
    pub touches: bool,
    pub submerged: bool,
}

// Approximate the two channels by horizontal slabs. Solid comes first;
// liquid cannot fill more than the free space left by a mixed voxel.
fn layer(voxel: Voxel) -> Option<(f64, f64)> {
    let (base, amount) = if voxel.material == MATERIAL_WATER {
        (0, voxel.occupancy)
    } else {
        (voxel.occupancy, voxel.liquid.min(255 - voxel.occupancy))
    };
    let unit = CELL_SIZE / 255.;
    (amount != 0).then_some((f64::from(base) * unit, f64::from(base + amount) * unit))
}

// The sensor includes a touching face and needs a whole voxel above the
// body. The solver needs only volume and first moments, even at the surface.
pub(crate) fn sample(
    ctx: &WorldRef,
    id: &str,
    min: [f64; 3],
    max: [f64; 3],
    sensor: bool,
) -> Immersion {
    with_grid(ctx, id, |grid| {
        let w = ctx.borrow();
        let lake = Lake::read(&w, id);
        if lake.is_none() && !grid.is_some_and(|g| g.water.liquid > 0) {
            return Immersion::default();
        };
        let size: [f64; 3] = std::array::from_fn(|i| max[i] - min[i]);
        let total = size[0] * size[1] * size[2];
        if !total.is_finite() || !size.iter().all(|v| *v > 0.) {
            return Immersion::default();
        }
        let pad = if sensor { 1.0e-7 } else { 0. };
        let low = min.map(|v| v - pad);
        let mut high = max.map(|v| v + pad);
        if sensor {
            high[1] += CELL_SIZE;
        }
        let Some((lo, hi)) = aabb_cell_bounds(low, high) else {
            return Immersion::default();
        };
        let mut cost = u64::from(grid.is_some());
        if let Some(grid) = grid {
            for i in 0..3 {
                let first = lo[i].max(grid.bounds_min[i]);
                let last = hi[i].min(grid.bounds_max[i]);
                if last < first {
                    cost = 0;
                    break;
                }
                cost = cost.saturating_mul((i64::from(last) - i64::from(first) + 1) as u64);
            }
            cost = cost.min(grid.len() as u64);
        }
        let lake = lake.as_ref().and_then(|l| {
            let ranges = l.range(low, high);
            let n = ranges.iter().map(|r| r.len()).product::<usize>();
            cost += n as u64;
            (n > 0).then_some((l, ranges))
        });
        if !sensor && cost > 512 {
            return stratified(grid, lake.as_ref().map(|(l, _)| *l), min, size);
        }
        let mut wet = Immersion::default();
        let mut volume = 0.;
        let mut above = 0.;
        let mut contact = [0.; 2];
        let mut add = |a: [f64; 3], b: [f64; 3], sign: f64| {
            let x0 = min[0].max(a[0]);
            let x1 = max[0].min(b[0]);
            let z0 = min[2].max(a[2]);
            let z1 = max[2].min(b[2]);
            let y0 = min[1].max(a[1]);
            let y1 = max[1].min(b[1]);
            if x1 < x0 || z1 < z0 {
                return;
            }
            let area = sign * (x1 - x0) * (z1 - z0);
            if sensor {
                above += area * ((max[1] + CELL_SIZE).min(b[1]) - max[1].max(a[1])).max(0.);
            }
            if y1 >= y0 {
                // Include face-only contacts, but let local solid edits
                // cancel snapshot contact inside their footprint.
                if sensor {
                    contact[usize::from(sign < 0.)] += (b[0].min(max[0] + pad) - a[0].max(low[0]))
                        * (b[1].min(max[1] + pad) - a[1].max(low[1]))
                        * (b[2].min(max[2] + pad) - a[2].max(low[2]));
                }
                if !sensor && y1 > y0 {
                    if y0 == min[1] {
                        wet.gradient += area;
                    }
                    if y1 == max[1] {
                        wet.gradient -= area;
                    }
                }
                let part = area * (y1 - y0);
                volume += part;
                let mid = [x0 + x1, y0 + y1, z0 + z1];
                for (m, c) in wet.center.iter_mut().zip(mid) {
                    *m += c * 0.5 * part;
                }
            }
        };
        if let Some((l, ranges)) = &lake {
            l.visit(ranges.clone(), |a, b| add(a, b, 1.));
        }
        if let Some(grid) = grid {
            for_each_cell_in_grid_aabb(grid, low, high, |cell, voxel| {
                let [x, y, z] = cell.map(|n| f64::from(n) * CELL_SIZE);
                // A local cell replaces the snapshot within its footprint.
                if let Some((l, _)) = &lake {
                    let start = std::array::from_fn(|i| low[i].max([x, y, z][i]));
                    let end = std::array::from_fn(|i| high[i].min([x, y, z][i] + CELL_SIZE));
                    l.visit(l.range(start, end), |a, b| {
                        add(
                            std::array::from_fn(|i| a[i].max(start[i])),
                            std::array::from_fn(|i| b[i].min(end[i])),
                            -1.,
                        )
                    });
                }
                if let Some((base, top)) = layer(voxel) {
                    add(
                        [x, y + base, z],
                        [x + CELL_SIZE, y + top, z + CELL_SIZE],
                        1.,
                    );
                }
                true
            });
        }
        wet.touches = if sensor {
            contact[0] > contact[1] * (1. + 1e-12)
        } else {
            volume > 0.
        };
        if volume > 0. {
            wet.fraction = (volume / total).min(1.);
            wet.gradient = (wet.gradient / total).max(0.);
            wet.center = wet.center.map(|v| v / volume);
            wet.submerged = sensor
                && wet.fraction >= 1. - 1e-9
                && above >= size[0] * size[2] * CELL_SIZE * (1. - 1e-9);
        }
        wet
    })
}

// Split the vertical axis once for all 64 columns. Local edits and the
// snapshot may have different origins and pitches. Keep their boundaries
// (including the ends of the snapshot) so thin boards displace water
// continuously. Fall back to midpoint sampling for tall, complex columns.
const N: usize = 8;
fn vertical_cuts(
    grid: Option<&TerrainGrid>,
    lake: Option<&Lake>,
    bottom: f64,
    top: f64,
) -> Option<([f64; N + 1], usize)> {
    let mut cuts = [0.; N + 1];
    cuts[0] = bottom;
    cuts[1] = top;
    let mut count = 1;
    let mut split = |origin: f64, pitch: f64, limit: f64| {
        let first = ((bottom - origin) / pitch).floor() + 1.;
        let first = if limit.is_finite() {
            first.max(0.)
        } else {
            first
        };
        for i in 0..=N {
            let index = first + i as f64;
            let y = origin + index * pitch;
            if index > limit || y >= top {
                return Some(());
            }
            if y <= bottom {
                continue;
            }
            let slot = cuts[..=count].partition_point(|v| *v < y);
            if cuts[slot] == y {
                continue;
            }
            if count == N {
                return None;
            }
            cuts.copy_within(slot..=count, slot + 1);
            cuts[slot] = y;
            count += 1;
        }
        None
    };
    if grid.is_some() {
        split(0., CELL_SIZE, f64::INFINITY)?;
    }
    if let Some(l) = lake {
        split(
            l.grid.origin[1],
            l.grid.cell_size[1],
            l.grid.shape[1] as f64,
        )?;
    }
    Some((cuts, count))
}

// Bound the cost of a big raft to 512 samples.
fn stratified(
    grid: Option<&TerrainGrid>,
    lake: Option<&Lake>,
    min: [f64; 3],
    size: [f64; 3],
) -> Immersion {
    let point = |axis: usize, i: usize| min[axis] + size[axis] * (i as f64 + 0.5) / N as f64;
    let top = min[1] + size[1];
    let slices = vertical_cuts(grid, lake, min[1], top);
    let exact = slices.is_some();
    let (cuts, count) = slices.unwrap_or(([0.; N + 1], N));
    let mut depth = 0.;
    let mut slope = 0.;
    let mut center = [0.; 3];
    for ix in 0..N {
        for iz in 0..N {
            let x = point(0, ix);
            let z = point(2, iz);
            let cx = (x / CELL_SIZE).floor() as i32;
            let cz = (z / CELL_SIZE).floor() as i32;
            for iy in 0..count {
                let y = if exact {
                    (cuts[iy] + cuts[iy + 1]) * 0.5
                } else {
                    point(1, iy)
                };
                let cy = (y / CELL_SIZE).floor() as i32;
                let voxel = grid.and_then(|g| g.cells.get(&[cx, cy, cz])).copied();
                let (low, high) = if let Some(v) = voxel {
                    let Some((base, end)) = layer(v) else {
                        continue;
                    };
                    let origin = f64::from(cy) * CELL_SIZE;
                    (origin + base, origin + end)
                } else if lake.is_some_and(|l| {
                    let g = &l.grid;
                    let mut idx = 0;
                    for (axis, p) in [x, y, z].into_iter().enumerate() {
                        let n = ((p - g.origin[axis]) / g.cell_size[axis]).floor();
                        if n < 0. || n >= g.shape[axis] as f64 {
                            return false;
                        }
                        idx = idx * g.shape[axis] + n as usize;
                    }
                    l.wet(idx)
                }) {
                    (min[1], top)
                } else {
                    continue;
                };
                let (height, mid) = if exact {
                    let from = cuts[iy].max(low);
                    let to = cuts[iy + 1].min(high);
                    if to <= from {
                        continue;
                    }
                    if from == min[1] {
                        slope += 1.;
                    }
                    if to == top {
                        slope -= 1.;
                    }
                    (to - from, (from + to) * 0.5)
                } else if y >= low && y < high {
                    (size[1] / N as f64, y)
                } else {
                    continue;
                };
                depth += height;
                for (sum, value) in center.iter_mut().zip([x, mid, z]) {
                    *sum += value * height;
                }
            }
        }
    }
    if depth <= 0. {
        return Immersion::default();
    }
    let scale = 1. / (size[1] * (N * N) as f64);
    Immersion {
        fraction: (depth * scale).min(1.),
        gradient: (slope * scale).max(0.),
        center: center.map(|x| x / depth),
        touches: true,
        submerged: false,
    }
}
