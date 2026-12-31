"""Check the TLA+ models. Requires Java 11 or newer."""

from concurrent.futures import ThreadPoolExecutor
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parent
URL = "https://github.com/tlaplus/tlaplus/releases/download/v1.8.0/tla2tools.jar"
SHA256 = "660e7b331afbf57249801377f8352d12d953c838bf94e1dedd6b4c42bc6766c8"
PASSED = "Model checking completed. No error has been found."
# Each configuration of Overlap.tla, and what TLC must report. The last one must fail.
CHECKS = {
    "Overlap": PASSED,
    "OverlapHelp": PASSED,
    "OverlapTwice": PASSED,
    "OverlapLoop": "Error: Deadlock reached.",
}


def tools_jar() -> Path:
    override = os.getenv("TLA2TOOLS_JAR")
    jar = Path(override).resolve() if override else Path.home() / ".cache/tlaplus/tla2tools-1.8.0.jar"
    download = not override and not jar.exists()
    if download:
        print(f"Downloading {URL}", flush=True)
        with urllib.request.urlopen(URL, timeout=30) as response:
            data = response.read()
    else:
        data = jar.read_bytes()
    if hashlib.sha256(data).hexdigest() != SHA256:
        raise SystemExit(f"Expected the official TLA+ tools 1.8.0 jar ({SHA256}) from {URL if download else jar}")
    if download:
        jar.parent.mkdir(parents=True, exist_ok=True)
        jar.write_bytes(data)
    return jar


def check(jar: Path, config: str) -> tuple[bool, str]:
    with tempfile.TemporaryDirectory() as tmp:
        result = subprocess.run(
            [
                "java", "-XX:+UseParallelGC", "-Xmx2g", "-cp", str(jar), "tlc2.TLC",
                "-noGenerateSpecTE", "-metadir", tmp, "-workers", "4", "-config", f"{config}.cfg", "Overlap",
            ],
            cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace",
        )
    expected = CHECKS[config]
    if expected not in result.stdout or (expected == PASSED and result.returncode):
        return False, f"{result.stdout}\n{config}: expected '{expected}'"
    states = [line for line in result.stdout.splitlines() if line[:1].isdigit() and "states generated," in line]
    return True, f"{config}: {expected} {states[-1]}"


def main() -> None:
    jar = tools_jar()
    with ThreadPoolExecutor(2) as pool:
        results = list(pool.map(lambda config: check(jar, config), CHECKS))
    for _, report in results:
        print(report)
    if not all(passed for passed, _ in results):
        raise SystemExit(1)


if __name__ == "__main__":
    try:
        main()
    except OSError as error:
        raise SystemExit(f"Could not run TLC: {error}") from error
