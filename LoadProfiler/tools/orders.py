"""Time the start and a load with whole load orders. Usage: orders.py ROUNDS CASE,... SAVE|- VARIANT... | restore

Cases: `minimal` (no mods, no Script Extender, of the native mods only IGMMDisabler; the Mods folder is empty), `current` (as it is),
`heavy` (ORDER) and `heavier` (the same and EXTRA). Every change is noted in out/orders before it is made. All of it is
undone at the end, also after errors, and by `restore` after a crash of this script.
"""

import contextlib
import json
import os
import pathlib
import re
import shutil
import statistics
import struct
import subprocess
import sys
import time
import zlib

import ab
import lz4.block
import run
import zstandard

GAME = run.PAKS.parent
ORDER = run.MODS.with_name("modsettings.lsx.before-stress-mod.bak")
FOLDER = run.OUT / "orders"
SAVED, NOTES = FOLDER / "modsettings.lsx.saved", FOLDER / "notes.json"
HOME = pathlib.Path.home()
VORTEX = HOME / "AppData/Roaming/Vortex/baldursgate3/mods"
ELSEWHERE = [  # mods of ORDER that are not in the Mods folder
    run.OUT / "Race CC Universal Automatic Patcher (UAP).pak",
    GAME / "Mods-disabled/eotb-uap-local-test.pak",
    VORTEX / "AV Item Shipment Framework-8295-1-3-0-1713392851/AV Item Shipment Framework.pak",
]
EXTRA = """Auto Apply Companion Presets (CPF)|AutoLockpicking|auto-set-slot-visibility|Auto Use Soap|BG3Painel
ContainerLootControl|Dynamic Camp Supply Cost|Head VFX Universal Automatic Patcher (UAP)|LessGore
level-up-random-choices|Fallen_Mark_As_Read|Party Dice Skins|Party Weight Redistribution|PreemptivelyLabelContainers
Slots_5d109bfd-c3f4-53c1-c1de-9e318e6d4c36|Smart Autosaving|Smart Equipment Manager|TradeWithWithers
TrueConsequencesAntiSavescum|VendorStockControl|WotDWccWingAnimation|VTChecker"""
EXTRA_ELSEWHERE = [
    VORTEX / "Tag Framework-6545-1-2-2-3-1754443106/TagFramework.pak",
    run.OUT / "LargerDamageHealTextHigh.pak",
]
# Not IGMMDisabler: without it the game installs mods from mod.io in the empty folder.
NATIVE = ("DWrite.dll", "NativeMods", "FasterKeyboardAndControllerUISwitching.asi", "LooseOverPak.asi")
INSTALLED = run.OUT / "mods-the-game-installed"
PARKED = ".parked-by-orders"


def meta(pak):
    """Folder, name, UUID and version in the meta.lsx of a mod."""
    with pak.open("rb") as file:
        _, _, offset = struct.unpack("<4sIQ", file.read(16))
        file.seek(offset)
        count, size = struct.unpack("<II", file.read(8))
        table = lz4.block.decompress(file.read(size), uncompressed_size=count * 272)
        for at in range(0, count * 272, 272):
            if re.fullmatch(rb"Mods/[^/]+/meta\.lsx", table[at : at + 256].split(b"\0")[0]):
                low, high, _, flags, size, full = struct.unpack_from("<IHBBII", table, at + 256)
                file.seek(low | high << 32)
                data = file.read(size)
                kind = flags & 15
                if kind == 1:
                    data = zlib.decompress(data)
                elif kind == 2:
                    data = lz4.block.decompress(data, uncompressed_size=full)
                elif kind == 3:
                    data = zstandard.decompress(data, max_output_size=full)
                text = data.decode("utf-8-sig")
                info = text[text.index('id="ModuleInfo"') :]
                return {key: re.search(rf'id="{key}"[^>]*?value="([^"]*)"', info)[1] for key in ("Folder", "Name", "UUID")}
    raise ValueError(f"no meta.lsx in {pak}")


def with_mods(text, paks):
    """The mod list with more mods at the end; those already in it are left out."""
    entries = ""
    for mod in map(meta, paks):
        if mod["UUID"] not in text:
            entries += (
                '            <node id="ModuleShortDesc">\n'
                f'              <attribute id="Folder" type="LSString" value="{mod["Folder"]}" />\n'
                '              <attribute id="MD5" type="LSString" value="" />\n'
                f'              <attribute id="Name" type="LSString" value="{mod["Name"]}" />\n'
                '              <attribute id="PublishHandle" type="uint64" value="0" />\n'
                f'              <attribute id="UUID" type="guid" value="{mod["UUID"]}" />\n'
                '              <attribute id="Version64" type="int64" value="36028797018963968" />\n'
                "            </node>\n"
            )
    at = text.rindex("</node>", 0, text.rindex("</children>", 0, text.rindex("</children>"))) + len("</node>")
    at = text.index("\n", at) + 1
    return text[:at] + entries + text[at:]


