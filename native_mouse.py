"""Raw relative mouse input and reversible, preview-only cursor capture.

All methods run on the hook/message-loop thread. No system cursor images or
mouse acceleration settings are changed. Sharing the preview's input queue lets
ShowCursor affect that SDL window; every decrement is balanced before detaching.
"""
from __future__ import annotations

import ctypes
from ctypes import wintypes as w

WM_INPUT = 0x00FF
WM_CAPTURE_UPDATE = 0x8000 + 23
RID_INPUT = 0x10000003
RIDEV_INPUTSINK = 0x100
RIDEV_REMOVE = 0x01
MOUSE_MOVE_ABSOLUTE = 0x01
LRESULT = ctypes.c_ssize_t
WNDPROC = ctypes.WINFUNCTYPE(LRESULT, w.HWND, w.UINT, w.WPARAM, w.LPARAM)


class WNDCLASS(ctypes.Structure):
    _fields_ = [("style", w.UINT), ("lpfnWndProc", WNDPROC),
                ("cbClsExtra", ctypes.c_int), ("cbWndExtra", ctypes.c_int),
                ("hInstance", w.HINSTANCE), ("hIcon", w.HICON),
                ("hCursor", w.HANDLE), ("hbrBackground", w.HBRUSH),
                ("lpszMenuName", w.LPCWSTR), ("lpszClassName", w.LPCWSTR)]


class RAWINPUTDEVICE(ctypes.Structure):
    _fields_ = [("usUsagePage", w.USHORT), ("usUsage", w.USHORT),
                ("dwFlags", w.DWORD), ("hwndTarget", w.HWND)]


class RAWINPUTHEADER(ctypes.Structure):
    _fields_ = [("dwType", w.DWORD), ("dwSize", w.DWORD),
                ("hDevice", w.HANDLE), ("wParam", w.WPARAM)]


class RAWMOUSE(ctypes.Structure):
    _fields_ = [("usFlags", w.USHORT), ("ulButtons", w.ULONG),
                ("ulRawButtons", w.ULONG), ("lLastX", w.LONG),
                ("lLastY", w.LONG), ("ulExtraInformation", w.ULONG)]


class RAWINPUT(ctypes.Structure):
    _fields_ = [("header", RAWINPUTHEADER), ("mouse", RAWMOUSE)]


USER32 = ctypes.WinDLL("user32", use_last_error=True)
KERNEL32 = ctypes.WinDLL("kernel32", use_last_error=True)
for name, restype, args in (
    ("RegisterClassW", w.ATOM, [ctypes.POINTER(WNDCLASS)]),
    ("UnregisterClassW", w.BOOL, [w.LPCWSTR, w.HINSTANCE]),
    ("CreateWindowExW", w.HWND, [w.DWORD, w.LPCWSTR, w.LPCWSTR, w.DWORD,
      ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
      w.HWND, w.HMENU, w.HINSTANCE, ctypes.c_void_p]),
    ("DestroyWindow", w.BOOL, [w.HWND]),
    ("DefWindowProcW", LRESULT, [w.HWND, w.UINT, w.WPARAM, w.LPARAM]),
    ("RegisterRawInputDevices", w.BOOL, [ctypes.POINTER(RAWINPUTDEVICE), w.UINT, w.UINT]),
    ("GetRawInputData", w.UINT, [w.HANDLE, w.UINT, ctypes.c_void_p,
      ctypes.POINTER(w.UINT), w.UINT]),
    ("AttachThreadInput", w.BOOL, [w.DWORD, w.DWORD, w.BOOL]),
    ("GetWindowThreadProcessId", w.DWORD, [w.HWND, ctypes.POINTER(w.DWORD)]),
    ("GetForegroundWindow", w.HWND, []),
    ("ShowCursor", ctypes.c_int, [w.BOOL]),
    ("ClipCursor", w.BOOL, [ctypes.POINTER(w.RECT)]),
    ("GetClipCursor", w.BOOL, [ctypes.POINTER(w.RECT)]),
):
    fn = getattr(USER32, name)
    fn.restype, fn.argtypes = restype, args
KERNEL32.GetCurrentThreadId.restype = w.DWORD
KERNEL32.GetModuleHandleW.restype = w.HINSTANCE
KERNEL32.GetModuleHandleW.argtypes = [w.LPCWSTR]


def rect_tuple(rect):
    return rect.left, rect.top, rect.right, rect.bottom


