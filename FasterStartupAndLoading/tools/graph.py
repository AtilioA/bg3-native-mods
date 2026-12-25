"""Draw the charts in docs/.

Run with: uv run --no-project --with matplotlib python tools/graph.py

`speedup`, `speedup-minimal`, `start-minimal`, `load-minimal` and `stages` come from docs/runs.jsonl, written by LoadProfiler/tools/run.py
and measured with LoadProfiler/tools/orders.py. The other numbers are described in LoadProfiler/docs/FINDINGS.md.
"""

import json
import pathlib
import statistics

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt

DOCS = pathlib.Path(__file__).parent.parent / "docs"
# Case in runs.jsonl, and name.
ORDERS = [("minimal", "No other mods"), ("current", "45 mods"), ("heavy", "119 mods")]
# Name, side and state where the stage starts. The last one ends at the end of the start or load.
START_STAGES = [
    ("Before game data", None, None),
    ("Game data", "client", "LoadModule"),
    ("Main menu", "client", "LoadMenu"),
]
LOAD_STAGES = [
    ("Unload", "client", "StartServer"),
    ("Session and story", "server", "LoadSession"),
    ("Build the level", "server", "LoadLevel"),
    ("Textures and last steps", "server", "Sync"),
]
# Start with generated mods, 3 runs each (LoadProfiler/tools/scale.py), with a version before `stats_table`. With and
# without come from different sessions.
START_MODS = (20.53, 12.50)
START_STATS = (23.53, 13.38)
START_PAKS = (26.19, 14.96)
START_TEMPLATES = (58.43, 13.37)
# What each fix saves: name, detail, seconds, "start" or "load", and whether it was timed with and without it.
FIXES = [
    ("No tick limit while loading", "uncap", 4.3, "load", False),
    ("Keep the compiled story", "story_cache", 3.8, "load", True),
    ("Do not wait for background textures", "skip_textures", 3.8, "load", True),
    ("Read files ahead, first load after a restart", "read_ahead", 2.4, "load", True),
    ("Set up scripts once (off by default)", "one_script_setup", 1.1, "load", False),
    ("Load the driver settings for DLSS once", "dlss_settings", 1.4, "start", True),
    ("Faster name lookup", "strings", 1.0, "start", False),
    ("More workers, fewer file operations", "workers, keep_paks, missing_folders", 1.8, "start", True),
    ("Skip paks without the folder", "pak_lookup", 1.2, "start", True),
    ("Load game data in parallel", "module_overlap", 1.0, "start", True),
    ("Faster stats search and file lists", "stats_search and others, 1.4 s more with 119 mods", 0.5, "start", True),
    ("Show the menu sooner", "short_menu_wait", 0.4, "start", True),
]
BACKGROUND, TEXT, MUTED, OLD, NEW = "#14161b", "#f2efe8", "#9a9ca5", "#5b606e", "#e0a84a"
SECOND = "#5fa8d3"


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


def read_runs():
    """Runs by load order and variant (`on` or `off`)."""
    runs = {}
    for line in (DOCS / "runs.jsonl").read_text(encoding="utf-8").splitlines():
        run = json.loads(line)
        assert not run.get("error"), run
        case, variant = run["label"].removeprefix("order ").split("|")
        runs.setdefault((case, variant), []).append(run)
    return runs


def medians(runs, case, what):
    """Seconds without and with the mod."""
    return tuple(statistics.median(run[what] for run in runs[case, variant]) for variant in ("off", "on"))


def stage_times(run, stages, end):
    """Seconds per stage. A state can appear in the start and in the load; the load has the last one."""
    starts = [
        max((time for time, *state in run["states"] if state == [side, name] and time < end), default=0)
        for _, side, name in stages
    ]
    return [after - before for before, after in zip(starts, [*starts[1:], end], strict=True)]


