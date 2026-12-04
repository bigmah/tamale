#!/usr/bin/env python3
"""Makes web/macos/AppIcon.icns, the desktop app's icon, from the iOS app's.

The iOS icon fills its square (iOS rounds it itself); a macOS icon is drawn rounded, on
Apple's grid: an 824-point rounded square in the middle of 1024. Run it again when the
iOS icon changes (it takes Pillow, and iconutil, which macOS has):

    python3 web/macos/make-icon.py
"""
import pathlib, subprocess, tempfile
from PIL import Image, ImageDraw

here = pathlib.Path(__file__).resolve().parent
source = here.parents[1] / "apple/Tamale/Resources/Assets.xcassets/AppIcon.appiconset/icon-1024.png"

SIZE, BODY, RADIUS, SCALE = 1024, 824, 185, 4
art = Image.open(source).convert("RGBA").resize((BODY, BODY), Image.LANCZOS)
# Drawn large and shrunk, for smooth corners.
mask = Image.new("L", (BODY * SCALE, BODY * SCALE), 0)
ImageDraw.Draw(mask).rounded_rectangle(
    (0, 0, BODY * SCALE - 1, BODY * SCALE - 1), RADIUS * SCALE, fill=255
)
art.putalpha(mask.resize((BODY, BODY), Image.LANCZOS))
icon = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
offset = (SIZE - BODY) // 2
icon.paste(art, (offset, offset), art)

with tempfile.TemporaryDirectory() as tmp:
    iconset = pathlib.Path(tmp) / "AppIcon.iconset"
    iconset.mkdir()
    for points in (16, 32, 128, 256, 512):
        for scale in (1, 2):
            name = f"icon_{points}x{points}{'@2x' if scale == 2 else ''}.png"
            px = points * scale
            icon.resize((px, px), Image.LANCZOS).save(iconset / name)
    subprocess.run(
        ["iconutil", "-c", "icns", str(iconset), "-o", str(here / "AppIcon.icns")], check=True
    )
print(here / "AppIcon.icns")
