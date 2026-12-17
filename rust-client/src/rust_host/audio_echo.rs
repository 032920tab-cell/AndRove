//! One delay line per active echo bus. Charge floating-point samples
//! against the same byte budget as recorded and decoded PCM.
use super::*;

#[derive(Clone, PartialEq)]
pub(super) struct Echo {
    delay: f64,
    ramp: usize,
    feedback: f64,
    dry: f64,
    wet: f64,
}

fn bounds(key: &str) -> (f64, f64) {
    match key {
        "DelayTime" => (0.001, 5.),
        "RampTime" => (0., 60000.),
        "Feedback" => (0., 1.),
        _ => (-80., 10.),
    }
}

pub(super) fn setter(
    lua: &Lua,
    ctx: &WorldRef,
    id: &str,
    key: &str,
    value: Value,
) -> mlua::Result<bool> {
    if ctx.borrow().nodes.class_name(id) != Some("AudioEcho") {
        return Ok(false);
    }
    let (min, max) = bounds(key);
    world::set_property(
        lua,
        ctx,
        id,
        key,
        json!(number_value(&value)?.clamp(min, max)),
    )?;
    Ok(true)
}

impl Echo {
    pub(super) fn read(ctx: &WorldRef, id: &str) -> Self {
        let read = |key, default| {
            let (min, max) = bounds(key);
            num(ctx, id, key, default).clamp(min, max)
        };
        Self {
            delay: read("DelayTime", 1.) * RATE,
            ramp: (read("RampTime", 0.) * RATE).round() as usize,
            feedback: read("Feedback", 0.5),
            dry: 10f64.powf(read("DryLevel", 0.) / 20.),
            wet: 10f64.powf(read("WetLevel", 0.) / 20.),
        }
    }
    pub(super) fn warmup(&self) -> usize {
        self.delay.ceil() as usize
    }
}

#[derive(Default)]
pub(super) struct Delay {
    ring: Vec<f32>,
    head: usize,
    delay: f64,
    target: f64,
    remaining: usize,
    step: f64,
}

impl Delay {
    pub(super) fn storage_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.ring.capacity() * 4
    }

    pub(super) fn apply(&mut self, echo: &Echo, samples: &mut [f64]) -> mlua::Result<()> {
        if self.target != echo.delay {
            let needed = echo.warmup() + 1;
            if needed > self.ring.len() {
                audio_samples::grow_delay(&mut self.ring, needed)?;
                // Oldest to newest, with silence before the retained history.
                self.ring.rotate_left(self.head);
                self.head = self.ring.len();
                self.ring.resize(needed, 0.);
            }
            self.remaining = if self.target == 0. { 0 } else { echo.ramp };
            self.target = echo.delay;
            if self.remaining == 0 {
                self.delay = self.target;
            } else {
                self.step = (self.target - self.delay) / self.remaining as f64;
            }
        }
        let n = self.ring.len();
        for x in samples {
            if self.remaining > 0 {
                self.remaining -= 1;
                self.delay += self.step;
                if self.remaining == 0 {
                    self.delay = self.target;
                }
            }
            let frames = self.delay as usize;
            let at = self.head + n - frames;
            let at = if at >= n { at - n } else { at };
            let prev = if at == 0 { n - 1 } else { at - 1 };
            let a = self.ring[at] as f64;
            let repeat = a + (self.ring[prev] as f64 - a) * (self.delay - frames as f64);
            self.ring[self.head] = (*x + echo.feedback * repeat) as f32;
            *x = echo.dry * *x + echo.wet * repeat;
            self.head += 1;
            if self.head == n {
                self.head = 0;
            }
        }
        Ok(())
    }
}

impl Drop for Delay {
    fn drop(&mut self) {
        audio_samples::release_delay(self.ring.capacity());
    }
}

#[test]
fn delay_ramp_preserves_old_samples_and_interpolates() {
    let mut line = Delay::default();
    let mut settings = Echo { delay: 48., ramp: 96, dry: 0., wet: 1., feedback: 0. };
    let mut input: Vec<_> = (0..100).map(f64::from).collect();
    line.apply(&settings, &mut input).unwrap();
    assert_eq!(input[99], 51.);
    settings.delay = 96.;
    let mut next: Vec<_> = (100..300).map(f64::from).collect();
    line.apply(&settings, &mut next).unwrap();
    assert_eq!(next[0], 51.5);
    assert_eq!(next[95], 99.);
    assert_eq!(next[199], 203.);
}