def draw_overview(runs):
    count = {len(group) for group in runs.values()}
    note = (
        f"One PC, one save, files already in the Windows cache. Medians of {' or '.join(map(str, sorted(count)))} runs each, alternating.\n"
        "Without other mods the menu loads its 3D scene, which takes long. The two mod lists have a mod that removes it.\n"
        "The times end when the menu or the level is ready. After that, the first menu button also appears about 1 s sooner."
    )
    legend = [("Without the mod", {"color": OLD}), ("With the mod", {"color": NEW})]
    figure, axes = page(
        11.2,
        "Baldur's Gate 3: starting the game and loading a save",
        "Shorter is better.",
        note,
        legend,
        [0.19, 0.09, 0.72, 0.75],
    )
    longest = max(run[what] for group in runs.values() for run in group for what in ("menu", "load"))
    y = 0
    for heading, what in (("Start to main menu", "menu"), ("Load a save", "load")):
        axes.text(0, y + 0.72, heading, color=TEXT, fontsize=16, weight="bold", va="center")
        for case, name in ORDERS:
            old, new = medians(runs, case, what)
            print(f"{heading}, {case}: {old:.1f} -> {new:.1f} s, {old / new:.1f}x")
            axes.barh(y + 0.21, old, 0.36, color=OLD)
            axes.barh(y - 0.21, new, 0.36, color=NEW)
            axes.text(old + 0.4, y + 0.21, f"{old:.1f} s", va="center", color=MUTED, fontsize=14)
            axes.text(new + 0.4, y - 0.21, f"{new:.1f} s", va="center", color=TEXT, fontsize=15, weight="bold")
            axes.text(new + 4, y - 0.21, f"{old / new:.1f}× faster", va="center", color=NEW, fontsize=14, weight="bold")
            axes.text(-0.6, y, name, ha="right", va="center", color=TEXT, fontsize=14.5)
            y -= 1.25
        y -= 0.75
    axes.set_xlim(0, longest * 1.08)
    axes.set_ylim(y + 1.4, 1)
    save(figure, "speedup.png")


