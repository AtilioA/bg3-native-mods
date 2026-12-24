"""Test flash detection and render.py with synthetic recordings. No game, no screen. Usage: test_synthetic.py

Every synthetic frame carries its number as a row of black and white squares, so the footage time behind each clock
can be read back from the finished video. Writes out/showcase/test/ (all of it a test) with PNG frames to look at.
"""

import json
import math
import shutil
import subprocess

import record
import render
import summary

DIR = record.OUT / "test"
SIZE = (1280, 720)
BITS = 12
EPOCH = 1_000_000_000.0  # Unix time of video time 0
CREATED = 4.0  # video time at which the pretend process starts
HOLD = 3


def ffmpeg(*arguments):
    subprocess.run(["ffmpeg", "-v", "error", "-y", *arguments], check=True)


def synthetic(name, variant, menu, load):
    start = menu + HOLD + 0.02
    running = start + load
    closed = running + HOLD
    first, second = 2.0, CREATED + closed + 0.5
    chain = [
        "drawtext=fontfile='C\\:/Windows/Fonts/consolab.ttf':text='%{pts\\:flt}':fontsize=120:fontcolor=white:box=1:boxcolor=black:x=40:y=40",
        "drawbox=x=0:y=600:w=iw:h=104:color=black:t=fill",
    ]
    chain += [
        f"drawbox=x={20 + 80 * bit}:y=620:w=64:h=64:color=white:t=fill:enable='gte(mod(n\\,{2 ** (bit + 1)})\\,{2**bit})'"
        for bit in range(BITS)
    ]
    chain += [f"drawbox=color=white:t=fill:enable='between(t\\,{at - 0.001}\\,{at + 0.199})'" for at in (first, second)]
    # A variable frame rate: stretches at 30 and at 60 frames a second, never two frames missing in a row.
    chain += ["select='not(mod(n\\,2)*lt(mod(n\\,46)\\,22))'"]
    video = DIR / f"{name}.mkv"
    source = f"testsrc=size={SIZE[0]}x{SIZE[1]}:rate=60:duration={second + 1:.3f}"
    ffmpeg(
        "-f",
        "lavfi",
        "-i",
        source,
        "-vf",
        ",".join(chain),
        "-c:v",
        "libx264",
        "-preset",
        "veryfast",
        "-fps_mode",
        "vfr",
        str(video),
    )

    found = record.flashes(video)
    offset, reason = record.tie([EPOCH + first, EPOCH + second], found)
    assert not reason, reason
    assert abs(found[0] - first) < 0.04 and abs(found[-1] - second) < 0.04, found
    states = [
        [0.5, "client", "InitMenu"],
        [menu - 0.5, "client", "StartLoading"],
        [menu, "client", "Menu"],
        [start - 0.02, "client", "StartLoading"],
        [start, "client", "StartServer"],
        [running, "client", "Running"],
    ]
    data = {
        "test": True,
        "variant": variant,
        "video": video.name,
        "hold": HOLD,
        "created": EPOCH + CREATED,
        "offset": offset,
        "flashes": {"unix": [EPOCH + first, EPOCH + second], "video": found},
        "row": {"menu": menu, "load": load, "states": states},
        "discard": [],
    }
    path = DIR / f"{name}.json"
    path.write_text(json.dumps(data, indent=1), encoding="utf-8")
    print(f"{name}: flashes at {found}, offset off by {offset - EPOCH:+.4f} s")
    return path


def frame_numbers(out, indexes):
    """The source frame number shown on both sides in each output frame of `indexes`."""
    command = ["ffmpeg", "-v", "error", "-i", str(out), "-f", "rawvideo", "-pix_fmt", "gray", "pipe:1"]
    process = subprocess.Popen(command, stdout=subprocess.PIPE)
    found, count, size = {}, 0, render.WIDTH * render.HEIGHT
    while len(data := process.stdout.read(size)) == size:
        if count in indexes:
            numbers = []
            for left in (render.LEFT, render.RIGHT):
                y = render.TOP + round((620 + 32) * render.PICTURE[1] / SIZE[1])
                xs = (left + round((20 + 80 * bit + 32) * render.PICTURE[0] / SIZE[0]) for bit in range(BITS))
                numbers.append(sum(1 << bit for bit, x in enumerate(xs) if data[y * render.WIDTH + x] > 128))
            found[count] = numbers
        count += 1
    assert process.wait() == 0
    return found, count


def main():
    assert record.tie([10.0, 20.0], [1.0, 11.06])[0] is None, "flashes 0.06 s apart must be refused"
    assert record.tie([10.0, 20.0], [1.0])[0] is None
    assert render.clock(3.999, 4.0) == ("4.00", False) and render.clock(9.0, 4.0) == ("4.00", True)
    shutil.rmtree(DIR, ignore_errors=True)
    DIR.mkdir(parents=True)
    without = synthetic("TEST-without", "without", 6.0, 8.0)
    with_ = synthetic("TEST-with", "with", 4.0, 5.0)
    assert summary.closest(DIR, "with") == with_
    out = DIR / "TEST-comparison.mp4"
    render.render(without, with_, out)

    runs = [render.Run(without), render.Run(with_)]
    offset = round(render.TITLE_SECONDS * render.FPS)
    sections = {}
    for name in ("boot", "load"):
        longest = max(run.sections()[name][1] for run in runs)
        length = math.ceil(longest * render.FPS) + render.HOLD_SECONDS * render.FPS + 1
        sections[name] = (offset, length)
        offset += length
    total = offset + render.RESULT_SECONDS * render.FPS
    wanted = {first + k for first, length in sections.values() for k in range(length)}
    shown, count = frame_numbers(out, wanted)
    assert count == total, (count, total)
    for name, (first, length) in sections.items():
        worst = [0.0, 0.0]
        for k in range(length):
            for side, run in enumerate(runs):
                start, _, limit = run.sections()[name]
                t = min(k / render.FPS, limit - start)  # frozen after the limit
                off = shown[first + k][side] - run.video_time(start + t) * 60
                worst[side] = off if abs(off) > abs(worst[side]) else worst[side]
        print(
            f"{name}: {length} frames, footage at worst {worst[0]:+.2f} / {worst[1]:+.2f} source frames from the clock"
        )
        assert max(map(abs, worst)) <= 2, worst

    # Frames to look at: each section's middle, plus the moments where something changes.
    boot, load = sections["boot"][0], sections["load"][0]
    frames = {
        "1-title": 60,
        "2-boot-start": boot,
        "2-boot-middle": boot + 3 * 60,
        "2-boot-before-right-stops": boot + 4 * 60 - 1,
        "2-boot-right-stopped": boot + 4 * 60,
        "2-boot-before-left-stops": boot + 6 * 60 - 1,
        "2-boot-end": boot + sections["boot"][1] - 1,
        "3-load-start": load,
        "3-load-middle": load + 6 * 60,
        "3-load-end": load + sections["load"][1] - 1,
        "4-result": total - 60,
    }
    for name, index in frames.items():
        ffmpeg("-i", str(out), "-vf", f"select=eq(n\\,{index})", "-frames:v", "1", str(DIR / f"TEST-{name}.png"))
    probe = [
        "ffprobe",
        "-v",
        "error",
        "-show_entries",
        "stream=codec_name,width,height,r_frame_rate,pix_fmt:format=duration",
    ]
    print(
        subprocess.run([*probe, "-of", "compact", str(out)], check=True, capture_output=True, text=True).stdout.strip()
    )
    print(f"passed; frames in {DIR}")


if __name__ == "__main__":
    main()
