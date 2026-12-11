from pathlib import Path
p=Path(__file__).resolve().parents[2]/'controller.py'
s=p.read_text(encoding='utf-8')
def r(a,b):
 global s
 assert a in s,a[:100]
 s=s.replace(a,b,1)
r('        self.mapping = MappingEngine(profile, self._emit_touch)\n', '        self._pending_touch_batch: list | None = None\n        self.mapping = MappingEngine(profile, self._emit_touch)\n')
r('        self.scheduler.submit_touch(action, pointer_id, x, y)\n', '''        if self._pending_touch_batch is not None:
            self._pending_touch_batch.append((action, pointer_id, x, y))
        else:
            self.scheduler.submit_touch(action, pointer_id, x, y)

    def _mapping_call(self, operation, *args) -> None:
        with self._input_lock:
            events = []
            self._pending_touch_batch = events
            try:
                operation(*args)
            finally:
                self._pending_touch_batch = None
            if events:
                self.scheduler.submit_batch(events)

    def _map_key(self, name: str, down: bool) -> None:
        self._mapping_call(self.mapping.key, name, down)
''')
s=s.replace('self.mapping.key(name, False)', 'self._map_key(name, False)')
s=s.replace('self.mapping.key(name, True)', 'self._map_key(name, True)')
s=s.replace('self.mapping.key(mouse_name, False)', 'self._map_key(mouse_name, False)')
s=s.replace('self.mapping.key(mouse_name, True)', 'self._map_key(mouse_name, True)')
r('            self.mapping.release_all()\n', '            self._mapping_call(self.mapping.release_all)\n')
r('            self.mapping.touch("down", 99, x, y)\n            self.mapping.touch("up", 99, x, y)', '''            def click():
                self.mapping.touch("down", 99, x, y)
                self.mapping.touch("up", 99, x, y)
            self._mapping_call(click)''')
# A stopped hook thread may still own its Win32 message queue: don't report a fresh start.
r('        if self.hook_thread and self.hook_thread.is_alive():\n            return True\n', '''        if self.hook_thread and self.hook_thread.is_alive():
            if self.stop_event.is_set():
                self.log("上一轮钩子仍在退出，请稍后再开始")
                return False
            return True
''')
r('        if self.hooks_failed:\n            self.hook_thread = None\n            return False', '        if self.hooks_failed or not self.keyboard_hook or not self.mouse_hook:\n            self.stop_hooks()\n            return False')
# Raw tests/diagnostics can also call _hook_loop directly; preserve owner identity.
r('        owner = threading.current_thread()\n        stop = self.stop_event', '        owner = threading.current_thread()\n        stop = self.stop_event')
# screenshot cancellation with binary communicate
start=s.index('            result = subprocess.run(',s.index('    def screenshot_png('))
end=s.index('        except (OSError, subprocess.SubprocessError) as exc:',start)
s=s[:start]+'''            process = subprocess.Popen(
                [self.adb, "-s", self.serial, "exec-out", "screencap", "-p"],
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=adb_env(),
            )
            deadline = time.monotonic() + 20
            while True:
                if self._cancel_io.is_set() or self._shutdown.is_set():
                    process.kill()
                    process.communicate()
                    return None
                try:
                    stdout, stderr = process.communicate(timeout=0.1)
                    result = subprocess.CompletedProcess(process.args, process.returncode, stdout, stderr)
                    break
                except subprocess.TimeoutExpired:
                    if time.monotonic() >= deadline:
                        process.kill()
                        process.communicate()
                        raise
'''+s[end:]
# prevent background worker process termination before cleanup on root.destroy
r('target=self._io_worker, name="usbmapper-io", daemon=True', 'target=self._io_worker, name="usbmapper-io", daemon=False')
# serializable immutable snapshot in App/editor is handled by profile compiler thaw helper
r('        self.profile = load_profile(profile_path)\n        self.mapper', '        self.profile = load_profile(profile_path)\n        self.mapper')
# App test key check must not poll sockets in hook callback; only inspect session flags.
r('        if not self.transport or not self._transport_alive():\n            self.log("还没就绪：请先连接 Android")', '        if not self.transport or not self.transport.sock or self.transport.invalid:\n            self.log("还没就绪：请先连接 Android")')
p.write_text(s,encoding='utf-8')
print('batch admission and cancellation integrated')
