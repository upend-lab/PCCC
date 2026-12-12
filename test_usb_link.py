"""Deterministic tests: no device open, ADB, USB transfers or driver changes."""
from __future__ import annotations

import ctypes as c
from pathlib import Path
import unittest
from unittest.mock import Mock, patch

from usb_link import UsbLinkInfo, _DeviceDescriptor, enumerate_usb_links, find_usb_link, _registry_vid_pids


class FakeLibusb:
    """Only descriptor/list APIs exist; any attempted open/claim would fail."""

    def __init__(self, rows=(), *, init_status=0, list_status=None):
        self.rows = rows
        self.array = (c.c_void_p * (len(rows) + 1))(
            *range(1, len(rows) + 1), None)
        self.libusb_init = Mock(side_effect=self._init)
        self.libusb_get_device_list = Mock(side_effect=self._list)
        self.libusb_get_device_descriptor = Mock(side_effect=self._descriptor)
        self.libusb_get_device_speed = Mock(side_effect=lambda dev: rows[dev - 1].get('speed', 3))
        self.libusb_get_bus_number = Mock(return_value=1)
        self.libusb_get_device_address = Mock(side_effect=lambda dev: dev + 4)
        self.libusb_free_device_list = Mock()
        self.libusb_exit = Mock()
        self.init_status = init_status
        self.list_status = list_status

    def _init(self, context):
        if self.init_status == 0:
            c.cast(context, c.POINTER(c.c_void_p))[0] = 123
        return self.init_status

    def _list(self, context, devices):
        if self.list_status is not None and self.list_status < 0:
            return self.list_status
        c.cast(devices, c.POINTER(c.POINTER(c.c_void_p)))[0] = c.cast(
            self.array, c.POINTER(c.c_void_p))
        return len(self.rows)

    def _descriptor(self, device, result):
        row = self.rows[device - 1]
        if row.get('error'):
            return -1
        descriptor = c.cast(result, c.POINTER(_DeviceDescriptor)).contents
        descriptor.idVendor = row.get('vid', 0x18d1)
        descriptor.idProduct = row.get('pid', 0x4ee7)
        descriptor.bcdUSB = row.get('bcd_usb', 0x0200)
        return 0


