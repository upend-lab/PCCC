"""Behavior checks for edit conflicts, recovery and failed replacement."""
import json
import queue
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from editor import KeyEditor
from mapping import load_profile
from profile_sessions import ProfileSessions
from profile_store import ProfileConflictError, atomic_write_json, save_profile
from settings_store import SettingsStore
from controller import App


class ProfileWorkflowTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.path = self.root / 'profile.json'
        self.profile = load_profile(Path(__file__).parent / 'profiles' / 'default.json')
        save_profile(self.path, self.profile)
        self.sessions = ProfileSessions(self.path)

    def test_superseded_editor_cannot_overwrite_newer_save(self):
        old = self.sessions.new()
        current = self.sessions.new()
        self.sessions.save(current, {**self.profile, 'name': 'newer'})
        applied, destroyed = [], []
        editor = SimpleNamespace(
            profile={**self.profile, 'name': 'older'},
            persist=lambda value: self.sessions.save(old, value),
            on_save=applied.append, destroy=lambda: destroyed.append(True),
        )
        with patch('editor.messagebox.showerror') as error:
            KeyEditor.save(editor)
        error.assert_called_once()
        self.assertEqual(load_profile(self.path)['name'], 'newer')
        self.assertEqual(applied, [])
        self.assertEqual(destroyed, [])

    def test_external_change_rejected_and_preserved(self):
        session = self.sessions.new()
        save_profile(self.path, {**self.profile, 'name': 'external'})
        with self.assertRaises(ProfileConflictError):
            self.sessions.save(session, self.profile)
        self.assertEqual(load_profile(self.path)['name'], 'external')

    def test_reloading_same_path_invalidates_editor(self):
        session = self.sessions.new()
        self.sessions.activate(self.path)
        with self.assertRaises(ProfileConflictError):
            self.sessions.save(session, self.profile)

    def test_current_editor_saves_and_notifies(self):
        session = self.sessions.new()
        applied, destroyed = [], []
        editor = SimpleNamespace(
            profile={**self.profile, 'name': 'edited'},
            persist=lambda value: self.sessions.save(session, value),
            on_save=applied.append, destroy=lambda: destroyed.append(True),
        )
        KeyEditor.save(editor)
        self.assertEqual(applied[0]['name'], 'edited')
        self.assertEqual(destroyed, [True])

    def test_corrupt_settings_recover_without_losing_valid_backup(self):
        for broken in (b'{"video":', b'\xff\xfe', b'[]', b'{"video":{"max_fps":-1}}'):
            with self.subTest(broken=broken):
                path = self.root / 'settings.json'
                path.write_bytes(broken)
                backup = path.with_name('settings.json.bak')
                backup.write_bytes(b'{"serial":"previous"}')
                store = SettingsStore(path)
                with self.assertRaises(ValueError):
                    store.load()
                store.update(video={'max_fps': 60})
                self.assertEqual(json.loads(path.read_text())['video']['max_fps'], 60)
                self.assertEqual(backup.read_bytes(), b'{"serial":"previous"}')
                self.assertIn(broken, [p.read_bytes() for p in self.root.glob('settings.json.corrupt-*')])

    def test_valid_settings_merge_serial_and_video(self):
        path = self.root / 'settings.json'
        path.write_text('{"serial":"phone","extra":42}')
        store = SettingsStore(path)
        store.load()
        store.update(video={'max_fps': 120})
        store.update(serial='second')
        saved = json.loads(path.read_text())
        self.assertEqual(saved, {'serial': 'second', 'extra': 42, 'video': {'max_fps': 120}})

    def test_failed_corrupt_archive_keeps_original(self):
        path = self.root / 'settings.json'
        path.write_bytes(b'{broken')
        with patch('profile_store.os.replace', side_effect=PermissionError('denied')):
            with self.assertRaises(PermissionError):
                SettingsStore(path).update(serial='phone')
        self.assertEqual(path.read_bytes(), b'{broken')
        self.assertEqual(list(self.root.glob('*.tmp')), [])

    def test_strict_write_does_not_silently_recover(self):
        self.path.write_bytes(b'{broken')
        with self.assertRaises(ValueError):
            atomic_write_json(self.path, {'valid': True})
        self.assertEqual(self.path.read_bytes(), b'{broken')

    def test_connection_success_survives_settings_permission_failure(self):
        logs, results = [], []
        def cannot_save(**changes):
            raise PermissionError('read only')
        app = SimpleNamespace(
            _busy=False, device_var=SimpleNamespace(get=lambda: 'phone'),
            mapper=SimpleNamespace(connect=lambda: True, serial='phone'),
            _save_settings=cannot_save, log=logs.append,
            _run_io=lambda operation, done: results.append(operation()),
        )
        App.connect(app)
        self.assertEqual(results, [True])
        self.assertEqual(len(logs), 1)

    def test_result_callback_failure_does_not_stop_polling(self):
        results = queue.Queue()
        received, scheduled, logs = [], [], []
        def broken(result):
            raise ValueError('bad callback')
        results.put((broken, None, None))
        results.put((received.append, 'next', None))
        app = SimpleNamespace(
            _closing=False, _job_cancelled=False, _results=results,
            log=logs.append, _drain_results=lambda: None,
            root=SimpleNamespace(after=lambda *args: scheduled.append(args)),
        )
        App._drain_results(app)
        self.assertEqual(received, ['next'])
        self.assertEqual(len(logs), 1)
        self.assertEqual(len(scheduled), 1)


if __name__ == '__main__':
    unittest.main()
