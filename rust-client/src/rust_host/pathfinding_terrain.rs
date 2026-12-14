//! Convert snapshot and script-edited terrain into bounded navigation boxes. Do not expand
//! a large flat field into an obstacle (and bucket entries) for every voxel.
use super::super::geometry::terrain_voxels::{visit_navigation_cells, CELL_SIZE};
use super::*;

#[derive(Copy, Clone)]
struct Run<T = i32> {
    low: [i32; 3],
    high: [i32; 3], // inclusive
    material: T,
}

// Only combine face-adjacent boxes whose other two axes and materials match.
// This preserves tunnels, holes, overhanging floors and material boundaries.
fn coalesce<T: Copy + Ord>(runs: &mut Vec<Run<T>>, axis: usize) {
    let a = (axis + 1) % 3;
    let b = (axis + 2) % 3;
    let key = |r: &Run<T>| (r.low[a], r.low[b], r.high[a], r.high[b], r.material);
    runs.sort_unstable_by_key(|r| (key(r), r.low[axis]));
    runs.dedup_by(|next, prev| {
        if key(next) == key(prev) && prev.high[axis].checked_add(1) == Some(next.low[axis]) {
            prev.high[axis] = next.high[axis];
            true
        } else {
            false
        }
    });
}

/// Snapshot cells arrive in XYZ order. Merge Z while scanning, then Y
/// within each slice and X across slices. Bound scratch even on a large
/// alternating grid; the number of completed X runs cannot decrease.
pub(super) fn collect_grid(
    axes: [std::ops::Range<usize>; 3],
    origin: [f64; 3],
    cell: [f64; 3],
    cost_at: impl Fn(usize, usize, usize) -> Option<f64>,
    solids: &mut Vec<SolidObstacle>,
) -> Option<()> {
    let remaining = MAX_OBSTACLES_IN_QUERY.checked_sub(solids.len())?;
    let [xs, ys, zs] = axes;
    let mut runs = Vec::new();
    let mut slice = Vec::<Run<u64>>::new();
    for x in xs {
        for y in ys.clone() {
            if slice.len() > MAX_OBSTACLES_IN_QUERY {
                coalesce(&mut slice, 1);
                if slice.len() > remaining {
                    return None;
                }
            }
            let row_start = slice.len();
            for z in zs.clone() {
                let Some(cost) = cost_at(x, y, z) else {
                    continue;
                };
                let p = [x as i32, y as i32, z as i32];
                let material = cost.to_bits();
                if let Some(last) = slice.last_mut() {
                    if last.high[1] == p[1] && last.high[2] + 1 == p[2] && last.material == material
                    {
                        last.high[2] = p[2];
                        continue;
                    }
                }
                if slice.len() - row_start >= remaining {
                    return None;
                }
                slice.push(Run {
                    low: p,
                    high: p,
                    material,
                });
            }
        }
        coalesce(&mut slice, 1);
        runs.append(&mut slice);
        if runs.len() > 2 * MAX_OBSTACLES_IN_QUERY {
            coalesce(&mut runs, 0);
            if runs.len() > remaining {
                return None;
            }
        }
    }
    coalesce(&mut runs, 0);
    if runs.len() > remaining {
        return None;
    }
    for run in runs {
        let low = std::array::from_fn(|i| origin[i] + run.low[i] as f64 * cell[i]);
        let high = std::array::from_fn(|i| origin[i] + (run.high[i] + 1) as f64 * cell[i]);
        solids.push(SolidObstacle {
            bounds: Bounds { low, high },
            geom: ShapeGeometry::AxisAlignedYBox {
                center: std::array::from_fn(|i| (low[i] + high[i]) * 0.5),
                half: std::array::from_fn(|i| (high[i] - low[i]) * 0.5),
                rot_xz: [1., 0., 0., 1.],
            },
            cost_mult: f64::from_bits(run.material),
            label: String::new(),
            is_truss: false,
        });
    }
    Some(())
}

