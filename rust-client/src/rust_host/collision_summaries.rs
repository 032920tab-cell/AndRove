//! Per-frame contact patches from the solver, independent of CanTouch.
//! Nothing is retained on an idle frame or a world with no subscribers.
use super::*;
use mlua::Vector;
use std::collections::BTreeMap;

const SIGNAL: &str = "$CollisionSummaries";
const MAX_PATCHES: usize = 16_384;

pub(super) fn bind(
    lua: &Lua,
    ctx: &world::WorldRef,
    part: &str,
    args: MultiValue,
) -> mlua::Result<MultiValue> {
    let Some(Value::Function(callback)) = args.front() else {
        return Err(err("BindToCollisionSummaries expects a callback function"));
    };
    if !world::is_a(ctx, part, "BasePart") || !in_workspace(ctx, part) {
        return Err(err(
            "BindToCollisionSummaries requires a BasePart in Workspace",
        ));
    }
    let c = signals::connect_callback(lua, ctx, part, SIGNAL, callback.clone(), false)?;
    // Local parts at rest start out passive in a headless world. Wake just
    // this assembly once so gravity can produce its first contact. The
    // existing solver can still put it to sleep. Never adopt a remote body.
    if ctx.borrow().nodes.server_owned(part) == Some(false)
        && read_bool(ctx, part, "Anchored") == Some(false)
        && !world::is_a(ctx, part, "Terrain")
    {
        let state = ensure_state(lua);
        let mut state = state.borrow_mut();
        state.ensure_world(ctx);
        if !state.sleeping.contains_key(part) {
            state.active_roots.insert(part.to_owned());
            state.paused_activity = false;
        }
    }
    Ok(MultiValue::from_vec(vec![c]))
}

fn in_workspace(ctx: &world::WorldRef, part: &str) -> bool {
    joint_graph::world_root(ctx, part).is_some_and(|id| world::is_a(ctx, &id, "Workspace"))
}

struct Patch {
    part: String,
    other: String,
    time: f64,
    point: [f64; 3],
    normal: [f64; 3],
    relative: [f64; 3],
    area: f64,
}

pub(super) struct Frame {
    ctx: world::WorldRef,
    watched: HashSet<String>,
    patches: Vec<Patch>,
    pub(super) time: f64,
    pub(super) substep: f64,
}

