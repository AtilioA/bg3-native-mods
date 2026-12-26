"""Side-by-side stopwatch video from two recorded runs. Usage: render.py WITHOUT.json WITH.json OUT.mp4

Footage and times come only from the run JSON files (and the videos they name). The result card shows the medians of
all usable runs of the two variants in the same folders.
"""

import json
import math
import pathlib
import subprocess
import sys

from PIL import Image, ImageDraw, ImageFilter, ImageFont

import summary

WIDTH, HEIGHT, FPS = 1920, 1080, 60
PICTURE = (880, 660)  # 4:3, as the game's window
LEFT, RIGHT, TOP = 60, 980, 200
# Client pixels of a 1024x768 game window that show the account name: in the main menu, and along the way of the
# sign-in popup, which slides up and down. The popup's times differ per run: "popup" in the run JSON, [from, to] in
# seconds after process creation, found by looking at the recording.
MENU_NAME, POPUP_NAME = (876, 684, 1000, 722), (892, 592, 984, 768)
BACKGROUND, WHITE, DIM, ACCENT = (
    (16, 18, 24),
    (240, 242, 246),
    (150, 156, 170),
    (80, 220, 128),
)
FONTS = pathlib.Path(r"C:\Windows\Fonts")
TITLE_SECONDS, RESULT_SECONDS, HOLD_SECONDS = (
    2.5,
    7,
    4,
)  # hold: the menu appears 1.6 s after its state
# By the right side's variant: the headings of the two videos' sides and result columns, and more small print
LABELS = {
    "with": (
        ("Without LoadSpeedup", "With LoadSpeedup"),
        ("Without", "With LoadSpeedup"),
        None,
    ),
    "everything": (
        ("Before", "After"),
        ("Before", "After"),
        "After: LoadSpeedup, UISwitchCache 1.0.1 and a faster Script Extender start-up search.",
    ),
}
LABELS["with_no_skip"] = LABELS["with"]


def font(name, size):
    return ImageFont.truetype(str(FONTS / name), size)


CLOCK = font("consolab.ttf", 124)


def state(row, side, name, after=0.0):
    """Seconds after process creation at which `side` first reached `name`."""
    return next(at for at, who, what in row["states"] if who == side and what == name and at > after)


class Run:
    def __init__(self, path):
        self.path = pathlib.Path(path)
        data = json.loads(self.path.read_text(encoding="utf-8"))
        assert not data["discard"], f"{path} was thrown away: {data['discard']}"
        self.data, self.row = data, data["row"]
        self.video = self.path.parent / data["video"]
        assert self.video.exists(), self.video
        # The game's window: only its client area is shown, and nothing before it was there.
        views = data.get("window") or []
        # The extender's console counts as the game's window before and after it: the game's is held longest.
        ends = [at for at, _ in views[1:]] + data["flashes"]["unix"][1:]
        held = [(end - at, area) for (at, area), end in zip(views, ends)]
        self.area = max(held)[1] if views else None
        self.seen = next(at for at, area in views if area == self.area) - data["created"] + 0.3 if views else 0.0

    def video_time(self, at):
        """Video time of `at` seconds after process creation."""
        return self.data["created"] + at - self.data["offset"]

    def sections(self):
        """For boot and load: (start, measured value, last moment with footage of this phase)."""
        row = self.row
        menu = row["menu"]
        start = state(row, "client", "StartServer", menu)
        running = state(row, "client", "Running", start)
        assert abs(running - start - row["load"]) < 0.01, "load does not match the states"
        # The screen changes when the load begins; after Running the game stays for `hold` seconds.
        leaving = min(state(row, "client", "StartLoading", menu), start)
        end = self.data["flashes"]["unix"][1] - self.data["created"]
        return {
            "boot": (0.0, menu, leaving - 0.1),
            "load": (
                start,
                row["load"],
                min(running + self.data["hold"] - 0.2, end - 0.1),
            ),
        }


