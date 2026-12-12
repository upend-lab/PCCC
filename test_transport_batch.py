"""Wire batching regressions; fake sockets only, no device or disk I/O."""
from __future__ import annotations

from pathlib import Path
import random
import socket
import struct
import unittest

from transport import ScrcpyControlTransport


class RecordingSocket:
    def __init__(self, *, fail=False):
        self.writes = []
        self.timeouts = []
        self.shutdowns = []
        self.partial = b""
        self.fail = fail
        self.after_write = None

    def settimeout(self, timeout):
        self.timeouts.append(timeout)

    def sendall(self, packet):
        self.writes.append(packet)
        if self.fail:
            self.partial = packet[:7]
            raise OSError("simulated partial socket write")
        if self.after_write is not None:
            self.after_write()

    def shutdown(self, how):
        self.shutdowns.append(how)


def make_transport(*, fail=False, geometry=True):
    transport = ScrcpyControlTransport("ADB", "SERIAL", Path("unused"), 0, lambda _: None)
    transport.sock = RecordingSocket(fail=fail)
    if geometry:
        transport.set_device_size(1920, 1080)
    return transport


def send_single(transport, events):
    for event in events:
        if event[0] == "touch":
            if transport.send_touch(*event[1:]) is False:
                return False
        elif transport.send_keycode(*event[1:]) is False:
            return False
    return True


