//! Local water response for rigid assemblies. Map clipping and sensing
//! share the same snapshot and sparse sampler. No extra storage per dry body.
use super::*;
use geometry::terrain_voxels::water;

pub(super) const SWIM_SPEED: f64 = 0.875;
const LINEAR_DRAG: f64 = 10.;

// A spinning round part must not change its waterline as the corners of
// its local bounding box rotate. Cylinders run along the local X axis.
fn extents(shape: u8, rot: &[f64; 9], half: [f64; 3]) -> [f64; 3] {
    if !matches!(shape, 0 | 2) {
        return world_extents(rot, half);
    }
    if shape == 0 && half[0] == half[1] && half[1] == half[2] {
        return half;
    }
    std::array::from_fn(|i| {
        let axis = rot[3 * i];
        let x = axis * half[0];
        if shape == 2 && half[1] == half[2] {
            // Spin around X cannot change a circular rim. Avoid rounding
            // the two radial columns independently at tangent contacts.
            return x.abs() + half[1] * (1. - axis * axis).max(0.).sqrt();
        }
        let y = rot[3 * i + 1] * half[1];
        let z = rot[3 * i + 2] * half[2];
        let radial = y * y + z * z;
        if shape == 2 { x.abs() + radial.sqrt() } else { (x * x + radial).sqrt() }
    })
}

pub(super) fn bounds(ctx: &world::WorldRef, id: &str) -> Option<Aabb3> {
    let (pos, rot) = read_part_frame(ctx, id)?;
    let half = scale3(read_part_size(ctx, id)?, 0.5);
    let shape = geometry::simulation_shape(&ctx.borrow(), id);
    Some(Aabb3::from_center_extents(pos, extents(shape, &rot, half)))
}

// At a flat waterline the wet box occupies exactly its lowest f layers.
// This is the minimum possible vertical centroid for that volume, so the
// check excludes shorelines, holes and separated layers. Integrating the
// circular sections gives the true displaced fraction and its derivative.
fn sphere_cap(wet: &mut water::Immersion, pos: [f64; 3], radius: f64) {
    let f = wet.fraction;
    if f <= 0. || f >= 1. || radius <= 0. { return; }
    let expected = pos[1] - radius * (1. - f);
    if (wet.center[1] - expected).abs() > radius * 1e-8 { return; }
    wet.fraction = f * f * (3. - 2. * f);
    wet.gradient = 3. * f * (1. - f) / radius;
    wet.center = pos;
    wet.center[1] -= 3. * radius * (1. - f).powi(2) / (3. - 2. * f);
}

/// Under the implicit drag solve, starting from rest even an extremely
/// light object cannot rise faster than gravity / LINEAR_DRAG.
pub(super) fn rise_speed(gravity: f64) -> f64 {
    gravity / LINEAR_DRAG
}

pub(super) fn deep_enough(state: i32, fraction: f64) -> bool {
    // Hysteresis avoids repeatedly crossing the threshold at the surface.
    fraction
        >= match state {
            3 => 0.75,
            4 => 0.25,
            _ => 0.5,
        }
}

pub(super) struct Water<'a> {
    terrain: &'a str,
    resting: [u64; MAX_SIMULATED_ASSEMBLIES.div_ceil(64)],
    extra_resting: Vec<u64>,
    // Read shape and mesh volume only on the first wet substep. A single
    // scratch array spans all bodies and is never stored in the world.
    volumes: Vec<f64>,
}

impl<'a> Water<'a> {
    pub(super) fn new(ctx: &world::WorldRef, terrain: &'a [Arc<str>]) -> Option<Self> {
        let terrain = terrain.iter().find(|id| water::present(ctx, id)
            && read_bool(ctx, id, "CanCollide") != Some(false))?;
        Some(Self {
            terrain,
            resting: [0; MAX_SIMULATED_ASSEMBLIES.div_ceil(64)],
            extra_resting: Vec::new(),
            volumes: Vec::new(),
        })
    }

    pub(super) fn support(&self, index: usize) -> Option<&str> {
        let word = index / 64;
        let bits = self.resting.get(word).unwrap_or_else(|| &self.extra_resting[word - self.resting.len()]);
        (bits & (1 << (index % 64)) != 0).then_some(self.terrain)
    }