class UsbLinkTests(unittest.TestCase):
    library_path = Path(__file__).resolve().parent / 'tools' / 'scrcpy-win64-v3.3.3' / 'libusb-1.0.dll'

    def enumerate(self, library):
        with patch('usb_link.c.CDLL', return_value=library) as loader, patch.object(Path, 'is_file', return_value=True):
            result = enumerate_usb_links(self.library_path)
        loader.assert_called_once_with(str(self.library_path))
        return result

    def test_descriptor_structure_matches_usb_18_byte_layout(self):
        self.assertEqual(c.sizeof(_DeviceDescriptor), 18)
        self.assertEqual(_DeviceDescriptor.idVendor.offset, 8)
        self.assertEqual(_DeviceDescriptor.iSerialNumber.offset, 16)

    def test_high_speed_and_descriptor_version_remain_distinct(self):
        library = FakeLibusb([{'bcd_usb': 0x0310, 'speed': 3}])
        link, = self.enumerate(library)
        self.assertEqual(link, UsbLinkInfo(0x18d1, 0x4ee7, 0x0310, 3, 1, 5))
        self.assertEqual(link.descriptor_usb_version, '3.10')
        self.assertIn('480 Mbps', link.speed_label)
        self.assertIn('未关联ADB序列号', link.summary)
        self.assertIn('描述符USB 3.10', link.summary)
        library.libusb_free_device_list.assert_called_once()
        self.assertEqual(library.libusb_free_device_list.call_args.args[1], 1)
        library.libusb_exit.assert_called_once()

    def test_same_vid_pid_devices_stay_separate_without_identity_guess(self):
        links = self.enumerate(FakeLibusb([{'speed': 3}, {'speed': 4}]))
        self.assertEqual(len(links), 2)
        self.assertEqual([link.device_address for link in links], [5, 6])
        self.assertEqual([link.speed_code for link in links], [3, 4])
        self.assertTrue(all('未关联ADB序列号' in link.summary for link in links))

    def test_unknown_speed_is_not_promoted_to_usb3(self):
        for code in (0, 99):
            with self.subTest(code=code):
                link, = self.enumerate(FakeLibusb([{'speed': code}]))
                self.assertIn('未知', link.speed_label)

    def test_failed_descriptor_skips_only_one_device(self):
        library = FakeLibusb([{'error': True}, {'speed': 4}])
        link, = self.enumerate(library)
        self.assertEqual(link.device_address, 6)
        self.assertEqual(link.speed_code, 4)
        library.libusb_free_device_list.assert_called_once()
        library.libusb_exit.assert_called_once()

    def test_init_failure_does_not_exit_uninitialized_context(self):
        library = FakeLibusb(init_status=-3)
        self.assertEqual(self.enumerate(library), ())
        library.libusb_get_device_list.assert_not_called()
        library.libusb_free_device_list.assert_not_called()
        library.libusb_exit.assert_not_called()

    def test_list_failure_releases_context(self):
        library = FakeLibusb(list_status=-1)
        self.assertEqual(self.enumerate(library), ())
        library.libusb_free_device_list.assert_not_called()
        library.libusb_exit.assert_called_once()

    def test_empty_list_is_freed(self):
        library = FakeLibusb()
        self.assertEqual(self.enumerate(library), ())
        library.libusb_free_device_list.assert_called_once()
        library.libusb_exit.assert_called_once()

    def test_exception_during_enumeration_releases_list_and_context(self):
        library = FakeLibusb([{}])
        library.libusb_get_device_speed.side_effect = OSError('unavailable')
        self.assertEqual(self.enumerate(library), ())
        library.libusb_free_device_list.assert_called_once()
        library.libusb_exit.assert_called_once()

    def test_relative_or_missing_dll_is_never_loaded(self):
        with patch('usb_link.c.CDLL') as loader:
            self.assertEqual(enumerate_usb_links(Path('libusb-1.0.dll')), ())
            with patch.object(Path, 'is_file', return_value=False):
                self.assertEqual(enumerate_usb_links(self.library_path), ())
            loader.assert_not_called()

    def test_unloadable_or_incompatible_dll_is_unknown(self):
        with patch.object(Path, 'is_file', return_value=True):
            with patch('usb_link.c.CDLL', side_effect=OSError('wrong architecture')):
                self.assertEqual(enumerate_usb_links(self.library_path), ())
            with patch('usb_link.c.CDLL', return_value=object()):
                self.assertEqual(enumerate_usb_links(self.library_path), ())

    def test_find_link_requires_registry_identity_and_unique_bus_match(self):
        target = UsbLinkInfo(0x18d1, 0x4ee7, 0x200, 3, 1, 5)
        other = UsbLinkInfo(0x1234, 0x5678, 0x300, 4, 1, 6)
        with patch('usb_link._registry_vid_pids', return_value=frozenset({(0x18d1, 0x4ee7)})) as identity:
            with patch('usb_link.enumerate_usb_links', return_value=(target, other)):
                self.assertIs(find_usb_link(self.library_path, 'SELECTED'), target)
                identity.assert_called_once_with('SELECTED')
            with patch('usb_link.enumerate_usb_links', return_value=(target, target)):
                self.assertIsNone(find_usb_link(self.library_path, 'SELECTED'))
            with patch('usb_link.enumerate_usb_links', return_value=(other,)):
                self.assertIsNone(find_usb_link(self.library_path, 'SELECTED'))
        with patch('usb_link._registry_vid_pids', return_value=None):
            with patch('usb_link.enumerate_usb_links') as enumerate_links:
                self.assertIsNone(find_usb_link(self.library_path, 'SELECTED'))
                enumerate_links.assert_not_called()

    def test_historic_modes_match_only_one_live_device(self):
        target = UsbLinkInfo(0x18d1, 0x4ee7, 0x200, 3, 1, 5)
        historic_mode = UsbLinkInfo(0x2717, 0xff48, 0x200, 3, 1, 6)
        identities = frozenset({(target.vid, target.pid), (historic_mode.vid, historic_mode.pid)})
        with patch('usb_link._registry_vid_pids', return_value=identities):
            with patch('usb_link.enumerate_usb_links', return_value=(target,)):
                self.assertIs(find_usb_link(self.library_path, 'SELECTED'), target)
            with patch('usb_link.enumerate_usb_links', return_value=(target, historic_mode)):
                self.assertIsNone(find_usb_link(self.library_path, 'SELECTED'))

    def test_missing_registry_or_access_denied_returns_unknown(self):
        with patch('usb_link.winreg', None):
            self.assertEqual(_registry_vid_pids('SELECTED'), frozenset())
        registry = Mock()
        registry.OpenKey.side_effect = PermissionError('denied')
        with patch('usb_link.winreg', registry):
            self.assertEqual(_registry_vid_pids('SELECTED'), frozenset())
            registry.OpenKey.assert_called_once()
        for serial in ('', 'a/b', 'a\\b', 'a\x00b'):
            with self.subTest(serial=repr(serial)), patch('usb_link.winreg', registry):
                self.assertEqual(_registry_vid_pids(serial), frozenset())

    def test_registry_matches_full_serial_not_interface_or_substring(self):
        root = Mock()
        device = Mock()
        registry = Mock()
        keys = {'root': ['VID_18D1&PID_4EE7', 'VID_18D1&PID_4EE7&MI_01'],
                'device': ['prefix-SELECTED', 'selected']}
        root_context = Mock()
        root_context.__enter__ = Mock(return_value='root')
        root_context.__exit__ = Mock(return_value=False)
        device_context = Mock()
        device_context.__enter__ = Mock(return_value='device')
        device_context.__exit__ = Mock(return_value=False)
        registry.OpenKey.side_effect = [root_context, device_context]
        registry.QueryInfoKey.side_effect = lambda key: (len(keys[key]), 0, 0)
        registry.EnumKey.side_effect = lambda key, index: keys[key][index]
        with patch('usb_link.winreg', registry):
            self.assertEqual(_registry_vid_pids('SELECTED'), frozenset({(0x18d1, 0x4ee7)}))
        self.assertEqual(registry.OpenKey.call_count, 2)
        registry.QueryValueEx.assert_not_called()


if __name__ == '__main__':
    unittest.main()
