"""Virtual-clock behavioral tests: no timing sleeps and no attached device."""
from pathlib import Path
import tempfile
import unittest

from mapping import MappingEngine, ProfileError, compile_profile, profile_to_dict
from profile_store import save_profile, load_profile
from touch_motion import TouchMotion, TouchTransition, MOTION_PRESETS
from event_scheduler import EventScheduler


class TouchMotionTests(unittest.TestCase):
    def setUp(self):
        self.now = 10.
        self.events = []

    def engine(self, motion=None, **changes):
        profile = {
            'bindings': {
                'R': {'kind': 'tap', 'x': .7, 'y': .6},
                'Q': {'kind': 'hold', 'x': .2, 'y': .3},
                'W': {'kind': 'joystick', 'x': .2, 'y': .7, 'to_x': .2, 'to_y': .6},
                'S': {'kind': 'joystick', 'x': .2, 'y': .7, 'to_x': .2, 'to_y': .8},
            },
            'mouse': {'origin': [.5, .5], 'bounds': [.1, .1, .9, .9], 'sensitivity': .01},
            'joystick_options': {'opposite': 'last'},
            **changes,
        }
        if motion is not None:
            profile['touch_motion'] = motion
        return MappingEngine(profile, lambda *event: self.events.append((self.now, *event)), clock=lambda: self.now)

    def advance(self, engine, seconds):
        self.now += seconds
        engine.tick()

    def test_tap_down_immediate_up_at_deadline(self):
        engine = self.engine()
        engine.key('R', True)
        engine.key('R', False)
        self.assertEqual([e[1] for e in self.events], ['down'])
        self.advance(engine, .02)
        self.assertEqual(len(self.events), 1)
        self.advance(engine, .02)
        self.assertEqual([e[1] for e in self.events], ['down', 'up'])
        self.assertFalse(engine.active_ids)

    def test_binding_can_override_global_tap_duration(self):
        engine = self.engine(bindings={'R': {'kind': 'tap', 'x': .5, 'y': .5, 'tap_ms': 80}})
        engine.key('R', True)
        self.advance(engine, .05)
        self.assertTrue(engine.active_ids)
        self.advance(engine, .04)
        self.assertFalse(engine.active_ids)

    def test_repeat_keydown_does_not_make_extra_taps(self):
        engine = self.engine()
        engine.key('R', True)
        engine.key('R', True)
        self.assertEqual(len(self.events), 1)

    def test_fast_repeated_taps_release_previous_pointer(self):
        engine = self.engine()
        for _ in range(100):
            engine.key('R', True)
            engine.key('R', False)
        self.assertEqual(len(engine.active_ids), 1)
        self.assertEqual(len(engine.tap_state), 1)
        self.advance(engine, .05)
        self.assertFalse(engine.active_ids)

    def test_hold_follows_actual_key_release_not_tap_timer(self):
        engine = self.engine()
        engine.key('Q', True)
        self.advance(engine, 1.)
        self.assertEqual([e[1] for e in self.events], ['down'])
        engine.key('Q', False)
        self.assertEqual([e[1] for e in self.events], ['down', 'up'])

    def test_pointer_tap_uses_same_lifecycle(self):
        engine = self.engine()
        engine.tap(.3, .4)
        self.advance(engine, .04)
        self.assertEqual([e[1] for e in self.events], ['down', 'up'])

    def test_joystick_starts_at_center_then_reaches_exact_target(self):
        engine = self.engine()
        engine.key('W', True)
        self.assertEqual(engine.touches[0], (.2, .7))
        self.advance(engine, .0225)
        self.assertGreater(engine.touches[0][1], .6)
        self.assertLess(engine.touches[0][1], .7)
        self.advance(engine, .03)
        self.assertEqual(engine.touches[0], (.2, .6))

    def test_joystick_retarget_is_continuous_and_stops_immediately(self):
        engine = self.engine()
        engine.key('W', True)
        self.advance(engine, .02)
        before = engine.touches[0]
        engine.key('S', True)
        self.assertEqual(engine.touches[0], before)
        self.advance(engine, .05)
        self.assertEqual(engine.touches[0], (.2, .8))
        engine.key('S', False)
        engine.key('W', False)
        self.assertNotIn(0, engine.active_ids)
        self.advance(engine, 1.)
        self.assertNotIn(0, engine.active_ids)

    def test_sprint_and_walk_remain_supported(self):
        engine = self.engine(joystick_options={
            'auto_sprint': {'key': 'W', 'delay': .1, 'ramp': .1, 'extra_y': .06},
            'walk_modifier': {'key': 'RSHIFT', 'scale': .4},
        })
        engine.key('W', True)
        for _ in range(30):
            self.advance(engine, .02)
        self.assertAlmostEqual(engine.touches[0][1], .54)
        engine.key('RSHIFT', True)
        self.advance(engine, .06)
        self.assertAlmostEqual(engine.touches[0][1], .66)

    def test_boundary_lift_has_gap_and_preserves_all_displacement(self):
        engine = self.engine()
        engine.mouse(80, 0)  # .8 total travel, needs one replant
        self.assertEqual([e[1] for e in self.events], ['down', 'move', 'up'])
        self.assertAlmostEqual(engine._look_pending[0], .4)
        self.advance(engine, .005)
        self.assertEqual(len(self.events), 3)
        self.advance(engine, .015)
        self.assertAlmostEqual(engine.look_x, .9)
        self.assertEqual(engine._look_pending, (0., 0.))

    def test_new_mouse_input_during_lift_is_accumulated(self):
        engine = self.engine()
        engine.mouse(60, 0)
        engine.mouse(10, 0)
        self.assertAlmostEqual(engine._look_pending[0], .3)
        self.advance(engine, .02)
        self.assertAlmostEqual(engine.look_x, .8)

    def test_idle_lifts_without_moving_aim(self):
        engine = self.engine()
        engine.mouse(1, 2)
        self.advance(engine, .15)
        self.assertEqual([e[1] for e in self.events], ['down', 'move', 'up'])
        self.assertEqual(self.events[-1][3:], self.events[-2][3:])
        self.assertFalse(engine.look_active)

    def test_release_cancels_taps_transition_and_pending_look(self):
        engine = self.engine()
        engine.key('R', True)
        engine.key('W', True)
        engine.mouse(100, 0)
        engine.release_all()
        count = len(self.events)
        self.advance(engine, 2.)
        self.assertEqual(len(self.events), count)
        self.assertFalse(engine.active_ids)
        self.assertFalse(engine.tap_state)

    def test_response_preset_keeps_immediate_behavior(self):
        engine = self.engine(MOTION_PRESETS['响应优先'].to_dict())
        engine.key('R', True)
        self.assertEqual([e[1] for e in self.events], ['down', 'up'])
        engine.key('W', True)
        self.assertEqual(engine.touches[0], (.2, .6))
        engine.mouse(80, 0)
        self.assertEqual(engine._look_pending, (0., 0.))

    def test_invalid_motion_and_binding_timings_rejected(self):
        for value in (-1, float('nan'), float('inf'), True, '32', 251):
            with self.subTest(value=value), self.assertRaises(ProfileError):
                self.engine({'tap_ms': value})
        with self.assertRaises(ProfileError):
            self.engine({'typo': 20})
        with self.assertRaises(ProfileError):
            self.engine(bindings={'R': {'kind': 'tap', 'x': .5, 'y': .5, 'tap_ms': -1}})

    def test_old_profile_migrates_and_roundtrips_motion(self):
        engine = self.engine()
        self.assertEqual(engine.motion, TouchMotion())
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'profile.json'
            save_profile(path, engine.profile)
            self.assertEqual(load_profile(path), profile_to_dict(engine.profile))

    def test_edge_jitter_stays_in_bounds_without_edge_clipping(self):
        engine = self.engine()
        for _ in range(100):
            x, y = engine._jittered({'x': .001, 'y': .999, 'jitter': .1})
            self.assertTrue(0 < x < .002)
            self.assertTrue(.998 < y < 1)

    def test_transition_does_not_overshoot_after_long_stall(self):
        transition = TouchTransition((0., 0.), 10.)
        transition.move_to((1., -1.), 10., .05)
        self.assertEqual(transition.sample(100.), (1., -1.))

    def test_many_different_taps_remain_bounded(self):
        engine = self.engine()
        for token in range(100):
            engine.tap(.5, .5, token=token)
            self.assertLessEqual(len(engine.active_ids), 8)
        engine.mouse(1, 0)
        engine.key('W', True)
        self.assertLessEqual(len(engine.active_ids), 10)
        self.advance(engine, .05)
        self.assertFalse(engine.tap_state)
        engine.release_all()
        self.assertFalse(engine.active_ids)

    def test_timed_tap_crosses_separate_scheduler_writes(self):
        class Transport:
            def __init__(self):
                self.events = []
            def send_batch(self, events):
                self.events.extend(events)
                return True
            def release_all(self):
                return True
            def abort(self):
                pass
        transport = Transport()
        scheduler = EventScheduler(transport)
        self.addCleanup(scheduler.close)
        engine = self.engine()
        engine.emit = scheduler.submit_touch
        engine.key('R', True)
        self.assertTrue(scheduler.flush(.5))
        self.assertEqual([event[1] for event in transport.events], ['down'])
        self.advance(engine, .04)
        self.assertTrue(scheduler.flush(.5))
        self.assertEqual([event[1] for event in transport.events], ['down', 'up'])

    def test_cancel_before_deadline_never_resurrects_pointer(self):
        engine = self.engine()
        engine.tap(.5, .5)
        engine.release_all()
        self.assertEqual([event[1] for event in self.events], ['down', 'up'])
        self.advance(engine, .1)
        self.assertEqual(len(self.events), 2)


if __name__ == '__main__':
    unittest.main()
