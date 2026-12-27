#!/usr/bin/env bash
# Actual native GPUI window on a disposable recording display, using only synthetic fixtures.
# Invoked under xvfb-run; no user caches, no network, no simulated UI frames.
set -euo pipefail
[[ $# == 2 && -n "${DISPLAY:-}" ]] || { echo 'Usage: record-desktop-demo.sh BINARY OUTPUT.gif (under Xvfb)' >&2; exit 2; }
binary=$(realpath "$1")
out=$(realpath -m "$2")
mkdir -p "$(dirname "$out")"
work=$(mktemp -d)
app_pid=
rec_pid=
cleanup() {
  if [[ -n "$rec_pid" ]]; then kill "$rec_pid" 2>/dev/null || true; fi
  if [[ -n "$app_pid" ]]; then kill "$app_pid" 2>/dev/null || true; fi
  rm -rf "$work"
}
trap cleanup EXIT
GPUI_X11_SCALE_FACTOR=1 WGPU_BACKEND=vulkan "$binary" --demo-capture >"$work/app.log" 2>&1 &
app_pid=$!
for _ in $(seq 1 100); do
  if grep -q '^DEMO_ACTIVE Overview ' "$work/app.log"; then break; fi
  kill -0 "$app_pid" || { cat "$work/app.log"; exit 1; }
  sleep .1
done
grep -q '^DEMO_ACTIVE Overview ' "$work/app.log" || { cat "$work/app.log"; exit 1; }
wid=$(xdotool search --onlyvisible --name '^ModelCache Lens$' | tail -n 1)
[[ "$wid" =~ ^[0-9]+$ ]]
geometry=$(xdotool getwindowgeometry --shell "$wid")
read -r x y width height < <(printf '%s\n' "$geometry" | awk -F= '$1=="X"{x=$2}$1=="Y"{y=$2}$1=="WIDTH"{w=$2}$1=="HEIGHT"{h=$2}END{print x,y,w,h}')
[[ "$x" =~ ^[0-9]+$ && "$y" =~ ^[0-9]+$ && "$width" -ge 960 && "$height" -ge 640 ]]
xdotool mousemove --window "$wid" 45 65
# Each frame is captured from the running native window; the pointer is drawn by X11.
ffmpeg -hide_banner -loglevel error -y -f x11grab -framerate 24 -draw_mouse 1 \
  -video_size "${width}x${height}" -i "$DISPLAY+$x,$y" -t 12 \
  -an -c:v libx264 -crf 18 -preset ultrafast -pix_fmt yuv420p "$work/capture.mp4" &
rec_pid=$!
sleep 1
prev_x=45
prev_y=65
for page in Files Duplicates References Overview; do
  # Sidebar positions correspond to the documented fixed GPUI layout.
  scale=$(awk '$1=="DEMO_ACTIVE" && $2=="Overview"{print $3;exit}' "$work/app.log")
  case "$page" in Overview) row=0;; Files) row=1;; Duplicates) row=2;; References) row=3;; esac
  read -r target_x target_y < <(awk -v s="$scale" -v r="$row" 'BEGIN{printf "%d %d\n",110*s,(147+36*r)*s}')
  [[ "$target_x" =~ ^[0-9]+$ && "$target_y" =~ ^[0-9]+$ ]]
  # Real pointer travel, not a composited fake cursor.
  for i in $(seq 1 12); do
    mouse_x=$((prev_x + (target_x-prev_x)*i/12))
    mouse_y=$((prev_y + (target_y-prev_y)*i/12))
    xdotool mousemove --window "$wid" "$mouse_x" "$mouse_y"
    sleep .035
  done
  prev_x=$target_x
  prev_y=$target_y
  # Count only new active-page messages (the final Overview was already visible at launch).
  before=$(grep -c "^DEMO_ACTIVE $page " "$work/app.log" || true)
  xdotool click 1
  for _ in $(seq 1 20); do
    after=$(grep -c "^DEMO_ACTIVE $page " "$work/app.log" || true)
    if (( after > before )); then break; fi
    sleep .05
  done
  (( after > before )) || { echo "Native tab click failed: $page" >&2; cat "$work/app.log"; exit 1; }
  sleep 1.3
done
wait "$rec_pid"
rec_pid=
ffmpeg -hide_banner -loglevel error -y -i "$work/capture.mp4" \
  -filter_complex "[0:v]fps=24,scale=1008:-2:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=sierra2_4a" \
  -loop 0 "$out"
ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width,height,nb_frames,duration -of json "$out"
test -s "$out"
