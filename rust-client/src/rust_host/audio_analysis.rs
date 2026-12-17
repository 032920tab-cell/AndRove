//! Pull analysis only when queried; never run an FFT for volume reads.
use super::*;
use std::cell::OnceCell;

/// One pull window per mixer, not a growing history per analyzer. Expose
/// independent Lua arrays so edits by one caller cannot affect the next.
pub(super) struct Window {
    id: String,
    epoch: u64,
    signal: Vec<f64>,
    levels: OnceCell<(f64, f64)>,
    bins: OnceCell<Vec<f64>>,
}

impl Window {
    pub(super) fn storage_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.id.capacity()
            + (self.signal.capacity() + self.bins.get().map_or(0, Vec::capacity))
                * std::mem::size_of::<f64>()
    }
}

pub(super) type Route = (String, f64, Vec<filter::Stage>);
pub(super) fn upstream(lua: &Lua, ctx: &WorldRef, analyzer: &str) -> Option<Vec<Route>> {
    let links = audio_wiring::audio_inputs(lua, ctx);
    let mut incoming: HashMap<&str, Vec<&str>> = HashMap::new();
    for (dst, source) in links.inputs() {
        incoming.entry(dst).or_default().push(source);
    }
    let mut stack = vec![(analyzer, 1., Vec::new())];
    let mut work = 0;
    let mut inputs = Vec::new();
    while let Some((target, gain, filters)) = stack.pop() {
        for &src in incoming.get(target).into_iter().flatten() {
            work += 1 + filters.len();
            if work > 4096 {
                return None;
            }
            match ctx.borrow().nodes.live_class_name(src) {
                Some("AudioDeviceInput") => return None,
                Some(PLAYER | "AudioTextToSpeech") => {
                    inputs.push((src.to_owned(), gain, filters.clone()))
                }
                Some("AudioFilter") => {
                    let mut chain = filters.clone();
                    chain.extend(filter::Filter::read(ctx, src).map(filter::Stage::Section));
                    stack.push((src, gain, chain));
                }
                Some("AudioTremolo") => {
                    let mut chain = filters.clone();
                    chain.extend(filter::Tremolo::read(ctx, src));
                    stack.push((src, gain, chain));
                }
                Some("AudioEqualizer") => {
                    let mut chain = filters.clone();
                    let scale = filter::Filter::equalizer(ctx, src, &mut chain);
                    stack.push((src, (gain * scale).min(1024.), chain));
                }
                Some("AudioFader") => {
                    let scale = if flag(ctx, src, "Bypass", false) {
                        1.
                    } else {
                        num(ctx, src, "Volume", 1.).clamp(0., 10.)
                    };
                    stack.push((src, (gain * scale).min(1024.), filters.clone()));
                }
                _ => stack.push((src, gain, filters.clone())),
            }
        }
    }
    Some(inputs)
}
fn mix(lua: &Lua, ctx: &WorldRef, id: &str, complete: &mut bool) -> mlua::Result<Vec<f64>> {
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
    let mut scratch = Vec::new();
    for (src, gain, filters) in inputs {
        let warmup = if filters
            .iter()
            .any(|s| matches!(s, filter::Stage::Section(_)))
        {
            2048
        } else {
            0
        };
        let len = n + warmup;
        let dest = if filters.is_empty() {
            &mut out
        } else {
            scratch.resize(len, 0.);
            scratch.fill(0.);
            &mut scratch
        };
        if ctx.borrow().nodes.live_class_name(&src) == Some("AudioTextToSpeech") {
            if let Some(s) = speech::Source::get(lua, ctx, &src, gain) {
                s.mix(dest, -(len as isize));
            }
        } else {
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
            let Some(pcm) = &a.samples else {
                *complete = false;
                continue;
            };
            let ([start, _], [lo, hi]) = p.bounds(a.duration);
            for (i, sample) in dest.iter_mut().enumerate() {
                let mut at = p.position - ((len - i) as f64 / RATE) * p.speed;
                if p.looping && p.loops > 0 && at < lo {
                    at = lo + (at - lo).rem_euclid(hi - lo);
                }
                if at >= start {
                    *sample += pcm.at(at) * gain * p.volume;
                }
            }
        }
        if !filters.is_empty() {
            let first = (ensure_store(lua).clock * RATE).round() - len as f64;
            filter::History::default().apply(&src, &filters, first, &mut scratch);
            for (sample, filtered) in out.iter_mut().zip(&scratch[warmup..]) {
                *sample += filtered;
            }
        }
    }
    Ok(out)
}

fn window(lua: &Lua, ctx: &WorldRef, id: &str) -> mlua::Result<Rc<Window>> {
    let epoch = ctx.borrow().nodes.epoch();
    if let Some(hit) = lua
        .app_data_ref::<Store>()
        .and_then(|s| s.mixer.as_ref()?.window.clone())
        .filter(|w| w.id == id && w.epoch == epoch)
    {
        return Ok(hit);
    }
    let mut complete = true;
    let signal = mix(lua, ctx, id, &mut complete)?;
    let result = Rc::new(Window {
        id: id.to_owned(),
        epoch,
        signal,
        levels: OnceCell::new(),
        bins: OnceCell::new(),
    });
    if complete && !result.signal.is_empty() {
        if let Some(m) = ensure_store(lua).mixer.as_mut() {
            m.window = Some(result.clone());
        }
    }
    Ok(result)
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
    if !flag(ctx, id, "SpectrumEnabled", true) {
        return one(Value::Table(lua.create_table()?));
    }
    let data = window(lua, ctx, id)?;
    let bins = data.bins.get_or_init(|| fft(&data.signal));
    one(Value::Table(
        lua.create_sequence_from(bins.iter().copied())?,
    ))
}
pub(super) fn level(lua: &Lua, ctx: &WorldRef, id: &str, key: &str) -> mlua::Result<Option<Value>> {
    let data = window(lua, ctx, id)?;
    let &(peak, rms) = data.levels.get_or_init(|| {
        let (peak, sum) = data
            .signal
            .iter()
            .fold((0_f64, 0_f64), |(p, s), &x| (p.max(x.abs()), s + x * x));
        (peak, (sum / data.signal.len().max(1) as f64).sqrt())
    });
    let volume = if key == "PeakLevel" { peak } else { rms };
    Ok(Some(Value::Number(volume)))
}
