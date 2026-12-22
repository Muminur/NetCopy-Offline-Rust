"""Generate the README banner (docs/images/banner.svg).

Text is shaped and converted to vector paths from the fonts in src/fonts, so
the SVG has no font dependency. Requires: pip install fonttools uharfbuzz
"""
import io
import os

import uharfbuzz as hb
from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

HERE = os.path.dirname(os.path.abspath(__file__))
FONTS = os.path.join(HERE, "..", "..", "src", "fonts")

W, H = 1280, 320
ICON = 176          # icon edge length
GAP = 52            # space between icon and text
TITLE = "OFFLINE COPY"
TAGLINE = "Mirror websites. Download videos. Keep them offline."


def load(name, **axes):
    font = TTFont(os.path.join(FONTS, name))
    return instancer.instantiateVariableFont(font, axes) if axes else font


def text_path(font, text, size, tracking=0.0):
    """Return (path data, ink left, ink right) with the baseline at y=0."""
    raw = io.BytesIO()
    font.save(raw)
    buf = hb.Buffer()
    buf.add_str(text)
    buf.guess_segment_properties()
    hb.shape(hb.Font(hb.Face(raw.getvalue())), buf, {"kern": True, "liga": False})

    glyphs, order = font.getGlyphSet(), font.getGlyphOrder()
    k = size / font["head"].unitsPerEm
    svg = SVGPathPen(glyphs, ntos=lambda v: f"{v:.1f}".rstrip("0").rstrip("."))
    bounds = BoundsPen(glyphs)
    x = 0.0
    for info, pos in zip(buf.glyph_infos, buf.glyph_positions):
        matrix = (k, 0, 0, -k, x + pos.x_offset * k, -pos.y_offset * k)
        for pen in (svg, bounds):
            glyphs[order[info.codepoint]].draw(TransformPen(pen, matrix))
        x += pos.x_advance * k + tracking
    return svg.getCommands(), bounds.bounds[0], bounds.bounds[2]


title, t0, t1 = text_path(load("Orbitron.ttf", wght=700), TITLE, 92, 3)
mono = load("ShareTechMono.ttf")
_, g0, g1 = text_path(mono, TAGLINE, 30)
# track the tagline so both lines end at the same x
tracking = ((t1 - t0) - (g1 - g0)) / (len(TAGLINE) - 1)
tag, g0, g1 = text_path(mono, TAGLINE, 30, tracking)

# centre icon + text as one group
text_w = max(t1 - t0, g1 - g0)
left = round((W - (ICON + GAP + text_w)) / 2, 1)
tx = left + ICON + GAP
top = (H - ICON) / 2
grid = "".join(f"M{x}.5 0V{H}" for x in range(40, W, 40)) + "".join(
    f"M0 {y}.5H{W}" for y in range(40, H, 40)
)

svg = f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" width="{W}" height="{H}" role="img" aria-labelledby="t d">
<title id="t">Offline Copy</title>
<desc id="d">{TAGLINE} The app icon, a glowing cyan down arrow above a magenta bar, sits to the left of the name.</desc>
<defs>
<clipPath id="card"><rect width="{W}" height="{H}" rx="20"/></clipPath>
<radialGradient id="fade" cx=".5" cy=".5" r=".6"><stop offset="0" stop-color="#fff" stop-opacity=".25"/><stop offset="1" stop-color="#fff"/></radialGradient>
<mask id="m"><rect width="{W}" height="{H}" fill="url(#fade)"/></mask>
<radialGradient id="halo"><stop offset="0" stop-color="#00E5FF" stop-opacity=".13"/><stop offset="1" stop-color="#00E5FF" stop-opacity="0"/></radialGradient>
<linearGradient id="edge"><stop offset="0" stop-color="#00E5FF"/><stop offset=".55" stop-color="#9A6CFF"/><stop offset="1" stop-color="#FF2BD6"/></linearGradient>
<filter id="g1" x="-50%" y="-50%" width="200%" height="200%" color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="9"/></filter>
<filter id="g2" x="-20%" y="-150%" width="140%" height="400%" color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="6"/></filter>
</defs>
<g clip-path="url(#card)">
<rect width="{W}" height="{H}" fill="#040710"/>
<path d="{grid}" stroke="#00E5FF" stroke-opacity=".07" mask="url(#m)"/>
<circle cx="{left + ICON / 2:.1f}" cy="{H / 2:.0f}" r="210" fill="url(#halo)"/>
<rect y="{H - 3}" width="{W}" height="3" fill="url(#edge)"/>
</g>
<g transform="translate({left} {top:.0f}) scale({ICON / 256})">
<rect x="2" y="2" width="252" height="252" rx="46" fill="#070B18" stroke="#00E5FF" stroke-opacity=".82" stroke-width="4"/>
<path d="M108 30h40v92h42l-62 62-62-62h42z" fill="#00E5FF" filter="url(#g1)" opacity=".85"/>
<path d="M108 30h40v92h42l-62 62-62-62h42z" fill="#00E5FF"/>
<rect x="56" y="202" width="144" height="18" rx="9" fill="#FF2BD6" filter="url(#g2)" opacity=".7"/>
<rect x="56" y="202" width="144" height="18" rx="9" fill="#FF2BD6"/>
</g>
<path transform="translate({tx - t0:.1f} 159)" fill="#00E5FF" d="{title}"/>
<path d="M{tx:.1f} 186.5h{text_w:.1f}" stroke="#00E5FF" stroke-opacity=".28"/>
<path d="M{tx:.1f} 186.5h72" stroke="#FF2BD6" stroke-width="3"/>
<path transform="translate({tx - g0:.1f} 230)" fill="#C7D5FF" d="{tag}"/>
</svg>
"""

out = os.path.join(HERE, "banner.svg")
with open(out, "w", encoding="utf-8", newline="\n") as f:
    f.write(svg)
print(f"{out}: {len(svg)} bytes, title {t1 - t0:.0f}px, tagline {g1 - g0:.0f}px, left {left}")
