use super::*;
use std::cell::Cell;

#[derive(Clone, Copy, Default)]
struct State {
    current: Option<usize>,
    previous: Option<usize>,
    age: f64,
    before: f64,
    started: bool,
}

pub(super) struct Selector {
    names: HashMap<String, usize>,
    transitions: Vec<(f64, bool)>,
    origins: Vec<Cell<f64>>,
    default: String,
    duration: f64,
    cubic: bool,
    state: Cell<State>,
}

impl Selector {
    pub fn new(node: &GraphNode) -> Self {
        Self {
            names: HashMap::new(),
            transitions: Vec::new(),
            origins: Vec::new(),
            default: node
                .attributes
                .get("Selection")
                .and_then(Json::as_str)
                .unwrap_or_default()
                .to_owned(),
            duration: node
                .attributes
                .get("DefaultTransitionDuration")
                .and_then(Json::as_f64)
                .unwrap_or(0.15)
                .max(0.),
            cubic: shot::choice(node, "DefaultTransitionCurve", "PoseEasingStyle").as_deref()
                == Some("CubicV2"),
            state: Cell::default(),
        }
    }
    pub fn add(&mut self, link: &PoseLink) -> Option<u16> {
        let i = self.transitions.len();
        if self.names.insert(link.name.clone(), i).is_some() {
            return None;
        }
        let duration = link
            .attributes
            .get("TransitionOverrideDuration")
            .and_then(Json::as_f64)
            .unwrap_or(self.duration)
            .max(0.);
        let cubic = link
            .attributes
            .get("TransitionOverrideCurve")
            .map_or(self.cubic, |v| {
                v.as_str() == Some("CubicV2")
                    || v.as_i64() == Some(5)
                    || v["$enum"]["value"].as_i64() == Some(5)
            });
        self.transitions.push((duration, cubic));
        self.origins.push(Cell::new(0.));
        i.try_into().ok()
    }
    pub fn reset(&self) {
        self.state.set(State::default());
    }
    pub fn origin(&self, i: u16) -> f64 {
        self.origins[i as usize].get()
    }
    pub fn step(
        &self,
        g: &GraphSource,
        b: &Blend,
        params: Option<&mlua::Table>,
        start: f64,
        delta: f64,
    ) {
        let next = match &b.driver {
            Some(f) => f.text_index(params, &self.names),
            None => self.names.get(&self.default).copied(),
        };
        let mut s = self.state.get();
        s.started = next != s.current;
        if s.started {
            s.previous = s.current;
            s.current = next;
            s.age = 0.;
            if let Some(i) = next {
                let (rate, bias) = g.clock(b.stops[i].2);
                self.origins[i].set(start * rate + bias);
            }
        }
        s.before = s.age;
        s.age += delta.abs();
        if let Some(i) = s.current {
            if s.before >= self.transitions[i].0 {
                s.previous = None;
            }
        } else {
            s.previous = None;
        }
        self.state.set(s);
    }
    pub fn weight(&self, at: f64) -> f64 {
        let s = self.state.get();
        let Some(i) = s.current else { return 0. };
        let (duration, cubic) = self.transitions[i];
        if s.previous.is_none() || duration == 0. {
            return 1.;
        }
        let t = (at / duration).clamp(0., 1.);
        if cubic {
            t * t * (3. - 2. * t)
        } else {
            t
        }
    }
    pub fn audible(&self, index: usize, at: f64) -> bool {
        let s = self.state.get();
        let x = self.weight(s.before + at);
        if index == 0 {
            x > 0.
        } else {
            x < 1. && s.previous.is_some()
        }
    }
    pub fn started(&self) -> bool {
        self.state.get().started
    }
    pub fn samples<'a>(&self, b: &'a Blend) -> [(&'a str, f64, ClipWindow); 3] {
        let mut out = [("", 0., ClipWindow::default()); 3];
        let s = self.state.get();
        let x = self.weight(s.age);
        for (k, index) in [s.current, s.previous].into_iter().enumerate() {
            if let Some(i) = index {
                let (_, id, w) = &b.stops[i];
                out[k] = (id, if k == 0 { x } else { 1. - x }, *w);
            }
        }
        out
    }
}
