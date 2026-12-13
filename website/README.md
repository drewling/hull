# Hull website

The landing hero plays a short muted loop (`img/demo.webm` and `img/demo.mp4`, poster `img/demo-poster.webp`) stitched from the public demo frames in the product FigCraft file; see [Demo loop](#demo-loop) to regenerate it.

The three feature illustrations (`img/feature-*.webp`) are drawn in the `Illustration ·` frames of the [website FigCraft file](../docs/design/website.figcraft). `scripts/ui-capture/demo-assets.sh` exports each frame at 2.4x, checks its size and opacity and encodes it with `cwebp -q 88`.

One landing page (`index.html`), the user guide, two comparison pages in `compare/` and a generated changelog (`changelog.html`), sharing `styles.css` and `img/`. No build step. The comparison pages use no JavaScript. Each claim about another tool cites its public docs with the date it was checked; recheck them when you edit. The [website FigCraft file](../docs/design/website.figcraft) contains the desktop and mobile designs. See [editing and reviewing designs](../docs/design/README.md) for frame exports.

`changelog.html` is not checked in. `scripts/build-changelog` writes it from `CHANGELOG.md`, keeping only versions that have a git tag, and the Pages workflow runs it on every deploy. The Release workflow finishing triggers a deploy, so publishing a release adds its notes to the page. Run the script before previewing (`--all` includes untagged sections).

The user guide is a [Fumadocs](https://fumadocs.dev) static export of `guide/` (pages are MDX in `guide/content/`, one per topic). The Pages workflow builds it into `website/docs/` (not checked in), served at `/hull/docs/`. To preview it with search, run `npm ci && npm run build` in `guide/`, copy `guide/out` to `<dir>/hull/docs` and serve `<dir>`; `npm run dev` in `guide/` serves it at http://localhost:3000/hull/docs.

Preview: `python3 -m http.server 4321 -d website`, then open http://127.0.0.1:4321.

Merges to main that touch `website/` deploy it to GitHub Pages (`.github/workflows/pages.yml`).

## Demo loop

The hero video, its poster, the reduced-motion still and the README images come from the **Public demo states** section (page `21 · Public demo states`) of [product.figcraft](../docs/design/product.figcraft): seven 1280x800 frames plus one 440x714 narrow recomposition (`img/demo-narrow.webp`, shown below 760 px instead of the video) composed from instances of the product UI with a "Shop checkout" project, registered in [frames.tsv](../docs/design/previews/frames.tsv) as `public-demo-*.png`. Edit the frames there, not the encoded files. Real Dev captures stay for testing the app; they are not used here because glass can leave transparent holes that render black on GitHub's dark theme and in video.

`scripts/ui-capture/demo-assets.sh` exports the frames at 2x with FigCraft's bundled CLI and fails, before encoding anything, when an export is not exactly 2560x1600 or has a single transparent pixel. It then encodes everything with one scale factor per output (all 8:5): the video (1920x1200 H.264 and VP9, no audio), the poster (1600x1000), the README stills (2000x1250) and the README animation (1280x800); it checks each video's first frame against its source frame and each shipped still for opacity. The three feature shots are the `Illustration ·` frames of [website.figcraft](../docs/design/website.figcraft) exported at 2.4x (1440x1344) with the same checks.

The video holds each of six states (Builder, the Away briefing, an Inbox question, its chosen answer, the Answered list, the palette) for 2.6 seconds with 0.4 second dissolves at 60 fps, and the last dissolve returns to the first frame so the loop has no jump. It is about 16 seconds; keep each file under about 1.5 MB. The poster is the first frame as WebP. With reduced motion, CSS hides the video and shows the poster image. The README animation is the same six states with three dissolve frames each. Frame 7 is `assets/readme/root-delegation.webp`.
