"""Draw docs/speedup.png, docs/speedup-minimal.png, and docs/speedup-minimal-dark.png.

Run with: uv run --no-project --with matplotlib python tools/graph.py

Milliseconds of frames over 40 ms per switch, from bench.py on the DirectX 11 version, in-world, 2026-12-24 (paired 24-switch runs).
"""

import pathlib
import statistics as st

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt

# Paired 24-switch DX11 runs (in-world, benchmark-save, same session), starting with 1st switch to gamepad and alternating.
VANILLA = [
    [
        2324,
        1064,
        990,
        1088,
        1059,
        1077,
        1053,
        1115,
        1003,
        1080,
        998,
        1102,
        1020,
        1116,
        1032,
        1092,
        980,
        1093,
        993,
        1065,
        1056,
        1093,
        1008,
        1103,
    ]
]
MOD = [
    [
        746,
        262,
        171,
        193,
        164,
        199,
        164,
        183,
        157,
        196,
        160,
        192,
        165,
        190,
        163,
        193,
        166,
        211,
        167,
        195,
        171,
        196,
        205,
        194,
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
        "Paired 24-switch runs: first switches (n=1 each), later switches (median, n=11 each). Nothing is added to loading screens."
    )
    figure.text(0.045, 0.045, note, color=MUTED, fontsize=10.5, linespacing=1.5)
    docs = pathlib.Path(__file__).parent.parent / "docs"
    figure.savefig(docs / "speedup.png", facecolor=BACKGROUND)
    plt.close(figure)

    draw_minimal(docs / "speedup-minimal.png", dark=False)
    draw_minimal(docs / "speedup-minimal-dark.png", dark=True)


def draw_minimal(path, *, dark):
    """Minimal scientific vertical bar chart with values labeled on each bar."""
    plt.rcParams["font.family"] = ["Arial", "DejaVu Sans"]
    old_vals = figures(VANILLA)
    new_vals = figures(MOD)
    # 3-group layout: 1st gamepad, later gamepad, later keyboard.
    indices = (0, 2, 3)
    labels = ["First switch\nto controller", "Later switches\nto controller", "Later switches\nto keyboard"]
    old_s = [old_vals[i] / 1000 for i in indices]
    new_s = [new_vals[i] / 1000 for i in indices]

    if dark:
        bg, fg, spine, c_old, c_new, t_old, t_new = (
            "#141414",
            "#f0f0f0",
            "#d8d8d8",
            "#6b6b6b",
            "#56b4e9",
            "#ffffff",
            "#111111",
        )
    else:
        bg, fg, spine, c_old, c_new, t_old, t_new = (
            "#ffffff",
            "#111111",
            "#222222",
            "#999999",
            "#0072b2",
            "#111111",
            "#ffffff",
        )

    fig, ax = plt.subplots(figsize=(6.4, 4.0), dpi=300, facecolor=bg)
    ax.set_facecolor(bg)
    x = [0, 1, 2]
    w = 0.36
    bars_old = ax.bar([i - w / 2 - 0.01 for i in x], old_s, width=w, color=c_old, label="Vanilla")
    bars_new = ax.bar([i + w / 2 + 0.01 for i in x], new_s, width=w, color=c_new, label="With mod")

    for bar in bars_old:
        h = bar.get_height()
        ax.text(
            bar.get_x() + bar.get_width() / 2,
            h - 0.05,
            f"{h:.2f} s",
            ha="center",
            va="top",
            color=t_old,
            fontsize=11,
            weight="bold",
        )
    for bar in bars_new:
        h = bar.get_height()
        if h >= 0.28:
            ax.text(
                bar.get_x() + bar.get_width() / 2,
                h - 0.05,
                f"{h:.2f} s",
                ha="center",
                va="top",
                color=t_new,
                fontsize=11,
                weight="bold",
            )
        else:
            ax.text(
                bar.get_x() + bar.get_width() / 2,
                h + 0.04,
                f"{h:.2f} s",
                ha="center",
                va="bottom",
                color=fg,
                fontsize=11,
                weight="bold",
            )

    ax.set_xticks(x)
    ax.set_xticklabels(labels, color=fg, fontsize=10.5)
    ax.tick_params(axis="x", length=0, pad=6)
    ax.set_yticks([])
    ax.set_ylim(0, max(old_s) * 1.12)
    for side in ("top", "right", "left"):
        ax.spines[side].set_visible(False)
    ax.spines["bottom"].set_color(spine)
    ax.spines["bottom"].set_linewidth(0.9)
    ax.set_title("Freeze per UI switch (1.1.0)", loc="left", color=fg, fontsize=13, weight="bold", pad=10)
    leg = ax.legend(frameon=False, loc="upper right", fontsize=10)
    for text in leg.get_texts():
        text.set_color(fg)
    fig.tight_layout()
    fig.savefig(path, facecolor=bg, dpi=300)
    plt.close(fig)


main()
