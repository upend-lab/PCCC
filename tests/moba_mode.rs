use std::sync::{Arc, Mutex};

use anyhow::Result;
use pccv1::{
    coordinate::CoordinateMapper,
    event::{Action, Event},
    input::{ClickCueKind, CursorCaptureMode, InputContext, InputState, OverlayCue},
    profile::{MOBA_HOK_PROFILE_JSON, Profile},
    scheduler::Scheduler,
    transport::Transport,
};
use serde_json::{Value, json};

struct RecordingTransport(Arc<Mutex<Vec<Event>>>);

impl Transport for RecordingTransport {
    fn send_batch(&mut self, events: &[Event]) -> Result<()> {
        self.0.lock().unwrap().extend_from_slice(events);
        Ok(())
    }
    fn release_all(&mut self) -> Result<()> {
        Ok(())
    }
    fn geometry(&mut self, _device: [u32; 2], _video: [u32; 2]) -> Result<()> {
        Ok(())
    }
    fn abort_handle(&self) -> Arc<dyn Fn() + Send + Sync> {
        Arc::new(|| {})
    }
}

struct MobaHarness {
    events: Arc<Mutex<Vec<Event>>>,
    input: InputState,
    context: InputContext,
}

impl MobaHarness {
    fn new(mut value: Value) -> Self {
        // Use zero joystick smoothing in tests for deterministic touch verification.
        value["touch_motion"]["joystick_ms"] = json!(0.0);
        let profile = Profile::compile(value).unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let scheduler = Scheduler::new(256, 0, Arc::new(|_| {})).unwrap();
        scheduler
            .bind(Some(Box::new(RecordingTransport(events.clone()))))
            .unwrap();
        let mut input = InputState::new(profile, scheduler, Arc::new(|_| {}));
        input.connected = true;
        // 2400 x 1080 (aspect = 2.222...) similar to modern landscape phones.
        input.geometry = Some(CoordinateMapper::new([2400, 1080], [2400, 1080]).unwrap());
        input.start().unwrap();
        let context = InputContext {
            foreground: true,
            client: Some([0, 0, 1200, 540]),
        };
        input.gate(context).unwrap();
        Self {
            events,
            input,
            context,
        }
    }

    fn flush_touches(&self) -> Vec<(Action, u64, [f64; 2])> {
        assert!(self.input.scheduler.flush(std::time::Duration::from_secs(1)));
        std::mem::take(&mut *self.events.lock().unwrap())
            .into_iter()
            .filter_map(|e| match e {
                Event::Touch {
                    action,
                    pointer_id,
                    x,
                    y,
                } => Some((action, pointer_id, [x, y])),
                _ => None,
            })
            .collect()
    }

    fn flush_all(&self) -> Vec<Event> {
        assert!(self.input.scheduler.flush(std::time::Duration::from_secs(1)));
        std::mem::take(&mut *self.events.lock().unwrap())
    }

    fn client_pos(&self, nx: f64, ny: f64) -> [i32; 2] {
        [(nx * 1200.0).round() as i32, (ny * 540.0).round() as i32]
    }
}

impl Drop for MobaHarness {
    fn drop(&mut self) {
        self.input.scheduler.close(std::time::Duration::from_secs(1));
    }
}

#[test]
fn moba_template_compiles_and_sets_clip_only_cursor() {
    let val: Value = serde_json::from_str(MOBA_HOK_PROFILE_JSON).unwrap();
    let h = MobaHarness::new(val);
    assert!(h.input.mapping.profile.is_moba());
    assert!(!h.input.panel_enabled());
    assert_eq!(h.input.cursor_capture_mode(), CursorCaptureMode::ClipOnly);
    assert_eq!(h.input.mode, "MOBA");
}

