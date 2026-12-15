//! Open pivot chains: eliminate three translation equations per joint.
//! The velocity blocks include the spin at one pivot induced by impulses
//! at the other pivot on the same body. Angular freedoms stay unconstrained.
use super::*;

type V = [f64; 3];
type M = [f64; 9];
const AXES: [V; 3] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

#[derive(Default)]
pub(super) struct System {
    paths: Vec<Vec<(usize, bool)>>,
    rows: Vec<Row>,
}

struct Row {
    shift: V,
    impulse: V,
    inverse_mass: f64,
    inverse: M,
    lower: M,
    coupling: f64,
}

fn ends(mc: &MechanicalConstraintSpec, reverse: bool) -> [&ConstraintEndpoint; 2] {
    if reverse {
        [&mc.ep1, &mc.ep0]
    } else {
        [&mc.ep0, &mc.ep1]
    }
}

fn pivot(mc: &MechanicalConstraintSpec) -> bool {
    matches!(
        mc.kind,
        ConstraintKind::Socket(_)
            | ConstraintKind::Rod { length: 0., .. }
            | ConstraintKind::Rope { length: 0., .. }
            | ConstraintKind::Spring {
                limits_enabled: true,
                max_length: 0.,
                ..
            }
    )
}

impl System {
    pub(super) fn prepare(
        joints: &[MechanicalConstraintSpec],
        linked: &[usize],
        count: usize,
    ) -> Self {
        let mut result = Self::default();
        if linked
            .iter()
            .filter(|&&i| pivot(&joints[i]))
            .nth(1)
            .is_none()
        {
            return result;
        }
        let mut adjacent = vec![[None; 2]; count];
        let mut degree = vec![0usize; count];
        for &i in linked {
            if !pivot(&joints[i]) {
                continue;
            }
            for b in ends(&joints[i], false).iter().filter_map(|ep| ep.body()) {
                if degree[b] < 2 {
                    adjacent[b][degree[b]] = Some(i);
                }
                degree[b] += 1;
            }
        }
        let mut seen = vec![false; joints.len()];
        for &start in linked {
            if seen[start] || !pivot(&joints[start]) {
                continue;
            }
            let [a, b] =
                ends(&joints[start], false).map(|ep| ep.body().is_some_and(|id| degree[id] == 2));
            if a == b {
                continue;
            }
            let mut path = Vec::new();
            let (mut i, mut reversed) = (start, a);
            while !seen[i] {
                seen[i] = true;
                path.push((i, reversed));
                let Some(id) = ends(&joints[i], reversed)[1].body() else {
                    break;
                };
                if degree[id] != 2 {
                    break;
                }
                let Some(next) = adjacent[id].into_iter().flatten().find(|&n| n != i) else {
                    break;
                };
                reversed = joints[next].ep1.body() == Some(id);
                i = next;
            }
            if path.len() > 1 {
                result.paths.push(path);
            }
        }
        result
    }
    pub(super) fn solve(
        &mut self,
        joints: &[MechanicalConstraintSpec],
        bodies: &mut [SimulatedAssembly],
        readings: &mut loads::Readings,
        h: f64,
    ) {
        for path in &self.paths {
            self.rows.clear();
            if !factor(path, joints, bodies, &mut self.rows) {
                continue;
            }
            for k in (1..path.len()).rev() {
                let (before, after) = self.rows.split_at_mut(k);
                let prev = &mut before[k - 1];
                let next = &after[0];
                prev.shift = sub3(
                    prev.shift,
                    scale3(next.shift, prev.inverse_mass * next.coupling),
                );
                prev.impulse = sub3(
                    prev.impulse,
                    mul_mat_vec(
                        &prev.inverse,
                        mul_mat_vec(&transpose_mat(&next.lower), next.impulse),
                    ),
                );
            }
            for (&(i, rev), row) in path.iter().zip(&self.rows) {
                let mc = &joints[i];
                loads::solve(
                    readings.get_mut(i).map(|r| &mut r.1),
                    mc,
                    bodies,
                    h,
                    |bodies| {
                        for (ep, sign) in ends(mc, rev).into_iter().zip([1., -1.]) {
                            if let Some(id) = ep.body() {
                                let body = &mut bodies[id];
                                let delta = scale3(row.shift, sign / body.mass);
                                body.pos = add3(body.pos, delta);
                                if delta[1] > 1e-4 {
                                    body.grounded = false;
                                }
                                let point = eval_endpoint(ep, bodies).0;
                                ep.push(bodies, point, scale3(row.impulse, sign));
                            }
                        }
                    },
                );
            }
        }
    }
}

// Block Thomas elimination. Position correction translates centers only,
// so its three equations share the same scalar factorization. Defer all
// writes until the complete path succeeds (two fixed ends can be singular).
fn factor(
    path: &[(usize, bool)],
    joints: &[MechanicalConstraintSpec],
    bodies: &[SimulatedAssembly],
    rows: &mut Vec<Row>,
) -> bool {
    let mut previous = [0.; 3];
    for &(i, rev) in path {
        let [a, b] = ends(&joints[i], rev);
        let (p, _, v, _, ma, _) = eval_endpoint(a, bodies);
        let (q, _, u, _, mb, _) = eval_endpoint(b, bodies);
        let mut rhs = sub3(u, v);
        let mut shift = sub3(q, p);
        let mut diagonal = ma + mb;
        let mut block = flat(AXES.map(|axis| {
            add3(
                a.point_delta(bodies, p, axis),
                b.point_delta(bodies, q, axis),
            )
        }));
        let mut lower = [0.; 9];
        if let Some(prev) = rows.last() {
            let Some(id) = a.body() else {
                return false;
            };
            let body = &bodies[id];
            let arm = sub3(p, body.center());
            let other = sub3(previous, body.center());
            lower = transpose_mat(&flat(AXES.map(|axis| {
                let spin = body.spin(cross3(other, axis));
                scale3(add3(scale3(axis, ma), cross3(spin, arm)), -1.)
            })));
            let correction = mul_mat(&mul_mat(&lower, &prev.inverse), &transpose_mat(&lower));
            for j in 0..9 {
                block[j] -= correction[j];
            }
            rhs = sub3(rhs, mul_mat_vec(&lower, prev.impulse));
            diagonal -= ma * ma * prev.inverse_mass;
            shift = add3(shift, scale3(prev.shift, ma));
        }
        if diagonal <= (ma + mb) * 1e-10 {
            return false;
        }
        let matrix = std::array::from_fn(|k| [block[3 * k], block[3 * k + 1], block[3 * k + 2]]);
        let mut inverse = [0.; 9];
        for (chunk, axis) in inverse.chunks_exact_mut(3).zip(AXES) {
            let Ok(x) = geometry::assembly_inertia::solve(matrix, axis) else {
                return false;
            };
            chunk.copy_from_slice(&x);
        }
        rows.push(Row {
            shift: scale3(shift, diagonal.recip()),
            impulse: mul_mat_vec(&inverse, rhs),
            inverse_mass: diagonal.recip(),
            inverse,
            lower,
            coupling: if rows.is_empty() { 0. } else { -ma },
        });
        previous = q;
    }
    true
}
fn flat([a, b, c]: [V; 3]) -> M {
    [a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2]]
}
