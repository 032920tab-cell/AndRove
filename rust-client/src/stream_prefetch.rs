//! Temporary stream interests shared by the local player and the receive owner.
//! The VM owns tickets. Neither the queue nor an abandoned call keeps Lua alive.
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, Weak,
};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Prefetch {
    active: AtomicBool,
    state: Mutex<State>,
}
#[derive(Default)]
struct State {
    queued: Vec<Entry>,
    next_send: Option<Instant>,
    next_check: Option<Instant>,
}
struct Entry {
    ticket: Weak<Ticket>,
    position: [f32; 3],
    radius: f64,
    sent: bool,
}
pub(crate) struct Ticket {
    done: AtomicBool,
    deadline: Option<Instant>,
}
impl Ticket {
    pub(crate) fn done(&self, now: Instant) -> bool {
        self.done.load(Ordering::Acquire) || self.deadline.is_some_and(|d| now >= d)
    }
}

impl Prefetch {
    pub(crate) fn request(
        &self,
        position: [f32; 3],
        radius: f64,
        timeout: f64,
        now: Instant,
    ) -> Option<Arc<Ticket>> {
        if !position.iter().all(|v| v.is_finite())
            || !timeout.is_finite()
            || timeout < 0.
            || !radius.is_finite()
        {
            return None;
        }
        let mut state = self.state.lock().ok()?;
        state
            .queued
            .retain(|e| e.ticket.upgrade().is_some_and(|t| !t.done(now)));
        if state.queued.len() >= 32 {
            return None;
        }
        let deadline = (timeout > 0.)
            .then(|| Duration::try_from_secs_f64(timeout).ok())
            .flatten()
            .and_then(|d| now.checked_add(d));
        let ticket = Arc::new(Ticket {
            done: AtomicBool::new(false),
            deadline,
        });
        let sent = state
            .queued
            .iter()
            .any(|e| e.sent && e.position == position && e.radius == radius);
        state.queued.push(Entry {
            position,
            radius,
            ticket: Arc::downgrade(&ticket),
            sent,
        });
        state.next_check = None;
        self.active.store(true, Ordering::Release);
        Some(ticket)
    }
    pub(crate) fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    /// Only the existing region history decides arrival. No new region map
    /// and no per-frame work in games that never request temporary coverage.
    pub(crate) fn service(
        &self,
        now: Instant,
        streaming: bool,
        low: bool,
        contains: impl Fn([f64; 3]) -> bool,
    ) -> Option<Vec<u8>> {
        if !self.active() {
            return None;
        }
        let mut state = self.state.lock().ok()?;
        if !low && state.next_check.is_some_and(|n| n > now) {
            return None;
        }
        state.next_check = Some(now + Duration::from_millis(50));
        state.queued.retain(|e| {
            let Some(ticket) = e.ticket.upgrade() else {
                return false;
            };
            if low || !streaming || ticket.done(now) || contains(e.position.map(f64::from)) {
                ticket.done.store(true, Ordering::Release);
                return false;
            }
            true
        });
        if state.queued.is_empty() {
            self.active.store(false, Ordering::Release);
            return None;
        }
        if state.next_send.is_some_and(|n| n > now) {
            return None;
        }
        let entry = state.queued.iter().find(|e| !e.sent)?;
        let ticket = entry.ticket.upgrade()?;
        let timeout = ticket.deadline.map_or(0., |deadline| {
            deadline
                .saturating_duration_since(now)
                .as_secs_f32()
                .ceil()
                .clamp(1., 86400.)
        });
        let (position, radius) = (entry.position, entry.radius);
        let packet =
            rove_client_core::replication_out::stream_prefetch_request(position, radius, timeout)
                .ok()?;
        for e in &mut state.queued {
            if e.position == position && e.radius == radius {
                e.sent = true;
            }
        }
        state.next_send = Some(now + Duration::from_millis(200));
        Some(packet)
    }
}