def draw_stages(runs):
    note = (
        "Medians per stage. Building the level is real work on one processor core, spread over hundreds of functions, so it hardly changes.\n"
        "Most of what is gone elsewhere was waiting, or work the game did twice."
    )
    figure, axes = page(
        8.2,
        "Where the time goes",
        "Seconds per stage with 45 mods, without and with the mod.",
        note,
        [],
        [0.17, 0.13, 0.78, 0.70],
    )
    colors = ["#4f7cac", "#c9803f", "#7a9e5f", "#a5668b"]
    y = 0
    for title, stages, what in (("Start", START_STAGES, "menu"), ("Load a save", LOAD_STAGES, "load")):
        for variant, name in (("off", "Without"), ("on", "With the mod")):
            group = runs["current", variant]
            # The load ends when the client runs, the last state.
            ends = [run["menu"] if what == "menu" else run["states"][-1][0] for run in group]
            rows = [stage_times(run, stages, end) for run, end in zip(group, ends, strict=True)]
            left = 0
            for (stage, *_), values, color in zip(stages, zip(*rows, strict=True), colors, strict=False):
                seconds = statistics.median(values)
                axes.barh(y, seconds, 0.62, left=left, color=color, edgecolor=BACKGROUND, linewidth=2)
                if seconds > 0.9:
                    axes.text(left + seconds / 2, y, f"{seconds:.1f}", ha="center", va="center", color="white", fontsize=13)
                if variant == "off":
                    axes.text(left + 0.1, y + 0.43, stage, color=color, fontsize=12.5, weight="bold", va="bottom")
                left += seconds
            total = statistics.median(run[what] for run in group)
            axes.text(left + 0.3, y, f"{total:.1f} s", va="center", color=TEXT, fontsize=15, weight="bold")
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
        "node_search is not here: with 50,000 more templates it saves about 40 s at the start, with 45 mods about 0.3 s per load."
    )
    legend = [
        ("Loading a save", {"color": NEW}),
        ("Starting the game", {"color": SECOND}),
        ("Estimated", {"facecolor": BACKGROUND, "edgecolor": MUTED, "hatch": "////"}),
    ]
    figure, axes = page(
        9.9, "What each fix saves", "Seconds saved with 45 mods. Longer is better.", note, legend, [0.42, 0.10, 0.53, 0.70]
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


def menu_scene(runs, case):
    """Seconds without and with the mod until the menu, estimated for a mod list without MinimalMainMenu.

    Careful on both sides: without the mod, the menu stage takes as long as it does without other mods, and nothing is added
    for the UI of the mods. With the mod, that whole stage is added to the start.
    """

    def stage(case, variant):
        times = [
            {state: time for time, side, state in run["states"] if side == "client" and time <= run["menu"]}
            for run in runs[case, variant]
        ]
        return statistics.median(run["StopLoading"] - run["LoadMenu"] for run in times)

    old, new = medians(runs, case, "menu")
    return old - stage(case, "off") + stage("minimal", "off"), new + stage("minimal", "on")


def draw_speedup_minimal(runs, file, *, estimate):
    """Light chart in the style of the UI switching mod: medians, every run as a point, and the speedup in green.

    With `estimate`, the starts of the mod lists are estimated for the normal menu.
    """
    plt.rcParams["font.family"] = ["Arial", "DejaVu Sans"]
    ink, green, width = "#111111", "#00875a", 0.34
    figure, panels = plt.subplots(1, 2, figsize=(9.6, 4.0), dpi=300, facecolor="white", sharey=True)
    for axes, title, what in zip(panels, ("Start to main menu", "Load a save"), ("menu", "load"), strict=True):
        ticks = []
        for x, (case, name) in enumerate(ORDERS):
            guess = estimate and what == "menu" and case != "minimal"
            old, new = menu_scene(runs, case) if guess else medians(runs, case, what)
            if estimate:
                print(f"{title}, {case}, normal menu: {old:.1f} -> {new:.1f} s, {old / new:.1f}x")
            for side, variant, median, color, label in (
                (-1, "off", old, "#b4b4b4", "Without mod"),
                (1, "on", new, green, "With mod"),
            ):
                seconds = [run[what] for run in runs[case, variant]]
                center = x + side * (width / 2 + 0.015)
                style = {"facecolor": "white", "edgecolor": color, "hatch": "////"} if guess else {"color": color}
                axes.bar(center, median, width, label=label if x == 0 else None, **style)
                axes.bar(center, median, width, facecolor="none", edgecolor=ink, linewidth=0.7)
                spread = [center + (i / (len(seconds) - 1) - 0.5) * width * 0.7 for i in range(len(seconds))]
                if not guess:
                    axes.scatter(spread, seconds, s=7, color="white", edgecolor=ink, linewidth=0.5, zorder=3)
                above = (median if guess else max(seconds)) + 0.6
                axes.text(center, above, f"{'~' if guess else ''}{median:.1f} s", ha="center", color=ink, fontsize=9.5)
            axes.text(
                center,
                above + 2.2,
                f"-{old / new:.1f}x",
                ha="center",
                color=green,
                fontsize=17,
                weight="bold",
            )
            ticks.append(f"{name}\n({'estimated' if guess else f'n = {len(seconds)}'})")
        axes.set_xticks(range(len(ORDERS)), ticks, fontsize=9.5)
        axes.tick_params(axis="x", length=0, pad=6)
        axes.tick_params(axis="y", labelsize=9)
        axes.set_ylim(0, 50 if estimate else 41)
        axes.spines[["top", "right"]].set_visible(False)
        axes.set_title(title, loc="left", fontsize=12, weight="bold", pad=10)
    panels[0].set_ylabel("Time (s)", fontsize=10)
    panels[0].legend(frameon=False, loc="upper right", fontsize=9.5)
    figure.tight_layout(w_pad=2)
    save(figure, file)


def main():
    runs = read_runs()
    draw_overview(runs)
    draw_speedup_minimal(runs, "speedup-minimal.png", estimate=False)
    draw_speedup_minimal(runs, "speedup-normal-menu.png", estimate=True)
    draw_stages(runs)
    draw_fixes()
    for dark, end in ((False, ".png"), (True, "-dark.png")):
        for name, title, what in (("start", "Start to main menu", "menu"), ("load", "Load a save", "load")):
            rows = [(order, medians(runs, case, what)) for case, order in ORDERS]
            draw_minimal(f"{name}-minimal{end}", title, rows, dark=dark)
        rows = [
            ("45 mods", START_MODS),
            ("+20,000\nstats", START_STATS),
            ("+750\npaks", START_PAKS),
            ("+50,000\ntemplates", START_TEMPLATES),
        ]
        draw_minimal("mods" + end, "Start to main menu with more mods", rows, dark=dark)


main()
