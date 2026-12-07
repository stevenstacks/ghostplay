"""Make sharp sidebar logo images from the full-size originals.

Lanczos resize on premultiplied alpha (no dark fringes), then a light unsharp mask
to bring back the thin black outlines that a big downscale softens.
Usage: python make_logos.py <ghostplay folder>
"""
import sys
from pathlib import Path
from PIL import Image, ImageFilter

root = Path(sys.argv[1])
jobs = [
    ("brand/ghostplay-icon.png", "app/logo-icon.png", (51, 58)),
    ("brand/ghostplay-icon.png", "app/logo-icon-2x.png", (103, 116)),
    ("brand/ghostplay-text.png", "app/logo-text.png", (170, 56)),
    ("brand/ghostplay-text.png", "app/logo-text-2x.png", (340, 113)),
    ("brand/ghostplay-text.png", "app/logo-text-sm.png", (136, 45)),
    ("brand/ghostplay-text.png", "app/logo-text-sm-2x.png", (272, 90)),
]
for src, dst, size in jobs:
    im = Image.open(root / src).convert("RGBA").convert("RGBa")  # premultiplied
    # two steps: a box reduce to ~2x the target, then Lanczos to the exact size
    step = (size[0] * 2, size[1] * 2)
    if im.width > step[0] * 1.5:
        im = im.resize(step, Image.Resampling.BOX)
    im = im.resize(size, Image.Resampling.LANCZOS).convert("RGBA")
    rgb = im.convert("RGB").filter(ImageFilter.UnsharpMask(radius=0.6, percent=70, threshold=0))
    out = rgb.convert("RGBA")
    out.putalpha(im.getchannel("A"))
    out.save(root / dst, optimize=True)
    print(dst, out.size)
