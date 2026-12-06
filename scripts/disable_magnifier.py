import argparse
import os
import stat
from hashlib import sha256
from pathlib import Path
from tempfile import NamedTemporaryFile


ORIGINAL_NAME = b"Magnification.dll\0"
DISABLED_NAME = b"hb_no_mag.dll\0".ljust(len(ORIGINAL_NAME), b"\0")
BACKUP_SUFFIX = ".heybox-no-mag.original"
PROFILES = {
    "1bb88d61caf5de4d361cfdc43fea29c35d5f8ec4bf0f3b0dee16b3d358c3fcf5": (
        0xDE8830, "f4537a5a403bfa7aa961851622e1d4a5fa2728b56475937b6f043959097c88b8",
    ),
    "4a0e4374a2c11f2118acd9c5f01db9725f0c459e35d3fd64dddc611c3bae14a7": (
        0x2426BD0, "13655fd9274b77c47faf982652ad1764cfb33004d08aed60e58bc2d24a88b390",
    ),
}


def patch_magnification(*targets: str | Path) -> list[Path]:
    """Disable Magnifier in known SDKs; verify all backups before changing any target."""
    paths = dict.fromkeys(Path(target).resolve(strict=True) for target in targets)
    prepared = []
    for target in paths:
        data = target.read_bytes()
        digest = sha256(data).hexdigest()
        backup = target.with_name(target.name + BACKUP_SUFFIX)
        if digest not in PROFILES:
            if digest not in {patched for _, patched in PROFILES.values()} or not backup.is_file():
                raise ValueError(f"{target}: unsupported SDK or missing original backup ({digest})")
            original = sha256(backup.read_bytes()).hexdigest()
            if original not in PROFILES or PROFILES[original][1] != digest:
                raise ValueError(f"{backup}: backup hash mismatch")
            continue
        offset, expected = PROFILES[digest]
        end = offset + len(ORIGINAL_NAME)
        if data[offset:end] != ORIGINAL_NAME:
            raise ValueError(f"{target}: unexpected Magnifier loader name")
        patched = data[:offset] + DISABLED_NAME + data[end:]
        if sha256(patched).hexdigest() != expected:
            raise ValueError(f"{target}: patched hash mismatch")
        prepared.append((target, backup, digest, data, patched))

    for _, backup, digest, data, _ in prepared:
        try:
            with backup.open("xb") as stream:
                stream.write(data)
                stream.flush()
                os.fsync(stream.fileno())
        except FileExistsError:
            pass
        if sha256(backup.read_bytes()).hexdigest() != digest:
            raise ValueError(f"{backup}: backup hash mismatch")

    for target, _, digest, _, patched in prepared:
        if sha256(target.read_bytes()).hexdigest() != digest:
            raise ValueError(f"{target}: target changed during backup")
        replace_file(target, patched)
    return [target for target, *_ in prepared]


def replace_file(target: Path, data: bytes) -> None:
    mode = stat.S_IMODE(target.stat().st_mode)
    with NamedTemporaryFile(dir=target.parent, prefix=f".{target.name}.", delete=False) as stream:
        temporary = Path(stream.name)
        try:
            stream.write(data)
            os.fchmod(stream.fileno(), mode)
            stream.flush()
            os.fsync(stream.fileno())
            os.replace(temporary, target)
        finally:
            temporary.unlink(missing_ok=True)


def main() -> None:
    parser = argparse.ArgumentParser(description="Disable the dynamic Magnifier probe in verified Heybox x64 SDKs.")
    parser.add_argument("targets", nargs="+", type=Path, metavar="DLL")
    args = parser.parse_args()
    try:
        changed = patch_magnification(*args.targets)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
    for target in changed:
        print(f"Patched: {target}\nBackup:  {target}{BACKUP_SUFFIX}")
    if not changed:
        print("Already patched; original backups verified.")


if __name__ == "__main__":
    main()
