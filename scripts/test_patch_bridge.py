import os
import unittest
from hashlib import sha256
from pathlib import Path
from shutil import copyfile
from struct import unpack_from
from tempfile import TemporaryDirectory

from scripts.disable_magnifier import BACKUP_SUFFIX as NO_MAG_BACKUP_SUFFIX
from scripts.disable_magnifier import patch_magnification
from scripts.patch_bridge import (
    BACKUP_SUFFIX, BRIDGE_NAME, LEGACY_NAME, STATES, USER32_NAME, patch_bridge, redirect_user32, rewrite_import,
)


FIXTURES = os.environ.get("HEYBOX_SDK_FIXTURES")
SDK_NAMES = ("liteav.dll", "VolcEngineRTC.dll")


class PatchTest(unittest.TestCase):
    def test_unknown_image(self):
        with self.assertRaisesRegex(ValueError, "unsupported SDK image"):
            redirect_user32(b"MZ")


@unittest.skipUnless(FIXTURES, "set HEYBOX_SDK_FIXTURES to a directory containing both no-mag original backups")
class SDKPatchTest(unittest.TestCase):
    def copy_sdk(self, directory: str, name: str) -> Path:
        target = Path(directory) / name
        copyfile(Path(FIXTURES) / (name + NO_MAG_BACKUP_SUFFIX), target)
        return target

    def test_redirect_and_reapply_with_or_without_no_mag(self):
        for name in SDK_NAMES:
            for no_mag in (False, True):
                with self.subTest(name=name, no_mag=no_mag), TemporaryDirectory() as directory:
                    target = self.copy_sdk(directory, name)
                    if no_mag:
                        patch_magnification(target)
                    before = target.read_bytes()
                    self.assertEqual(patch_bridge(target), [target])
                    after = target.read_bytes()
                    self.assertEqual(Path(str(target) + BACKUP_SUFFIX).read_bytes(), before)
                    self.assertEqual(redirect_user32(after), after)
                    self.assertEqual(patch_bridge(target), [])
                    self.assert_only_import_redirected(before, after)

    def assert_only_import_redirected(self, before: bytes, after: bytes) -> None:
        pe, = unpack_from("<I", before, 0x3C)
        count = unpack_from("<H", before, pe + 6)[0]
        optional_size = unpack_from("<H", before, pe + 20)[0]
        table = pe + 24 + optional_size
        section = next(header for header in range(table, table + 40 * count, 40) if before[header:header + 8] == b".rdata\0\0")
        virtual_size, rva, _, raw = unpack_from("<4I", before, section + 8)
        import_rva, import_size = unpack_from("<2I", before, pe + 24 + 120)
        imports = raw + import_rva - rva
        expected = bytearray(after)
        changes = []
        for descriptor in range(imports, imports + import_size, 20):
            name_field = descriptor + 12
            old_name = raw + unpack_from("<I", before, name_field)[0] - rva
            if before[old_name:old_name + len(USER32_NAME)] == USER32_NAME:
                changes.append(name_field)
        self.assertEqual(len(changes), 1)
        name_field = changes[0]
        self.assertEqual(unpack_from("<I", after, name_field)[0], rva + virtual_size)
        self.assertEqual(unpack_from("<I", after, section + 8)[0], virtual_size + len(BRIDGE_NAME))
        slot = raw + virtual_size
        self.assertEqual(after[slot:slot + len(BRIDGE_NAME)], BRIDGE_NAME)
        for offset, size in ((name_field, 4), (section + 8, 4), (slot, len(BRIDGE_NAME))):
            expected[offset:offset + size] = before[offset:offset + size]
        self.assertEqual(expected, before)

    def test_preflight_rejects_wrong_sdk_backup_before_writing(self):
        with TemporaryDirectory() as directory:
            first, second = (self.copy_sdk(directory, name) for name in SDK_NAMES)
            before = first.read_bytes()
            copyfile(first, Path(str(second) + BACKUP_SUFFIX))
            with self.assertRaisesRegex(ValueError, "backup hash mismatch"):
                patch_bridge(first, second)
            self.assertEqual(first.read_bytes(), before)
            self.assertFalse(Path(str(first) + BACKUP_SUFFIX).exists())

    def test_missing_backup_rejected_but_pristine_baseline_accepted(self):
        with TemporaryDirectory() as directory:
            target = self.copy_sdk(directory, SDK_NAMES[0])
            pristine = target.read_bytes()
            patch_magnification(target)
            target.write_bytes(redirect_user32(target.read_bytes()))
            with self.assertRaisesRegex(ValueError, "missing or non-regular backup"):
                patch_bridge(target)
            Path(str(target) + BACKUP_SUFFIX).write_bytes(pristine)
            self.assertEqual(patch_bridge(target), [])
            Path(str(target) + NO_MAG_BACKUP_SUFFIX).write_bytes(b"invalid")
            with self.assertRaisesRegex(ValueError, "backup hash mismatch"):
                patch_bridge(target)

    def test_migrate_legacy_probe_preserving_no_mag(self):
        for name in SDK_NAMES:
            for no_mag in (False, True):
                with self.subTest(name=name, no_mag=no_mag), TemporaryDirectory() as directory:
                    target = self.copy_sdk(directory, name)
                    if no_mag:
                        patch_magnification(target)
                    baseline = target.read_bytes()
                    profile, _, _ = STATES[sha256(baseline).hexdigest()]
                    legacy = rewrite_import(baseline, profile, USER32_NAME, LEGACY_NAME)
                    self.assertEqual(sha256(legacy).hexdigest(), profile.legacy_no_mag if no_mag else profile.legacy)
                    target.write_bytes(legacy)
                    self.assertEqual(patch_bridge(target), [target])
                    self.assertEqual(target.read_bytes(), redirect_user32(baseline))
                    self.assertEqual(Path(str(target) + BACKUP_SUFFIX).read_bytes(), baseline)


if __name__ == "__main__":
    unittest.main()
