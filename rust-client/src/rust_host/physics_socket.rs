//! Ball and universal joints share a pivot and optional primary-axis cone.
use super::*;

use crate::owned_part_dynamics::JointInertia;
use crate::owned_part_poses::PartFrame;
pub(super) struct End<'a> {
    body: Option<&'a mut PartFrame>,
    inv_mass: f64,
    inverse: JointInertia<'a>,
    offset: [f64;3],
    axes: [f64;9],
    linear: [f64;3],
    spin: [f64;3],
}

impl<'a> End<'a> {
    pub(super) fn moving(body:&'a mut PartFrame,m:f64,inverse:JointInertia<'a>,offset:[f64;3],axes:[f64;9]) -> Self {
        Self { linear:body.linear,spin:body.angular,body:Some(body),inv_mass:m.recip(),inverse,offset,axes }
    }

    pub(super) fn fixed(point:[f64;3],axes:[f64;9],linear:[f64;3],spin:[f64;3]) -> Self {
        Self {body:None,inv_mass:0.,inverse:JointInertia {diagonal:[0.;3],wedge:None},offset:point,axes,linear,spin}
    }

    fn frame(&self) -> [f64;9] {
        self.body.as_ref().map_or(self.axes,|b|mul_mat(&b.rotation,&self.axes))
    }

    fn response(&self,t:[f64;3]) -> [f64;3] {
        let Some(b) = &self.body else { return [0.;3] };
        self.inverse.response(&b.rotation,t)
    }

    fn turn(&mut self,n:[f64;3],angle:f64) {
        if angle.abs()<1e-12 { return; }
        if let Some(b) = &mut self.body {
            let center = self.inverse.center(b);
            b.rotation = orthonormalize(mul_mat(&axis_angle_matrix(n,angle),&b.rotation));
            if let Some(w) = self.inverse.wedge {
                b.position = sub3(center,mul_mat_vec(&b.rotation,w.0));
            }
        }
    }

    fn arm(&self) -> [f64;3] {
        let arm = self.inverse.wedge.map_or(self.offset,|w|sub3(self.offset,w.0));
        self.body.as_ref().map_or([0.;3],|b|mul_mat_vec(&b.rotation,arm))
    }

    fn point(&self) -> [f64;3] {
        self.body.as_ref().map_or(self.offset,|b|add3(b.position,mul_mat_vec(&b.rotation,self.offset)))
    }

    fn finish(self,shift:[f64;3]) {
        if let Some(b) = self.body {
            b.position = add3(b.position,scale3(shift,self.inv_mass));
            b.linear = self.linear;
            b.angular = self.spin;
        }
    }
}

#[test]
fn received_inclined_rail_stop_and_coupled_impacts() {
    for d in [-1_f64,1.] {
        for (vx,wy,angle_sign,slide,spin) in [
            (0.,0.,1.,0.,1.25),
            (11.,-2.,1.,-3.5,1.),
            (3.,2.,-1.,-3.5,-2.5),
        ] {
            let end = -10.*d;
            let angle = 45.*d*angle_sign;
            let settings = serde_json::json!({
                "InclinationAngle":90.,"LimitsEnabled":true,"AngularLimitsEnabled":true,
                "LowerLimit":end.min(0.),"UpperLimit":end.max(0.),
                "LowerAngle":angle.min(0.),"UpperAngle":angle.max(0.),
                "Restitution":0.5,"AngularRestitution":0.5,
                "AngularVelocity":10.*d,"MotorMaxTorque":11200.
            });
            let rail = Rail::received(0,Some(i64::from(vx==0.)),|key|settings.get(key).cloned());
            let mut part = PartFrame {id:1,position:[0.,0.,-2.],rotation:IDENTITY_ROT,
                linear:[vx*d,0.,0.],angular:[0.,wy*d,0.]};
            let a = End::fixed([0.;3],IDENTITY_ROT,[0.;3],[0.;3]);
            let b = End::moving(&mut part,8.,JointInertia {diagonal:[3./16.;3],wedge:None},
                [0.,0.,2.],[0.,-1.,0.,1.,0.,0.,0.,0.,1.]);
            rail.solve(a,b,1./240.,true);
            let speed = part.linear[0]+2.*part.angular[1];
            assert!((speed-slide*d).abs()<1e-8,"vx={vx} {part:?}");
            assert!((part.angular[1]-spin*d).abs()<1e-8,"vx={vx} {part:?}");
        }
    }
}

