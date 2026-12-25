"""Draw the charts in docs/: speedup, speedup-minimal(-dark), mods(-dark), stages, and fixes.

Run with: uv run --no-project --with matplotlib python tools/graph.py

Seconds, medians. The measurements are described in LoadProfiler/docs/FINDINGS.md.
"""

import pathlib

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt

# Without and with the mod, 5 runs each, alternating (LoadProfiler/tools/ab.py).
START = (19.93, 12.63)
LOAD = (29.86, 16.25)
# Start with generated mods, 3 runs each (LoadProfiler/tools/scale.py). With and without come from different sessions.
START_MODS = (20.53, 12.50)
START_STATS = (23.53, 13.38)
START_PAKS = (26.19, 14.96)
START_TEMPLATES = (58.43, 13.37)
# Time per stage in the runs of START and LOAD: name, without, with.
START_STAGES = [("Before game data", 7.19, 7.00), ("Game data", 10.16, 4.01), ("Main menu", 2.58, 1.62)]
LOAD_STAGES = [
    ("Unload", 2.83, 1.75),
    ("Session and story", 9.18, 4.57),
    ("Build the level", 7.87, 6.36),
    ("Textures and last steps", 9.98, 3.57),
]
# What each fix saves: name, detail, seconds, "start" or "load", and whether it was timed with and without it.
FIXES = [
    ("No tick limit while loading", "uncap", 4.3, "load", False),
    ("Keep the compiled story", "story_cache", 3.8, "load", True),
    ("Do not wait for background textures", "skip_textures", 3.8, "load", True),
    ("Read files ahead, first load after a restart", "read_ahead", 2.4, "load", True),
    ("Set up scripts once (off by default)", "one_script_setup", 1.1, "load", False),
    ("DLSS in the background (off by default)", "dlss_thread", 1.5, "start", True),
    ("Faster name lookup", "strings", 1.0, "start", False),
    ("More workers, fewer file operations", "workers, keep_paks, missing_folders", 1.8, "start", True),
    ("Skip paks without the folder", "pak_lookup", 1.2, "start", True),
    ("Load game data in parallel", "module_overlap", 1.0, "start", True),
    ("Faster stats search and file lists", "stats_search and others", 0.5, "start", True),
    ("Show the menu sooner", "short_menu_wait", 0.4, "start", True),
]
BACKGROUND, TEXT, MUTED, OLD, NEW = "#14161b", "#f2efe8", "#9a9ca5", "#5b606e", "#e0a84a"
SECOND = "#5fa8d3"
DOCS = pathlib.Path(__file__).parent.parent / "docs"


def page(height, title, subtitle, note, legend, axes_box):
    """A dark page with a title, a legend and a note. Returns the figure and its axes."""
    plt.rcParams["font.family"] = ["Segoe UI", "DejaVu Sans"]
    figure = plt.figure(figsize=(12, height), dpi=160, facecolor=BACKGROUND)
    axes = figure.add_axes(axes_box, facecolor=BACKGROUND)
    axes.axis("off")
    top = 1 - 0.63 / height
    figure.text(0.045, top, title, color=TEXT, fontsize=21, weight="bold")
    figure.text(0.045, top - 0.40 / height, subtitle, color=MUTED, fontsize=14)
    x = 0.045
    for name, style in legend:
        box = plt.Rectangle((x, top - 0.90 / height), 0.016, 0.17 / height, transform=figure.transFigure, **style)
        figure.patches.append(box)
        figure.text(x + 0.023, top - 0.885 / height, name, color=TEXT, fontsize=13)
        x += 0.05 + 0.0088 * len(name)
    figure.text(0.045, 0.3 / height, note, color=MUTED, fontsize=10.5, linespacing=1.5)
    return figure, axes


def save(figure, name):
    figure.savefig(DOCS / name, facecolor=figure.get_facecolor())
    plt.close(figure)


