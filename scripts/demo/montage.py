#!/usr/bin/env python3
"""The opening of the recording: the cover, then a few designs.

montage.py designs <dir with montage-*.png> <out dir>
montage.py open <gif from main.sh> <cover.png> <out dir of designs>   replaces the GIF's first frame, in place
"""
import subprocess
import sys
import tempfile

from PIL import Image, ImageFilter

from cover import ground, place, window

W, H = 2240, 1488
# The room the windows fill, so that every design has the same margins.
MARGIN_X, MARGIN_Y = 130, 110


def glass(scene, base):
    """Lets the blurred scene through the window's own ground; what differs from it, such as text, stays solid."""

    def through(picture, x, y):
        under = scene.crop((x, y, x + picture.width, y + picture.height)).filter(ImageFilter.GaussianBlur(16))
        rgb = picture.convert("RGB")
        ground = max(rgb.resize((200, 130), Image.NEAREST).getcolors(26000))[1]
        r, g, b = (channel.point(lambda v, c=c: abs(v - c)) for channel, c in zip(rgb.split(), ground))
        solid = Image.merge("RGB", (r, g, b)).convert("L").point(lambda v: min(255, base + max(0, v - 8) * 4))
        under.paste(picture, (0, 0), solid)
        return under

    return through


def design(out, colors, sun, windows, ink=(200, 205, 203)):
    """windows: (picture, width in points, x, y, width), back to front, in any unit. sun: (x, y, radius) from the front one."""
    pictures = [window(path, points, ink) for path, points, *_ in windows]
    boxes = [(x, y, x + wide, y + wide * p.height / p.width) for p, (_, _, x, y, wide, _) in zip(pictures, windows)]
    left, top = min(b[0] for b in boxes), min(b[1] for b in boxes)
    across, down = max(b[2] for b in boxes) - left, max(b[3] for b in boxes) - top
    unit = min((W - 2 * MARGIN_X) / across, (H - 2 * MARGIN_Y) / down)
    off_x, off_y = (W - across * unit) / 2 - left * unit, (H - down * unit) / 2 - top * unit
    front = boxes[-1]
    at_x = off_x + unit * (front[0] + (front[2] - front[0]) * sun[0])
    at_y = off_y + unit * (front[1] + (front[3] - front[1]) * sun[1])
    scene = ground(W, H, (at_x, at_y, sun[2] * W), colors)
    whole = scene.copy()
    for picture, box, (*_, base) in zip(pictures, boxes, windows):
        x, y = round(off_x + unit * box[0]), round(off_y + unit * box[1])
        place(whole, picture, x, y, round(unit * (box[2] - box[0])), 18, base and glass(scene, base))
    whole.convert("RGB").save(out, optimize=True)


def designs(taken, out):
    p = lambda name: f"{taken}/montage-{name}.png"
    # Cool blue hills under a white moon.
    design(f"{out}/design-1.png", (((34, 54, 86), (138, 176, 196)), (240, 246, 250),
                                   [(108, 146, 170), (78, 116, 144), (54, 88, 118), (34, 62, 88)]),
           (0.93, 0.06, 0.12),
           [(p("nord-files"), 920, 0, 0, 60, None), (p("nord"), 920, 37, 17, 63, 165)])
    # An amber dusk with a low sun.
    design(f"{out}/design-2.png", (((92, 52, 62), (226, 150, 92)), (255, 221, 150),
                                   [(166, 98, 76), (128, 76, 70), (94, 62, 62), (62, 48, 50)]),
           (0.97, 0.62, 0.12),
           [(p("gruvbox-tiles"), 940, 0, 3, 49, None), (p("gruvbox-editor"), 860, 51, 0, 49, None),
            (p("gruvbox"), 920, 21, 22, 60, 195)])
    # A pale morning.
    design(f"{out}/design-3.png", (((180, 180, 202), (240, 220, 208)), (246, 190, 150),
                                   [(186, 182, 196), (160, 168, 180), (138, 156, 160), (112, 136, 138)]),
           (0.12, 0.06, 0.12),
           [(p("light-editor"), 860, 40, 0, 58, None), (p("light"), 920, 0, 17, 62, 148)],
           ink=(70, 66, 96))
    # A night in teal, behind a terminal that has its own picture, blurred.
    design(f"{out}/design-4.png", (((16, 36, 48), (66, 118, 118)), (214, 238, 220),
                                   [(52, 98, 102), (38, 78, 86), (28, 60, 70), (18, 42, 52)]),
           (0.99, 0.1, 0.09),
           [(p("image-files"), 920, 0, 24, 52, 215), (p("image"), 920, 34, 0, 66, None)])


def open_with(gif, cover, made):
    """The cover and the designs in place of the GIF's first frame."""
    with tempfile.TemporaryDirectory() as work:
        stills = [Image.open(path).convert("RGB").resize((1120, 744), Image.LANCZOS)
                  for path in [cover, *(f"{made}/design-{n}.png" for n in range(1, 5))]]
        # Plain cuts: a crossfade made the file several times as large.
        args = []
        for n, picture in enumerate(stills):
            # Each has colours of its own: one palette for all would leave the skies in stripes.
            picture.save(f"{work}/{n}.png")
            subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-i", f"{work}/{n}.png", "-vf",
                            "split[a][b];[a]palettegen=stats_mode=full:reserve_transparent=0[p];[b][p]paletteuse=dither=none",
                            "-frames:v", "1", "-update", "1", f"{work}/{n}.gif"], check=True)
            args += [f"-d{160 if n == 0 else 110}", f"{work}/{n}.gif"]
        subprocess.run(["gifsicle", "--no-warnings", gif, "--delete", "#0", "-o", f"{work}/rest.gif"], check=True)
        subprocess.run(["gifsicle", "--no-warnings", "--loopcount=forever", *args, "--same-delay", f"{work}/rest.gif", "-O3",
                        "-o", gif], check=True)


if __name__ == "__main__":
    {"designs": designs, "open": open_with}[sys.argv[1]](*sys.argv[2:])
