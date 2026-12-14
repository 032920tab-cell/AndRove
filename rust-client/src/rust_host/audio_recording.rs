//! Session-only recording of game-generated audio. No microphone or host
//! device is opened. Recording buffers use the decoder's global PCM budget.
use super::*;
use audio_samples::Pcm;
use mlua::Result;
use std::collections::VecDeque;

pub(super) const PREFIX: &str = "rbxtemp://audio/";
const LIMIT: usize = 60 * 48000;
const CHUNK: usize = 2048;
#[derive(Default)]
struct Take {
    samples: Option<Rc<Pcm>>,
    recording: bool,
    version: Option<u64>,
}
impl Take {
    fn len(&self) -> usize {
        self.samples.as_ref().map_or(0, |v| v.samples.len())
    }
}
#[derive(Default)]
struct State {
    takes: HashMap<String, Take>,
    playback: VecDeque<(u64, Rc<Pcm>)>,
    next: u64,
}
type Shared = Rc<RefCell<State>>;
fn state(lua: &Lua) -> Shared {
    if let Some(saved) = lua.app_data_ref::<Shared>() {
        return saved.clone();
    }
    let new = Shared::default();
    lua.set_app_data(new.clone());
    new
}
pub(in crate::rust_host) fn forget(lua: &Lua, id: &str) {
    if let Some(all) = lua.app_data_ref::<Shared>() {
        all.borrow_mut().takes.remove(id);
    }
}
pub(super) fn resolve(lua: &Lua, uri: &str) -> Option<Rc<Pcm>> {
    let id = uri.strip_prefix(PREFIX)?.parse::<u64>().ok()?;
    let all = lua.app_data_ref::<Shared>()?;
    let data = all.borrow();
    data.playback
        .iter()
        .find(|(k, _)| *k == id)
        .map(|(_, a)| a.clone())
}
fn blocked(lua: &Lua, ctx: &WorldRef, id: &str) -> Vec<String> {
    let links = audio_wiring::audio_inputs(lua, ctx);
    let mut sources: HashMap<&str, Vec<&str>> = HashMap::new();
    for (to, from) in links.inputs() {
        sources.entry(to).or_default().push(from);
    }
    let mut found = Vec::new();
    let mut stack = vec![id];
    let mut visited = HashSet::new();
    while let Some(node) = stack.pop() {
        if !visited.insert(node) {
            continue;
        }
        if world::is_a(ctx, node, "AudioDeviceInput") {
            found.push(node.to_string());
            continue;
        }
        stack.extend(sources.get(node).into_iter().flatten().copied());
    }
    found
}
fn allowed(lua: &Lua, ctx: &WorldRef, id: &str) -> bool {
    if !blocked(lua, ctx, id).is_empty() {
        return false;
    }
    let data = state(lua);
    let borrow = data.borrow();
    borrow
        .takes
        .get(id)
        .map_or(borrow.takes.len() < 64, |take| {
            take.len() < LIMIT && !take.recording
        })
}
fn set(lua: &Lua, ctx: &WorldRef, id: &str, name: &str, v: Json) -> Result<()> {
    if world::get_property(ctx, id, name).ok().as_ref() != Some(&v) {
        world::set_engine_property(ctx, id, name, v, None)?;
        world::emit_property_changed_direct(lua, ctx, id, name)?;
    }
    Ok(())
}

