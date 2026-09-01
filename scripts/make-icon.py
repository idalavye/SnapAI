#!/usr/bin/env python3
"""Generate assets/AppIcon.icns (needs Pillow + iconutil). Design: macOS squircle,
deep blue→violet gradient, white viewfinder brackets, a bright AI spark in the corner."""
import math, os, subprocess, tempfile
from PIL import Image, ImageDraw, ImageFilter

S = 1024
ROOT = os.path.join(os.path.dirname(__file__), "..")

def squircle_mask(size, radius_ratio=0.225):
    m = Image.new("L", (size, size), 0)
    d = ImageDraw.Draw(m)
    d.rounded_rectangle([0, 0, size - 1, size - 1], radius=int(size * radius_ratio), fill=255)
    return m

def gradient(size, c0, c1, c2):
    img = Image.new("RGB", (size, size))
    px = img.load()
    for y in range(size):
        for x in range(size):
            t = (x + y) / (2 * size)
            if t < 0.5:
                a, b, u = c0, c1, t / 0.5
            else:
                a, b, u = c1, c2, (t - 0.5) / 0.5
            px[x, y] = tuple(int(a[i] + (b[i] - a[i]) * u) for i in range(3))
    return img

def build(size=S):
    # macOS icons leave ~10% transparent margin around the squircle
    margin = int(size * 0.09)
    inner = size - 2 * margin
    bg = gradient(inner, (16, 42, 110), (54, 72, 210), (150, 60, 220))
    # subtle top-left highlight
    hl = Image.new("L", (inner, inner), 0)
    ImageDraw.Draw(hl).ellipse([-inner * 0.3, -inner * 0.5, inner * 0.9, inner * 0.5], fill=70)
    hl = hl.filter(ImageFilter.GaussianBlur(inner * 0.12))
    bg = Image.composite(Image.new("RGB", (inner, inner), (255, 255, 255)), bg, hl)

    icon = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    icon.paste(bg, (margin, margin), squircle_mask(inner))

    d = ImageDraw.Draw(icon)
    # viewfinder brackets
    cx = cy = size / 2
    half = inner * 0.30
    arm = inner * 0.12
    w = int(inner * 0.055)
    for sx in (-1, 1):
        for sy in (-1, 1):
            x0, y0 = cx + sx * half, cy + sy * half
            d.line([(x0, y0), (x0 - sx * arm, y0)], fill="white", width=w)
            d.line([(x0, y0), (x0, y0 - sy * arm)], fill="white", width=w)
            d.ellipse([x0 - w / 2, y0 - w / 2, x0 + w / 2, y0 + w / 2], fill="white")
    # lens dot
    r = inner * 0.075
    d.ellipse([cx - r, cy - r, cx + r, cy + r], fill="white")
    d.ellipse([cx - r * 0.45, cy - r * 0.45, cx + r * 0.45, cy + r * 0.45], fill=(54, 72, 210))
    # AI spark (4-point star) top-right, with glow
    sx, sy, R = cx + half * 0.95, cy - half * 0.95, inner * 0.11
    glow = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    ImageDraw.Draw(glow).ellipse([sx - R * 1.6, sy - R * 1.6, sx + R * 1.6, sy + R * 1.6], fill=(255, 220, 120, 170))
    glow = glow.filter(ImageFilter.GaussianBlur(R * 0.6))
    icon = Image.alpha_composite(icon, glow)
    d = ImageDraw.Draw(icon)
    pts = []
    for i in range(8):
        a = i * math.pi / 4 - math.pi / 2
        rr = R if i % 2 == 0 else R * 0.32
        pts.append((sx + rr * math.cos(a), sy + rr * math.sin(a)))
    d.polygon(pts, fill=(255, 235, 150))
    return icon

def main():
    icon = build()
    out_png = os.path.join(ROOT, "assets", "AppIcon.png")
    icon.save(out_png)
    tmp = tempfile.mkdtemp()
    iconset = os.path.join(tmp, "AppIcon.iconset")
    os.mkdir(iconset)
    for px in (16, 32, 128, 256, 512):
        for scale in (1, 2):
            n = px * scale
            name = f"icon_{px}x{px}" + ("@2x" if scale == 2 else "") + ".png"
            icon.resize((n, n), Image.LANCZOS).save(os.path.join(iconset, name))
    subprocess.check_call(["iconutil", "-c", "icns", iconset, "-o", os.path.join(ROOT, "assets", "AppIcon.icns")])
    print("wrote assets/AppIcon.png and assets/AppIcon.icns")

if __name__ == "__main__":
    main()
