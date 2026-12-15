use anyhow::Result;
use image::{
    Rgb, RgbImage,
    imageops::{self, FilterType},
};
use pccv1::{
    coordinate::CoordinateMapper,
    event::{Action, Event},
    input::{InputContext, InputState},
    panel::{self, Detection, PanelKind, PanelTracker, Transition},
    profile::Profile,
    scheduler::Scheduler,
    transport::{Abort, Transport},
};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

fn screenshot() -> RgbImage {
    image::load_from_memory(include_bytes!("fixtures/panel-assist/backpack-header.png"))
        .unwrap()
        .into_rgb8()
}

#[test]
#[ignore = "manual detector latency diagnostic"]
fn report_detector_latency() {
    use std::{hint::black_box, time::Instant};
    let source = screenshot();
    for width in [960, 2336] {
        let frame = imageops::resize(&source, width, source.height() * width / source.width(), FilterType::Triangle);
        panel::detect(&frame);
        let mut elapsed = Vec::new();
        for _ in 0..25 {
            let start = Instant::now();
            assert!(black_box(panel::detect(black_box(&frame))).backpack);
            elapsed.push(start.elapsed().as_secs_f64() * 1000.);
        }
        elapsed.sort_by(f64::total_cmp);
        println!("detector width={width}: median={:.2}ms p95={:.2}ms", elapsed[12], elapsed[23]);
    }
}

#[test]
fn supplied_backpack_matches_at_multiple_sizes_and_brightness_levels() {
    let original = screenshot();
    for width in [640, 960, 1278, 1920] {
        let frame = imageops::resize(
            &original,
            width,
            original.height() * width / original.width(),
            FilterType::Triangle,
        );
        for brightness in [-15, 0, 20] {
            let detection = panel::detect(&imageops::brighten(&frame, brightness));
            assert!(
                detection.backpack,
                "backpack {width}, brightness {brightness}: {detection:?}"
            );
            let [x, y] = detection.close.unwrap();
            assert!(
                (x - 1213.5 / 1278.).abs() < 0.008 && (y - 33.5 / 590.).abs() < 0.012,
                "{detection:?}"
            );
        }
    }
}

#[test]
fn blank_dark_and_unrelated_frames_do_not_match() {
    for color in [Rgb([0, 0, 0]), Rgb([22, 30, 40]), Rgb([210, 210, 210])] {
        assert!(
            panel::detect(&RgbImage::from_pixel(960, 444, color))
                .close
                .is_none()
        );
    }
    let noise = RgbImage::from_fn(960, 444, |x, y| Rgb([((x * 73 + y * 19) % 256) as u8; 3]));
    assert!(panel::detect(&noise).close.is_none());
    let mut no_close = screenshot();
    for y in 0..100 {
        for x in 1100..no_close.width() {
            no_close.put_pixel(x, y, Rgb([22, 30, 40]));
        }
    }
    assert!(!panel::detect(&no_close).backpack);
}

fn backpack() -> Detection {
    Detection {
        close: Some([0.95, 0.057]),
        backpack: true,
    }
}

#[test]
fn tracker_confirms_open_close_and_requires_map_intent() {
    let mut tracker = PanelTracker::default();
    assert_eq!(tracker.observe(backpack(), 0.), None);
    assert_eq!(tracker.observe(Detection::default(), 0.1), None);
    assert_eq!(tracker.observe(backpack(), 0.2), None);
    assert_eq!(
        tracker.observe(backpack(), 0.3),
        Some(Transition::Open(PanelKind::Backpack))
    );
    assert!(tracker.close_target(0.6).is_some());
    assert!(tracker.close_target(0.8).is_none());
    tracker.closing(0.6);
    assert_eq!(tracker.observe(backpack(), 0.7), None);
    assert!(tracker.close_target(0.8).is_none());
    assert_eq!(tracker.observe(Detection::default(), 0.8), None);
    assert_eq!(
        tracker.observe(Detection::default(), 0.9),
        Some(Transition::Closed)
    );
    let map = Detection {
        close: Some([0.95, 0.057]),
        backpack: false,
    };
    assert_eq!(tracker.observe(map, 1.1), None);
    assert_eq!(tracker.observe(map, 1.2), None);
    tracker.request_map(1.3);
    assert_eq!(
        tracker.observe(map, 1.4),
        Some(Transition::Open(PanelKind::Map))
    );
    tracker.suspend();
    assert!(tracker.close_target(1.5).is_none());
    let mut expired = PanelTracker::default();
    expired.request_map(0.);
    assert_eq!(expired.observe(map, 3.), None);
    assert_eq!(expired.observe(map, 3.1), None);
}

