# Hull website

The landing hero plays a short muted loop (`img/demo.webm` and `img/demo.mp4`, poster `img/demo-poster.webp`) stitched from real frames of the signed Dev build against scratch seed data; see [Demo loop](#demo-loop) to regenerate it.

The three feature illustrations (`img/feature-*.webp`) are drawn in the `Illustration ·` frames of the [website FigCraft file](../docs/design/website.figcraft). Export each frame at 2.4x and encode it with `cwebp -q 88`.

One landing page (`index.html`), the user guide, two comparison pages in `compare/` and a generated changelog (`changelog.html`), sharing `styles.css` and `img/`. No build step. The comparison pages use no JavaScript. Each claim about another tool cites its public docs with the date it was checked; recheck them when you edit. The [website FigCraft file](../docs/design/website.figcraft) contains the desktop and mobile designs. See [editing and reviewing designs](../docs/design/README.md) for frame exports.

`changelog.html` is not checked in. `scripts/build-changelog` writes it from `CHANGELOG.md`, keeping only versions that have a git tag, and the Pages workflow runs it on every deploy. The Release workflow finishing triggers a deploy, so publishing a release adds its notes to the page. Run the script before previewing (`--all` includes untagged sections).

The user guide is a [Fumadocs](https://fumadocs.dev) static export of `guide/` (pages are MDX in `guide/content/`, one per topic). The Pages workflow builds it into `website/docs/` (not checked in), served at `/hull/docs/`. To preview it with search, run `npm ci && npm run build` in `guide/`, copy `guide/out` to `<dir>/hull/docs` and serve `<dir>`; `npm run dev` in `guide/` serves it at http://localhost:3000/hull/docs.

Preview: `python3 -m http.server 4321 -d website`, then open http://127.0.0.1:4321.

Merges to main that touch `website/` deploy it to GitHub Pages (`.github/workflows/pages.yml`).

## Demo loop

`scripts/ui-capture/demo-assets.sh` rebuilds the hero video, its poster and the README images (`assets/readme/{demo,hero,away,palette}.webp`) from the signed Dev build. It plays `demo-hero.scn` at `light 1280x800` against the `HULL_CAPTURE_DEMO=away` seed, a scratch "Shop checkout" project with a Builder conversation and seven dated questions that arrived while away, already triaged (see `crates/runtime/examples/capture_seed/demo.rs`), with a configured model so the composer is ready. Run `scripts/ui-capture/dev.sh build` first.

The renderer writes 2x PNGs (2560x1600) and every output is a Lanczos downscale of them. The video holds each of six states (Builder, the Away briefing, an Inbox question, its chosen answer, the Answered list, the palette) for 2.6 seconds with 0.4 second dissolves at 60 fps, and the last dissolve returns to the first frame so the loop has no jump. It is 1920x1200 H.264 and VP9 without audio, about 16 seconds; keep each file under about 1.5 MB. The poster is the first frame as WebP. With reduced motion, CSS hides the video and shows the poster image. The README animation is the same six states at 1280x800 with three dissolve frames each; the stills are 2000 px wide.