class Footage:
    """Frame k is what was on screen k/60 s after video time `start`."""

    def __init__(self, video, start, count, area=None):
        assert start >= 0, "the recording starts after the section"
        chain = f"settb=AVTB,setpts=PTS-{start:.6f}/TB,fps={FPS}:start_time=0:round=up,"
        if area:
            x, y, width, height = area
            chain += f"crop={width}:{height}:{x}:{y}:exact=1,"
        chain += f"scale={PICTURE[0]}:{PICTURE[1]}:flags=area"
        command = [
            "ffmpeg",
            "-v",
            "error",
            "-i",
            str(video),
            "-vf",
            chain,
            "-fps_mode",
            "passthrough",
        ]
        command += [
            "-frames:v",
            str(count),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "pipe:1",
        ]
        self.process = subprocess.Popen(command, stdout=subprocess.PIPE)
        self.frame = None

    def read(self):
        data = self.process.stdout.read(PICTURE[0] * PICTURE[1] * 3)
        if len(data) == PICTURE[0] * PICTURE[1] * 3:
            self.frame = Image.frombytes("RGB", PICTURE, data)
        assert self.frame, "no footage for this section"  # at the end: the last good frame
        return self.frame

    def close(self):
        # Not killed: an ffmpeg.exe on PATH can be a shim, and killing it leaves the real one behind.
        self.process.communicate()


def masked(picture, run, at):
    """Blur where the account name is `at` seconds after process creation."""
    if not run.area:  # synthetic footage
        return picture
    assert run.area[2:] == [1024, 768], f"the account name positions are unknown for the window {run.area}"
    start, end = run.data["popup"]
    boxes = [POPUP_NAME] if start <= at <= end else []
    if at >= run.row["menu"] + 1:  # the menu shows from about 1.6 s after its state
        boxes.append(MENU_NAME)
    picture = picture.copy()
    for box in boxes:
        scaled = tuple(round(value * PICTURE[0] / 1024) for value in box)
        picture.paste(picture.crop(scaled).filter(ImageFilter.GaussianBlur(9)), scaled[:2])
    return picture


def card(test):
    image = Image.new("RGB", (WIDTH, HEIGHT), BACKGROUND)
    draw = ImageDraw.Draw(image)
    if test:
        draw.text(
            (WIDTH - 24, 24),
            "TEST: synthetic footage",
            font=font("segoeuib.ttf", 34),
            fill=(255, 170, 0),
            anchor="rt",
        )
    return image, draw


def text(draw, x, y, string, size, fill=WHITE, bold=False, anchor="mm"):
    draw.text(
        (x, y),
        string,
        font=font("segoeuib.ttf" if bold else "segoeui.ttf", size),
        fill=fill,
        anchor=anchor,
    )


def clock(t, value):
    """What a stopwatch shows `t` seconds in: (text, stopped)."""
    stopped = t >= value
    return f"{value if stopped else t:.2f}", stopped


def difference(without, with_):
    return f"{'-' if with_ <= without else '+'}{abs(without - with_):.1f} s"