struct Recording(Arc<Mutex<Vec<Event>>>);
impl Transport for Recording {
    fn send_batch(&mut self, events: &[Event]) -> Result<()> {
        self.0.lock().unwrap().extend_from_slice(events);
        Ok(())
    }
    fn release_all(&mut self) -> Result<()> {
        Ok(())
    }
    fn geometry(&mut self, _: [u32; 2], _: [u32; 2]) -> Result<()> {
        Ok(())
    }
    fn abort_handle(&self) -> Abort {
        Arc::new(|| {})
    }
}
struct Harness {
    input: InputState,
    events: Arc<Mutex<Vec<Event>>>,
    context: InputContext,
}
impl Harness {
    fn new() -> Self {
        let profile = Profile::compile(json!({"bindings": {
            "TAB":{"kind":"tap","x":0.05,"y":0.93}, "M":{"kind":"tap","x":0.9,"y":0.2},
            "MOUSE_LEFT":{"kind":"hold","x":0.8,"y":0.8}
        }}))
        .unwrap();
        let events = Arc::new(Mutex::new(vec![]));
        let scheduler = Scheduler::new(2048, 250, Arc::new(|error| panic!("{error}"))).unwrap();
        scheduler
            .bind(Some(Box::new(Recording(events.clone()))))
            .unwrap();
        let mut input = InputState::new(profile, scheduler, Arc::new(|_| {}));
        input.connected = true;
        input.geometry = Some(CoordinateMapper::new([1920, 1080], [1920, 1080]).unwrap());
        input.start().unwrap();
        let context = InputContext {
            foreground: true,
            client: Some([0, 0, 1920, 1080]),
        };
        input.gate(context).unwrap();
        Self {
            input,
            events,
            context,
        }
    }
    fn observe(&mut self, detection: Detection, now: f64) {
        let epoch = self.input.panel_sample(self.context).unwrap();
        self.input
            .observe_panel(detection, self.context, epoch, now)
            .unwrap();
    }
    fn open(&mut self) {
        self.observe(backpack(), 0.);
        self.observe(backpack(), 0.1);
    }
    fn key(&mut self, vk: u32, down: bool, now: f64) -> bool {
        self.input
            .keyboard(vk, down, self.context, now)
            .unwrap()
            .swallow
    }
    fn downs(&self) -> Vec<[f64; 2]> {
        assert!(self.input.scheduler.flush(Duration::from_secs(1)));
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                Event::Touch {
                    action: Action::Down,
                    x,
                    y,
                    ..
                } => Some([*x, *y]),
                _ => None,
            })
            .collect()
    }
}
impl Drop for Harness {
    fn drop(&mut self) {
        self.input.stop().unwrap();
        self.input.scheduler.close(Duration::from_secs(1));
    }
}

#[test]
fn migrated_hotkeys_roundtrip_and_alt_works_with_movement() {
    let mut h = Harness::new();
    let old = h.input.mapping.profile.clone();
    assert_eq!(old.primary, "ALT");
    assert_eq!(old.toggle, "F5");
    assert!(pccv1::editor_model::new_binding(&old, "LALT", "tap", None).is_err());
    let rebound = old.with_value(|v| {
        v["hotkeys"] = json!({"finger_primary":"F5", "finger_toggle":""});
        v["bindings"]["W"] = json!({"kind":"joystick","x":0.2,"y":0.7,"to_x":0.2,"to_y":0.5});
    }).unwrap();
    let edited = pccv1::editor_model::new_binding(&rebound, "alt", "hold", None).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("keys.json");
    pccv1::storage::save_profile(&path, &edited, None).unwrap();
    let loaded = Profile::load(&path).unwrap();
    assert_eq!(loaded.primary, "F5");
    assert_eq!(loaded.toggle, "");
    h.input.set_profile(loaded).unwrap();
    h.input.start().unwrap();
    assert!(h.key(0xa4, true, 0.01));
    assert!(h.key(0xa4, true, 0.02));
    assert!(h.key(0xa5, true, 0.03));
    assert_eq!(h.downs().len(), 1);
    assert!(h.key(0x57, true, 0.04));
    assert!(h.input.mapping.pressed.contains("W"));
    assert!(h.input.panel_sample(h.context).is_some());
    assert!(h.key(0xa4, false, 0.05));
    assert!(h.input.mapping.pressed.contains("ALT"));
    assert!(h.key(0xa5, false, 0.06));
    assert!(!h.input.mapping.pressed.contains("ALT"));
    assert!(h.key(0x57, false, 0.07));
    assert!(!h.input.finger);
    assert!(h.input.mapping.touches.is_empty());
    assert!(h.key(0x74, true, 0.08));
    assert!(h.key(0x74, true, 0.09));
    assert!(h.key(0x74, false, 0.10));
    assert!(h.input.finger);
    h.input.set_profile(old).unwrap();
    h.input.start().unwrap();
    h.key(0xa5, true, 0.11);
    h.key(0xa5, false, 0.12);
    assert!(!h.input.finger);
}

