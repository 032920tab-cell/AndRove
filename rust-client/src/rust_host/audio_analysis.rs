//! Pull analysis only when queried; never run an FFT for volume reads.
use super::*;

fn upstream(lua: &Lua, ctx: &WorldRef, analyzer: &str) -> Option<Vec<(String, f64)>> {
    let links = audio_wiring::audio_inputs(lua, ctx);
    let mut incoming: HashMap<&str, Vec<&str>> = HashMap::new();
    for (dst, source) in &links {
        incoming.entry(dst).or_default().push(source);
    }
    let mut stack = vec![(analyzer, 1.)];
    let mut work = 0;
    let mut inputs = Vec::new();
    while let Some((target, gain)) = stack.pop() {
        for &src in incoming.get(target).into_iter().flatten() {
            work += 1;
            if work > 4096 {
                return None;
            }
            match ctx.borrow().nodes.live_class_name(src) {
                Some("AudioDeviceInput") => return None,
                Some(PLAYER) => inputs.push((src.to_owned(), gain)),
                Some("AudioFader") => {
                    let scale = if flag(ctx, src, "Bypass", false) {
                        1.
                    } else {
                        num(ctx, src, "Volume", 1.).clamp(0., 10.)
                    };
                    stack.push((src, (gain * scale).min(1024.)));
                }
                _ => stack.push((src, gain)),
            }
        }
    }
    Some(inputs)
}
fn mix(lua: &Lua, ctx: &WorldRef, id: &str) -> mlua::Result<Vec<f64>> {
    let Some(inputs) = upstream(lua, ctx, id) else {
        return Ok(vec![]);
    };
    if inputs.is_empty() || inputs.len() > 128 {
        return Ok(vec![]);
    }
    let n = match world::get_property(ctx, id, "WindowSize")
        .ok()
        .and_then(|v| v["$enum"]["value"].as_i64())
    {
        Some(0) => 512,
        Some(2) => 2048,
        _ => 1024,
    };
    let mut out = vec![0.; n];
    for (src, gain) in inputs {
        ensure(lua, ctx, &src, false, false)?;
        let mut store = ensure_store(lua);
        let now = store.clock;
        let m = store.mixer.as_mut().unwrap();
        let p = &m.players[&src];
        if !p.playing || p.speed <= 0. || gain * p.volume <= 0. {
            continue;
        }
        let Some(a) = m.assets.get_mut(&p.uri) else {
            continue;
        };
        a.demand = true;
        a.last_read = now;
        a.poll(lua, &p.uri, now);
        let Some(pcm) = &a.samples else { continue };
        let ([start, _], [lo, hi]) = p.bounds(a.duration);
        for (i, sample) in out.iter_mut().enumerate() {
            let mut at = p.position - ((n - i) as f64 / RATE) * p.speed;
            if p.looping && p.loops > 0 && at < lo {
                at = lo + (at - lo).rem_euclid(hi - lo);
            }
            if at >= start {
                *sample += pcm.at(at) * gain * p.volume;
            }
        }
    }
    Ok(out)
}

/// Radix-2 FFT with a periodic Hann window, normalized to the RMS of a
/// centered sine. Return the positive half of the real signal spectrum.
fn fft(input: &[f64]) -> Vec<f64> {
    let n = input.len();
    if n == 0 {
        return vec![];
    }
    debug_assert!(n.is_power_of_two());
    let phase = std::f64::consts::TAU / n as f64;
    let mut v = vec![(0., 0.); n];
    for (i, &x) in input.iter().enumerate() {
        let j = i.reverse_bits() >> (usize::BITS - n.trailing_zeros());
        v[j].0 = x * 0.5 * (1. - (i as f64 * phase).cos());
    }
    let mut len = 2;
    while len <= n {
        let (s, c) = (-std::f64::consts::TAU / len as f64).sin_cos();
        for chunk in v.chunks_exact_mut(len) {
            let (left, right) = chunk.split_at_mut(len / 2);
            let (mut r, mut i) = (1., 0.);
            for (a, b) in left.iter_mut().zip(right.iter_mut()) {
                let (x, y) = (r * b.0 - i * b.1, r * b.1 + i * b.0);
                *b = (a.0 - x, a.1 - y);
                *a = (a.0 + x, a.1 + y);
                (r, i) = (r * c - i * s, r * s + i * c);
            }
        }
        len *= 2;
    }
    v[..n / 2]
        .iter()
        .enumerate()
        .map(|(k, (x, y))| {
            x.hypot(*y) * 2. / n as f64 * if k == 0 { 1. } else { std::f64::consts::SQRT_2 }
        })
        .collect()
}
pub(super) fn spectrum(
    lua: &Lua,
    ctx: &WorldRef,
    id: &str,
    _: MultiValue,
) -> mlua::Result<MultiValue> {
    let bins = if flag(ctx, id, "SpectrumEnabled", true) {
        fft(&mix(lua, ctx, id)?)
    } else {
        vec![]
    };
    one(Value::Table(lua.create_sequence_from(bins)?))
}
pub(super) fn level(lua: &Lua, ctx: &WorldRef, id: &str, key: &str) -> mlua::Result<Option<Value>> {
    let data = mix(lua, ctx, id)?;
    let volume = if key == "PeakLevel" {
        data.iter().fold(0_f64, |p, x| p.max(x.abs()))
    } else {
        (data.iter().map(|x| x * x).sum::<f64>() / data.len().max(1) as f64).sqrt()
    };
    Ok(Some(Value::Number(volume)))
}
