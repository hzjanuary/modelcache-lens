#!/usr/bin/env python3
"""Encode frames captured from the actual GPUI renderer, with pointer annotation."""
import argparse
import csv
import hashlib
import pathlib
from PIL import Image, ImageDraw

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("source", type=pathlib.Path)
parser.add_argument("dest", type=pathlib.Path)
parser.add_argument("--cleanup", action="store_true", help="17-second cleanup reading pace")
args = parser.parse_args()
source, dest = args.source, args.dest
dest.mkdir(parents=True, exist_ok=True)
with (source / "motion.csv").open() as manifest:
    rows = list(csv.reader(manifest))
expected_frames = 288
if args.cleanup:
    # Retiming only stable states from the native cleanup capture. Do not
    # extend loading frames or the five one-second countdown states; pointer
    # movement retains the original 24 fps eased, dispatched coordinates.
    stable_holds = {0: (16, 32), 8: (12, 32), 16: (10, 38),
                    24: (16, 34), 37: (8, 24), 44: (18, 26), 51: (20, 34)}
    if (len(rows) != 52 or sum(int(row[3]) for row in rows) != 288
            or [int(rows[i][3]) for i in range(32, 37)] != [24] * 5
            or sum(int(row[4]) for row in rows) != 6):
        raise SystemExit("Cleanup capture layout changed; review the reading pace profile")
    for i, (original, revised) in stable_holds.items():
        if rows[i][0] != f"frame-{i:03}.png" or int(rows[i][3]) != original:
            raise SystemExit(f"Cleanup stable frame changed: {i}")
        rows[i][3] = str(revised)
    expected_frames = 408
n = 0
distinct = set()
for filename, x, y, hold, click in rows:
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
if n != expected_frames or len(distinct) < 5:
    raise SystemExit(f"Unexpected capture: {n} frames, {len(distinct)} distinct render states")
print(f"Verified {n} frames from {len(distinct)} distinct GPUI render states")
