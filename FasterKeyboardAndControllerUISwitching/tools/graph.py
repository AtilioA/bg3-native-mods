"""Draw docs/speedup.png and docs/speedup-minimal.png.

Run with: uv run --no-project --with matplotlib python tools/graph.py

Milliseconds of frames over 40 ms per switch, from bench.py on the DirectX 11 version, in-world, 2026-12-25.
"""

import pathlib
import statistics as st

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt

# One 24-switch DX11 run each (in-world, same save, one launch each), starting with the first switch to gamepad and alternating.
VANILLA = [
    [
        2211,
        1011,
        955,
        1010,
        964,
        1073,
        915,
        1015,
        920,
        1014,
        946,
        1060,
        918,
        1022,
        915,
        1024,
        984,
        996,
        944,
        1032,
        989,
        1027,
        930,
        1034,
    ]
]
MOD = [
    [
        602,
        243,
        172,
        189,
        162,
        183,
        161,
        183,
        157,
        192,
        162,
        185,
        166,
        187,
        178,
        191,
        168,
        187,
        166,
        193,
        161,
        192,
        167,
        193,
    ]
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
    for x, color, name in ((0.045, OLD, "Vanilla"), (0.145, NEW, "With the mod")):
        figure.patches.append(plt.Rectangle((x, 0.818), 0.016, 0.02, transform=figure.transFigure, color=color))
        figure.text(x + 0.023, 0.82, name, color=TEXT, fontsize=13)
    note = (
        "Sum of frames longer than 40 ms per switch. One PC, one save, several UI mods installed, DirectX 11.\n"
        "One 24-switch run each: first switches (n=1 each), later switches (median, n=11 each)."
    )
    figure.text(0.045, 0.045, note, color=MUTED, fontsize=10.5, linespacing=1.5)
    docs = pathlib.Path(__file__).parent.parent / "docs"
    figure.savefig(docs / "speedup.png", facecolor=BACKGROUND)
    plt.close(figure)

    draw_minimal(docs / "speedup-minimal.png")


def draw_minimal(path):
    """Light scientific bar chart: medians, every measured switch as a point, and the speedup in green."""
    plt.rcParams["font.family"] = ["Arial", "DejaVu Sans"]
    ink, c_old, green = "#111111", "#b4b4b4", "#00875a"
    # Label and the switches of one launch that belong to the group.
    groups = [
        ("First switch\nto controller", slice(0, 1)),
        ("First switch\nback to keyboard", slice(1, 2)),
        ("Later switches\nto controller", slice(2, None, 2)),
        ("Later switches\nto keyboard", slice(3, None, 2)),
    ]
    fig, ax = plt.subplots(figsize=(7.6, 4.0), dpi=300, facecolor="white")
    width = 0.34
    ticks = []
    for x, (label, part) in enumerate(groups):
        medians = []
        for side, launches, color, name in ((-1, VANILLA, c_old, "Vanilla"), (1, MOD, green, "With mod")):
            seconds = [ms / 1000 for launch in launches for ms in launch[part]]
            center = x + side * (width / 2 + 0.015)
            median = st.median(seconds)
            medians.append(median)
            ax.bar(center, median, width, color=color, edgecolor=ink, linewidth=0.7, label=name if x == 0 else None)
            if len(seconds) > 1:
                spread = [center + (i / (len(seconds) - 1) - 0.5) * width * 0.7 for i in range(len(seconds))]
                ax.scatter(spread, seconds, s=7, color="white", edgecolor=ink, linewidth=0.5, zorder=3)
            ax.text(center, max(seconds) + 0.04, f"{median:.2f} s", ha="center", color=ink, fontsize=9.5)
        old, new = medians
        ax.text(center, new + 0.23, f"-{old / new:.1f}x", ha="center", color=green, fontsize=17, weight="bold")
        ticks.append(f"{label}\n(n = {len(seconds)})")

    ax.set_xticks(range(len(groups)), ticks, fontsize=9.5)
    ax.tick_params(axis="x", length=0, pad=6)
    ax.tick_params(axis="y", direction="out", labelsize=9)
    ax.set_yticks([0, 0.5, 1, 1.5, 2, 2.5])
    ax.set_ylim(0, 2.6)
    ax.set_ylabel("Freeze per switch (s)", fontsize=10)
    ax.spines[["top", "right"]].set_visible(False)
    ax.set_title("Freeze per UI switch (1.2.0)", loc="left", fontsize=12, weight="bold", pad=10)
    ax.legend(frameon=False, loc="upper right", fontsize=9.5)
    fig.tight_layout()
    fig.savefig(path, facecolor="white")
    plt.close(fig)


main()
