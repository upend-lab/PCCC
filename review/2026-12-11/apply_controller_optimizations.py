from pathlib import Path
import shutil

root = Path(__file__).resolve().parents[2]
p = root / 'controller.py'
backup = Path(__file__).parent / 'controller.before.py.txt'
if not backup.exists():
    shutil.copy2(p, backup)
s = p.read_text(encoding='utf-8')

def replace(old, new):
    global s
    if old not in s:
        raise RuntimeError('Missing replacement: ' + old[:100])
    s = s.replace(old, new, 1)

def method(name, text, cls='Mapper'):
    global s
    start = s.index('    def ' + name + '(', s.index('class ' + cls + ':'))
    end = s.find('\n    def ', start + 1)
    if end < 0:
        end = s.find('\n\nclass ', start + 1)
    if end < 0:
        raise RuntimeError('no end for ' + name)
    s = s[:start] + text.rstrip() + '\n' + s[end:]

replace('import os\n', 'import os\nimport json\nimport secrets\nimport logging\nfrom logging.handlers import RotatingFileHandler\n')
replace('from transport import ScrcpyControlError, ScrcpyControlTransport', 'from transport import ScrcpyControlError, ScrcpyControlTransport\nfrom event_scheduler import EventScheduler\nfrom coordinate_mapper import CoordinateMapper')
replace('USER32.GetForegroundWindow.argtypes = []', 'USER32.GetForegroundWindow.argtypes = []\nUSER32.GetWindowThreadProcessId.restype = wintypes.DWORD\nUSER32.GetWindowThreadProcessId.argtypes = [ctypes.c_void_p, ctypes.POINTER(wintypes.DWORD)]')
replace('        self.profile = profile\n        self.adb', '        self.profile = profile\n        self._input_lock = threading.RLock()\n        self._session_lock = threading.RLock()\n        self._shutdown = threading.Event()\n        self._cancel_io = threading.Event()\n        self._physical_keys: set[int] = set()\n        self._captured_keys: set[int] = set()\n        self._captured_mouse: set[str] = set()\n        self._modifiers: set[int] = set()\n        self._suspended = True\n        self.mode = "IDLE"\n        self.preferred_serial: str | None = None\n        self.devices: list[str] = []\n        self.adb')
replace('        self.mapping = MappingEngine(profile, self._emit_touch)\n        self.stop_event', '        self.mapping = MappingEngine(profile, self._emit_touch)\n        self.profile = self.mapping.profile\n        self.stop_event')
a = s.index('        self.send_queue:')
b = s.index('        self.pick_mode', a)
s = s[:a] + '        self.scheduler = EventScheduler(on_failure=self._sender_failed)\n' + s[b:]
replace('        self._mirror_hwnd: int | None = None', '        self._mirror_hwnd: int | None = None\n        self._mirror_title = ""')
replace('        threading.Thread(target=self._ticker_loop, name="usbmapper-tick", daemon=True).start()', '        self.ticker_thread = threading.Thread(target=self._ticker_loop, name="usbmapper-tick", daemon=True)\n        self.ticker_thread.start()')
replace('        while True:\n            time.sleep(1.0 / 60.0)\n            try:\n                self.mapping.tick()', '        while not self._shutdown.wait(1.0 / 60.0):\n            try:\n                with self._input_lock:\n                    if self.hook_thread and self.hook_thread.is_alive() and self._sync_input_gate():\n                        self.mapping.tick()')
# Keep adb subprocesses cancellable without ever waiting on Tk.
a = s.index('            return subprocess.run(', s.index('    def run_adb('))
b = s.index('        except subprocess.TimeoutExpired:', a)
s = s[:a] + '''            process = subprocess.Popen(
                command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                text=True, encoding="utf-8", errors="replace", env=adb_env(),
            )
            deadline = time.monotonic() + timeout
            while True:
                if self._cancel_io.is_set() or self._shutdown.is_set():
                    process.kill()
                    process.communicate()
                    return None
                try:
                    stdout, stderr = process.communicate(timeout=min(0.1, max(0.001, deadline - time.monotonic())))
                    return subprocess.CompletedProcess(command, process.returncode, stdout, stderr)
                except subprocess.TimeoutExpired:
                    if time.monotonic() >= deadline:
                        process.kill()
                        process.communicate()
                        raise
''' + s[b:]
replace('    def connect(self) -> bool:\n        if self.transport and self.transport.sock:\n            return True', '''    def connect(self) -> bool:
        with self._session_lock:
            if self._cancel_io.is_set() or self._shutdown.is_set():
                return False
            return self._connect_session()

    def _connect_session(self) -> bool:
        if self.transport and self._transport_alive() and not self._link_lost:
            return True
        if self.transport or self.mirror_process:
            self.disconnect()
        if self._cancel_io.is_set() or self._shutdown.is_set():
            return False''')
