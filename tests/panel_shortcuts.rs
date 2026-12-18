use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::Result;
use pccv1::{
    coordinate::CoordinateMapper,
    event::{Action, Event},
    input::{CursorCaptureMode, InputContext, InputState},
    panel::{Detection, PanelKind},
    profile::Profile,
    scheduler::Scheduler,
    transport::{Abort, Transport, WireState},
};
use serde_json::{Value, json};

const VIEW: InputContext = InputContext {
    foreground: true,
    client: Some([12, 30, 1000, 500]),
};
const MAP: u32 = b'M' as u32;
const BACKPACK: u32 = 0x09;
const ESCAPE: u32 = 0x1b;
const CLOSE: [f64; 2] = [0.95, 0.057];
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Wire {
    state: WireState,
    events: Vec<Event>,
}

struct Phone(Arc<Mutex<Wire>>);

impl Transport for Phone {
    fn send_batch(&mut self, events: &[Event]) -> Result<()> {
        let mut wire = self.0.lock().unwrap();
        let (_, state) = wire.state.encode(events)?;
        wire.state = state;
        wire.events.extend_from_slice(events);
        Ok(())
    }

    fn release_all(&mut self) -> Result<()> {
        let releases = self.0.lock().unwrap().state.releases();
        self.send_batch(&releases)
    }

    fn geometry(&mut self, device: [u32; 2], video: [u32; 2]) -> Result<()> {
        self.0.lock().unwrap().state.set_geometry(device, video)
    }

    fn abort_handle(&self) -> Abort {
        Arc::new(|| {})
    }
}

fn default_value() -> Value {
    serde_json::from_str(include_str!("../profiles/default.json")).unwrap()
}

fn detection(kind: PanelKind, close: [f64; 2]) -> Detection {
    Detection {
        close: Some(close),
        backpack: kind == PanelKind::Backpack,
    }
}

fn shortcut(kind: PanelKind) -> u32 {
    match kind {
        PanelKind::Map => MAP,
        PanelKind::Backpack => BACKPACK,
    }
}

fn downs(events: &[Event]) -> Vec<[f64; 2]> {
    events
        .iter()
        .filter_map(|event| match *event {
            Event::Touch {
                action: Action::Down,
                x,
                y,
                ..
            } => Some([x, y]),
            _ => None,
        })
        .collect()
}

fn near(actual: [f64; 2], expected: [f64; 2]) -> bool {
    (actual[0] - expected[0]).abs() <= 0.003 && (actual[1] - expected[1]).abs() <= 0.003
}

fn assert_one_press_at(events: &[Event], expected: [f64; 2]) {
    let presses = downs(events);
    assert_eq!(presses.len(), 1, "{events:?}");
    assert!(near(presses[0], expected), "{presses:?} != {expected:?}");
}

struct Capture {
    input: InputState,
    wire: Arc<Mutex<Wire>>,
}

impl Capture {
    fn new() -> Self {
        Self::with_value(default_value())
    }

    fn with_value(value: Value) -> Self {
        let profile = Profile::compile(value).unwrap();
        let wire = Arc::new(Mutex::new(Wire::default()));
        let mut phone = Phone(wire.clone());
        phone.geometry([2000, 1000], [1000, 500]).unwrap();
        let scheduler = Scheduler::new(256, 0, Arc::new(|_| {})).unwrap();
        scheduler.bind(Some(Box::new(phone))).unwrap();
        let mut input = InputState::new(profile, scheduler, Arc::new(|_| {}));
        input.connected = true;
        input.geometry = Some(CoordinateMapper::new([2000, 1000], [1000, 500]).unwrap());
        input.start().unwrap();
        assert!(input.gate(VIEW).unwrap());
        Self { input, wire }
    }

    fn key(&mut self, vk: u32, down: bool, now: f64) {
        let routing = self.input.keyboard(vk, down, VIEW, now).unwrap();
        assert!(routing.swallow, "vk={vk:#x}, down={down}");
        assert!(!routing.panic);
    }

    fn press(&mut self, vk: u32, now: f64) {
        self.key(vk, true, now);
        self.key(vk, false, now + 0.01);
    }

