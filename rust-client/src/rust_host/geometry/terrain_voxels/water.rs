//! Read the existing sparse grid in-place. Water is not a solid contact.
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

pub(crate) fn present(ctx: &WorldRef, id: &str) -> bool {
    with_grid(ctx, id, |grid| grid.is_some_and(|g| g.water.liquid > 0))
}

pub(crate) fn only_water(ctx: &WorldRef, id: &str) -> bool {
    with_grid(ctx, id, |grid| {
        grid.is_some_and(|g| g.water.only_water(g.len()))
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
        let Some(grid) = grid.filter(|g| g.water.liquid > 0) else {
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
        let mut cost = 1_u64;
        for i in 0..3 {
            let first = lo[i].max(grid.bounds_min[i]);
            let last = hi[i].min(grid.bounds_max[i]);
            if last < first {
                return Immersion::default();
            }
            cost = cost.saturating_mul((i64::from(last) - i64::from(first) + 1) as u64);
        }
        if !sensor && cost.min(grid.len() as u64) > 512 {
            return stratified(grid, min, size);
        }
        let mut wet = Immersion::default();
        let mut volume = 0.;
        let mut above = 0.;
        for_each_cell_in_grid_aabb(grid, low, high, |cell, voxel| {
            let Some((base, top)) = layer(voxel) else {
                return true;
            };
            let [x, y, z] = cell.map(|n| f64::from(n) * CELL_SIZE);
            let x0 = min[0].max(x);
            let x1 = max[0].min(x + CELL_SIZE);
            let z0 = min[2].max(z);
            let z1 = max[2].min(z + CELL_SIZE);
            let y0 = min[1].max(y + base);
            let y1 = max[1].min(y + top);
            if x1 < x0 || z1 < z0 {
                return true;
            }
            let area = (x1 - x0) * (z1 - z0);
            if sensor {
                above += area * ((max[1] + CELL_SIZE).min(y + top) - max[1].max(y + base)).max(0.);
            }
            if y1 >= y0 {
                wet.touches = true;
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
            true
        });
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

// Bound the cost of a big raft to 512 cell lookups. Clip the depth of
// each column exactly when the board spans at most eight vertical cells;
// point sampling Y would make the lift jump in discrete 1/8 steps.
fn stratified(grid: &TerrainGrid, min: [f64; 3], size: [f64; 3]) -> Immersion {
    const N: usize = 8;
    let point = |axis: usize, i: usize| min[axis] + size[axis] * (i as f64 + 0.5) / N as f64;
    let top = min[1] + size[1];
    let first = (min[1] / CELL_SIZE).floor() as i32;
    let last = ((top - 1e-9) / CELL_SIZE).floor() as i32;
    let vertical = i64::from(last) - i64::from(first) + 1;
    let exact = (1..=N as i64).contains(&vertical);
    let mut depth = 0.;
    let mut slope = 0.;
    let mut center = [0.; 3];
    for ix in 0..N {
        for iz in 0..N {
            let x = point(0, ix);
            let z = point(2, iz);
            let cx = (x / CELL_SIZE).floor() as i32;
            let cz = (z / CELL_SIZE).floor() as i32;
            let count = if exact { vertical as usize } else { N };
            for iy in 0..count {
                let y = point(1, iy);
                let cy = if exact {
                    first + iy as i32
                } else {
                    (y / CELL_SIZE).floor() as i32
                };
                let Some((base, end)) = grid.cells.get(&[cx, cy, cz]).copied().and_then(layer)
                else {
                    continue;
                };
                let low = f64::from(cy) * CELL_SIZE + base;
                let high = f64::from(cy) * CELL_SIZE + end;
                let (height, mid) = if exact {
                    let from = min[1].max(low);
                    let to = top.min(high);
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