replace('        if len(devices) > 1:\n            self.log(f"发现 {len(devices)} 台设备，默认选择第一台：{devices[0]}")\n        self.serial = devices[0]', '''        self.devices = devices
        if self.preferred_serial and self.preferred_serial not in devices:
            self.log(f"已选设备 {self.preferred_serial} 未在线；请刷新后重新选择")
            return False
        if len(devices) > 1 and not self.preferred_serial:
            self.log("发现多台设备，请在设备列表中选择后连接：" + ", ".join(devices))
            return False
        self.serial = self.preferred_serial or devices[0]
        self.preferred_serial = self.serial''')
replace('                env=adb_env(),\n            )\n            self.transport.connect()', '                env=adb_env(), cancel_event=self._cancel_io,\n            )\n            self.transport.connect()\n            if self._cancel_io.is_set() or self._shutdown.is_set():\n                self.transport.close()\n                self.transport = None\n                return False\n            self.scheduler.bind_transport(self.transport)\n            self._link_lost = False\n            self.mode = "IDLE"\n            self._start_monitor()')
method('send_test_tap', '''    def send_test_tap(self, x: float = 0.5, y: float = 0.5) -> bool:
        if not self.transport or not self.transport.ready:
            self.log("还没就绪：请先连接 Android")
            return False
        self.send_pointer_click(x, y)
        self.log(f"已排队一次点击（{x:.2f},{y:.2f}）")
        return not self.scheduler.failed''')
method('send_test_key', '''    def send_test_key(self, keycode: int = 4, name: str = "BACK") -> bool:
        if not self.transport or not self._transport_alive():
            self.log("还没就绪：请先连接 Android")
            return False
        accepted = self.scheduler.submit_batch([("key", keycode, True), ("key", keycode, False)])
        if accepted:
            self.log(f"已排队 {name} 键")
        return accepted''')
# Never delete other scrcpy instances' forwards.
method('_clear_stale_mirror_forward', '''    def _clear_stale_mirror_forward(self) -> None:
        # scrcpy owns its tunnel; this instance never sweeps global forwards.
        return''')
replace('        self._clear_stale_mirror_forward()\n        try:', '        self._clear_stale_mirror_forward()\n        self._mirror_hwnd = None\n        self._mirror_title = f"USB Mapper Preview [{self.serial}:{secrets.token_hex(4)}]"\n        try:')
replace('"--window-title", "USB Mapper Preview"', '"--window-title", self._mirror_title')
method('_read_mirror_log', '''    def _read_mirror_log(self, process: subprocess.Popen[Any]) -> None:
        if not process.stdout:
            return
        for line in process.stdout:
            if process is not self.mirror_process or self._shutdown.is_set():
                return
            text = line.strip()
            if "Texture:" in text:
                match = re.search(r"Texture:\\s*(\\d+)x(\\d+)", text)
                if match:
                    width, height = map(int, match.groups())
                    transport = self.transport
                    if transport:
                        # Freeze capture while releasing the old coordinate space.
                        with self._input_lock:
                            self._suspended = True
                            self._release_inputs()
                            self.mode = "SUSPENDED"
                        if not self.scheduler.flush(1.0):
                            self._sender_failed(ScrcpyControlError("几何更新等待发送完成超时"))
                            continue
                        try:
                            transport.refresh_device_size(width, height)
                            if process is not self.mirror_process or transport is not self.transport:
                                return
                            with self._input_lock:
                                transport.set_video_size(width, height)
                                self._mirror_hwnd = None
                                self._suspended = False
                                self.last_mouse = None
                            self.log(f"视频 {width}x{height}，设备坐标 {transport.device_width}x{transport.device_height} 已同步")
                        except (OSError, ScrcpyControlError, subprocess.SubprocessError) as exc:
                            self._sender_failed(exc)
                    continue
            if "ERROR" in text or "WARN" in text:
                self.log(text)
        if process is self.mirror_process:
            self.mirror_started = False
            self._mirror_hwnd = None
            self._link_lost = True
            self.panic_release("画面镜像已退出")''')