#[test]
fn right_click_click_to_move_auto_stops_and_s_key_interrupts() {
    let val: Value = serde_json::from_str(MOBA_HOK_PROFILE_JSON).unwrap();
    let mut h = MobaHarness::new(val);
    let moba = h.input.mapping.profile.moba.clone().unwrap();

    // Quick right-click to the right of hero [0.50, 0.52] -> [0.75, 0.52]
    let target = h.client_pos(0.75, 0.52);
    assert!(h.input.mouse_button("MOUSE_RIGHT", true, target, h.context, 1.0).unwrap());
    assert!(h.input.mouse_button("MOUSE_RIGHT", false, target, h.context, 1.08).unwrap());
    let events = h.flush_touches();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].0, Action::Down);
    assert_eq!(events[0].1, 0);
    assert_eq!(events[1].0, Action::Move);
    assert_eq!(events[1].1, 0);
    // Moving directly right: x should be joystick_center.x + rx, y == joystick_center.y
    assert!((events[1].2[0] - (moba.joystick_center[0] + moba.joystick_radius[0])).abs() < 1e-3);
    assert!((events[1].2[1] - moba.joystick_center[1]).abs() < 1e-3);

    // Still walking at t = 1.40 (distance in height units = 0.25 * (2400/1080) ≈ 0.555 -> duration ≈ 0.916s)
    h.input.tick(h.context, 1.40).unwrap();
    assert!(h.flush_touches().is_empty());
    assert!(h.input.mapping.touches.contains_key(&0));

    // Past deadline (t = 2.05) -> automatically lifts joystick!
    h.input.tick(h.context, 2.05).unwrap();
    let stop_events = h.flush_touches();
    assert_eq!(stop_events.len(), 1);
    assert_eq!(stop_events[0].0, Action::Up);
    assert_eq!(stop_events[0].1, 0);

    // Now click-to-move again and immediately stop with S key (vk 0x53)
    assert!(h.input.mouse_button("MOUSE_RIGHT", true, target, h.context, 3.0).unwrap());
    assert!(h.input.mouse_button("MOUSE_RIGHT", false, target, h.context, 3.05).unwrap());
    let _ = h.flush_touches();
    let route = h.input.keyboard(0x53, true, h.context, 3.15).unwrap();
    assert!(route.swallow);
    let _ = h.input.keyboard(0x53, false, h.context, 3.20).unwrap();
    let s_events = h.flush_touches();
    assert_eq!(s_events.len(), 1);
    assert_eq!(s_events[0].0, Action::Up);
    assert_eq!(s_events[0].1, 0);
}

#[test]
fn right_click_hold_steers_and_stops_on_release() {
    let val: Value = serde_json::from_str(MOBA_HOK_PROFILE_JSON).unwrap();
    let mut h = MobaHarness::new(val);
    let moba = h.input.mapping.profile.moba.clone().unwrap();

    // Hold right-click above hero [0.50, 0.22]
    let up_pos = h.client_pos(0.50, 0.22);
    assert!(h.input.mouse_button("MOUSE_RIGHT", true, up_pos, h.context, 1.0).unwrap());
    let e1 = h.flush_touches();
    assert_eq!(e1[1].0, Action::Move);
    assert!((e1[1].2[0] - moba.joystick_center[0]).abs() < 1e-3);
    assert!((e1[1].2[1] - (moba.joystick_center[1] - moba.joystick_radius[1])).abs() < 1e-3);

    // Drag to left of hero [0.20, 0.52] while holding
    let left_pos = h.client_pos(0.20, 0.52);
    h.input.mouse_move(left_pos, h.context, 1.2).unwrap();
    let e2 = h.flush_touches();
    assert_eq!(e2.len(), 1);
    assert_eq!(e2[0].0, Action::Move);
    assert!((e2[0].2[0] - (moba.joystick_center[0] - moba.joystick_radius[0])).abs() < 1e-3);

    // Release after holding > 0.25s -> stops immediately
    assert!(h.input.mouse_button("MOUSE_RIGHT", false, left_pos, h.context, 1.5).unwrap());
    let e3 = h.flush_touches();
    assert_eq!(e3.len(), 1);
    assert_eq!(e3[0].0, Action::Up);
    assert_eq!(e3[0].1, 0);
}

