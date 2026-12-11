"""Protect lifecycle ordering while reducing high-rate pure MOVE writes."""
import threading
import time
import unittest

from event_scheduler import EventScheduler


class RecordingTransport:
    def __init__(self):
        self.events = []
        self.batches = []
        self.changed = threading.Event()
        self.key_seen = threading.Event()
        self.aborted = False
        self.fail = False

    def send_batch(self, events):
        if self.fail:
            return False
        self.batches.append(tuple(events))
        self.events.extend(events)
        self.changed.set()
        if any(event[0] == 'key' for event in events):
            self.key_seen.set()
        return True

    def send_touch(self, *event):
        return self.send_batch((('touch', *event),))

    def send_keycode(self, *event):
        return self.send_batch((('key', *event),))

    def release_all(self):
        self.events.append(('release',))
        return True

    def set_video_size(self, width, height):
        self.events.append(('geometry', width, height))
        return True

    def abort(self):
        self.aborted = True


class SchedulerPacingTests(unittest.TestCase):
    def scheduler(self, **kwargs):
        transport = RecordingTransport()
        scheduler = EventScheduler(transport, **kwargs)
        self.addCleanup(scheduler.close, .5)
        return scheduler, transport

    def defer_moves(self, scheduler):
        with scheduler._condition:
            scheduler._next_move_at = time.monotonic() + 60

    def test_pure_moves_wait_and_keep_latest_target_for_each_pointer(self):
        scheduler, transport = self.scheduler()
        self.defer_moves(scheduler)
        scheduler.submit_touch('move', 1, .1, .2)
        scheduler.submit_touch('move', 1, .3, .4)
        scheduler.submit_touch('move', 2, .5, .6)
        self.assertFalse(transport.changed.wait(.02))
        self.assertEqual(scheduler.pending_count, 2)
        self.assertEqual(scheduler.coalesced_events, 1)
        self.assertTrue(scheduler.flush(.5))
        self.assertEqual(transport.events, [('touch', 'move', 1, .3, .4), ('touch', 'move', 2, .5, .6)])
        self.assertEqual(len(transport.batches), 1)

    def test_key_barrier_drains_moves_immediately_in_original_order(self):
        scheduler, transport = self.scheduler()
        self.defer_moves(scheduler)
        scheduler.submit_touch('move', 1, .2, .3)
        self.assertFalse(transport.changed.wait(.01))
        scheduler.submit_batch([('key', 4, True), ('key', 4, False)])
        self.assertTrue(transport.key_seen.wait(.5))
        self.assertTrue(scheduler.flush(.5))
        self.assertEqual(transport.events, [('touch', 'move', 1, .2, .3), ('key', 4, True), ('key', 4, False)])

    def test_reset_batch_never_merges_across_pointer_lifecycle(self):
        scheduler, transport = self.scheduler()
        self.defer_moves(scheduler)
        first = ('touch', 'move', 1, .9, .5)
        boundary = [('touch', 'up', 1, .9, .5), ('touch', 'down', 1, .5, .5), ('touch', 'move', 1, .6, .5)]
        scheduler.submit_batch([first])
        scheduler.submit_batch(boundary)
        scheduler.submit_touch('move', 1, .7, .5)
        self.assertTrue(scheduler.flush(.5))
        self.assertEqual(transport.events, [first, *boundary, ('touch', 'move', 1, .7, .5)])
        self.assertIn(tuple(boundary), transport.batches)

    def test_flush_bypasses_an_unexpired_move_deadline(self):
        scheduler, transport = self.scheduler()
        self.defer_moves(scheduler)
        scheduler.submit_touch('move', 1, .3, .4)
        self.assertTrue(scheduler.flush(.5))
        self.assertEqual(len(transport.events), 1)

    def test_close_releases_without_waiting_for_move_deadline(self):
        scheduler, transport = self.scheduler()
        self.defer_moves(scheduler)
        scheduler.submit_touch('move', 1, .3, .4)
        self.assertTrue(scheduler.close(.5))
        self.assertEqual(transport.events, [('release',)])

    def test_release_discards_stale_moves_but_keeps_key_order(self):
        scheduler, transport = self.scheduler()
        self.defer_moves(scheduler)
        scheduler.submit_touch('move', 1, .3, .4)
        scheduler.release_all()
        self.assertTrue(scheduler.flush(.5))
        self.assertEqual(transport.events, [('release',)])

    def test_geometry_is_a_release_barrier(self):
        scheduler, transport = self.scheduler()
        self.defer_moves(scheduler)
        scheduler.submit_touch('move', 1, .3, .4)
        scheduler.update_geometry(1280, 720)
        self.assertTrue(scheduler.flush(.5))
        self.assertEqual(transport.events, [('release',), ('geometry', 1280, 720)])

    def test_batched_keys_are_tracked_for_shutdown_release(self):
        scheduler, transport = self.scheduler()
        scheduler.submit_batch([('key', 3, True), ('key', 4, True), ('key', 3, False)])
        self.assertTrue(scheduler.flush(.5))
        scheduler.release_all()
        self.assertTrue(scheduler.flush(.5))
        self.assertEqual(transport.events[-2:], [('release',), ('key', 4, False)])
        self.assertEqual(scheduler.sent_events, 4)

    def test_failed_batch_aborts_session_and_does_not_commit_keys(self):
        scheduler, transport = self.scheduler()
        transport.fail = True
        scheduler.submit_batch([('key', 4, True), ('touch', 'down', 1, .3, .4)])
        self.assertFalse(scheduler.flush(.5))
        self.assertTrue(scheduler.failed)
        self.assertTrue(transport.aborted)
        self.assertEqual(scheduler.sent_events, 0)
        self.assertFalse(scheduler._session.keys)

    def test_rebind_resets_move_deadline_and_discards_old_moves(self):
        scheduler, old = self.scheduler()
        self.defer_moves(scheduler)
        scheduler.submit_touch('move', 1, .3, .4)
        new = RecordingTransport()
        scheduler.bind_transport(new)
        scheduler.submit_touch('move', 1, .6, .7)
        self.assertTrue(new.changed.wait(.5))
        self.assertEqual(old.events, [])
        self.assertTrue(old.aborted)
        self.assertEqual(new.events, [('touch', 'move', 1, .6, .7)])

    def test_zero_rate_has_no_pacing(self):
        scheduler, transport = self.scheduler(move_rate_hz=0)
        scheduler.submit_touch('move', 1, .3, .4)
        self.assertTrue(transport.changed.wait(.5))
        self.assertEqual(scheduler._move_interval, 0.)

    def test_legacy_transport_without_batch_is_supported(self):
        class LegacyTransport(RecordingTransport):
            send_batch = None
            def send_touch(self, *event):
                self.events.append(('touch', *event))
            def send_keycode(self, *event):
                self.events.append(('key', *event))
        transport = LegacyTransport()
        scheduler = EventScheduler(transport)
        self.addCleanup(scheduler.close, .5)
        events = [('touch', 'down', 1, .3, .4), ('key', 4, True), ('key', 4, False), ('touch', 'up', 1, .3, .4)]
        scheduler.submit_batch(events)
        self.assertTrue(scheduler.flush(.5))
        self.assertEqual(transport.events, events)

    def test_invalid_rates_are_rejected_before_creating_a_thread(self):
        for rate in (-1, 8001, True, 2.5):
            with self.subTest(rate=rate), self.assertRaises(ValueError):
                EventScheduler(move_rate_hz=rate)


if __name__ == '__main__':
    unittest.main()