method('set_profile', '''    def set_profile(self, profile: dict[str, Any]) -> None:
        candidate = MappingEngine(profile, self._emit_touch)
        self.stop_hooks()
        with self._input_lock:
            self.mapping = candidate
            self.profile = candidate.profile
            mouse = self.profile.get("mouse", {})
            self.pointer_click = bool(mouse.get("pointer_click", False))
            self.look_lock = bool(mouse.get("look_lock", True))
            self._finger_hotkey = vk_for_name(self.profile.get("hotkeys", {}).get("finger_toggle", "F5")) or 0x74
            self.finger_mode = False
        self.log("配置已切换，鼠标模式和全部热键已刷新")''')
# Replace queue implementation with the single writer.
a = s.index('    def _emit_touch(')
b = s.index('    def start_hooks(', a)
s = s[:a] + '''    @property
    def sent_events(self) -> int:
        return self.scheduler.sent_events

    @property
    def dropped_events(self) -> int:
        return self.scheduler.dropped_events

    def _emit_touch(self, action: str, pointer_id: int, x: float, y: float) -> None:
        self.scheduler.submit_touch(action, pointer_id, x, y)

    def _ensure_sender(self) -> None:
        return

    def _sender_failed(self, error: Exception) -> None:
        self._link_lost = True
        if not self._transport_error_reported:
            self._transport_error_reported = True
            self.log(f"控制会话失效，请重新连接：{error}")
        # A writer failure must release desktop input without joining the writer.
        self.panic_release("控制通道失效")

    def _flush_sender(self, timeout: float = 1.0) -> bool:
        return self.scheduler.flush(timeout)

    def _release_inputs(self) -> None:
        with self._input_lock:
            self.mapping.release_all()
            self._finger_down = False
            self._pointer_down_hit = False
            self._captured_keys.clear()
            self._captured_mouse.clear()
            self.last_mouse = None

    def _sync_input_gate(self) -> bool:
        allowed = (not self.stop_event.is_set() and not self._link_lost
                   and not self._mod_ctrl and not self._mod_alt
                   and self._mirror_is_foreground())
        if not allowed:
            if not self._suspended:
                self._suspended = True
                self._release_inputs()
            self.mode = "DISCONNECTED" if self._link_lost else "SUSPENDED"
            return False
        if self._suspended:
            self._suspended = False
            self.last_mouse = None
        self.mode = "FINGER" if self.finger_mode else "CAPTURING"
        return True

''' + s[b:]
replace('        if not self.transport.ready:\n', '        if not self.transport.ready or not self.transport.video_width or not self.transport.video_height:\n')
replace('        self.stop_event.clear()\n        self._mod_ctrl', '        if self._shutdown.is_set():\n            return False\n        self.stop_event = threading.Event()\n        self._physical_keys.clear()\n        self._modifiers.clear()\n        self._suspended = True\n        self._mod_ctrl')
replace('        self.sent_events = 0\n', '')
# Thread handles and callback refs belong to the thread that installed them.
method('stop_hooks', '''    def stop_hooks(self) -> None:
        self.stop_event.set()
        self._unhook_all()
        self._release_inputs()
        self.scheduler.release_all(discard_moves=True)
        self._flush_sender(timeout=0.4)
        with self._input_lock:
            self._modifiers.clear()
            self._physical_keys.clear()
            self._mod_ctrl = self._mod_alt = self._mod_shift = False
            self._suspended = True
            self.mode = "DISCONNECTED" if self._link_lost else "IDLE"
        thread, thread_id = self.hook_thread, self.hook_thread_id
        if thread_id:
            USER32.PostThreadMessageW(thread_id, WM_QUIT, 0, 0)
        if thread and thread.is_alive() and thread is not threading.current_thread():
            thread.join(timeout=1.0)
        # A live old thread keeps its ownership; start_hooks must not replace it.
        if not thread or not thread.is_alive():
            self.hook_thread = None
            self.hook_thread_id = None''')
