//! Resolve attachments once when collecting controls. Borrow the part
//! ids from this WorldRoot; cross-world joints never enter the solver.
use super::*;

pub(super) struct JointInputs<'a> {
    pub id: &'a str,
    pub cls: &'a str,
    pub att0: String,
    pub att1: String,
    pub part0: &'a str,
    pub part1: &'a str,
}

impl<'a> JointInputs<'a> {
    pub(super) fn read(
        ctx: &world::WorldRef,
        id: &'a str,
        cls: &'a str,
        scan: &'a WorkspaceScan,
    ) -> Option<Self> {
        if cls == "AnimationConstraint" && animation::Drive::read(ctx, id).is_none() {
            return None;
        }
        let part = |att: &str| {
            let id = resolve_attachment_part(ctx, att)?;
            scan.parts
                .get(*scan.set.get(id.as_str())?)
                .map(AsRef::as_ref)
        };
        let att0 = read_ref(ctx, id, "Attachment0")?;
        let att1 = read_ref(ctx, id, "Attachment1")?;
        let part0 = part(&att0)?;
        let part1 = part(&att1)?;
        (part0 != part1).then_some(Self {
            id,
            cls,
            att0,
            att1,
            part0,
            part1,
        })
    }

    // A slack rope or a one-way force should not recruit passive bodies.
    fn coupled(&self, ctx: &world::WorldRef) -> bool {
        if self.cls == "SpringConstraint" {
            return read_bool(ctx, self.id, "LimitsEnabled") == Some(true)
                || (read_number_allow_inf(ctx, self.id, "MaxForce").unwrap_or(f64::INFINITY) > 0.
                    && ["Stiffness", "Damping"]
                        .iter()
                        .any(|key| read_number(ctx, self.id, key).unwrap_or(0.) > 0.));
        }
        if self.cls == "RopeConstraint" {
            let length = read_number(ctx, self.id, "Length").unwrap_or(5.).max(0.);
            if physics_winch::Winch::read(ctx, self.id, length).is_some() {
                return true;
            }
            let Some((a, _)) = read_attachment_world_frame(ctx, &self.att0) else {
                return false;
            };
            let Some((b, _)) = read_attachment_world_frame(ctx, &self.att1) else {
                return false;
            };
            return len3(sub3(a, b)) >= length - 1e-5;
        }
        matches!(
            self.cls,
            "BallSocketConstraint"
                | "AnimationConstraint"
                | "RodConstraint"
                | "HingeConstraint"
                | "PrismaticConstraint"
                | "PlaneConstraint"
                | "TorsionSpringConstraint"
                | "UniversalConstraint"
                | "CylindricalConstraint"
        )
    }
}

// Propagate through explicitly coupled, unanchored parts, including
// welded members. Active seeds retain their order; add passive members
// in scene order, independent of the order in which joints were created.
pub(super) fn wake_connected<'a>(
    ctx: &world::WorldRef,
    joints: &[JointInputs<'a>],
    scan: &'a WorkspaceScan,
    scene: &Scene,
    graph: &joint_graph::Graph,
    excluded: Option<&str>,
    active: &mut Vec<&'a str>,
    passive: &mut Vec<&DynamicPart>,
) {
    if active.is_empty() {
        return;
    }
    let mut neighbors = HashMap::<&str, Vec<&str>, foldhash::fast::RandomState>::default();
    let mut known = HashSet::<&str, foldhash::fast::RandomState>::default();
    let mut fixed = HashSet::<&str, foldhash::fast::RandomState>::default();
    let dynamic = |id: &str| excluded != Some(id) && scene.moving_part(&scan.set, id).is_some();
    let mut connect = |a, b| {
        neighbors.entry(a).or_default().push(b);
        neighbors.entry(b).or_default().push(a);
    };
    for joint in joints {
        let (a, b) = (joint.part0, joint.part1);
        if !dynamic(a) || !dynamic(b) || !joint.coupled(ctx) {
            continue;
        }
        for id in [a, b] {
            if !graph.incident.contains_key(id) || !known.insert(id) {
                continue;
            }
            let members = graph.connected(id, true).unwrap_or_default();
            let mut ids = members.iter().filter_map(|m| {
                scan.set
                    .get(m.as_str())
                    .and_then(|&i| scan.parts.get(i))
                    .map(AsRef::as_ref)
            });
            if ids.clone().any(|p| !dynamic(p)) {
                fixed.insert(id);
                for member in ids {
                    known.insert(member);
                    fixed.insert(member);
                }
            } else {
                for member in &mut ids {
                    known.insert(member);
                    connect(id, member);
                }
            }
        }
        if !fixed.contains(a) && !fixed.contains(b) {
            connect(a, b);
        }
    }
    if neighbors.is_empty() {
        return;
    }
    let mut awake = HashSet::<&str, foldhash::fast::RandomState>::default();
    let mut pending = Vec::new();
    for &seed in active.iter() {
        if neighbors.contains_key(seed) && awake.insert(seed) {
            pending.push(seed);
        }
    }
    while let Some(id) = pending.pop() {
        for &other in &neighbors[id] {
            if awake.insert(other) {
                pending.push(other);
            }
        }
    }
    if !awake.is_empty() {
        passive.retain(|p| {
            let id = scan.parts[p.index].as_ref();
            if awake.contains(id) {
                active.push(id);
                false
            } else {
                true
            }
        });
    }
}