def only_the_game(text):
    """The mod list with the first entry only, which is the game itself."""
    nodes = re.findall(r'[ \t]*<node id="ModuleShortDesc">.*?</node>[ \t]*\n', text, re.DOTALL)
    assert 'value="GustavX"' in nodes[0]
    for node in nodes[1:]:
        text = text.replace(node, "", 1)
    return text


def note(notes):
    NOTES.write_text(json.dumps(notes), encoding="utf-8")


def undo():
    """Back to the state before `select`."""
    notes = json.loads(NOTES.read_text(encoding="utf-8")) if NOTES.exists() else {}
    for path in notes.get("copied", []):
        pathlib.Path(path).unlink(missing_ok=True)
    for path in map(pathlib.Path, notes.get("parked", [])):
        parked = path.with_name(path.name + PARKED)
        if parked.exists():
            if path == run.PAKS and path.exists():
                for file in path.iterdir():  # ours; the game may have put something there
                    INSTALLED.mkdir(exist_ok=True)
                    shutil.move(file, INSTALLED / file.name)
                path.rmdir()
            for attempt in range(20):  # Windows can keep a DLL locked for a moment after the game is gone
                try:
                    os.rename(parked, path)
                    break
                except PermissionError:
                    if attempt == 19:
                        raise
                    time.sleep(0.5)
    if SAVED.exists():
        shutil.copy2(SAVED, run.MODS)
    NOTES.unlink(missing_ok=True)


def select(case):
    """Installs one case. The untouched mod list must be in SAVED."""
    undo()
    text = SAVED.read_text(encoding="utf-8")
    if case == "minimal":
        parked = [run.PAKS, *(run.BIN / name for name in NATIVE)]
        parked = [path for path in parked if path.exists()]
        assert not any(path.with_name(path.name + PARKED).exists() for path in parked)
        note({"parked": [str(path) for path in parked]})
        for path in parked:
            os.rename(path, path.with_name(path.name + PARKED))
        run.PAKS.mkdir()
        text = only_the_game(text)
    elif case.startswith("heav"):
        more = ELSEWHERE + (EXTRA_ELSEWHERE if case == "heavier" else [])
        new = [(source, run.PAKS / source.name) for source in more if not (run.PAKS / source.name).exists()]
        note({"copied": [str(target) for _, target in new]})
        for source, target in new:
            shutil.copy2(source, target)
        text = ORDER.read_text(encoding="utf-8")
        if case == "heavier":
            names = EXTRA.replace("\n", "|").split("|")
            text = with_mods(text, [run.PAKS / f"{name}.pak" for name in names] + [run.PAKS / p.name for p in EXTRA_ELSEWHERE])
    else:
        assert case == "current"
    run.MODS.write_text(text, encoding="utf-8")


def finish():
    undo()
    if SAVED.exists():
        assert run.MODS.read_bytes() == SAVED.read_bytes()
        SAVED.unlink()
    ab.restore()
    print("restored", flush=True)


def main():
    assert not run.games(), "a game is running"
    if sys.argv[1] == "restore":
        return finish()
    rounds, cases, save, variants = int(sys.argv[1]), sys.argv[2].split(","), sys.argv[3], sys.argv[4:]
    assert not SAVED.exists(), "a saved mod list is left over; run restore first"
    FOLDER.mkdir(parents=True, exist_ok=True)
    rows = {}
    switches = ",".join(f"{k}={v}" for k, v in re.findall(r"(?m)^(\w+)\s*=\s*(\S+)", ab.SWITCHES.read_text(encoding="ascii")))
    try:
        shutil.copy2(run.MODS, SAVED)
        ab.install()
        for number in range(rounds):
            for case in cases if number % 2 == 0 else cases[::-1]:
                for variant in variants if number % 2 == 0 else variants[::-1]:
                    assert not run.games(), "someone else started the game"
                    select(case)
                    ab.select("off" if variant == "off" else switches + ("" if variant == "on" else f",{variant}"))
                    label = f"order {case}|{variant}"
                    command = [sys.executable, str(pathlib.Path(__file__).parent / "run.py"), label, "--hold", "1"]
                    subprocess.run(command + (["--save", save] if save != "-" else []), check=False, stdout=subprocess.DEVNULL)
                    row = json.loads((run.OUT / "runs.jsonl").read_text(encoding="utf-8").splitlines()[-1])
                    assert row["label"] == label, "the run failed"
                    left = run.MODS.read_text(encoding="utf-8").count('id="ModuleShortDesc"')
                    print(case, variant, row.get("menu"), row.get("load"), row["mods"], left, row.get("error"), flush=True)
                    rows.setdefault((case, variant), []).append(row)
    finally:
        finish()
        for (case, variant), mine in rows.items():
            for key in ("menu", "load"):
                with contextlib.suppress(statistics.StatisticsError):
                    values = sorted(row[key] for row in mine if key in row)
                    print(f"{case:8} {variant:4} {key}: median {statistics.median(values):.2f} s, all {values}")
    return None


if __name__ == "__main__":
    main()
