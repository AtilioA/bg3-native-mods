"""Check the structure rules that the compiler and Clippy cannot. Every message says how to fix the problem.

This file and src/hot.rs are the same in every mod. Change them in the template, then copy them.
Settings of one mod go to its root Cargo.toml:

    [workspace.metadata.architecture]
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
GENERATED = ("patterns.rs", "signatures.rs")
FORBID = "#![forbid(unsafe_code)]"


def read(path: Path) -> str:
    return path.read_text(encoding="utf-8").replace("\r\n", "\n")


def code(path: Path) -> str:
    """The file without comments and unit tests."""
    text = re.sub(r"//.*", "", read(path))
    return re.split(r"#\[cfg\(test\)\]\s*(?:#\[[^\n]*\]\s*)*mod ", text)[0]


def dll_errors(folder: Path, keep: dict[str, str]) -> list[str]:
    errors = []
    for path in sorted((folder / "src").rglob("*.rs")):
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
        if "VirtualProtect(" in text and "hot::edit" not in text and "// hot: " not in read(path):
            errors.append(
                f"{name}: changes page protection without `hot::edit`, so a reload cannot undo a write to the game. If the "
                "page belongs to the mod, say so in a comment that starts with `// hot: `."
            )
        if re.search(r"thread::(spawn|Builder)|CreateThread\(", text) and not re.search(r"hot::retired|// hot: ", read(path)):
            errors.append(
                f"{name}: starts a thread. Return from its loop when `hot::retired()` is true. If it ends by itself "
                "or belongs to a `restart_only` group, say so in a comment that starts with `// hot: `."
            )
    if not (folder / "src/hot.rs").exists():
        errors.append("src/hot.rs: missing. Copy it from the template, and start the mod with `hot::start`.")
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
    for package in json.loads(output)["packages"]:
        name, path = package["name"], Path(package["manifest_path"])
        used = {dependency["name"] for dependency in package["dependencies"]}
        if name == "mod_core":
            if used:
                errors.append(f"mod_core: remove {', '.join(sorted(used))}. This crate has no dependencies.")
            if FORBID not in read(path.parent / "src/lib.rs"):
                errors.append(f"mod_core: add `{FORBID}` to src/lib.rs. Put unsafe code in the DLL crate.")
        elif name not in allowed:
            errors.append(f"{name}: list its dependencies in [workspace.metadata.architecture.dependencies].")
        elif extra := used - set(allowed[name]):
            errors.append(f"{name}: {', '.join(sorted(extra))} is not in its list of allowed dependencies. Add it only on purpose.")
        if tomllib.loads(read(path)).get("lints") != {"workspace": True}:
            errors.append(f"{name}: add `[lints] workspace = true`; without it, no strict lint applies.")
        if any("cdylib" in target["kind"] for target in package["targets"]):
            if manifest.get("profile", {}).get("release", {}).get("panic") != "abort":
                errors.append(f"{name}: set `panic = \"abort\"` in [profile.release] of the workspace root.")
            errors.extend(dll_errors(path.parent, settings.get("keep-in-dll", {})))
            if TEMPLATE.exists():
                for copy, original in ((path.parent / "src/hot.rs", "src/hot.rs"), (HERE, "tools/check_architecture.py")):
                    if copy.exists() and read(copy) != read(TEMPLATE / original):
                        errors.append(f"{copy.name}: differs from the template. Change {TEMPLATE / original}, then copy it.")
    return [f"{folder.name}/{error}" for error in errors]


if __name__ == "__main__":
    folders = [Path(argument).resolve() for argument in sys.argv[1:]] or [HERE.parents[1]]
    if errors := [error for folder in folders for error in workspace_errors(folder)]:
        sys.exit("\n".join(["Architecture check failed:", *dict.fromkeys(errors)]))
    print(f"Architecture OK: {', '.join(folder.name for folder in folders)}")
