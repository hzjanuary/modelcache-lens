#!/usr/bin/env bash
# The native GPUI renderer renders real UI frames and receives actual GPUI input.
# Offscreen rendering avoids a black X11 root framebuffer on headless CI.
# The encoder annotates only the exact dispatched pointer positions and click ripples.
set -euo pipefail
[[ $# == 2 ]] || { echo 'Usage: record-desktop-demo.sh CAPTURE_ENABLED_BINARY OUTPUT.gif' >&2; exit 2; }
binary=$(realpath "$1")
out=$(realpath -m "$2")
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
mkdir -p "$(dirname "$out")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export XDG_RUNTIME_DIR="$work/runtime"
mkdir -m 700 "$XDG_RUNTIME_DIR"
WGPU_BACKEND=vulkan timeout 180s "$binary" --capture-motion "$work/native"
python3 "$repo/packaging/encode-gpui-demo.py" "$work/native" "$work/frames"
ffmpeg -hide_banner -loglevel error -y -framerate 24 -i "$work/frames/%04d.png" \
  -filter_complex "[0:v]split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=sierra2_4a" \
  -loop 0 "$out"
ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width,height,nb_frames,duration -of json "$out"
test -s "$out"
