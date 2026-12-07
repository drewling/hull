# Hull website

One static page: `index.html`, `styles.css` and `img/`. No build step and no JavaScript. The design is `Hull · Website.figcraft`, next to the product design file.

Preview: `python3 -m http.server 4321 -d website`, then open http://127.0.0.1:4321.

Merges to main that touch `website/` deploy it to GitHub Pages (`.github/workflows/pages.yml`).