method('disconnect', '''    def disconnect(self) -> None:
        with self._session_lock:
            self.stop_hooks()
            self._monitor_stop.set()
            monitor = self._monitor
            if monitor and monitor is not threading.current_thread():
                monitor.join(timeout=0.3)
            self._monitor = None
            self.scheduler.bind_transport(None)
            transport, self.transport = self.transport, None
            if transport:
                transport.close()
            process, self.mirror_process = self.mirror_process, None
            self.mirror_started = False
            self._mirror_hwnd = None
            if process and process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=1)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=1)
            self.serial = None
            self.mode = "DISCONNECTED"
            self.log("已断开")

    def shutdown(self) -> None:
        self._cancel_io.set()
        self._shutdown.set()
        self.disconnect()
        self.scheduler.close(timeout=1.0)
        self.ticker_thread.join(timeout=0.3)''')
method('_hook_loop', '''    def _hook_loop(self) -> None:
        user32 = USER32
        owner = threading.current_thread()
        stop = self.stop_event
        thread_id = KERNEL32.GetCurrentThreadId()
        self.hook_thread_id = thread_id
        keyboard_proc = KeyboardProc(self._keyboard_callback)
        mouse_proc = MouseProc(self._mouse_callback)
        module = KERNEL32.GetModuleHandleW(None)
        keyboard_hook = user32.SetWindowsHookExW(
            WH_KEYBOARD_LL, ctypes.cast(keyboard_proc, ctypes.c_void_p), module, 0)
        mouse_hook = user32.SetWindowsHookExW(
            WH_MOUSE_LL, ctypes.cast(mouse_proc, ctypes.c_void_p), module, 0)
        self.keyboard_hook, self.mouse_hook = keyboard_hook, mouse_hook
        self.keyboard_proc, self.mouse_proc = keyboard_proc, mouse_proc
        if not keyboard_hook or not mouse_hook:
            self.hooks_failed = True
            self.log(f"安装 Windows 输入钩子失败（WinError {ctypes.get_last_error()}）")
            stop.set()
        else:
            self.log("Windows 输入钩子已安装（键盘 + 鼠标）")
        try:
            msg = wintypes.MSG()
            while not stop.is_set():
                result = user32.GetMessageW(ctypes.byref(msg), None, 0, 0)
                if result <= 0:
                    break
                user32.TranslateMessage(ctypes.byref(msg))
                user32.DispatchMessageW(ctypes.byref(msg))
        finally:
            # _unhook_all may already have removed these handles. Never touch
            # a replacement session's resources from an old thread's finally.
            if self.hook_thread is owner:
                if self.keyboard_hook == keyboard_hook and keyboard_hook:
                    user32.UnhookWindowsHookEx(keyboard_hook)
                    self.keyboard_hook = None
                if self.mouse_hook == mouse_hook and mouse_hook:
                    user32.UnhookWindowsHookEx(mouse_hook)
                    self.mouse_hook = None
                self.hook_thread_id = None''')
replace('        while not self.stop_event.is_set():\n            if user32.GetAsyncKeyState', '        stop = self.stop_event\n        while not stop.is_set():\n            if user32.GetAsyncKeyState')
method('panic_release', '''    def panic_release(self, reason: str) -> None:
        self.stop_event.set()
        self._unhook_all()
        self._release_inputs()
        self._suspended = True
        self.mode = "DISCONNECTED" if self._link_lost else "IDLE"
        if self.hook_thread_id:
            USER32.PostThreadMessageW(self.hook_thread_id, WM_QUIT, 0, 0)
        self.log(f"⛔ 已释放键鼠（{reason}），电脑输入恢复正常")''')
