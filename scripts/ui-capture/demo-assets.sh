#!/usr/bin/env bash
# Rebuilds the website hero video, its poster and the README images from the demo seed.
#   demo-assets.sh            capture with the current Dev build, then encode into website/img and assets/readme
# Needs scripts/ui-capture/dev.sh build first, plus ffmpeg and the libwebp tools.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
export HULL_CAPTURE_DEMO=away HULL_CAPTURE_CONFIGURED_MODEL=1
# The renderer writes 2x PNGs (2560x1600); every output below is a Lanczos downscale of them.
"$HERE/dev.sh" shot "$WORK/hero" "$HERE/demo-hero.scn" light 1280x800
cd "$WORK/hero"

# A standalone product surface has no transparent pixels: a hole in glass shows as black in the
# video and in GitHub's dark mode. Check every source frame's alpha, and its size against the 8:5 ratio
# the outputs are scaled to by one factor, before anything is encoded.
for f in s?.png; do
  IFS=, read -r w h < <(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0 "$f")
  [ $((w * 5)) -eq $((h * 8)) ] && [ "$w" -ge 2000 ] || { echo "$f is ${w}x${h}; need 8:5 and at least 2000 px wide" >&2; exit 1; }
  min=$(ffmpeg -v info -i "$f" -vf "format=rgba,alphaextract,signalstats,metadata=print:key=lavfi.signalstats.YMIN" -f null - 2>&1 | grep -o 'YMIN=[0-9]*' | sort -t= -k2 -n | head -1 | cut -d= -f2 || true)
  [ -z "$min" ] || [ "$min" -ge 255 ] || { echo "$f has transparent pixels (lowest alpha $min); fix the capture, do not mask it" >&2; exit 1; }
done

# Six states held HOLD seconds with FADE second dissolves at 60 fps. The seventh clip repeats the first,
# and the video stops one frame before it, so the loop has no jump.
N=6 HOLD=2.6 FADE=0.4 FPS=60
inputs=(); filter=""
for k in 1 2 3 4 5 6 1; do inputs+=(-loop 1 -t "$(python3 -c "print($HOLD+$FADE)")" -i "s$k.png"); done
for k in 0 1 2 3 4 5 6; do filter+="[$k]scale=1920:1200:flags=lanczos,format=yuv420p,fps=$FPS,setsar=1[v$k];"; done
prev=v0
for k in 1 2 3 4 5 6; do
  filter+="[$prev][v$k]xfade=transition=fade:duration=$FADE:offset=$(python3 -c "print($HOLD*$k)")[x$k];"
  prev=x$k
done
filter=${filter%;}
LEN=$(python3 -c "print($HOLD*$N+$FADE-1/$FPS)")
ffmpeg -v error -y "${inputs[@]}" -filter_complex "$filter" -map "[$prev]" -t "$LEN" -c:v libx264 -preset veryslow -crf 23 -pix_fmt yuv420p -movflags +faststart -an "$ROOT/website/img/demo.mp4"
ffmpeg -v error -y "${inputs[@]}" -filter_complex "$filter" -map "[$prev]" -t "$LEN" -c:v libvpx-vp9 -crf 38 -g 300 -deadline good -cpu-used 1 -b:v 0 -row-mt 1 -pix_fmt yuv420p -an "$ROOT/website/img/demo.webm"
cwebp -quiet -q 90 -m 6 -resize 1600 1000 s1.png -o "$ROOT/website/img/demo-poster.webp"

# README: stills at 2000 px wide, and the same states as a 1280 px animation with three dissolve frames each.
cwebp -quiet -q 90 -m 6 -resize 2000 1250 s1.png -o "$ROOT/assets/readme/hero.webp"
cwebp -quiet -q 90 -m 6 -resize 2000 1250 s2.png -o "$ROOT/assets/readme/away.webp"
cwebp -quiet -q 90 -m 6 -resize 2000 1250 s6.png -o "$ROOT/assets/readme/palette.webp"
frames=(-lossy -q 70)
for k in 1 2 3 4 5 6; do
  ffmpeg -v error -y -i "s$k.png" -vf scale=1280:800:flags=lanczos -update 1 "r$k.png"
  frames+=(-d 2300 "r$k.png")
  for tween in 1 2 3; do
    ffmpeg -v error -y -ss "$(python3 -c "print($HOLD*$k+$FADE*$tween/4)")" -i "$ROOT/website/img/demo.mp4" -frames:v 1 -vf scale=1280:800:flags=lanczos -update 1 "t$k$tween.png"
    frames+=(-d 100 "t$k$tween.png")
  done
done
img2webp "${frames[@]}" -o "$ROOT/assets/readme/demo.webp"