#[test]
fn smart_cast_aims_with_cursor_and_releases_on_keyup() {
    let val: Value = serde_json::from_str(MOBA_HOK_PROFILE_JSON).unwrap();
    let mut h = MobaHarness::new(val);
    let q = h.input.mapping.profile.bindings["Q"].clone();

    // Place cursor directly above hero [0.50, 0.07] (dy = -0.45 -> full range!)
    let p_up = h.client_pos(0.50, 0.07);
    h.input.mouse_move(p_up, h.context, 1.0).unwrap();

    // Press Q (0x51)
    let r = h.input.keyboard(0x51, true, h.context, 1.01).unwrap();
    assert!(r.swallow);
    let e1 = h.flush_touches();
    assert_eq!(e1.len(), 2);
    assert_eq!(e1[0].0, Action::Down);
    let skill_id = e1[0].1;
    assert!(skill_id >= 2);
    assert_eq!(e1[1].0, Action::Move);
    assert_eq!(e1[1].1, skill_id);
    assert!((e1[1].2[0] - q.x).abs() < 1e-3);
    assert!((e1[1].2[1] - (q.y - q.skill_radius)).abs() < 1e-3);

    // Move cursor to the right while holding Q -> updates skill pointer in real time
    let p_right = h.client_pos(0.90, 0.52);
    h.input.mouse_move(p_right, h.context, 1.05).unwrap();
    let e2 = h.flush_touches();
    assert_eq!(e2.len(), 1);
    assert_eq!(e2[0].0, Action::Move);
    assert_eq!(e2[0].1, skill_id);
    let expected_rx = q.skill_radius / (2400.0 / 1080.0);
    assert!((e2[0].2[0] - (q.x + expected_rx)).abs() < 1e-3);
    assert!((e2[0].2[1] - q.y).abs() < 1e-3);

    // Release Q -> fires at aimed position
    let _ = h.input.keyboard(0x51, false, h.context, 1.10).unwrap();
    let e3 = h.flush_touches();
    assert_eq!(e3.len(), 1);
    assert_eq!(e3[0].0, Action::Up);
    assert_eq!(e3[0].1, skill_id);
}

#[test]
fn cancel_aiming_skill_via_right_click_and_esc() {
    let val: Value = serde_json::from_str(MOBA_HOK_PROFILE_JSON).unwrap();
    let mut h = MobaHarness::new(val);
    let cancel = h.input.mapping.profile.moba.as_ref().unwrap().cancel_point;

    // Aim Q
    h.input.mouse_move(h.client_pos(0.80, 0.52), h.context, 1.0).unwrap();
    h.input.keyboard(0x51, true, h.context, 1.01).unwrap();
    let down = h.flush_touches();
    let q_id = down[0].1;

    // Right click cancels Q (moves to cancel_point) AND starts moving!
    assert!(h.input.mouse_button("MOUSE_RIGHT", true, h.client_pos(0.25, 0.52), h.context, 1.05).unwrap());
    let after_rc = h.flush_touches();
    assert!(after_rc.iter().any(|(a, id, p)| *a == Action::Move && *id == q_id && (p[0] - cancel[0]).abs() < 1e-4 && (p[1] - cancel[1]).abs() < 1e-4));
    assert!(after_rc.iter().any(|(a, id, _)| *a == Action::Down && *id == 0));

    // After 40ms tick, canceled skill lifts at cancel_point
    h.input.tick(h.context, 1.10).unwrap();
    let lifted = h.flush_touches();
    assert!(lifted.iter().any(|(a, id, p)| *a == Action::Up && *id == q_id && (p[0] - cancel[0]).abs() < 1e-4));

    // Releasing Q later does nothing
    h.input.keyboard(0x51, false, h.context, 1.12).unwrap();
    assert!(h.flush_touches().is_empty());

    // Stop move
    h.input.mouse_button("MOUSE_RIGHT", false, h.client_pos(0.25, 0.52), h.context, 1.40).unwrap();
    let _ = h.flush_touches();

    // Now test ESC cancel on W (0x57): does NOT move, DOES swallow ESC
    h.input.keyboard(0x57, true, h.context, 2.0).unwrap();
    let w_id = h.flush_touches()[0].1;
    let esc_route = h.input.keyboard(0x1b, true, h.context, 2.02).unwrap();
    assert!(esc_route.swallow);
    let _ = h.input.keyboard(0x1b, false, h.context, 2.03).unwrap();
    let esc_events = h.flush_touches();
    assert_eq!(esc_events.len(), 1);
    assert_eq!(esc_events[0].0, Action::Move);
    assert_eq!(esc_events[0].1, w_id);
    assert!((esc_events[0].2[0] - cancel[0]).abs() < 1e-4);

    h.input.tick(h.context, 2.08).unwrap();
    let w_up = h.flush_touches();
    assert_eq!(w_up.len(), 1);
    assert_eq!(w_up[0].0, Action::Up);
    assert_eq!(w_up[0].1, w_id);
    h.input.keyboard(0x57, false, h.context, 2.10).unwrap();

    // ESC when NOT aiming a skill is NOT swallowed
    let plain_esc = h.input.keyboard(0x1b, true, h.context, 2.20).unwrap();
    assert!(!plain_esc.swallow);
    let _ = h.input.keyboard(0x1b, false, h.context, 2.21).unwrap();
}