    fn observe(&mut self, sample: Detection, now: f64) {
        let epoch = self
            .input
            .panel_sample(VIEW)
            .expect("panel sampler enabled");
        self.input.observe_panel(sample, VIEW, epoch, now).unwrap();
    }

    fn open(&mut self, kind: PanelKind) {
        self.press(shortcut(kind), 1.0);
        assert!(
            self.input.finger,
            "opening {kind:?} must immediately free the cursor"
        );
        assert_eq!(self.input.panel.active, None);
        self.observe(detection(kind, CLOSE), 1.1);
        assert_eq!(self.input.panel.active, Some(kind));
        assert!(self.input.finger);
    }

    fn events(&self) -> Vec<Event> {
        assert!(self.input.scheduler.flush(TIMEOUT));
        std::mem::take(&mut self.wire.lock().unwrap().events)
    }

    fn assert_released(&self) {
        assert!(self.input.scheduler.flush(TIMEOUT));
        assert!(self.wire.lock().unwrap().state.active.is_empty());
        assert!(self.input.mapping.touches.is_empty());
    }

    fn confirm_closed(&mut self, now: f64) {
        self.observe(Detection::default(), now);
        assert!(
            self.input.finger,
            "one missing frame must not restore FPS controls"
        );
        self.observe(Detection::default(), now + 0.04);
        assert_eq!(self.input.panel.active, None);
        assert!(!self.input.finger);
        assert_eq!(
            self.input.cursor_capture_mode(),
            CursorCaptureMode::HideAndClip
        );
        self.assert_released();
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.input.stop();
        self.input.scheduler.close(TIMEOUT);
    }
}

#[test]
fn default_profile_enables_backpack_and_map_shortcuts() {
    let h = Capture::new();
    assert!(h.input.mapping.profile.panels.enabled);
    assert_eq!(h.input.mapping.profile.panels.map_key, "M");
    assert_eq!(h.input.mapping.profile.panels.backpack_key, "TAB");
    assert!(h.input.panel_sample(VIEW).is_some());
}

#[test]
fn shortcuts_enter_finger_immediately_and_wait_for_visual_confirmation() {
    for kind in [PanelKind::Map, PanelKind::Backpack] {
        let mut h = Capture::new();
        let key = shortcut(kind);
        let point =
            h.input.mapping.profile.bindings[if key == MAP { "M" } else { "TAB" }].position();
        h.press(key, 1.0);
        assert!(h.input.finger);
        assert_eq!(h.input.mode, "FINGER");
        assert_eq!(h.input.cursor_capture_mode(), CursorCaptureMode::None);
        assert_eq!(h.input.panel.active, None);
        assert_one_press_at(&h.events(), point);
        h.observe(detection(kind, CLOSE), 1.1);
        assert_eq!(h.input.panel.active, Some(kind));
        assert!(h.input.finger);
        assert!(downs(&h.events()).is_empty());
    }
}

#[test]
fn corresponding_shortcut_and_escape_click_the_recognized_close_button() {
    for kind in [PanelKind::Map, PanelKind::Backpack] {
        for close_key in [shortcut(kind), ESCAPE] {
            let mut h = Capture::new();
            h.open(kind);
            h.events();
            h.press(close_key, 1.2);
            assert_one_press_at(&h.events(), CLOSE);
            assert_eq!(h.input.panel.active, Some(kind));
            assert!(h.input.finger, "close intent is not visual confirmation");
            h.confirm_closed(1.3);
        }
    }
}

#[test]
fn holding_a_shortcut_does_not_repeat_open_or_close() {
    for kind in [PanelKind::Map, PanelKind::Backpack] {
        let mut h = Capture::new();
        let key = shortcut(kind);
        h.key(key, true, 1.0);
        assert_eq!(downs(&h.events()).len(), 1);
        h.key(key, true, 1.02);
        h.observe(detection(kind, CLOSE), 1.1);
        h.key(key, true, 1.15);
        assert!(downs(&h.events()).is_empty());
        assert_eq!(h.input.panel.close_started(), None);
        h.key(key, false, 1.16);
        h.key(key, true, 1.2);
        assert_one_press_at(&h.events(), CLOSE);
        h.observe(detection(kind, CLOSE), 1.9);
        h.key(key, true, 1.91);
        assert!(downs(&h.events()).is_empty());
        h.key(key, false, 1.92);
        h.confirm_closed(2.0);
    }
}