impl Rail {
    pub(super) fn solve(&self,mut a:End,mut b:End,h:f64,before:bool) {
        let ConstraintKind::Prismatic {ref spin,limits_enabled,lower_limit,upper_limit,restitution,..} = self.0
            else { return };
        let inclined = |frame| spin.as_ref().map_or(frame,|s|mul_mat(&frame,&s.incline));
        let ra = inclined(a.frame());
        let rb = b.frame();
        let correction = if spin.is_some() { Some(swing(&ra,&rb)) } else { slider::rotation_error(&ra,&rb) };
        let rotate = |a:&mut End,b:&mut End,n,error:f64| {
            let ia = dot3(n,a.response(n));
            let ib = dot3(n,b.response(n));
            if ia+ib>0. {
                a.turn(n,error*ia/(ia+ib));
                b.turn(n,-error*ib/(ia+ib));
            }
        };
        if let Some((n,error)) = correction { rotate(&mut a,&mut b,n,error); }
        let mut twist_stop = None;
        if let Some(s) = spin {
            if let Some((lo,hi,bounce)) = s.limits {
                let angle = s.angle(&a.frame(),&b.frame());
                if let Some(side) = AngularStop::at(angle,lo,hi) {
                    let n = col0(&b.frame());
                    rotate(&mut a,&mut b,n,angle-angle.clamp(lo,hi));
                    twist_stop = Some((side,bounce));
                }
            }
        }
        let (fa,fb) = (a.frame(),b.frame());
        let rail = col0(&fa);
        let offset = sub3(b.point(),a.point());
        let raw = dot3(offset,rail);
        let (lo,hi) = (lower_limit.min(upper_limit),lower_limit.max(upper_limit));
        let (station,stop) = if limits_enabled {(raw.clamp(lo,hi),slider::Stop::at(raw,lo,hi))}
            else {(raw,slider::Stop::Free)};
        let travel = scale3(rail,station);
        // Evaluate both velocities at the carriage, not the base of the rail.
        let (r,t) = (add3(a.arm(),travel),b.arm());
        let v = sub3(add3(b.linear,cross3(b.spin,t)),add3(a.linear,cross3(a.spin,r)));
        let w = sub3(b.spin,a.spin);
        let sum = a.inv_mass+b.inv_mass;
        let axes = [rail,col1(&fa),cross3(rail,col1(&fa)),col0(&fb),col1(&fb),cross3(col0(&fb),col1(&fb))];
        let speed = dot3(v,rail);
        let rate = dot3(w,axes[3]);
        let mut rhs:[f64;6] = std::array::from_fn(|i|-dot3(axes[i],if i<3 {v} else {w}));
        let mut caps = [f64::INFINITY;6];
        let slide_target = stop.target(speed,restitution).unwrap_or(0.);
        let twist_target = twist_stop.map_or(0.,|(side,bounce)| {
            if side.blocks(rate) && !matches!(side,AngularStop::Locked) { -rate*bounce } else { 0. }
        });
        let slide_side = match stop {
            slider::Stop::Lower => Some(AngularStop::Lower),
            slider::Stop::Upper => Some(AngularStop::Upper),
            slider::Stop::Locked => Some(AngularStop::Locked),
            slider::Stop::Free => None,
        };
        let stops = [(slide_side,slide_target-speed),(twist_stop.map(|t|t.0),twist_target-rate)];
        if let Some(motor) = before.then(||slider::drive_limits(&self.0,station,h)).flatten() {
            rhs[0] = motor.change(speed);
            caps[0] = if stop.permits(speed) {motor.max_impulse} else {0.};
        } else { caps[0] = 0.; }
        if let Some(s) = spin {
            if before && !twist_stop.is_some_and(|(side,_)|side.blocks(rate)) {
                (rhs[3],caps[3]) = s.request(rate,h,&fa,&fb);
            } else { caps[3] = 0.; }
        }
        // Solve the six impulse rows together: even a pure slide motor
        // produces torque if either socket is off-center.
        let mut matrix = [[0.;6];6];
        for (j,n) in axes.into_iter().enumerate() {
            let (push,turn) = if j<3 {(n,[0.;3])} else {([0.;3],n)};
            let wa = a.response(add3(turn,cross3(r,push)));
            let wb = b.response(add3(turn,cross3(t,push)));
            let dv = add3(scale3(push,sum),add3(cross3(wa,r),cross3(wb,t)));
            for i in 0..6 {
                matrix[i][j] = dot3(axes[i],if i<3 {dv} else {add3(wa,wb)});
            }
        }
        let Some(j) = rail_impulse(matrix,rhs,caps,stops) else { return };
        let combine = |i:usize|add3(scale3(axes[i],j[i]),add3(scale3(axes[i+1],j[i+1]),scale3(axes[i+2],j[i+2])));
        let (push,turn) = (combine(0),combine(3));
        a.linear = sub3(a.linear,scale3(push,a.inv_mass));
        b.linear = add3(b.linear,scale3(push,b.inv_mass));
        a.spin = sub3(a.spin,a.response(add3(turn,cross3(r,push))));
        b.spin = add3(b.spin,b.response(add3(turn,cross3(t,push))));
        let shift = scale3(sub3(offset,travel),sum.recip());
        a.finish(shift);
        b.finish(scale3(shift,-1.));
    }
}

