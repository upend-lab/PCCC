from pathlib import Path
p = Path(__file__).resolve().parents[2] / 'controller.py'
s = p.read_text(encoding='utf-8')

def replace(old, new):
    global s
    if old not in s:
        raise RuntimeError('Missing: ' + old[:100])
    s = s.replace(old, new, 1)

def method(name, text):
    global s
    start = s.index('    def ' + name + '(', s.index('class App:'))
    end = s.find('\n    def ', start + 1)
    if end < 0:
        end = s.index('\n\ndef run_diagnose', start)
    s = s[:start] + text.rstrip() + '\n' + s[end:]

replace('DEFAULT_PROFILE = APP_DIR / "profiles" / "default.json"', 'DEFAULT_PROFILE = APP_DIR / "profiles" / "default.json"\nDATA_DIR = Path(os.environ.get("USBMAPPER_DATA_DIR", str(APP_DIR / "user-data")))')
replace('ADB_TMP = APP_DIR / ".adb-tmp"', 'ADB_TMP = DATA_DIR / "adb-tmp"')
replace('        self._suspended = True\n        self.mode', '        self._suspended = True\n        self._geometry_pending = False\n        self.mode')
replace('                            self._suspended = True\n                            self._release_inputs()', '                            self._geometry_pending = True\n                            self._suspended = True\n                            self._release_inputs()')
replace('                                self._suspended = False\n                                self.last_mouse', '                                self._geometry_pending = False\n                                self._suspended = True\n                                self.last_mouse')
replace('        allowed = (not self.stop_event.is_set() and not self._link_lost', '        allowed = (not self.stop_event.is_set() and not self._link_lost and not self._geometry_pending')
replace('            self._link_lost = False\n            self.mode', '            self._link_lost = False\n            self._geometry_pending = False\n            self.mode')
# Inject device discovery for an explicit, stable selection.
pos = s.index('    def _restart_adb_server(')
s = s[:pos] + '''    def list_devices(self) -> list[str]:
        result = self.run_adb(["devices"], serial=False)
        if not result or result.returncode:
            return []
        self.devices = sorted(line.split()[0] for line in result.stdout.splitlines()[1:]
                              if len(line.split()) >= 2 and line.split()[1] == "device")
        return list(self.devices)

''' + s[pos:]
a = s.index('        self.log_queue:', s.index('class App:'))
b = s.index('        self.profile_path = profile_path', a)
s = s[:a] + '''        DATA_DIR.mkdir(parents=True, exist_ok=True)
        self._closing = False
        self._busy = False
        self._job_cancelled = False
        self._io_queue: queue.Queue = queue.Queue()
        self._results: queue.Queue = queue.Queue()
        self.log_queue: queue.Queue[str] = queue.Queue(maxsize=4000)
        self.log_path = DATA_DIR / "controller.log"
        self._logger = logging.getLogger(f"usbmapper.{id(self)}")
        self._logger.setLevel(logging.INFO)
        self._logger.propagate = False
        handler = RotatingFileHandler(self.log_path, maxBytes=2_000_000, backupCount=3, encoding="utf-8")
        handler.setFormatter(logging.Formatter("%(asctime)s %(message)s", "%Y-%m-%d %H:%M:%S"))
        self._logger.addHandler(handler)
        self._disk_logs: queue.Queue[str | None] = queue.Queue(maxsize=4000)
        self._log_thread = threading.Thread(target=self._write_logs, name="usbmapper-log", daemon=True)
        self._log_thread.start()
        # Keep bundled templates pristine; first use creates a writable user copy.
        if profile_path.resolve().parent == (APP_DIR / "profiles").resolve():
            user_profile = DATA_DIR / "profiles" / profile_path.name
            user_profile.parent.mkdir(parents=True, exist_ok=True)
            if not user_profile.exists():
                shutil.copy2(profile_path, user_profile)
            profile_path = user_profile
''' + s[b:]
replace('        self.mapper.capture_input = not passthrough', '''        self.mapper.capture_input = not passthrough
        self.settings_path = DATA_DIR / "settings.json"
        try:
            settings = json.loads(self.settings_path.read_text(encoding="utf-8"))
            self.mapper.preferred_serial = settings.get("serial")
        except (OSError, ValueError, AttributeError):
            pass
        self._io_thread = threading.Thread(target=self._io_worker, name="usbmapper-io", daemon=True)
        self._io_thread.start()''')
replace('        self.root.after(100, self._drain_log)', '        self.root.after(100, self._drain_log)\n        self.root.after(50, self._drain_results)')
replace('        if mapper._link_lost and not capturing:', '        if self._closing:\n            return\n        if self._busy:\n            self.status.set("后台处理中，界面可继续操作；可取消当前操作")\n        elif mapper._link_lost and not capturing:')
replace('self.status.set(f"捕获中（已发送 {mapper.sent_events} 个事件）：F12 / Ctrl+Alt+Q 退出")', 'self.status.set(f"{mapper.mode} · 已发送 {mapper.sent_events} · 队列最老 {mapper.scheduler.oldest_age * 1000:.1f}ms · 合并 {mapper.scheduler.coalesced_events} · F12 退出")')
replace('        buttons = ttk.Frame(frame)', '''        devices = ttk.Frame(frame)
        devices.pack(fill=tk.X, pady=(0, 8))
        ttk.Label(devices, text="设备：").pack(side=tk.LEFT)
        self.device_var = tk.StringVar(value=self.mapper.preferred_serial or "")
        self.device_combo = ttk.Combobox(devices, textvariable=self.device_var, state="readonly", width=28)
        self.device_combo.pack(side=tk.LEFT, padx=(0, 6))
        ttk.Button(devices, text="刷新设备", command=self.refresh_devices).pack(side=tk.LEFT)
        ttk.Button(devices, text="取消操作", command=self.cancel_io).pack(side=tk.LEFT, padx=6)
        buttons = ttk.Frame(frame)''')