    fn mark_resting(&mut self, index: usize) {
        let word = index / 64;
        let inline = self.resting.len();
        let bits = self.resting.get_mut(word).unwrap_or_else(|| &mut self.extra_resting[word - inline]);
        *bits |= 1 << (index % 64);
    }

    pub(super) fn depth(&self, ctx: &world::WorldRef, pos: [f64; 3], half: [f64; 3]) -> f64 {
        let bounds = Aabb3::from_center_extents(pos, half);
        water::sample(ctx, self.terrain, bounds.min, bounds.max, false).fraction
    }

    pub(super) fn settle(&self, bodies: &mut [SimulatedAssembly]) {
        for (i, body) in bodies.iter_mut().enumerate() {
            if self.support(i).is_some()
                && body.movers.is_empty()
                && dot3(body.lin_vel, body.lin_vel) <= 1.0e-4
                && dot3(body.ang_vel, body.ang_vel) <= 1.0e-4
            {
                body.lin_vel = [0.; 3];
                body.ang_vel = [0.; 3];
            }
        }
    }

    pub(super) fn step(
        &mut self,
        ctx: &world::WorldRef,
        bodies: &mut [SimulatedAssembly],
        gravity: f64,
        h: f64,
    ) {
        let mut i = 0;
        self.resting.fill(0);
        self.extra_resting.clear();
        self.extra_resting.resize(bodies.len().div_ceil(64).saturating_sub(self.resting.len()), 0);
        for (index, body) in bodies.iter_mut().enumerate() {
            if body.humanoid_id.is_some() {
                if let Some(gait) = &mut body.walk {
                    if gait.can_swim {
                        gait.water(self.depth(ctx, body.pos, body.half_size));
                        // Same terrain support journal as a buoy. Movement
                        // and a pending goal still keep the controller awake.
                        if gait.resting_in_water() {
                            self.mark_resting(index);
                        }
                    }
                }
                continue;
            }
            let mut displaced = 0.;
            let mut gradient = 0.;
            let mut moment = [0.; 3];
            let center = body.center();
            for part in body.parts() {
                let index = i;
                i += 1;
                let (pos, rot) = if body.members.is_empty() {
                    (body.pos, body.rot)
                } else {
                    compose_frame(body.pos, body.rot, *part.rel_pos, *part.rel_rot)
                };
                let half = part.half_size;
                let bounds = Aabb3::from_center_extents(pos, extents(part.shape, &rot, half));
                let mut wet = water::sample(ctx, self.terrain, bounds.min, bounds.max, false);
                if wet.fraction <= 0. {
                    continue;
                }
                if part.shape == 0 && half[0] == half[1] && half[1] == half[2] {
                    sphere_cap(&mut wet, pos, half[0]);
                }
                if self.volumes.len() <= index {
                    self.volumes.resize(index + 1, 0.);
                }
                if self.volumes[index] == 0. {
                    let size = scale3(part.half_size, 2.);
                    self.volumes[index] =
                        geometry::part_mass_properties::volume(ctx, part.id, size);
                }
                let volume = self.volumes[index] * wet.fraction;
                gradient += self.volumes[index] * wet.gradient;
                displaced += volume;
                moment = add3(moment, scale3(sub3(wet.center, center), volume));
            }
            if displaced > 0. && displaced.is_finite() {
                respond(ctx, body, gravity, h, displaced, moment, gradient);
                // A turning point at the top of a bob is not equilibrium.
                if gravity > 0.
                    && (1. - displaced / body.mass).abs() < 0.0002
                    && moment[0].abs() + moment[2].abs() < 1.0e-6 * displaced
                {
                    self.mark_resting(index);
                }
            }
        }
    }
}

