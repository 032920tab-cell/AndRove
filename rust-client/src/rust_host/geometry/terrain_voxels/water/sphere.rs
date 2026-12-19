use super::{Immersion, add3, scale3};
use std::f64::consts::PI;

type V = [f64; 3];

// A half-space has the most extreme centroid possible for its volume.
pub(super) fn plane(wet: &mut Immersion, pos: V, radius: f64) -> bool {
    let f = wet.fraction;
    let Some(axis) = [1, 0, 2]
        .into_iter()
        .find(|&i| ((wet.center[i] - pos[i]).abs() - radius * (1. - f)).abs() <= radius * 1e-8)
    else {
        return false;
    };
    let sign = (wet.center[axis] - pos[axis]).signum();
    wet.fraction = f * f * (3. - 2. * f);
    wet.gradient = if axis == 1 && sign < 0. {
        3. * f * (1. - f) / radius
    } else {
        0.
    };
    wet.center = pos;
    wet.center[axis] += sign * 3. * radius * (1. - f).powi(2) / (3. - 2. * f);
    true
}

// Oriented integrals of 1, x, z and optionally x², z², xz from the disk center.
fn quadrant(x: f64, z: f64, rr: f64, second: bool) -> [f64; 6] {
    if x == 0. || z == 0. {
        return [0.; 6];
    }
    let r = rr.sqrt();
    let a = x.abs().min(r);
    let b = z.abs().min(r);
    let mut area = a * b;
    let mut mx = area * a * 0.5;
    let mut mz = area * b * 0.5;
    let mut xx = area * a * a / 3.;
    let mut zz = area * b * b / 3.;
    let mut xz = area * area / 4.;
    if a * a + b * b > rr {
        // Full-height strip up to u, then the circular arc up to a.
        let u = (rr - b * b).max(0.).sqrt();
        let v = (rr - a * a).max(0.).sqrt();
        let angle = (a * b - u * v).atan2(a * u + b * v);
        area = 0.5 * (u * b + a * v + rr * angle);
        mx = 0.5 * u * u * b + (b.powi(3) - v.powi(3)) / 3.;
        mz = 0.5 * v * v * a + (a.powi(3) - u.powi(3)) / 3.;
        if second {
            // Integrate x² sqrt(rr-x²) between the two arc endpoints.
            let end = |x: f64, z: f64| x*z*(x*x-z*z);
            let arc = (rr*rr*angle + end(a,v) - end(u,b)) / 8.;
            xx = u.powi(3)*b/3. + arc;
            zz = v.powi(3)*a/3. + arc;
            xz -= (a*a + b*b - rr).powi(2) / 8.;
        }
    }
    [
        area * x.signum() * z.signum(),
        mx * z.signum(),
        mz * x.signum(),
        xx * x.signum() * z.signum(),
        zz * x.signum() * z.signum(),
        xz,
    ]
}

fn slice(lo: V, hi: V, y: f64) -> [f64; 6] {
    disk_slice(lo, hi, 1. - y * y, false)
}

pub(super) fn disk_slice(lo: V, hi: V, rr: f64, second: bool) -> [f64; 6] {
    if rr <= 0. {
        return [0.; 6];
    }
    let a = quadrant(hi[0], hi[2], rr, second);
    let b = quadrant(lo[0], hi[2], rr, second);
    let c = quadrant(hi[0], lo[2], rr, second);
    let d = quadrant(lo[0], lo[2], rr, second);
    std::array::from_fn(|i| a[i] - b[i] - c[i] + d[i])
}

#[derive(Default)]
pub(super) struct Cut {
    pub(super) omega: Option<V>,
    load: V,
    volume: f64,
    moment: V,
    slope: f64,
}

impl Cut {
    pub(super) fn add(&mut self, p: V, r: f64, a: V, b: V, sign: f64) {
        let lo: V = std::array::from_fn(|i| ((a[i] - p[i]) / r).max(-1.));
        let hi: V = std::array::from_fn(|i| ((b[i] - p[i]) / r).min(1.));
        if (0..3).any(|i| hi[i] <= lo[i]) {
            return;
        }
        let near = |i: usize| lo[i].max(-hi[i]).max(0.);
        let reach = 1. - near(0).powi(2) - near(2).powi(2);
        if reach <= 0. {
            return;
        }
        let bottom = lo[1].max(-reach.sqrt());
        let top = hi[1].min(reach.sqrt());
        if top <= bottom {
            return;
        }
        self.slope += sign * (slice(lo, hi, top)[0] - slice(lo, hi, bottom)[0]);
        // Split where a disk passes a rectangle edge or corner. Without
        // these knots a narrow strip near a pole can fall between samples.
        let mut cuts = [0.; 18];
        cuts[0] = bottom;
        let mut count = 1;
        for x in [lo[0], 0., hi[0]] {
            for z in [lo[2], 0., hi[2]] {
                let rr = 1. - x * x - z * z;
                if rr <= 0. || rr == 1. {
                    continue;
                }
                let y = rr.sqrt();
                for at in [-y, y] {
                    if at > bottom && at < top {
                        cuts[count] = at;
                        count += 1;
                    }
                }
            }
        }
        cuts[count] = top;
        cuts[1..count].sort_unstable_by(f64::total_cmp);
        for pair in cuts[..=count].windows(2) {
            if pair[0] < pair[1] {
                self.band(lo, hi, pair[0], pair[1], sign);
            }
        }
    }