def draw_overview():
    rows = [
        ("Start to main menu", "46 mods", START),
        ("Load a save", "", LOAD),
        ("Start with 750 more paks", "", START_PAKS),
        ("Start with 20,000 more stats", "", START_STATS),
        ("Start with 50,000 more templates", "and the 20,000 stats", START_TEMPLATES),
    ]
    note = (
        "One PC, one save, 234 paks installed, files already in the Windows cache. Medians of 5 runs each, 3 with extra mods.\n"
        "The extra stats, templates and paks are generated for the test: more than most mod lists have."
    )
    legend = [("Without the mod", {"color": OLD}), ("With the mod", {"color": NEW})]
    figure, axes = page(
        9.4, "Baldur's Gate 3: starting the game and loading a save", "Shorter is better.", note, legend, [0.31, 0.11, 0.60, 0.70]
    )
    for i, (title, detail, (old, new)) in enumerate(rows):
        print(f"{title}: {old:.1f} -> {new:.1f} s, {old / new:.1f}x")
        y = -i * 1.25
        axes.barh(y + 0.21, old, 0.36, color=OLD)
        axes.barh(y - 0.21, new, 0.36, color=NEW)
        axes.text(old + 0.6, y + 0.21, f"{old:.1f} s", va="center", color=MUTED, fontsize=14)
        axes.text(new + 0.6, y - 0.21, f"{new:.1f} s", va="center", color=TEXT, fontsize=15, weight="bold")
        axes.text(new + 7, y - 0.21, f"{old / new:.1f}× faster", va="center", color=NEW, fontsize=14, weight="bold")
        axes.text(-1, y + (0.13 if detail else 0), title, ha="right", va="center", color=TEXT, fontsize=14.5)
        axes.text(-1, y - 0.17, detail, ha="right", va="center", color=MUTED, fontsize=11.5)
    axes.set_xlim(0, 66)
    axes.set_ylim(-5.5, 0.5)
    save(figure, "speedup.png")


def draw_stages():
    note = (
        "Medians. Building the level is real work on one processor core, spread over hundreds of functions, so it hardly changes.\n"
        "Most of what is gone elsewhere was waiting, or work the game did twice."
    )
    figure, axes = page(
        8.2, "Where the time goes", "Seconds per stage, without and with the mod.", note, [], [0.17, 0.13, 0.78, 0.70]
    )
    colors = ["#4f7cac", "#c9803f", "#7a9e5f", "#a5668b"]
    y = 0
    for title, stages, totals in (("Start", START_STAGES, START), ("Load a save", LOAD_STAGES, LOAD)):
        for column, name in ((1, "Without"), (2, "With the mod")):
            left = 0
            for (stage, *_), seconds, color in zip(stages, [s[column] for s in stages], colors, strict=False):
                axes.barh(y, seconds, 0.62, left=left, color=color, edgecolor=BACKGROUND, linewidth=2)
                if seconds > 0.9:
                    axes.text(left + seconds / 2, y, f"{seconds:.1f}", ha="center", va="center", color="white", fontsize=13)
                if column == 1:
                    axes.text(left + 0.1, y + 0.43, stage, color=color, fontsize=12.5, weight="bold", va="bottom")
                left += seconds
            axes.text(left + 0.3, y, f"{totals[column - 1]:.1f} s", va="center", color=TEXT, fontsize=15, weight="bold")
            axes.text(-0.3, y, name, ha="right", va="center", color=TEXT, fontsize=14)
            y -= 0.8
        axes.text(-4.9, y + 2.05, title, color=TEXT, fontsize=16, weight="bold", va="bottom")
        y -= 0.9
    axes.set_xlim(0, 33)
    axes.set_ylim(-3.8, 1)
    save(figure, "stages.png")


