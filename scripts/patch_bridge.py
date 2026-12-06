import argparse
import os
from dataclasses import dataclass
from hashlib import sha256
from pathlib import Path
from struct import pack_into, unpack_from

if __package__:
    from .disable_magnifier import BACKUP_SUFFIX as NO_MAG_BACKUP_SUFFIX
    from .disable_magnifier import PROFILES as NO_MAG_PROFILES
    from .disable_magnifier import replace_file
else:
    from disable_magnifier import BACKUP_SUFFIX as NO_MAG_BACKUP_SUFFIX
    from disable_magnifier import PROFILES as NO_MAG_PROFILES
    from disable_magnifier import replace_file


BACKUP_SUFFIX = ".heybox-bridge.original"
LEGACY_BACKUP_SUFFIX = ".heybox-gdiprobe.original"
LEGACY_NAME = b"gdiprobe.dll\0"
BRIDGE_NAME = b"bridge_windows.dll\0"
USER32_NAME = b"USER32.dll\0"


@dataclass(frozen=True)
class Profile:
    original: str
    rdata_header: int
    descriptor: int
    user32_rva: int
    legacy: str
    legacy_no_mag: str
    bridge: str
    bridge_no_mag: str


PROFILES = (
    Profile(
        "1bb88d61caf5de4d361cfdc43fea29c35d5f8ec4bf0f3b0dee16b3d358c3fcf5",
        0x1A8, 0xEAA9F9, 0xEB11F1,
        "2916bf0a385a61f065e0b881eb50dc52969c18612099b6ac780c00cb2430ac91",
        "4c7911a32d764d97db2785024691c5c4e83a438d57a1186c4b670f1469574159",
        "f78d0c0ed8d1e76eddddc5ab4e060810252f83476605d57cea00b76a09b79848",
        "927b5a626c03da80ef4e562881acd222739e6c3f3698fada79055b2234ff323a",
    ),
    Profile(
        "4a0e4374a2c11f2118acd9c5f01db9725f0c459e35d3fd64dddc611c3bae14a7",
        0x2E8, 0x2C5C5E8, 0x2C61376,
        "8396a0aae271971d7754ac4933477db2fa518ba1037a31466b1693de53f1da9b",
        "05a779c49cd077577f56b814f846d62ca40c8ea1b1872ee5965dbfd64570bd8b",
        "4a07faf2f979ff88aa0a301b5bc76d1ec5992952d49716cfa19aafc555c1e525",
        "6af5e90c0732104ab8264569909aeb3e7cff8a41118e74266c817eee2b3cc91f",
    ),
)
STATES = {
    digest: (profile, no_mag, import_name)
    for profile in PROFILES
    for digest, no_mag, import_name in (
        (profile.original, False, USER32_NAME),
        (NO_MAG_PROFILES[profile.original][1], True, USER32_NAME),
        (profile.legacy, False, LEGACY_NAME),
        (profile.legacy_no_mag, True, LEGACY_NAME),
        (profile.bridge, False, BRIDGE_NAME),
        (profile.bridge_no_mag, True, BRIDGE_NAME),
    )
}


def redirect_user32(data: bytes) -> bytes:
    """Patch a verified x64 SDK image in memory, preserving its no-mag state."""
    digest = sha256(data).hexdigest()
    if digest not in STATES:
        raise ValueError(f"unsupported SDK image ({digest})")
    profile, no_mag, import_name = STATES[digest]
    if import_name == BRIDGE_NAME:
        return data
    patched = rewrite_import(data, profile, import_name, BRIDGE_NAME)
    if sha256(patched).hexdigest() != (profile.bridge_no_mag if no_mag else profile.bridge):
        raise ValueError("bridge output hash mismatch")
    return patched


