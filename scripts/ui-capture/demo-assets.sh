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
"$HERE/dev.sh" shot "$WORK/hero" "$HERE/demo-hero.scn" light 1280x800
"$HERE/dev.sh" shot "$WORK/palette" "$HERE/demo-palette.scn" light 1280x800
cd "$WORK/hero"

# Five states held 2.7 s with 0.3 s dissolves; the sixth clip repeats the first so the end meets the start.
inputs=(); filter=""
for k in 1 2 3 4 5 1; do inputs+=(-loop 1 -t 3 -i "s$k.png"); done
for k in 0 1 2 3 4 5; do filter+="[$k]scale=1920:1200:flags=lanczos,format=yuv420p,fps=30,setsar=1[v$k];"; done
prev=v0
for k in 1 2 3 4 5; do
  filter+="[$prev][v$k]xfade=transition=fade:duration=0.3:offset=$(python3 -c "print(2.7*$k)")[x$k];"
  prev=x$k
done
filter=${filter%;}
ffmpeg -v error -y "${inputs[@]}" -filter_complex "$filter" -map "[$prev]" -t 13.8 -c:v libx264 -preset veryslow -crf 26 -pix_fmt yuv420p -movflags +faststart -an "$ROOT/website/img/demo.mp4"
ffmpeg -v error -y "${inputs[@]}" -filter_complex "$filter" -map "[$prev]" -t 13.8 -c:v libvpx-vp9 -crf 38 -b:v 0 -row-mt 1 -pix_fmt yuv420p -an "$ROOT/website/img/demo.webm"
cwebp -quiet -q 88 -m 6 -resize 1600 1000 s1.png -o "$ROOT/website/img/demo-poster.webp"

# README: stills at 1920 wide, and the same states as a 1200 px animation with two dissolve frames each.
cwebp -quiet -q 86 -m 6 -resize 1920 1200 s1.png -o "$ROOT/assets/readme/hero.webp"
cwebp -quiet -q 86 -m 6 -resize 1920 1200 s2.png -o "$ROOT/assets/readme/away.webp"
cwebp -quiet -q 86 -m 6 -resize 1920 1200 "$WORK/palette/palette.png" -o "$ROOT/assets/readme/palette.webp"
frames=(-lossy -q 80)
for k in 1 2 3 4 5; do
  ffmpeg -v error -y -i "s$k.png" -vf scale=1200:750:flags=lanczos -update 1 "r$k.png"
  frames+=(-d 2600 "r$k.png")
  for tween in 1 2; do
    ffmpeg -v error -y -ss "$(python3 -c "print(2.7*$k+0.1*$tween)")" -i "$ROOT/website/img/demo.mp4" -frames:v 1 -vf scale=1200:750:flags=lanczos -update 1 "t$k$tween.png"
    frames+=(-d 100 "t$k$tween.png")
  done
done
img2webp "${frames[@]}" -o "$ROOT/assets/readme/demo.webp"
