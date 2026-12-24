"""Time the start of the game with more mods. Usage: scale.py build | run ROUNDS VARIANT... | restore

`build` makes test mods in out/scale from MUStressTest.pak (generated on this PC, 160,000 stats and 100,000 templates):
`stats` has the stats only, `templates` the same stats and all templates, so the difference between the two is the
templates. `paks` is PAKS tiny paks that are installed but not enabled. `none` adds nothing.

`run` alternates all of them with all variants (see ab.py) and puts the mod list, the Mods folder and the game folder
back at the end, also after errors. `restore` does that after a crash of this script.
"""

import json
import pathlib
import re
import shutil
import statistics
import struct
import subprocess
import sys
import uuid
import zlib

import ab
import lz4.block
import run

GAME = pathlib.Path.home() / "AppData/Local/Larian Studios/Baldur's Gate 3"
MODS = GAME / "Mods"
SETTINGS = GAME / "PlayerProfiles/Public/modsettings.lsx"
SOURCE = MODS / "MUStressTest.pak"
SCALE = run.OUT / "scale"
SAVED = SCALE / "modsettings.lsx.saved"
PREFIX = "ZZ_LoadScale"
SPACE = uuid.UUID("5d0f1a3e-7f0b-4c52-9a39-3a4b7d1c9e10")
PAKS = 750
CASES = ("none", "stats", "templates", "paks")


def read_pak(path):
    with path.open("rb") as file:
        magic, version, offset = struct.unpack("<4sIQ", file.read(16))
        assert (magic, version) == (b"LSPK", 18)
        file.seek(offset)
        count, size = struct.unpack("<II", file.read(8))
        table = lz4.block.decompress(file.read(size), uncompressed_size=count * 272)
        files = {}
        for at in range(0, count * 272, 272):
            low, high, part, flags, size, _ = struct.unpack_from("<IHBBII", table, at + 256)
            assert (part, flags & 15) == (0, 1), "expected zlib and one part"
            file.seek(low | high << 32)
            files[table[at : at + 256].split(b"\0")[0].decode()] = zlib.decompress(file.read(size))
    return files


def write_pak(path, files):
    table = b""
    with path.open("wb") as out:
        out.write(bytes(40))
        for name, data in files.items():
            packed = zlib.compress(data, 6)
            at = out.tell()
            table += struct.pack("<256sIHBBII", name.encode(), at & 0xFFFFFFFF, at >> 32, 0, 17, len(packed), len(data))
            out.write(packed)
        offset = out.tell()
        packed = lz4.block.compress(table, store_size=False)
        out.write(struct.pack("<II", len(files), len(packed)) + packed)
        out.seek(0)
        out.write(struct.pack("<4sIQIBB16sH", b"LSPK", 18, offset, len(packed) + 8, 0, 0, bytes(16), 1))


def identity(name):
    return str(uuid.uuid5(SPACE, name))


def rename(files, name):
    """The same mod under another name, folder and id."""
    result = {}
    for path, data in files.items():
        if path.endswith("meta.lsx"):
            text = data.decode("utf-8-sig").replace("MUStressTest", name)
            data = re.sub(r'(id="UUID" type="FixedString" value=")[^"]+', rf"\g<1>{identity(name)}", text, count=1).encode()
        result[path.replace("MUStressTest", name)] = data
    return result


def build():
    SCALE.mkdir(parents=True, exist_ok=True)
    source = read_pak(SOURCE)
    parts = {
        "stats": [path for path in source if "RootTemplates" not in path],
        "templates": list(source),
        "paks": [path for path in source if path.endswith("meta.lsx")],
    }
    for case, paths in parts.items():
        folder = SCALE / case
        folder.mkdir(exist_ok=True)
        for number in range(PAKS if case == "paks" else 1):
            name = f"{PREFIX}_{case}_{number:04}"
            files = rename({path: source[path] for path in paths}, name)
            write_pak(folder / f"{name}.pak", files)
            assert read_pak(folder / f"{name}.pak") == files
        print(case, len(list(folder.iterdir())), "paks")


def with_mod(text, name):
    """The mod list with one more mod at the end."""
    entry = (
        '            <node id="ModuleShortDesc">\n'
        f'              <attribute id="Folder" type="LSString" value="{name}" />\n'
        '              <attribute id="MD5" type="LSString" value="" />\n'
        f'              <attribute id="Name" type="LSString" value="{name}" />\n'
        '              <attribute id="PublishHandle" type="uint64" value="0" />\n'
        f'              <attribute id="UUID" type="guid" value="{identity(name)}" />\n'
        '              <attribute id="Version64" type="int64" value="36169534507319296" />\n'
        "            </node>\n"
    )
    at = text.rindex("</node>", 0, text.rindex("</children>", 0, text.rindex("</children>"))) + len("</node>")
    at = text.index("\n", at) + 1
    return text[:at] + entry + text[at:]


def restore(mods=MODS, settings=SETTINGS):
    if SAVED.exists():
        shutil.copy2(SAVED, settings)
        assert settings.read_bytes() == SAVED.read_bytes()
    for pak in mods.glob(f"{PREFIX}_*.pak"):
        pak.unlink()
    SAVED.unlink(missing_ok=True)


def select(case, mods=MODS, settings=SETTINGS):
    """Installs one case. The untouched mod list must be in SAVED."""
    for pak in mods.glob(f"{PREFIX}_*.pak"):
        pak.unlink()
    text = SAVED.read_bytes().decode("utf-8").replace("\r\n", "\n")
    if case != "none":
        for pak in (SCALE / case).iterdir():
            shutil.copy2(pak, mods / pak.name)
        if case != "paks":
            text = with_mod(text, f"{PREFIX}_{case}_0000")
    settings.write_bytes(SAVED.read_bytes() if case in ("none", "paks") else text.encode())


def main():
    if sys.argv[1] == "build":
        return build()
    assert not run.games(), "a game is running"
    if sys.argv[1] == "restore":
        restore()
        return ab.restore()
    rounds, variants = int(sys.argv[2]), sys.argv[3:]
    assert not SAVED.exists(), "a saved mod list is left over; run restore first"
    rows = {}
    try:
        shutil.copy2(SETTINGS, SAVED)
        ab.install()
        for number in range(rounds):
            for case in CASES if number % 2 == 0 else CASES[::-1]:
                for variant in variants if number % 2 == 0 else variants[::-1]:
                    assert not run.games(), "someone else started the game"
                    select(case)
                    ab.select(variant)
                    label = f"{case}|{variant}"
                    command = [sys.executable, str(pathlib.Path(__file__).parent / "run.py"), label, "--hold", "1"]
                    subprocess.run(command, check=False, stdout=subprocess.DEVNULL)
                    row = json.loads((run.OUT / "runs.jsonl").read_text(encoding="utf-8").splitlines()[-1])
                    assert row["label"] == label, "the run failed"
                    print(case, variants.index(variant), row.get("menu"), row.get("error"), flush=True)
                    rows.setdefault((case, variants.index(variant)), []).append(row)
    finally:
        restore()
        ab.restore()
        print("restored", flush=True)
        for (case, variant), mine in sorted(rows.items()):
            menu = sorted(row["menu"] for row in mine if "menu" in row)
            if menu:
                print(f"{case:10} variant {variant}: median {statistics.median(menu):.2f} s, all {menu}")
    return None


if __name__ == "__main__":
    main()