replace('                if "USB Mapper" in buffer.value and user32.IsWindowVisible(hwnd):\n                    found.append(int(hwnd))\n                    return False', '''                if buffer.value == self._mirror_title and user32.IsWindowVisible(hwnd):
                    pid = wintypes.DWORD()
                    user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
                    process = self.mirror_process
                    if process and process.poll() is None and pid.value == process.pid:
                        found.append(int(hwnd))
                        return False''')
replace('        return int(user32.GetForegroundWindow()) == self._mirror_hwnd', '        return user32.GetForegroundWindow() == self._mirror_hwnd')
method('_keyboard_callback', '''    def _keyboard_callback(self, n_code: int, w_param: int, l_param: int) -> int:
        with self._input_lock:
            return self._keyboard_event(n_code, w_param, l_param)

    def _keyboard_event(self, n_code: int, w_param: int, l_param: int) -> int:
        if n_code < 0:
            return self._call_next(self.keyboard_hook, n_code, w_param, l_param)
        data = ctypes.cast(l_param, ctypes.POINTER(KBDLLHOOKSTRUCT)).contents
        vk = int(data.vkCode)
        down = w_param in (WM_KEYDOWN, WM_SYSKEYDOWN)
        up = w_param in (WM_KEYUP, WM_SYSKEYUP)
        if not (down or up):
            return self._call_next(self.keyboard_hook, n_code, w_param, l_param)
        self._last_key_at = time.monotonic()
        first_down = down and vk not in self._physical_keys
        if down:
            self._physical_keys.add(vk)
        else:
            self._physical_keys.discard(vk)
        if vk in (0x11, 0x12, 0xA2, 0xA3, 0xA4, 0xA5, 0x10, 0xA0, 0xA1):
            if down:
                self._modifiers.add(vk)
            else:
                self._modifiers.discard(vk)
            self._mod_ctrl = bool(self._modifiers & {0x11, 0xA2, 0xA3})
            self._mod_alt = bool(self._modifiers & {0x12, 0xA4, 0xA5})
            self._mod_shift = bool(self._modifiers & {0x10, 0xA0, 0xA1})
        if down and (vk == PANIC_VK_ALT or (vk == PANIC_VK and self._mod_ctrl and self._mod_alt)):
            self.panic_release("F12" if vk == PANIC_VK_ALT else "Ctrl+Alt+Q")
            return 0
        name = VK_NAMES.get(vk, f"VK_{vk:02X}")
        if self.trace_keys:
            self.log(f"按键 vk=0x{vk:02X} name={name} {'↓' if down else '↑'} 绑定={bool(self.mapping.resolve_key(name))}")
        was_captured = vk in self._captured_keys
        # A captured UP is handled even if focus/mode changed before this event.
        if up and was_captured:
            self.mapping.key(name, False)
            self._captured_keys.discard(vk)
        allowed = self._sync_input_gate()
        if vk in PROTECTED_VK:
            return self._call_next(self.keyboard_hook, n_code, w_param, l_param)
        if vk == self._finger_hotkey:
            if first_down and allowed:
                self.toggle_finger_mode()
                self._captured_keys.add(vk)
            if allowed or was_captured:
                return 1 if self.capture_input else 0
        if allowed and not self.finger_mode and self.mapping.resolve_key(name):
            if first_down:
                self.mapping.key(name, True)
                self._captured_keys.add(vk)
                self._log_key_event(name, True)
            if self.capture_input and (vk in self._captured_keys or was_captured):
                return 1
        if was_captured and self.capture_input:
            return 1
        return self._call_next(self.keyboard_hook, n_code, w_param, l_param)''')
method('pointer_to_normalized', '''    def pointer_to_normalized(self, screen_x: int, screen_y: int) -> tuple[float, float] | None:
        geometry = self._mirror_client_geometry()
        transport = self.transport
        if not geometry or not transport or not transport.video_width or not transport.video_height:
            return None
        origin_x, origin_y, client_w, client_h = geometry
        return CoordinateMapper(transport.video_width, transport.video_height).client_to_normalized(
            screen_x - origin_x, screen_y - origin_y, client_w, client_h)''')
method('send_pointer_click', '''    def send_pointer_click(self, x: float, y: float) -> None:
        with self._input_lock:
            self.mapping.touch("down", 99, x, y)
            self.mapping.touch("up", 99, x, y)''')
