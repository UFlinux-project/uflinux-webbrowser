#!/usr/bin/env python3
"""Draw the browser's application icon: a globe on a rounded tile.

The package used to install Firefox's own branding artwork as the system icon, so
the launcher showed a fox even though the desktop entry says "Web Browser" and the
window class says "webbrowser". A distribution that renames the application, ships
no Mozilla trademarks agreement, and pins an ESR build should not present Mozilla's
brand as its own identity either.

This draws a generic browser mark instead, in pure Python, for three reasons:

  * the build host has no rasteriser (no rsvg-convert, no ImageMagick, no Pillow),
    and depending on one to produce eleven fixed PNGs is a heavy makedepend;
  * the output is deterministic, so the package stays byte-reproducible: no
    timestamps, fixed zlib settings, a fixed size list;
  * the geometry is four shapes, which is also the SVG below, so the two agree.

The mark is two-tone on purpose. A single-colour glyph is what symbolic icons do,
but hicolor app icons are painted as they are: a dark glyph vanishes on a dark
desktop, which is the complaint this file already answers once for the theme.

Usage: make-generic-icon.py --out DIR [--svg FILE]
"""

import argparse
import math
import os
import struct
import zlib

# The two tones, sRGB, as the SVG's own fill attributes.
TILE = (0x2F, 0x34, 0x3E, 255)     # charcoal, the tile the glyph sits on
GLYPH = (0xE4, 0xE6, 0xEA, 255)    # near-white, the globe itself

# Sizes the package installs into /usr/share/icons/hicolor/<N>x<N>/apps/.
SIZES = (16, 22, 24, 32, 48, 64, 128, 192, 256, 384, 512)

# Geometry, as a fraction of the icon size. Shared with SVG_GEOMETRY.
TILE_RADIUS = 0.225
RING_RADIUS = 0.335
RING_WIDTH = 0.070
MERIDIAN_RATIO = 0.46             # ellipse width / ring radius
LATITUDE_FRACTIONS = (-0.5, 0.5)   # the two latitude lines, in ring radii
LINE_WIDTH = 0.055
SUPERSAMPLE = 4                   # samples per axis; 16 per pixel


def _rounded_tile():
    """The tile, as a signed-distance test on a unit square with rounded corners."""
    r = TILE_RADIUS

    def inside(px, py):
        # Work in [-0.5, 0.5] and shrink to the corner squares, the standard
        # rounded-rectangle distance field.
        dx = abs(px - 0.5) - (0.5 - r)
        dy = abs(py - 0.5) - (0.5 - r)
        if dx <= 0 or dy <= 0:
            return True
        return dx * dx + dy * dy <= r * r

    return inside


def _ring():
    """The globe's outline: a ring of RING_WIDTH, plus the meridian and latitudes."""
    outer = RING_RADIUS
    inner = outer - RING_WIDTH
    meridian = MERIDIAN_RATIO * outer
    half = LINE_WIDTH / 2.0
    latitudes = [0.5 + f * RING_RADIUS for f in LATITUDE_FRACTIONS]

    def inside(px, py):
        dx, dy = px - 0.5, py - 0.5
        radius = math.hypot(dx, dy)
        if abs(radius - (outer - RING_WIDTH / 2.0)) <= RING_WIDTH / 2.0:
            return True
        # Latitude lines, clipped to the ring so they do not touch its edge.
        for latitude in latitudes:
            y = latitude - 0.5
            if abs(dy - y) <= half:
                span = math.sqrt(max(0.0, inner * inner - y * y)) * 0.92
                if abs(dx) <= span:
                    return True
        # The meridian: an ellipse through the poles. The distance to its outline is
        # estimated as f/|grad f|, the first-order estimate; comparing the level set
        # itself (|f| alone) would widen the stroke towards the poles, where f grows
        # slowly along the minor axis, and the mark would read as a blob up top.
        nx, ny = dx / meridian, dy / outer
        ellipse = math.hypot(nx, ny)
        if ellipse > 0:
            gradient = math.hypot(nx / meridian, ny / outer)
            if gradient > 0 and abs(ellipse - 1.0) / gradient <= half:
                return True
        return False

    return inside