// Eliminate the four locked directions first. The remaining 2x2
// slide/twist system can use the existing bounded motor solver.
fn rail_impulse(mut m:[[f64;6];6],mut rhs:[f64;6],caps:[f64;6],
    stops:[(Option<AngularStop>,f64);2]) -> Option<[f64;6]> {
    let requested = [rhs[0],rhs[3]];
    let locked = [1,2,4,5];
    for k in locked {
        let pivot = m[k][k];
        if !(pivot>0.) { return None; }
        for x in &mut m[k] { *x /= pivot; }
        rhs[k] /= pivot;
        for i in 0..6 {
            if i==k { continue; }
            let factor = m[i][k];
            for j in 0..6 { m[i][j] -= factor*m[k][j]; }
            rhs[i] -= factor*rhs[k];
        }
    }
    let response = [[m[0][0],m[0][3],0.],[m[3][0],m[3][3],0.],[0.,0.,1.]];
    let bias = [requested[0]-rhs[0],requested[1]-rhs[3]];
    // Try free motion, each stop alone, then both. A stop can supply
    // impulse beyond the actuator budget, but cannot pull a separating
    // carriage back if the other reaction already cleared its target.
    let [x,y,_] = (0..4).find_map(|mask| {
        let mut target = [rhs[0],rhs[3],0.];
        let mut bounds = [caps[0],caps[3],0.];
        for i in 0..2 {
            if mask & (1<<i) != 0 {
                stops[i].0?;
                target[i] = stops[i].1-bias[i];
                bounds[i] = f64::INFINITY;
            }
        }
        let impulse = align::bounded_impulse(response,target,bounds)?;
        for i in 0..2 {
            let (Some(side),goal) = stops[i] else { continue };
            let error = bias[i]+dot3(response[i],impulse)-goal;
            if error.abs()>1e-10 && side.blocks(error) { return None; }
            if mask & (1<<i) != 0 && !matches!(side,AngularStop::Locked)
                && side.blocks(impulse[i]) && impulse[i].abs()>caps[3*i]+1e-10 { return None; }
        }
        Some(impulse)
    })?;
    rhs[0] = x;
    rhs[3] = y;
    for i in locked { rhs[i] -= m[i][0]*x+m[i][3]*y; }
    rhs.iter().all(|v|v.is_finite()).then_some(rhs)
}

impl Socket {
    pub(super) fn swing_limits(self) -> Option<(f64, f64, f64)> {
        let max = self.cone?;
        (max > 0. && max < std::f64::consts::PI).then_some((-max, max, self.restitution))
    }

    pub(super) fn planar(self, a: &[f64; 9], b: &[f64; 9], axis: [f64; 3]) -> bool {
        // A universal joint must keep its secondary axes perpendicular
        // throughout the motion, not just at the initial position.
        !self.universal || (dot3(col1(a), col1(b)).abs() < 1e-6
            && (len3(cross3(axis, col1(a))) < 1e-6 || len3(cross3(axis, col1(b))) < 1e-6))
    }

    pub(super) fn torsion_stop(mut a:End,mut b:End,spring:torsion::Spring) {
        let Some(limit) = spring.limit else { return };
        let (ra,rb) = (a.frame(),b.frame());
        let error = torsion::angle(&ra,&rb)-limit;
        let axis = torsion::axis(&ra,&rb,sub3(b.spin,a.spin));
        if limit==0. {
            let ia = dot3(axis,a.response(axis));
            let ib = dot3(axis,b.response(axis));
            if ia+ib<=0. { return; }
            a.turn(axis,error*ia/(ia+ib));
            b.turn(axis,-error*ib/(ia+ib));
            // Project the two swing directions together for unequal inertias.
            let x = col0(&a.frame());
            let y = cross3(col1(&a.frame()),x);
            let response = |n|add3(a.response(n),b.response(n));
            let (u,v) = (response(x),response(y));
            let rel = sub3(b.spin,a.spin);
            let [jx,jy] = torsion::swing_torque(dot3(x,u),dot3(y,v),dot3(x,v),
                [dot3(x,rel),dot3(y,rel)],f64::INFINITY);
            let j = add3(scale3(x,jx),scale3(y,jy));
            a.spin = add3(a.spin,a.response(j));
            b.spin = sub3(b.spin,b.response(j));
        } else if limit<std::f64::consts::PI && error>=-1e-7 {
            Self::owned_stop(&mut a,&mut b,axis,error.max(0.),AngularStop::Upper,spring.restitution);
        }
        a.finish([0.;3]);
        b.finish([0.;3]);
    }

    pub(crate) fn pin_only() -> Self {
        Self {universal:false,cone:None,twist:None,restitution:0.,friction:0.}
    }

    pub(super) fn hinge(drive:&HingeSpin) -> Self {
        Self {universal:false,cone:Some(0.),twist:drive.limits.map(|(lo,hi,_)|(lo,hi)),
            restitution:drive.limits.map_or(0.,|l|l.2),friction:0.}
    }

