//! Fold each authored path once in pin order, before rig binding.
use super::*;

#[derive(Default)]
pub(super) struct Fold {
    pub joints: FrameMap<Vec<String>, (CFrameValue, f64)>,
    pub numbers: FrameMap<Box<[Rc<str>]>, (f64, f64)>,
}

impl Fold {
    // Store the unattenuated pose and its coverage separately. Compositing
    // against identity here would hide lower layers at the next merge.
    fn weights(base: f64, amount: f64, sign: i8) -> (f64, f64, f64) {
        let retained = if sign == 0 {
            base * (1. - amount)
        } else {
            base
        };
        let coverage = if sign == 0 {
            base + (1. - base) * amount.clamp(0., 1.)
        } else {
            base.max(amount.abs().min(1.))
        };
        let coverage = if coverage == 0. { 1. } else { coverage };
        (retained / coverage, amount / coverage, coverage)
    }

    fn number(target: &mut (f64, f64), extra: f64, amount: f64, sign: i8) {
        let (base, top, coverage) = Self::weights(target.1, amount, sign);
        *target = (
            target.0 * base + extra * top * if sign < 0 { -1. } else { 1. },
            coverage,
        );
    }

    fn combine(
        target: &mut (CFrameValue, f64),
        extra: &CFrameValue,
        amount: f64,
        sign: i8,
    ) -> mlua::Result<()> {
        let (base, top, coverage) = Self::weights(target.1, amount, sign);
        let frame = &mut target.0;
        target.1 = coverage;
        if sign == 0 {
            *frame = CFrameValue::new(
                std::array::from_fn(|i| frame.position[i] * base + top * extra.position[i]),
                cframe::slerp(frame.rotation, extra.rotation, top)?,
            );
        } else {
            if base != 1. {
                let previous = std::mem::replace(frame, identity());
                Overlay::delta(frame, &previous, base)?;
            }
            Overlay::delta(frame, extra, top * f64::from(sign))?;
        }
        Ok(())
    }

    fn merge(
        &mut self,
        child: Self,
        gain: f64,
        op: &animation_parameters::Layer,
        graph: &animation_parameters::GraphSource,
        work: &mut usize,
    ) -> mlua::Result<()> {
        let sign = op.sign;
        let initial = if op.rest_base { 1. } else { 0. };
        *work += child.joints.len() + child.numbers.len();
        if *work > 65536 {
            return Err(err("animation composite exceeds channel limit"));
        }
        for (key, (extra, weight)) in child.joints {
            let gain = gain * weight * graph.branch_mask(op.mask, key.last().unwrap());
            if gain == 0. {
                continue;
            }
            Self::combine(
                self.joints
                    .entry(key)
                    .or_insert_with(|| (identity(), initial)),
                &extra,
                gain,
                sign,
            )?;
        }
        for (key, (extra, weight)) in child.numbers {
            let gain = gain * weight * graph.branch_mask(op.mask, &key[key.len() - 3]);
            if gain == 0. {
                continue;
            }
            let value = self.numbers.entry(key).or_insert((0., initial));
            Self::number(value, extra, gain, sign);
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
        let mut stack: Vec<(usize, Self, f64, &animation_parameters::Layer)> = Vec::new();
        let mut i = 0;
        'inputs: loop {
            while stack.last().is_some_and(|s| s.0 == i) {
                let (_, mut parent, gain, op) = stack.pop().unwrap();
                parent.merge(result, gain, op, graph, work)?;
                result = parent;
            }
            if i == layers.len() {
                break;
            }
            let layer = &layers[i];
            let mut group = layer.group.as_deref();
            while let Some((size, op)) = group {
                let gain = op.weight(params);
                if gain == 0. {
                    i += size;
                    continue 'inputs;
                }
                stack.push((i + size, std::mem::take(&mut result), gain, op));
                group = op.group.as_deref();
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
            let initial = if layer.rest_base { 1. } else { 0. };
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
                        .or_insert_with(|| (identity(), initial)),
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
                    None => result
                        .numbers
                        .entry(channel.path.clone())
                        .or_insert((0., initial)),
                };
                Self::number(value, extra, amount, layer.sign);
            }
        }
        Ok(result)
    }
}
