use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;

use rand::Rng;
use thiserror::Error;

use crate::profile::{
    normalize_key, side_generic, Binding, BindingKind, CompiledProfile, OppositeMode,
};
use crate::touch_jitter::SmoothJitter;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchAction {
    Down,
    Move,
    Up,
}

impl TouchAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Move => "move",
            Self::Up => "up",
        }
    }
}

#[derive(Debug, Error)]
#[error("{0}")]
pub struct MappingError(pub String);

#[derive(Debug, Clone)]
struct HoldState {
    id: u64,
    x: f64,
    y: f64,
    motion: Option<SmoothJitter>,
    last_emit: f64,
}

pub struct MappingEngine {
    pub profile: CompiledProfile,
    emit: Box<dyn FnMut(TouchAction, u64, f64, f64) -> bool + Send>,
    start_instant: Instant,
    pressed: HashSet<String>,
    physical_keys: HashMap<String, String>,
    press_order: HashMap<String, u64>,
    order: u64,
    sprint_started: Option<f64>,
    sprint_amount: f64,
    hold_ids: HashMap<String, u64>,
    hold_state: HashMap<String, HoldState>,
    pub active_ids: HashSet<u64>,
    pub touches: BTreeMap<u64, (f64, f64)>,
    next_id: u64,
    pub look_active: bool,
    pub look_x: f64,
    pub look_y: f64,
    look_pending: (f64, f64),
}

impl MappingEngine {
    pub const JOYSTICK_ID: u64 = 0;
    pub const LOOK_ID: u64 = 1;
    pub const MAX_LOOK_SEGMENTS: usize = 32;

    pub fn new<F>(profile: CompiledProfile, emit: F) -> Self
    where
        F: FnMut(TouchAction, u64, f64, f64) -> bool + Send + 'static,
    {
        let origin = profile.mouse.origin;
        Self {
            profile,
            emit: Box::new(emit),
            start_instant: Instant::now(),
            pressed: HashSet::new(),
            physical_keys: HashMap::new(),
            press_order: HashMap::new(),
            order: 0,
            sprint_started: None,
            sprint_amount: 0.0,
            hold_ids: HashMap::new(),
            hold_state: HashMap::new(),
            active_ids: HashSet::new(),
            touches: BTreeMap::new(),
            next_id: 2,
            look_active: false,
            look_x: origin[0],
            look_y: origin[1],
            look_pending: (0.0, 0.0),
        }
    }

    pub fn set_emit<F>(&mut self, emit: F)
    where
        F: FnMut(TouchAction, u64, f64, f64) -> bool + Send + 'static,
    {
        self.emit = Box::new(emit);
    }

    fn monotonic_secs(&self) -> f64 {
        self.start_instant.elapsed().as_secs_f64()
    }

    fn look_origin(&self) -> (f64, f64) {
        (self.profile.mouse.origin[0], self.profile.mouse.origin[1])
    }

    pub fn resolve_key(&self, name: &str) -> Option<String> {
        let name = normalize_key(name).ok()?;
        let is_bound_or_mod = |candidate: &str| -> bool {
            self.profile.bindings.contains_key(candidate)
                || self
                    .profile
                    .joystick_options
                    .radius_modifier
                    .as_ref()
                    .is_some_and(|m| m.key == candidate)
                || self
                    .profile
                    .joystick_options
                    .walk_modifier
                    .as_ref()
                    .is_some_and(|m| m.key == candidate)
        };
        if is_bound_or_mod(&name) {
            return Some(name);
        }
        let generic = side_generic(&name)?;
        if is_bound_or_mod(generic) {
            Some(generic.to_string())
        } else {
            None
        }
    }

