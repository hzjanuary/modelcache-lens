#!/usr/bin/env python3
"""Encode frames captured from the actual GPUI renderer, with pointer annotation."""
import csv
import hashlib
import pathlib
import sys
from PIL import Image, ImageDraw

source, dest = map(pathlib.Path, sys.argv[1:])
dest.mkdir(parents=True, exist_ok=True)
n = 0
distinct = set()
for filename, x, y, hold, click in csv.reader((source / "motion.csv").open()):
    im = Image.open(source / filename).convert("RGB").resize((1008, 688), getattr(Image, "Resampling", Image).LANCZOS)
    # Reject empty/black captures; real desktop text and borders must be present.
    colors = im.getcolors(256)
    if colors is not None and len(colors) < 25:
        raise SystemExit(f"Empty or insufficient native capture: {filename}")
    distinct.add(hashlib.sha256(im.tobytes()).digest())
    x, y = float(x) * 1008 / 1200, float(y) * 688 / 820
    for i in range(int(hold)):
        frame = im.copy()
        d = ImageDraw.Draw(frame)
        if int(click) and i < 12:
            radius = 8 + i
            d.ellipse((x-radius, y-radius, x+radius, y+radius), outline=(82, 192, 230), width=2)
        # This is an annotation of the pointer position actually sent to GPUI.
        d.polygon([(x,y),(x,y+17),(x+5,y+13),(x+9,y+21),(x+12,y+19),(x+8,y+11),(x+15,y+11)],fill="white",outline="#121212")
        frame.save(dest / f"{n:04}.png")
        n += 1
if n != 288 or len(distinct) < 5:
    raise SystemExit(f"Unexpected capture: {n} frames, {len(distinct)} distinct render states")
print(f"Verified {n} frames from {len(distinct)} distinct GPUI render states")