    fn band(&mut self, lo: V, hi: V, bottom: f64, top: f64, sign: f64) {
        // Six-point Gauss integration of horizontal disks. No per-cell
        // allocations; snapshot cuts enter with the opposite sign.
        let mid = (bottom + top) * 0.5;
        let half = (top - bottom) * 0.5;
        for (node, weight) in [
            (0.238619186083197, 0.467913934572691),
            (0.661209386466265, 0.360761573048139),
            (0.932469514203152, 0.171324492379170),
        ] {
            for y in [mid - node * half, mid + node * half] {
                let [area, x, z, xx, zz, xz] = disk_slice(lo, hi, 1.-y*y, self.omega.is_some());
                let w = weight * half * sign;
                if let Some(omega) = self.omega {
                    let load = super::disk_load(omega, [xx, area*y*y, zz, x*y, xz, y*z]);
                    self.load = add3(self.load, scale3(load, w));
                }
                self.volume += area * w;
                self.moment[0] += x * w;
                self.moment[1] += y * area * w;
                self.moment[2] += z * w;
            }
        }
    }

    pub(super) fn finish(self, p: V, r: f64) -> Immersion {
        if self.volume <= 1e-12 {
            return Immersion::default();
        }
        let scale = 0.75 / PI;
        Immersion {
            clip_plane: None,
            spin_load: self.omega.map(|w| scale3(super::center_load(
                w, self.load, self.moment, self.volume), r*r)),
            shape_clipped: false,
            fraction: (self.volume * scale).min(1.),
            gradient: self.slope.max(0.) * scale / r,
            center: std::array::from_fn(|i| p[i] + r * self.moment[i] / self.volume),
            touches: true,
            submerged: false,
        }
    }
}

#[test]
fn off_center_sphere_cuts_match_independent_vertical_columns() {
    for (lo, hi) in [
        ([-0.2, -0.8, 0.3], [0.7, 0.45, 0.9]),
        ([0.45, -1., -0.73], [1., 1., 0.21]),
        ([-0.99, 0.2, -0.98], [0.98, 0.99, 0.93]),
    ] {
        let mut cut = Cut::default();
        let omega = [-0.8, 0.45, 1.1];
        cut.omega = Some(omega);
        let mut load = [0.; 3];
        cut.add([0.; 3], 1., lo, hi, 1.);
        let mut reference = [0.; 4];
        let n = 600;
        let dx = (hi[0] - lo[0]) / n as f64;
        let dz = (hi[2] - lo[2]) / n as f64;
        for i in 0..n {
            for j in 0..n {
                let x = lo[0] + dx * (i as f64 + 0.5);
                let z = lo[2] + dz * (j as f64 + 0.5);
                let y = (1. - x * x - z * z).max(0.).sqrt();
                let a = lo[1].max(-y);
                let b = hi[1].min(y);
                let dv = (b - a).max(0.) * dx * dz;
                let y = (a + b) * 0.5;
                let yy = y*y + (b-a).powi(2)/12.;
                let column = super::disk_load(omega, [x*x,yy,z*z,x*y,x*z,y*z]);
                load = add3(load, scale3(column, dv));
                for (m, c) in reference.iter_mut().zip([1., x, (a + b) * 0.5, z]) {
                    *m += dv * c;
                }
            }
        }
        let actual = [cut.volume, cut.moment[0], cut.moment[1], cut.moment[2]];
        for (a,b) in cut.load.into_iter().zip(load) {
            assert!((a-b).abs() < 0.0002, "{a} vs {b}");
        }
        for (value, expected) in actual.into_iter().zip(reference) {
            assert!(
                (value - expected).abs() < 0.0002,
                "{actual:?} vs {reference:?}"
            );
        }
    }
}
