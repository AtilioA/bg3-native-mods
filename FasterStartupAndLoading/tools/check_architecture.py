"""Check the structure rules that the compiler and Clippy cannot. Every message says how to fix the problem.

This file, check_coverage.py, src/hot.rs and src/fake_game.rs (optional) are the same in every mod. Change them in the template, then copy them.
Settings of one mod go to its root Cargo.toml:

    [workspace.metadata.architecture]
    entry = "DllMain"  # only for a loader that calls no export, such as me3
    keep-in-dll = { "src/x.rs" = "why this pure module stays in the DLL crate" }
    [workspace.metadata.architecture.dependencies]
    my_mod = ["windows-sys"]
"""

import json
import re
import subprocess
import sys
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve()
TEMPLATE = Path.home() / "Git" / "rust-native-mod-template"
LINTS = {
    "rust": {"unsafe_op_in_unsafe_fn": "deny", "missing_docs": "deny", "unreachable_pub": "deny", "unused": "deny"},
    "clippy": {
        "all": "deny", "pedantic": "deny", "undocumented_unsafe_blocks": "deny", "disallowed_methods": "deny",
        "allow_attributes_without_reason": "deny", "unwrap_used": "deny", "expect_used": "deny", "panic": "deny",
        "indexing_slicing": "deny", "arithmetic_side_effects": "deny",
    },
}
BANNED = {"windows_sys::Win32::System::Memory::VirtualProtect", "std::mem::transmute"}
SAFE = ("config.rs", "log.rs")
GENERATED = ("patterns.rs", "signatures.rs", "addresses.rs")
# Only these know that there is more than one build of the game.
BUILDS = ("lib.rs", "game.rs", "image.rs", "locate.rs", "hot.rs")
LAST_RESORT = (
    "Last resort: if no refactoring can satisfy this rule, for example because the game owns the data, write `// {}: <what prevents it>` "
    "directly above the statement. Effort is no reason."
)
FORBID = "#![forbid(unsafe_code)]"
TEST_MODULE = r"#\[cfg\(test\)\]\s*(?:#\[[^\n]*\]\s*)*mod "
# Steps in which threads depend on each other. A plain `fetch_add` counter or a lock around one map does not.
SHARED = r"\.(?:fetch_sub|fetch_update|try_update|compare_exchange(?:_weak)?|notify_one|notify_all)\("
INIT_EXPORT = r'#\[unsafe\(no_mangle\)\]\s*(?:pub(?:\([^)]*\))?\s+)?(?:unsafe\s+)?extern\s+"C"\s+fn\s+Init\s*\('
KEYWORDS = {"if", "while", "for", "match", "loop", "return"}


def read(path: Path) -> str:
    return path.read_text(encoding="utf-8").replace("\r\n", "\n")


def code(path: Path) -> str:
    """The file without comments and unit tests."""
    text = re.sub(r"//.*", "", read(path))
    return re.split(TEST_MODULE + r"\w+\s*\{", text)[0]


def function_body(text: str, name: str) -> str | None:
    """The code between the braces of `fn name`, without nested braces counted twice."""
    match = re.search(rf"\bfn\s+{name}\s*\(", text)
    if not match:
        return None
    brace = text.find("{", match.end())
    if brace < 0:
        return None
    depth = 0
    for index in range(brace, len(text)):
        if text[index] == "{":
            depth += 1
        elif text[index] == "}":
            depth -= 1
            if depth == 0:
                return text[brace + 1 : index]
    return None


def unexplained(path: Path, pattern: str, tag: str) -> str | None:
    """The first match without a `// <tag>: <reason>` directly above its statement. A reason never covers the rest of the file."""
    text, lines = code(path), read(path).splitlines()
    for match in re.finditer(pattern, text):
        above = text.count("\n", 0, match.start()) - 1
        while above >= 0 and not re.search(r"^\s*//|[;{}]\s*(?://.*)?$|^\s*$", lines[above]):
            above -= 1
        while above >= 0 and re.match(r"\s*//", lines[above]) and not re.match(rf"\s*// {tag}: \S", lines[above]):
            above -= 1
        if above < 0 or not re.match(rf"\s*// {tag}: \S", lines[above]):
            return match[0]
    return None


