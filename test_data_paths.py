"""Regression checks for the Windows release's persistent data directory."""
from __future__ import annotations

from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from data_paths import prepare_data_dir


class DataDirectoryTests(unittest.TestCase):
    def setUp(self):
        temporary_root = Path(__file__).resolve().parent / ".build" / "tests"
        temporary_root.mkdir(parents=True, exist_ok=True)
        self.temporary = tempfile.TemporaryDirectory(dir=temporary_root)
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name).resolve()
        self.app = self.root / "release"
        self.local = self.root / "Local"
        self.roaming = self.root / "Roaming"
        self.env = {"LOCALAPPDATA": str(self.local), "APPDATA": str(self.roaming)}

    def prepare(self, **kwargs):
        return prepare_data_dir(self.app, frozen=True, environ=self.env, **kwargs)

    def test_prefer_local_and_preserve_existing_settings(self):
        expected = self.local / "pccv1"
        expected.mkdir(parents=True)
        settings = expected / "settings.json"
        settings.write_text('{"serial":"keep"}', encoding="utf-8")
        self.assertEqual(self.prepare(), expected)
        self.assertEqual(settings.read_text(encoding="utf-8"), '{"serial":"keep"}')
        self.assertEqual(set(expected.iterdir()), {settings, expected / "profiles", expected / "adb-tmp"})

    def test_access_denied_during_mkdir_uses_portable(self):
        original = Path.mkdir
        def mkdir(path, *args, **kwargs):
            if path == self.local / "pccv1":
                raise PermissionError(13, "Access is denied", str(path))
            return original(path, *args, **kwargs)
        with patch.object(Path, "mkdir", mkdir):
            self.assertEqual(self.prepare(), self.app / "user-data")

    def test_existing_directory_without_file_write_access_uses_portable(self):
        (self.local / "pccv1").mkdir(parents=True)
        original = tempfile.TemporaryFile
        def temporary_file(*args, **kwargs):
            if kwargs.get("dir") == self.local / "pccv1":
                raise PermissionError(13, "Access is denied")
            return original(*args, **kwargs)
        with patch("data_paths.tempfile.TemporaryFile", side_effect=temporary_file):
            self.assertEqual(self.prepare(), self.app / "user-data")

    def test_blocked_profiles_directory_uses_portable(self):
        data = self.local / "pccv1"
        data.mkdir(parents=True)
        (data / "profiles").write_text("not a directory", encoding="utf-8")
        self.assertEqual(self.prepare(), self.app / "user-data")

    def test_read_only_release_falls_back_to_roaming(self):
        self.local.write_text("blocked", encoding="utf-8")
        self.app.write_text("blocked", encoding="utf-8")
        self.assertEqual(self.prepare(), self.roaming / "pccv1")

    def test_explicit_directory_is_used(self):
        expected = self.root / "custom"
        self.env["USBMAPPER_DATA_DIR"] = str(expected)
        self.assertEqual(self.prepare(), expected)

    def test_explicit_directory_errors_do_not_silently_switch_profiles(self):
        configured = self.root / "blocked"
        configured.write_text("blocked", encoding="utf-8")
        self.env["USBMAPPER_DATA_DIR"] = str(configured)
        with self.assertRaisesRegex(OSError, "USBMAPPER_DATA_DIR"):
            self.prepare()
        self.assertFalse((self.app / "user-data").exists())

    def test_all_candidates_fail_with_actionable_paths(self):
        for path in (self.local, self.app, self.roaming):
            path.write_text("blocked", encoding="utf-8")
        with self.assertRaises(OSError) as result:
            self.prepare()
        for path in (self.local / "pccv1", self.app / "user-data", self.roaming / "pccv1"):
            self.assertIn(str(path), str(result.exception))

    def test_source_run_keeps_project_data(self):
        self.assertEqual(prepare_data_dir(self.app, frozen=False, environ=self.env), self.app / "user-data")


if __name__ == "__main__":
    unittest.main()