#[test]
fn quick_cast_flash_fires_in_cursor_direction_automatically() {
    let val: Value = serde_json::from_str(MOBA_HOK_PROFILE_JSON).unwrap();
    let mut h = MobaHarness::new(val);
    let f_bind = h.input.mapping.profile.bindings["F"].clone();
    assert!(f_bind.quick_cast);

    // Cursor only slightly down from hero [0.50, 0.62], but skill_range == 0 -> full pull!
    h.input.mouse_move(h.client_pos(0.50, 0.62), h.context, 1.0).unwrap();
    h.input.keyboard(0x46, true, h.context, 1.01).unwrap();
    let e1 = h.flush_touches();
    assert_eq!(e1.len(), 2);
    assert_eq!(e1[0].0, Action::Down);
    let f_id = e1[0].1;
    assert_eq!(e1[1].0, Action::Move);
    assert!((e1[1].2[1] - (f_bind.y + f_bind.skill_radius)).abs() < 1e-3);

    // Releasing key early does NOT cancel drag_ms
    h.input.keyboard(0x46, false, h.context, 1.02).unwrap();
    assert!(h.flush_touches().is_empty());

    // After drag_ms (45ms), automatically lifts
    h.input.tick(h.context, 1.06).unwrap();
    let e2 = h.flush_touches();
    assert_eq!(e2.len(), 1);
    assert_eq!(e2[0].0, Action::Up);
    assert_eq!(e2[0].1, f_id);
}

#[test]
fn left_click_attacks_and_shift_left_drags_ui_without_middle_home() {
    let val: Value = serde_json::from_str(MOBA_HOK_PROFILE_JSON).unwrap();
    let mut h = MobaHarness::new(val);
    let atk = h.input.mapping.profile.bindings["MOUSE_LEFT"].clone();
    assert_eq!(atk.kind, "hold");

    // Normal left click anywhere triggers basic attack hold at basic-attack button
    let center = h.client_pos(0.50, 0.50);
    assert!(h.input.mouse_button("MOUSE_LEFT", true, center, h.context, 1.0).unwrap());
    assert!(h.input.mouse_button("MOUSE_LEFT", false, center, h.context, 1.06).unwrap());
    let atk_touches = h.flush_touches();
    assert_eq!(atk_touches.len(), 2);
    assert_eq!(atk_touches[0].0, Action::Down);
    assert!(atk_touches[0].1 >= 2 && atk_touches[0].1 != 99);
    assert!((atk_touches[0].2[0] - atk.x).abs() < 1e-4);
    assert!((atk_touches[0].2[1] - atk.y).abs() < 1e-4);
    assert_eq!(atk_touches[1].0, Action::Up);
    assert_eq!(atk_touches[1].1, atk_touches[0].1);

    // Holding Shift (LSHIFT 0xA0) + Left click & drag passes through directly on id=99 (minimap / shop)
    let p1 = h.client_pos(0.10, 0.15);
    let p2 = h.client_pos(0.14, 0.20);
    h.input.keyboard(0xa0, true, h.context, 1.20).unwrap();
    assert!(h.input.mouse_button("MOUSE_LEFT", true, p1, h.context, 1.21).unwrap());
    h.input.mouse_move(p2, h.context, 1.23).unwrap();
    // Even if Shift is released before Mouse Left up, pointer 99 still lifts cleanly
    h.input.keyboard(0xa0, false, h.context, 1.24).unwrap();
    assert!(h.input.mouse_button("MOUSE_LEFT", false, p2, h.context, 1.25).unwrap());
    let touches = h.flush_touches();
    assert_eq!(touches.len(), 3);
    assert_eq!(touches[0].0, Action::Down);
    assert_eq!(touches[0].1, 99);
    assert_eq!(touches[1].0, Action::Move);
    assert_eq!(touches[1].1, 99);
    assert_eq!(touches[2].0, Action::Up);
    assert_eq!(touches[2].1, 99);

    // Middle click when unbound does NOT send Android HOME key
    assert!(!h.input.mouse_button("MOUSE_MIDDLE", true, p1, h.context, 1.30).unwrap());
    assert!(h.flush_all().is_empty());
}

