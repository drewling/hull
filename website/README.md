# Hull website

One static page: `index.html`, `styles.css` and `img/`. No build step and no JavaScript. The [website FigCraft file](../docs/design/website.figcraft) contains the desktop and mobile designs. See [editing and reviewing designs](../docs/design/README.md) for frame exports.

Preview: `python3 -m http.server 4321 -d website`, then open http://127.0.0.1:4321.

Merges to main that touch `website/` deploy it to GitHub Pages (`.github/workflows/pages.yml`).
