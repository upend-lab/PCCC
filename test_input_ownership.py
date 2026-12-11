"""Exercise real keyboard routing without installing Windows hooks."""
import ctypes
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from controller import (KBDLLHOOKSTRUCT, MSLLHOOKSTRUCT, Mapper, WM_KEYDOWN, WM_KEYUP,
                        WM_LBUTTONDOWN, WM_LBUTTONUP)
from mapping import MappingEngine


class KeyboardOwnershipTests(unittest.TestCase):
    def setUp(self):
        mapper = self.mapper = Mapper.__new__(Mapper)
        mapper._input_initializing = False
        mapper._physical_keys = set()
        mapper._captured_keys = set()
        mapper._captured_mouse = set()
        mapper._swallowed_mouse = set()
        mapper._swallowed_keys = set()
        mapper._mod_ctrl = mapper._mod_alt = False
        mapper._modifiers = set()
        mapper._alt_toggle_pending = False
        mapper.trace_keys = False
        mapper.capture_input = True
        mapper.finger_mode = False
        mapper.keyboard_hook = None
        mapper.mouse_hook = None
        mapper._call_next = lambda *args: 77
        mapper._is_finger_hotkey = lambda vk: vk == 0x74
        mapper.toggle_finger_mode = lambda: None
        self.mapped = []
        mapper._map_key = lambda *args: self.mapped.append(args) or True
        mapper._log_key_event = lambda *args: None
        mapper.mapping = SimpleNamespace(resolve_key=lambda name: name, release_all=lambda: None)
        mapper._sync_input_gate = lambda: True
        mapper._request_mouse_capture = lambda capture: None
        mapper._mapping_call = lambda operation: operation()
        mapper.scheduler = SimpleNamespace(discard_moves=lambda: None, release_all=lambda **kw: None)
        import threading
        mapper._input_lock = threading.RLock()

    def event(self, message, vk=ord('W')):
        event = KBDLLHOOKSTRUCT(vkCode=vk)
        return self.mapper._keyboard_event(0, message, ctypes.addressof(event))

    def test_focus_release_preserves_up_ownership_and_consumes_it(self):
        self.assertEqual(self.event(WM_KEYDOWN), 1)
        self.mapper._release_inputs()
        self.mapper._sync_input_gate = lambda: False
        self.assertEqual(self.event(WM_KEYUP), 1)
        self.assertEqual(self.mapper._swallowed_keys, set())
        self.assertEqual(self.event(WM_KEYUP), 77)

    def test_repeat_during_suspension_does_not_leak(self):
        self.event(WM_KEYDOWN)
        self.mapper._release_inputs()
        self.mapper._sync_input_gate = lambda: False
        self.assertEqual(self.event(WM_KEYDOWN), 1)
        self.assertEqual(self.event(WM_KEYUP), 1)

    def test_passthrough_keeps_both_events_visible(self):
        self.mapper.capture_input = False
        self.assertEqual(self.event(WM_KEYDOWN), 77)
        self.mapper._release_inputs()
        self.mapper._sync_input_gate = lambda: False
        self.assertEqual(self.event(WM_KEYUP), 77)

    def test_uncaptured_down_does_not_steal_up_on_focus_return(self):
        self.mapper._sync_input_gate = lambda: False
        self.assertEqual(self.event(WM_KEYDOWN), 77)
        self.mapper._sync_input_gate = lambda: True
        self.assertEqual(self.event(WM_KEYUP), 77)

    def test_hotkey_up_remains_owned_after_release(self):
        self.assertEqual(self.event(WM_KEYDOWN, 0x74), 1)
        self.mapper._release_inputs()
        self.mapper._sync_input_gate = lambda: False
        self.assertEqual(self.event(WM_KEYUP, 0x74), 1)


