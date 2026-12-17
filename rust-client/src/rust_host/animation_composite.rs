//! Fold each authored path once in pin order, before rig binding.
use super::*;

#[derive(Default)]
pub(super) struct Fold {
    pub joints: FrameMap<Vec<String>, CFrameValue>,
    pub numbers: FrameMap<Box<[Rc<str>]>, f64>,
}

impl Fold {
    fn combine(
        frame: &mut CFrameValue,
        extra: &CFrameValue,
        amount: f64,
        sign: i8,
    ) -> mlua::Result<()> {
        if sign == 0 {
            *frame = CFrameValue::new(
                std::array::from_fn(|i| {
                    frame.position[i] + amount * (extra.position[i] - frame.position[i])
                }),
                cframe::slerp(frame.rotation, extra.rotation, amount)?,
            );
        } else {
            Overlay::delta(frame, extra, amount * f64::from(sign))?;
        }
        Ok(())
    }

    fn merge(&mut self, child: Self, gain: f64, sign: i8, work: &mut usize) -> mlua::Result<()> {
        *work += child.joints.len() + child.numbers.len();
        if *work > 65536 {
            return Err(err("animation composite exceeds channel limit"));
        }
        for (key, extra) in child.joints {
            Self::combine(
                self.joints.entry(key).or_insert_with(identity),
                &extra,
                gain,
                sign,
            )?;
        }
        for (key, extra) in child.numbers {
            let value = self.numbers.entry(key).or_default();
            *value += gain
                * if sign == 0 {
                    extra - *value
                } else {
                    extra * f64::from(sign)
                };
        }
        Ok(())
    }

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
        let layers = blend.layers.as_ref().unwrap();
        let mut stack: Vec<(usize, Self, f64, i8)> = Vec::new();
        let mut i = 0;
        loop {
            while stack.last().is_some_and(|s| s.0 == i) {
                let (_, mut parent, gain, sign) = stack.pop().unwrap();
                parent.merge(result, gain, sign, work)?;
                result = parent;
            }
            if i == layers.len() {
                break;
            }
            let layer = &layers[i];
            if let Some((size, op)) = layer.group.as_deref() {
                let gain = op.weight(params);
                if gain == 0. {
                    i += size;
                    continue;
                }
                stack.push((i + size, std::mem::take(&mut result), gain, op.sign));
            }
            let (_, id, window) = &blend.stops[i];
            i += 1;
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
                Self::combine(frame, &extra, amount, layer.sign)?;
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