def draw_fixes():
    note = (
        "Solid: timed with and without it. Striped: estimated from other timings or a profile. Do not add them up: some overlap.\n"
        "node_search is not here: with 50,000 more templates it saves about 40 s at the start, with 46 mods about 0.3 s per load."
    )
    legend = [
        ("Loading a save", {"color": NEW}),
        ("Starting the game", {"color": SECOND}),
        ("Estimated", {"facecolor": BACKGROUND, "edgecolor": MUTED, "hatch": "////"}),
    ]
    figure, axes = page(
        9.9, "What each fix saves", "Seconds saved with 46 mods. Longer is better.", note, legend, [0.42, 0.10, 0.53, 0.70]
    )
    for i, (title, detail, seconds, kind, timed) in enumerate(FIXES):
        y = -i - (0.35 if kind == "start" else 0)
        color = NEW if kind == "load" else SECOND
        style = {"color": color} if timed else {"facecolor": BACKGROUND, "edgecolor": color, "hatch": "////"}
        axes.barh(y, seconds, 0.6, linewidth=1.5, **style)
        value = f"{'' if timed else '~'}{seconds:.1f} s"
        axes.text(seconds + 0.08, y, value, va="center", color=TEXT, fontsize=14, weight="bold")
        axes.text(-0.08, y + 0.15, title, ha="right", va="center", color=TEXT, fontsize=13.5)
        axes.text(-0.08, y - 0.21, detail, ha="right", va="center", color=MUTED, fontsize=10.5)
    axes.set_xlim(0, 5)
    axes.set_ylim(-len(FIXES), 0.5)
    save(figure, "fixes.png")


def draw_minimal(name, title, rows, *, dark):
    """Vertical bars with the values on them."""
    plt.rcParams["font.family"] = ["Arial", "DejaVu Sans"]
    if dark:
        back, text, line, old_bar, new_bar, old_text, new_text = (
            "#141414", "#f0f0f0", "#d8d8d8", "#6b6b6b", "#56b4e9", "#ffffff", "#111111",
        )  # fmt: skip
    else:
        back, text, line, old_bar, new_bar, old_text, new_text = (
            "#ffffff", "#111111", "#222222", "#999999", "#0072b2", "#111111", "#ffffff",
        )  # fmt: skip
    figure, axes = plt.subplots(figsize=(2.6 + 1.3 * len(rows), 4.0), dpi=300, facecolor=back)
    axes.set_facecolor(back)
    top = max(old for _, (old, _) in rows)
    for column, color, value_color, label in ((0, old_bar, old_text, "Without the mod"), (1, new_bar, new_text, "With the mod")):
        for x, (_, values) in enumerate(rows):
            at, height = x + (0.37 * column - 0.185), values[column]
            axes.bar(at, height, 0.36, color=color, label=label if x == 0 else None)
            axes.text(
                at, height - top * 0.025, f"{height:.1f} s", ha="center", va="top", color=value_color, fontsize=9.5, weight="bold"
            )
    axes.set_xticks(range(len(rows)), [name for name, _ in rows], color=text, fontsize=10.5)
    axes.tick_params(axis="x", length=0, pad=6)
    axes.set_yticks([])
    axes.set_ylim(0, top * 1.22)
    for side in ("top", "right", "left"):
        axes.spines[side].set_visible(False)
    axes.spines["bottom"].set_color(line)
    axes.set_title(title, loc="left", color=text, fontsize=13, weight="bold", pad=10)
    axes.legend(frameon=False, loc="upper left", fontsize=10, ncols=2, labelcolor=text, borderaxespad=0)
    figure.tight_layout()
    save(figure, name)


def main():
    draw_overview()
    draw_stages()
    draw_fixes()
    for dark, end in ((False, ".png"), (True, "-dark.png")):
        rows = [("Start to\nmain menu", START), ("Load\na save", LOAD)]
        draw_minimal("speedup-minimal" + end, "Loading times", rows, dark=dark)
        rows = [
            ("46 mods", START_MODS),
            ("+20,000\nstats", START_STATS),
            ("+750\npaks", START_PAKS),
            ("+50,000\ntemplates", START_TEMPLATES),
        ]
        draw_minimal("mods" + end, "Start to main menu with more mods", rows, dark=dark)


main()
