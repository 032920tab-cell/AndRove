//! Linear audio effects can be applied independently per upstream path.
//! Coefficients are computed once per pull, never inside the sample loop.
use super::*;

pub(super) fn set_equalizer(
    lua: &Lua,
    ctx: &WorldRef,
    id: &str,
    key: &str,
    value: Value,
) -> mlua::Result<bool> {
    if ctx.borrow().nodes.class_name(id) != Some("AudioEqualizer") {
        return Ok(false);
    }
    let raw = if key == "MidRange" {
        let range = values::to_json(lua, &value)?;
        let bounds = parse_number_range_payload(&range["$number_range"])
            .ok_or_else(|| err("AudioEqualizer.MidRange requires a NumberRange"))?;
        json!({"$number_range": bounds.map(|hz| hz.clamp(200., 20000.))})
    } else {
        json!(number_value(&value)?.clamp(-80., 10.))
    };
    world::set_property(lua, ctx, id, key, raw)?;
    Ok(true)
}

#[derive(Clone, PartialEq)]
pub(super) struct Filter {
    id: String,
    b: [f64; 3],
    a: [f64; 2],
    count: usize,
}

impl Filter {
    pub(super) fn read(ctx: &WorldRef, id: &str) -> Option<Self> {
        if flag(ctx, id, "Bypass", false) {
            return None;
        }
        let kind = world::get_property(ctx, id, "FilterType").ok()?["$enum"]["value"].as_i64()?;
        let center = num(ctx, id, "Frequency", 2000.).clamp(1., RATE / 2. - 1.);
        let q = num(ctx, id, "Q", 0.707).clamp(0.001, 100.);
        let gain = num(ctx, id, "Gain", 0.).clamp(-100., 100.);
        Self::section(id, kind, center, q, gain)
    }

    // A flat mid-band gain plus two relative shelves gives unity at
    // default settings and needs no filter state for uniform gain.
    pub(super) fn equalizer(ctx: &WorldRef, id: &str, chain: &mut Vec<Self>) -> f64 {
        if flag(ctx, id, "Bypass", false) {
            return 1.;
        }
        let db = |key| num(ctx, id, key, 0.).clamp(-80., 10.);
        let (low, mid, high) = (db("LowGain"), db("MidGain"), db("HighGain"));
        if low != mid || high != mid {
            let [lo, hi] = world::get_property(ctx, id, "MidRange")
                .ok()
                .and_then(|v| parse_number_range_payload(&v["$number_range"]))
                .unwrap_or([400., 4000.]);
            let q = std::f64::consts::FRAC_1_SQRT_2;
            chain.extend(Self::section(id, 1, lo.clamp(200., 20000.), q, low - mid));
            chain.extend(Self::section(id, 2, hi.clamp(200., 20000.), q, high - mid));
        }
        10f64.powf(mid / 20.)
    }

    fn section(id: &str, kind: i64, center: f64, q: f64, gain: f64) -> Option<Self> {
        if kind <= 2 && gain == 0. {
            return None;
        }
        // Bilinear transform of the same sections used by GetGainAt,
        // prewarped so the cutoff stays at the requested frequency.
        let k = (std::f64::consts::PI * center / RATE).tan();
        let t = k * k;
        let r = k / q;
        let g = 10f64.powf(gain / 40.);
        let s = g.sqrt() * r;
        let base = [1., r, t];
        let (num, den, count) = match kind {
            0 => ([1., r * g, t], [1., r / g, t], 1),
            1 => ([g, g * s, g * g * t], [g, s, t], 1),
            2 => ([g * g, g * s, g * t], [1., s, g * t], 1),
            3..=5 => ([0., 0., t], base, 1 << (kind - 3)),
            6..=8 => ([1., 0., 0.], base, 1 << (kind - 6)),
            9 => ([0., r, 0.], base, 1),
            10 => ([1., 0., t], base, 1),
            11 => ([0., k, k], [1., 1. + k, k], 1),
            _ => return None,
        };
        let transform = |[x, y, z]: [f64; 3]| [x + y + z, 2. * (z - x), x - y + z];
        let [d, a1, a2] = transform(den);
        Some(Self {
            id: id.to_owned(),
            b: transform(num).map(|v| v / d),
            a: [a1 / d, a2 / d],
            count,
        })
    }
}

#[derive(Default)]
pub(super) struct History {
    source: String,
    filters: Vec<Filter>,
    state: Vec<[f64; 2]>,
}

impl History {
    pub(super) fn apply(&mut self, source: &str, filters: &[Filter], samples: &mut [f64]) {
        if self.source != source || self.filters != filters {
            source.clone_into(&mut self.source);
            filters.clone_into(&mut self.filters);
            self.state = vec![[0.; 2]; filters.iter().map(|f| f.count).sum()];
        }
        let mut states = self.state.iter_mut();
        for filter in filters.iter().rev() {
            let [b0, b1, b2] = filter.b;
            let [a1, a2] = filter.a;
            for [u, v] in states.by_ref().take(filter.count) {
                for x in samples.iter_mut() {
                    let y = b0 * *x + *u;
                    *u = b1 * *x - a1 * y + *v;
                    *v = b2 * *x - a2 * y;
                    *x = y;
                }
            }
        }
    }
}
