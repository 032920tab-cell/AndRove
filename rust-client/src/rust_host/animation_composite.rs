//! Fold each authored path once in pin order, before rig binding.
use super::*;

#[derive(Default)]
pub(super) struct Fold {
    pub joints: FrameMap<Vec<String>, CFrameValue>,
    pub numbers: FrameMap<Box<[Rc<str>]>, f64>,
}

impl Fold {
    pub fn sample(
        store: &Store,
        graph: &animation_parameters::GraphSource,
        params: Option<&mlua::Table>,
        position: f64,
        length: f64,
        work: &mut usize,
        velocity: Option<(f64, usize)>,
    ) -> mlua::Result<Self> {
        let blend = graph.blend.as_ref().unwrap();
        let mut result = Self::default();
        for (layer, (_, id, window)) in blend.layers.as_ref().unwrap().iter().zip(&blend.stops) {
            let gain = layer.weight(params);
            if gain == 0. {
                continue;
            }
            let Some(clip) = store.animation_clips.get(id) else {
                continue;
            };
            clip.touch(store.clock);
            let full = clip["length"].as_f64().unwrap_or_default();
            let duration = window.duration(full);
            let mut time = graph.sample_time(*window, position, length, duration);
            if let Some((span, k)) = velocity {
                let delta = span * graph.child_rate(*window);
                if window.once() {
                    let at = graph.elapsed(*window, position, length, duration);
                    if k == 1 && at >= 0. && at < duration {
                        time = (at + delta).clamp(0., duration);
                    }
                } else {
                    let a = (time + delta.min(0.)).clamp(0., (duration - delta.abs()).max(0.));
                    time = if (delta < 0.) == (k == 0) {
                        (a + delta.abs()).min(duration)
                    } else {
                        a
                    };
                }
            }
            let time = window.time(time, full);
            let poses = clip.poses();
            *work += poses.channels.len() + poses.numbers.len();
            if *work > 65536 {
                return Err(err("animation composite exceeds channel limit"));
            }
            for channel in &poses.channels {
                let Some(name) = channel.path.last() else {
                    continue;
                };
                let (extra, weight) = channel.sample(time)?;
                let amount = gain * weight * graph.overlay_mask(*window, name);
                if amount == 0. {
                    continue;
                }
                let frame = match result.joints.get_mut(&channel.path) {
                    Some(frame) => frame,
                    None => result
                        .joints
                        .entry(channel.path.clone())
                        .or_insert_with(identity),
                };
                if layer.sign == 0 {
                    *frame = CFrameValue::new(
                        std::array::from_fn(|i| {
                            frame.position[i] + amount * (extra.position[i] - frame.position[i])
                        }),
                        cframe::slerp(frame.rotation, extra.rotation, amount)?,
                    );
                } else {
                    Overlay::delta(frame, &extra, amount * f64::from(layer.sign))?;
                }
            }
            if velocity.is_some() {
                continue;
            }
            for channel in &poses.numbers {
                let name = &channel.path[channel.path.len() - 3];
                let (extra, weight) = channel.sample(time)?;
                let amount = gain * weight * graph.overlay_mask(*window, name);
                if amount == 0. {
                    continue;
                }
                let value = match result.numbers.get_mut(&channel.path) {
                    Some(value) => value,
                    None => result.numbers.entry(channel.path.clone()).or_default(),
                };
                if layer.sign == 0 {
                    *value += (extra - *value) * amount;
                } else {
                    *value += extra * amount * f64::from(layer.sign);
                }
            }
        }
        Ok(result)
    }
}
