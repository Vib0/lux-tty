#!/usr/bin/env python3
"""The cover: cover.py out.png WIDTHxHEIGHT logo.png left.png right.png front.png. The front one is largest."""
import math
import sys

from PIL import Image, ImageDraw, ImageFilter


DUSK = ((58, 50, 92), (172, 122, 140)), (244, 230, 204), [(112, 88, 130), (84, 76, 122), (60, 74, 108), (40, 66, 88)]


def ground(w, h, moon, colors=DUSK):
    """Hills at dusk, with a large moon. Drawn larger, so that the edges come out smooth."""
    finer = 4
    sky, disc, hills = colors
    size, (w, h), moon = (w, h), (w * finer, h * finer), [n * finer for n in moon]
    picture = Image.new("RGB", (w, h))
    draw = ImageDraw.Draw(picture)
    for y in range(h):
        part = min(1, y / h / 0.65)
        draw.line((0, y, w, y), fill=tuple(round(a + (b - a) * part) for a, b in zip(*sky)))
    x, y, r = moon
    draw.ellipse((x - r, y - r, x + r, y + r), fill=disc)
    for n, color in enumerate(hills):
        crest = [(x, h * (0.6 + n * 0.11) + math.sin(x / w * (6 + n) + n * 2) * h * 0.045) for x in range(0, w + 8, 8)]
        draw.polygon(crest + [(w, h), (0, h)], fill=color)
    return picture.resize(size, Image.LANCZOS).convert("RGBA")


def see_through(picture, behind, x, y):
    """The window lets the blurred scene, not the windows under it, through where it shows nothing but its own dark ground."""
    under = behind.crop((x, y, x + picture.width, y + picture.height)).filter(ImageFilter.GaussianBlur(14))
    # Text and icons are lighter than the ground, and stay as they are.
    solid = picture.convert("L").point(lambda v: 204 + min(51, max(0, v - 34) * 2))
    under.paste(picture, (0, 0), solid)
    return under


def buttons(picture, ink=(200, 205, 203)):
    """Minimise, maximise and close, in the room the window left for them: 46 points each."""
    draw = ImageDraw.Draw(picture)
    point = 2
    y, half, line = 22 * point, 5 * point, max(1, round(point))
    for n, x in enumerate(picture.width - (3 - n - 0.5) * 46 * point for n in range(3)):
        if n == 0:
            draw.line((x - half, y, x + half, y), fill=ink, width=line)
        elif n == 1:
            draw.rectangle((x - half, y - half, x + half, y + half), outline=ink, width=line)
        else:
            draw.line((x - half, y - half, x + half, y + half), fill=ink, width=line)
            draw.line((x - half, y + half, x + half, y - half), fill=ink, width=line)


def window(path, points, ink=(200, 205, 203)):
    """A picture of a window, `points` wide, with its buttons."""
    picture = Image.open(path).convert("RGBA")
    # The buttons are measured in the window's own size.
    picture = picture.resize((points * 2, round(picture.height * points * 2 / picture.width)), Image.LANCZOS)
    buttons_at = Image.new("RGBA", (max(1840, picture.width), picture.height))
    buttons_at.paste(picture, (buttons_at.width - picture.width, 0))
    buttons(buttons_at, ink)
    return buttons_at.crop((buttons_at.width - picture.width, 0, buttons_at.width, picture.height))


def place(whole, picture, x, y, wide, radius, through=None):
    """Puts the window on the picture, `wide` pixels wide, with its shadow and edge. `through` changes it first."""
    picture = picture.resize((wide, round(picture.height * wide / picture.width)), Image.LANCZOS)
    box = (x, y, x + wide - 1, y + picture.height - 1)
    shadow = Image.new("L", whole.size)
    ImageDraw.Draw(shadow).rounded_rectangle((box[0], box[1] + radius, box[2], box[3] + radius), radius, fill=110)
    # Only around the window, so that nothing is darkened under a see-through one.
    ImageDraw.Draw(black_mask := Image.new("L", whole.size, 255)).rounded_rectangle(box, radius, fill=0)
    shade = shadow.filter(ImageFilter.GaussianBlur(radius * 1.5))
    black = Image.new("RGBA", whole.size)
    black.putalpha(Image.composite(shade, Image.new("L", whole.size), black_mask))
    whole.alpha_composite(black)
    if through:
        picture = through(picture, x, y)
    mask = Image.new("L", (wide * 4, picture.height * 4))
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, mask.width - 1, mask.height - 1), radius * 4, fill=255)
    mask = mask.resize(picture.size, Image.LANCZOS)
    picture.putalpha(mask)
    whole.alpha_composite(picture, (x, y))
    edge = Image.new("RGBA", mask_size := (wide * 4, picture.height * 4), (70, 84, 90, 0))
    around = (0, 0, mask_size[0] - 1, mask_size[1] - 1)
    ImageDraw.Draw(edge).rounded_rectangle(around, radius * 4, outline=(70, 84, 90, 140), width=6)
    whole.alpha_composite(edge.resize(picture.size, Image.LANCZOS), (x, y))


def main(out, size, logo, *windows):
    w, h = map(int, size.split("x"))
    unit = min(w, h * 1.5)
    left = (w - unit) / 2
    # The moon is partly behind the top right corner of the front window.
    whole = ground(w, h, (left + unit * 0.97, h * 0.1, unit * 0.185))
    scene = whole.copy()
    logo = Image.open(logo).convert("RGBA")
    tall = round(h * 0.1)
    logo = logo.resize((round(logo.width * tall / logo.height), tall), Image.LANCZOS)
    whole.alpha_composite(logo, (round(left + unit * 0.05), round(h * 0.07)))
    places = ((0.04, 0.25, 0.43, 860), (0.06, 0.52, 0.49, 1000), (0.40, 0.22, 0.55, 920))
    for n, (path, (x, y, wide, points)) in enumerate(zip(windows, places)):
        x, y, radius = round(left + unit * x), round(h * y), round(unit * 0.008)
        through = (lambda picture, x, y: see_through(picture, scene, x, y)) if n == 2 else None
        place(whole, window(path, points), x, y, round(unit * wide), radius, through)
    whole.convert("RGB").save(out, optimize=True)


if __name__ == "__main__":
    main(*sys.argv[1:])
