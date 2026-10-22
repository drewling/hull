# Mission status workflow

`docs/scripts/mission-status` is a plain Python 3.9+ standard-library script the merger runs to keep mission docs in sync. It is **not a CI gate**. CI checks formatting, Clippy, tests and doctests only.

## After a merge

From fresh main with the usual authenticated `rig`, `gh` and Git environment:

```sh
git pull --ff-only origin main
PYTHONDONTWRITEBYTECODE=1 docs/scripts/mission-status
git diff -- missions/hull-v1
git add missions/hull-v1
git commit -m 'chore: sync mission status'
```

The merger owns this **after merging onto main**, not the judge or PR author before merge. Judge PRs carry their judgments/evidence; they do not capture branch-only judgments into a status snapshot. There is no pre-merge mission-status gate.

Inspect the diff. If nothing changed, no sync commit is needed. A status-only sync commit does not need another sync. Keep judgments and evidence immutable, and leave narrative hand-written.

The script reads `rig proof show hull:hull-v1 --json` and GitHub's merged PR list. Rig is authoritative for judgments, authorization, revisions and evidence validity. The script does not implement a second proof ledger, receipt-hash verifier or YAML parser. A small latest-item/verdict comparison catches a capture made before branch judgments reach main. If it disagrees, merge first and refresh on main. Receipt and snapshot changes are reviewed, not authenticated by this script.

## What it updates

- Proof-contract checkbox marks in each slice SPEC. Only accepted items are ticked.
- A bounded generated block in each slice PROGRESS and in `status.yaml`, recording state, merged PRs, capture time and observed main hash. All narrative outside the markers stays unchanged.
- A bounded PLAN delivery table. Done means the recorded delivery PRs merged, not that proof acceptance or manual checks passed. Missing PLAN files, including 07/08, show **no plan yet**.
- `status-snapshot.json`, the captured rig projection, merged PR metadata and input fingerprints. No credentials or raw PR bodies are stored.

Repeated runs with identical inputs preserve every output byte, including the timestamp. `main_hash` is the fetched main observed during capture, not the future sync commit's hash. `updated_at` is the last changed capture.

## Plan references

New PR bodies include a standalone line:

```text
Plan item: 03-foundation/F5c
```

Repeat the line for multiple items. New scope needs an authored task row in that slice's PLAN in the same PR. IDs are read from task tables, not notes or generated tables. A small authored `Plan item / Delivery PRs` table maps historical delivery where needed.

`status-config.json` pins rule PR135 and historical attribution exceptions. Named plan references are checked only for PRs merged strictly after that rule's recorded GitHub merge time. Earlier and equal-second PRs remain historical. Missing Plan item lines are a review concern, not a new CI check.

## Optional local checks

```sh
PYTHONDONTWRITEBYTECODE=1 python3 docs/scripts/test_mission_status.py
python3 docs/scripts/mission-status --check
```

The handful of tests covers core script behavior only. `--check` is a read-only local comparison with the committed snapshot and inputs, requiring no rig, gh or network. It cannot discover a GitHub merge missing from the snapshot, validate receipt authenticity or replace `rig proof show` on main. The merger's refresh and review keep docs current.
