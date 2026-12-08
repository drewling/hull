# Hull designs

Open [product.figcraft](product.figcraft) or [website.figcraft](website.figcraft) in FigCraft. The files on `main` are the approved designs. Each contains editable layers, components, image assets and the original comment threads. The [app map](ia.md) describes the product flows.

| Design | Review in GitHub |
| --- | --- |
| Product | [Inbox in light mode](previews/inbox-light.png) · [Dark mode](previews/inbox-dark.png) |
| Project home > Stop team and pods | [Light mode](previews/stop-team-pods-light.png) · [Dark mode](previews/stop-team-pods-dark.png) |
| Settings > Tools | [Light mode](previews/settings-tools-light.png) · [Dark mode](previews/settings-tools-dark.png) |
| Settings > Instructions | [Light mode](previews/settings-instructions-light.png) · [Dark mode](previews/settings-instructions-dark.png) |
| About and updates | [Light mode](previews/about-updates-light.png) · [Dark mode](previews/about-updates-dark.png) |
| Website | [Desktop](previews/website-desktop.png) · [Mobile](previews/website-mobile.png) |

## Edit a branch copy

Use FigCraft’s bundled CLI. These commands were tested with 0.20.0 on macOS. Run them from the repo root. Use the design’s fonts on the machine doing the export. Check `missingFonts` in the file info before judging text wrapping.

```sh
fc=/Applications/FigCraft.app/Contents/MacOS/figcraft-cli
design=docs/design/product.figcraft
review=$(mktemp -d)
"$fc" info --json "$design"
"$fc" commands
```

Pick the existing page, component or frame you intend to change. Read any comments anchored there. Keep the existing page order and frame names. For a master component change, find instances in the affected screens and review those too.

For a headless edit, put the FigCraft commands in a JSON array in `changes.json`. Each entry has a `command` and `params`. For example, `{"command":"text.set","params":{"id":98784256770,"characters":"Inbox"}}` targets the Inbox heading in the dark frame. Use the IDs from your branch. Run the commands into a separate file so you can compare the result before replacing the source.

```sh
"$fc" run --strict --in "$design" --out "$review/edited.figcraft" changes.json
frame=98784256750
"$fc" export "$design" --node "$frame" --out "$review/before.png"
"$fc" export "$review/edited.figcraft" --node "$frame" --out "$review/after.png"
```

Open both images at the same scale. Check the whole frame for clipping, spacing and type, then check the affected themes, states or breakpoints. Once satisfied, copy the edited native file over the branch copy. For a live review, start from that same branch revision, save the session’s result separately, and use the same before/after check. Keep each headless change as its `changes.json` script until the PR merges: node IDs stay stable, so the scripts replay on a newer file.

Git cannot merge two versions of a `.figcraft` file, so never resolve a conflict by picking one side. Before you push a design change, check whether `main`'s copy moved since your branch started:

```sh
git fetch origin && git diff --quiet "$(git merge-base HEAD origin/main)" origin/main -- docs/design/
```

If it did, start from `main`'s file, replay your scripts and redo any hand edits, then export your frames again. Then check that no thread was missed and nothing else changed:

```sh
echo '[{"command":"comment.list","params":{"page":"all","filter":"open"}}]' > "$review/threads.json"
"$fc" run --in "$design" "$review/threads.json"
git show origin/main:docs/design/product.figcraft > "$review/main.figcraft"
"$fc" diff "$review/main.figcraft" "$design"
```

When you and someone else edit the same open file in a live session, make your changes in a FigCraft branch named after your Git branch (`branch.create`), so neither of you saves over the other. Read `branch.review`, resolve each conflict, then `branch.merge` and save. Convert the saved file to a clean copy as below, which also drops the merged branch.

## Keep history in Git

The desktop app can embed version snapshots inside a native file. FigCraft 0.20.0 exposes an app-wide autosave preference. It has no documented per-file history switch. After a desktop or live save, write a clean copy with the bundled CLI, verify it, then copy it into the branch.

```sh
"$fc" convert "$review/edited.figcraft" "$review/current.figcraft" --strict
"$fc" diff "$review/edited.figcraft" "$review/current.figcraft"
```

The conversion keeps the current design and comments and omits the embedded snapshots. `diff` compares counts. Use frame exports to check appearance.

## Review a design PR

Include before/after PNGs for the frames changed and name the page and frame in the PR. Refresh the checked-in previews below when those frames change, so GitHub’s image diff shows the change alongside the native file. For other frames, attach their exports to the PR. Keep temporary edit scripts and trial exports outside the design folder.

```sh
"$fc" export docs/design/product.figcraft --node 9972914077872 --out docs/design/previews/inbox-light.png
"$fc" export docs/design/product.figcraft --node 98784256750 --out docs/design/previews/inbox-dark.png
"$fc" export docs/design/product.figcraft --node 9972914087508 --out docs/design/previews/stop-team-pods-light.png
"$fc" export docs/design/product.figcraft --node 9972914087727 --out docs/design/previews/stop-team-pods-dark.png
"$fc" export docs/design/product.figcraft --node 85899356349 --out docs/design/previews/settings-tools-light.png
"$fc" export docs/design/product.figcraft --node 85899356584 --out docs/design/previews/settings-tools-dark.png
"$fc" export docs/design/product.figcraft --node 9972914088811 --out docs/design/previews/settings-instructions-light.png
"$fc" export docs/design/product.figcraft --node 9972914089154 --out docs/design/previews/settings-instructions-dark.png
"$fc" export docs/design/product.figcraft --node 9972914088671 --out docs/design/previews/about-updates-light.png
"$fc" export docs/design/product.figcraft --node 9972914088760 --out docs/design/previews/about-updates-dark.png
"$fc" export docs/design/website.figcraft --node 12884901889 --out docs/design/previews/website-desktop.png
"$fc" export docs/design/website.figcraft --node 12884901985 --out docs/design/previews/website-mobile.png
```
