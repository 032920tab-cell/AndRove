//! Welded non-character bodies take one impulse as an assembly, but
//! their solid geometry is the union of the collidable members. Transform
//! each shape once per substep, relative to the moving root, so overlap
//! corrections do not invalidate the cache. No scratch for loose parts.
use super::*;

#[derive(Default)]
pub(super) struct Shapes {
    ranges: Vec<Option<Range>>,
    pieces: Vec<Piece>,
}

struct Range {
    area: Aabb3,
    first: usize,
    end: usize,
}

#[derive(Clone, Copy)]
struct Piece {
    bounds: Aabb3,
    index: usize,
}

impl Aabb3 {
    fn offset(self, by: [f64; 3]) -> Self {
        Self {
            min: add3(self.min, by),
            max: add3(self.max, by),
        }
    }
}

impl SimulatedAssembly {
    pub(super) fn compound(&self) -> bool {
        self.humanoid_id.is_none() && !self.members.is_empty()
    }

    fn contact_id(&self, part: usize) -> (&str, bool) {
        if self.compound() {
            let m = &self.members[part];
            (&m.id, m.can_touch)
        } else {
            (&self.root_id, self.can_touch)
        }
    }
}

impl MemberInit {
    fn relative_box(&self, rot: [f64; 9]) -> Aabb3 {
        let center = mul_mat_vec(&rot, self.rel_pos);
        let orientation = mul_mat(&rot, &self.rel_rot);
        let extents = world_extents(&orientation, self.half_size.map(|v| v.max(0.05)));
        Aabb3::from_center_extents(center, extents)
    }
}
impl Shapes {
    pub(super) fn prepare(&mut self, bodies: &[SimulatedAssembly]) {
        self.ranges.clear();
        self.pieces.clear();
        for (id, body) in bodies.iter().enumerate() {
            if !body.can_collide || !body.compound() {
                continue;
            }
            let first = self.pieces.len();
            for (index, m) in body
                .members
                .iter()
                .enumerate()
                .filter(|(_, m)| m.can_collide)
            {
                self.pieces.push(Piece {
                    bounds: m.relative_box(body.rot),
                    index,
                });
            }
            if let Some((head, rest)) = self.pieces[first..].split_first() {
                let mut area = head.bounds;
                for m in rest {
                    area.include(m.bounds);
                }
                if self.ranges.is_empty() {
                    self.ranges.resize_with(bodies.len(), || None);
                }
                self.ranges[id] = Some(Range {
                    area,
                    first,
                    end: self.pieces.len(),
                });
            }
        }
    }
    #[inline]
    pub(super) fn bounds(&self, id: usize, body: &SimulatedAssembly) -> Aabb3 {
        match self.ranges.get(id).and_then(Option::as_ref) {
            None => body.contact_bounds(),
            Some(range) => range.area.offset(body.pos),
        }
    }

    fn pieces(&self, id: usize, body: &SimulatedAssembly) -> impl Iterator<Item = Piece> + '_ {
        let range = self.ranges[id].as_ref();
        let loose = range.is_none().then(|| Piece {
            index: 0,
            bounds: body.contact_bounds(),
        });
        let pos = body.pos;
        let list = range.map_or(&[][..], |r| &self.pieces[r.first..r.end]);
        loose.into_iter().chain(list.iter().map(move |p| Piece {
            index: p.index,
            bounds: p.bounds.offset(pos),
        }))
    }

    pub(super) fn narrow(
        &self,
        i: usize,
        a: &SimulatedAssembly,
        j: usize,
        b: &SimulatedAssembly,
        ignored: &HashMap<String, HashSet<String>>,
        contacts: &mut BTreeSet<(String, String)>,
    ) -> Option<(Aabb3, Aabb3)> {
        let ba = self.bounds(i, a);
        let bb = self.bounds(j, b);
        if !ba.overlaps(&bb, 0.) {
            return None;
        }
        let mut best = None;
        let mut deepest = 0.;
        for left in self.pieces(i, a) {
            if !left.bounds.overlaps(&bb, 0.) {
                continue;
            }
            let (aid, touch_a) = a.contact_id(left.index);
            for right in self.pieces(j, b) {
                let (x, y) = (left.bounds, right.bounds);
                let mut depth = f64::INFINITY;
                for axis in 0..3 {
                    depth = depth.min(x.max[axis].min(y.max[axis]) - x.min[axis].max(y.min[axis]));
                    if depth <= 0. {
                        break;
                    }
                }
                if depth <= 0. {
                    continue;
                }
                let (bid, touch_b) = b.contact_id(right.index);
                if !ignored.is_empty() && ignored.get(aid).is_some_and(|set| set.contains(bid)) {
                    continue;
                }
                if touch_a && touch_b {
                    insert_ordered_pair(contacts, aid, bid);
                }
                // A shared face spanning two hull pieces produces one
                // impulse, but touch events still name each hit piece.
                if depth > deepest {
                    best = Some((x, y));
                    deepest = depth;
                }
            }
        }
        best
    }
}