def section(name, heading, runs, write, test):
    parts = [run.sections()[name] for run in runs]
    values = [value for _, value, _ in parts]
    length = math.ceil(max(values) * FPS) + HOLD_SECONDS * FPS + 1
    feeds = [Footage(run.video, run.video_time(start), length, run.area) for run, (start, _, _) in zip(runs, parts)]
    black = Image.new("RGB", PICTURE)
    pictures = [None, None]
    try:
        for k in range(length):
            t = k / FPS
            image, draw = card(test)
            text(draw, WIDTH // 2, 68, heading, 60, bold=True)
            for side, (x, feed, (start, value, limit)) in enumerate(zip((LEFT, RIGHT), feeds, parts)):
                if pictures[side] is None or start + t <= limit:
                    pictures[side] = feed.read()
                run = runs[side]
                shown_picture = pictures[side] if start + min(t, limit - start) >= run.seen else black
                if name == "load" and run.area and t < 0.15:  # the mods question, with a list of mods, on its way out
                    shown_picture = black
                image.paste(
                    masked(shown_picture, run, min(t, limit)) if name == "boot" else shown_picture,
                    (x, TOP),
                )
                middle = x + PICTURE[0] // 2
                text(
                    draw,
                    middle,
                    158,
                    LABELS[runs[1].data["variant"]][0][side],
                    46,
                    bold=True,
                )
                shown, stopped = clock(t, value)
                width = len(f"{max(values):.2f}")  # padded, so the digits do not move
                draw.text(
                    (middle, 938),
                    shown.rjust(width),
                    font=CLOCK,
                    fill=ACCENT if stopped else WHITE,
                    anchor="mm",
                )
            if t >= max(values):
                text(
                    draw,
                    RIGHT + PICTURE[0] // 2,
                    1038,
                    difference(*values),
                    56,
                    ACCENT,
                    bold=True,
                )
            write(image)
    finally:
        for feed in feeds:
            feed.close()


def title(write, test):
    image, draw = card(test)
    text(draw, WIDTH // 2, 480, "Baldur's Gate 3: loading times", 92, bold=True)
    text(draw, WIDTH // 2, 620, "Same PC, same mods, same save", 52, DIM)
    for _ in range(round(TITLE_SECONDS * FPS)):
        write(image)


def result(runs, write, test):
    (count, without), (other, with_) = (summary.medians(run.path.parent, run.data["variant"]) for run in runs)
    _, columns, extra = LABELS[runs[1].data["variant"]]
    image, draw = card(test)
    text(draw, WIDTH // 2, 150, "Result", 80, bold=True)
    text(draw, 800, 330, columns[0], 44, DIM, bold=True)
    text(draw, 1180, 330, columns[1], 44, DIM, bold=True)
    text(draw, 1630, 330, "Saved", 44, DIM, bold=True)
    for y, key, name in (
        (500, "menu", "Start to main menu"),
        (710, "load", "Loading a save"),
    ):
        a, b = round(without[key], 2), round(with_[key], 2)  # so the card adds up
        draw.line((140, y - 105, WIDTH - 140, y - 105), fill=(52, 57, 70), width=2)
        text(draw, 140, y, name, 52, anchor="lm")
        for x, value, fill in ((800, a, WHITE), (1180, b, ACCENT)):
            draw.text(
                (x, y),
                f"{value:.2f} s",
                font=font("consolab.ttf", 76),
                fill=fill,
                anchor="mm",
            )
        if extra:
            text(draw, 1630, y + 100, f"{a / b:.1f}x as fast", 40, ACCENT)
        text(
            draw,
            1630,
            y - 30,
            f"{abs(a - b):.1f} s" if b <= a else difference(a, b),
            68,
            ACCENT,
            bold=True,
        )
        text(
            draw,
            1630,
            y + 48,
            f"{abs(a - b) / a:.0%} {'less' if b <= a else 'more'} time".replace("%", " %"),
            40,
        )
    number = f"{count} runs each" if count == other else f"{count} and {other} runs"
    notes = [
        f"Medians of {number} on one PC. The runs shown are the ones closest to the median.",
        "Clocks follow the game's own state; the picture appears 0.6 to 1.6 s later on both sides.",
        "The first load after a change of mods takes longer, because the story cache is empty.",
    ]
    if extra:
        notes.append(extra)
    for row, note in enumerate(notes):
        text(
            draw,
            WIDTH // 2,
            (880 if extra else 920) + row * (46 if extra else 50),
            note,
            32 if not extra else 30,
            DIM,
        )
    for _ in range(RESULT_SECONDS * FPS):
        write(image)


def render(without, with_, out):
    runs = [Run(without), Run(with_)]
    test = any(run.data.get("test") for run in runs)
    out = pathlib.Path(out)
    out.parent.mkdir(parents=True, exist_ok=True)
    command = [
        "ffmpeg",
        "-v",
        "error",
        "-y",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        f"{WIDTH}x{HEIGHT}",
    ]
    command += [
        "-r",
        str(FPS),
        "-i",
        "pipe:0",
        "-vf",
        "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p",
    ]
    command += [
        "-c:v",
        "libx264",
        "-preset",
        "medium",
        "-crf",
        "18",
        "-colorspace",
        "bt709",
        "-color_primaries",
        "bt709",
    ]
    command += ["-color_trc", "bt709", "-movflags", "+faststart", "-an", str(out)]
    encoder = subprocess.Popen(command, stdin=subprocess.PIPE)

    def write(image):
        encoder.stdin.write(image.tobytes())

    try:
        title(write, test)
        section("boot", "Starting the game", runs, write, test)
        section("load", "Loading a save", runs, write, test)
        result(runs, write, test)
    finally:
        encoder.stdin.close()
        code = encoder.wait()
    assert code == 0, "the encoder failed"


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    render(*sys.argv[1:])
