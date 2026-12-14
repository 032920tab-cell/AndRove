//! Sweep about a translating assembly mass center. Time is measured in seconds.
use super::*;
use geometry::PosedPrimitive as Solid;

struct Flight {
    part: Solid,
    center: [f64; 3],
    linear: [f64; 3],
    angular: [f64; 3],
}

impl Flight {
    fn body(b: &SimulatedAssembly, part: Solid) -> Self {
        Self {
            part,
            center: b.center(),
            linear: b.lin_vel,
            angular: b.ang_vel,
        }
    }
    fn speed_bound(&self) -> f64 {
        len3(self.angular)
            * (len3(sub3(self.part.position, self.center)) + len3(self.part.size) * 0.5)
    }
    fn pivot(&self, time: f64) -> [f64; 3] {
        add3(self.center, scale3(self.linear, time))
    }
    fn velocity(&self, time: f64, point: [f64; 3]) -> [f64; 3] {
        add3(
            self.linear,
            cross3(self.angular, sub3(point, self.pivot(time))),
        )
    }
    fn pose(&self, time: f64) -> Solid {
        let speed = len3(self.angular);
        if time == 0. {
            return self.part;
        }
        if speed < 1e-8 {
            return Solid {
                position: add3(self.part.position, scale3(self.linear, time)),
                ..self.part
            };
        }
        let step = axis_angle_matrix(scale3(self.angular, 1. / speed), speed * time);
        Solid {
            position: add3(
                self.pivot(time),
                mul_mat_vec(&step, sub3(self.part.position, self.center)),
            ),
            rotation: mul_mat(&step, &self.part.rotation),
            ..self.part
        }
    }
}

fn cast(a: Flight, b: Flight, limit: f64) -> Result<Option<(f64, summaries::Face)>, ()> {
    let bound = a.speed_bound() + b.speed_bound() + len3(sub3(a.linear, b.linear));
    if bound < 1e-10 {
        return Ok(None);
    }
    let mut time = 0.;
    let mut release = 1e-6 / bound;
    for _ in 0..96 {
        let (p, q) = (a.pose(time), b.pose(time));
        let gap = p.separating_gap(&q).ok_or(())?;
        if gap < 1e-6 {
            if let Some((face, _)) = round::member_contact(&p, &q, [0.; 3]) {
                let relative = sub3(a.velocity(time, face.point), b.velocity(time, face.point));
                if dot3(relative, face.normal) >= -1e-9 {
                    // A rebounding tip can be moving away while the opposite
                    // tip swings into the same wall later in this interval.
                    // Step outside contact tolerance, then resume the cast.
                    if dot3(relative, face.normal) > 1e-7 {
                        if time >= limit {
                            return Ok(None);
                        }
                        time = (time + release).min(limit);
                        release *= 2.;
                        continue;
                    }
                    return Err(());
                }
                return Ok(Some((time, face)));
            }
        }
        // Relative translation plus both tip speeds bounds the closing rate.
        if time >= limit || gap > bound * (limit - time) + 1e-8 {
            return Ok(None);
        }
        time = (time + gap.max(1e-8) / bound).min(limit);
    }
    Err(())
}

pub(super) fn pair(
    a: &SimulatedAssembly,
    b: &SimulatedAssembly,
    limit: f64,
    spin_a: bool,
    spin_b: bool,
) -> Option<f64> {
    members(a, 0, b, 0, limit, [spin_a, spin_b]).map(|(time, _)| time)
}

pub(super) fn members(
    a: &SimulatedAssembly,
    i: usize,
    b: &SimulatedAssembly,
    j: usize,
    limit: f64,
    [spin_a, spin_b]: [bool; 2],
) -> Option<(f64, summaries::Face)> {
    let mut left = Flight::body(a, precise::piece(a, i));
    let mut right = Flight::body(b, precise::piece(b, j));
    if !spin_a {
        left.angular = [0.; 3];
    }
    if !spin_b {
        right.angular = [0.; 3];
    }
    cast(left, right, limit).ok().flatten()
}

pub(super) struct Wall {
    pub(super) time: f64,
    collider: usize,
    member: usize,
    face: summaries::Face,
}

impl Wall {
    pub(super) fn apply(
        self,
        ctx: &world::WorldRef,
        body: &mut SimulatedAssembly,
        colliders: Colliders<'_>,
        surfaces: &[SurfaceProps],
        contacts: &mut BTreeSet<(String, String)>,
        frame: Option<&mut summaries::Frame>,
    ) {
        let col = colliders.get(self.collider);
        let material = {
            let Some((id, touch, _, _)) = round::solids(body).nth(self.member) else {
                return;
            };
            if touch && col.can_touch {
                insert_ordered_pair(contacts, id, &col.id);
            }
            if let Some(f) = frame {
                f.fixed(id, summaries::Motion::of(body), col, self.face);
            }
            if body.compound() {
                read_surface_props(ctx, id)
            } else {
                body.surface
            }
        };
        body.ensure_inertia(ctx);
        round::fixed_impulse(ctx, body, col, self.collider, surfaces, material, self.face);
    }
}

