"""Regression checks for visible, correctly applied mirror configuration."""
import ast
from pathlib import Path
from types import SimpleNamespace
import unittest

from mirror_metrics import MirrorMetrics
from video_settings import VideoSettings


class VideoConfigurationTests(unittest.TestCase):
    def test_native_default_and_old_custom_configuration(self):
        args = VideoSettings().cli_args()
        self.assertNotIn('--max-size=1280', args)
        self.assertIn('--max-fps=60', args)
        self.assertIn('--video-bit-rate=32M', args)
        self.assertIn('--video-buffer=0', args)
        old = VideoSettings.from_dict(dict(max_size=0, max_fps=0, bitrate_mbps=4, low_latency=False))
        self.assertEqual(old.bitrate_mbps, 4)
        self.assertFalse(any(a.startswith('--max-') for a in old.cli_args()))
        self.assertFalse(any(a.startswith('--video-codec-options') for a in old.cli_args()))

    def test_real_metrics_are_not_overwritten_by_unrelated_lines(self):
        state = MirrorMetrics().update('INFO: Texture: 2336x1080')
        state = state.update('INFO: Renderer: direct3d').update("DEBUG: Using video encoder: 'OMX.qcom.video.encoder.avc'")
        state = state.update('INFO: 59.5 fps (+2 frames skipped)', now=10)
        self.assertEqual((state.width, state.height, state.fps, state.skipped), (2336, 1080, 59.5, 2))
        self.assertIn('2336×1080', state.summary(now=11))
        self.assertIn('暂无新样本', state.summary(now=14))
        self.assertEqual(state.update('DEBUG: irrelevant'), state)
        self.assertEqual(state.update('INFO: 60 fps', now=11).skipped, 0)
        self.assertEqual(MirrorMetrics().width, 0)

    def apply_method(self):
        tree = ast.parse(Path(__file__).with_name('controller.py').read_text(encoding='utf-8'))
        app = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == 'App')
        method = next(n for n in app.body if isinstance(n, ast.FunctionDef) and n.name == 'apply_video')
        scope = {}
        exec(compile(ast.Module(body=[method], type_ignores=[]), 'controller.apply_video', 'exec'), scope)
        return scope['apply_video']

    def fixture(self, *, ready=True, saved=True, busy=False):
        chosen = VideoSettings(max_size=1920, max_fps=60, bitrate_mbps=20, low_latency=False)
        calls = []
        mapper = SimpleNamespace(video_settings=chosen, transport=SimpleNamespace(ready=ready), restart_mirror=object())
        def save():
            calls.append('save')
            return saved
        app = SimpleNamespace(_busy=busy, _closing=False, mapper=mapper, _on_video_change=save,
                              log=lambda text: None, _run_io=lambda operation: calls.append(operation))
        return app, chosen, calls

    def test_apply_restarts_with_current_selection_without_reset(self):
        app, chosen, calls = self.fixture()
        self.apply_method()(app)
        self.assertIs(app.mapper.video_settings, chosen)
        self.assertEqual(calls, ['save', app.mapper.restart_mirror])

    def test_failed_save_busy_and_disconnected_never_restart(self):
        for kwargs, expected in ((dict(saved=False), ['save']), (dict(busy=True), []), (dict(ready=False), ['save'])):
            with self.subTest(kwargs=kwargs):
                app, chosen, calls = self.fixture(**kwargs)
                self.apply_method()(app)
                self.assertEqual(calls, expected)
                self.assertIs(app.mapper.video_settings, chosen)


if __name__ == '__main__':
    unittest.main()
