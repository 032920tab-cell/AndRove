//! Velocity targets are impulses in the reference frame. A line has one
//! constrained degree of freedom and a plane has two, never three.
use super::*;

#[derive(Clone, Copy)]
enum Limit {
    Magnitude(f64),
    Axes([f64; 3]),
}

#[derive(Clone)]
pub(super) struct Drive {
    axes: [f64; 9],
    dimensions: usize,
    target: [f64; 3],
    limit: Limit,
    follows_self: bool,
    reference: Option<Box<Reference>>,
}

// Most drives are world- or self-relative. Do not reserve a second pose in
// the mover enum for those or for unrelated movers.
#[derive(Clone)]
struct Reference {
    part: String,
    rotation: [f64; 9],
    velocity: [f64; 3],
    reaction: bool,
    bound: Option<(usize, [f64; 9])>,
}

fn pair(ctx: &world::WorldRef, id: &str, name: &str) -> Option<[f64; 2]> {
    let raw = world::get_property(ctx, id, name).ok()?;
    let items = raw.get("$vector2").unwrap_or(&raw).as_array()?;
    let [x, y] = items.as_slice() else {
        return None;
    };
    Some([parse_number_json(x)?, parse_number_json(y)?])
}

fn axes(x: [f64; 3], y: [f64; 3], z: [f64; 3]) -> [f64; 9] {
    [x[0], y[0], z[0], x[1], y[1], z[1], x[2], y[2], z[2]]
}

impl Drive {
    pub(super) fn read(
        ctx: &world::WorldRef,
        id: &str,
        local: [f64; 9],
        att1: Option<&str>,
        in_scope: &impl Fn(&str) -> bool,
    ) -> Option<Self> {
        let relative = read_enum_val(ctx, id, "RelativeTo").unwrap_or(2);
        let mode = read_enum_val(ctx, id, "VelocityConstraintMode").unwrap_or(2);
        let (mut basis, dimensions, target) = match mode {
            0 => {
                let line =
                    normalize3(read_vec3_prop(ctx, id, "LineDirection").unwrap_or([1., 0., 0.]));
                if line == [0.; 3] {
                    return None;
                }
                (
                    axes(line, [0.; 3], [0.; 3]),
                    1,
                    [read_number(ctx, id, "LineVelocity").unwrap_or(0.), 0., 0.],
                )
            }
            1 => {
                let [x, y] = pair(ctx, id, "PlaneVelocity").unwrap_or([0.; 2]);
                if !x.is_finite() || !y.is_finite() {
                    return None;
                }
                let plane = if relative == 2 {
                    let primary = normalize3(
                        read_vec3_prop(ctx, id, "PrimaryTangentAxis").unwrap_or([1., 0., 0.]),
                    );
                    let tangent =
                        read_vec3_prop(ctx, id, "SecondaryTangentAxis").unwrap_or([0., 1., 0.]);
                    let normal = normalize3(cross3(primary, tangent));
                    if normal == [0.; 3] {
                        return None;
                    }
                    axes(primary, cross3(normal, primary), normal)
                } else {
                    IDENTITY_ROT
                };
                (plane, 2, [x, y, 0.])
            }
            _ => (
                IDENTITY_ROT,
                3,
                read_vec3_prop(ctx, id, "VectorVelocity").unwrap_or([0.; 3]),
            ),
        };

        let limit = if read_bool(ctx, id, "ForceLimitsEnabled") == Some(false) {
            Limit::Magnitude(f64::INFINITY)
        } else if dimensions > 1 && read_enum_val(ctx, id, "ForceLimitMode") == Some(1) {
            let forces = if dimensions == 2 {
                let [a, b] = pair(ctx, id, "MaxPlanarAxesForce").unwrap_or([1000.; 2]);
                [a, b, 0.]
            } else {
                read_vec3_allow_inf(ctx, id, "MaxAxesForce").unwrap_or([1000.; 3])
            }
            .map(|f| f.max(0.));
            if forces == [0.; 3] {
                return None;
            }
            Limit::Axes(forces)
        } else {
            let f = read_number_allow_inf(ctx, id, "MaxForce").unwrap_or(1000.);
            if f <= 0. {
                return None;
            }
            Limit::Magnitude(f)
        };
        let reference = if relative == 1 {
            let att = att1?;
            let part = resolve_attachment_part(ctx, att)?;
            if !in_scope(&part) {
                return None;
            }
            let (_, rotation) = read_attachment_world_frame(ctx, att)?;
            let velocity = read_vec3_prop(ctx, &part, "AssemblyLinearVelocity").unwrap_or_default();
            Some(Box::new(Reference {
                part,
                rotation,
                velocity,
                bound: None,
                reaction: read_bool(ctx, id, "ReactionForceEnabled") != Some(false),
            }))
        } else {
            None
        };
        if relative == 0 {
            basis = mul_mat(&local, &basis);
        }
        Some(Self {
            axes: basis,
            dimensions,
            target,
            limit,
            follows_self: relative == 0,
            reference,
        })
    }