class NativeMouse:
    def __init__(self, on_move, on_error):
        self.on_move, self.on_error = on_move, on_error
        self.hwnd = None
        self.registered = False
        self.relative_mode = True
        self.captured = False
        self.target_thread = 0
        self.hide_count = 0
        self.old_clip = None
        self.clip_rect = None
        self.owner = KERNEL32.GetCurrentThreadId()
        self.instance = KERNEL32.GetModuleHandleW(None)
        self.class_name = f"USBMapperRawMouse_{self.owner}_{id(self)}"
        self.proc = WNDPROC(self._window_proc)
        self.atom = 0
        # Only mouse usage (page 1, usage 2) is registered. Its RAWINPUT has a
        # fixed size: read straight into reusable, naturally aligned storage.
        self._raw = RAWINPUT()
        self._raw_pointer = ctypes.byref(self._raw)
        self._raw_size = ctypes.sizeof(RAWINPUT)
        self._header_size = ctypes.sizeof(RAWINPUTHEADER)
        self._read_size = w.UINT(self._raw_size)

    def open(self):
        wc = WNDCLASS(lpfnWndProc=self.proc, hInstance=self.instance,
                      lpszClassName=self.class_name)
        self.atom = USER32.RegisterClassW(ctypes.byref(wc))
        if not self.atom:
            raise ctypes.WinError(ctypes.get_last_error())
        self.hwnd = USER32.CreateWindowExW(0, self.class_name, "", 0,
                                          0, 0, 0, 0, w.HWND(-3), None,
                                          self.instance, None)  # HWND_MESSAGE
        if not self.hwnd:
            raise ctypes.WinError(ctypes.get_last_error())
        device = RAWINPUTDEVICE(1, 2, RIDEV_INPUTSINK, self.hwnd)
        if not USER32.RegisterRawInputDevices(ctypes.byref(device), 1, ctypes.sizeof(device)):
            raise ctypes.WinError(ctypes.get_last_error())
        self.registered = True

    def _window_proc(self, hwnd, message, wp, lp):
        if message == WM_INPUT:
            try:
                self._read_size.value = self._raw_size
                read = USER32.GetRawInputData(
                    lp, RID_INPUT, self._raw_pointer,
                    ctypes.byref(self._read_size), self._header_size)
                # Reject failed/short/oversized packets; never reuse old deltas
                # after a failed read. Non-mouse input is irrelevant here.
                raw = self._raw
                if (read == self._raw_size and raw.header.dwSize == read
                        and raw.header.dwType == 0):
                    self.relative_mode = not bool(raw.mouse.usFlags & MOUSE_MOVE_ABSOLUTE)
                    dx, dy = raw.mouse.lLastX, raw.mouse.lLastY
                    if self.relative_mode and (dx or dy):
                        self.on_move(dx, dy)
            except Exception as exc:
                self.on_error(exc)
        # Required for foreground WM_INPUT resource cleanup.
        return USER32.DefWindowProcW(hwnd, message, wp, lp)

    def capture(self, hwnd, geometry):
        if self.captured:
            if not geometry:
                return False
            x, y, width, height = geometry
            updated_clip = w.RECT(x, y, x + width, y + height)
            if rect_tuple(updated_clip) == rect_tuple(self.clip_rect):
                return True
            # Commit only after success: a failed refresh leaves the last owned
            # clip and the original restoration state intact for retry/release.
            # Do not reattach input queues or change the cursor display count.
            if not USER32.ClipCursor(ctypes.byref(updated_clip)):
                return False
            self.clip_rect = updated_clip
            return True
        if self.clip_rect is not None:
            self.release()
            if self.clip_rect is not None:
                return False
        if not hwnd or not geometry or USER32.GetForegroundWindow() != hwnd:
            return False
        thread = USER32.GetWindowThreadProcessId(hwnd, None)
        if not thread or (thread != self.owner and not USER32.AttachThreadInput(self.owner, thread, True)):
            return False
        self.target_thread = thread
        try:
            # Bound the loop even if a foreign process has an abnormal display count.
            for _ in range(32):
                self.hide_count += 1
                if USER32.ShowCursor(False) < 0:
                    break
            else:
                self.release()
                return False
            x, y, width, height = geometry
            old = w.RECT()
            if not USER32.GetClipCursor(ctypes.byref(old)):
                self.release()
                return False
            self.old_clip = old
            self.clip_rect = w.RECT(x, y, x + width, y + height)
            if not USER32.ClipCursor(ctypes.byref(self.clip_rect)):
                self.release()
                return False
            self.captured = True
            return True
        except Exception:
            self.release()
            raise

    def release(self):
        if self.clip_rect is not None:
            current = w.RECT()
            # Keep restoration state on transient Win32 failures so close or the
            # next gate update can retry. Respect another application's new clip.
            if USER32.GetClipCursor(ctypes.byref(current)):
                changed = rect_tuple(current) != rect_tuple(self.clip_rect)
                restored = changed or USER32.ClipCursor(
                    ctypes.byref(self.old_clip) if self.old_clip is not None else None)
                if restored:
                    self.clip_rect = self.old_clip = None
        for _ in range(self.hide_count):
            USER32.ShowCursor(True)
        self.hide_count = 0
        if self.target_thread and self.target_thread != self.owner:
            USER32.AttachThreadInput(self.owner, self.target_thread, False)
        self.target_thread = 0
        self.captured = False

    def close(self):
        for _ in range(3):
            self.release()
            if self.clip_rect is None:
                break
        if self.registered:
            device = RAWINPUTDEVICE(1, 2, RIDEV_REMOVE, None)
            USER32.RegisterRawInputDevices(ctypes.byref(device), 1, ctypes.sizeof(device))
            self.registered = False
        if self.hwnd:
            USER32.DestroyWindow(self.hwnd)
            self.hwnd = None
        if self.atom:
            USER32.UnregisterClassW(self.class_name, self.instance)
            self.atom = 0
