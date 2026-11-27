#!/usr/bin/env python3
"""Draws klang's app icon (the struck-note bars on the accent tile) as
assets/icon/klang.png and, on macOS, assets/icon/klang.icns. Needs Pillow."""
import os
import subprocess
import tempfile

from PIL import Image, ImageDraw, ImageFilter

ACCENT = (255, 140, 90)
INK = (14, 13, 16)
ROOT = os.path.join(os.path.dirname(__file__), "..", "assets", "icon")


def draw(size):
    scale = 4  # draw large, shrink for smooth edges
    big = size * scale
    image = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    # macOS icon grid: the tile fills ~80% with a soft shadow below it.
    inset = round(big * 0.1)
    tile = (inset, inset, big - inset, big - inset)
    shadow = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    ImageDraw.Draw(shadow).rounded_rectangle(
        (tile[0], tile[1] + big * 0.02, tile[2], tile[3] + big * 0.02), radius=big * 0.18, fill=(0, 0, 0, 110)
    )
    image.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(big * 0.02)))
    face = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    draw_face = ImageDraw.Draw(face)
    draw_face.rounded_rectangle(tile, radius=big * 0.18, fill=ACCENT + (255,))
    # A faint highlight at the top edge.
    gloss = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    ImageDraw.Draw(gloss).rounded_rectangle(tile, radius=big * 0.18, fill=(255, 255, 255, 38))
    mask = Image.linear_gradient("L").resize((big, big)).point(lambda v: 255 - v)
    face.alpha_composite(Image.composite(gloss, Image.new("RGBA", (big, big)), mask))
    image.alpha_composite(face)
    # The mark: five bars, one sharp attack, then the ring decays.
    ink = ImageDraw.Draw(image)
    centre = big / 2
    width = big * 0.075
    for index, height in enumerate((0.42, 1.0, 0.74, 0.5, 0.3)):
        x = centre + (index - 2) * big * 0.125
        h = height * big * 0.5
        ink.rounded_rectangle((x - width / 2, centre - h / 2, x + width / 2, centre + h / 2), radius=width / 2, fill=INK)
    return image.resize((size, size), Image.LANCZOS)


def main():
    os.makedirs(ROOT, exist_ok=True)
    draw(1024).save(os.path.join(ROOT, "klang.png"))
    draw(256).save(os.path.join(ROOT, "klang-256.png"))
    if subprocess.run(["which", "iconutil"], capture_output=True).returncode != 0:
        return
    with tempfile.TemporaryDirectory() as temp:
        iconset = os.path.join(temp, "klang.iconset")
        os.makedirs(iconset)
        for size in (16, 32, 128, 256, 512):
            draw(size).save(os.path.join(iconset, f"icon_{size}x{size}.png"))
            draw(size * 2).save(os.path.join(iconset, f"icon_{size}x{size}@2x.png"))
        subprocess.run(["iconutil", "-c", "icns", iconset, "-o", os.path.join(ROOT, "klang.icns")], check=True)


if __name__ == "__main__":
    main()