// Translations are measured from the root. Each member may limit the
// same movement, but only the nearest face (or tied faces) is touched.
impl Shapes {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn sweep<const AXIS: usize>(
        &self,
        id: usize,
        body: &SimulatedAssembly,
        colliders: Colliders<'_>,
        ignore: &HashMap<String, HashSet<String>>,
        delta: f64,
        contacts: &mut BTreeSet<(String, String)>,
    ) -> (f64, Option<usize>) {
        let mut next = body.pos[AXIS] + delta;
        let mut surface = None;
        let mut hits = SweepContacts::default();
        let mut path = [0.; 3];
        path[AXIS] = delta;
        let positive = delta > 0.;
        let initial = body.pos[AXIS];
        let mut clip = |p: Piece| {
            let (member, touch) = body.contact_id(p.index);
            let bounds = p.bounds;
            let (near, slack) = if positive {
                (bounds.max[AXIS], if AXIS == 1 { 0.25 } else { 0.15 })
            } else {
                (bounds.min[AXIS], if AXIS == 1 { 0.35 } else { 0.15 })
            };
            let relative = near - initial;
            for (index, col) in colliders.nearby(bounds.swept(path)) {
                if !col.can_collide
                    || (body.character_id.is_some() && col.character_ancestor == body.character_id)
                {
                    continue;
                }
                let obstacle = col.bounds;
                let overlaps = |axis: usize| {
                    let inset = if axis == 1 { 0.001 } else { 0.0001 };
                    bounds.max[axis] - inset > obstacle.min[axis]
                        && bounds.min[axis] + inset < obstacle.max[axis]
                };
                if !overlaps((AXIS + 1) % 3) || !overlaps((AXIS + 2) % 3) {
                    continue;
                }
                let candidate = if positive {
                    let edge = obstacle.min[AXIS];
                    if near > edge + slack
                        || next + relative < edge - if AXIS == 1 { 1e-4 } else { 0. }
                    {
                        continue;
                    }
                    edge - relative
                } else {
                    let edge = obstacle.max[AXIS];
                    if near < edge - slack
                        || next + relative > edge + if AXIS == 1 { 1e-4 } else { 0. }
                    {
                        continue;
                    }
                    edge - relative
                };
                if (if positive {
                    candidate > next + 1e-6
                } else {
                    candidate < next - 1e-6
                }) && (surface.is_some() || !positive)
                {
                    continue;
                }
                if !ignore.is_empty()
                    && if body.humanoid_id.is_some() {
                        assembly_ignores_part(body, &col.id, ignore)
                    } else {
                        ignore
                            .get(member)
                            .is_some_and(|s| s.contains(col.id.as_ref()))
                    }
                {
                    continue;
                }
                let closer = if positive {
                    candidate < next - 1e-6
                } else {
                    candidate > next + 1e-6
                };
                hits.consider(member, touch, col, closer);
                next = if positive {
                    next.min(candidate)
                } else {
                    next.max(candidate)
                };
                surface = Some(index);
            }
        };
        if body.compound() {
            for p in self.pieces(id, body) {
                clip(p);
            }
        } else {
            clip(Piece {
                index: 0,
                bounds: body.contact_bounds(),
            });
        }
        hits.finish(contacts);
        (next, surface)
    }
}