def dll_errors(folder: Path, keep: dict[str, str], entry: str) -> list[str]:
    errors, files = [], sorted((folder / "src").rglob("*.rs"))
    tests = {f"{name}.rs" for path in files for name in re.findall(TEST_MODULE + r"(\w+);", read(path))}
    for path in files:
        if path.name in tests:
            continue
        name, text = path.relative_to(folder).as_posix(), code(path)
        if path.name in SAFE and FORBID not in read(path):
            errors.append(f"{name}: add `{FORBID}`. Move unsafe code to another module.")
        if path.name in (*SAFE, *GENERATED, "lib.rs", "hot.rs"):
            continue
        if not re.search(r"\bunsafe\b|windows_sys|\bcrate::|\bextern\b", text) and name not in keep:
            errors.append(
                f"{name}: uses neither the game, Windows nor other modules. Move it to core/src (`python tools/add_core.py` "
                "creates that crate), or give a reason in `keep-in-dll`; see the top of tools/check_architecture.py."
            )
        if path.name not in BUILDS:
            if found := unexplained(path, r"\b(?:SUPPORTED_BUILD|BUILDS|TimeDateStamp|timestamp)\b", "build"):
                errors.append(
                    f"{name}: `{found}` asks which game build runs. Hooks must work the same in all of them: put what differs "
                    "in tools/addresses.py under one name, or read it from the game's code. See \"Support more game builds\" in the "
                    f"template's README. {LAST_RESORT.format('build')}"
                )
            if found := re.search(r"\b(?:patterns|signatures|addresses)::", text):
                errors.append(f"{name}: reads the generated `{found[0][:-2]}`. Ask for an address by its name instead.")
            if (folder / "src/patterns.rs").exists() and (
                found := unexplained(path, r"\b0x(?:00)?[0-9a-f]{2,3}_[0-9a-f]{4}\b", "build")
            ):
                errors.append(
                    f"{name}: `{found}` looks like an address of one build. Add it to tools/addresses.py and use its name. "
                    f"Write another number in another form, such as `4 * 1024 * 1024`. {LAST_RESORT.format('build')}"
                )
        if "hot::edit" not in text and unexplained(path, r"VirtualProtect\(", "hot"):
            errors.append(
                f"{name}: changes page protection without `hot::edit`, so a reload cannot undo a write to the game. "
                f"Only a page that belongs to the mod may skip it. {LAST_RESORT.format('hot')}"
            )
        if "hot::retired" not in text and unexplained(path, r"thread::(?:spawn|Builder)|CreateThread\(", "hot"):
            errors.append(
                f"{name}: starts a thread. Return from its loop when `hot::retired()` is true. Only a "
                f"thread that ends by itself or belongs to a `restart_only` group may skip that. {LAST_RESORT.format('hot')}"
            )
        for installer in re.findall(r"\bfn\s+(install\w*)\s*[(<]", text):
            if re.search(r"thread::(?:spawn|Builder)|CreateThread\(", function_body(text, installer) or ""):
                errors.append(
                    f"{name}: `{installer}` starts a thread. It runs from `Init`, before the game has set itself up, and Windows "
                    "runs game code in every new thread. Start the thread in the first hook that needs it."
                )
        if found := unexplained(path, SHARED, "loom"):
            errors.append(
                f"{name}: `{found[1:-1]}` coordinates threads where Loom cannot test it. Move the state and its operations "
                f"to core/src and test them in verification/loom. {LAST_RESORT.format('loom')}"
            )
    lib = folder / "src/lib.rs"
    if lib.exists() and entry == "DllMain":
        if "hot::start(" not in (function_body(code(lib), "DllMain") or ""):
            errors.append("src/lib.rs: `DllMain` must call `hot::start` to install the mod, because Cargo.toml sets `entry = \"DllMain\"`.")
    elif lib.exists():
        text = code(lib)
        init_body = function_body(text, "Init")
        if not re.search(INIT_EXPORT, text) or init_body is None:
            errors.append(
                "src/lib.rs: export `extern \"C\" fn Init()` with `#[unsafe(no_mangle)]`. The mod loader calls it after loading "
                "the DLL; `DllMain` must not install the mod under the Windows loader lock."
            )
        elif "hot::start(" not in init_body:
            errors.append("src/lib.rs: `Init` must call `hot::start` to install the mod.")
        dll_body = function_body(text, "DllMain")
        if dll_body is None:
            errors.append("src/lib.rs: add `DllMain` to save the module handle for `Init`.")
        elif "MODULE.store(" not in dll_body:
            errors.append("src/lib.rs: `DllMain` must save the module handle in `MODULE` for `Init`.")
        else:
            calls = [
                call
                for call in re.findall(r"\b[A-Za-z_]\w*(?:::\w+)*(?:\.\w+)?\s*\(|\b[A-Za-z_]\w*!", dll_body)
                if not call.startswith("MODULE.store") and call.rstrip("(") not in KEYWORDS
            ]
            if calls:
                errors.append(
                    f"src/lib.rs: `DllMain` must only save the module handle, not call `{calls[0].strip()}`. "
                    "Move setup to the exported `Init()`."
                )
    if not (folder / "src/hot.rs").exists():
        errors.append("src/hot.rs: missing. Copy it from the template, and start the mod with `hot::start`.")
    return errors


