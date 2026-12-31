"""Runs the tests with coverage. Fails if no test runs a function that the game can call, unless a comment says why.

The comment goes above the function: `// untested: <what prevents a test>`. It is the last resort, for a function that no test can run,
such as `DllMain`. Missing game objects are no reason: tests can make them. The same file in every mod.
"""

import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path.cwd()
HOOK = re.compile(r'^\s*(?:pub(?:\([^)]*\))? )?(?:unsafe )?extern "(?:system|C)" fn (\w+)')
REASON = re.compile(r"^\s*// untested: \S")


def cargo(*args: str, **env: str) -> list[dict]:
    result = subprocess.run(["cargo", *args], stdout=subprocess.PIPE, text=True, encoding="utf-8", env=os.environ | env)
    if result.returncode:
        sys.exit(f"cargo {args[0]} failed")
    return [json.loads(line) for line in result.stdout.splitlines() if line.startswith("{")]


def hooks(path: Path) -> list[tuple[int, str, bool]]:
    """Line, name and whether there is a reason, for each function outside the test modules."""
    lines = path.read_text(encoding="utf-8").splitlines()
    found = []
    skip = None
    for index, line in enumerate(lines):
        indent = len(line) - len(line.lstrip())
        if skip is not None:
            if line.strip() == "}" and indent == skip:
                skip = None
            continue
        if line.strip() == "#[cfg(test)]":
            item = next((n for n in lines[index + 1 :] if not n.lstrip().startswith("#")), "")
            if re.match(r"\s*mod \w+ \{", item):
                skip = indent
            continue
        if match := HOOK.match(line):
            above = index - 1
            while above >= 0 and lines[above].lstrip().startswith(("#", "//")) and not REASON.match(lines[above]):
                above -= 1
            found.append((index + 1, match[1], above >= 0 and bool(REASON.match(lines[above]))))
    return found


def test_files() -> set[Path]:
    """Files of `#[cfg(test)] mod name;`."""
    files = set()
    for path in (ROOT / "src").rglob("*.rs"):
        folder = path.parent if path.name in ("lib.rs", "mod.rs") else path.with_suffix("")
        text = path.read_text(encoding="utf-8")
        for name in re.findall(r"#\[cfg\(test\)\]\n(?:\s*#\[.*\]\n)*\s*mod (\w+);", text):
            files.add(folder / f"{name}.rs")
    return files


def main() -> None:
    sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
    tools = next(Path(sysroot).glob("lib/rustlib/*/bin/llvm-cov.exe"), None)
    if not tools:
        sys.exit("Coverage needs: rustup component add llvm-tools")
    target = Path(cargo("metadata", "--format-version=1", "--no-deps", "--locked")[0]["target_directory"], "cov")
    build = {
        "CARGO_TARGET_DIR": str(target),
        "RUSTFLAGS": "-Cinstrument-coverage -Ctarget-feature=+crt-static",
        "LLVM_PROFILE_FILE": str(target / "build-%p.profraw"),
    }
    messages = cargo("test", "--workspace", "--locked", "--lib", "--no-run", "--message-format=json", **build)
    tests = [message["executable"] for message in messages if message.get("executable")]
    with tempfile.TemporaryDirectory() as folder:
        for test in tests:
            env = os.environ | {"LLVM_PROFILE_FILE": str(Path(folder, "%p-%m.profraw"))}
            result = subprocess.run([test, "-q"], cwd=ROOT, env=env, capture_output=True, text=True, errors="replace")
            if result.returncode:
                sys.exit(result.stdout + result.stderr)
        data = Path(folder, "all.profdata")
        raw = list(map(str, Path(folder).glob("*.profraw")))
        subprocess.run([tools.with_name("llvm-profdata.exe"), "merge", "-sparse", "-o", data, *raw], check=True)
        objects = [part for test in tests[1:] for part in ("-object", test)]
        report = json.loads(
            subprocess.check_output([tools, "export", f"-instr-profile={data}", tests[0], *objects], encoding="utf-8")
        )

    runs: dict[tuple[Path, int], int] = {}
    for function in report["data"][0]["functions"]:
        place = (Path(function["filenames"][0]), function["regions"][0][0])
        runs[place] = max(runs.get(place, 0), function["count"])
    shared = {ROOT / "src/hot.rs", ROOT / "src/fake_game.rs"} | test_files()
    problems = []
    tested = excused = 0
    for path in sorted((ROOT / "src").rglob("*.rs")):
        if path in shared:
            continue
        for line, name, reason in hooks(path):
            ran = runs.get((path, line), 0) > 0
            tested += ran
            excused += reason and not ran
            where = f"{path.relative_to(ROOT).as_posix()}:{line}: {name}"
            if not ran and not reason:
                problems.append(f"{where} is never run. Test it with src/fake_game.rs and objects made by the test. Last resort: `// untested: <what prevents a test>`")
            if ran and reason:
                problems.append(f"{where} is run by a test. Remove `// untested:`")
    print(*problems, sep="\n", end="\n" if problems else "")
    print(f"Hooks run by tests: {tested}; with a reason: {excused}; without either: {len(problems)}")
    sys.exit(bool(problems))


if __name__ == "__main__":
    main()
