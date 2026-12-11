"""Generate glow's icon.

The mark is the thing the app actually controls: a ring of addressable LEDs on a
dark tile, lit with the same violet->magenta->cyan palette the UI uses.

Run from the repository root:

    python tools/make_icon.py

Writes:
    assets/glow.png        1024px master, used by the README
    assets/glow.ico        multi-size icon embedded in the .exe files
    assets/glow-128.rgba   raw RGBA for the egui window icon
"""

from __future__ import annotations

import math
import os
import struct

from PIL import Image, ImageDraw, ImageFilter

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ASSETS = os.path.join(ROOT, "assets")

SS = 4               # supersampling factor
SIZE = 512           # final master size
N = SIZE * SS

# Palette: the UI accent plus the two ends of the ring gradient.
ACCENT = (124, 92, 255)
MAGENTA = (255, 64, 200)
CYAN = (64, 200, 255)
TILE_TOP = (23, 26, 36)
TILE_BOTTOM = (11, 13, 18)
DOTS = 12


def lerp(a, b, t):
    return tuple(round(a[i] + (b[i] - a[i]) * t) for i in range(3))


# Closed loop of stops so the ring has no seam where it wraps.
STOPS = [(0.00, MAGENTA), (0.34, ACCENT), (0.67, CYAN), (1.00, MAGENTA)]


def ring_colour(t: float):
    """Cyclic magenta -> accent -> cyan -> magenta gradient."""
    t = t % 1.0
    for (t0, c0), (t1, c1) in zip(STOPS, STOPS[1:]):
        if t0 <= t <= t1:
            span = t1 - t0
            return lerp(c0, c1, 0.0 if span == 0 else (t - t0) / span)
    return MAGENTA


def rounded_tile() -> Image.Image:
    """Dark rounded square with a soft vertical gradient and an inner hairline."""
    grad = Image.new("RGB", (N, N))
    d = ImageDraw.Draw(grad)
    for y in range(N):
        d.line([(0, y), (N, y)], fill=lerp(TILE_TOP, TILE_BOTTOM, y / (N - 1)))

    mask = Image.new("L", (N, N), 0)
    ImageDraw.Draw(mask).rounded_rectangle(
        [0, 0, N - 1, N - 1], radius=int(N * 0.225), fill=255
    )

    tile = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    tile.paste(grad, (0, 0), mask)

    # Hairline just inside the edge gives the tile a little depth.
    edge = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    inset = int(N * 0.012)
    ImageDraw.Draw(edge).rounded_rectangle(
        [inset, inset, N - 1 - inset, N - 1 - inset],
        radius=int(N * 0.215),
        outline=(255, 255, 255, 26),
        width=max(1, int(N * 0.004)),
    )
    return Image.alpha_composite(tile, edge)


def draw_ring(base: Image.Image) -> Image.Image:
    """Twelve LEDs with a multi-pass bloom, plus a faint inner guide ring."""
    cx = cy = N / 2
    ring_r = N * 0.315
    dot_r = N * 0.044

    # Bloom layer: draw every dot blurred, then composite additively-ish.
    glow = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)

    core = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    cd = ImageDraw.Draw(core)

    for i in range(DOTS):
        t = i / DOTS
        # start at 12 o'clock, go clockwise
        ang = -math.pi / 2 + t * 2 * math.pi
        x = cx + math.cos(ang) * ring_r
        y = cy + math.sin(ang) * ring_r
        r, g, b = ring_colour(t)

        gd.ellipse(
            [x - dot_r * 1.9, y - dot_r * 1.9, x + dot_r * 1.9, y + dot_r * 1.9],
            fill=(r, g, b, 90),
        )
        cd.ellipse(
            [x - dot_r, y - dot_r, x + dot_r, y + dot_r],
            fill=(r, g, b, 255),
        )
        # hot centre so each LED reads as a light source, not a flat dot
        cd.ellipse(
            [x - dot_r * 0.45, y - dot_r * 0.45, x + dot_r * 0.45, y + dot_r * 0.45],
            fill=(255, 255, 255, 150),
        )

    glow = glow.filter(ImageFilter.GaussianBlur(radius=N * 0.024))

    # Guide ring: very faint circle the LEDs sit on.
    guide = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    ImageDraw.Draw(guide).ellipse(
        [cx - ring_r, cy - ring_r, cx + ring_r, cy + ring_r],
        outline=(255, 255, 255, 16),
        width=max(1, int(N * 0.003)),
    )

    out = Image.alpha_composite(base, guide)
    out = Image.alpha_composite(out, glow)
    out = Image.alpha_composite(out, core)

    # Tight glow pass on top for that "emitting" look.
    tight = core.filter(ImageFilter.GaussianBlur(radius=N * 0.010))
    return Image.alpha_composite(out, tight)


def main() -> None:
    os.makedirs(ASSETS, exist_ok=True)

    tile = rounded_tile()
    master = draw_ring(tile).resize((SIZE, SIZE), Image.LANCZOS)

    png_path = os.path.join(ASSETS, "glow.png")
    master.save(png_path, optimize=True)

    ico_path = os.path.join(ASSETS, "glow.ico")
    master.save(
        ico_path,
        sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )

    # Raw RGBA for egui's window icon, 128px keeps the embed at 64 KB.
    rgba_path = os.path.join(ASSETS, "glow-128.rgba")
    icon = master.resize((128, 128), Image.LANCZOS).convert("RGBA")
    with open(rgba_path, "wb") as fh:
        fh.write(struct.pack("<II", 128, 128))
        fh.write(icon.tobytes())

    for path in (png_path, ico_path, rgba_path):
        print(f"{os.path.relpath(path, ROOT):24} {os.path.getsize(path):>8} bytes")


if __name__ == "__main__":
    main()
