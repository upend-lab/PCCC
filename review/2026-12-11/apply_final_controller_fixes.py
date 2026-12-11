from pathlib import Path
p=Path(__file__).resolve().parents[2]/'controller.py'
s=p.read_text(encoding='utf-8')
def r(a,b):
 global s
 assert a in s, a[:100]
 s=s.replace(a,b,1)
# Pixel coordinates reported by low-level hooks and window geometry must agree.
pos=s.index('\ndef main() -> None:')
s=s[:pos]+'''
def enable_dpi_awareness() -> None:
    try:
        setter = USER32.SetProcessDpiAwarenessContext
        setter.argtypes = [ctypes.c_void_p]
        setter.restype = wintypes.BOOL
        if setter(ctypes.c_void_p(-4)):  # PER_MONITOR_AWARE_V2
            return
    except (AttributeError, OSError):
        pass
    try:
        USER32.SetProcessDPIAware()
    except (AttributeError, OSError):
        pass

''' +s[pos:]
r('    try:\n        root = tk.Tk()\n        App(root, args.profile, passthrough=args.passthrough)', '    try:\n        enable_dpi_awareness()\n        root = tk.Tk()\n        App(root, args.profile, passthrough=args.passthrough)')
# Run settings fsync in the serial I/O worker as part of the connect transaction.
r('''        def completed(ok):
            self.device_combo.configure(values=self.mapper.devices)
            if ok:
                self.device_var.set(self.mapper.serial)
                self.status.set(f"已连接：{self.mapper.serial}")
                from profile_store import atomic_write_json
                atomic_write_json(self.settings_path, {"serial": self.mapper.serial})
        self._run_io(self.mapper.connect, completed)''','''        def operation():
            ok = self.mapper.connect()
            if ok:
                from profile_store import atomic_write_json
                atomic_write_json(self.settings_path, {"serial": self.mapper.serial})
            return ok
        def completed(ok):
            self.device_combo.configure(values=self.mapper.devices)
            if ok:
                self.device_var.set(self.mapper.serial)
                self.status.set(f"已连接：{self.mapper.serial}")
        self._run_io(operation, completed)''')
r('''        try:
            profile = load_profile(Path(path))
            self.profile = profile
            self.profile_path = Path(path)
            self.mapper.set_profile(profile)
            self.log("已加载配置：" + path)
        except (OSError, ValueError, TypeError) as exc:
            messagebox.showerror("配置错误", str(exc))''','''        def operation():
            profile = load_profile(Path(path))
            self.mapper.set_profile(profile)
            return profile
        def completed(profile):
            self.profile = profile
            self.profile_path = Path(path)
            self.log("已加载配置：" + path)
        self._run_io(operation, completed)''')
# Start non-daemon I/O only after UI construction succeeds.
r('        self._io_thread.start()\n        self.status', '        self.status')
r('        self._build_ui()\n        self.root.after', '        self._build_ui()\n        self._io_thread.start()\n        self.root.after')
# Generic SHIFT hotkeys have left/right physical events as well as generic VK_SHIFT.
r('    def _keyboard_callback(', '''    def _is_finger_hotkey(self, vk: int) -> bool:
        return vk == self._finger_hotkey or (self._finger_hotkey == 0x10 and vk in (0xA0, 0xA1))

    def _keyboard_callback(''')
r('''        if vk == self._finger_hotkey:
            if first_down and allowed:
                self.toggle_finger_mode()
                self._captured_keys.add(vk)
            if allowed or was_captured:
                return 1 if self.capture_input else 0''','''        if self._is_finger_hotkey(vk):
            other_hotkey_down = any(key != vk and self._is_finger_hotkey(key) for key in self._physical_keys)
            if first_down and allowed:
                if not other_hotkey_down:
                    self.toggle_finger_mode()
                self._captured_keys.add(vk)
            if allowed or was_captured:
                return 1 if self.capture_input else self._call_next(self.keyboard_hook, n_code, w_param, l_param)''')
p.write_text(s,encoding='utf-8')
print('DPI and asynchronous persistence integrated')