#[test]
fn side_specific_alt_and_emergency_stop_can_coexist() {
    let mut h = Harness::new();
    h.input.mapping.profile = h.input.mapping.profile.with_value(|v| {
        v["hotkeys"] = json!({"finger_primary":"RALT", "finger_toggle":"K"});
        v["bindings"]["LALT"] = json!({"kind":"tap", "x":0.4, "y":0.6});
    }).unwrap();
    assert!(h.key(0xa4, true, 0.01));
    assert!(h.key(0xa4, false, 0.02));
    assert_eq!(h.downs(), vec![[0.4, 0.6]]);
    assert!(!h.input.finger);
    h.key(0xa5, true, 0.03);
    h.key(0xa5, false, 0.04);
    assert!(h.input.finger);
    assert!(h.key(0x4b, true, 0.05));
    assert!(h.key(0x4b, false, 0.06));
    assert!(!h.input.finger);
    assert!(!h.key(0x74, true, 0.07));
    assert!(!h.key(0x74, false, 0.08));
    assert!(h.key(0xa4, true, 0.09));
    h.key(0xa2, true, 0.10);
    assert!(h.input.keyboard(0x51, true, h.context, 0.11).unwrap().panic);
    assert!(!h.input.capturing && h.input.mapping.touches.is_empty());
}

#[test]
fn unbound_alt_preserves_system_chords_and_custom_key_works_inside_panel() {
    let mut h = Harness::new();
    h.input.mapping.profile = h.input.mapping.profile.with_value(|v| {
        v["hotkeys"] = json!({"finger_primary":"K", "finger_toggle":""});
    }).unwrap();
    for key in [0x12, 0xa4, 0xa5] {
        assert!(!h.key(key, true, 0.01));
        assert!(!h.key(0x09, true, 0.02));
        assert!(!h.key(0x09, false, 0.03));
        assert!(!h.key(key, false, 0.04));
        assert!(!h.input.finger);
    }
    assert!(h.downs().is_empty());
    h.open();
    assert!(h.key(0x4b, true, 0.2));
    assert!(h.key(0x4b, false, 0.21));
    h.observe(backpack(), 0.22);
    assert!(!h.input.finger);
}

#[test]
fn finger_keys_reject_conflicting_actions_and_reserved_keys() {
    let p = Profile::compile(serde_json::from_str(pccv1::profile::DEFAULT_PROFILE_JSON).unwrap()).unwrap();
    for key in ["W", "TAB", "M", "F6", "CTRL", "F12", "MOUSE_LEFT", "F5", ""] {
        assert!(p.with_value(|v| v["hotkeys"]["finger_primary"] = key.into()).is_err(), "{key}");
    }
    assert!(p.with_value(|v| v["hotkeys"]["finger_toggle"] = "RALT".into()).is_err());
    assert!(p.with_value(|v| {
        v["hotkeys"]["finger_primary"] = "K".into();
        v["panel_assist"] = json!({"map_key":"K"});
    }).is_err());
    assert!(p.with_value(|v| {
        v["hotkeys"]["finger_primary"] = "K".into();
        v["moba"] = json!({"enabled":true,"stop_key":"K"});
    }).is_err());
    let mut v = p.value.clone();
    v["hotkeys"] = json!({"finger_primary":"F5"});
    v["bindings"]["ALT"] = json!({"kind":"tap","x":0.1,"y":0.2});
    let bound = Profile::compile(v).unwrap();
    assert!(pccv1::editor_model::new_binding(&bound, "LALT", "tap", None).is_err());
}

