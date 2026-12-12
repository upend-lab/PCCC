use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::mapping::TouchAction;

pub trait TransportBackend: Send + Sync {
    fn send_touch(&self, action: TouchAction, pointer_id: u64, x: f64, y: f64) -> Result<bool, String>;
    fn send_keycode(&self, keycode: i32, down: bool) -> Result<bool, String>;
    fn release_all(&self) -> Result<bool, String>;
    fn set_video_size(&self, width: u32, height: u32) -> Result<(), String>;
    fn abort(&self);
}

#[derive(Debug, Clone)]
pub enum SchedEvent {
    Touch {
        action: TouchAction,
        pointer_id: u64,
        x: f64,
        y: f64,
    },
    Key {
        keycode: i32,
        down: bool,
    },
    Release,
    Geometry {
        width: u32,
        height: u32,
    },
}

impl SchedEvent {
    fn is_move(&self) -> bool {
        matches!(
            self,
            Self::Touch {
                action: TouchAction::Move,
                ..
            }
        )
    }

    fn is_touch_or_key(&self) -> bool {
        matches!(self, Self::Touch { .. } | Self::Key { .. })
    }

    fn kind_name(&self) -> &'static str {
        match self {
            Self::Touch { .. } => "touch",
            Self::Key { .. } => "key",
            Self::Release => "release",
            Self::Geometry { .. } => "geometry",
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LatencySnapshot {
    pub samples: usize,
    pub queue_p95_ms: f64,
    pub send_p95_ms: f64,
}

struct Session {
    transport: Arc<dyn TransportBackend>,
    generation: u64,
    valid: bool,
    error: Option<String>,
    keys: HashSet<i32>,
}

struct Work {
    session: Arc<Mutex<Session>>,
    events: Vec<SchedEvent>,
    ticket: u64,
    created: Instant,
    completed: usize,
    is_move_only: bool,
}

struct SchedulerState {
    queue: VecDeque<Work>,
    queued: usize,
    inflight: Option<WorkMeta>,
    generation: u64,
    ticket: u64,
    session: Option<Arc<Mutex<Session>>>,
    closing: bool,
    sent: u64,
    coalesced: u64,
    dropped: u64,
    latencies: VecDeque<(Instant, f64, f64)>,
}

#[derive(Clone, Copy)]
struct WorkMeta {
    session_gen: u64,
    ticket: u64,
    created: Instant,
    event_len: usize,
}

pub type FailureCallback = Arc<dyn Fn(&str) + Send + Sync>;

pub struct EventScheduler {
    capacity: usize,
    on_failure: Option<FailureCallback>,
    state: Arc<(Mutex<SchedulerState>, Condvar)>,
    writer: Option<JoinHandle<()>>,
}

impl EventScheduler {
    pub fn new(
        transport: Option<Arc<dyn TransportBackend>>,
        capacity: usize,
        on_failure: Option<FailureCallback>,
    ) -> Self {
        assert!(capacity >= 1, "capacity must be positive");
        let (generation, session) = match transport {
            Some(t) => (
                1,
                Some(Arc::new(Mutex::new(Session {
                    transport: t,
                    generation: 1,
                    valid: true,
                    error: None,
                    keys: HashSet::new(),
                }))),
            ),
            None => (0, None),
        };
        let state = Arc::new((
            Mutex::new(SchedulerState {
                queue: VecDeque::new(),
                queued: 0,
                inflight: None,
                generation,
                ticket: 0,
                session,
                closing: false,
                sent: 0,
                coalesced: 0,
                dropped: 0,
                latencies: VecDeque::with_capacity(512),
            }),
            Condvar::new(),
        ));
        let state_bg = Arc::clone(&state);
        let on_failure_bg = on_failure.clone();
        let writer = thread::Builder::new()
            .name("event-writer".into())
            .spawn(move || Self::run_writer(state_bg, capacity, on_failure_bg))
            .expect("spawn event-writer");
        Self {
            capacity,
            on_failure,
            state,
            writer: Some(writer),
        }
    }

    fn notify_failure(on_failure: &Option<FailureCallback>, session: &Arc<Mutex<Session>>, error: &str) {
        let transport = {
            let guard = session.lock().unwrap();
            Arc::clone(&guard.transport)
        };
        transport.abort();
        if let Some(cb) = on_failure {
            cb(error);
        }
    }

    fn invalidate_locked(state: &mut SchedulerState, session: &Arc<Mutex<Session>>, error: String) -> bool {
        {
            let mut sess = session.lock().unwrap();
            if !sess.valid {
                return false;
            }
            sess.valid = false;
            sess.error = Some(error);
        }
        state.dropped += state.queued as u64;
        state.queue.clear();
        state.queued = 0;
        true
    }

    fn discard_moves_locked(state: &mut SchedulerState) -> usize {
        let mut kept = VecDeque::with_capacity(state.queue.len());
        let mut kept_events = 0usize;
        while let Some(work) = state.queue.pop_front() {
            if !work.is_move_only {
                kept_events += work.events.len();
                kept.push_back(work);
            }
        }
        let count = state.queued.saturating_sub(kept_events);
        state.queue = kept;
        state.queued = kept_events;
        state.dropped += count as u64;
        count
    }

    pub fn bind_transport(&self, transport: Option<Arc<dyn TransportBackend>>) -> Result<u64, String> {
        let old_transport: Option<Arc<dyn TransportBackend>>;
        let generation: u64;
        {
            let (lock, cv) = &*self.state;
            let mut state = lock.lock().unwrap();
            if state.closing {
                return Err("scheduler is closing".into());
            }
            if let Some(ref next) = transport {
                if let Some(ref inf) = state.inflight {
                    if let Some(ref cur) = state.session {
                        let cur_gen = cur.lock().unwrap().generation;
                        if inf.session_gen != cur_gen {
                            // Compare against the in-flight session pointer if needed
                        }
                    }
                    let _ = inf;
                }
                if let Some(ref old) = state.session {
                    let guard = old.lock().unwrap();
                    if Arc::ptr_eq(&guard.transport, next) {
                        if guard.valid {
                            return Ok(guard.generation);
                        }
                        return Err("a new session requires a fresh transport object".into());
                    }
                }
            }
            old_transport = state.session.as_ref().map(|old| {
                let mut guard = old.lock().unwrap();
                guard.valid = false;
                Arc::clone(&guard.transport)
            });
            state.dropped += state.queued as u64;
            state.queue.clear();
            state.queued = 0;
            state.generation += 1;
            state.latencies.clear();
            state.session = transport.map(|t| {
                Arc::new(Mutex::new(Session {
                    transport: t,
                    generation: state.generation,
                    valid: true,
                    error: None,
                    keys: HashSet::new(),
                }))
            });
            generation = state.generation;
            cv.notify_all();
        }
        if let Some(old) = old_transport {
            old.abort();
        }
        Ok(generation)
    }

    pub fn discard_moves(&self) -> usize {
        let (lock, cv) = &*self.state;
        let mut state = lock.lock().unwrap();
        let count = Self::discard_moves_locked(&mut state);
        cv.notify_all();
        count
    }

    pub fn submit_touch(&self, action: TouchAction, pointer_id: u64, x: f64, y: f64) -> bool {
        self.submit_internal(
            vec![SchedEvent::Touch {
                action,
                pointer_id,
                x,
                y,
            }],
            false,
        )
    }

    pub fn submit_key(&self, keycode: i32, down: bool) -> bool {
        self.submit_internal(vec![SchedEvent::Key { keycode, down }], false)
    }

    pub fn submit_batch(&self, events: Vec<SchedEvent>) -> bool {
        self.submit_internal(events, false)
    }

    pub fn release_all(&self, discard_moves: bool) -> bool {
        self.submit_internal(vec![SchedEvent::Release], discard_moves)
    }

    pub fn update_geometry(&self, width: u32, height: u32) -> Result<bool, String> {
        if width == 0 || height == 0 {
            return Err("geometry dimensions must be positive".into());
        }
        Ok(self.submit_internal(vec![SchedEvent::Geometry { width, height }], true))
    }

    fn submit_internal(&self, events: Vec<SchedEvent>, discard_moves: bool) -> bool {
        let failure_session: Option<(Arc<Mutex<Session>>, String)>;
        {
            let (lock, cv) = &*self.state;
            let mut state = lock.lock().unwrap();
            let Some(session) = state.session.clone() else {
                state.dropped += events.len() as u64;
                return false;
            };
            let valid = session.lock().unwrap().valid;
            if state.closing || !valid {
                state.dropped += events.len() as u64;
                return false;
            }
            if events.is_empty() {
                return true;
            }
            if discard_moves {
                Self::discard_moves_locked(&mut state);
            }
            let now = Instant::now();
            state.ticket += 1;
            let is_move_only = !events.is_empty() && events.iter().all(SchedEvent::is_move);
            if is_move_only && events.len() <= self.capacity {
                let mut trailing_count = 0usize;
                for pending in state.queue.iter().rev() {
                    if !pending.is_move_only {
                        break;
                    }
                    trailing_count += 1;
                }
                let start_idx = state.queue.len() - trailing_count;
                let mut latest: Vec<(u64, SchedEvent)> = Vec::new();
                let mut old_count = 0usize;
                let mut min_ticket = state.ticket;
                let mut min_created = now;
                for pending in state.queue.iter().skip(start_idx) {
                    old_count += pending.events.len();
                    min_ticket = min_ticket.min(pending.ticket);
                    min_created = min_created.min(pending.created);
                    for ev in &pending.events {
                        if let SchedEvent::Touch { pointer_id, .. } = ev {
                            latest.retain(|(id, _)| id != pointer_id);
                            latest.push((*pointer_id, ev.clone()));
                        }
                    }
                }
                for ev in &events {
                    if let SchedEvent::Touch { pointer_id, .. } = ev {
                        latest.retain(|(id, _)| id != pointer_id);
                        latest.push((*pointer_id, ev.clone()));
                    }
                }
                let merged: Vec<SchedEvent> = latest.into_iter().map(|(_, ev)| ev).collect();
                if state.queued - old_count + merged.len() <= self.capacity {
                    for _ in 0..trailing_count {
                        state.queue.pop_back();
                    }
                    let merged_len = merged.len();
                    let coalesced_delta = (old_count + events.len() - merged_len) as u64;
                    state.queue.push_back(Work {
                        session,
                        events: merged,
                        ticket: min_ticket,
                        created: min_created,
                        completed: 0,
                        is_move_only: true,
                    });
                    state.queued = state.queued + merged_len - old_count;
                    state.coalesced += coalesced_delta;
                    cv.notify_all();
                    return true;
                }
            }

            if state.queued + events.len() > self.capacity {
                let critical = events.iter().any(|e| !e.is_move());
                state.dropped += events.len() as u64;
                if !critical && events.len() <= self.capacity {
                    return false;
                }
                let err = "critical input queue capacity exceeded".to_string();
                Self::invalidate_locked(&mut state, &session, err.clone());
                cv.notify_all();
                failure_session = Some((session, err));
            } else {
                let len = events.len();
                let ticket = state.ticket;
                state.queue.push_back(Work {
                    session,
                    events,
                    ticket,
                    created: now,
                    completed: 0,
                    is_move_only,
                });
                state.queued += len;
                cv.notify_all();
                return true;
            }
        }
        if let Some((session, err)) = failure_session {
            Self::notify_failure(&self.on_failure, &session, &err);
        }
        false
    }

    pub fn flush(&self, timeout: Option<Duration>) -> bool {
        let deadline = timeout.map(|d| Instant::now() + d);
        let (lock, cv) = &*self.state;
        let mut state = lock.lock().unwrap();
        let generation = state.generation;
        let target = state.ticket;
        let current_thread = thread::current().id();
        loop {
            let failed = state
                .session
                .as_ref()
                .is_some_and(|s| s.lock().unwrap().error.is_some());
            if generation != state.generation || failed {
                return false;
            }
            let pending_q = state.queue.iter().any(|w| w.ticket <= target);
            let pending_inf = state.inflight.is_some_and(|w| w.ticket <= target);
            if !pending_q && !pending_inf {
                return true;
            }
            if self.writer.as_ref().is_some_and(|w| w.thread().id() == current_thread) {
                return false;
            }
            if let Some(dl) = deadline {
                let now = Instant::now();
                if now >= dl {
                    return false;
                }
                let (guard, wait_res) = cv.wait_timeout(state, dl - now).unwrap();
                state = guard;
                if wait_res.timed_out() {
                    // loop rechecks conditions
                }
            } else {
                state = cv.wait(state).unwrap();
            }
        }
    }

    fn release_on_writer(
        state_arc: &Arc<(Mutex<SchedulerState>, Condvar)>,
        session: &Arc<Mutex<Session>>,
    ) -> Result<(), String> {
        let transport = {
            let guard = session.lock().unwrap();
            Arc::clone(&guard.transport)
        };
        if !transport.release_all()? {
            return Err("transport release_all returned False".into());
        }
        let mut keys: Vec<i32> = session.lock().unwrap().keys.iter().copied().collect();
        keys.sort_unstable();
        for keycode in keys {
            if !transport.send_keycode(keycode, false)? {
                return Err("transport key release returned False".into());
            }
            session.lock().unwrap().keys.remove(&keycode);
            state_arc.0.lock().unwrap().sent += 1;
        }
        Ok(())
    }

    fn execute_work(
        state_arc: &Arc<(Mutex<SchedulerState>, Condvar)>,
        capacity: usize,
        work: &mut Work,
    ) -> Result<(), String> {
        let transport = {
            let guard = work.session.lock().unwrap();
            Arc::clone(&guard.transport)
        };
        let total = work.events.len();
        for idx in 0..total {
            let valid = work.session.lock().unwrap().valid;
            if !valid {
                state_arc.0.lock().unwrap().dropped += (total - idx) as u64;
                return Ok(());
            }
            let ev = work.events[idx].clone();
            let kind = ev.kind_name();
            let is_tk = ev.is_touch_or_key();
            let ok = match ev {
                SchedEvent::Touch {
                    action,
                    pointer_id,
                    x,
                    y,
                } => transport.send_touch(action, pointer_id, x, y)?,
                SchedEvent::Key { keycode, down } => {
                    {
                        let sess = work.session.lock().unwrap();
                        if down && !sess.keys.contains(&keycode) && sess.keys.len() >= capacity {
                            return Err("pressed key registry capacity exceeded".into());
                        }
                    }
                    let sent_ok = transport.send_keycode(keycode, down)?;
                    if sent_ok {
                        let mut sess = work.session.lock().unwrap();
                        if down {
                            sess.keys.insert(keycode);
                        } else {
                            sess.keys.remove(&keycode);
                        }
                    }
                    sent_ok
                }
                SchedEvent::Release => {
                    Self::release_on_writer(state_arc, &work.session)?;
                    true
                }
                SchedEvent::Geometry { width, height } => {
                    Self::release_on_writer(state_arc, &work.session)?;
                    let still_valid = work.session.lock().unwrap().valid;
                    if !still_valid {
                        return Ok(());
                    }
                    transport.set_video_size(width, height)?;
                    true
                }
            };
            if !ok {
                return Err(format!("transport {kind} returned False"));
            }
            work.completed += 1;
            if is_tk {
                state_arc.0.lock().unwrap().sent += 1;
            }
        }
        Ok(())
    }

    fn run_writer(
        state_arc: Arc<(Mutex<SchedulerState>, Condvar)>,
        capacity: usize,
        on_failure: Option<FailureCallback>,
    ) {
        let (lock, cv) = &*state_arc;
        loop {
            let mut final_item = false;
            let mut work = {
                let mut state = lock.lock().unwrap();
                while state.queue.is_empty() && !state.closing {
                    state = cv.wait(state).unwrap();
                }
                if let Some(w) = state.queue.pop_front() {
                    state.queued -= w.events.len();
                    let session_gen = w.session.lock().unwrap().generation;
                    state.inflight = Some(WorkMeta {
                        session_gen,
                        ticket: w.ticket,
                        created: w.created,
                        event_len: w.events.len(),
                    });
                    w
                } else if let Some(ref session) = state.session {
                    let valid = session.lock().unwrap().valid;
                    if valid {
                        let session_c = Arc::clone(session);
                        let session_gen = session_c.lock().unwrap().generation;
                        state.ticket += 1;
                        let ticket = state.ticket;
                        let now = Instant::now();
                        state.inflight = Some(WorkMeta {
                            session_gen,
                            ticket,
                            created: now,
                            event_len: 1,
                        });
                        final_item = true;
                        Work {
                            session: session_c,
                            events: vec![SchedEvent::Release],
                            ticket,
                            created: now,
                            completed: 0,
                            is_move_only: false,
                        }
                    } else {
                        cv.notify_all();
                        return;
                    }
                } else {
                    cv.notify_all();
                    return;
                }
            };

            let started = Instant::now();
            let result = Self::execute_work(&state_arc, capacity, &mut work);
            let finished = Instant::now();

            if let Err(err) = result {
                let notify = {
                    let mut state = lock.lock().unwrap();
                    state.dropped += (work.events.len() - work.completed) as u64;
                    Self::invalidate_locked(&mut state, &work.session, err.clone())
                };
                if notify {
                    Self::notify_failure(&on_failure, &work.session, &err);
                }
            }

            {
                let mut state = lock.lock().unwrap();
                let is_cur_valid = state.session.as_ref().is_some_and(|s| {
                    Arc::ptr_eq(s, &work.session) && s.lock().unwrap().valid
                });
                if is_cur_valid
                    && work.completed == work.events.len()
                    && work.events.iter().all(SchedEvent::is_touch_or_key)
                {
                    if state.latencies.len() >= 512 {
                        state.latencies.pop_front();
                    }
                    let q_secs = started.saturating_duration_since(work.created).as_secs_f64();
                    let s_secs = finished.saturating_duration_since(started).as_secs_f64();
                    state.latencies.push_back((finished, q_secs, s_secs));
                }
                state.inflight = None;
                cv.notify_all();
            }

            if final_item {
                return;
            }
        }
    }

    pub fn close(&mut self, timeout: Option<Duration>) -> bool {
        {
            let (lock, cv) = &*self.state;
            let mut state = lock.lock().unwrap();
            state.closing = true;
            Self::discard_moves_locked(&mut state);
            cv.notify_all();
        }
        let Some(handle) = self.writer.take() else {
            return !self.failed();
        };
        if handle.thread().id() == thread::current().id() {
            self.writer = Some(handle);
            return false;
        }
        if let Some(limit) = timeout {
            let deadline = Instant::now() + limit;
            loop {
                if handle.is_finished() {
                    let _ = handle.join();
                    return !self.failed();
                }
                if Instant::now() >= deadline {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            let notify_session = {
                let (lock, cv) = &*self.state;
                let mut state = lock.lock().unwrap();
                if let Some(session) = state.session.clone() {
                    let err = "scheduler close deadline exceeded".to_string();
                    let notify = Self::invalidate_locked(&mut state, &session, err.clone());
                    cv.notify_all();
                    if notify {
                        Some((session, err))
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some((session, err)) = notify_session {
                Self::notify_failure(&self.on_failure, &session, &err);
            }
            false
        } else {
            let _ = handle.join();
            !self.failed()
        }
    }

    pub fn failed(&self) -> bool {
        let state = self.state.0.lock().unwrap();
        state
            .session
            .as_ref()
            .is_some_and(|s| s.lock().unwrap().error.is_some())
    }

    pub fn error(&self) -> Option<String> {
        let state = self.state.0.lock().unwrap();
        state
            .session
            .as_ref()
            .and_then(|s| s.lock().unwrap().error.clone())
    }

    pub fn generation(&self) -> u64 {
        self.state.0.lock().unwrap().generation
    }

    pub fn pending_count(&self) -> usize {
        let state = self.state.0.lock().unwrap();
        state.queued + state.inflight.map_or(0, |m| m.event_len)
    }

    pub fn oldest_age(&self) -> f64 {
        let state = self.state.0.lock().unwrap();
        let now = Instant::now();
        let mut oldest: Option<Instant> = state.queue.iter().map(|w| w.created).min();
        if let Some(inf) = state.inflight {
            oldest = Some(oldest.map_or(inf.created, |o| o.min(inf.created)));
        }
        oldest.map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f64())
    }

    pub fn latency_snapshot(&self) -> LatencySnapshot {
        let now = Instant::now();
        let samples: Vec<(f64, f64)> = {
            let state = self.state.0.lock().unwrap();
            state
                .latencies
                .iter()
                .filter(|(ts, _, _)| now.saturating_duration_since(*ts) <= Duration::from_secs(5))
                .map(|(_, q, s)| (*q, *s))
                .collect()
        };
        if samples.is_empty() {
            return LatencySnapshot::default();
        }
        let mut q_vals: Vec<f64> = samples.iter().map(|(q, _)| *q).collect();
        let mut s_vals: Vec<f64> = samples.iter().map(|(_, s)| *s).collect();
        q_vals.sort_by(f64::total_cmp);
        s_vals.sort_by(f64::total_cmp);
        let idx = (95 * samples.len() + 99) / 100 - 1;
        LatencySnapshot {
            samples: samples.len(),
            queue_p95_ms: q_vals[idx] * 1000.0,
            send_p95_ms: s_vals[idx] * 1000.0,
        }
    }

    pub fn sent_events(&self) -> u64 {
        self.state.0.lock().unwrap().sent
    }

    pub fn coalesced_events(&self) -> u64 {
        self.state.0.lock().unwrap().coalesced
    }

    pub fn dropped_events(&self) -> u64 {
        self.state.0.lock().unwrap().dropped
    }
}

impl Drop for EventScheduler {
    fn drop(&mut self) {
        if self.writer.is_some() {
            self.close(Some(Duration::from_millis(500)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeTransport {
        events: Mutex<Vec<String>>,
    }

    impl FakeTransport {
        fn new() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
            }
        }
    }

    impl TransportBackend for FakeTransport {
        fn send_touch(&self, action: TouchAction, pointer_id: u64, x: f64, y: f64) -> Result<bool, String> {
            self.events
                .lock()
                .unwrap()
                .push(format!("touch:{}:{pointer_id}:{x:.2},{y:.2}", action.as_str()));
            Ok(true)
        }
        fn send_keycode(&self, keycode: i32, down: bool) -> Result<bool, String> {
            self.events.lock().unwrap().push(format!("key:{keycode}:{down}"));
            Ok(true)
        }
        fn release_all(&self) -> Result<bool, String> {
            self.events.lock().unwrap().push("release_all".into());
            Ok(true)
        }
        fn set_video_size(&self, width: u32, height: u32) -> Result<(), String> {
            self.events.lock().unwrap().push(format!("geom:{width}x{height}"));
            Ok(())
        }
        fn abort(&self) {}
    }

    #[test]
    fn test_move_coalescing_and_flush() {
        let t = Arc::new(FakeTransport::new());
        let mut sched = EventScheduler::new(Some(t.clone()), 64, None);
        assert!(sched.submit_touch(TouchAction::Down, 0, 0.2, 0.2));
        assert!(sched.submit_touch(TouchAction::Move, 0, 0.3, 0.3));
        assert!(sched.submit_touch(TouchAction::Move, 0, 0.4, 0.4));
        assert!(sched.flush(Some(Duration::from_secs(2))));
        assert!(sched.sent_events() >= 2);
        assert!(sched.close(Some(Duration::from_secs(1))));
        let log = t.events.lock().unwrap();
        assert!(log.iter().any(|s| s == "release_all"));
    }
}
