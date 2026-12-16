use std::{sync::{Arc, Mutex}, time::Duration};
use anyhow::Result;
use pccv1::{
    coordinate::CoordinateMapper,
    editor_model::{move_binding, new_binding},
    event::{Action, Event},
    input::{CursorCaptureMode, InputContext, InputState},
    profile::{Profile, RadialSettings},
    scheduler::Scheduler,
    storage::save_profile,
    transport::{Abort, Transport, WireState},
};
use serde_json::json;

#[derive(Default)]
struct Wire { state: WireState, packets: Vec<(Action, u64, [i32; 2])> }
struct Phone(Arc<Mutex<Wire>>);
impl Transport for Phone {
    fn send_batch(&mut self, events: &[Event]) -> Result<()> {
        let mut wire = self.0.lock().unwrap();
        let (bytes, state) = wire.state.encode(events)?;
        for packet in bytes.chunks(32) {
            assert_eq!(packet[0], 2);
            wire.packets.push(([Action::Down, Action::Up, Action::Move][packet[1] as usize], u64::from_be_bytes(packet[2..10].try_into().unwrap()), [i32::from_be_bytes(packet[10..14].try_into().unwrap()), i32::from_be_bytes(packet[14..18].try_into().unwrap())]));
        }
        wire.state = state;
        Ok(())
    }
    fn release_all(&mut self) -> Result<()> { let releases = self.0.lock().unwrap().state.releases(); self.send_batch(&releases) }
    fn geometry(&mut self, device: [u32; 2], video: [u32; 2]) -> Result<()> { self.0.lock().unwrap().state.set_geometry(device, video) }
    fn abort_handle(&self) -> Abort { Arc::new(|| {}) }
}
const VIEW: InputContext = InputContext { foreground: true, client: Some([12, 30, 1000, 500]) };
const KEY: u32 = b'5' as u32;
const TIMEOUT: Duration = Duration::from_secs(2);
fn near_jittered_point(actual: [i32; 2], expected: [i32; 2]) -> bool {
    (actual[0] - expected[0]).abs() <= 5 && (actual[1] - expected[1]).abs() <= 3
}
struct Capture { input: InputState, wire: Arc<Mutex<Wire>> }
impl Capture {
    fn new() -> Self {
        let profile = Profile::compile(json!({"bindings": {
            "5": {"kind":"hold_radial", "x":0.25, "y":0.8, "tap_ms":12},
            "MOUSE_4": {"kind":"hold_radial", "x":0.1, "y":0.95, "radial":{"delay_ms":500}},
            "MOUSE_LEFT": {"kind":"hold", "x":0.95, "y":0.95},
            "W": {"kind":"joystick", "x":0.14, "y":0.8, "to_x":0.14, "to_y":0.65}
        }})).unwrap();
        let wire = Arc::new(Mutex::new(Wire::default()));
        let scheduler = Scheduler::new(256, 250, Arc::new(|_| {})).unwrap();
        let mut phone = Phone(wire.clone());
        phone.geometry([2000, 1000], [1000, 500]).unwrap();
        scheduler.bind(Some(Box::new(phone))).unwrap();
        let mut input = InputState::new(profile, scheduler, Arc::new(|_| {}));
        input.connected = true;
        input.geometry = Some(CoordinateMapper::new([2000, 1000], [1000, 500]).unwrap());
        input.start().unwrap();
        input.gate(VIEW).unwrap();
        Self { input, wire }
    }
    fn key(&mut self, vk: u32, down: bool, now: f64) { assert!(self.input.keyboard(vk, down, VIEW, now).unwrap().swallow); }
    fn button(&mut self, button: &str, down: bool, now: f64) { assert!(self.input.mouse_button(button, down, [500, 250], VIEW, now).unwrap()); }
    fn packets(&self) -> Vec<(Action, u64, [i32; 2])> { assert!(self.input.scheduler.flush(TIMEOUT)); std::mem::take(&mut self.wire.lock().unwrap().packets) }
    fn assert_released(&self) { assert!(self.input.scheduler.flush(TIMEOUT)); assert!(self.wire.lock().unwrap().state.active.is_empty()); assert!(self.input.mapping.touches.is_empty()); assert!(!self.input.mapping.has_radial()); assert!(!self.input.finger); }
}
impl Drop for Capture { fn drop(&mut self) { let _ = self.input.stop(); self.input.scheduler.close(TIMEOUT); } }

#[test]
fn short_press_uses_one_immediate_touch_without_pointer_mode() {
    let mut h = Capture::new();
    h.key(KEY, true, 0.);
    let initial = h.packets();
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0].0, Action::Down);
    assert_eq!(initial[0].1, 2);
    assert!(near_jittered_point(initial[0].2, [500, 799]));
    h.key(KEY, true, 0.05);
    h.input.tick(VIEW, 0.1).unwrap();
    h.input.raw_mouse(300, -100, VIEW, 0.2).unwrap();
    assert!(!h.input.finger);
    let updates = h.packets();
    assert!(updates.iter().all(|(action, id, _)| *action == Action::Move && *id == 2));
    let last_position = updates.last().map_or(initial[0].2, |event| event.2);
    h.key(KEY, false, 0.299);
    h.input.tick(VIEW, 2.).unwrap();
    let released = h.packets();
    assert_eq!(released.len(), 1);
    assert_eq!(released[0].0, Action::Up);
    assert_eq!(released[0].1, 2);
    assert_eq!(released[0].2, last_position);
    h.assert_released();
}

