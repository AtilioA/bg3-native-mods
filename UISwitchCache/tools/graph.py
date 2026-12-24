"""Draw docs/speedup.png. Run with: uv run --no-project --with matplotlib python tools/graph.py

Milliseconds of frames over 40 ms per switch, from bench.py on the DirectX 11 version, in-world, 2026-12-24.
"""

import pathlib
import statistics as st

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt

# One list per launch, starting with the first switch to gamepad and alternating.
VANILLA = [[2269, 1026, 1019, 1057, 982, 1149, 967, 1063, 971, 1126], [2475, 1059]]
MOD = [
    [
        807,
        276,
        224,
        265,
        216,
        266,
        342,
        356,
        346,
        492,
        254,
        284,
        225,
        290,
        226,
        287,
        284,
        481,
        287,
        284,
        250,
        299,
        219,
        269,
    ],
    [923, 466, 297, 298, 237, 276, 233, 324, 224, 295, 231, 282],
]
BACKGROUND, TEXT, MUTED, OLD, NEW = "#14161b", "#f2efe8", "#9a9ca5", "#5b606e", "#e0a84a"


def figures(launches):
    """First switch each way (mean of the launches), then the later ones (median)."""
    return [st.mean(launch[i] for launch in launches) for i in (0, 1)] + [
        st.median(ms for launch in launches for ms in launch[start::2]) for start in (2, 3)
    ]


def main():
    plt.rcParams["font.family"] = ["Segoe UI", "DejaVu Sans"]
    labels = [
        ("First switch to gamepad", "after starting the game"),
        ("First switch back to keyboard", ""),
        ("Later switches to gamepad", ""),
        ("Later switches to keyboard", ""),
    ]
    figure = plt.figure(figsize=(12, 8.4), dpi=160, facecolor=BACKGROUND)
    axes = figure.add_axes([0.31, 0.13, 0.60, 0.66], facecolor=BACKGROUND)
    for i, ((title, detail), old, new) in enumerate(zip(labels, figures(VANILLA), figures(MOD), strict=True)):
        print(f"{title}: {old:.0f} -> {new:.0f} ms, {old / new:.1f}x")
        y = -i * 1.25
        axes.barh(y + 0.21, old, 0.36, color=OLD)
        axes.barh(y - 0.21, new, 0.36, color=NEW)
        axes.text(old + 25, y + 0.21, f"{old / 1000:.2f} s", va="center", color=MUTED, fontsize=14)
        axes.text(new + 25, y - 0.21, f"{new / 1000:.2f} s", va="center", color=TEXT, fontsize=15, weight="bold")
        axes.text(new + 290, y - 0.21, f"{old / new:.1f}× faster", va="center", color=NEW, fontsize=14, weight="bold")
        axes.text(-45, y + (0.13 if detail else 0), title, ha="right", va="center", color=TEXT, fontsize=14.5)
        axes.text(-45, y - 0.17, detail, ha="right", va="center", color=MUTED, fontsize=11.5)
    axes.set_xlim(0, 2750)
    axes.set_ylim(-4.35, 0.6)
    axes.axis("off")
    title = "Baldur's Gate 3: switching between keyboard and gamepad UI"
    figure.text(0.045, 0.925, title, color=TEXT, fontsize=21, weight="bold")
    subtitle = "Time the game stutters per switch, in-world. Shorter is better."
    figure.text(0.045, 0.878, subtitle, color=MUTED, fontsize=14)
    for x, color, name in ((0.045, OLD, "Vanilla"), (0.145, NEW, "With UISwitchCache")):
        figure.patches.append(plt.Rectangle((x, 0.818), 0.016, 0.02, transform=figure.transFigure, color=color))
        figure.text(x + 0.023, 0.82, name, color=TEXT, fontsize=13)
    note = (
        "Sum of frames longer than 40 ms per switch. One PC, one save, several UI mods installed, DirectX 11.\n"
        f"First switches: mean of {len(VANILLA)} launches each. Later switches: median. Nothing is added to loading screens."
    )
    figure.text(0.045, 0.045, note, color=MUTED, fontsize=10.5, linespacing=1.5)
    figure.savefig(pathlib.Path(__file__).parent.parent / "docs/speedup.png", facecolor=BACKGROUND)


main()