#[test]
fn esc_closes_once_and_waits_for_visual_confirmation() {
    let mut h = Harness::new();
    h.input
        .mouse_button("MOUSE_LEFT", true, [500, 500], h.context, 0.)
        .unwrap();
    h.open();
    assert!(h.input.finger);
    assert!(h.input.mapping.touches.is_empty());
    assert!(h.key(0x1b, true, 0.2));
    assert!(h.key(0x1b, true, 0.22));
    assert!(h.key(0x1b, false, 0.24));
    h.input.tick(h.context, 0.25).unwrap();
    assert!(h.input.mapping.touches.is_empty());
    assert_eq!(h.downs().iter().filter(|p| p[0] == 0.95).count(), 1);
    assert!(h.input.finger);
    for t in [0.3, 0.4, 0.5] {
        h.observe(Detection::default(), t);
    }
    assert!(!h.input.finger);
    assert!(h.input.wants_cursor_capture());
    assert!(!h.key(0x1b, true, 0.6));
}

#[test]
fn map_key_opens_in_finger_mode_and_repeat_does_not_reopen() {
    let mut h = Harness::new();
    h.input.finger = true;
    assert!(h.key(0x4d, true, 0.));
    assert!(h.key(0x4d, true, 0.01));
    assert!(h.key(0x4d, false, 0.02));
    assert_eq!(h.downs(), vec![[0.9, 0.2]]);
    let map = Detection {
        close: Some([0.95, 0.057]),
        backpack: false,
    };
    h.observe(map, 0.1);
    h.observe(map, 0.2);
    assert_eq!(h.input.panel.active, Some(PanelKind::Map));
    assert!(h.key(0x4d, true, 0.3));
    h.key(0x4d, false, 0.31);
    assert_eq!(h.downs().len(), 2);
    for t in [0.4, 0.5, 0.6] {
        h.observe(Detection::default(), t);
    }
    assert!(!h.input.finger);
    assert!(h.input.wants_cursor_capture());
}

#[test]
fn esc_leaves_finger_mode_after_close_even_if_already_enabled_or_manually_overridden() {
    for (map, manual) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut h = Harness::new();
        h.input.finger = true;
        let panel = if map {
            h.key(0x4d, true, 0.);
            h.key(0x4d, false, 0.01);
            Detection { close: Some([0.95, 0.057]), backpack: false }
        } else {
            backpack()
        };
        h.observe(panel, 0.02);
        h.observe(panel, 0.1);
        if manual {
            h.key(0xa4, true, 0.12);
            h.key(0xa4, false, 0.13);
            h.key(0xa4, true, 0.14);
            h.key(0xa4, false, 0.15);
        }
        assert!(h.input.finger);
        assert!(h.key(0x1b, true, 0.2));
        h.key(0x1b, false, 0.21);
        // A failed close must keep the cursor available and permit a retry.
        h.observe(panel, 0.3);
        h.observe(panel, 0.8);
        assert!(h.input.finger);
        assert!(h.key(0x1b, true, 0.81));
        h.key(0x1b, false, 0.82);
        assert_eq!(h.downs().iter().filter(|p| p[0] == 0.95).count(), 2);
        for t in [0.9, 1.0, 1.1] {
            h.observe(Detection::default(), t);
        }
        assert!(!h.input.finger);
        assert!(h.input.wants_cursor_capture());
    }
}

#[test]
fn mouse_close_leaves_finger_mode_and_releases_drag_after_manual_override() {
    let mut h = Harness::new();
    h.open();
    for t in [0.12, 0.14] {
        h.key(0xa4, true, t);
        h.key(0xa4, false, t + 0.01);
    }
    assert!(h.input.finger);
    assert!(h.input.mouse_button("MOUSE_LEFT", true, [500, 500], h.context, 0.2).unwrap());
    for t in [0.3, 0.4, 0.5] {
        h.observe(Detection::default(), t);
    }
    assert!(!h.input.finger);
    assert!(h.input.wants_cursor_capture());
    assert!(!h.input.mapping.touches.contains_key(&99));
    assert!(h.input.mouse_button("MOUSE_LEFT", false, [500, 500], h.context, 0.6).unwrap());
    assert!(h.input.scheduler.flush(Duration::from_secs(1)));
    assert!(h.events.lock().unwrap().iter().any(|e|
        matches!(e, Event::Touch { pointer_id: 99, action: Action::Up, .. })
    ));
    let before = h.events.lock().unwrap().len();
    h.input.mouse_move([510, 510], h.context, 0.7).unwrap();
    assert!(h.input.scheduler.flush(Duration::from_secs(1)));
    assert!(!h.events.lock().unwrap()[before..].iter().any(|e|
        matches!(e, Event::Touch { pointer_id: 99, action: Action::Move, .. })
    ));
}