fn respond(
    ctx: &world::WorldRef,
    body: &mut SimulatedAssembly,
    gravity: f64,
    h: f64,
    displaced: f64,
    moment: [f64; 3],
    gradient: f64,
) {
    // Unit density in studs and mass units. Gravity has already been
    // integrated; cancel it exactly at neutral buoyancy. Implicit drag is
    // dissipative for any positive step, even for very light materials.
    let ratio = displaced / body.mass;
    body.lin_vel[1] += gravity * h * ratio;
    let drag = h * ratio * (LINEAR_DRAG + 0.3 * len3(body.lin_vel).min(60.));
    // Implicit vertical response: displacement(y + h*v) ≈ displacement(y)
    // - gradient*h*v. Thin plates can otherwise cross the entire waterline
    // in a single step and gain energy at every bounce.
    let stiffness = gravity * h * h * gradient / body.mass;
    body.lin_vel[0] /= 1. + drag;
    body.lin_vel[1] /= 1. + drag + stiffness;
    body.lin_vel[2] /= 1. + drag;

    // The vertical reaction acts at the combined center of displaced
    // water, not at the root. A centered box needs no inertia allocation.
    let torque = [-moment[2] * gravity, 0., moment[0] * gravity];
    if len3(torque) > 1.0e-8 * displaced {
        body.ensure_inertia(ctx);
        body.ang_vel = add3(body.ang_vel, body.spin(scale3(torque, h)));
    }
    body.ang_vel = scale3(body.ang_vel, 1. / (1. + 8. * h * ratio));
}

// Wake local objects when water appears around them, or when they are
// placed in an existing pond. Never adopt passive received assemblies.
#[derive(Default)]
pub(super) struct Watch {
    epoch: u64,
    terrain: Option<Arc<str>>,
    cursor: Option<(u64, u64)>,
    header: Option<world::HeaderMark>,
}

impl Watch {
    pub(super) fn present(&self) -> bool {
        self.terrain.is_some()
    }

    pub(super) fn idle(&self, w: &world::World, last: u64) -> bool {
        self.epoch == w.nodes.terrain_epoch() && (self.terrain.is_none() || last == w.nodes.epoch())
    }

    pub(super) fn published(&mut self, w: &world::World) {
        if self.terrain.is_some() {
            self.cursor = Some(w.nodes.sync_cursor());
        }
    }
}

pub(super) fn wake(
    ctx: &world::WorldRef,
    state: &mut LocalPhysicsState,
    root: &str,
    excluded: Option<&str>,
) {
    let w = ctx.borrow();
    let watch = &mut state.water;
    let edited = watch.epoch != w.nodes.terrain_epoch();
    if edited {
        watch.epoch = w.nodes.terrain_epoch();
        watch.terrain = w
            .nodes
            .class_ids("Terrain")
            .into_iter()
            .find(|tid| {
                w.nodes.live_parent_str(tid).as_deref() == Some(root) && water::present(ctx, tid)
            })
            .and_then(|id| w.nodes.shared_id(&id));
    }
    let Some(tid) = watch.terrain.as_deref() else {
        return;
    };
    let mut consider = |id: &str| {
        if excluded == Some(id)
            || state.active_roots.contains(id)
            || (!edited && state.sleeping.contains_key(id))
            || w.nodes.server_owned(id) != Some(false)
            || !w.nodes.is_live(id)
            || !world::is_a(ctx, id, "BasePart")
            || read_bool(ctx, id, "Anchored") != Some(false)
            || !in_world_root(&w, id, root)
        {
            return;
        }
        if let Some(b) = bounds(ctx, id) {
            if water::sample(ctx, tid, b.min, b.max, false).fraction > 0. {
                state.active_roots.insert(id.to_owned());
            }
        }
    };
    let moved_container = watch.header.is_some_and(|mark| {
        w.nodes.header_changes_since(mark, |id| {
            matches!(
                w.nodes.class_name(id),
                Some("Model" | "Folder" | "WorldModel" | "Terrain")
            )
        }) != Some(false)
    });
    if edited
        || moved_container
        || !watch
            .cursor
            .is_some_and(|c| w.nodes.changes_since(c, &mut consider))
    {
        for n in w
            .nodes
            .materialized_values()
            .filter(|n| !n.server_owned && !n.destroyed)
        {
            consider(&n.id);
        }
    }
    watch.header = Some(w.nodes.header_mark());
    watch.published(&w);
}

/// Keep the same normalization as the horizontal observation, then
/// limit the combined vector in three dimensions in the swimming gait.
pub(super) fn vertical_input(intent: &Json) -> f64 {
    let Some([x, y, z]) = parse_vec3_any(intent.get("vector")) else {
        return 0.;
    };
    y / x.hypot(z).max(1.)
}
