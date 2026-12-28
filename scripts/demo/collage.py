#!/usr/bin/env python3
"""Puts window pictures on a transparent ground: collage.py out.png width in.png:x:y..., later ones on top.
x and y are in pixels of the result; every window keeps the width given."""
import subprocess
import sys

from PIL import Image, ImageDraw, ImageFilter

MARGIN, RADIUS, BLUR = 64, 20, 22


def main(out, width, parts):
    placed = []
    for part in parts:
        path, x, y = part.rsplit(":", 2)
        picture = Image.open(path).convert("RGBA")
        wide = int(width.split(":")[0])
        if ":" in width:
            wide = int(width.split(":")[len(placed)])
        picture = picture.resize((wide, round(picture.height * wide / picture.width)), Image.LANCZOS)
        placed.append((picture, int(x) + MARGIN, int(y) + MARGIN))
    size = (max(x + p.width for p, x, _ in placed) + MARGIN, max(y + p.height for p, _, y in placed) + MARGIN)
    whole = Image.new("RGBA", size)
    for picture, x, y in placed:
        box = (x, y, x + picture.width - 1, y + picture.height - 1)
        shadow = Image.new("L", size)
        ImageDraw.Draw(shadow).rounded_rectangle((box[0], box[1] + 8, box[2], box[3] + 8), RADIUS, fill=110)
        black = Image.new("RGBA", size)
        black.putalpha(shadow.filter(ImageFilter.GaussianBlur(BLUR)))
        whole.alpha_composite(black)
        mask = Image.new("L", picture.size)
        ImageDraw.Draw(mask).rounded_rectangle((0, 0, picture.width - 1, picture.height - 1), RADIUS, fill=255)
        picture.putalpha(mask)
        whole.alpha_composite(picture, (x, y))
        # A thin edge keeps a dark window apart from a dark page.
        edge = Image.new("RGBA", size)
        ImageDraw.Draw(edge).rounded_rectangle(box, RADIUS, outline=(128, 136, 134, 150), width=2)
        whole.alpha_composite(edge)
    whole.save(out)
    subprocess.run(["pngquant", "--force", "--skip-if-larger", "--quality=60-95", "--output", out, out], check=False)


main(sys.argv[1], sys.argv[2], sys.argv[3:])
