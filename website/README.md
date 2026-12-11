# Hull website

The landing hero plays a short muted loop (`img/demo.webm` and `img/demo.mp4`, poster `img/demo-poster.webp`) stitched from real frames of the signed Dev build against scratch seed data; see [Demo loop](#demo-loop) to regenerate it.

The three feature illustrations (`img/feature-*.webp`) are drawn in the `Illustration ·` frames of the [website FigCraft file](../docs/design/website.figcraft). Export each frame at 2.4x and encode it with `cwebp -q 88`.

One landing page (`index.html`), the user guide, two comparison pages in `compare/` and a generated changelog (`changelog.html`), sharing `styles.css` and `img/`. No build step. The comparison pages use no JavaScript. Each claim about another tool cites its public docs with the date it was checked; recheck them when you edit. The [website FigCraft file](../docs/design/website.figcraft) contains the desktop and mobile designs. See [editing and reviewing designs](../docs/design/README.md) for frame exports.

`changelog.html` is not checked in. `scripts/build-changelog` writes it from `CHANGELOG.md`, keeping only versions that have a git tag, and the Pages workflow runs it on every deploy. The Release workflow finishing triggers a deploy, so publishing a release adds its notes to the page. Run the script before previewing (`--all` includes untagged sections).

The user guide is a [Fumadocs](https://fumadocs.dev) static export of `guide/` (pages are MDX in `guide/content/`, one per topic). The Pages workflow builds it into `website/docs/` (not checked in), served at `/hull/docs/`. To preview it with search, run `npm ci && npm run build` in `guide/`, copy `guide/out` to `<dir>/hull/docs` and serve `<dir>`; `npm run dev` in `guide/` serves it at http://localhost:3000/hull/docs.

`downloads.json` is generated during Pages deployment. `scripts/build-download-links` reads published GitHub releases and selects the newest Windows x64 ZIP only when the same release has its checksum, signed manifest and signature. Until then, the secondary hero and closing buttons continue to link to GitHub. To preview the Windows state locally, pass saved release API JSON with `--releases-json` and serve the generated `downloads.json` alongside `index.html`.

Preview: `python3 -m http.server 4321 -d website`, then open http://127.0.0.1:4321.

Merges to main that touch `website/` deploy it to GitHub Pages (`.github/workflows/pages.yml`).

## Demo loop

Play a scenario with `scripts/ui-capture/dev.sh shot` (scratch data only), for example clicking Inbox, choosing an answer, clicking Answer and turning on Away at `light 1280x800`. Flatten the transparent PNG edges onto white, concatenate the frames with ffmpeg (hard cuts, about 2.8 seconds each, scaled to 1600x1000) and encode H.264 and VP9 without audio. Keep each file under about 1.5 MB. The poster is the first frame as WebP. With reduced motion, CSS hides the video and shows the poster image.

The README demo (`assets/readme/demo.webp`, 1200x750) is made the same way from two `dev.sh shot` runs at `light 1280x800`: the default seed for J, J, K, 2, Command-Return and turning on Away, and `HULL_AWAY_CAPTURE=rows` for clicking Briefing. Encode the frames with `img2webp -lossy -q 82` and check it at about 880 px wide.