method('log', '''    def log(self, text: str) -> None:
        for target in (self.log_queue, self._disk_logs):
            try:
                target.put_nowait(text)
            except queue.Full:
                pass

    def _write_logs(self) -> None:
        while True:
            text = self._disk_logs.get()
            if text is None:
                break
            self._logger.info(text)
        for handler in list(self._logger.handlers):
            handler.close()
            self._logger.removeHandler(handler)

    def _io_worker(self) -> None:
        while True:
            task = self._io_queue.get()
            if task is None:
                self.mapper.shutdown()
                self._disk_logs.put(None)
                return
            operation, done = task
            try:
                result, error = operation(), None
            except Exception as exc:
                result, error = None, exc
            self._results.put((done, result, error))

    def _run_io(self, operation, done=None) -> None:
        if self._busy or self._closing:
            self.log("已有后台操作正在执行，请等待或取消")
            return
        self._busy = True
        self._job_cancelled = False
        self.mapper._cancel_io.clear()
        self._io_queue.put((operation, done))

    def _drain_results(self) -> None:
        if self._closing:
            return
        try:
            while True:
                done, result, error = self._results.get_nowait()
                self._busy = False
                if error:
                    self.log(f"后台操作失败：{error}")
                elif done and not self._job_cancelled:
                    done(result)
        except queue.Empty:
            pass
        self.root.after(50, self._drain_results)

    def cancel_io(self) -> None:
        if self._busy:
            self._job_cancelled = True
            self.mapper._cancel_io.set()
            self.mapper.panic_release("已取消后台操作")
            self.log("已发出取消请求，正在回收当前操作")

    def refresh_devices(self) -> None:
        def completed(devices):
            self.device_combo.configure(values=devices)
            selected = self.device_var.get()
            if selected not in devices:
                self.device_var.set(devices[0] if len(devices) == 1 else "")
            self.log("在线设备：" + (", ".join(devices) or "无"))
        self._run_io(self.mapper.list_devices, completed)''')
replace('            while True:\n                line = self.log_queue.get_nowait()', '            for _ in range(200):\n                line = self.log_queue.get_nowait()')
replace('                self.log_text.see(tk.END)', '                if int(self.log_text.index("end-1c").split(".")[0]) > 1500:\n                    self.log_text.delete("1.0", "200.0")\n                self.log_text.see(tk.END)')
method('connect', '''    def connect(self) -> None:
        if self._busy:
            return
        self.mapper.preferred_serial = self.device_var.get() or None
        def completed(ok):
            self.device_combo.configure(values=self.mapper.devices)
            if ok:
                self.device_var.set(self.mapper.serial)
                self.status.set(f"已连接：{self.mapper.serial}")
                from profile_store import atomic_write_json
                atomic_write_json(self.settings_path, {"serial": self.mapper.serial})
        self._run_io(self.mapper.connect, completed)''')
method('start_mirror', '''    def start_mirror(self) -> None:
        self._run_io(self.mapper.start_mirror)''')
method('start_hooks', '''    def start_hooks(self) -> None:
        self._run_io(self.mapper.start_hooks)''')
# Stop should unhook immediately; joins and socket drains run in the worker.
method('emergency', '''    def emergency(self) -> None:
        self.mapper.panic_release("界面紧急停止")
        self.status.set("已紧急停止：键鼠已交还电脑")''')
method('stop', '''    def stop(self) -> None:
        self.mapper.panic_release("停止捕获")
        if not self._busy:
            self._run_io(self.mapper.stop_hooks)
        self.status.set("已暂停键鼠捕获")''')
method('open_editor', '''    def open_editor(self) -> None:
        def capture():
            self.mapper.stop_hooks()
            self.mapper.mode = "EDITING"
            return self.mapper.screenshot_png()
        def completed(png):
            if not png:
                return
            from editor import KeyEditor
            def saved(profile):
                self.mapper.set_profile(profile)
                self.profile = self.mapper.profile
                self.log(f"键位已保存并重新加载：{self.profile_path}")
            KeyEditor(self.root, self.profile, self.profile_path, png, on_save=saved)
        self._run_io(capture, completed)''')
replace('    def open_profile(self) -> None:\n        path', '    def open_profile(self) -> None:\n        if self._busy:\n            return\n        path')
method('close', '''    def close(self) -> None:
        if self._closing:
            return
        self._closing = True
        self.mapper._cancel_io.set()
        self.mapper.panic_release("退出控制器")
        self._io_queue.put(None)
        self.root.destroy()''')
p.write_text(s, encoding='utf-8')
print('asynchronous UI patched')