fn start(lua: &Lua, ctx: &WorldRef, id: &str, _: MultiValue) -> Result<MultiValue> {
    if !allowed(lua, ctx, id) {
        return Err(err("Audio recording is unavailable"));
    }
    let inputs =
        analysis::upstream(lua, ctx, id).ok_or_else(|| err("Invalid audio input graph"))?;
    if inputs.len() > 128 {
        return Err(err("Too many recording inputs"));
    }
    for (src, _) in inputs {
        ensure(lua, ctx, &src, true, true)?;
    }
    let all = state(lua);
    let mut data = all.borrow_mut();
    let take = data.takes.entry(id.into()).or_default();
    let pcm = take
        .samples
        .get_or_insert_with(|| Rc::new(Pcm::silence(RATE as u32)));
    if Rc::get_mut(pcm).is_none() {
        let mut next = Pcm::silence(RATE as u32);
        if !next.append(&pcm.samples) {
            return Err(err("Audio sample memory exhausted"));
        }
        *pcm = Rc::new(next);
    }
    take.version = None;
    take.recording = true;
    drop(data);
    set(lua, ctx, id, "IsRecording", json!(true))?;
    Ok(MultiValue::new())
}
fn stop(lua: &Lua, ctx: &WorldRef, id: &str, _: MultiValue) -> Result<MultiValue> {
    if let Some(take) = state(lua).borrow_mut().takes.get_mut(id) {
        take.recording = false;
    }
    set(lua, ctx, id, "IsRecording", json!(false))?;
    Ok(MultiValue::new())
}
fn content(lua: &Lua, _: &WorldRef, id: &str, _: MultiValue) -> Result<MultiValue> {
    let all = state(lua);
    let mut data = all.borrow_mut();
    let Some(take) = data.takes.get(id).filter(|t| t.len() > 0 && !t.recording) else {
        return one(values::from_json(
            lua,
            &json!({"$content":{"source_type":0}}),
        )?);
    };
    let key = if let Some(k) = take
        .version
        .filter(|k| data.playback.iter().any(|(n, _)| n == k))
    {
        k
    } else {
        let pcm = take.samples.as_ref().unwrap().clone();
        data.next += 1;
        let k = data.next;
        if data.playback.len() >= 16 {
            data.playback.pop_front();
        }
        data.playback.push_back((k, pcm));
        data.takes.get_mut(id).unwrap().version = Some(k);
        k
    };
    drop(data);
    let uri = format!("{PREFIX}{key}");
    one(values::from_json(lua, &reflection::as_content(json!(uri)))?)
}

pub(in crate::rust_host::playback) fn record(
    lua: &Lua,
    ctx: &WorldRef,
    elapsed: f64,
) -> Result<()> {
    let Some(all) = lua.app_data_ref::<Shared>().map(|r| r.clone()) else {
        return Ok(());
    };
    if elapsed == 0. {
        return Ok(());
    }
    let ids: Vec<_> = all
        .borrow()
        .takes
        .iter()
        .filter(|(_, t)| t.recording)
        .map(|(id, _)| id.clone())
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let time = ensure_store(lua).clock;
    let frames = ((clock(time + elapsed) - clock(time)) * RATE).round() as usize;
    let mut work = 0usize;
    for id in ids {
        if !ctx.borrow().nodes.is_live(&id) {
            forget(lua, &id);
            continue;
        }
        let Some(inputs) = analysis::upstream(lua, ctx, &id).filter(|v| v.len() <= 128) else {
            stop(lua, ctx, &id, MultiValue::new())?;
            continue;
        };
        for (src, _) in &inputs {
            ensure(lua, ctx, src, true, true)?;
        }
        let mut data = all.borrow_mut();
        let Some(take) = data.takes.get_mut(&id) else {
            continue;
        };
        let count = frames.min(LIMIT - take.len());
        work = work.saturating_add(count * inputs.len().max(1));
        if work > 16 * 1024 * 1024 {
            drop(data);
            stop(lua, ctx, &id, MultiValue::new())?;
            continue;
        }
        let pcm = Rc::get_mut(take.samples.as_mut().unwrap())
            .ok_or_else(|| err("Recording is already in use"))?;
        let store = ensure_store(lua);
        for offset in (0..count).step_by(CHUNK) {
            let n = (count - offset).min(CHUNK);
            let mut mix = [0.; CHUNK];
            if let Some(m) = &store.mixer {
                for (src, gain) in &inputs {
                    let Some(p) = m.players.get(src).filter(|p| p.playing && p.speed > 0.) else {
                        continue;
                    };
                    let Some(asset) = m.assets.get(&p.uri) else {
                        continue;
                    };
                    let Some(samples) = &asset.samples else {
                        continue;
                    };
                    let ([_, end], [lo, hi]) = p.bounds(asset.duration);
                    for (i, dst) in mix[..n].iter_mut().enumerate() {
                        let mut at = p.position + (i + offset) as f64 / RATE * p.speed;
                        if p.looping && hi > lo && at >= hi {
                            at = lo + (at - lo).rem_euclid(hi - lo);
                        }
                        if at >= end {
                            break;
                        }
                        *dst += samples.at(at) * p.volume * gain;
                    }
                }
            }
            let mut buf = [0i16; CHUNK];
            for i in 0..n {
                buf[i] = (mix[i] * 32768.).round() as i16;
            }
            if !pcm.append(&buf[..n]) {
                take.recording = false;
                break;
            }
        }
        drop(store);
        let length = take.len();
        take.recording &= length < LIMIT;
        let done = !take.recording;
        drop(data);
        set(lua, ctx, &id, "TimeLength", json!(length as f64 / RATE))?;
        if done {
            set(lua, ctx, &id, "IsRecording", json!(false))?;
        }
    }
    Ok(())
}

