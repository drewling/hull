# Hull website

The landing hero plays a short muted loop (`img/demo.webm` and `img/demo.mp4`, poster `img/demo-poster.webp`) stitched from real frames of the signed Dev build against scratch seed data; see [Demo loop](#demo-loop) to regenerate it.

One landing page (`index.html`), two comparison pages in `compare/` and a generated changelog (`changelog.html`), sharing `styles.css` and `img/`. There is no frontend bundler. The comparison pages use no JavaScript. Each claim about another tool cites its public docs with the date it was checked; recheck them when you edit. The [website FigCraft file](../docs/design/website.figcraft) contains the desktop and mobile designs. See [editing and reviewing designs](../docs/design/README.md) for frame exports.

`changelog.html` is not checked in. `scripts/build-changelog` writes it from `CHANGELOG.md`, keeping only versions that have a git tag, and the Pages workflow runs it on every deploy. The Release workflow finishing triggers a deploy, so publishing a release adds its notes to the page. Run the script before previewing (`--all` includes untagged sections).

`downloads.json` is also generated during Pages deployment. `scripts/build-download-links` reads published GitHub releases and selects the newest Windows x64 ZIP only when the same release has its checksum, signed manifest and signature. Until then, the secondary hero and closing buttons continue to link to GitHub. To preview the Windows state locally, pass saved release API JSON with `--releases-json` and serve the generated `downloads.json` alongside `index.html`.

Preview: `python3 -m http.server 4321 -d website`, then open http://127.0.0.1:4321.

Merges to main that touch `website/` deploy it to GitHub Pages (`.github/workflows/pages.yml`).

## Demo loop

Play a scenario with `scripts/ui-capture/dev.sh shot` (scratch data only), for example clicking Inbox, choosing an answer, clicking Answer and turning on Away at `light 1280x800`. Flatten the transparent PNG edges onto white, concatenate the frames with ffmpeg (hard cuts, about 2.8 seconds each, scaled to 1600x1000) and encode H.264 and VP9 without audio. Keep each file under about 1.5 MB. The poster is the first frame as WebP. With reduced motion, CSS hides the video and shows the poster image.