    pub(super) fn solve_owned(self,mut a:End,mut b:End,h:f64,motor:Option<&HingeSpin>) {
        let mut applied = 0_f64;
        let mut request = motor.map(|drive| {
            let (ra,rb) = (a.frame(),b.frame());
            let axis = col0(&ra);
            let speed = dot3(sub3(b.spin,a.spin),axis);
            let (delta,cap) = drive.request(speed,h,&ra,&rb);
            (axis,speed+delta,cap)
        });
        let unit = [[1.,0.,0.],[0.,1.,0.],[0.,0.,1.]];
        if self.friction>0. && h>0. {
            let matrix = unit.map(|n|add3(a.response(n),b.response(n)));
            if let Ok(t) = geometry::assembly_inertia::solve(matrix,sub3(b.spin,a.spin)) {
                let t = align::cap(t,self.friction*h);
                a.spin = add3(a.spin,a.response(t));
                b.spin = sub3(b.spin,b.response(t));
            }
        }
        // Pinning an off-center socket changes angular speed. Iterate the
        // angular and point rows together, spending friction only once.
        let sum = a.inv_mass+b.inv_mass;
        for _ in 0..16 {
            if let Some((axis,target,cap)) = request {
                let inverse = dot3(axis,add3(a.response(axis),b.response(axis)));
                if cap>0. && inverse>0. {
                    let speed = dot3(sub3(b.spin,a.spin),axis);
                    let next = (applied+(target-speed)/inverse).clamp(-cap,cap);
                    let j = scale3(axis,next-applied);
                    a.spin = sub3(a.spin,a.response(j));
                    b.spin = add3(b.spin,b.response(j));
                    applied = next;
                }
            }
            if self.universal {
                let (u,v) = (col1(&a.frame()),col1(&b.frame()));
                let cross = cross3(u,v);
                let len = len3(cross);
                let axis = if len<1e-10 {col0(&a.frame())} else {scale3(cross,len.recip())};
                Self::owned_stop(&mut a,&mut b,axis,-dot3(u,v).atan2(len),AngularStop::Locked,0.);
            }
            if let Some(max) = self.cone {
                let (axis,angle) = swing(&a.frame(),&b.frame());
                if max==0. {
                    Self::owned_stop(&mut a,&mut b,axis,angle,AngularStop::Locked,0.);
                    let tangent = cross3(col0(&a.frame()),axis);
                    Self::owned_stop(&mut a,&mut b,tangent,0.,AngularStop::Locked,0.);
                } else if max<std::f64::consts::PI && angle>=max-1e-7 {
                    Self::owned_stop(&mut a,&mut b,axis,(angle-max).max(0.),AngularStop::Upper,self.restitution);
                }
            }
            if let Some((lo,hi)) = self.twist {
                let angle = twist(&a.frame(),&b.frame());
                if let Some(side) = AngularStop::at(angle,lo,hi) {
                    let axis = col0(&b.frame());
                    // A stop owns the rebound for the rest of this step.
                    if side.blocks(dot3(sub3(b.spin,a.spin),axis)) {
                        request = None;
                    }
                    Self::owned_stop(&mut a,&mut b,axis,angle-angle.clamp(lo,hi),side,self.restitution);
                }
            }
            let (ra,rb) = (a.arm(),b.arm());
            let delta = sub3(add3(b.linear,cross3(b.spin,rb)),add3(a.linear,cross3(a.spin,ra)));
            if dot3(delta,delta)<1e-20 && !self.wants_wake(&a.frame(),&b.frame()) { break; }
            let matrix = unit.map(|n|add3(scale3(n,sum),add3(
                cross3(a.response(cross3(ra,n)),ra),cross3(b.response(cross3(rb,n)),rb))));
            let Ok(j) = geometry::assembly_inertia::solve(matrix,delta) else { break };
            a.linear = add3(a.linear,scale3(j,a.inv_mass));
            b.linear = sub3(b.linear,scale3(j,b.inv_mass));
            a.spin = add3(a.spin,a.response(cross3(ra,j)));
            b.spin = sub3(b.spin,b.response(cross3(rb,j)));
        }
        let shift = scale3(sub3(b.point(),a.point()),sum.recip());
        a.finish(shift);
        b.finish(scale3(shift,-1.));
    }

    fn owned_stop(a:&mut End,b:&mut End,n:[f64;3],error:f64,side:AngularStop,bounce:f64) {
        let (ia,ib) = (dot3(n,a.response(n)),dot3(n,b.response(n)));
        let sum = ia+ib;
        if sum<=0. { return; }
        let speed = dot3(n,sub3(b.spin,a.spin));
        if side.blocks(speed) {
            let factor = if matches!(side,AngularStop::Locked) {1.} else {1.+bounce};
            let j = scale3(n,speed*factor/sum);
            a.spin = add3(a.spin,a.response(j));
            b.spin = sub3(b.spin,b.response(j));
        }
        a.turn(n,error*ia/sum);
        b.turn(n,-error*ib/sum);
    }
}


#[derive(Clone, Copy)]
pub(super) enum AngularStop {
    Lower,
    Upper,
    Locked,
}

impl AngularStop {
    pub(super) fn at(angle: f64, lo: f64, hi: f64) -> Option<Self> {
        if lo == hi {
            Some(Self::Locked)
        } else if angle <= lo + 1e-10 {
            Some(Self::Lower)
        } else if angle >= hi - 1e-10 {
            Some(Self::Upper)
        } else {
            None
        }
    }