#[test]
fn alt_override_applies_while_open_and_focus_invalidates_samples() {
    let mut h = Harness::new();
    h.open();
    h.key(0xa4, true, 0.15);
    h.key(0xa4, false, 0.16);
    assert!(!h.input.finger);
    h.observe(backpack(), 0.2);
    assert!(!h.input.finger);
    for t in [0.3, 0.4, 0.5] {
        h.observe(Detection::default(), t);
    }
    assert!(!h.input.finger);
    h.open();
    let epoch = h.input.panel_sample(h.context).unwrap();
    let away = InputContext {
        foreground: false,
        ..h.context
    };
    h.input.gate(away).unwrap();
    assert!(!h.input.keyboard(0x1b, true, away, 0.3).unwrap().swallow);
    h.input.keyboard(0x1b, false, away, 0.31).unwrap();
    h.input.gate(h.context).unwrap();
    h.input
        .observe_panel(backpack(), h.context, epoch, 0.32)
        .unwrap();
    assert!(!h.key(0x1b, true, 0.33));
    h.key(0x1b, false, 0.34);
    h.observe(backpack(), 0.4);
    assert!(h.key(0x1b, true, 0.45));
}

#[test]
fn stale_targets_modifiers_disabled_and_desktop_pass_esc_through() {
    let mut h = Harness::new();
    h.open();
    assert!(!h.key(0x1b, true, 1.));
    h.key(0x1b, false, 1.01);
    h.observe(backpack(), 1.1);
    h.key(0xa4, true, 1.11);
    assert!(!h.key(0x1b, true, 1.12));
    h.key(0x1b, false, 1.13);
    h.key(0xa4, false, 1.14);
    h.key(0x11, true, 1.2);
    assert!(!h.key(0x1b, true, 1.21));
    h.key(0x1b, false, 1.22);
    h.key(0x11, false, 1.23);
    h.input.mapping.profile.panels.enabled = false;
    assert!(!h.key(0x1b, true, 1.24));
    assert!(h.input.panel_sample(h.context).is_none());
    h.input.mapping.profile.panels.enabled = true;
    h.input.mapping.profile.mouse.pointer_click = true;
    assert!(h.input.panel_sample(h.context).is_none());
}

#[test]
fn profile_rejects_conflicting_panel_keys() {
    let base = json!({"bindings":{"A":{"kind":"tap","x":0.1,"y":0.1}}});
    for panels in [
        json!({"map_key":"ESC"}),
        json!({"map_key":"F5"}),
        json!({"map_key":"TAB"}),
        json!({"enabled":"yes"}),
        json!({"unknown":1}),
    ] {
        let mut value = base.clone();
        value["panel_assist"] = panels;
        assert!(Profile::compile(value).is_err());
    }
    assert!(Profile::compile(base).is_ok());
    // Legacy profiles could already use M / Tab as the manual mode hotkey.
    let legacy = Profile::compile(json!({"hotkeys":{"finger_toggle":"M"},
        "bindings":{"A":{"kind":"tap","x":0.1,"y":0.1}}})).unwrap();
    assert!(!legacy.panels.enabled);
}

#[test]
fn header_sampling_matches_full_frame_with_video_coordinates() {
    let source = screenshot();
    for width in [640, 960, 1278, 2336] {
        let frame = imageops::resize(&source, width, source.height() * width / source.width(), FilterType::Triangle);
        let height = panel::header_height(frame.width(), frame.height());
        assert!(height < frame.height() / 3);
        let header = imageops::crop_imm(&frame, 0, 0, frame.width(), height).to_image();
        let detection = panel::detect_header(&header, frame.height());
        let full = panel::detect(&frame);
        assert!(detection.backpack);
        assert_eq!(detection.close, full.close);
        let [x, y] = detection.close.unwrap();
        assert!((x - 1213.5 / 1278.).abs() < 0.008);
        assert!((y - 33.5 / 590.).abs() < 0.012);
    }
}

