//! VehicleSeat drives legacy surface hinges on its rigid chassis, never
//! modern HingeConstraints or wheels beyond a second flexible link.
use super::*;

#[derive(Clone, Copy)]
struct Control {
    center: [f64; 3],
    right: [f64; 3],
    travel: f64,
    turn: f64,
    limit: f64,
    torque: f64,
}

#[derive(Default)]
pub(super) struct Vehicles {
    chassis: HashMap<String, usize, foldhash::fast::RandomState>,
    controls: Vec<Control>,
}

impl Vehicles {
    pub(super) fn read(ctx: &world::WorldRef, root: &str) -> Self {
        let mut result = Self::default();
        let seats = ctx.borrow().nodes.class_ids("VehicleSeat");
        for seat in seats {
            if result.chassis.contains_key(&seat)
                || !in_world_root(&ctx.borrow(), &seat, root)
                || read_bool(ctx, &seat, "Disabled") == Some(true)
            {
                continue;
            }
            let input = |key: &str| read_number(ctx, &seat, key).unwrap_or(0.).clamp(-1., 1.);
            let throttle = input("ThrottleFloat");
            let steer = input("SteerFloat");
            if throttle == 0. && steer == 0. {
                continue;
            }
            let torque = read_number(ctx, &seat, "Torque").unwrap_or(10.).max(0.);
            if torque == 0. {
                continue;
            }
            let Some((center, frame)) = read_part_frame(ctx, &seat) else {
                continue;
            };
            let Ok(graph) = joint_graph::Graph::build(ctx, joint_graph::Scope::Rigid) else {
                continue;
            };
            let Ok(parts) = graph.connected(&seat, true) else {
                continue;
            };
            let limit = read_number(ctx, &seat, "MaxSpeed").unwrap_or(25.).max(0.);
            let turn = steer * read_number(ctx, &seat, "TurnSpeed").unwrap_or(1.);
            let index = result.controls.len();
            result.controls.push(Control {
                center,
                right: col0(&frame),
                travel: throttle * limit,
                turn,
                limit,
                torque,
            });
            for part in parts.into_iter().chain(std::iter::once(seat)) {
                result.chassis.entry(part).or_insert(index);
            }
        }
        result
    }

    pub(super) fn motor(
        &self,
        ctx: &world::WorldRef,
        joint: &str,
        a: &str,
        b: &str,
    ) -> cylinder::Spin {
        let passive = cylinder::Spin::passive_hinge;
        let (index, wheel, sign) = match (self.chassis.get(a), self.chassis.get(b)) {
            (Some(i), None) => (*i, b, -1.),
            (None, Some(i)) => (*i, a, 1.),
            _ => return passive(),
        };
        let control = self.controls[index];
        let Some(((pivot, axle), _)) = physics_joints::rotate_frames(ctx, joint, a, b) else {
            return passive();
        };
        let alignment = dot3(col0(&axle), control.right);
        if alignment.abs() < 1e-5 {
            return passive();
        }
        let Some(size) = read_part_size(ctx, wheel) else {
            return passive();
        };
        let Some((_, local)) =
            physics_joints::rotate_offset(ctx, joint, if wheel == b { "C1" } else { "C0" })
        else {
            return passive();
        };
        // Drive the physical rim, not the visual bounds of a stretched
        // sphere or cylinder. Axle thickness does not set rolling speed.
        let shape = geometry::simulation_shape(&ctx.borrow(), wheel);
        let half = geometry::collision_half(scale3(size, 0.5), shape.into());
        let axis = col0(&local);
        let radius = match shape {
            0 => half[0],
            2 => half[1].max(half[0] * axis[1].hypot(axis[2])),
            _ => (0..3)
                .map(|i| half[i] * axis[(i+1)%3].hypot(axis[(i+2)%3]))
                .fold(0., f64::max),
        };
        if radius < 1e-5 {
            return passive();
        }
        // Differential steering: a positive turn slows the right wheel.
        let side = dot3(sub3(pivot, control.center), control.right);
        let speed = (control.travel - control.turn * side).clamp(-control.limit, control.limit);
        cylinder::Spin::wheel(sign * alignment * speed / radius, control.torque)
    }
}
