use std::sync::{Arc, Mutex};
use anyhow::Result;
use pccv1::{coordinate::CoordinateMapper,event::{Action,Event},input::{InputContext,InputState,vk_name,vk_for_name},profile::{BindingKind,HoldMode,Profile},scheduler::Scheduler,transport::{Abort,Transport},video::VideoSettings};
use serde_json::{Value,json};

struct Recording(Arc<Mutex<Vec<Event>>>);
impl Transport for Recording {
    fn send_batch(&mut self, events:&[Event])->Result<()> {self.0.lock().unwrap().extend_from_slice(events);Ok(())}
    fn release_all(&mut self)->Result<()> {Ok(())}
    fn geometry(&mut self,_:[u32;2],_:[u32;2])->Result<()> {Ok(())}
    fn abort_handle(&self)->Abort {Arc::new(||{})}
}

#[test]
fn every_virtual_key_has_a_stable_capturable_name() {
    for (vk,name) in [(0x01,"MOUSE_LEFT"),(0x02,"MOUSE_RIGHT"),(0x04,"MOUSE_MIDDLE"),(0x05,"MOUSE_4"),(0x06,"MOUSE_5")] {
        assert_eq!(vk_name(vk),name);
        assert_eq!(vk_for_name(name),Some(vk));
    }
    for vk in 0x08..=0xfe {
        let name=vk_name(vk);
        assert_eq!(vk_for_name(&name),Some(vk),"vk={vk:#x} name={name}");
    }
    for key in ["F12","ESCAPE","LCTRL","RCTRL","LWIN","RWIN","INSERT","DELETE","PRINTSCREEN","NUMPAD7","OEM_1","VK_A6"] {
        assert!(Profile::compile(json!({"bindings":{key:{"kind":"tap","x":0.4,"y":0.6}}})).is_ok(),"{key}");
    }
}

#[test]
fn four_binding_types_and_legacy_special_keys_are_normalized() {
    for kind in BindingKind::ALL {
        let direction=(kind==BindingKind::Joystick).then_some("up");
        let profile=pccv1::editor_model::new_binding(&Profile::compile(json!({"bindings":{"A":{"x":0.1,"y":0.1}}})).unwrap(),"F12",kind.as_str(),direction).unwrap();
        let binding=&profile.bindings["F12"];
        match kind {
            BindingKind::Tap=>assert_eq!(binding.kind,"tap"),
            BindingKind::Hold=>assert_eq!(binding.hold_mode,HoldMode::Hold),
            BindingKind::HoldRadial=>assert_eq!(binding.hold_mode,HoldMode::Radial),
            BindingKind::Joystick=>assert_eq!(binding.kind,"joystick"),
        }
    }
    let migrated=Profile::compile(json!({"hotkeys":{"finger_primary":"ALT","finger_toggle":"F5"},"panel_assist":{"enabled":true,"map_key":"M","backpack_key":"TAB"},"bindings":{"A":{"x":0.1,"y":0.1}}})).unwrap();
    assert!(migrated.value.get("hotkeys").is_none());
    assert_eq!(migrated.value["panel_assist"]["enabled"],false);
}

#[test]
fn recapture_replaces_key_without_moving_or_losing_joystick_options() {
    let base=Profile::compile(json!({"bindings":{
        "F12":{"kind":"hold_radial","x":0.3,"y":0.4},
        "W":{"kind":"joystick","x":0.1,"y":0.5,"to_x":0.1,"to_y":0.4}
    },"joystick_options":{"auto_sprint":{"key":"W","delay":2.,"extra_y":0.06,"ramp":0.15,"forward_full":false}}})).unwrap();
    let rebound=pccv1::editor_model::rebind_key(&base,"F12","ESCAPE").unwrap();
    assert!(!rebound.bindings.contains_key("F12"));
    assert_eq!(rebound.bindings["ESCAPE"].position(),[0.3,0.4]);
    assert_eq!(rebound.bindings["ESCAPE"].hold_mode,HoldMode::Radial);
    assert!(pccv1::editor_model::rebind_key(&base,"F12","W").is_err());
    let moved=pccv1::editor_model::rebind_key(&base,"W","UP").unwrap();
    assert_eq!(moved.options.auto_sprint.unwrap().key,"UP");
    assert!(moved.bindings["UP"].kind=="joystick");
}

