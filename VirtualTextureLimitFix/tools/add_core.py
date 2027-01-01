"""Add the crate `mod_core` for logic that needs neither Windows nor the game."""

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CORE = ROOT / "core"
if CORE.exists():
    raise SystemExit("core already exists")
manifest = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
# Its own version keeps the cores of different mods apart in a shared target folder.
version = "0.0.0-" + re.search(r'^name = "(.*)"$', manifest, re.M)[1].replace("_", "-")
edition = re.search(r'^edition = .*$', manifest, re.M)[0]
manifest = manifest.replace("[workspace]\n", '[workspace]\nmembers = ["core"]\n', 1)
manifest = manifest.replace("[dependencies]\n", '[dependencies]\nmod_core = { path = "core" }\n', 1)
manifest = re.sub(r'(architecture\.dependencies\]\n[\w-]+ = \[)', r'\1"mod_core", ', manifest, count=1)
(CORE / "src").mkdir(parents=True)
(CORE / "Cargo.toml").write_text(
    f'[package]\nname = "mod_core"\nversion = "{version}"\n{edition}\npublish = false\n\n[lints]\nworkspace = true\n',
    encoding="utf-8", newline="\n",
)
(CORE / "src/lib.rs").write_text(
    "//! Logic that needs neither Windows nor the game. Miri, Kani and Loom can run all of it.\n\n#![forbid(unsafe_code)]\n",
    encoding="utf-8", newline="\n",
)
(ROOT / "Cargo.toml").write_text(manifest, encoding="utf-8", newline="\n")
subprocess.run(["cargo", "update", "--workspace", "--offline"], cwd=ROOT, check=True)
print("Created core. Move pure modules to core/src, declare them with `pub mod`, and call them as mod_core::<module>.")