#[test]
fn panel_key_enters_immediately_and_confirmation_preserves_a_drag_or_manual_mode() {
    for vk in [0x09, 0x4d] {
        for manual in [false, true] {
            let mut h = Harness::new();
            assert!(!h.input.finger);
            let epoch = h.input.panel_sample(h.context).unwrap();
            assert!(h.key(vk, true, 0.));
            assert!(h.input.finger);
            assert!(!h.input.wants_cursor_capture());
            assert!(h.key(vk, true, 0.01));
            assert!(h.key(vk, false, 0.02));
            assert_eq!(h.downs().len(), 1);
            if manual {
                h.key(0xa4, true, 0.03);
                h.key(0xa4, false, 0.04);
            } else {
                h.input.mouse_button("MOUSE_LEFT", true, [500, 500], h.context, 0.04).unwrap();
            }
            let detection = Detection { close: Some([0.95, 0.057]), backpack: vk == 0x09 };
            // An image acquired before the key cannot confirm or undo this request.
            h.input.observe_panel(detection, h.context, epoch, 0.045).unwrap();
            assert!(h.input.panel.active.is_none());
            h.observe(detection, 0.05);
            assert!(h.input.panel.active.is_some());
            assert_eq!(h.input.finger, !manual);
            assert_eq!(h.input.mapping.touches.contains_key(&99), !manual);
        }
    }
}

#[test]
fn esc_during_opening_is_deferred_once_then_closes_after_two_missing_samples() {
    let mut h = Harness::new();
    h.key(0x4d, true, 0.);
    h.key(0x4d, false, 0.01);
    assert!(h.key(0x1b, true, 0.02));
    assert!(h.key(0x1b, true, 0.03));
    assert!(h.key(0x1b, false, 0.04));
    assert_eq!(h.downs().len(), 1);
    h.observe(Detection { close: Some([0.95, 0.057]), backpack: false }, 0.06);
    assert_eq!(h.downs().len(), 2);
    assert!(h.input.finger);
    h.observe(Detection::default(), 0.10);
    assert!(h.input.finger);
    h.observe(Detection::default(), 0.14);
    assert!(!h.input.finger);
    assert!(h.input.wants_cursor_capture());
}

#[test]
fn unsuccessful_open_rolls_back_and_focus_cancels_deferred_close() {
    for previous in [false, true] {
        for manual in [false, true] {
            let mut h = Harness::new();
            h.input.finger = previous;
            h.key(0x4d, true, 0.);
            h.key(0x4d, false, 0.01);
            if manual {
                h.key(0xa4, true, 0.02);
                h.key(0xa4, false, 0.03);
            }
            h.input.tick(h.context, 2.51).unwrap();
            assert_eq!(h.input.finger, previous && !manual);
            h.observe(Detection { close: Some([0.95, 0.057]), backpack: false }, 2.6);
            assert!(h.input.panel.active.is_none());
        }
    }
    let mut h = Harness::new();
    h.key(0x4d, true, 0.);
    h.key(0x4d, false, 0.01);
    h.key(0x1b, true, 0.02);
    h.key(0x1b, false, 0.03);
    let epoch = h.input.panel_sample(h.context).unwrap();
    h.input.gate(InputContext { foreground: false, ..h.context }).unwrap();
    assert!(!h.input.finger);
    h.input.gate(h.context).unwrap();
    let detection = Detection { close: Some([0.95, 0.057]), backpack: false };
    h.input.observe_panel(detection, h.context, epoch, 0.05).unwrap();
    h.observe(detection, 0.06);
    assert!(h.input.panel.active.is_none());
    assert_eq!(h.downs().len(), 1);
}

#[test]
fn m_tab_and_esc_each_close_either_panel_once() {
    for open_key in [0x09, 0x4d] {
        for close_key in [0x09, 0x4d, 0x1b] {
            let mut h = Harness::new();
            assert!(h.key(open_key, true, 0.));
            assert!(h.key(open_key, false, 0.01));
            let detection = Detection { close: Some([0.95, 0.057]), backpack: open_key == 0x09 };
            h.observe(detection, 0.1);
            assert!(h.input.panel.active.is_some());
            assert!(h.key(close_key, true, 0.12));
            assert!(h.key(close_key, true, 0.13));
            assert!(h.key(close_key, false, 0.14));
            assert_eq!(h.downs().len(), 2);
            assert_eq!(h.downs().iter().filter(|point| point[0] == 0.95).count(), 1);
            h.observe(Detection::default(), 0.16);
            assert!(h.input.finger);
            h.observe(Detection::default(), 0.20);
            assert!(!h.input.finger);
            assert!(h.input.wants_cursor_capture());
        }
    }
}