    pub fn touch(
        &mut self,
        action: TouchAction,
        pointer_id: u64,
        x: f64,
        y: f64,
    ) -> Result<(), MappingError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(MappingError("touch coordinates must be finite".into()));
        }
        if action == TouchAction::Down && self.active_ids.contains(&pointer_id) {
            return Ok(());
        }
        if action != TouchAction::Down && !self.active_ids.contains(&pointer_id) {
            return Ok(());
        }
        let x = x.clamp(0.0, 1.0);
        let y = y.clamp(0.0, 1.0);
        if !(self.emit)(action, pointer_id, x, y) {
            return Err(MappingError("touch enqueue failed".into()));
        }
        if action == TouchAction::Up {
            self.active_ids.remove(&pointer_id);
            self.touches.remove(&pointer_id);
        } else {
            self.active_ids.insert(pointer_id);
            self.touches.insert(pointer_id, (x, y));
        }
        if pointer_id == Self::LOOK_ID {
            self.look_active = action != TouchAction::Up;
            self.look_x = x;
            self.look_y = y;
        }
        Ok(())
    }

    fn alloc_id(&mut self) -> Result<u64, MappingError> {
        for _ in 0..62 {
            let candidate = self.next_id;
            self.next_id = 2 + ((self.next_id - 1) % 62);
            if !self.active_ids.contains(&candidate) {
                return Ok(candidate);
            }
        }
        Err(MappingError("映射同时按下的按钮超过 62 个".into()))
    }

    pub fn key(&mut self, name: &str, down: bool) -> Result<(), MappingError> {
        self.key_at(name, down, None)
    }

    pub fn key_at(&mut self, name: &str, down: bool, now: Option<f64>) -> Result<(), MappingError> {
        let Ok(physical) = normalize_key(name) else {
            return Ok(());
        };
        let Some(resolved) = self.resolve_key(&physical) else {
            return Ok(());
        };
        if down {
            if self.physical_keys.contains_key(&physical) {
                return Ok(());
            }
            self.physical_keys.insert(physical, resolved.clone());
            if self.pressed.contains(&resolved) {
                return Ok(());
            }
            self.pressed.insert(resolved.clone());
            self.order += 1;
            self.press_order.insert(resolved.clone(), self.order);
        } else {
            if !self.physical_keys.contains_key(&physical) {
                return Ok(());
            }
            self.physical_keys.remove(&physical);
            if self.physical_keys.values().any(|v| v == &resolved) {
                return Ok(());
            }
            self.pressed.remove(&resolved);
            self.press_order.remove(&resolved);
        }

        let is_modifier = self
            .profile
            .joystick_options
            .radius_modifier
            .as_ref()
            .is_some_and(|m| m.key == resolved)
            || self
                .profile
                .joystick_options
                .walk_modifier
                .as_ref()
                .is_some_and(|m| m.key == resolved);
        if is_modifier {
            self.update_joystick(now, false)?;
            return Ok(());
        }

        let Some(binding) = self.profile.bindings.get(&resolved).cloned() else {
            return Ok(());
        };
        match binding.kind {
            BindingKind::Tap => {
                if down {
                    let pointer_id = self.alloc_id()?;
                    let (tx, ty) = Self::jittered(&binding);
                    self.touch(TouchAction::Down, pointer_id, tx, ty)?;
                    self.touch(TouchAction::Up, pointer_id, tx, ty)?;
                }
            }
            BindingKind::Hold => {
                if down {
                    let pointer_id = self.alloc_id()?;
                    self.touch(TouchAction::Down, pointer_id, binding.x, binding.y)?;
                    self.hold_ids.insert(resolved.clone(), pointer_id);
                    let current = now.unwrap_or_else(|| self.monotonic_secs());
                    let motion = if binding.jitter > 0.0 {
                        Some(
                            SmoothJitter::new(
                                binding.x,
                                binding.y,
                                binding.jitter,
                                binding.jitter_hz,
                                current,
                            )
                            .map_err(|e| MappingError(e.to_string()))?,
                        )
                    } else {
                        None
                    };
                    self.hold_state.insert(
                        resolved,
                        HoldState {
                            id: pointer_id,
                            x: binding.x,
                            y: binding.y,
                            motion,
                            last_emit: current,
                        },
                    );
                } else {
                    let pointer_id = self.hold_ids.remove(&resolved);
                    self.hold_state.remove(&resolved);
                    if let Some(pid) = pointer_id {
                        let (ux, uy) = self
                            .touches
                            .get(&pid)
                            .copied()
                            .unwrap_or((binding.x, binding.y));
                        self.touch(TouchAction::Up, pid, ux, uy)?;
                    }
                }
            }
            BindingKind::Joystick => {
                if let Some(ref sprint) = self.profile.joystick_options.auto_sprint {
                    if resolved == sprint.key {
                        let current = now.unwrap_or_else(|| self.monotonic_secs());
                        self.sprint_started = if down { Some(current) } else { None };
                        self.sprint_amount = 0.0;
                    }
                }
                self.update_joystick(now, false)?;
            }
        }
        Ok(())
    }

    fn jittered(binding: &Binding) -> (f64, f64) {
        let amount = binding.jitter;
        if amount <= 0.0 {
            return (binding.x, binding.y);
        }
        let mut rng = rand::rng();
        (
            binding.x + rng.random_range(-amount..=amount),
            binding.y + rng.random_range(-amount..=amount),
        )
    }

    fn update_joystick(&mut self, now: Option<f64>, only_changed: bool) -> Result<(), MappingError> {
        if self.profile.joystick_keys.is_empty() {
            return Ok(());
        }
        let first_key = &self.profile.joystick_keys[0];
        let center = &self.profile.bindings[first_key];
        let (cx, cy) = (center.x, center.y);

        let active: Vec<&String> = self
            .profile
            .joystick_keys
            .iter()
            .filter(|k| self.pressed.contains(*k))
            .collect();
        if active.is_empty() {
            self.sprint_started = None;
            self.sprint_amount = 0.0;
            let (ux, uy) = self
                .touches
                .get(&Self::JOYSTICK_ID)
                .copied()
                .unwrap_or((cx, cy));
            self.touch(TouchAction::Up, Self::JOYSTICK_ID, ux, uy)?;
            return Ok(());
        }

        let max_dx = self
            .profile
            .joystick_keys
            .iter()
            .map(|k| {
                let b = &self.profile.bindings[k];
                (b.to_x.unwrap_or(cx) - cx).abs()
            })
            .fold(0.0_f64, f64::max);
        let max_dy = self
            .profile
            .joystick_keys
            .iter()
            .map(|k| {
                let b = &self.profile.bindings[k];
                (b.to_y.unwrap_or(cy) - cy).abs()
            })
            .fold(0.0_f64, f64::max);
        let rx = if max_dx > 0.0 { max_dx } else { max_dy };
        let ry = if max_dy > 0.0 { max_dy } else { rx };

        let vectors: Vec<(&String, f64, f64)> = active
            .iter()
            .map(|k| {
                let b = &self.profile.bindings[*k];
                (
                    *k,
                    (b.to_x.unwrap_or(cx) - cx) / rx,
                    (b.to_y.unwrap_or(cy) - cy) / ry,
                )
            })
            .collect();

        let (vx, vy) = match self.profile.joystick_options.opposite {
            OppositeMode::Last => {
                let pick_axis = |use_x: bool| -> f64 {
                    vectors
                        .iter()
                        .filter(|&&(_, vx_i, vy_i)| (if use_x { vx_i } else { vy_i }).abs() > 1e-12)
                        .max_by_key(|&&(k, _, _)| self.press_order.get(k).copied().unwrap_or(0))
                        .map(|&(_, vx_i, vy_i)| if use_x { vx_i } else { vy_i })
                        .unwrap_or(0.0)
                };
                (pick_axis(true), pick_axis(false))
            }
            OppositeMode::Cancel => (
                vectors.iter().map(|v| v.1).sum(),
                vectors.iter().map(|v| v.2).sum(),
            ),
        };
        let length = vx.hypot(vy).max(1.0);

        let walking = self
            .profile
            .joystick_options
            .walk_modifier
            .as_ref()
            .is_some_and(|w| self.pressed.contains(&w.key));
        let scale = if let Some(ref w) = self.profile.joystick_options.walk_modifier {
            if walking {
                w.scale
            } else if let Some(ref m) = self.profile.joystick_options.radius_modifier {
                if self.pressed.contains(&m.key) {
                    m.scale
                } else {
                    1.0
                }
            } else {
                1.0
            }
        } else if let Some(ref m) = self.profile.joystick_options.radius_modifier {
            if self.pressed.contains(&m.key) {
                m.scale
            } else {
                1.0
            }
        } else {
            1.0
        };

        if let Some(ref sprint) = self.profile.joystick_options.auto_sprint {
            let eligible =
                self.pressed.contains(&sprint.key) && vy < -1e-12 && !walking && scale >= 1.0;
            if !eligible {
                self.sprint_started = None;
                self.sprint_amount = 0.0;
            } else {
                let current = now.unwrap_or_else(|| self.monotonic_secs());
                let started = *self.sprint_started.get_or_insert(current);
                let progress = ((current - started - sprint.delay) / sprint.ramp).clamp(0.0, 1.0);
                let mut boost = sprint.extra_y;
                if sprint.forward_full {
                    boost += (ry * scale * (1.0 - vy.abs() / length)).max(0.0);
                }
                self.sprint_amount = boost * progress * progress * (3.0 - 2.0 * progress);
            }
        }

        let target = (
            (cx + rx * vx / length * scale).clamp(0.0, 1.0),
            (cy + ry * vy / length * scale - self.sprint_amount).clamp(0.0, 1.0),
        );
        if !self.active_ids.contains(&Self::JOYSTICK_ID) {
            self.touch(TouchAction::Down, Self::JOYSTICK_ID, cx, cy)?;
        }
        if !only_changed || self.touches.get(&Self::JOYSTICK_ID).copied() != Some(target) {
            self.touch(TouchAction::Move, Self::JOYSTICK_ID, target.0, target.1)?;
        }
        Ok(())
    }

    pub fn reset_look(&mut self) -> Result<(), MappingError> {
        let (ux, uy) = self
            .touches
            .get(&Self::LOOK_ID)
            .copied()
            .unwrap_or((self.look_x, self.look_y));
        self.touch(TouchAction::Up, Self::LOOK_ID, ux, uy)?;
        self.look_active = false;
        let (ox, oy) = self.look_origin();
        self.look_x = ox;
        self.look_y = oy;
        self.look_pending = (0.0, 0.0);
        Ok(())
    }

    pub fn mouse(&mut self, dx: f64, dy: f64) -> Result<(), MappingError> {
        if !dx.is_finite() || !dy.is_finite() {
            return Err(MappingError("mouse delta must be finite".into()));
        }
        if !self.profile.mouse.look {
            return Ok(());
        }
        let sx = self.profile.mouse.sensitivity_x;
        let sy = self.profile.mouse.sensitivity_y;
        let vx = dx * sx * if self.profile.mouse.invert_x { -1.0 } else { 1.0 };
        let vy = dy * sy * if self.profile.mouse.invert_y { -1.0 } else { 1.0 };
        self.look_pending.0 += vx;
        self.look_pending.1 += vy;
        self.drain_look()
    }

    fn drain_look(&mut self) -> Result<(), MappingError> {
        let (mut vx, mut vy) = self.look_pending;
        let [l, t, r, b] = self.profile.mouse.bounds;
        let m = self.profile.mouse.edge_margin;
        let (left, top, right, bottom) = (l + m, t + m, r - m, b - m);
        let (ox, oy) = self.look_origin();
        for _ in 0..Self::MAX_LOOK_SEGMENTS {
            if vx.abs().max(vy.abs()) < 1e-14 {
                vx = 0.0;
                vy = 0.0;
                break;
            }
            if !self.look_active {
                self.touch(TouchAction::Down, Self::LOOK_ID, ox, oy)?;
            }
            let (x, y) = (self.look_x, self.look_y);
            let mut fraction = 1.0_f64;
            if vx > 0.0 {
                fraction = fraction.min((right - x) / vx);
            } else if vx < 0.0 {
                fraction = fraction.min((left - x) / vx);
            }
            if vy > 0.0 {
                fraction = fraction.min((bottom - y) / vy);
            } else if vy < 0.0 {
                fraction = fraction.min((top - y) / vy);
            }
            fraction = fraction.clamp(0.0, 1.0);
            self.touch(
                TouchAction::Move,
                Self::LOOK_ID,
                x + vx * fraction,
                y + vy * fraction,
            )?;
            vx *= 1.0 - fraction;
            vy *= 1.0 - fraction;
            if fraction < 1.0 {
                self.touch(TouchAction::Up, Self::LOOK_ID, self.look_x, self.look_y)?;
            } else {
                break;
            }
        }
        self.look_pending = (vx, vy);
        Ok(())
    }

    pub fn tick(&mut self, now: Option<f64>) -> Result<(), MappingError> {
        let current = now.unwrap_or_else(|| self.monotonic_secs());
        if !current.is_finite() {
            return Err(MappingError("tick time must be finite".into()));
        }
        if self.look_pending != (0.0, 0.0) {
            self.drain_look()?;
        }
        if self
            .profile
            .joystick_keys
            .iter()
            .any(|k| self.pressed.contains(k))
            || self.active_ids.contains(&Self::JOYSTICK_ID)
        {
            self.update_joystick(Some(current), true)?;
        }
        let keys: Vec<String> = self.hold_state.keys().cloned().collect();
        for key in keys {
            let Some(state) = self.hold_state.get_mut(&key) else {
                continue;
            };
            let Some(ref mut motion) = state.motion else {
                continue;
            };
            let (dx, dy) = motion
                .sample(current)
                .map_err(|e| MappingError(e.to_string()))?;
            if current - state.last_emit < 1.0 / 60.0 - 1e-9 {
                continue;
            }
            let pos = (state.x + dx, state.y + dy);
            let pid = state.id;
            if let Some(&(px, py)) = self.touches.get(&pid) {
                if (pos.0 - px).abs().max((pos.1 - py).abs()) < 1e-12 {
                    continue;
                }
                state.last_emit = current;
                self.touch(TouchAction::Move, pid, pos.0, pos.1)?;
            }
        }
        Ok(())
    }

    pub fn release_all(&mut self) -> Result<(), MappingError> {
        let mut first_err: Option<MappingError> = None;
        let items: Vec<(u64, (f64, f64))> =
            self.touches.iter().map(|(&id, &pos)| (id, pos)).collect();
        for (pid, (x, y)) in items {
            if let Err(err) = self.touch(TouchAction::Up, pid, x, y) {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }
        self.pressed.clear();
        self.physical_keys.clear();
        self.press_order.clear();
        self.sprint_started = None;
        self.sprint_amount = 0.0;
        self.hold_ids.clear();
        self.hold_state.clear();
        self.look_active = self.active_ids.contains(&Self::LOOK_ID);
        if !self.look_active {
            let (ox, oy) = self.look_origin();
            self.look_x = ox;
            self.look_y = oy;
        }
        self.look_pending = (0.0, 0.0);
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::compile_profile_value;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    fn sample_profile() -> CompiledProfile {
        compile_profile_value(&json!({
            "schema": "pc-controller.profile",
            "version": 1,
            "mouse": {"origin": [0.5, 0.5], "bounds": [0.2, 0.2, 0.8, 0.8], "sensitivity": 0.001},
            "joystick": {
                "center": [0.2, 0.7],
                "radius": [0.06, 0.1],
                "keys": {"up": "W", "left": "A", "down": "S", "right": "D"},
                "opposite": "last"
            },
            "joystick_options": {
                "auto_sprint": {"key": "W", "delay": 0.5, "extra_y": 0.05, "ramp": 0.1, "forward_full": true}
            },
            "bindings": {
                "SPACE": {"kind": "tap", "x": 0.8, "y": 0.8},
                "MOUSE_LEFT": {"kind": "hold", "x": 0.85, "y": 0.75, "jitter": 0.01, "jitter_hz": 10},
                "SHIFT": {"kind": "hold", "x": 0.7, "y": 0.6}
            }
        }))
        .unwrap()
    }

    #[test]
    fn test_joystick_opposite_last_and_look_segments() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let log_c = Arc::clone(&log);
        let mut engine = MappingEngine::new(sample_profile(), move |action, id, x, y| {
            log_c.lock().unwrap().push((action, id, x, y));
            true
        });

        // Side-specific key matches generic SHIFT binding
        assert_eq!(engine.resolve_key("LSHIFT").as_deref(), Some("SHIFT"));

        // Press A then D under opposite=last -> should move right
        engine.key_at("A", true, Some(0.0)).unwrap();
        engine.key_at("D", true, Some(0.01)).unwrap();
        let last = *log.lock().unwrap().last().unwrap();
        assert_eq!(last.0, TouchAction::Move);
        assert_eq!(last.1, 0);
        assert!((last.2 - 0.26).abs() < 1e-12);

        // Mouse look crosses right bound (0.8) from 0.5: dx=400 * 0.001 = 0.4 -> segments
        engine.mouse(400.0, 0.0).unwrap();
        let events = log.lock().unwrap();
        assert!(events.iter().any(|e| e.0 == TouchAction::Up && e.1 == 1 && (e.2 - 0.8).abs() < 1e-12));
        drop(events);

        engine.release_all().unwrap();
        assert!(engine.active_ids.is_empty());
    }
}