def rewrite_import(data: bytes, profile: Profile, current: bytes, replacement: bytes) -> bytes:
    pe_header, = unpack_from("<I", data, 0x3C)
    optional_header = pe_header + 24
    if data[pe_header:pe_header + 6] != b"PE\0\0\x64\x86" or unpack_from("<H", data, optional_header) != (0x20B,):
        raise ValueError("expected an AMD64 PE32+ image")

    section = profile.rdata_header
    virtual_size, section_rva, raw_size, raw_offset = unpack_from("<IIII", data, section + 8)
    flags, = unpack_from("<I", data, section + 36)
    if data[section:section + 8] != b".rdata\0\0" or flags != 0x40000040:
        raise ValueError("unexpected .rdata section")
    alignment, = unpack_from("<I", data, optional_header + 32)
    import_rva, import_size = unpack_from("<II", data, optional_header + 120)
    bound_import = unpack_from("<II", data, optional_header + 200)
    imports_offset = raw_offset + import_rva - section_rva
    descriptor = profile.descriptor
    if (not 0 <= import_rva - section_rva <= virtual_size - import_size
            or not imports_offset <= descriptor <= imports_offset + import_size - 20
            or (descriptor - imports_offset) % 20 or bound_import != (0, 0)):
        raise ValueError("unexpected ordinary import directory")

    timestamp, forwarder, name_rva = unpack_from("<III", data, descriptor + 4)
    name_delta = name_rva - section_rva
    name_offset = raw_offset + name_delta
    old_suffix = b"" if current == USER32_NAME else current
    new_suffix = b"" if replacement == USER32_NAME else replacement
    base_size = virtual_size - len(old_suffix)
    if (timestamp or forwarder or not 0 <= name_delta <= virtual_size - len(current)
            or name_rva != (section_rva + base_size if old_suffix else profile.user32_rva)
            or data[name_offset:name_offset + len(current)] != current):
        raise ValueError("unexpected USER32 import descriptor")

    slot = raw_offset + base_size
    new_size = base_size + len(new_suffix)
    slot_size = max(len(old_suffix), len(new_suffix))
    if (not alignment or new_size > raw_size or new_size > (base_size + alignment - 1) // alignment * alignment
            or data[slot:slot + slot_size] != old_suffix.ljust(slot_size, b"\0")):
        raise ValueError("no mapped space for bridge_windows.dll in .rdata padding")

    patched = bytearray(data)
    pack_into("<I", patched, section + 8, new_size)
    pack_into("<I", patched, descriptor + 12, section_rva + base_size if new_suffix else profile.user32_rva)
    patched[slot:slot + slot_size] = new_suffix.ljust(slot_size, b"\0")
    return bytes(patched)


def verify_backup(backup: Path, profile: Profile, *, no_mag: bool) -> None:
    if backup.is_symlink() or not backup.is_file():
        raise ValueError(f"{backup}: missing or non-regular backup")
    state = STATES.get(sha256(backup.read_bytes()).hexdigest())
    if state is None or state[0] != profile or (state[1] if no_mag else state[2] != USER32_NAME):
        raise ValueError(f"{backup}: backup hash mismatch")


def patch_bridge(*targets: str | Path) -> list[Path]:
    """Patch verified DLL copies, returning the paths changed after preflighting all backups.

    Bridge backups contain the same SDK before import redirection. A legacy
    redirect is reversed for the backup while keeping the no-mag state.
    """
    paths = {}
    for target in map(Path, targets):
        if target.is_symlink():
            raise ValueError(f"{target}: expected a DLL copy, not a symlink")
        paths[target.resolve(strict=True)] = None
    prepared = []
    for target in paths:
        if not target.is_file() or target.name.endswith((BACKUP_SUFFIX, LEGACY_BACKUP_SUFFIX, NO_MAG_BACKUP_SUFFIX)):
            raise ValueError(f"{target}: expected a DLL copy, not a backup")
        data = target.read_bytes()
        digest = sha256(data).hexdigest()
        if digest not in STATES:
            raise ValueError(f"{target}: unsupported SDK image ({digest})")
        profile, no_mag, import_name = STATES[digest]
        mag_backup = target.with_name(target.name + NO_MAG_BACKUP_SUFFIX)
        if mag_backup.exists() or mag_backup.is_symlink():
            verify_backup(mag_backup, profile, no_mag=True)
        backup = target.with_name(target.name + BACKUP_SUFFIX)
        if import_name == BRIDGE_NAME or backup.exists() or backup.is_symlink():
            verify_backup(backup, profile, no_mag=False)
        if import_name != BRIDGE_NAME:
            baseline = data if import_name == USER32_NAME else rewrite_import(data, profile, import_name, USER32_NAME)
            expected = NO_MAG_PROFILES[profile.original][1] if no_mag else profile.original
            if sha256(baseline).hexdigest() != expected:
                raise ValueError(f"{target}: reconstructed backup hash mismatch")
            prepared.append((target, backup, profile, digest, baseline, redirect_user32(data)))

    for _, backup, profile, _, data, _ in prepared:
        try:
            with backup.open("xb") as stream:
                stream.write(data)
                stream.flush()
                os.fsync(stream.fileno())
        except FileExistsError:
            pass
        verify_backup(backup, profile, no_mag=False)

    for target, _, _, digest, _, _ in prepared:
        if sha256(target.read_bytes()).hexdigest() != digest:
            raise ValueError(f"{target}: target changed during backup")
    for target, _, _, _, _, patched in prepared:
        replace_file(target, patched)
    return [target for target, *_ in prepared]


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Redirect ordinary USER32.dll imports in verified Heybox x64 SDK copies to bridge_windows.dll.",
        epilog="Edits copies in place and keeps a verified backup. Does not install bridge_windows.dll.",
    )
    parser.add_argument("targets", nargs="+", type=Path, metavar="DLL_COPY")
    args = parser.parse_args()
    try:
        changed = patch_bridge(*args.targets)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
    for target in changed:
        print(f"Patched: {target}\nBackup:  {target}{BACKUP_SUFFIX}")
    if not changed:
        print("Already patched; bridge backups verified.")


if __name__ == "__main__":
    main()