#[test]
fn closing_during_the_open_animation_waits_for_a_recognized_target() {
    for kind in [PanelKind::Map, PanelKind::Backpack] {
        for close_key in [shortcut(kind), ESCAPE] {
            let mut h = Capture::new();
            h.press(shortcut(kind), 1.0);
            h.events();
            h.press(close_key, 1.03);
            assert!(downs(&h.events()).is_empty());
            assert!(h.input.finger);
            assert_eq!(h.input.panel.active, None);
            h.observe(detection(kind, CLOSE), 1.1);
            assert_one_press_at(&h.events(), CLOSE);
            h.observe(detection(kind, CLOSE), 1.14);
            assert!(downs(&h.events()).is_empty());
            h.confirm_closed(1.2);
        }
    }
}

#[test]
fn the_other_panel_shortcut_does_not_close_the_current_or_opening_panel() {
    for kind in [PanelKind::Map, PanelKind::Backpack] {
        for confirmed in [false, true] {
            let mut h = Capture::new();
            h.press(shortcut(kind), 1.0);
            if confirmed {
                h.observe(detection(kind, CLOSE), 1.1);
            }
            h.events();
            let other = if kind == PanelKind::Map {
                BACKPACK
            } else {
                MAP
            };
            h.input.keyboard(other, true, VIEW, 1.15).unwrap();
            h.input.keyboard(other, false, VIEW, 1.16).unwrap();
            if !confirmed {
                h.observe(detection(kind, CLOSE), 1.2);
            }
            assert!(downs(&h.events()).iter().all(|point| !near(*point, CLOSE)));
            assert_eq!(h.input.panel.close_started(), None);
            assert_eq!(h.input.panel.active, Some(kind));
            assert!(h.input.finger);
        }
    }
}

#[test]
fn stale_close_coordinates_wait_for_a_fresh_sample() {
    let mut h = Capture::new();
    h.open(PanelKind::Map);
    h.events();
    h.press(ESCAPE, 2.0);
    assert!(downs(&h.events()).is_empty());
    assert!(h.input.finger);
    let fresh_close = [0.92, 0.08];
    h.observe(detection(PanelKind::Map, fresh_close), 2.1);
    assert_one_press_at(&h.events(), fresh_close);
    h.confirm_closed(2.2);
}

#[test]
fn mouse_or_game_dismissal_restores_fps_after_three_missing_frames() {
    for kind in [PanelKind::Map, PanelKind::Backpack] {
        let mut h = Capture::new();
        h.open(kind);
        h.events();
        h.observe(Detection::default(), 1.2);
        h.observe(Detection::default(), 1.24);
        assert!(h.input.finger);
        assert_eq!(h.input.panel.active, Some(kind));
        h.observe(Detection::default(), 1.28);
        assert!(!h.input.finger);
        assert_eq!(h.input.panel.active, None);
        assert!(downs(&h.events()).is_empty());
        h.assert_released();
    }
}

#[test]
fn visual_backpack_detection_requires_two_frames_and_a_map_requires_intent() {
    let mut h = Capture::new();
    h.observe(detection(PanelKind::Map, CLOSE), 1.0);
    h.observe(detection(PanelKind::Map, CLOSE), 1.04);
    assert_eq!(h.input.panel.active, None);
    assert!(!h.input.finger);
    h.observe(detection(PanelKind::Backpack, CLOSE), 1.1);
    assert!(!h.input.finger);
    h.observe(detection(PanelKind::Backpack, CLOSE), 1.14);
    assert_eq!(h.input.panel.active, Some(PanelKind::Backpack));
    assert!(h.input.finger);
    assert!(downs(&h.events()).is_empty());
}