class TransportBatchTests(unittest.TestCase):
    def test_batch_bytes_match_single_sends_and_one_write(self):
        events = [
            ("touch", "move", 1, .6, .5),  # Unknown MOVE starts a pointer.
            ("touch", "move", 1, .95, .5),
            ("touch", "up", 1, 0, 0),
            ("touch", "down", 1, .6, .5),  # Boundary restart keeps full order.
            ("touch", "move", 1, .7, .55),
            ("key", 4, True), ("key", 4, False),
            ("touch", "down", 2, 1.5, -.5),  # Same pixel clamping.
            ("touch", "up", 2, .3, .3),
        ]
        single, batch = make_transport(), make_transport()
        self.assertTrue(send_single(single, events))
        self.assertTrue(batch.send_batch(iter(events)))
        self.assertEqual(batch.sock.writes, [b"".join(single.sock.writes)])
        self.assertEqual(len(batch.sock.timeouts), 1)
        self.assertEqual(len(single.sock.writes), len(events))
        self.assertEqual(batch.active, single.active)
        self.assertEqual(batch.positions, single.positions)
        self.assertEqual(len(batch.sock.writes[0]), 7 * 32 + 2 * 14)

    def test_up_uses_last_position_and_pointer_wire_actions(self):
        tr = make_transport()
        self.assertTrue(tr.send_batch([
            ("touch", "move", 7, .25, .75),
            ("touch", "move", 7, .4, .6),
            ("touch", "up", 7, float("nan"), float("nan")),
        ]))
        packet = tr.sock.writes[0]
        decoded = [struct.unpack(">BBQiiHHHII", packet[i:i + 32]) for i in range(0, len(packet), 32)]
        self.assertEqual([row[1] for row in decoded], [0, 2, 1])
        self.assertEqual(decoded[2][3:7], decoded[1][3:7])
        self.assertEqual(decoded[2][7], 0)
        self.assertFalse(tr.active)
        self.assertFalse(tr.positions)

    def test_duplicate_down_unknown_up_are_noops_even_with_ignored_coordinates(self):
        tr = make_transport()
        tr.send_touch("down", 1, .3, .4)
        tr.sock.writes.clear()
        self.assertTrue(tr.send_batch([
            ("touch", "down", 1, float("nan"), None),
            ("touch", "up", 99, None, None),
        ]))
        self.assertEqual(tr.sock.writes, [])
        self.assertEqual(tr.active, [1])
        self.assertEqual(tr.positions, {1: (.3, .4)})

    def test_late_invalid_event_has_zero_wire_and_registry_side_effects(self):
        bad_events = [
            ("touch", "bad", 2, .1, .2),
            ("touch", "down", -1, .1, .2),
            ("touch", "down", 0xFFFFFFFFFFFFFFFF, .1, .2),
            ("touch", "move", 2, float("nan"), .2),
            ("touch", "down", 2, .1, float("inf")),
            ("key", -1, True),
            ("touch", "down", 2),
            ("other", 1, True),
        ]
        for bad in bad_events:
            with self.subTest(event=bad):
                tr = make_transport()
                tr.send_touch("down", 0, .2, .3)
                active, positions = list(tr.active), dict(tr.positions)
                tr.sock.writes.clear()
                with self.assertRaises((ValueError, struct.error)):
                    tr.send_batch([("touch", "up", 0, 0, 0), ("key", 4, True), bad])
                self.assertEqual(tr.sock.writes, [])
                self.assertEqual(tr.active, active)
                self.assertEqual(tr.positions, positions)
                self.assertFalse(tr.invalid)

    def test_pointer_limit_prevalidates_entire_batch_and_allows_slot_reuse(self):
        tr = make_transport()
        first_ten = [("touch", "down", i, .2, .3) for i in range(10)]
        self.assertFalse(tr.send_batch(first_ten + [("touch", "down", 10, .3, .4)]))
        self.assertEqual(tr.sock.writes, [])
        self.assertFalse(tr.active)
        self.assertTrue(tr.send_batch(first_ten))
        self.assertTrue(tr.send_batch([("touch", "up", 0, 0, 0), ("touch", "move", 10, .4, .5)]))
        self.assertEqual(tr.active, list(range(1, 11)))
        self.assertEqual(tr.positions[10], (.4, .5))

    def test_partial_send_aborts_without_committing_local_registry(self):
        tr = make_transport()
        tr.send_touch("down", 1, .2, .3)
        tr.sock.writes.clear()
        tr.sock.fail = True
        with self.assertRaisesRegex(OSError, "partial"):
            tr.send_batch([("touch", "move", 1, .8, .9), ("touch", "up", 1, 0, 0),
                           ("touch", "down", 2, .5, .5)])
        self.assertEqual(len(tr.sock.writes), 1)
        self.assertTrue(tr.sock.partial)
        self.assertTrue(tr.invalid)
        self.assertEqual(tr.sock.shutdowns, [socket.SHUT_RDWR])
        self.assertEqual(tr.active, [1])
        self.assertEqual(tr.positions, {1: (.2, .3)})
        self.assertFalse(tr.send_batch([("touch", "up", 1, 0, 0)]))
        self.assertEqual(len(tr.sock.writes), 1)

    def test_interrupted_send_aborts_without_local_commit(self):
        tr = make_transport()
        tr.sock.after_write = tr.abort
        with self.assertRaisesRegex(OSError, "interrupted"):
            tr.send_batch([("touch", "down", 1, .2, .3)])
        self.assertTrue(tr.invalid)
        self.assertFalse(tr.active)
        self.assertFalse(tr.positions)

    def test_key_only_needs_no_geometry_but_mixed_batch_does(self):
        tr = make_transport(geometry=False)
        self.assertTrue(tr.send_batch([("key", 4, True), ("key", 4, False)]))
        self.assertEqual(len(tr.sock.writes), 1)
        tr.sock.writes.clear()
        self.assertFalse(tr.send_batch([("key", 4, True), ("touch", "down", 1, .2, .3)]))
        self.assertEqual(tr.sock.writes, [])

    def test_many_batches_match_single_path_with_existing_touches(self):
        rng = random.Random(1701)
        single, batch = make_transport(), make_transport()
        for _ in range(100):
            events = []
            for _ in range(rng.randrange(1, 15)):
                if rng.random() < .2:
                    events.append(("key", rng.choice([3, 4, 24]), bool(rng.randrange(2))))
                else:
                    events.append(("touch", rng.choice(["down", "move", "up"]),
                                   rng.randrange(5), rng.uniform(-.2, 1.2), rng.uniform(-.2, 1.2)))
            single.sock.writes.clear()
            batch.sock.writes.clear()
            self.assertTrue(send_single(single, events))
            self.assertTrue(batch.send_batch(events))
            self.assertEqual(b"".join(batch.sock.writes), b"".join(single.sock.writes))
            self.assertLessEqual(len(batch.sock.writes), 1)
            self.assertEqual(batch.active, single.active)
            self.assertEqual(batch.positions, single.positions)

    def test_timeout_aborts_without_local_commit(self):
        tr = make_transport()
        def timeout(_packet):
            raise socket.timeout("simulated send deadline")
        tr.sock.sendall = timeout
        with self.assertRaises(socket.timeout):
            tr.send_batch([("touch", "down", 1, .2, .3)])
        self.assertTrue(tr.invalid)
        self.assertEqual(tr.sock.shutdowns, [socket.SHUT_RDWR])
        self.assertFalse(tr.active)
        self.assertFalse(tr.positions)

    def test_empty_batch_needs_healthy_connection_and_does_not_write(self):
        tr = make_transport()
        self.assertTrue(tr.send_batch([]))
        self.assertEqual(tr.sock.writes, [])
        tr.invalid = True
        self.assertFalse(tr.send_batch([]))
        tr.invalid = False
        tr.sock = None
        self.assertFalse(tr.send_batch([]))


if __name__ == "__main__":
    unittest.main()
