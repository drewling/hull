#!/usr/bin/env bash
# Rebuilds the website hero video, poster and feature shots and the README images from FigCraft.
#   demo-assets.sh
# The product shots are the "Public demo states" section of docs/design/product.figcraft (frames registered in
# docs/design/previews/frames.tsv as public-demo-*.png); the feature shots are the "Illustration ·" frames of
# docs/design/website.figcraft. Dev captures stay for testing the app: a capture has glass holes and window corners
# with no pixels behind them, which show as black on GitHub's dark theme and in video, so they are never shipped.
# Needs the FigCraft app (its bundled CLI), ffmpeg and the libwebp tools.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
FC=/Applications/FigCraft.app/Contents/MacOS/figcraft-cli
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
cd "$WORK"

# Exports a registered frame at one scale factor and refuses it unless its size is exactly what the encoders
# expect and no pixel is transparent. A standalone product surface has no exterior transparency to preserve.
export_frame() { # file id scale width height out
  "$FC" export "$ROOT/docs/design/$1" --node "$2" --scale "$3" --out "$6" >/dev/null
  IFS=, read -r w h < <(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0 "$6")
  [ "$w" -eq "$4" ] && [ "$h" -eq "$5" ] || { echo "$6 is ${w}x${h}; the frame must export at ${4}x${5}" >&2; exit 1; }
  require_opaque "$6"
}
# The lowest alpha of the image must be 255; a hole in glass or a transparent corner fails here, before any encode.
require_opaque() {
  local min
  min=$(ffmpeg -v error -i "$1" -vf "format=rgba,alphaextract,signalstats,metadata=print:key=lavfi.signalstats.YMIN:file=-" -f null - | sed -n 's/^lavfi.signalstats.YMIN=//p' | sort -n | head -1)
  [ "$min" = 255 ] || { echo "$1 has transparent pixels (lowest alpha ${min:-unknown}); fix the FigCraft frame, do not paint behind it" >&2; exit 1; }
}
frame_id() { awk -F'\t' -v p="$1" '$3 == p { print $2 }' "$ROOT/docs/design/previews/frames.tsv"; }

# Product shots at 2x of the 1280x800 frames.
names=(builder away inbox chosen answered palette delegation)
for k in 1 2 3 4 5 6 7; do
  id=$(frame_id "public-demo-$k-${names[k-1]}.png")
  [ -n "$id" ] || { echo "public-demo-$k-${names[k-1]}.png is not registered in docs/design/previews/frames.tsv" >&2; exit 1; }
  export_frame product.figcraft "$id" 2 2560 1600 "s$k.png"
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

# A video has no alpha, so a hole would already be black. Check the first frame of each video against the source frame.
for v in mp4 webm; do
  ffmpeg -v error -y -c:v "$( [ $v = webm ] && echo libvpx-vp9 || echo h264 )" -i "$ROOT/website/img/demo.$v" -frames:v 1 -update 1 "v-$v.png"
  psnr=$(ffmpeg -i "v-$v.png" -i s1.png -filter_complex "[1]scale=1920:1200:flags=lanczos[b];[0][b]psnr" -f null - 2>&1 | sed -n 's/.*average:\([0-9.]*\).*/\1/p')
  python3 -c "import sys; sys.exit(0 if float('${psnr:-0}') >= 35 else 1)" || { echo "demo.$v first frame differs from the source frame (PSNR ${psnr:-unknown})" >&2; exit 1; }
done

# Stills: WebP without an alpha channel, all scaled by the one factor 2000/2560 (poster 1600/2560).
webp() { cwebp -quiet -q 90 -m 6 -noalpha -resize "$2" "$(( $2 * 5 / 8 ))" "$1" -o "$3"; }
webp s1.png 1600 "$ROOT/website/img/demo-poster.webp"
webp s1.png 2000 "$ROOT/assets/readme/hero.webp"
webp s2.png 2000 "$ROOT/assets/readme/away.webp"
webp s6.png 2000 "$ROOT/assets/readme/palette.webp"
webp s7.png 2000 "$ROOT/assets/readme/root-delegation.webp"

# Narrow recomposition (440x714 frame, 13 px text), served below 760 px (website) and 600 px (README). 2x, no resize.
export_frame product.figcraft "$(frame_id public-demo-8-builder-narrow.png)" 2 880 1428 narrow.png
cwebp -quiet -q 90 -m 6 -noalpha narrow.png -o "$ROOT/website/img/demo-narrow.webp"
cp "$ROOT/website/img/demo-narrow.webp" "$ROOT/assets/readme/builder-narrow.webp"

# README animation: the same six states at 1280 px with three dissolve frames each, taken from the encoded video.
frames=(-lossy -q 70)
for k in 1 2 3 4 5 6; do
  ffmpeg -v error -y -i "s$k.png" -vf scale=1280:800:flags=lanczos,format=rgb24 -update 1 "r$k.png"
  frames+=(-d 2300 "r$k.png")
  for tween in 1 2 3; do
    ffmpeg -v error -y -ss "$(python3 -c "print($HOLD*$k+$FADE*$tween/4)")" -i "$ROOT/website/img/demo.mp4" -frames:v 1 -vf scale=1280:800:flags=lanczos,format=rgb24 -update 1 "t$k$tween.png"
    frames+=(-d 100 "t$k$tween.png")
  done
done
img2webp "${frames[@]}" -o "$ROOT/assets/readme/demo.webp"

# Website feature shots: the 600x560 "Illustration" frames at 2.4x (1440x1344).
for pair in start:4294967406 watch:4294967445 away:4294967506; do
  export_frame website.figcraft "${pair#*:}" 2.4 1440 1344 "feature-${pair%%:*}.png"
  cwebp -quiet -q 88 -noalpha "feature-${pair%%:*}.png" -o "$ROOT/website/img/feature-${pair%%:*}.webp"
done

# Last, the encoded stills must still be opaque.
for f in "$ROOT"/assets/readme/{hero,away,palette,root-delegation}.webp "$ROOT/website/img/demo-poster.webp" "$ROOT/website/img/demo-narrow.webp" "$ROOT/assets/readme/builder-narrow.webp" "$ROOT"/website/img/feature-*.webp; do
  require_opaque "$f"
done
echo "Rebuilt website/img and assets/readme from FigCraft."