// Predict only. A different flight may shorten the interval before we commit
// the impulse, touch events or collision summaries.
pub(super) fn wall(
    ctx: &world::WorldRef,
    body: &SimulatedAssembly,
    colliders: Colliders<'_>,
    ignore: &HashMap<String, HashSet<String>>,
    mut limit: f64,
) -> Result<Option<Wall>, ()> {
    let mut hit = None;
    for (member, (id, _, moving, _)) in round::solids(body).enumerate() {
        let area = member_bounds(body, moving, limit);
        let excluded = ignore.get(id);
        for (collider, col) in colliders.nearby(area) {
            if !round::eligible(body, col, area, excluded) {
                continue;
            }
            if col.shape & precise::MESH != 0 {
                return Err(());
            }
            let part = precise::posed(ctx, &col.id, col.shape, col.bounds).ok_or(())?;
            let fixed = Flight {
                part,
                center: part.position,
                linear: [0.; 3],
                angular: [0.; 3],
            };
            if let Some((time, face)) = cast(Flight::body(body, moving), fixed, limit)? {
                limit = time;
                hit = Some(Wall {
                    time,
                    collider,
                    member,
                    face,
                });
            }
        }
    }
    Ok(hit)
}

pub(super) fn bounds(body: &SimulatedAssembly, h: f64) -> Aabb3 {
    let mut areas = round::solids(body).map(|(_, _, part, _)| member_bounds(body, part, h));
    let mut bounds = areas.next().unwrap_or_else(|| body.contact_bounds());
    for area in areas {
        bounds.include(area);
    }
    bounds
}

pub(super) fn member_bounds(body: &SimulatedAssembly, part: Solid, h: f64) -> Aabb3 {
    let flight = Flight::body(body, part);
    let ext = world_extents(&part.rotation, scale3(part.size, 0.5));
    let margin = flight.speed_bound() * h;
    Aabb3::from_center_extents(part.position, ext.map(|s| s + margin))
        .swept(scale3(body.lin_vel, h))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn impact(
    ctx: &world::WorldRef,
    body: &mut SimulatedAssembly,
    axis: [f64; 3],
    limit: f64,
    colliders: Colliders<'_>,
    surfaces: &[SurfaceProps],
    ignore: &HashMap<String, HashSet<String>>,
    contacts: &mut BTreeSet<(String, String)>,
    mut frame: Option<&mut summaries::Frame>,
) -> Option<f64> {
    let center = body.center();
    let speed = len3(body.ang_vel);
    let mut best = limit;
    let mut clear = true;
    let mut selected = None;
    let mut hits = SweepContacts::default();
    let mark = frame.as_deref().map_or(0, summaries::Frame::mark);
    for (member, touch, part, _) in round::solids(body) {
        let reach = len3(sub3(part.position, center)) + 0.5 * len3(part.size);
        if part.shape > 4 {
            clear = false;
            continue;
        }
        let ext = world_extents(&part.rotation, scale3(part.size, 0.5));
        let bounds = Aabb3::from_center_extents(
            part.position,
            ext.map(|x| x + reach * (speed * best).min(2.)),
        )
        .swept(scale3(body.lin_vel, best));
        let excluded = ignore.get(member);
        for (index, col) in colliders.nearby(bounds) {
            if !round::eligible(body, col, bounds, excluded) {
                continue;
            }
            if col.shape & precise::MESH != 0 {
                clear = false;
                continue;
            }
            let Some(target) = precise::posed(ctx, &col.id, col.shape, col.bounds) else {
                clear = false;
                continue;
            };
            let fixed = Flight {
                part: target,
                center: target.position,
                linear: [0.; 3],
                angular: [0.; 3],
            };
            let (time, face) = match cast(Flight::body(body, part), fixed, best) {
                Ok(Some(hit)) => hit,
                Ok(None) => continue,
                Err(()) => {
                    clear = false;
                    continue;
                }
            };
            let closer = time < best - 1e-10;
            hits.consider(member, touch, col, closer);
            if let Some(f) = frame.as_deref_mut() {
                if closer {
                    f.rollback(mark);
                }
                f.fixed(
                    member,
                    summaries::Motion::of(body).translated(scale3(body.lin_vel, time)),
                    col,
                    face,
                );
            }
            if selected.is_none() || time < best {
                best = time;
                selected = Some((index, face, member));
            }
        }
    }
    // A partial result cannot rule out an earlier hit on the linear path.
    if !clear && body.lin_vel != [0.; 3] {
        if let Some(f) = frame {
            f.rollback(mark);
        }
        return None;
    }
    let before = body.rot;
    let Some((index, face, member)) = selected else {
        if body.lin_vel == [0.; 3] {
            return None;
        }
        body.rot = orthonormalize(mul_mat(&axis_angle_matrix(axis, speed * limit), &before));
        body.keep_center(before);
        body.pos = add3(body.pos, scale3(body.lin_vel, limit));
        return Some(limit);
    };
    hits.finish(contacts);
    let material = if body.compound() {
        read_surface_props(ctx, member)
    } else {
        body.surface
    };
    body.rot = orthonormalize(mul_mat(&axis_angle_matrix(axis, speed * best), &before));
    body.keep_center(before);
    body.pos = add3(body.pos, scale3(body.lin_vel, best));
    body.ensure_inertia(ctx);
    round::fixed_impulse(
        ctx,
        body,
        colliders.get(index),
        index,
        surfaces,
        material,
        face,
    );
    Some(best)
}
