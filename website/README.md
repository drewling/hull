# Hull website

Static HTML, CSS and local scripts. No build step is needed to serve it.

| Page | Styles beyond `base.css` and `site.css` | Scripts |
| --- | --- | --- |
| `index.html` | `keys.css`, `away.css` | `inbox.js`, `keys.js`, `away.js`, `eyes.js` |
| `features.html` | `overview.css` | |
| `teams.html` | `inner.css` | `inner.js` |
| `inbox-away.html` | `briefing.css`, `inner.css` | `briefing.js`, `inner.js` |
| `models-tools.html` | `inner.css`, `pickers.css`, `editorial.css` | `pickers.js` |
| `download.html` | | `copy.js`, `eyes.js` |
| `404.html` | `lost.css` | `eyes.js` |
| `compare/index.html` | `compare/compare.css` | `compare/compare.js` |
| `changelog.html` | `pages.css`, `editorial.css` | `changelog.js` |

The shared header and footer are repeated in each page and in `scripts/changelog.template.html`. Keep them in sync. `eyes.js` moves the characters’ pupils toward the pointer, unless reduced motion is on. GitHub Pages serves `404.html` for any unknown address under `/hull/`, so its local links start with `/hull/`. `navigation.js` adds dismissal to the native Features disclosure.

Keep the `releases">Download` prefix for the Pages release rewrite, and `oauth/client.json` for provider sign-in. Verify the matrix against product documentation before editing. The two old URLs redirect to the corresponding columns. `img/ui-*.webp` are crops of the app's design frames with sample content.

The older demo loop and illustrations below are retained as reference assets, not loaded on the homepage.

`changelog.html` is not checked in. `scripts/build-changelog` writes it from `CHANGELOG.md`, keeping only versions that have a git tag, and the Pages workflow runs it on every deploy. The Release workflow finishing triggers a deploy, so publishing a release adds its notes to the page. Run the script before previewing (`--all` includes untagged sections).

The user guide is a [Fumadocs](https://fumadocs.dev) static export of `guide/` (pages are MDX in `guide/content/`, one per topic). The Pages workflow builds it into `website/docs/` (not checked in), served at `/hull/docs/`. To preview it with search, run `npm ci && npm run build` in `guide/`, copy `guide/out` to `<dir>/hull/docs` and serve `<dir>`; `npm run dev` in `guide/` serves it at http://localhost:3000/hull/docs.

Preview: `python3 -m http.server 4321 -d website`, then open http://127.0.0.1:4321.

Merges to main that touch `website/` deploy it to GitHub Pages (`.github/workflows/pages.yml`).

## Search and measurement

Each page names itself with `<link rel="canonical">`, and the Pages workflow builds `sitemap.xml` from those links. A redirect stub points its canonical at the destination. Guide pages get theirs from `guide/app/[[...slug]]/page.tsx`. `robots.txt` is served at `/hull/robots.txt`, but crawlers only read the host root (`drewling.github.io/robots.txt`), so submit the sitemap to a search engine directly. Keep `llms.txt` in step with the pages.

The site runs no analytics, cookies or click tracking, and none is approved. What can be read today, with repository push access:

| Question | Read | What it includes |
| --- | --- | --- |
| Downloads | `gh api --paginate repos/drewling/hull/releases --jq '.[] \| .tag_name as $t \| .assets[] \| select(.name \| endswith(".zip")) \| [$t, .download_count]'` | Downloads GitHub reports per zip, from any source: release page, Homebrew, in-app updates and our own checks. Not attributable to the site, and not unique people. |
| Visits to GitHub from the site | `gh api repos/drewling/hull/traffic/popular/referrers` (`drewling.github.io`) | Last 14 days only, top referrers only. |
| Brew command copies | Not measured | Homebrew publishes no install counts for this tap. |

Download-page views are not counted, so there is no conversion rate yet. If a tool is approved, name the events `download_click`, `brew_copy` and `github_click`, and read conversion as download intent: download-page sessions with a `download_click` or `brew_copy`, counted once each, over all download-page sessions. The button opens the release page, so this is not a completed download. That also needs the pages' `connect-src 'none'` policy changed.

## Demo loop

The hero video, its poster, the reduced-motion still and the README images come from the **Public demo states** section (page `21 · Public demo states`) of [product.figcraft](../docs/design/product.figcraft): seven 1280x800 frames plus one 440x714 narrow recomposition (`img/demo-narrow.webp`, shown below 760 px instead of the video) composed from instances of the product UI with a "Shop checkout" project, registered in [frames.tsv](../docs/design/previews/frames.tsv) as `public-demo-*.png`. Edit the frames there, not the encoded files. Real Dev captures stay for testing the app; they are not used here because glass can leave transparent holes that render black on GitHub's dark theme and in video.

`scripts/ui-capture/demo-assets.sh` exports the frames at 2x with FigCraft's bundled CLI and fails, before encoding anything, when an export is not exactly 2560x1600 or has a single transparent pixel. It then encodes everything with one scale factor per output (all 8:5): the video (1920x1200 H.264 and VP9, no audio), the poster (1600x1000), the README stills (2000x1250) and the README animation (1280x800); it checks each video's first frame against its source frame and each shipped still for opacity. The three feature shots are the `Illustration ·` frames of [website.figcraft](../docs/design/website.figcraft) exported at 2.4x (1440x1344) with the same checks.

The video holds each of six states (Builder, the Away briefing, an Inbox question, its chosen answer, the Answered list, the palette) for 2.6 seconds with 0.4 second dissolves at 60 fps, and the last dissolve returns to the first frame so the loop has no jump. It is about 16 seconds; keep each file under about 1.5 MB. The poster is the first frame as WebP. With reduced motion, CSS hides the video and shows the poster image. The README animation is the same six states with three dissolve frames each. Frame 7 is `assets/readme/root-delegation.webp`.
