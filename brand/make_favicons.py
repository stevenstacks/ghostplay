"""Make sharp small icons (window title bar, taskbar) from the ghost original.

At 16-32 px the dark rounded tile and the glow turn into mush, so the small sizes
show only the ghost, as large as the square allows. 48 px and up keep the tile
(app/icon-512.png). Writes app/favicon-16/24/32/48.png and app/icon.ico.
Usage: python make_favicons.py <ghostplay folder>
"""
import sys
from pathlib import Path
from PIL import Image, ImageFilter

root = Path(sys.argv[1])
ghost = Image.open(root / "brand/ghostplay-icon.png").convert("RGBA")
ghost = ghost.crop(ghost.getbbox())          # remove empty margins
tile = Image.open(root / "app/icon-512.png").convert("RGBA")


def sharp_resize(im, size, amount=80):
    im = im.convert("RGBa")                  # premultiplied alpha: no dark fringes
    if im.width > size[0] * 3:
        im = im.resize((size[0] * 2, size[1] * 2), Image.Resampling.BOX)
    im = im.resize(size, Image.Resampling.LANCZOS).convert("RGBA")
    rgb = im.convert("RGB").filter(ImageFilter.UnsharpMask(radius=0.5, percent=amount, threshold=0))
    out = rgb.convert("RGBA")
    out.putalpha(im.getchannel("A"))
    return out


def ghost_square(px):
    # ghost fills the square height (1 px margin), centered horizontally
    h = px - 2 if px >= 24 else px
    w = round(ghost.width * h / ghost.height)
    g = sharp_resize(ghost, (w, h), 130)          # small sizes need more sharpening
    sq = Image.new("RGBA", (px, px), (0, 0, 0, 0))
    sq.alpha_composite(g, ((px - w) // 2, (px - h) // 2))
    return sq


small = {px: ghost_square(px) for px in (16, 24, 32, 48)}
for px in (16, 24, 32, 48):                   # exact sizes: the taskbar is 24 px at 100% scale
    small[px].save(root / f"app/favicon-{px}.png", optimize=True)
big = {px: sharp_resize(tile, (px, px)) for px in (48, 64, 256)}
images = [small[16], small[24], small[32], big[48], big[64], big[256]]
# Pillow writes one ICO entry per size; pass the hand-made images so each size is our own
images[-1].save(root / "app/icon.ico", format="ICO", sizes=[(i.width, i.height) for i in images],
                append_images=images[:-1])
print("favicon-16, favicon-32, icon.ico:", [i.size for i in images])