replace('        if not transport or not transport.sock:\n            return False\n        try:\n            readable', '        if not transport or not transport.sock or transport.invalid or self.scheduler.failed:\n            return False\n        try:\n            readable')
replace('        self._monitor_stop.clear()\n        self._monitor = threading.Thread(\n            target=self._monitor_loop,', '        self._monitor_stop = threading.Event()\n        self._monitor = threading.Thread(\n            target=self._monitor_loop, args=(self._monitor_stop,),')
method('_monitor_loop', '''    def _monitor_loop(self, stop: threading.Event) -> None:
        last_check = 0.0
        while not stop.wait(0.05) and not self._shutdown.is_set():
            if self.hook_thread and self.hook_thread.is_alive():
                with self._input_lock:
                    self._sync_input_gate()
            if time.monotonic() - last_check < 0.5:
                continue
            last_check = time.monotonic()
            if self.transport and not self._transport_alive() and not self._link_lost:
                self._link_lost = True
                self.panic_release("USB 连接已断开")
            if self.mirror_started and (not self.mirror_process or self.mirror_process.poll() is not None):
                self.mirror_started = False
                self._mirror_hwnd = None
                self._link_lost = True
                self.panic_release("画面镜像已关闭")''')
method('toggle_finger_mode', '''    def toggle_finger_mode(self, on: bool | None = None) -> bool:
        with self._input_lock:
            self._release_inputs()
            self.finger_mode = (not self.finger_mode) if on is None else bool(on)
            self.mode = "FINGER" if self.finger_mode else "CAPTURING"
        self.log("手指模式：开（左键拖动，右键 BACK，中键 HOME）" if self.finger_mode else "手指模式：关")
        return self.finger_mode''')
method('_queue_touch', '''    def _queue_touch(self, action: str, pointer_id: int, x: float, y: float) -> None:
        self.mapping.touch(action, pointer_id, x, y)''')
replace('        if self.finger_mode:\n            if self._finger_down:', '        if not self._sync_input_gate():\n            return\n        if self.finger_mode:\n            if self._finger_down:')
replace('        self.mapping.mouse(dx, dy)\n        if self.look_lock:', '        if not self.profile.get("mouse", {}).get("look", True):\n            return\n        self.mapping.mouse(dx, dy)\n        if self.look_lock and self.mapping.look_active and self._mirror_is_foreground():')
replace('                user32.SetCursorPos(center[0], center[1])\n                self.last_mouse = center', '                if user32.SetCursorPos(center[0], center[1]):\n                    self.last_mouse = center')
replace('    def _mouse_callback(self, n_code: int, w_param: int, l_param: int) -> int:\n        if n_code >= 0:', '''    def _mouse_callback(self, n_code: int, w_param: int, l_param: int) -> int:
        with self._input_lock:
            return self._mouse_event(n_code, w_param, l_param)

    def _mouse_event(self, n_code: int, w_param: int, l_param: int) -> int:
        if n_code >= 0:''')
# Gate all mouse events. If a button UP was captured before suspension, release first.
replace('            point = (int(data.pt.x), int(data.pt.y))\n            if w_param', '''            point = (int(data.pt.x), int(data.pt.y))
            mouse_name = mouse_button_name(w_param, int(data.mouseData))
            was_captured = bool(mouse_name and mouse_name in self._captured_mouse)
            if mouse_name and not is_mouse_down(w_param) and was_captured:
                self.mapping.key(mouse_name, False)
                self._captured_mouse.discard(mouse_name)
            if not self._sync_input_gate():
                return self._call_next(self.mouse_hook, n_code, w_param, l_param)
            if w_param''')
replace('            if mouse_name and mouse_name in self.profile.get("bindings", {}):\n                self.mapping.key(mouse_name, is_mouse_down(w_param))', '            if mouse_name and not self.finger_mode and self.mapping.resolve_key(mouse_name):\n                if is_mouse_down(w_param):\n                    self.mapping.key(mouse_name, True)\n                    self._captured_mouse.add(mouse_name)')
p.write_text(s, encoding='utf-8')
print('controller core patched')
