"""Generate the neon icon for offline-copy.exe.

Outputs: assets/icon.ico (multi-size), assets/icon256.png, assets/icon256.rgba
"""
from PIL import Image, ImageDraw, ImageFilter
import os

HERE = os.path.dirname(os.path.abspath(__file__))
S = 8            # supersample factor
W = 256 * S      # canvas
CX = W // 2

CYAN = (0, 229, 255)
MAGENTA = (255, 43, 214)

img = Image.new("RGBA", (W, W), (0, 0, 0, 0))
d = ImageDraw.Draw(img)

# ---- background: deep navy rounded square ----
d.rounded_rectangle([0, 0, W - 1, W - 1], radius=48 * S, fill=(7, 11, 24, 255))

# ---- faint cyan grid clipped to the rounded square ----
grid = Image.new("RGBA", (W, W), (0, 0, 0, 0))
gd = ImageDraw.Draw(grid)
for i in range(1, 6):
    x = i * W // 6
    gd.line([(x, 0), (x, W)], fill=(0, 229, 255, 16), width=max(1, S // 2))
    gd.line([(0, x), (W, x)], fill=(0, 229, 255, 16), width=max(1, S // 2))
mask = Image.new("L", (W, W), 0)
md = ImageDraw.Draw(mask)
md.rounded_rectangle([0, 0, W - 1, W - 1], radius=48 * S, fill=255)
img.paste(grid, (0, 0), Image.composite(grid, Image.new("RGBA", (W, W), (0, 0, 0, 0)), mask).split()[3])

# ---- arrow with real glow (blur layer) ----
arrow = Image.new("RGBA", (W, W), (0, 0, 0, 0))
ad = ImageDraw.Draw(arrow)
shaft_w = 20 * S
ad.rectangle([CX - shaft_w, 30 * S, CX + shaft_w, 132 * S], fill=CYAN + (255,))
ad.polygon([(CX - 62 * S, 122 * S), (CX + 62 * S, 122 * S), (CX, 184 * S)], fill=CYAN + (255,))

glow = arrow.filter(ImageFilter.GaussianBlur(radius=9 * S))
glow_alpha = glow.split()[3].point(lambda a: int(a * 0.85))
glow.putalpha(glow_alpha)
img = Image.alpha_composite(img, glow)
img = Image.alpha_composite(img, arrow)
d = ImageDraw.Draw(img)

# ---- magenta bar under the arrow (with its own soft glow) ----
bar = Image.new("RGBA", (W, W), (0, 0, 0, 0))
bd = ImageDraw.Draw(bar)
bd.rounded_rectangle([56 * S, 202 * S, 200 * S, 220 * S], radius=9 * S, fill=MAGENTA + (255,))
bar_glow = bar.filter(ImageFilter.GaussianBlur(radius=6 * S))
bar_glow.putalpha(bar_glow.split()[3].point(lambda a: int(a * 0.7)))
img = Image.alpha_composite(img, bar_glow)
img = Image.alpha_composite(img, bar)
d = ImageDraw.Draw(img)

# ---- cyan border ----
d.rounded_rectangle([0, 0, W - 1, W - 1], radius=48 * S, outline=(0, 229, 255, 210), width=4 * S)

# ---- downscale and export ----
final = img.resize((256, 256), Image.LANCZOS)
final.save(os.path.join(HERE, "icon.ico"),
           sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
final.save(os.path.join(HERE, "icon256.png"))
with open(os.path.join(HERE, "icon256.rgba"), "wb") as f:
    f.write(final.convert("RGBA").tobytes())
print("icon files written")