    pub(super) fn blocks(self, rate: f64) -> bool {
        match self {
            Self::Locked => rate != 0.,
            Self::Lower => rate < 0.,
            Self::Upper => rate > 0.,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Socket {
    universal: bool,
    cone: Option<f64>,
    twist: Option<(f64, f64)>,
    friction: f64,
    restitution: f64,
}

impl Socket {
    pub(super) fn twist_limits(self) -> Option<(f64, f64, f64)> {
        self.twist.map(|(lo, hi)| (lo, hi, self.restitution))
    }

    // Transport the first frame to the second axis without adding twist.
    // An active cone correction or antipodal axes need the coupled solver.
    pub(super) fn twist_reference(self, a: &[f64; 9], b: &[f64; 9]) -> Option<[f64; 9]> {
        let (axis, angle) = swing(a, b);
        if angle >= std::f64::consts::PI - 1e-7
            || self.cone.is_some_and(|max| angle > max + 1e-7) { return None; }
        Some(mul_mat(&axis_angle_matrix(axis, angle), a))
    }

    pub(super) fn free_bearing(self) -> bool {
        !self.has_stops() && self.friction == 0.
    }

    pub(super) fn has_stops(self) -> bool {
        self.universal || self.cone.is_some() || self.twist.is_some()
    }

    pub(super) fn read(ctx: &world::WorldRef, id: &str, class: &str) -> Self {
        Self::settings(class, |key| read_bool(ctx,id,key)==Some(true),
            |key| read_number_allow_inf(ctx,id,key))
    }

    pub(crate) fn received(class:&str, field:impl Fn(&str)->Option<serde_json::Value>) -> Self {
        Self::settings(class, |key| field(key).and_then(|v|v.as_bool())==Some(true),
            |key| parse_number_json(&field(key)?))
    }

    fn settings(class:&str, enabled:impl Fn(&str)->bool, number:impl Fn(&str)->Option<f64>) -> Self {
        let universal = class == "UniversalConstraint";
        let angle = |name, default| {
            number(name)
                .unwrap_or(default)
                .clamp(-180., 180.)
                .to_radians()
        };
        let cone_key = if universal { "MaxAngle" } else { "UpperAngle" };
        let cone = enabled("LimitsEnabled")
            .then(|| angle(cone_key, 45.).max(0.));
        let twist = if !universal && enabled("TwistLimitsEnabled") {
            let lo = angle("TwistLowerAngle", -45.);
            let hi = angle("TwistUpperAngle", 45.);
            (lo <= hi).then_some((lo, hi))
        } else {
            None
        };
        Self {
            universal,
            cone,
            twist,
            friction: if universal {
                0.
            } else {
                number("MaxFrictionTorque")
                    .unwrap_or(0.)
                    .max(0.)
            },
            restitution: number("Restitution")
                .unwrap_or(0.)
                .clamp(0., 1.),
        }
    }

    pub(super) fn wants_wake(self, r0: &[f64; 9], r1: &[f64; 9]) -> bool {
        (self.universal && dot3(col1(r0), col1(r1)).abs() > JOINT_REST_ANGLE)
            || self.cone.is_some_and(|max| swing(r0, r1).1 > max + JOINT_REST_ANGLE)
            || self.twist.is_some_and(|(lo, hi)| {
                let angle = twist(r0, r1);
                angle < lo - JOINT_REST_ANGLE || angle > hi + JOINT_REST_ANGLE
            })
    }

    pub(super) fn gravity_load(self, a: &[f64; 9], b: &[f64; 9], mut torque: [f64; 3]) -> bool {
        let primary = col0(b);
        let free = |v| {
            if !self.universal { return v; }
            let locked = normalize3(cross3(col1(a), col1(b)));
            sub3(v, scale3(locked, dot3(v, locked)))
        };
        torque = free(torque);
        if let Some((lo, hi)) = self.twist {
            let axial = dot3(torque, primary);
            if AngularStop::at(twist(a, b), lo, hi).is_some_and(|stop| stop.blocks(axial)) {
                torque = sub3(torque, scale3(primary, axial));
            }
        }
        if let Some(max) = self.cone {
            if max == 0. {
                return !self.universal && dot3(torque, primary).abs() > GRAVITY_ARM_EPS;
            }
            let (axis, angle) = swing(a, b);
            if max < std::f64::consts::PI && angle >= max - 1e-7 {
                // A cone reaction cannot restore a universal joint's locked axis.
                let axis = normalize3(free(axis));
                torque = sub3(torque, scale3(axis, dot3(torque, axis).max(0.)));
            }
        }
        len3(torque) > GRAVITY_ARM_EPS
    }

    pub(super) fn spin_load(self, a: &[f64; 9], b: &[f64; 9], relative: [f64; 3]) -> bool {
        if self.universal && dot3(cross3(col1(a), col1(b)), relative).abs() > 1e-6 {
            return true;
        }
        if let Some(max) = self.cone {
            if max == 0. {
                if non_zero_vec3(cross3(col0(a), relative)) { return true; }
            } else if max < std::f64::consts::PI {
                let (axis, angle) = swing(a, b);
                if angle >= max - 1e-7 && dot3(relative, axis) > 1e-6 { return true; }
            }
        }
        self.friction > 0. || self.twist.is_some_and(|(lo, hi)| {
            AngularStop::at(twist(a, b), lo, hi)
                .is_some_and(|side| side.blocks(dot3(relative, col0(b))))
        })
    }

    pub(super) fn damp(
        self,
        mc: &MechanicalConstraintSpec,
        bodies: &mut [SimulatedAssembly],
        h: f64,
    ) {
        if self.friction == 0. {
            return;
        }
        let (a, b) = (mc.ep0.body(), mc.ep1.body());
        if let Some(i) = a.or(b) {
            let other = if a.is_some() { b } else { None };
            let target = if a.is_some() { &mc.ep1 } else { &mc.ep0 }.angular(bodies);
            physics_angular::drive(bodies, i, other, target, self.friction * h);
        }
    }

    pub(super) fn project_angles(self, mc: &MechanicalConstraintSpec, bodies: &mut [SimulatedAssembly]) {
        if self.universal {
            perpendicular(mc, bodies);
        }
        if let Some(max) = self.cone {
            let (_, r0, ..) = eval_endpoint(&mc.ep0, bodies);
            let (_, r1, ..) = eval_endpoint(&mc.ep1, bodies);
            let (axis, angle) = swing(&r0, &r1);
            if max < std::f64::consts::PI && angle >= max - 1e-7 {
                if max == 0. {
                    Self::lock_swing(mc, bodies, axis, angle, col0);
                } else {
                    Self::limit(mc, bodies, axis, (angle - max).max(0.), self.restitution);
                }
                if self.universal {
                    // Restore perpendicularity by twisting around the second
                    // primary axis. This leaves the corrected tilt unchanged.
                    let (_, a, ..) = eval_endpoint(&mc.ep0, bodies);
                    let (_, b, ..) = eval_endpoint(&mc.ep1, bodies);
                    let x = col0(&b);
                    let y = col1(&b);
                    let u = col1(&a);
                    let sine = dot3(u, y);
                    let cosine = dot3(u, cross3(x, y));
                    if sine.abs() > 1e-12 {
                        let sign = 1f64.copysign(cosine);
                        let twist = (sine * sign).atan2(cosine.abs());
                        Self::rotate(mc, bodies, x, twist, 0.);
                    }
                    perpendicular(mc, bodies);
                }
            }
        }
        if let Some((lo, hi)) = self.twist {
            let (_, r0, ..) = eval_endpoint(&mc.ep0, bodies);
            let (_, r1, ..) = eval_endpoint(&mc.ep1, bodies);
            let angle = twist(&r0, &r1);
            if let Some(stop) = AngularStop::at(angle, lo, hi) {
                Self::correct(mc, bodies, col0(&r1), angle - angle.clamp(lo, hi),
                    Some((stop, self.restitution)));
            }
        }
    }

    // A collapsed cone removes two angular degrees of freedom. Its
    // boundary has no unique normal, so a single stop impulse is insufficient.
    pub(super) fn lock_swing(
        mc: &MechanicalConstraintSpec,
        bodies: &mut [SimulatedAssembly],
        axis: [f64; 3],
        angle: f64,
        primary: fn(&[f64; 9]) -> [f64; 3],
    ) {
        if angle > 1e-10 {
            Self::rotate(mc, bodies, axis, angle, 0.);
        }
        let (_, frame, _, wa, ..) = eval_endpoint(&mc.ep0, bodies);
        let relative = sub3(mc.ep1.angular(bodies), wa);
        let tangent = cross3(primary(&frame), axis);
        let ids = [mc.ep0.body(), mc.ep1.body()];
        let response = |n| ids.into_iter().flatten()
            .fold([0.; 3], |sum, i| add3(sum, bodies[i].spin(n)));
        let u = response(axis);
        let v = response(tangent);
        let (aa, ab, bb) = (dot3(axis, u), dot3(axis, v), dot3(tangent, v));
        let det = aa * bb - ab * ab;
        if det <= 0. { return; }
        let (x, y) = (dot3(axis, relative), dot3(tangent, relative));
        let impulse = add3(scale3(axis, (bb*x - ab*y)/det), scale3(tangent, (aa*y - ab*x)/det));
        for (id, sign) in ids.into_iter().zip([1., -1.]) {
            if let Some(i) = id {
                bodies[i].ang_vel = add3(bodies[i].ang_vel, bodies[i].spin(scale3(impulse, sign)));
            }
        }
    }

    pub(super) fn limit(
        mc: &MechanicalConstraintSpec,
        bodies: &mut [SimulatedAssembly],
        axis: [f64; 3],
        error: f64,
        restitution: f64,
    ) {
        Self::correct(mc, bodies, axis, error, Some((AngularStop::Upper, restitution)));
    }

    pub(super) fn correct(
        mc: &MechanicalConstraintSpec,
        bodies: &mut [SimulatedAssembly],
        axis: [f64; 3],
        error: f64,
        stop: Option<(AngularStop, f64)>,
    ) {
        let (a, b) = (mc.ep0.body(), mc.ep1.body());
        let response = |id: Option<usize>| id.map_or(0., |i| dot3(axis, bodies[i].spin(axis)));
        let (ia, ib) = (response(a), response(b));
        let sum = ia + ib;
        if sum <= 0. {
            return;
        }
        let rate = dot3(axis, sub3(mc.ep1.angular(bodies), mc.ep0.angular(bodies)));
        // Only an outward velocity should bounce off a stop.
        let impulse = match stop {
            Some((AngularStop::Locked, _)) | None => rate / sum,
            Some((side, restitution)) if side.blocks(rate) => rate * (1. + restitution) / sum,
            Some(_) => 0.,
        };
        if impulse.abs() < 1e-14 && error.abs() < 1e-12 {
            return;
        }
        Self::adjust(mc, bodies, axis, error, impulse, ia / sum);
    }

    pub(super) fn rotate(
        mc: &MechanicalConstraintSpec,
        bodies: &mut [SimulatedAssembly],
        axis: [f64; 3],
        error: f64,
        impulse: f64,
    ) {
        let response =
            |ep: &ConstraintEndpoint| ep.body().map_or(0., |i| dot3(axis, bodies[i].spin(axis)));
        let ia = response(&mc.ep0);
        let sum = ia + response(&mc.ep1);
        if sum > 0. {
            Self::adjust(mc, bodies, axis, error, impulse, ia / sum);
        }
    }

    fn adjust(
        mc: &MechanicalConstraintSpec,
        bodies: &mut [SimulatedAssembly],
        axis: [f64; 3],
        error: f64,
        impulse: f64,
        fraction: f64,
    ) {
        let mut adjust = |id: Option<usize>, weight: f64, sign: f64| {
            let Some(i) = id else { return };
            let body = &mut bodies[i];
            let before = body.rot;
            let delta = axis_angle_matrix(axis, sign * error * weight);
            body.rot = orthonormalize(mul_mat(&delta, &before));
            body.keep_center(before);
            body.step_extents = world_extents(&body.rot, body.collision_half());
            if impulse != 0. {
                body.ang_vel = add3(body.ang_vel, body.spin(scale3(axis, sign * impulse)));
            }
        };
        adjust(mc.ep0.body(), fraction, 1.);
        adjust(mc.ep1.body(), 1. - fraction, -1.);
    }
}

// A universal joint allows rotation about either secondary axis but not
// about their cross product. Parallel axes need a deterministic initial bend.
fn perpendicular(mc: &MechanicalConstraintSpec, bodies: &mut [SimulatedAssembly]) {
    let (_, a, ..) = eval_endpoint(&mc.ep0, bodies);
    let (_, b, ..) = eval_endpoint(&mc.ep1, bodies);
    let (u, v) = (col1(&a), col1(&b));
    let cross = cross3(u, v);
    let length = len3(cross);
    let axis = if length < 1e-10 {
        col0(&a)
    } else {
        scale3(cross, 1. / length)
    };
    let error = -dot3(u, v).atan2(length);
    Socket::correct(mc, bodies, axis, error, None);
}

fn swing(r0: &[f64; 9], r1: &[f64; 9]) -> ([f64; 3], f64) {
    let (x0, x1) = (col0(r0), col0(r1));
    let cross = cross3(x0, x1);
    let angle = len3(cross).atan2(dot3(x0, x1));
    let axis = if len3(cross) < 1e-10 {
        col1(r0)
    } else {
        normalize3(cross)
    };
    (axis, angle)
}

// Align the X axes before measuring the signed separation of the Y axes.
fn twist(r0: &[f64; 9], r1: &[f64; 9]) -> f64 {
    let (axis, angle) = swing(r0, r1);
    let untilted = mul_mat(&axis_angle_matrix(axis, -angle), r1);
    hinge_angle_rad(r0, &untilted)
}

impl ConstraintEndpoint {
    fn angular(&self, bodies: &[SimulatedAssembly]) -> [f64; 3] {
        match self {
            Self::Static { angular, .. } => *angular,
            Self::Assembly { asm_idx, .. } => bodies[*asm_idx].ang_vel,
        }
    }
    pub(super) fn body(&self) -> Option<usize> {
        match self {
            Self::Static { .. } => None,
            Self::Assembly { asm_idx, .. } => Some(*asm_idx),
        }
    }
    pub(super) fn point_delta(
        &self,
        bodies: &[SimulatedAssembly],
        point: [f64; 3],
        impulse: [f64; 3],
    ) -> [f64; 3] {
        let Some(i) = self.body() else { return [0.; 3] };
        let body = &bodies[i];
        let arm = sub3(point, body.center());
        let dw = body.spin(cross3(arm, impulse));
        add3(scale3(impulse, 1. / body.mass), cross3(dw, arm))
    }
}

// Pin translation after swing and twist. Match the velocities at the
// attachment points, not the velocities at the two centers of mass.
pub(super) fn pin(mc: &MechanicalConstraintSpec, bodies: &mut [SimulatedAssembly]) -> bool {
    let (p0, _, v0, _, im0, _) = eval_endpoint(&mc.ep0, bodies);
    let (p1, _, v1, _, im1, _) = eval_endpoint(&mc.ep1, bodies);
    let sum = im0 + im1;
    if sum <= 0. {
        return false;
    }
    let diff = sub3(p1, p0);
    let relative = sub3(v1, v0);
    let changed = dot3(diff, diff) > PIN_REST_DISTANCE * PIN_REST_DISTANCE
        || dot3(relative, relative) > 1e-10;
    let mut shift = |ep: &ConstraintEndpoint, amount: f64| {
        if let Some(i) = ep.body() {
            let b = &mut bodies[i];
            let delta = scale3(diff, amount / sum);
            b.pos = add3(b.pos, delta);
            if delta[1] > 1e-4 {
                b.grounded = false;
            }
        }
    };
    shift(&mc.ep0, im0);
    shift(&mc.ep1, -im1);
    if relative == [0.; 3] {
        return changed;
    }
    let point = add3(p0, scale3(diff, im0 / sum));
    // Centered joints only exchange linear momentum.
    if [mc.ep0.body(), mc.ep1.body()]
        .into_iter()
        .flatten()
        .all(|i| {
            let arm = sub3(point, bodies[i].center());
            dot3(arm, arm) < 1e-24
        })
    {
        let impulse = scale3(relative, 1. / sum);
        mc.ep0.push(bodies, point, impulse);
        mc.ep1.push(bodies, point, scale3(impulse, -1.));
        return changed;
    }
    let axes = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    let effective = axes.map(|axis| {
        add3(
            mc.ep0.point_delta(bodies, point, axis),
            mc.ep1.point_delta(bodies, point, axis),
        )
    });
    if let Ok(impulse) = geometry::assembly_inertia::solve(effective, relative) {
        mc.ep0.push(bodies, point, impulse);
        mc.ep1.push(bodies, point, scale3(impulse, -1.));
    }
    changed
}

// A single pass is exact for an isolated joint. With a chain the last
// projection can separate a joint solved earlier. Revisit just those
// connected stops; never repeat motors, friction budgets, or limit bounces.
pub(super) fn linked(joints: &[MechanicalConstraintSpec], body_count: usize) -> Vec<usize> {
    let mut out = Vec::new();
    if joints.len() < 2 {
        return out;
    }
    let mut inline = [0u8; MAX_SIMULATED_ASSEMBLIES];
    let mut overflow;
    let counts = if body_count <= inline.len() {
        &mut inline[..body_count]
    } else {
        overflow = vec![0u8; body_count];
        overflow.as_mut_slice()
    };
    let ends = |mc: &MechanicalConstraintSpec| [mc.ep0.body(), mc.ep1.body()].into_iter().flatten();
    let supported = |mc: &MechanicalConstraintSpec| matches!(mc.kind,
        ConstraintKind::Socket(_) | ConstraintKind::Plane | ConstraintKind::Rod { .. }
        | ConstraintKind::Rope { .. } | ConstraintKind::Spring { limits_enabled: true, .. });
    for mc in joints {
        if supported(mc) {
            for i in ends(mc) {
                counts[i] = counts[i].saturating_add(1);
            }
        }
    }
    for (rank, mc) in joints.iter().enumerate() {
        if supported(mc) && ends(mc).any(|i| counts[i] > 1) {
            out.push(rank);
        }
    }
    out
}

pub(super) fn settle(
    joints: &[MechanicalConstraintSpec],
    linked: &[usize],
    bodies: &mut [SimulatedAssembly],
    readings: &mut loads::Readings,
    h: f64,
) {
    if linked.is_empty() {
        return;
    }
    // Two equal masses hanging in series halve the residual each pass.
    // Cap work on overconstrained graphs and stop early on resting ones.
    for _ in 0..24 {
        let mut changed = false;
        for &index in linked {
            let mc = &joints[index];
            changed |= loads::solve(readings.get_mut(index).map(|r| &mut r.1), mc, bodies, h,
                |b| match mc.kind {
                    ConstraintKind::Socket(_) => pin(mc, b),
                    ConstraintKind::Plane => project_plane(mc, b),
                    // Neighboring links can push a rod back through either cone
                    // even when the distance between its attachments is exact.
                    ConstraintKind::Rod { length, limits: Some(angles) } =>
                        rod::project(mc, b, length, Some(angles)),
                    ConstraintKind::Rod { length: 0., .. } => pin(mc, b),
                    ConstraintKind::Rod { length, .. } =>
                        project_distance_constraint(&mc.ep0, &mc.ep1, b, length, 0., false, false),
                    ConstraintKind::Rope { length: 0., .. }
                    | ConstraintKind::Spring { max_length: 0., .. } => pin(mc, b),
                    ConstraintKind::Rope { length, .. } =>
                        project_distance_constraint(&mc.ep0, &mc.ep1, b, length, 0., true, false),
                    ConstraintKind::Spring { min_length, max_length, .. } => {
                        let lower = project_distance_constraint(&mc.ep0, &mc.ep1, b, min_length, 0., false, true);
                        project_distance_constraint(&mc.ep0, &mc.ep1, b, max_length, 0., true, false) || lower
                    }
                    _ => false,
                });
        }
        if !changed {
            break;
        }
    }
}