// Magnitudes of the normalized second-order sections, in dB. Q controls
// resonance; the 24 and 48 dB filters cascade two or four sections.
fn gain(_: &Lua, ctx: &WorldRef, id: &str, args: MultiValue) -> Result<MultiValue> {
    let f = number_value(args.front().ok_or_else(|| err("Frequency required"))?)?;
    if !f.is_finite() || f < 0. {
        return Err(err("Invalid filter frequency"));
    }
    if flag(ctx, id, "Bypass", false) {
        return one(Value::Number(0.));
    }
    let center = num(ctx, id, "Frequency", 2000.).clamp(1., 24000.);
    let q = num(ctx, id, "Q", 0.707).clamp(0.001, 100.);
    let level = num(ctx, id, "Gain", 0.).clamp(-100., 100.);
    let a = 10f64.powf(level / 40.);
    let x = (f / center).clamp(0., 1e8);
    let d = (1. - x * x).powi(2);
    let y = (x / q).powi(2);
    let den = d + y;
    let kind = world::get_property(ctx, id, "FilterType")?["$enum"]["value"]
        .as_i64()
        .unwrap_or(0);
    let ratio = match kind {
        0 => (d + y * a * a) / (d + y / (a * a)),
        1 => a * a * ((a - x * x).powi(2) + a * y) / ((1. - a * x * x).powi(2) + a * y),
        2 => a * a * ((1. - a * x * x).powi(2) + a * y) / ((a - x * x).powi(2) + a * y),
        3..=5 => (1. / den).powi(1 << (kind - 3)),
        6..=8 => (x.powi(4) / den).powi(1 << (kind - 6)),
        9 => y / den,
        10 => d / den,
        11 => 1. / (1. + x * x),
        _ => 1.,
    };
    one(Value::Number(10. * ratio.max(1e-16).log10()))
}

pub(super) fn install(ctx: &WorldRef) {
    let c = "AudioRecorder";
    world::register_method(ctx, c, "RecordAsync", start);
    world::register_method(ctx, c, "Stop", stop);
    world::register_method(ctx, c, "Clear", |lua, ctx, id, _| {
        state(lua).borrow_mut().takes.remove(id);
        set(lua, ctx, id, "IsRecording", json!(false))?;
        set(lua, ctx, id, "TimeLength", json!(0.))?;
        Ok(MultiValue::new())
    });
    world::register_method(ctx, c, "CanRecordAsync", |lua, ctx, id, _| {
        one(Value::Boolean(allowed(lua, ctx, id)))
    });
    world::register_method(
        ctx,
        c,
        "GetUnrecordableInstancesAsync",
        |lua, ctx, id, _| {
            let out = lua.create_table()?;
            for node in blocked(lua, ctx, id) {
                out.raw_push(world::instance(lua, ctx, &node)?)?;
            }
            one(Value::Table(out))
        },
    );
    world::register_method(ctx, c, "GetTemporaryContent", content);
    world::register_method(ctx, "AudioFilter", "GetGainAt", gain);
}