#[test]
fn same_modifier_aliases_rebind_freely_but_never_share_a_slot() {
    // SHIFT, LSHIFT and RSHIFT all resolve to one SHIFT slot, so moving a binding
    // from SHIFT to LSHIFT must be accepted as a rename instead of a conflict.
    let base=Profile::compile(json!({"bindings":{"SHIFT":{"kind":"hold","x":0.8,"y":0.6}}})).unwrap();
    let rebound=pccv1::editor_model::rebind_key(&base,"SHIFT","LSHIFT").unwrap();
    assert!(!rebound.bindings.contains_key("SHIFT"));
    assert_eq!(rebound.bindings["LSHIFT"].position(),[0.8,0.6]);

    // The SHIFT slot is taken now, so re-adding SHIFT (or RSHIFT) is rejected.
    assert!(pccv1::editor_model::new_binding(&rebound,"SHIFT","tap",None).is_err());
    assert!(pccv1::editor_model::new_binding(&rebound,"RSHIFT","tap",None).is_err());
    assert!(Profile::compile(json!({"bindings":{"SHIFT":{"kind":"tap","x":0.1,"y":0.1},"LSHIFT":{"kind":"tap","x":0.2,"y":0.2}}})).is_err());

    // Joystick modifiers occupy the same slot as a bound key, so they never double up.
    let joystick=json!({"W":{"kind":"joystick","x":0.1,"y":0.5,"to_x":0.1,"to_y":0.4}});
    assert!(Profile::compile(json!({"bindings":joystick.clone(),"joystick_options":{"radius_modifier":{"key":"LSHIFT","scale":1.8}}})).is_ok());
    assert!(Profile::compile(json!({"bindings":{"W":joystick["W"].clone(),"SHIFT":{"kind":"hold","x":0.1,"y":0.5}},"joystick_options":{"radius_modifier":{"key":"LSHIFT","scale":1.8}}})).is_err());
    // Freed after the rebind, the modifier key can be bound directly.
    let joystick=Profile::compile(json!({"bindings":{"W":{"kind":"joystick","x":0.1,"y":0.5,"to_x":0.1,"to_y":0.4},"SHIFT":{"kind":"hold","x":0.2,"y":0.5}},"joystick_options":{"radius_modifier":{"key":"F5","scale":1.8}}})).unwrap();
    assert!(joystick.bindings.contains_key("SHIFT"));
}

#[test]
fn former_reserved_keys_mouse_and_horizontal_wheel_reach_mapping() {
    let bindings=json!({
        "F12":{"kind":"tap","x":0.1,"y":0.1},"ESCAPE":{"kind":"tap","x":0.2,"y":0.2},
        "LCTRL":{"kind":"hold","x":0.3,"y":0.3},"LWIN":{"kind":"tap","x":0.4,"y":0.4},
        "MOUSE_RIGHT":{"kind":"hold","x":0.5,"y":0.5},"MOUSE_WHEEL_RIGHT":{"kind":"tap","x":0.6,"y":0.6}
    });
    let profile=Profile::compile(json!({"bindings":bindings,"mouse":{"pointer_click":true}})).unwrap();
    let events=Arc::new(Mutex::new(Vec::new()));
    let scheduler=Scheduler::new(256,0,Arc::new(|error|panic!("{error}"))).unwrap();
    scheduler.bind(Some(Box::new(Recording(events.clone())))).unwrap();
    let mut input=InputState::new(profile,scheduler,Arc::new(|_|{}));
    input.connected=true;
    input.geometry=Some(CoordinateMapper::new([1000,1000],[1000,1000]).unwrap());
    input.start().unwrap();
    let context=InputContext{foreground:true,client:Some([0,0,1000,1000])};
    for (index,vk) in [0x7b,0x1b,0xa2,0x5b].into_iter().enumerate() {
        let now=0.1+index as f64;
        assert!(input.keyboard(vk,true,context,now).unwrap().swallow,"vk={vk:#x}");
        assert!(input.mapping.pressed.contains(vk_name(vk).as_str()),"down vk={vk:#x}");
        input.keyboard(vk,false,context,now+0.1).unwrap();
    }
    assert!(input.mouse_button("MOUSE_RIGHT",true,[500,500],context,5.0).unwrap());
    input.mouse_button("MOUSE_RIGHT",false,[500,500],context,5.1).unwrap();
    assert!(input.wheel(120,true,context,5.2).unwrap());
    input.tick(context,6.).unwrap();
    input.stop().unwrap();
    assert!(input.scheduler.flush(std::time::Duration::from_secs(1)));
    let touches=events.lock().unwrap().iter().filter(|event|matches!(event,Event::Touch{action:Action::Down,..})).count();
    assert_eq!(touches,6,"{events:?}");
    assert!(input.capturing==false);
    input.scheduler.close(std::time::Duration::from_secs(1));
}

#[test]
fn fullscreen_is_serialized_and_passed_to_scrcpy() {
    let mut settings=VideoSettings::default();
    assert!(!settings.cli_args().contains(&"--fullscreen".into()));
    settings.fullscreen=true;
    assert!(!settings.cli_args().contains(&"--fullscreen".into()),"全屏由 Win32 即时切换，无需重启 scrcpy");
    assert!(settings.summary().contains("全屏"));
    let restored:VideoSettings=serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
    assert!(restored.fullscreen);
    let legacy:VideoSettings=serde_json::from_value::<Value>(json!({})).and_then(serde_json::from_value).unwrap();
    assert!(!legacy.fullscreen);
}
