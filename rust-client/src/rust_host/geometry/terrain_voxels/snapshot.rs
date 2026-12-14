use super::*;

pub(super) struct Snapshot<'a> {
    pub(super) grid: SnapshotGrid<'a>,
    common: i64,
}

impl<'a> Snapshot<'a> {
    pub(super) fn read(w: &'a world::World, id: &str) -> Option<Self> {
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
        Some(Self { grid, common })
    }

    pub(super) fn water(w: &'a world::World, id: &str) -> Option<Self> {
        Self::read(w, id)
            .filter(|s| s.grid.materials.is_some() || s.common == i64::from(MATERIAL_WATER))
    }

    fn material(&self, i: usize) -> i32 {
        if self.grid.occupancy[i].as_bool() != Some(true) {
            return MATERIAL_AIR;
        }
        let code = self
            .grid
            .materials
            .and_then(|m| material_value(&m[i]).ok())
            .unwrap_or(self.common);
        i32::try_from(code).unwrap_or(256)
    }

    pub(super) fn wet(&self, i: usize) -> bool {
        self.material(i) == MATERIAL_WATER
    }

    pub(super) fn range(&self, low: [f64; 3], high: [f64; 3]) -> [std::ops::Range<usize>; 3] {
        let g = &self.grid;
        std::array::from_fn(|i| {
            let index = |v: f64| (v - g.origin[i]) / g.cell_size[i];
            (index(low[i]).floor() as usize).min(g.shape[i])
                ..(index(high[i]).ceil() as usize).min(g.shape[i])
        })
    }

    pub(super) fn visit(
        &self,
        ranges: [std::ops::Range<usize>; 3],
        mut emit: impl FnMut([f64; 3], [f64; 3]),
    ) {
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

// Integrate overlapping snapshot boxes into one four-stud terrain cell.
// A mixed solid uses the material that first reaches the largest volume.
// Water is independent of the selected solid material.
fn resample(s: &Snapshot, cell: [i32; 3]) -> Option<Voxel> {
    let low = cell.map(|c| f64::from(c) * CELL_SIZE);
    let high = low.map(|c| c + CELL_SIZE);
    let [xs, ys, zs] = s.range(low, high);
    if xs.is_empty() || ys.is_empty() || zs.is_empty() {
        return None;
    }
    let g = &s.grid;
    let mut water = 0.;
    let mut solid = 0.;
    let mut dominant = MATERIAL_AIR;
    let mut best = 0.;
    let mut first = MATERIAL_AIR;
    let mut first_amount = 0.;
    let mut others = HashMap::new();
    for x in xs {
        for y in ys.clone() {
            for z in zs.clone() {
                let material = s.material((x * g.shape[1] + y) * g.shape[2] + z);
                if material == MATERIAL_AIR {
                    continue;
                }
                let mut volume = 1.;
                for (i, n) in [x, y, z].into_iter().enumerate() {
                    let a = g.origin[i] + n as f64 * g.cell_size[i];
                    volume *= ((a + g.cell_size[i]).min(high[i]) - a.max(low[i])).max(0.);
                }
                if material == MATERIAL_WATER {
                    water += volume;
                    continue;
                }
                solid += volume;
                if first == MATERIAL_AIR {
                    first = material;
                }
                let amount = if material == first {
                    &mut first_amount
                } else {
                    others.entry(material).or_insert(0.)
                };
                *amount += volume;
                if *amount > best {
                    best = *amount;
                    dominant = material;
                }
            }
        }
    }
    let quantize = |v: f64| (v * 255. / CELL_SIZE.powi(3)).round() as u8;
    let occupancy = quantize(solid);
    let liquid = quantize(water).min(255 - occupancy);
    if occupancy > 0 {
        Some(Voxel {
            material: dominant,
            occupancy,
            liquid,
            custom_slot: 0,
        })
    } else if liquid > 0 {
        Some(Voxel::new(MATERIAL_WATER, liquid))
    } else {
        None
    }
}

pub(super) fn lookup(
    grid: Option<&TerrainGrid>,
    snapshot: Option<&Snapshot>,
    pos: [i32; 3],
) -> Option<Voxel> {
    grid.and_then(|g| g.cells.get(&pos))
        .copied()
        .or_else(|| resample(snapshot?, pos))
}

// Visit only the decoded grid's intersection with the requested region,
// never the volume of MaxExtents. Sparse overrides are emitted by the caller.
pub(super) fn visit_unedited(
    ctx: &WorldRef,
    id: &str,
    grid: Option<&TerrainGrid>,
    min: [i32; 3],
    max: [i32; 3],
    mut emit: impl FnMut([i32; 3], Voxel) -> mlua::Result<()>,
) -> mlua::Result<()> {
    let w = ctx.borrow();
    let Some(source) = Snapshot::read(&w, id) else {
        return Ok(());
    };
    let g = &source.grid;
    let ranges: [std::ops::Range<i32>; 3] = std::array::from_fn(|i| {
        let start = (g.origin[i] / CELL_SIZE).floor() as i32;
        let end = ((g.origin[i] + g.shape[i] as f64 * g.cell_size[i]) / CELL_SIZE).ceil() as i32;
        start.max(min[i])..end.min(max[i])
    });
    if ranges.iter().any(|r| r.is_empty()) {
        return Ok(());
    }
    // Bound the intersections, not just output cells. A thin stack of
    // very wide source cells can overlap every cell in a wide flat read.
    // Each axis has at most (input + output - 1) overlapping pairs.
    let input = source.range(
        std::array::from_fn(|i| f64::from(ranges[i].start) * CELL_SIZE),
        std::array::from_fn(|i| f64::from(ranges[i].end) * CELL_SIZE),
    );
    if input.iter().any(|r| r.is_empty()) {
        return Ok(());
    }
    let work = ranges.iter().zip(input).fold(1_u64, |v, (r, source)| {
        let output = (i64::from(r.end) - i64::from(r.start)) as u64;
        v.saturating_mul(output + source.len() as u64 - 1)
    });
    if work > 8_000_000 {
        return Err(err("Terrain snapshot expansion limit exceeded"));
    }
    let [xs, ys, zs] = ranges;
    for x in xs {
        for y in ys.clone() {
            for z in zs.clone() {
                let pos = [x, y, z];
                if grid.is_some_and(|g| g.cells.contains_key(&pos)) {
                    continue;
                }
                if let Some(v) = resample(&source, pos) {
                    emit(pos, v)?;
                }
            }
        }
    }
    Ok(())
}
