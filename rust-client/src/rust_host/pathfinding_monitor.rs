//! Revalidate subscribed paths after simulation without retaining the world,
//! polling every NPC or cloning a route per frame.
use super::*;

const INTERVAL: f64 = 0.1;
const CHECKS_PER_FRAME: usize = 2;
type PathKey = (usize, String);

#[derive(Default)]
pub(super) struct Monitor {
    pub requested: bool,
    elapsed: f64,
    world: usize,
    cursor: Option<world::SyncCursor>,
    header: u64,
    revision: u64,
    pending: std::collections::VecDeque<PathKey>,
}

impl Monitor {
    // Consult the shared, non-consuming world change log. A hierarchy edit
    // can move a whole model; a dropped history must also force a new scan.
    fn sample(&mut self, world: &World) {
        let nodes = &world.nodes;
        let header = nodes.header_epoch();
        let mut dirty = header != self.header;
        if !dirty {
            let known = self.cursor.is_some_and(|cursor| {
                nodes.changes_since(cursor, |id| {
                    if dirty {
                        return;
                    }
                    dirty = match nodes.class_name(id) {
                        None
                        | Some("Terrain" | "PathfindingLink" | "PathfindingModifier" | "Model") => {
                            true
                        }
                        Some(class) => {
                            world::class_is_a_pub(class, "BasePart")
                                || world::class_is_a_pub(class, "Attachment")
                        }
                    };
                })
            });
            dirty |= !known;
        }
        if dirty {
            self.revision = self.revision.wrapping_add(1).max(1);
        }
        self.header = header;
        self.cursor = Some(nodes.sync_cursor());
    }
}

pub(in crate::rust_host) fn refresh(lua: &Lua, ctx: &WorldRef, elapsed: f64) -> mlua::Result<()> {
    let Some(reg) = lua.app_data_ref::<PathRegistry>().map(|r| r.clone()) else {
        return Ok(());
    };
    let owner = world_key(ctx);
    {
        let mut state = reg.borrow_mut();
        let PathRegistryState { paths, monitor, .. } = &mut *state;
        if !monitor.requested || paths.is_empty() {
            return Ok(());
        }
        if monitor.world != owner {
            *monitor = Monitor {
                requested: true,
                world: owner,
                ..Monitor::default()
            };
        }
        monitor.elapsed += elapsed;
        if monitor.pending.is_empty() {
            if monitor.elapsed + 1e-8 < INTERVAL {
                return Ok(());
            }
            monitor.elapsed = 0.;
            let ids = signals::observed_ids(lua, ctx, &["Blocked", "Unblocked"]);
            if ids.is_empty() {
                monitor.cursor = None;
                return Ok(());
            }
            let world = ctx.borrow();
            monitor.sample(&world);
            for (key, record) in paths.iter() {
                if key.0 == owner
                    && record.status == PathStatusKind::Success
                    && record.checked != monitor.revision
                    && world.nodes.is_live(&key.1)
                    && ids.values().any(|set| set.contains(&key.1))
                {
                    monitor.pending.push_back(key.clone());
                }
            }
            monitor.pending.make_contiguous().sort_unstable();
        }
    }
    // Finish each batch before starting another. Busy scenes cannot starve
    // paths at the tail of the queue, nor trigger unbounded work in one frame.
    for _ in 0..CHECKS_PER_FRAME {
        let Some(key) = reg.borrow_mut().monitor.pending.pop_front() else {
            break;
        };
        if !ctx.borrow().nodes.is_live(&key.1)
            || !reg.borrow().paths.contains_key(&key)
            || !(signals::has_receivers(lua, ctx, &key.1, "Blocked")?
                || signals::has_receivers(lua, ctx, &key.1, "Unblocked")?)
        {
            continue;
        }
        check(lua, ctx, &key, 1)?;
    }
    Ok(())
}

pub(super) fn check(lua: &Lua, ctx: &WorldRef, key: &PathKey, start: usize) -> mlua::Result<i64> {
    let reg = registry(lua)?;
    let (first, blocked, cleared) = {
        let mut state = reg.borrow_mut();
        let revision = state.monitor.revision;
        let Some(record) = state.paths.get_mut(key) else {
            return Err(err("Path state is unavailable"));
        };
        if record.status != PathStatusKind::Success || start > record.waypoints.len() {
            return Ok(-1);
        }
        let Some(now) = blocked_indices(ctx, &record.params, &record.waypoints, start) else {
            return Ok(-1);
        };
        if start == 1 {
            record.checked = revision;
        }
        let first = now.first().copied();
        let mut cleared = Vec::new();
        record.occluded.retain(|&i| {
            if i >= start && !now.contains(&i) {
                cleared.push(i);
                false
            } else {
                true
            }
        });
        // A wall can cover several consecutive samples. Announce the first
        // blocked waypoint of each separate stretch, not each sample, and
        // don't let an obstruction earlier on the path mask a later one.
        let mut blocked = Vec::new();
        let mut previous = None;
        for &i in &now {
            if previous != Some(i - 1) && record.occluded.insert(i) {
                blocked.push(i);
            }
            previous = Some(i);
        }
        (first, blocked, cleared)
    };
    for (name, i) in cleared
        .into_iter()
        .map(|i| ("Unblocked", i))
        .chain(blocked.into_iter().map(|i| ("Blocked", i)))
    {
        signals::fire(
            lua,
            ctx,
            &key.1,
            name,
            MultiValue::from_vec(vec![Value::Integer(i as i64)]),
        )?;
    }
    Ok(first.map_or(-1, |i| i as i64))
}
