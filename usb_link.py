"""Read USB descriptors and negotiated bus speeds without opening devices.

Raw enumeration results describe bus devices, NOT an identified ADB serial.
Optional find_usb_link() requires exact hardware-registry identity and exactly
one matching live bus device. No handles are opened, interfaces claimed,
drivers replaced, or transfers submitted.
"""
from __future__ import annotations

import ctypes as c
from dataclasses import dataclass
from pathlib import Path
import re

try:
    import winreg
except ImportError:
    winreg = None


_SPEED_LABELS = {
    0: "未知",
    1: "Low-Speed（1.5 Mbps）",
    2: "Full-Speed（12 Mbps）",
    3: "High-Speed（480 Mbps，USB 2.0）",
    4: "SuperSpeed（5 Gbps）",
    5: "SuperSpeed+（10 Gbps）",
    6: "SuperSpeed+ x2（20 Gbps）",
}


@dataclass(frozen=True)
class UsbLinkInfo:
    """One unassociated bus device; speed is line rate, not payload throughput."""

    vid: int
    pid: int
    bcd_usb: int
    speed_code: int
    bus_number: int
    device_address: int

    @property
    def speed_label(self) -> str:
        return _SPEED_LABELS.get(self.speed_code, f"未知（speed_code={self.speed_code}）")

    @property
    def descriptor_usb_version(self) -> str:
        """USB specification advertised by the descriptor, not negotiated speed."""
        return f"{self.bcd_usb >> 8:x}.{self.bcd_usb & 0xff:02x}"

    @property
    def summary(self) -> str:
        return (f"USB总线设备（未关联ADB序列号）：bus={self.bus_number} "
                f"address={self.device_address} VID={self.vid:04x} PID={self.pid:04x}；"
                f"描述符USB {self.descriptor_usb_version}；协商速度 {self.speed_label}")


def _registry_vid_pids(serial: str) -> frozenset[tuple[int, int]]:
    """Match only a full Enum\\USB instance key name; never read values.

    Hardware enum keys may outlive a connection. The caller must supply the
    serial of its currently online USB ADB device, not an arbitrary saved ID.
    Composite-interface keys are excluded because they are not bus devices.
    """
    if winreg is None or not isinstance(serial, str) or not serial or any(
            separator in serial for separator in ('\\', '/', '\x00')):
        return frozenset()
    matches = set()
    try:
        with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE,
                            r'SYSTEM\CurrentControlSet\Enum\USB',
                            0, winreg.KEY_READ) as root:
            for index in range(winreg.QueryInfoKey(root)[0]):
                name = winreg.EnumKey(root, index)
                identity = re.fullmatch(r'VID_([0-9a-f]{4})&PID_([0-9a-f]{4})',
                                        name, re.IGNORECASE)
                if identity is None:
                    continue
                with winreg.OpenKey(root, name, 0, winreg.KEY_READ) as device:
                    for instance_index in range(winreg.QueryInfoKey(device)[0]):
                        instance = winreg.EnumKey(device, instance_index)
                        # Registry key names are case-insensitive; equality is
                        # exact apart from case, never prefix/substring based.
                        if instance.casefold() == serial.casefold():
                            matches.add(tuple(int(part, 16) for part in identity.groups()))
        return frozenset(matches)
    except OSError:
        return frozenset()


def find_usb_link(library_path: Path, serial: str) -> UsbLinkInfo | None:
    """Associate a currently online USB ADB serial conservatively.

    Exact hardware-registry instance identities supply candidate VID/PIDs,
    including historic USB modes. Return a bus record only if precisely one
    enumerated device matches ANY candidate; duplicate devices, ambiguous live
    identities or diagnostic failures yield None. Never use a saved/offline
    serial as proof that an enum key is live.
    """
    identities = _registry_vid_pids(serial)
    if not identities:
        return None
    matches = [link for link in enumerate_usb_links(library_path)
               if (link.vid, link.pid) in identities]
    return matches[0] if len(matches) == 1 else None


class _DeviceDescriptor(c.Structure):
    _fields_ = [
        ("bLength", c.c_uint8), ("bDescriptorType", c.c_uint8),
        ("bcdUSB", c.c_uint16), ("bDeviceClass", c.c_uint8),
        ("bDeviceSubClass", c.c_uint8), ("bDeviceProtocol", c.c_uint8),
        ("bMaxPacketSize0", c.c_uint8), ("idVendor", c.c_uint16),
        ("idProduct", c.c_uint16), ("bcdDevice", c.c_uint16),
        ("iManufacturer", c.c_uint8), ("iProduct", c.c_uint8),
        ("iSerialNumber", c.c_uint8), ("bNumConfigurations", c.c_uint8),
    ]


def _configure_library(library) -> None:
    signatures = {
        "libusb_init": ([c.POINTER(c.c_void_p)], c.c_int),
        "libusb_get_device_list": (
            [c.c_void_p, c.POINTER(c.POINTER(c.c_void_p))], c.c_ssize_t),
        "libusb_get_device_descriptor": (
            [c.c_void_p, c.POINTER(_DeviceDescriptor)], c.c_int),
        "libusb_get_device_speed": ([c.c_void_p], c.c_int),
        "libusb_get_bus_number": ([c.c_void_p], c.c_uint8),
        "libusb_get_device_address": ([c.c_void_p], c.c_uint8),
        "libusb_free_device_list": ([c.POINTER(c.c_void_p), c.c_int], None),
        "libusb_exit": ([c.c_void_p], None),
    }
    for name, (arguments, result) in signatures.items():
        function = getattr(library, name)
        function.argtypes = arguments
        function.restype = result


def enumerate_usb_links(library_path: Path) -> tuple[UsbLinkInfo, ...]:
    """Enumerate bus devices using an explicitly selected bundled libusb DLL.

    Pass an absolute path such as APP_DIR / 'tools' /
    'scrcpy-win64-v3.3.3' / 'libusb-1.0.dll'. There is no PATH/system-library
    search fallback. A missing DLL, incompatible API, initialization failure or
    enumeration error returns (). A descriptor failure skips just that device.
    An empty result means unavailable OR no devices, never proof of USB absence.
    The caller must not attach an ADB serial to these records without a separate
    reliable identity source. bcd_usb and speed_code have different meanings.
    """
    context = c.c_void_p()
    devices = c.POINTER(c.c_void_p)()
    initialized = False
    library = None
    try:
        if not library_path.is_absolute() or not library_path.is_file():
            return ()
        library = c.CDLL(str(library_path))
        _configure_library(library)
        if library.libusb_init(c.byref(context)) != 0:
            return ()
        initialized = True
        count = library.libusb_get_device_list(context, c.byref(devices))
        if count < 0 or (count > 0 and not devices):
            return ()
        links = []
        for index in range(count):
            device = devices[index]
            if not device:
                continue
            descriptor = _DeviceDescriptor()
            if library.libusb_get_device_descriptor(device, c.byref(descriptor)) != 0:
                continue
            links.append(UsbLinkInfo(
                vid=descriptor.idVendor, pid=descriptor.idProduct,
                bcd_usb=descriptor.bcdUSB,
                speed_code=library.libusb_get_device_speed(device),
                bus_number=library.libusb_get_bus_number(device),
                device_address=library.libusb_get_device_address(device),
            ))
        return tuple(links)
    except (OSError, AttributeError, ValueError, c.ArgumentError):
        return ()
    finally:
        if initialized:
            try:
                if devices:
                    library.libusb_free_device_list(devices, 1)
            finally:
                library.libusb_exit(context)