class AltFingerModeTests(unittest.TestCase):
    event = KeyboardOwnershipTests.event

    def setUp(self):
        KeyboardOwnershipTests.setUp(self)
        import threading
        mapper = self.mapper
        mapper._finger_hotkey = 0x74
        mapper._is_finger_hotkey = Mapper._is_finger_hotkey.__get__(mapper)
        mapper.toggle_finger_mode = Mapper.toggle_finger_mode.__get__(mapper)
        mapper._sync_input_gate = Mapper._sync_input_gate.__get__(mapper)
        mapper.stop_event = threading.Event()
        mapper._link_lost = mapper._geometry_pending = False
        mapper._suspended = False
        mapper._mirror_is_foreground = lambda: True
        mapper.look_lock = True
        mapper.pointer_click = False
        mapper.log = lambda text: None
        mapper._mapping_call = lambda operation: operation() or True
        self.capture_requests, self.touches = [], []
        mapper._request_mouse_capture = self.capture_requests.append
        mapper.mapping = MappingEngine({
            'touch_motion': {'tap_ms': 0, 'joystick_ms': 0, 'look_lift_ms': 0, 'look_idle_ms': 0},
            'bindings': {'TAB': {'kind': 'tap', 'x': .2, 'y': .3}},
            'hotkeys': {'finger_toggle': 'F5'},
        }, lambda *args: self.touches.append(args))
        mapper.profile = mapper.mapping.profile

    def alt_tap(self, key=0xA4):
        self.assertEqual(self.event(WM_KEYDOWN, key), 77)
        self.assertEqual(self.event(WM_KEYUP, key), 77)

    def test_alt_toggles_on_release_and_again_to_restore_capture(self):
        self.event(WM_KEYDOWN, 0xA4)
        self.assertFalse(self.mapper.finger_mode)
        self.event(WM_KEYUP, 0xA4)
        self.assertTrue(self.mapper.finger_mode)
        self.assertFalse(self.capture_requests[-1])
        self.alt_tap()
        self.assertFalse(self.mapper.finger_mode)
        self.assertTrue(self.capture_requests[-1])
        self.assertEqual(self.touches, [])

    def test_tab_only_sends_existing_game_mapping(self):
        self.event(WM_KEYDOWN, 0x09)
        self.event(WM_KEYDOWN, 0x09)
        self.event(WM_KEYUP, 0x09)
        self.assertFalse(self.mapper.finger_mode)
        # Fixture routes ordinary mapped keys separately from the real hotkeys.
        self.assertEqual(self.mapped, [('TAB', True), ('TAB', False)])

    def test_unmapped_tab_does_not_toggle(self):
        self.mapper.mapping.resolve_key = lambda name: None
        self.assertEqual(self.event(WM_KEYDOWN, 0x09), 77)
        self.assertFalse(self.mapper.finger_mode)
        self.assertEqual(self.touches, [])

    def test_alt_outside_preview_is_forwarded_without_toggle(self):
        self.mapper._mirror_is_foreground = lambda: False
        self.alt_tap()
        self.assertFalse(self.mapper.finger_mode)
        self.assertEqual(self.touches, [])

    def test_alt_tab_does_not_toggle_or_inject_menu_click(self):
        self.event(WM_KEYDOWN, 0xA4)
        self.assertEqual(self.event(WM_KEYDOWN, 0x09), 77)
        self.event(WM_KEYUP, 0x09)
        self.event(WM_KEYUP, 0xA4)
        self.assertFalse(self.mapper.finger_mode)
        self.assertEqual(self.touches, [])

    def test_f5_remains_an_alternative_without_extra_menu_click(self):
        self.event(WM_KEYDOWN, 0x74)
        self.event(WM_KEYUP, 0x74)
        self.assertTrue(self.mapper.finger_mode)
        self.alt_tap()
        self.assertFalse(self.mapper.finger_mode)
        self.assertEqual(self.touches, [])

    def test_alt_autorepeat_does_not_toggle_before_release(self):
        self.event(WM_KEYDOWN, 0xA4)
        self.event(WM_KEYDOWN, 0xA4)
        self.event(WM_KEYDOWN, 0xA4)
        self.assertFalse(self.mapper.finger_mode)
        self.event(WM_KEYUP, 0xA4)
        self.assertTrue(self.mapper.finger_mode)

    def test_long_alt_hold_keeps_capture_until_release_then_toggles_once(self):
        with patch('controller.time.monotonic', return_value=10.):
            self.event(WM_KEYDOWN, 0xA4)
        self.assertTrue(self.capture_requests[-1])
        self.assertFalse(self.mapper.finger_mode)
        with patch('controller.time.monotonic', return_value=11.):
            self.event(WM_KEYUP, 0xA4)
        self.assertTrue(self.mapper.finger_mode)
        self.assertFalse(self.capture_requests[-1])

    def test_alt_down_does_not_release_active_game_touches(self):
        with patch.object(self.mapper, '_release_inputs', wraps=self.mapper._release_inputs) as release:
            self.event(WM_KEYDOWN, 0xA4)
            self.mapper._sync_input_gate()
            release.assert_not_called()
            self.assertTrue(self.capture_requests[-1])
            self.event(WM_KEYUP, 0xA4)
            release.assert_called_once()

    def test_alt_f4_stays_a_system_chord(self):
        self.event(WM_KEYDOWN, 0xA4)
        self.assertEqual(self.event(WM_KEYDOWN, 0x73), 77)
        self.event(WM_KEYUP, 0x73)
        self.event(WM_KEYUP, 0xA4)
        self.assertFalse(self.mapper.finger_mode)

    def test_ctrl_alt_does_not_toggle(self):
        self.event(WM_KEYDOWN, 0xA2)
        self.alt_tap(0xA5)
        self.event(WM_KEYUP, 0xA2)
        self.assertFalse(self.mapper.finger_mode)

    def test_shift_alt_does_not_toggle(self):
        self.event(WM_KEYDOWN, 0xA0)
        self.alt_tap()
        self.event(WM_KEYUP, 0xA0)
        self.assertFalse(self.mapper.finger_mode)

    def test_alt_up_without_owned_down_does_not_toggle(self):
        self.event(WM_KEYUP, 0xA4)
        self.assertFalse(self.mapper.finger_mode)

    def test_right_alt_tap_toggles(self):
        self.alt_tap(0xA5)
        self.assertTrue(self.mapper.finger_mode)

    def test_two_alt_keys_together_do_not_toggle(self):
        self.event(WM_KEYDOWN, 0xA4)
        self.event(WM_KEYDOWN, 0xA5)
        self.event(WM_KEYUP, 0xA4)
        self.event(WM_KEYUP, 0xA5)
        self.assertFalse(self.mapper.finger_mode)

    def test_focus_loss_before_alt_up_does_not_toggle(self):
        self.event(WM_KEYDOWN, 0xA4)
        self.mapper._mirror_is_foreground = lambda: False
        self.event(WM_KEYUP, 0xA4)
        self.assertFalse(self.mapper.finger_mode)

    def test_alt_with_mouse_click_does_not_toggle_on_release(self):
        self.event(WM_KEYDOWN, 0xA4)
        data = MSLLHOOKSTRUCT()
        self.assertEqual(self.mapper._mouse_event(0, WM_LBUTTONDOWN, ctypes.addressof(data)), 77)
        self.mapper._mouse_event(0, WM_LBUTTONUP, ctypes.addressof(data))
        self.event(WM_KEYUP, 0xA4)
        self.assertFalse(self.mapper.finger_mode)

    def test_finger_mode_can_click_backpack_after_alt_is_released(self):
        self.alt_tap()
        self.mapper.pointer_to_normalized = lambda x, y: (.4, .6)
        self.mapper._queue_touch = lambda action, pointer_id, x, y: self.mapper.mapping.touch(action, pointer_id, x, y)
        data = MSLLHOOKSTRUCT()
        self.assertEqual(self.mapper._mouse_event(0, WM_LBUTTONDOWN, ctypes.addressof(data)), 1)
        self.assertEqual(self.mapper._mouse_event(0, WM_LBUTTONUP, ctypes.addressof(data)), 1)
        self.assertEqual(self.touches, [('down', 99, .4, .6), ('up', 99, .4, .6)])


if __name__ == '__main__':
    unittest.main()