#[test]
fn hold_enters_radial_selection_and_release_restores_look() {
    let mut h = Capture::new();
    h.input.raw_ready = true;
    h.input.raw_mouse(50, 10, VIEW, 0.).unwrap();
    h.packets();
    h.key(KEY, true, 1.);
    let start = h.packets();
    assert_eq!(start.len(), 2);
    assert!(matches!(start[0], (Action::Up, 1, _)));
    assert_eq!(start[1].0, Action::Down);
    assert_eq!(start[1].1, 2);
    assert!(near_jittered_point(start[1].2, [500, 799]));
    h.input.tick(VIEW, 1.299).unwrap();
    assert!(!h.input.finger);
    h.input.tick(VIEW, 1.3).unwrap();
    assert!(h.input.finger);
    assert_eq!(h.input.mode, "FINGER");
    assert_eq!(h.input.cursor_capture_mode(), CursorCaptureMode::HideAndClip);
    h.key(KEY, true, 1.31);
    h.input.raw_mouse(80, 0, VIEW, 1.32).unwrap();
    h.input.mouse_move([300, 400], VIEW, 1.33).unwrap();
    let updates = h.packets();
    assert!(updates.iter().all(|(action, id, _)| *action == Action::Move && *id == 2));
    let mut radial_release_position = updates.last().map_or(start[1].2, |event| event.2);
    assert!(h.input.mapping.radial_selecting());
    assert!(h.input.mouse_button("MOUSE_LEFT", true, [300, 400], VIEW, 1.35).unwrap());
    assert!(h.packets().is_empty());
    assert!(h.input.mouse_button("MOUSE_LEFT", false, [300, 400], VIEW, 1.36).unwrap());
    assert!(h.packets().is_empty());
    h.input.tick(VIEW, 5.).unwrap();
    let updates = h.packets();
    assert!(updates.iter().all(|(action, id, _)| *action == Action::Move && *id == 2));
    if let Some(event) = updates.last() {
        radial_release_position = event.2;
    }
    h.key(KEY, false, 5.01);
    let released = h.packets();
    assert_eq!(released.len(), 1);
    assert_eq!(released[0].0, Action::Up);
    assert_eq!(released[0].1, 2);
    assert_eq!(released[0].2, radial_release_position);
    h.assert_released();
    assert_eq!(h.input.mode, "CAPTURING");
    assert_eq!(h.input.cursor_capture_mode(), CursorCaptureMode::HideAndClip);
    h.input.raw_mouse(-15, 5, VIEW, 5.02).unwrap();
    assert!(matches!(h.packets().as_slice(), [(Action::Down, 1, _), (Action::Move, 1, _)]));
}

#[test]
fn mouse_button_trigger_has_priority_over_bound_left_click() {
    let mut h = Capture::new();
    h.input.mapping.profile = h.input.mapping.profile.with_value(|v| v["bindings"]["MOUSE_LEFT"] = json!({"kind":"hold_radial","x":0.3,"y":0.4})).unwrap();
    h.button("MOUSE_LEFT", true, 0.);
    h.input.tick(VIEW, 0.3).unwrap();
    assert!(h.input.finger);
    h.input.mouse_button("MOUSE_LEFT", false, [300, 400], VIEW, 0.31).unwrap();
    h.assert_released();
}

#[test]
fn movement_stays_held_and_focus_loss_releases_everything() {
    let mut h = Capture::new();
    h.key(b'W' as u32, true, 0.);
    h.key(KEY, true, 0.1);
    h.input.tick(VIEW, 0.4).unwrap();
    assert!(h.input.finger);
    assert_eq!(h.input.mapping.touches.len(), 2);
    h.input.tick(InputContext { foreground: false, ..VIEW }, 0.5).unwrap();
    h.assert_released();
    assert_eq!(h.input.cursor_capture_mode(), CursorCaptureMode::None);
}

#[test]
fn editor_round_trip_preserves_coordinates_and_delay() {
    let original = Profile::compile(json!({"bindings":{"H":{"x":0.6,"y":0.7}}})).unwrap();
    let edited = new_binding(&original, "5", "hold_radial", None).unwrap();
    assert_eq!(edited.bindings["5"].radial, Some(RadialSettings::default()));
    let edited = move_binding(&edited, "5", 0.33, 0.91).unwrap().with_value(|v| v["bindings"]["5"]["radial"]["delay_ms"] = 450.into()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("方案.json");
    save_profile(&path, &edited, None).unwrap();
    let loaded = Profile::load(&path).unwrap();
    assert_eq!(loaded.value, edited.value);
    assert_eq!(loaded.bindings["5"].position(), [0.33, 0.91]);
    assert_eq!(loaded.bindings["5"].radial.unwrap().delay_ms, 450.);
}