    pub(super) fn rebase(&mut self, rot: &[f64; 9]) {
        if self.follows_self {
            self.axes = mul_mat(rot, &self.axes);
        }
    }

    pub(super) fn has_reference(&self) -> bool {
        self.reference.is_some()
    }

    pub(super) fn reaction_part(&self) -> Option<&str> {
        self.reference
            .as_ref()
            .filter(|r| r.reaction)
            .map(|r| r.part.as_str())
    }

    fn correction(
        &self,
        basis: &[f64; 9],
        relative: [f64; 3],
        step_per_mass: f64,
    ) -> ([f64; 3], bool) {
        let current = mul_mat_vec(&transpose_mat(basis), relative);
        let mut diff = [0.; 3];
        let mut horizontal = false;
        for i in 0..self.dimensions {
            let mut d = self.target[i] - current[i];
            if let Limit::Axes(f) = self.limit {
                if f[i] <= 0. {
                    continue;
                }
                let max = f[i] * step_per_mass;
                d = d.clamp(-max, max);
            }
            diff[i] = d;
            horizontal |= basis[i].abs() > 1.0e-4 || basis[6 + i].abs() > 1.0e-4;
        }
        if let Limit::Magnitude(f) = self.limit {
            let cap = f * step_per_mass;
            let len = len3(diff);
            if len > cap {
                diff = scale3(diff, cap / len)
            }
        }
        (mul_mat_vec(basis, diff), horizontal)
    }
}

// Resolve dynamic reference frames once per step. A filtered or anchored
// endpoint supplies velocity but is not written or given an impulse.
pub(super) fn bind(bodies: &mut [SimulatedAssembly]) {
    for i in 0..bodies.len() {
        for k in 0..bodies[i].movers.len() {
            let MoverSpec::LinearVelocity(d) = &bodies[i].movers[k] else {
                continue;
            };
            let Some(r) = &d.reference else { continue };
            let Some(j) = bodies
                .iter()
                .position(|b| b.members.iter().any(|m| m.id == r.part))
            else {
                continue;
            };
            let relative = mul_mat(&transpose_mat(&bodies[j].rot), &r.rotation);
            if let MoverSpec::LinearVelocity(d) = &mut bodies[i].movers[k] {
                if let Some(r) = &mut d.reference {
                    r.bound = Some((j, relative));
                }
            }
        }
    }
}

pub(super) fn solve(bodies: &mut [SimulatedAssembly], h: f64) {
    for i in 0..bodies.len() {
        for k in 0..bodies[i].movers.len() {
            let body = &bodies[i];
            let MoverSpec::LinearVelocity(d) = &body.movers[k] else {
                continue;
            };
            let mut reference = [0.; 3];
            let mut other = None;
            let basis = if let Some(r) = &d.reference {
                let rot = if let Some((j, local)) = r.bound {
                    if j == i {
                        continue;
                    }
                    reference = bodies[j].lin_vel;
                    if r.reaction {
                        other = Some(j);
                    }
                    mul_mat(&bodies[j].rot, &local)
                } else {
                    reference = r.velocity;
                    r.rotation
                };
                mul_mat(&rot, &d.axes)
            } else if d.follows_self {
                mul_mat(&body.rot, &d.axes)
            } else {
                d.axes
            };
            let inv0 = 1. / body.mass;
            let inv1 = other.map_or(0., |j| 1. / bodies[j].mass);
            let sum = inv0 + inv1;
            let (delta, horizontal) = d.correction(&basis, sub3(body.lin_vel, reference), h * sum);
            bodies[i].lin_vel = add3(body.lin_vel, scale3(delta, inv0 / sum));
            bodies[i].horizontal_drive |= horizontal;
            if let Some(j) = other {
                bodies[j].lin_vel = sub3(bodies[j].lin_vel, scale3(delta, inv1 / sum));
                bodies[j].horizontal_drive |= horizontal;
            }
        }
    }
}
