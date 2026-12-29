#!/usr/bin/env bash
# Native GPUI cleanup demo: entirely synthetic files and actual dispatched input.
# Optional MP4 reuses the same annotated native frames. The original desktop
# demo recorder and default 288-frame encoder contract remain unchanged.
# Cleanup uses a 408-frame reading-pace profile (17 seconds at 24 fps).
set -euo pipefail
[[ $# == 2 || $# == 3 ]] || { echo 'Usage: record-cleanup-demo.sh CAPTURE_ENABLED_BINARY OUTPUT.gif [OUTPUT.mp4]' >&2; exit 2; }
binary=$(realpath "$1")
out=$(realpath -m "$2")
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
mkdir -p "$(dirname "$out")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export XDG_RUNTIME_DIR="$work/runtime"
mkdir -m 700 "$XDG_RUNTIME_DIR"
WGPU_BACKEND=vulkan timeout 240s "$binary" --capture-cleanup-motion "$work/native"
python3 "$repo/packaging/encode-gpui-demo.py" "$work/native" "$work/frames" --cleanup
ffmpeg -hide_banner -loglevel error -y -framerate 24 -i "$work/frames/%04d.png" \
  -filter_complex "[0:v]split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=sierra2_4a" \
  -loop 0 "$out"
ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width,height,nb_frames,duration -of json "$out"
test -s "$out"
if [[ $# == 3 ]]; then
  mp4=$(realpath -m "$3")
  mkdir -p "$(dirname "$mp4")"
  ffmpeg -hide_banner -loglevel error -y -framerate 24 -i "$work/frames/%04d.png" \
    -c:v libx264 -preset medium -crf 19 -pix_fmt yuv420p -movflags +faststart "$mp4"
  ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width,height,nb_frames,duration -of json "$mp4"
  test -s "$mp4"
fi