#[test]
fn opening_confirmation_and_other_mapped_keys_preserve_an_item_drag() {
    let mut h = Capture::new();
    h.press(BACKPACK, 1.0);
    assert!(
        h.input
            .mouse_button("MOUSE_LEFT", true, [512, 280], VIEW, 1.03)
            .unwrap()
    );
    assert_eq!(h.input.mapping.touches[&99], [0.5, 0.5]);
    h.input.mouse_move([612, 330], VIEW, 1.04).unwrap();
    assert_eq!(h.input.mapping.touches[&99], [0.6, 0.6]);
    h.key(b'W' as u32, true, 1.05);
    h.observe(detection(PanelKind::Backpack, CLOSE), 1.1);
    assert_eq!(h.input.mapping.touches[&99], [0.6, 0.6]);
    assert!(h.input.mapping.touches.contains_key(&0));
    assert!(h.input.finger);
    h.press(b'R' as u32, 1.11);
    h.input.raw_mouse(100, -20, VIEW, 1.14).unwrap();
    assert!(h.input.finger);
    assert_eq!(h.input.mapping.touches[&99], [0.6, 0.6]);
    assert!(!h.input.mapping.touches.contains_key(&1));
    assert!(
        h.input
            .mouse_button("MOUSE_LEFT", false, [612, 330], VIEW, 1.15)
            .unwrap()
    );
    assert!(!h.input.mapping.touches.contains_key(&99));
    assert!(h.input.finger);
    h.key(b'W' as u32, false, 1.16);
}

#[test]
fn releasing_another_hold_or_radial_binding_keeps_automatic_finger_mode() {
    let mut value = default_value();
    value["bindings"]["F3"] = json!({"kind":"hold","x":0.8,"y":0.7});
    let mut h = Capture::with_value(value);
    h.open(PanelKind::Backpack);
    h.key(0x72, true, 1.12);
    assert!(h.input.finger);
    h.key(0x72, false, 1.14);
    assert!(h.input.finger);
    assert!(
        h.input
            .mouse_button("MOUSE_4", true, [512, 280], VIEW, 1.2)
            .unwrap()
    );
    h.input.tick(VIEW, 1.51).unwrap();
    assert!(h.input.mapping.radial_selecting());
    h.input.raw_mouse(20, -10, VIEW, 1.52).unwrap();
    assert!(
        h.input
            .mouse_button("MOUSE_4", false, [512, 280], VIEW, 1.54)
            .unwrap()
    );
    assert!(!h.input.mapping.has_radial());
    assert_eq!(h.input.panel.active, Some(PanelKind::Backpack));
    assert!(h.input.finger);
    assert_eq!(h.input.mode, "FINGER");
    assert_eq!(h.input.cursor_capture_mode(), CursorCaptureMode::None);
}

#[test]
fn focus_loss_during_open_releases_a_drag_and_rejects_the_old_sample() {
    let mut h = Capture::new();
    h.press(BACKPACK, 1.0);
    h.input
        .mouse_button("MOUSE_LEFT", true, [512, 280], VIEW, 1.02)
        .unwrap();
    let epoch = h.input.panel_sample(VIEW).unwrap();
    let blurred = InputContext {
        foreground: false,
        ..VIEW
    };
    h.input.tick(blurred, 1.1).unwrap();
    h.assert_released();
    assert!(!h.input.finger);
    assert_eq!(h.input.cursor_capture_mode(), CursorCaptureMode::None);
    assert!(h.input.panel_sample(blurred).is_none());
    assert!(h.input.gate(VIEW).unwrap());
    h.input
        .observe_panel(detection(PanelKind::Backpack, CLOSE), VIEW, epoch, 1.2)
        .unwrap();
    assert_eq!(h.input.panel.active, None);
    assert!(!h.input.finger);
}

