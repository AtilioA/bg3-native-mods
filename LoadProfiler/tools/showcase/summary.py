"""Medians, ranges and the run closest to the medians per variant. Usage: summary.py [DIRECTORY]

Reads the run JSON files of out/showcase/runs/. Runs with a "discard" reason do not count and are listed.
"""

import json
import pathlib
import statistics
import sys

KEYS = {"menu": "boot", "load": "load"}


def runs(directory):
    return {
        path: json.loads(path.read_text(encoding="utf-8")) for path in sorted(pathlib.Path(directory).glob("*.json"))
    }


def medians(directory, variant):
    """(number of usable runs, {"menu": median, "load": median})"""
    mine = [data for data in runs(directory).values() if data["variant"] == variant and not data["discard"]]
    assert mine, f"no usable run of {variant} in {directory}"
    return len(mine), {key: statistics.median(data["row"][key] for data in mine) for key in KEYS}


def closest(directory, variant):
    """The usable run with the smallest sum of relative distances to the medians."""
    middle = medians(directory, variant)[1]
    mine = [
        (path, data) for path, data in runs(directory).items() if data["variant"] == variant and not data["discard"]
    ]
    return min(mine, key=lambda item: sum(abs(item[1]["row"][key] - middle[key]) / middle[key] for key in KEYS))[0]


def main():
    directory = sys.argv[1] if len(sys.argv) > 1 else pathlib.Path(__file__).parents[2] / "out/showcase/runs"
    all_runs = runs(directory)
    for variant in dict.fromkeys(data["variant"] for data in all_runs.values()):
        usable = [data for data in all_runs.values() if data["variant"] == variant and not data["discard"]]
        if not usable:
            continue
        for key, name in KEYS.items():
            values = sorted(data["row"][key] for data in usable)
            print(
                f"{variant:14} {name}: median {statistics.median(values):.2f} s, {values[0]:.2f} to {values[-1]:.2f}, {len(values)} runs"
            )
        print(f"{variant:14} closest to the medians: {closest(directory, variant).name}")
    for path, data in all_runs.items():
        if data["discard"]:
            print(f"thrown away: {path.name}: {'; '.join(data['discard'])}")


if __name__ == "__main__":
    main()
