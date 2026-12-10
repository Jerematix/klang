#!/usr/bin/env python3
"""Draws klang's app icon (the struck-note bars on the accent tile) as
assets/icon/klang.png and, on macOS, assets/icon/klang.icns, the iPhone icon
(full bleed, no margin: iOS rounds the corners itself) as
ios/klang/Assets.xcassets/AppIcon.appiconset/icon-1024.png, and the Android
TV banner (the icon and the wordmark on the app's dark ground, 320x180) as
assets/android-res/drawable-xhdpi/tv_banner.png. Needs Pillow."""
import os
import subprocess
import tempfile

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ACCENT = (255, 140, 90)
INK = (14, 13, 16)
ASSETS = os.path.join(os.path.dirname(__file__), "..", "assets")
ROOT = os.path.join(ASSETS, "icon")
# The app's panel colour and primary text (src/lib.rs: PANEL, BG, TEXT).
PANEL = (12, 11, 14)
GROUND = (24, 23, 28)
TEXT = (245, 242, 240)


def draw(size, full_bleed=False):
    """The icon. macOS draws it as is (tile with margin and shadow); iOS wants
    full_bleed: the tile fills the square, the system masks the corners."""
    scale = 4  # draw large, shrink for smooth edges
    big = size * scale
    image = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    if full_bleed:
        tile, radius, inner = (0, 0, big, big), 0, big
    else:
        # macOS icon grid: the tile fills ~80% with a soft shadow below it.
        inset = round(big * 0.1)
        tile, radius, inner = (inset, inset, big - inset, big - inset), big * 0.18, big * 0.8
        shadow = Image.new("RGBA", (big, big), (0, 0, 0, 0))
        ImageDraw.Draw(shadow).rounded_rectangle(
            (tile[0], tile[1] + big * 0.02, tile[2], tile[3] + big * 0.02), radius=radius, fill=(0, 0, 0, 110)
        )
        image.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(big * 0.02)))
    face = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    draw_face = ImageDraw.Draw(face)
    draw_face.rounded_rectangle(tile, radius=radius, fill=ACCENT + (255,))
    # A faint highlight at the top edge.
    gloss = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    ImageDraw.Draw(gloss).rounded_rectangle(tile, radius=radius, fill=(255, 255, 255, 38))
    mask = Image.linear_gradient("L").resize((big, big)).point(lambda v: 255 - v)
    face.alpha_composite(Image.composite(gloss, Image.new("RGBA", (big, big)), mask))
    image.alpha_composite(face)
    # The mark: five bars, one sharp attack, then the ring decays.
    ink = ImageDraw.Draw(image)
    # Sized by the tile, so the mark keeps its proportions in both layouts.
    centre = big / 2
    width = inner * 0.09375
    for index, height in enumerate((0.42, 1.0, 0.74, 0.5, 0.3)):
        x = centre + (index - 2) * inner * 0.15625
        h = height * inner * 0.625
        ink.rounded_rectangle((x - width / 2, centre - h / 2, x + width / 2, centre + h / 2), radius=width / 2, fill=INK)
    return image.resize((size, size), Image.LANCZOS)


def banner(width=320, height=180):
    """The TV launcher's banner: the icon tile on the left, "klang" beside it,
    on the dark ground with a faint accent glow behind the tile."""
    scale = 4
    w, h = width * scale, height * scale
    image = Image.new("RGBA", (w, h), PANEL + (255,))
    ground = Image.linear_gradient("L").rotate(90).resize((w, h))
    image = Image.composite(Image.new("RGBA", (w, h), GROUND + (255,)), image, ground)
    side = round(h * 0.62)
    left = round(w * 0.1)
    top = (h - side) // 2
    glow = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    ImageDraw.Draw(glow).ellipse(
        (left - side * 0.3, top - side * 0.3, left + side * 1.3, top + side * 1.3), fill=ACCENT + (60,)
    )
    image.alpha_composite(glow.filter(ImageFilter.GaussianBlur(side * 0.3)))
    # The icon already carries its own margin and shadow.
    tile = draw(side)
    image.alpha_composite(tile, (left, top))
    font = ImageFont.truetype(os.path.join(ASSETS, "fonts", "Inter-600.ttf"), round(h * 0.3))
    ink = ImageDraw.Draw(image)
    x = left + side + round(w * 0.03)
    ink.text((x, h / 2), "klang", font=font, fill=TEXT + (255,), anchor="lm")
    return image.resize((width, height), Image.LANCZOS).convert("RGB")


def main():
    res = os.path.join(ASSETS, "android-res", "drawable-xhdpi")
    os.makedirs(res, exist_ok=True)
    banner().save(os.path.join(res, "tv_banner.png"))
    os.makedirs(ROOT, exist_ok=True)
    draw(1024).save(os.path.join(ROOT, "klang.png"))
    draw(256).save(os.path.join(ROOT, "klang-256.png"))
    ios = os.path.join(ASSETS, "..", "ios", "klang", "Assets.xcassets", "AppIcon.appiconset", "icon-1024.png")
    # App Store Connect refuses an icon with an alpha channel.
    draw(1024, full_bleed=True).convert("RGB").save(ios)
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
