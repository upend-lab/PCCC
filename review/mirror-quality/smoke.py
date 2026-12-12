"""Exercise actual Tk controls without connecting a device or capturing input."""
import json
import os
from pathlib import Path

root_dir = Path(__file__).resolve().parents[2]
os.environ['USBMAPPER_DATA_DIR'] = str(root_dir / 'review' / 'mirror-quality' / 'smoke-data')
import tkinter as tk
import controller

root = tk.Tk()
app = controller.App(root, root_dir / 'profiles' / 'default.json')
root.update()
app.video_preset_var.set('原生清晰 · 60帧')
app._select_video_preset()
root.update()
assert app.mapper.video_settings.to_dict() == dict(max_size=0, max_fps=60, bitrate_mbps=32, low_latency=True)
app.apply_video()  # Disconnected: save only, no device interaction.
assert json.loads(app.settings_path.read_text(encoding='utf-8'))['video']['bitrate_mbps'] == 32
app._poll_state()
assert '镜像未运行' in app.video_runtime_var.get()
app.close()
root.mainloop()
print('Tk smoke OK: native preset, current-selection apply, runtime display, orderly close')
