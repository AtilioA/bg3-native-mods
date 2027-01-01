"""Package the current build or verify a player/source ZIP pair against this checkout."""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tempfile
import tomllib
import zipfile
from pathlib import Path

import pefile

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"
PACKAGE = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]
SHARED = ("README.md", "LICENSE", f"{PACKAGE['name']}.ini")
BAD_CRT_PREFIXES = ("vcruntime", "api-ms-win-crt", "msvcp", "ucrtbase")
LOCAL_PATH = re.compile(rb"(?i)(?:[a-z]:[\\/](?:users|modding|git)[\\/]|[\\]users[\\]|desktop[\\]|appdata[\\]|[a-z]:[\\/][^\x00]{1,180}\.pdb)")
# The log line and the exported entry point of src/hot.rs
DEBUG_MARKERS = ["debug-tools enabled", "hot_start"]


def check_privacy(data: bytes, label: str) -> None:
    user = os.environ.get("USERNAME", "").strip()
    for text in (data, data.decode("utf-16le", "ignore").encode(), data[1:].decode("utf-16le", "ignore").encode()):
        if LOCAL_PATH.search(text) or (len(user) >= 3 and re.search(rb"(?i)[\\/]" + re.escape(user.encode()) + rb"[\\/]", text)):
            raise ValueError(f"{label}: leaked local path or username")


def check_dll(data: bytes, label: str, *, debug: bool, markers: list[str]) -> None:
    pe = pefile.PE(data=data)
    if not pe.is_dll() or pe.FILE_HEADER.Machine != 0x8664 or pe.OPTIONAL_HEADER.Magic != 0x20B:
        raise ValueError(f"{label}: expected an x64 Windows DLL")
    for table in ("DIRECTORY_ENTRY_IMPORT", "DIRECTORY_ENTRY_DELAY_IMPORT"):
        for entry in getattr(pe, table, []):
            if entry.dll.decode("latin1").lower().startswith(BAD_CRT_PREFIXES):
                raise ValueError(f"{label}: dynamic CRT import {entry.dll!r}; build with +crt-static")
    check_privacy(data, label)
    for marker in markers:
        present = marker.encode() in data or marker.encode("utf-16le") in data
        if present != debug:
            state = "missing from debug" if debug else "present in player"
            raise ValueError(f"{label}: marker {marker!r} {state} DLL")


def check_zip(path: Path, files: dict[str, Path], markers: list[str]) -> None:
    with zipfile.ZipFile(path) as archive:
        names = archive.namelist()
        if len(set(names)) != len(names):
            raise ValueError(f"{path.name}: duplicate ZIP entry")
        if difference := files.keys() ^ set(names):
            raise ValueError(f"{path.name}: missing or unexpected entries: {sorted(difference)}")
        for name, file in files.items():
            data = archive.read(name)  # Checks CRC on every entry.
            if file.suffix.lower() == ".dll":
                check_dll(data, name, debug=False, markers=markers)
            else:
                check_privacy(data, name)
            if data != file.read_bytes():
                raise ValueError(f"{path.name}: {name} differs from {file.name} in this build")
    print(f"Verified {path.name}: {len(files)} files, {path.stat().st_size:,} bytes")


def write_zip(path: Path, files: dict[str, Path]) -> None:
    with zipfile.ZipFile(path, "w") as archive:
        for name, file in sorted(files.items()):
            # ZipInfo defaults to a fixed timestamp, independent of source mtimes.
            archive.writestr(zipfile.ZipInfo(name), file.read_bytes(), compress_type=zipfile.ZIP_DEFLATED)


def source_files() -> list[str]:
    sources = [
        *SHARED, "Cargo.toml", "Cargo.lock", ".cargo/config.toml", ".gitignore", "rustfmt.toml", "clippy.toml", "rust-toolchain.toml",
        "build.ps1", "release.ps1", "reload.ps1", "verify.ps1", "tools/verify_release.py", "tools/addresses.py", "tools/patterns.py",
        "tools/check_architecture.py", "tools/check_coverage.py", "tools/add_core.py",
    ]
    if (ROOT / "core").exists():
        sources.append("core/Cargo.toml")
    if (ROOT / "core/tests/small.gts").exists():
        sources.append("core/tests/small.gts")
    for folder in ("src", "core/src"):
        sources.extend(file.relative_to(ROOT).as_posix() for file in (ROOT / folder).rglob("*.rs"))
    return sources


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--package", action="store_true", help="Build ZIPs in dist and test source rebuild")
    parser.add_argument("--player-zip", type=Path)
    parser.add_argument("--src-zip", type=Path)
    parser.add_argument("--debug-dll", type=Path)
    parser.add_argument("--debug-marker", action="append", default=[], help="Marker expected only in debug DLL")
    parser.add_argument("--check-build", type=Path, help="Optional build check script")
    parser.add_argument("--exe", type=Path, help="Executable passed to --check-build")
    args = parser.parse_args()
    if args.package and (args.player_zip or args.src_zip):
        parser.error("choose --package or an existing --player-zip and --src-zip pair")
    if not args.package and not (args.player_zip and args.src_zip):
        parser.error("provide --package or both --player-zip and --src-zip")

    name = PACKAGE["name"]
    root = f"{name}-{PACKAGE['version']}"
    mods = "bin/NativeMods"
    player = {
        f"{mods}/{name}.dll": DIST / f"{name}.dll",
        f"{mods}/{name}.ini": ROOT / f"{name}.ini",
        f"{mods}/{name}/LICENSE": ROOT / "LICENSE",
        f"{mods}/{name}/README.md": ROOT / "README.md",
    }
    source = {f"{root}/{file}": ROOT / file for file in source_files()}

    markers = args.debug_marker or DEBUG_MARKERS
    if args.debug_dll or args.package:
        debug = args.debug_dll or DIST / f"{name}_debug.dll"
        check_dll(debug.read_bytes(), debug.name, debug=True, markers=markers)
    if args.check_build:
        if not args.exe:
            parser.error("--exe is required with --check-build")
        subprocess.run([sys.executable, str(args.check_build), str(args.exe)], check=True)

    if not args.package:
        check_zip(args.player_zip, player, markers)
        check_zip(args.src_zip, source, markers)
        return

    player_zip, src_zip = DIST / f"{root}.zip", DIST / f"{root}-src.zip"
    write_zip(player_zip, player)
    write_zip(src_zip, source)
    check_zip(player_zip, player, markers)
    check_zip(src_zip, source, markers)
    with tempfile.TemporaryDirectory(dir=DIST) as temp:
        with zipfile.ZipFile(src_zip) as archive:
            archive.extractall(temp)
        # A fresh target directory: the rebuild must not reuse or replace the DLL that was checked.
        subprocess.run(
            ["cargo", "build", "--release", "--locked", "--all-targets"], cwd=Path(temp) / root, check=True,
            env=dict(os.environ, CARGO_TARGET_DIR=str(Path(temp).resolve() / "target")),
        )
        for path in (player_zip, src_zip):
            print(f"Published locally: {path.relative_to(ROOT)}")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, zipfile.BadZipFile, pefile.PEFormatError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"VERIFY FAILED: {error}") from None
