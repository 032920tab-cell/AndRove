use super::*;
use std::cell::Cell;

#[derive(Default, Clone, Copy)]
struct State {
    high: bool,
    active: bool,
    age: f64,
    origin: f64,
    fade: Option<(f64, f64)>,
    weight: f64,
    started: bool,
    emit: bool,
}

pub(super) struct Shot {
    trigger: bool,
    cancel: bool,
    interrupt: bool,
    before: bool,
    durations: [f64; 2],
    cubic: [bool; 2],
    wires: [Option<expression::Formula>; 3],
    state: Cell<State>,
}

pub(super) fn choice(node: &GraphNode, key: &str, kind: &str) -> Option<String> {
    let v = node.attributes.get(key)?;
    if let Some(name) = v.as_str() {
        return Some(name.to_owned());
    }
    enums::catalog_name(kind, v.as_i64().or_else(|| v["$enum"]["value"].as_i64())?)
        .map(str::to_owned)
}

impl Shot {
    pub fn new(node: &GraphNode) -> Self {
        let flag = |k: &str, d| node.attributes.get(k).and_then(Json::as_bool).unwrap_or(d);
        Self {
            trigger: flag("Trigger", false),
            cancel: flag("Cancel", false),
            interrupt: flag("Interruptible", true),
            before: choice(node, "TransitionOutWhen", "AnimationNodeTransitionWhen").as_deref()
                == Some("BeforeFinished"),
            durations: ["TransitionInDuration", "TransitionOutDuration"].map(|k| {
                node.attributes
                    .get(k)
                    .and_then(Json::as_f64)
                    .unwrap_or(0.15)
                    .max(0.)
            }),
            cubic: ["TransitionInCurve", "TransitionOutCurve"]
                .map(|k| choice(node, k, "PoseEasingStyle").as_deref() == Some("CubicV2")),
            wires: [None, None, None],
            state: Cell::default(),
        }
    }
    pub fn wire(&mut self, key: &str, f: expression::Formula) -> Option<()> {
        let i = ["Trigger", "Cancel", "Interruptible"]
            .iter()
            .position(|k| *k == key)?;
        if self.wires[i].is_some() {
            return None;
        }
        self.wires[i] = Some(f);
        Some(())
    }
    pub fn reset(&self) {
        self.state.set(State::default());
    }
    pub fn weight(&self) -> f64 {
        self.state.get().weight
    }
    pub fn origin(&self) -> f64 {
        self.state.get().origin
    }
    pub fn events(&self) -> (bool, bool) {
        let s = self.state.get();
        (s.emit, s.started)
    }
    pub fn audible_at(&self, age: f64) -> bool {
        let s = self.state.get();
        match s.fade {
            Some((at, gain)) if age >= at => gain > 0. && age < at + self.durations[1],
            _ => self.curve(0, age) > 0.,
        }
    }
    fn curve(&self, i: usize, t: f64) -> f64 {
        let x = if self.durations[i] == 0. {
            1.
        } else {
            (t / self.durations[i]).clamp(0., 1.)
        };
        if self.cubic[i] {
            x * x * (3. - 2. * x)
        } else {
            x
        }
    }
    pub fn step(&self, params: Option<&mlua::Table>, start: f64, delta: f64, duration: f64) {
        let flag = |i: usize, d| {
            self.wires[i]
                .as_ref()
                .and_then(|f| f.boolean(params))
                .unwrap_or(d)
        };
        let high = flag(0, self.trigger);
        let mut s = self.state.get();
        s.started = high && !s.high && (!s.active || flag(2, self.interrupt));
        if s.started {
            s = State {
                active: true,
                started: true,
                origin: start,
                ..State::default()
            };
        }
        s.high = high;
        s.emit = false;
        if s.active {
            if flag(1, self.cancel) && s.fade.is_none() {
                s.fade = Some((s.age, s.weight));
            }
            let old = s.age;
            s.age += delta.abs();
            let out = if self.before {
                (duration - self.durations[1]).max(0.)
            } else {
                duration
            };
            if s.fade.is_none() && s.age >= out {
                s.fade = Some((out, self.curve(0, out)));
            }
            s.weight = match s.fade {
                Some((at, gain)) => gain * (1. - self.curve(1, s.age - at)),
                None => self.curve(0, s.age),
            };
            s.emit = old < duration
                && (s.weight > 0.
                    || s.fade.is_some_and(|(at, gain)| {
                        gain > 0. && (at > old || self.durations[1] > 0.)
                    }));
            if s.fade.is_some() && s.weight <= 0. {
                s.active = false;
            }
        }
        self.state.set(s);
    }
}
