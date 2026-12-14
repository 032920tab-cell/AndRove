//! Host-supplied speech samples. A loaded clip owns a shared, bounded PCM
//! buffer, not a second Lua array for each speaker. No synthesis or devices.
use super::{audio_samples::Pcm, *};
use mlua::Result;
use std::rc::Weak;

#[derive(Default)]
struct Clips(HashMap<(String, String), Weak<Pcm>>);
struct Clip(Rc<Pcm>);
impl Clip {
    fn duration(&self) -> f64 {
        self.0.samples.len() as f64 / self.0.rate as f64
    }
}
impl UserData for Clip {
    fn add_fields<F: UserDataFields<Self>>(f: &mut F) {
        f.add_field_method_get("TimeLength", |_, c| Ok(c.duration()));
    }
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method("waveform", |lua, c, (a, b, n): (f64, f64, usize)| {
            if !a.is_finite() || !b.is_finite() || n == 0 || n > 262144 {
                return Err(err("Invalid waveform range"));
            }
            let length = c.duration();
            lua.create_sequence_from(c.0.waveform(a * length, b * length, n))
        });
    }
}

pub(in crate::rust_host) fn speech_clip(
    lua: &Lua,
    ctx: &WorldRef,
    voice: Option<String>,
    text: Option<String>,
) -> Result<Value> {
    let Some(key) = voice
        .zip(text)
        .filter(|(a, b)| !b.is_empty() && a.len() <= 512 && b.len() <= 512)
    else {
        return Ok(Value::Nil);
    };
    if let Some(pcm) = lua
        .app_data_ref::<Clips>()
        .and_then(|cache| cache.0.get(&key)?.upgrade())
    {
        return Ok(Value::UserData(lua.create_userdata(Clip(pcm))?));
    }
    let w = ctx.borrow();
    let data = &w.snapshot["client_api"]["speech"][&key.0][&key.1];
    let Some(samples) = data["Samples"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 60 * 192000)
    else {
        return Ok(Value::Nil);
    };
    let rate = data["Rate"]
        .as_f64()
        .or_else(|| Some(samples.len() as f64 / data["TimeLength"].as_f64()?))
        .unwrap_or_default();
    if !rate.is_finite()
        || !(1.0..=192000.).contains(&rate)
        || samples.len() > 60 * rate.round() as usize
    {
        return Ok(Value::Nil);
    }
    let mut pcm = Pcm::silence(rate.round() as u32);
    let mut buf = [0i16; 2048];
    for block in samples.chunks(buf.len()) {
        for (dst, s) in buf.iter_mut().zip(block) {
            let Some(v) = s.as_f64() else {
                return Ok(Value::Nil);
            };
            *dst = (v * 32768.).round() as i16;
        }
        if !pcm.append(&buf[..block.len()]) {
            return Ok(Value::Nil);
        }
    }
    drop(w);
    let pcm = Rc::new(pcm);
    if lua.app_data_ref::<Clips>().is_none() {
        lua.set_app_data(Clips::default());
    }
    {
        let mut cache = lua.app_data_mut::<Clips>().unwrap();
        if cache.0.len() >= 128 {
            cache.0.retain(|_, v| v.strong_count() > 0)
        }
        if cache.0.len() >= 128 {
            return Ok(Value::Nil);
        }
        cache.0.insert(key, Rc::downgrade(&pcm));
    }
    Ok(Value::UserData(lua.create_userdata(Clip(pcm))?))
}

// Read a position on the same timeline used by media.luau. The recorder
// pulls forward before each tick. A level meter looks back from its end.
pub(super) struct Source {
    pcm: Rc<Pcm>,
    gain: f64,
    position: f64,
    speed: f64,
    length: f64,
    looping: bool,
}
impl Source {
    pub fn get(lua: &Lua, ctx: &WorldRef, id: &str, gain: f64) -> Option<Self> {
        let ud = crate::rust_host::engine_methods::media_clip(lua, id)?;
        let clip = ud.borrow::<Clip>().ok()?;
        if !flag(ctx, id, "IsPlaying", false) {
            return None;
        }
        let length = clip.duration();
        let scale = length / num(ctx, id, "TimeLength", 0.);
        let speed = num(ctx, id, "PlaybackSpeed", 1.).clamp(0., 100.) * scale;
        if !speed.is_finite() || speed <= 0. {
            return None;
        }
        Some(Self {
            pcm: clip.0.clone(),
            gain: gain * num(ctx, id, "Volume", 1.).clamp(0., 10.),
            position: num(ctx, id, "TimePosition", 0.) * scale,
            speed,
            length,
            looping: flag(ctx, id, "Looping", false),
        })
    }
    pub fn mix(&self, dst: &mut [f64], offset: isize) {
        for (i, sample) in dst.iter_mut().enumerate() {
            let mut at = self.position + (i as isize + offset) as f64 * self.speed / RATE;
            if self.looping {
                at = at.rem_euclid(self.length)
            }
            *sample += self.pcm.at(at) * self.gain;
        }
    }
}