def loom_errors(core: Path, folder: Path) -> list[str]:
    """Shared state in mod_core needs a Loom test that runs the same file and uses all of its public functions."""
    checks = [path for root in (folder, folder.parent) for path in (root / "verification/loom").glob("*.rs")]
    errors = []
    for path in sorted((core / "src").rglob("*.rs")):
        if path.name == "lib.rs" or not re.search(r"\bsync::", code(path)):
            continue
        users = [read(check) for check in checks if path.resolve() in {
            (check.parent / included).resolve() for included in re.findall(r'#\[path = "(.+?)"\]', read(check))
        }]
        if not users:
            errors.append(f"mod_core/{path.name}: shares state between threads. Run this file in verification/loom, see \"Share state between threads\" in the template's README.")
            continue
        functions = re.findall(r"^\s*pub (?:const )?fn (\w+)", code(path), re.M)
        missing = [name for name in functions if not any(re.search(rf"\b{name}\b", re.sub(r"//.*", "", text)) for text in users)]
        if missing:
            errors.append(f"mod_core/{path.name}: no Loom test uses {', '.join(missing)}. Run each from two threads at once.")
    return errors


def workspace_errors(folder: Path) -> list[str]:
    errors = []
    manifest = tomllib.loads(read(folder / "Cargo.toml"))
    workspace = manifest.get("workspace", {})
    settings = workspace.get("metadata", {}).get("architecture", {})
    allowed = settings.get("dependencies", {})
    for group, lints in LINTS.items():
        present = workspace.get("lints", {}).get(group, {})
        for lint, level in lints.items():
            value = present.get(lint)
            if (value.get("level") if isinstance(value, dict) else value) not in (level, "forbid"):
                errors.append(f"Cargo.toml: set `{lint} = \"{level}\"` in [workspace.lints.{group}].")
    clippy = tomllib.loads(read(folder / "clippy.toml")) if (folder / "clippy.toml").exists() else {}
    banned = {item["path"] if isinstance(item, dict) else item for item in clippy.get("disallowed-methods", [])}
    errors.extend(f"clippy.toml: add {path} to disallowed-methods, with the replacement as the reason." for path in sorted(BANNED - banned))

    output = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
        cwd=folder, check=True, capture_output=True, text=True, encoding="utf-8",
    ).stdout
    packages = json.loads(output)["packages"]
    # Cargo treats equal names and versions as one crate, so mods that share a target folder would mix their cores.
    core_versions = {
        "0.0.0-" + package["name"].replace("_", "-")
        for package in packages
        if any("cdylib" in target["kind"] for target in package["targets"])
    }
    for package in packages:
        name, path = package["name"], Path(package["manifest_path"])
        used = {dependency["name"] for dependency in package["dependencies"]}
        if name == "mod_core":
            if used:
                errors.append(f"mod_core: remove {', '.join(sorted(used))}. This crate has no dependencies.")
            if package["version"] not in core_versions:
                errors.append(f"mod_core: set `version = \"{min(core_versions, default='0.0.0-<mod>')}\"`, then run `cargo update --workspace --offline`.")
            if FORBID not in read(path.parent / "src/lib.rs"):
                errors.append(f"mod_core: add `{FORBID}` to src/lib.rs. Put unsafe code in the DLL crate.")
            errors.extend(loom_errors(path.parent, folder))
        elif name not in allowed:
            errors.append(f"{name}: list its dependencies in [workspace.metadata.architecture.dependencies].")
        elif extra := used - set(allowed[name]):
            errors.append(f"{name}: {', '.join(sorted(extra))} is not in its list of allowed dependencies. Add it only on purpose.")
        if tomllib.loads(read(path)).get("lints") != {"workspace": True}:
            errors.append(f"{name}: add `[lints] workspace = true`; without it, no strict lint applies.")
        if any("cdylib" in target["kind"] for target in package["targets"]):
            if manifest.get("profile", {}).get("release", {}).get("panic") != "abort":
                errors.append(f"{name}: set `panic = \"abort\"` in [profile.release] of the workspace root.")
            errors.extend(dll_errors(path.parent, settings.get("keep-in-dll", {}), settings.get("entry", "Init")))
            if TEMPLATE.exists():
                copies = [(path.parent / file, file) for file in ("src/hot.rs", "src/fake_game.rs", "tools/check_coverage.py")]
                for copy, original in (*copies, (HERE, "tools/check_architecture.py")):
                    if copy.exists() and read(copy) != read(TEMPLATE / original):
                        errors.append(f"{copy.name}: differs from the template. Change {TEMPLATE / original}, then copy it.")
    return [f"{folder.name}/{error}" for error in errors]


if __name__ == "__main__":
    folders = [Path(argument).resolve() for argument in sys.argv[1:]] or [HERE.parents[1]]
    if errors := [error for folder in folders for error in workspace_errors(folder)]:
        sys.exit("\n".join(["Architecture check failed:", *dict.fromkeys(errors)]))
    print(f"Architecture OK: {', '.join(folder.name for folder in folders)}")