pub(super) fn collect(
    ctx: &WorldRef,
    id: &str,
    costs: &HashMap<String, f64>,
    bounds: Bounds,
    solids: &mut Vec<SolidObstacle>,
) -> Option<()> {
    let mut runs = Vec::new();
    visit_navigation_cells(ctx, id, bounds.low, bounds.high, |p, material| {
        runs.push(Run {
            low: p,
            high: p,
            material,
        });
    });
    if runs.is_empty() {
        return Some(());
    }
    for axis in [0, 2, 1] {
        coalesce(&mut runs, axis);
    }
    if solids.len() + runs.len() > MAX_OBSTACLES_IN_QUERY {
        return None;
    }
    let materials = material_names();
    for run in runs {
        let low = run.low.map(|n| n as f64 * CELL_SIZE);
        let high = run.high.map(|n| (n as f64 + 1.) * CELL_SIZE);
        let material = materials.get(&(run.material as i64)).map(String::as_str);
        solids.push(SolidObstacle {
            bounds: Bounds { low, high },
            geom: ShapeGeometry::AxisAlignedYBox {
                center: std::array::from_fn(|i| (low[i] + high[i]) * 0.5),
                half: std::array::from_fn(|i| (high[i] - low[i]) * 0.5),
                rot_xz: [1., 0., 0., 1.],
            },
            cost_mult: resolve_cost(costs, "", material),
            label: String::new(),
            is_truss: false,
        });
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn snapshot_runs_respect_offsets_holes_and_limits() {
        let mut solids = Vec::new();
        collect_grid(
            [2..130, 1..5, 3..99],
            [-66., -10., -25.5],
            [1., 2., 0.5],
            |_, _, _| Some(1.),
            &mut solids,
        )
        .unwrap();
        assert_eq!(solids.len(), 1);
        assert_eq!(solids[0].bounds.low, [-64., -8., -24.]);
        assert_eq!(solids[0].bounds.high, [64., 0., 24.]);
        collect_grid(
            [0..4, 0..4, 0..6],
            [0.; 3],
            [1.; 3],
            |_, _, z| match z {
                0..=1 => Some(2.),
                2 => None,
                _ => Some(3.),
            },
            &mut solids,
        )
        .unwrap();
        assert_eq!(solids.len(), 3);
        assert_eq!(solids[1].bounds.high, [4., 4., 2.]);
        assert_eq!(solids[1].cost_mult, 2.);
        assert_eq!(solids[2].bounds.low, [0., 0., 3.]);
        assert_eq!(solids[2].cost_mult, 3.);
        assert!(collect_grid(
            [0..1, 0..1, 0..MAX_OBSTACLES_IN_QUERY],
            [0.; 3],
            [1.; 3],
            |_, _, z| Some(1. + (z % 2) as f64),
            &mut solids,
        )
        .is_none());
        assert_eq!(solids.len(), 3);
    }

    #[test]
    fn pathfinding_coalesces_dense_terrain_without_filling_caves_or_material_seams() {
        let mut runs = Vec::new();
        let mut original = BTreeMap::new();
        for x in -24..24 {
            for y in -8..8 {
                for z in -16..16 {
                    if y >= -4 && y < 4 && z >= -6 && z < 6 {
                        continue; // a tunnel along the X axis
                    }
                    let material = if x < 0 { 1280 } else { 896 };
                    let p = [x, y, z];
                    original.insert(p, material);
                    runs.push(Run {
                        low: p,
                        high: p,
                        material,
                    });
                }
            }
        }
        assert!(runs.len() > MAX_OBSTACLES_IN_QUERY);
        for axis in [0, 2, 1] {
            coalesce(&mut runs, axis);
        }
        assert_eq!(runs.len(), 8);
        for run in runs {
            for x in run.low[0]..=run.high[0] {
                for y in run.low[1]..=run.high[1] {
                    for z in run.low[2]..=run.high[2] {
                        assert_eq!(original.remove(&[x, y, z]), Some(run.material));
                    }
                }
            }
        }
        assert!(original.is_empty());
    }
}