#[test]
fn focus_return_recognizes_the_still_open_panel_and_restores_automatic_finger() {
    let mut h = Capture::new();
    h.open(PanelKind::Backpack);
    let old_epoch = h.input.panel_sample(VIEW).unwrap();
    h.input
        .mouse_button("MOUSE_LEFT", true, [512, 280], VIEW, 1.12)
        .unwrap();
    let blurred = InputContext {
        foreground: false,
        ..VIEW
    };
    h.input.tick(blurred, 1.2).unwrap();
    h.assert_released();
    assert_eq!(h.input.cursor_capture_mode(), CursorCaptureMode::None);
    assert!(h.input.panel_sample(blurred).is_none());
    assert!(h.input.gate(VIEW).unwrap());
    let current = h.input.panel.active;
    h.input
        .observe_panel(Detection::default(), VIEW, old_epoch, 1.3)
        .unwrap();
    assert_eq!(h.input.panel.active, current);
    h.observe(detection(PanelKind::Backpack, CLOSE), 1.34);
    h.observe(detection(PanelKind::Backpack, CLOSE), 1.38);
    assert_eq!(h.input.panel.active, Some(PanelKind::Backpack));
    assert!(h.input.finger);
    assert_eq!(h.input.cursor_capture_mode(), CursorCaptureMode::None);
}

#[test]
fn stopping_with_an_open_panel_releases_all_inputs_and_automatic_finger_mode() {
    let mut h = Capture::new();
    h.open(PanelKind::Backpack);
    h.input
        .mouse_button("MOUSE_LEFT", true, [512, 280], VIEW, 1.12)
        .unwrap();
    h.key(b'W' as u32, true, 1.13);
    h.input.stop().unwrap();
    h.assert_released();
    assert!(!h.input.capturing);
    assert!(!h.input.finger);
    assert_eq!(h.input.panel.active, None);
    assert!(h.input.panel_sample(VIEW).is_none());
}

#[test]
fn an_unconfirmed_open_times_out_and_releases_the_temporary_drag() {
    let mut h = Capture::new();
    h.press(MAP, 1.0);
    h.input
        .mouse_button("MOUSE_LEFT", true, [512, 280], VIEW, 1.1)
        .unwrap();
    h.input.tick(VIEW, 3.6).unwrap();
    h.assert_released();
    assert!(!h.input.finger);
    assert_eq!(h.input.panel.active, None);
    assert_eq!(
        h.input.cursor_capture_mode(),
        CursorCaptureMode::HideAndClip
    );
}

#[test]
fn configured_panel_keys_use_the_same_open_and_close_flow() {
    let mut value = default_value();
    let map = value["bindings"]["M"].take();
    let backpack = value["bindings"]["TAB"].take();
    let bindings = value["bindings"].as_object_mut().unwrap();
    bindings.remove("M");
    bindings.remove("TAB");
    bindings.insert("F7".into(), map);
    bindings.insert("F8".into(), backpack);
    value["panel_assist"] = json!({"enabled":true,"map_key":"F7","backpack_key":"F8"});
    for (kind, key) in [(PanelKind::Map, 0x76), (PanelKind::Backpack, 0x77)] {
        let mut h = Capture::with_value(value.clone());
        h.press(key, 1.0);
        assert!(h.input.finger);
        h.observe(detection(kind, CLOSE), 1.1);
        assert_eq!(h.input.panel.active, Some(kind));
        h.events();
        h.press(key, 1.2);
        assert_one_press_at(&h.events(), CLOSE);
        h.confirm_closed(1.3);
    }
}

#[test]
fn disabled_pointer_and_moba_modes_keep_plain_bindings_without_panel_switching() {
    for mode in ["disabled", "pointer", "moba"] {
        let mut value = default_value();
        match mode {
            "disabled" => value["panel_assist"]["enabled"] = false.into(),
            "pointer" => value["mouse"]["pointer_click"] = true.into(),
            "moba" => value["moba"] = json!({"enabled":true,"stop_key":""}),
            _ => unreachable!(),
        }
        let mut h = Capture::with_value(value);
        assert!(!h.input.panel_enabled(), "{mode}");
        assert!(h.input.panel_sample(VIEW).is_none());
        let point = h.input.mapping.profile.bindings["M"].position();
        h.press(MAP, 1.0);
        assert_one_press_at(&h.events(), point);
        assert!(!h.input.finger);
        assert_eq!(h.input.panel.active, None);
    }
}