#[derive(Clone, Copy)]
pub(super) struct Motion {
    center: [f64; 3],
    linear: [f64; 3],
    pub(super) angular: [f64; 3],
}
impl Motion {
    pub(super) fn controller(mut self, delta: [f64; 3], velocity: [f64; 3]) -> Self {
        self.linear = velocity;
        self.translated(delta)
    }
    pub(super) fn of(body: &SimulatedAssembly) -> Self {
        Self {
            center: body.center(),
            linear: body.lin_vel,
            angular: body.ang_vel,
        }
    }
    // Straight casts discover the contact before advancing the body. Evaluate
    // angular velocity about the center at contact, not the start of the cast.
    pub(super) fn translated(mut self, offset: [f64; 3]) -> Self {
        self.center = add3(self.center, offset);
        self
    }
    pub(super) fn fixed(ctx: &world::WorldRef, b: &StaticCollider) -> Self {
        let angular = read_vec3_prop(ctx, &b.id, "AssemblyAngularVelocity").unwrap_or_default();
        let center = if angular == [0.; 3] {
            [0.; 3]
        } else {
            geometry::assembly_center_for_motion(ctx, &b.id)
                .unwrap_or_else(|| scale3(add3(b.bounds.min, b.bounds.max), 0.5))
        };
        Self {
            center,
            angular,
            linear: read_vec3_prop(ctx, &b.id, "AssemblyLinearVelocity").unwrap_or_default(),
        }
    }
    pub(super) fn at(self, point: [f64; 3]) -> [f64; 3] {
        add3(self.linear, cross3(self.angular, sub3(point, self.center)))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Face {
    pub(super) point: [f64; 3],
    pub(super) normal: [f64; 3],
    pub(super) area: f64,
    // Keep the span of line contacts separate from reported surface area.
    pub(super) length: f64,
}
impl Face {
    pub(super) fn merge_support(&mut self, other: Self) -> bool {
        if dot3(self.normal, other.normal) <= 1. - 1e-8 {
            return false;
        }
        let (weight, added) = if self.area > 0. && other.area > 0. {
            (&mut self.area, other.area)
        } else if self.length > 0. && other.length > 0. {
            (&mut self.length, other.length)
        } else {
            return false;
        };
        *weight += added;
        self.point = add3(
            self.point,
            scale3(sub3(other.point, self.point), added / *weight),
        );
        true
    }
    pub(super) fn nearest(a: Aabb3, b: Aabb3) -> Self {
        let depth = |k: usize| a.max[k].min(b.max[k]) - a.min[k].max(b.min[k]);
        let axis = (0..3)
            .min_by(|&x, &y| depth(x).total_cmp(&depth(y)))
            .unwrap();
        let sign = if a.min[axis] + a.max[axis] >= b.min[axis] + b.max[axis] {
            1.
        } else {
            -1.
        };
        Self::between(a, b, axis, sign)
    }
    // Normal points away from B into A. The area comes from the two
    // tangential overlap intervals; a corner contact has zero area.
    pub(super) fn between(a: Aabb3, b: Aabb3, axis: usize, sign: f64) -> Self {
        let mut point = [0.; 3];
        let mut normal = [0.; 3];
        let mut area = 1.;
        normal[axis] = sign;
        for k in 0..3 {
            if k == axis {
                point[k] = if sign > 0. { b.max[k] } else { b.min[k] };
            } else {
                let lo = a.min[k].max(b.min[k]);
                let hi = a.max[k].min(b.max[k]);
                area *= (hi - lo).max(0.);
                point[k] = (lo + hi) * 0.5;
            }
        }
        Self {
            point,
            normal,
            area,
            length: 0.,
        }
    }
}

impl Frame {
    pub(super) fn new(lua: &Lua, ctx: &world::WorldRef, root: &str) -> Option<Box<Self>> {
        let watched = signals::observed_ids(lua, ctx, &[SIGNAL]).remove(SIGNAL)?;
        if !world::is_a(ctx, root, "Workspace") {
            return None;
        }
        Some(Box::new(Self {
            ctx: ctx.clone(),
            watched,
            patches: Vec::new(),
            time: 0.,
            substep: 0.,
        }))
    }
    pub(super) fn mark(&self) -> usize {
        self.patches.len()
    }
    pub(super) fn rollback(&mut self, mark: usize) {
        self.patches.truncate(mark);
    }
    fn push(&mut self, a: &str, b: &str, face: Face, relative: [f64; 3]) {
        if self.patches.len() >= MAX_PATCHES {
            return;
        }
        self.patches.push(Patch {
            part: a.to_owned(),
            other: b.to_owned(),
            time: self.time,
            point: face.point,
            normal: face.normal,
            relative,
            area: face.area,
        });
    }
    pub(super) fn pair(&mut self, a: &str, b: &str, ma: Motion, mb: Motion, face: Face) {
        if !self.watched.contains(a) && !self.watched.contains(b) {
            return;
        }
        let relative = sub3(mb.at(face.point), ma.at(face.point));
        if self.watched.contains(a) {
            self.push(a, b, face, relative);
        }
        if self.watched.contains(b) {
            self.push(
                b,
                a,
                Face {
                    normal: scale3(face.normal, -1.),
                    ..face
                },
                scale3(relative, -1.),
            );
        }
    }
    // Controller sweeps discover the hit after integration. Move the patch
    // and both velocity origins back to the same instant before reporting.
    pub(super) fn swept_pair(
        &mut self, a: &SimulatedAssembly, b: &SimulatedAssembly, aid: &str, bid: &str,
        fraction: f64, mut face: Face, surface_velocity: Option<[f64; 3]>, shared_fall: bool,
    ) {
        if !self.watched.contains(aid) && !self.watched.contains(bid) { return; }
        let end = self.time;
        let remaining = 1. - fraction;
        let rewind = |body: &SimulatedAssembly| {
            let mut offset = scale3(sub3(body.step_start, body.pos), remaining);
            let mut motion = Motion::of(body);
            if let Some(walk) = body.walk.as_ref().filter(|w| w.arc_bend != 0. && self.substep > 0.) {
                offset[1] -= walk.arc_bend * fraction * remaining;
                motion.linear[1] -= 2. * walk.arc_bend * remaining / self.substep;
            }
            motion.translated(offset)
        };
        let mut ma = rewind(a);
        let mut mb = rewind(b);
        if shared_fall && self.substep > 0. {
            let (walker, other) = if a.walk.is_some() { (a, &mut mb) } else { (b, &mut ma) };
            let bend = walker.walk.as_ref().map_or(0., |walk| walk.arc_bend);
            face.point[1] -= bend * fraction * remaining;
            let rigid = if a.walk.is_some() { b } else { a };
            let travel = rigid.pos[1] - rigid.step_start[1];
            other.center[1] += ((rigid.lin_vel[1] * self.substep - bend) - travel) * fraction;
            other.center[1] -= bend * fraction * remaining;
            other.linear[1] -= 2. * bend * remaining / self.substep;
        }
        // Face points are expressed relative to A's straight sweep, even
        // when its actual center follows an arc.
        face.point = add3(face.point, scale3(sub3(a.step_start, a.pos), remaining));
        self.time = end - self.substep * remaining;
        // A spinning weld's root traces an arc around the mass center.
        // Rewinding its endpoint translation cannot recover the velocity
        // at the struck member. Use the solver's sample when available.
        let other = match surface_velocity {
            Some(linear) => Motion { center: face.point, linear, angular: [0.; 3] },
            None => mb,
        };
        self.pair(aid, bid, ma, other, face);
        self.time = end;
    }
    pub(super) fn fixed(&mut self, a: &str, ma: Motion, b: &StaticCollider, face: Face) {
        if !self.watched.contains(a) && !self.watched.contains(b.id.as_ref()) {
            return;
        }
        let mb = Motion::fixed(&self.ctx, b);
        self.pair(a, &b.id, ma, mb, face);
    }
    pub(super) fn flush(mut self, lua: &Lua) -> mlua::Result<()> {
        // Independent flights may visit the same support in body order.
        // Keep simultaneous rows stable, then deduplicate only at that instant.
        self.patches.sort_by(|a, b| a.time.total_cmp(&b.time));
        let mut by_part = BTreeMap::<String, Vec<Patch>>::new();
        for mut p in self.patches {
            let key = std::mem::take(&mut p.part);
            let group = by_part.entry(key).or_default();
            // A walking foot may see the same face in both probe and support.
            if group
                .iter()
                .rev()
                .take_while(|r| r.time == p.time)
                .any(|r| r.other == p.other && r.normal == p.normal && r.point == p.point)
            {
                continue;
            }
            group.push(p);
        }
        let vec = |v: [f64; 3]| Vector::new(v[0] as f32, v[1] as f32, v[2] as f32);
        for (id, items) in by_part {
            if !in_workspace(&self.ctx, &id)
                || !signals::has_receivers(lua, &self.ctx, &id, SIGNAL)?
            {
                continue;
            }
            let part = world::instance(lua, &self.ctx, &id)?;
            let batch = lua.create_table_with_capacity(items.len(), 0)?;
            let mut i = 0;
            for p in items {
                if !self.ctx.borrow().nodes.is_live(&p.other) {
                    continue;
                }
                let row = lua.create_table_with_capacity(0, 7)?;
                row.raw_set("Time", p.time)?;
                row.raw_set("Part0", part.clone())?;
                row.raw_set("Part1", world::instance(lua, &self.ctx, &p.other)?)?;
                row.raw_set("Point", vec(p.point))?;
                row.raw_set("Normal", vec(p.normal))?;
                row.raw_set("RelativeVelocity", vec(p.relative))?;
                row.raw_set("Area", p.area)?;
                i += 1;
                batch.raw_set(i, row)?;
            }
            if i > 0 {
                signals::fire(
                    lua,
                    &self.ctx,
                    &id,
                    SIGNAL,
                    MultiValue::from_vec(vec![Value::Table(batch)]),
                )?;
            }
        }
        Ok(())
    }
}