#[test]
fn settings_validate_overlay_toggle() {
    assert!(pccv1::storage::validate_settings(&json!({
        "overlay": true,
        "click_markers": true,
        "overlay_opacity": 0.75,
        "close_to_tray": true
    })).is_ok());
    assert!(pccv1::storage::validate_settings(&json!({
        "overlay": false,
        "click_markers": false,
        "overlay_opacity": 0.3,
        "close_to_tray": false
    })).is_ok());
    assert!(pccv1::storage::validate_settings(&json!({"overlay": "yes"})).is_err());
    assert!(pccv1::storage::validate_settings(&json!({"click_markers": 1})).is_err());
    assert!(pccv1::storage::validate_settings(&json!({"overlay_opacity": 0.1})).is_err());
    assert!(pccv1::storage::validate_settings(&json!({"close_to_tray": "no"})).is_err());
}

#[test]
fn parse_max_refresh_hz_detects_device_max() {
    let dump = r#"
        DisplayModeRecord{mMode={id=1, width=1080, height=2412, fps=60.000004}}
        DisplayModeRecord{mMode={id=2, width=1080, height=2412, fps=90.0}}
        DisplayModeRecord{mMode={id=3, width=1080, height=2412, fps=120.00001}}
    "#;
    assert_eq!(pccv1::transport::parse_max_refresh_hz(dump), Some(120));
    assert_eq!(pccv1::transport::parse_max_refresh_hz("no refresh data"), None);
}

#[test]
fn wireless_address_and_wifi_ip_parsing() {
    use pccv1::device::{is_wireless_serial, normalize_wireless_addr, parse_wifi_ipv4};

    assert!(is_wireless_serial("192.168.1.25:5555"));
    assert!(!is_wireless_serial("ZX85R8YTQ44PHAWK"));
    assert_eq!(normalize_wireless_addr("192.168.1.25").unwrap(), "192.168.1.25:5555");
    assert_eq!(normalize_wireless_addr("192.168.1.25:38123").unwrap(), "192.168.1.25:38123");
    assert!(normalize_wireless_addr("   ").is_err());

    let ip_addr_out = "34: wlan0: <BROADCAST,MULTICAST,UP>\n    inet 192.168.31.88/24 brd 192.168.31.255 scope global wlan0";
    assert_eq!(parse_wifi_ipv4(ip_addr_out).as_deref(), Some("192.168.31.88"));
    let ip_route_out = "192.168.50.0/24 dev wlan0 proto kernel scope link src 192.168.50.102";
    assert_eq!(parse_wifi_ipv4(ip_route_out).as_deref(), Some("192.168.50.102"));
    assert_eq!(parse_wifi_ipv4("inet 127.0.0.1/8"), None);
}

#[test]
fn video_audio_and_display_power_wire_encoding() {
    use pccv1::{transport::WireState, video::VideoSettings};

    // Old settings without forward_audio / turn_screen_off still deserialize cleanly with defaults enabled
    let legacy: VideoSettings = serde_json::from_value(json!({
        "max_size": 1920,
        "max_fps": 60,
        "bitrate_mbps": 16,
        "low_latency": true
    }))
    .unwrap();
    assert!(legacy.forward_audio);
    assert!(legacy.turn_screen_off);
    let args_on = legacy.cli_args();
    assert!(args_on.iter().any(|a| a == "--audio-source=output"));
    assert!(args_on.iter().any(|a| a == "--audio-buffer=30"));
    assert!(!args_on.iter().any(|a| a == "--no-audio"));

    let mut muted = legacy.clone();
    muted.forward_audio = false;
    let args_off = muted.cli_args();
    assert!(args_off.iter().any(|a| a == "--no-audio"));
    assert!(!args_off.iter().any(|a| a == "--audio-source=output"));

    // Verify scrcpy v3 SET_DISPLAY_POWER wire bytes: [10, 0] for off, [10, 1] for on
    let state = WireState::default();
    let (bytes, _) = state
        .encode(&[Event::DisplayPower { on: false }, Event::DisplayPower { on: true }])
        .unwrap();
    assert_eq!(bytes, vec![10, 0, 10, 1]);
}