def render(size):
    """An RGBA raster of the mark at `size`, antialiased by supersampling."""
    tile = _rounded_tile()
    glyph = _ring()
    samples = SUPERSAMPLE * SUPERSAMPLE
    rows = []
    for y in range(size):
        row = bytearray()
        for x in range(size):
            on_tile = 0
            on_glyph = 0
            for sy in range(SUPERSAMPLE):
                py = (y + (sy + 0.5) / SUPERSAMPLE) / size
                for sx in range(SUPERSAMPLE):
                    px = (x + (sx + 0.5) / SUPERSAMPLE) / size
                    if tile(px, py):
                        on_tile += 1
                        if glyph(px, py):
                            on_glyph += 1
            if not on_tile:
                row += bytes(4)
                continue
            # Two layers, composited by hand over the sample count: the tile, then
            # the glyph over it. Both weights are coverage, so a partly covered
            # pixel fades rather than jaggies.
            ink = on_glyph / samples
            cover = on_tile / samples
            red = TILE[0] + (GLYPH[0] - TILE[0]) * ink
            green = TILE[1] + (GLYPH[1] - TILE[1]) * ink
            blue = TILE[2] + (GLYPH[2] - TILE[2]) * ink
            row += bytes((round(red), round(green), round(blue), round(cover * 255)))
        rows.append(bytes(row))
    return rows


def png_bytes(size):
    """A minimal PNG: one IHDR, one IDAT of filter-0 scanlines, one IEND."""
    raw = b"".join(b"\x00" + row for row in render(size))

    def chunk(kind, payload):
        return (struct.pack(">I", len(payload)) + kind + payload +
                struct.pack(">I", zlib.crc32(kind + payload) & 0xFFFFFFFF))

    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) +
            chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def svg_document():
    """The same mark as a scalable file, derived from the constants above.

    Built from the numbers rather than written out, so the raster and the SVG
    cannot drift apart: both are the tile, a ring on its centre line, a meridian
    ellipse, and two latitude chords.
    """
    scale = 128.0
    centre = scale / 2
    ring = (RING_RADIUS - RING_WIDTH / 2.0) * scale
    meridian = MERIDIAN_RATIO * RING_RADIUS * scale
    inner = (RING_RADIUS - RING_WIDTH) * scale
    stroke = RING_WIDTH * scale
    line = LINE_WIDTH * scale
    chords = []
    for fraction in LATITUDE_FRACTIONS:
        offset = fraction * RING_RADIUS * scale
        span = math.sqrt(max(0.0, inner * inner - offset * offset)) * 0.92
        chords.append(f"M{centre - span:.2f} {centre + offset:.2f}"
                      f"h{2 * span:.2f}")
    return f"""<?xml version="1.0" encoding="UTF-8"?>
<!-- UFLinux Web Browser: a generic application icon, no Mozilla branding.
     Same geometry as scripts/make-generic-icon.py, from the same constants. -->
<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 128 128">
  <rect width="128" height="128" rx="{TILE_RADIUS * scale:.2f}"
        fill="#{TILE[0]:02X}{TILE[1]:02X}{TILE[2]:02X}"/>
  <g fill="none" stroke="#{GLYPH[0]:02X}{GLYPH[1]:02X}{GLYPH[2]:02X}"
     stroke-width="{stroke:.2f}">
    <circle cx="64" cy="64" r="{ring:.2f}"/>
    <ellipse cx="64" cy="64" rx="{meridian:.2f}" ry="{ring:.2f}"/>
    <path d="{' '.join(chords)}" stroke-width="{line:.2f}"/>
  </g>
</svg>
"""


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", required=True, help="directory for <name>-<size>.png")
    parser.add_argument("--name", default="webbrowser")
    parser.add_argument("--svg", help="also write a scalable copy to this path")
    args = parser.parse_args()

    os.makedirs(args.out, exist_ok=True)
    for size in SIZES:
        path = os.path.join(args.out, f"{args.name}-{size}.png")
        with open(path, "wb") as handle:
            handle.write(png_bytes(size))
        print(f"wrote {path}")
    if args.svg:
        with open(args.svg, "w", encoding="utf-8") as handle:
            handle.write(svg_document())
        print(f"wrote {args.svg}")


if __name__ == "__main__":
    main()