#[test]
fn moba_direction_switch_is_instant_even_with_nonzero_joystick_ms_and_emits_cues() {
    let mut val: Value = serde_json::from_str(MOBA_HOK_PROFILE_JSON).unwrap();
    // Simulate a profile that still has FPS-like joystick_ms = 45ms.
    val["touch_motion"]["joystick_ms"] = json!(45.0);
    let profile = Profile::compile(val).unwrap();
    let moba = profile.moba.clone().unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let cues = Arc::new(Mutex::new(Vec::<OverlayCue>::new()));
    let scheduler = Scheduler::new(256, 0, Arc::new(|_| {})).unwrap();
    scheduler
        .bind(Some(Box::new(RecordingTransport(events.clone()))))
        .unwrap();
    let mut input = InputState::new(profile, scheduler, Arc::new(|_| {}));
    let cue_sink = cues.clone();
    input.on_overlay = Some(Arc::new(move |cue| cue_sink.lock().unwrap().push(cue)));
    input.connected = true;
    input.geometry = Some(CoordinateMapper::new([2400, 1080], [2400, 1080]).unwrap());
    input.start().unwrap();
    let ctx = InputContext {
        foreground: true,
        client: Some([0, 0, 1200, 540]),
    };
    input.gate(ctx).unwrap();

    // Right-click RIGHT -> snaps immediately to right edge on the same call (no tick needed!)
    let right_pt = [(0.80 * 1200.0) as i32, (0.52 * 540.0) as i32];
    assert!(input.mouse_button("MOUSE_RIGHT", true, right_pt, ctx, 1.0).unwrap());
    assert!(input.mouse_button("MOUSE_RIGHT", false, right_pt, ctx, 1.04).unwrap());
    assert!(input.scheduler.flush(std::time::Duration::from_secs(1)));
    let e1: Vec<_> = std::mem::take(&mut *events.lock().unwrap());
    assert!(matches!(e1.last(), Some(Event::Touch { action: Action::Move, pointer_id: 0, x, .. }) if (*x - (moba.joystick_center[0] + moba.joystick_radius[0])).abs() < 1e-3));

    // Immediately right-click LEFT -> snaps to LEFT edge on the exact same click (0ms lag!)
    let left_pt = [(0.20 * 1200.0) as i32, (0.52 * 540.0) as i32];
    assert!(input.mouse_button("MOUSE_RIGHT", true, left_pt, ctx, 1.10).unwrap());
    assert!(input.scheduler.flush(std::time::Duration::from_secs(1)));
    let e2: Vec<_> = std::mem::take(&mut *events.lock().unwrap());
    assert_eq!(e2.len(), 1);
    assert!(matches!(e2[0], Event::Touch { action: Action::Move, pointer_id: 0, x, .. } if (x - (moba.joystick_center[0] - moba.joystick_radius[0])).abs() < 1e-3));

    // Left-click attack emits Attack cue; S stop emits Joystick(None)
    let mid = [600, 270];
    assert!(input.mouse_button("MOUSE_LEFT", true, mid, ctx, 1.12).unwrap());
    assert!(input.mouse_button("MOUSE_LEFT", false, mid, ctx, 1.15).unwrap());
    assert!(input.keyboard(0x53, true, ctx, 1.20).unwrap().swallow);

    let recorded = cues.lock().unwrap();
    assert!(recorded.iter().any(|c| matches!(c, OverlayCue::Click { kind: ClickCueKind::Move, .. })));
    assert!(recorded.iter().any(|c| matches!(c, OverlayCue::Click { kind: ClickCueKind::Attack, .. })));
    assert!(recorded.iter().any(|c| matches!(c, OverlayCue::Joystick(Some(_)))));
    assert!(matches!(recorded.last(), Some(OverlayCue::Joystick(None))));

    input.scheduler.close(std::time::Duration::from_secs(1));
}

#[test]
fn moba_stop_key_conflict_rejected_when_enabled() {
    let mut val: Value = serde_json::from_str(MOBA_HOK_PROFILE_JSON).unwrap();
    val["bindings"]["S"] = json!({"kind": "tap", "x": 0.5, "y": 0.5});
    assert!(Profile::compile(val).is_err());
}
