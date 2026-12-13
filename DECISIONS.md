# Decisions

Binding calls that shape the build. Replace an entry when it changes.

## Product and UX

- **2026-11-10 Agent coordination uses messaging.** One `send_message` tool is available to every seat and the Hull lead. Delegation, handoff and wakes are messages.
- **2026-11-12 Work starts in lead chat.** Cmd-N opens the current project lead chat, or Hull chat without a project. Schedule is a choice in the project lead composer; the lead clarifies and creates one-off or recurring routines. Keep slash-command and skill discovery in the palette and composer; selection never sends. Preserve drafts and no-replay behavior; provider setup saves plainly and exposes one explicit Retry.
- **2026-11-06 No take-control mode.** No take-control or hand-back mode, lease, typing guard or held queue. Seat chat sends normally; a mid-run message goes to the seat's next turn. Automatic messages never touch an unsent draft.
- **2026-10-23 Projects-first app map.** `docs/design/ia.md` is the UX authority: inbox above a projects-first sidebar, seat rows lead with task title. Updated 2026-12-07 at the owner's request: the open project's seats are grouped under their pod's name, with ungrouped seats first; pods are labels, not a nav level or a selectable row.
- **2026-12-10 Toolkit.** Use Zed's standalone `gpui` 0.3.0 (crates.io, tag `v0.3.0`) with GPUI Kit (`gpui-kit` / `gpui-component` 0.13.0) pinned to git revision `87be3e5d`, the first Kit built on standalone GPUI, until Kit publishes a release on it, on Rust 1.100.0; no second renderer. The only carried patches are vendored copies of `gpui`, `gpui_platform_apple` (glass cutout quad), `gpui-component` (`Button::underlay`, the dialog surface overlay, dialog motion, menu radius) and `gpui-base` (Edit command availability), each documented in its `HULL-PATCH.md`; upstream them and drop the copies when they land. Everything else lives in the app crate. Supersedes the 2026-12-06 `gpui-pre` 0.3.15 / Kit 0.12.0 entry.
- **2026-11-11 Hull loading indicator.** Keep Hull's branded animated spinner for loading states, with a static alternative for reduced motion and increased contrast. Toolkit widgets remain the default elsewhere.
- **2026-12-01 Resize dividers.** Use the shared neutral grab handle everywhere, not a full-length accent highlight. This supersedes the direction in #4998.
- **2026-10-22 Icons.** Lucide (ISC; some icons also carry Feather's MIT notice). Full notices ship in `crates/app/assets/seat/LICENSE` and the release's `THIRD_PARTY_NOTICES.txt`. Status marks are Hull's own SVGs.
- **2026-10-22 Defaults.** Choose the current maintained open-source default when clear. Raise direction-changing choices with the owner; do not wait on anything else.
- **2026-12-05 Notices.** Transient messages go through the one toast `Notice`. The composer's inline recovery row stays: it keeps a failed send's recovery reachable by keyboard after its toast expires. The data-reset notice says "Previous data saved as backup." and does not name the file.

## Providers and auth

- **2026-12-04 Credentials in a file.** Provider API keys and OAuth tokens live in one 0600 JSON file under the Hull data directory (directory 0700, atomic writes, one lock), as pi and jcode do. No Keychain: its items are tied to the build's code signature and break sign-in across dev rebuilds.
- **2026-11-10 Claude auth.** Claude supports API key, Console credits, and the user's Claude subscription through Hull's own OAuth; Hull does not import another application's login. For subscription calls, use the Claude Code billing marker as the first system block and the oauth and feature betas; include no identity sentence. OpenAI keeps Sign in with ChatGPT.
- **2026-10-22 One working provider is enough** to keep moving.

## Runtime and store

- **2026-10-29 Hull global instructions.** The canonical file is `AGENTS.md` under the effective Hull data directory, including an explicit data-dir override. Missing is normal. Do not automatically read other tools' global configs; portable seat instructions retain their pinned source path/hash as authority.
- **2026-10-21 One SQLite store.** Bundled rusqlite, WAL, one Hull process per data directory enforced by a file lock. Authored files stay readable. Store is synchronous; Runtime owns async. One Tokio runtime with CancellationToken.
- **2026-11-14 No file undo in alpha.** File tools have no undo API, CLI command or snapshot behavior; use git or other user-chosen file history. Writes remain atomic and hash-checked. Schema resets preserve the old database through the existing backup and notice flow.
- **2026-11-24 Restart recovery.** A restart marks unfinished runs interrupted without inventing tool results. Nothing automatically reruns; the user continues or resends.
- **2026-10-21 MCP.** Official RMCP, stdio and Streamable HTTP.
- **2026-12-09 MCP server config, Zed-style.** A server is a stdio command with args and env, or a URL with optional headers. OAuth is automatic: discovery, Hull's client ID metadata document, then dynamic registration, with a browser sign-in. No client ID or client secret settings (#6775). VS Code, Claude Code and pi-rust offer an optional pre-registered client; Zed does not. A server whose authorization server needs a pre-registered client, such as Google Drive's, connects only with a bearer token header.
- **2026-12-13 Large file pages hash the whole file (#7044).** A page version is the SHA-256 of the whole file, so a page read cannot prove a stale continuation or an out-of-page rewrite without reading the file. A size and mtime cache would trust metadata as proof of identical content, so alpha keeps one bounded streaming pass per page (8 KiB buffer, cancellable). Revisit with a measured case, not a calculated one.
- **2026-12-13 MCP refusals stay the server's (#7041).** Hull relays the server's `isError`, schema and structured result unchanged. cua-driver's `get_browser_state` advertises no required fields (two modes) yet rejects a call without `pid`, and a refusal for an unsupported process returns a success envelope with `status: "refused"` and `next_call`. Both are upstream. Hull does not map names or parse statuses; the agent reads the structured refusal and follows `next_call`. Repro: `cua-driver call get_browser_state '{}'` then `'{"pid":1,"window_id":1}'`.
- **2026-10-21 Scheduling.** Runs while Hull is running and the Mac is awake. Launch reconciles missed runs into one catch-up within 24 hours. Revisit if unattended wake is needed.
- **2026-10-22 Routines.** Jiff with bundled tz database; fold picks earlier instant, a real gap is a visible skip, anything else is a visible error.
- **2026-11-23 Work acceptance.** Only an explicit action by the user or an agent accepts work; agent-to-agent acceptance does not require a manual user action.
- **2026-10-22 Decisions and notifications.** Urgency is Normal or Urgent, set by the asker. Notify only for newly actionable items, with generic previews by default.
- **2026-10-21 Native dependencies.** SQLite, AWS-LC and sherpa-onnx are fine behind Rust boundaries. Hull's own code is Rust.

## User model and autonomy

- **2026-11-12 User model.** One rewritten plain-prose profile, targeting about 2 KiB, plus up to 64 evidence rows tied to inbox answers or overrides, with a 16 KiB total cap; retain the current and one previous revision. Profile edits are top-weight evidence. Reset clears profile and evidence with one confirmation; forgetting evidence triggers a rewrite. No import, seed or per-project gating.
- **2026-10-25 One autonomy switch; 2026-11-13 file-tool path limit.** Seats do ordinary project and machine work without approval prompts. Shell and configured MCP are ordinary tools. The user's request authorizes the work. Spending money and client-facing sends are not default approval gates. Discourage irreversible harm outside the project. No ask-first list or per-action approval gate. Keep a transcript record of everything. File tools default to paths available to Hull's OS user. The intended optional "Limit file tools to project folders" setting is user-controlled and defaults off; when implemented and enabled, it confines file tools to the selected project's canonical root and rejects traversal and symlink escapes. It controls file tools only; `@file`, shell, MCP, skills and commands retain their independent rules.
- **2026-10-25 Away and return.** The app-wide switch enables ordinary automatic decisions. The return briefing uses actual transcript/events, including decisions and basis, results, failures and anything still waiting.

## Voice and release

- **2026-10-23 Local voice.** Sherpa-onnx Parakeet first; push-to-talk, editable transcript, no silent upload. Pin the model archive hash in `crates/voice/src/install.rs`. Voice ships in alpha behind the app's default-on `voice` feature; the CLI never builds sherpa.
- **2026-11-10 sherpa-onnx platform scope.** `vendor/sherpa-onnx-sys` is the macOS static path only. Keep the SHA-256-pinned archive.
- **2026-11-09 Flow.** Feature branch, PR to main; CI on main is the gate. Review when the change is risky, not as a ritual. Dev and staging are collapsed. No status files, proof folders, ADRs or grade PRs.
- **2026-12-04 Quality gates.** CI is fmt, clippy and tests. `scripts/check` counts are a report, not a gate. Keep tests for real product behaviour.
- **2026-11-17 Licence and release.** Apache-2.0. Include LICENSE and third-party notices in downloads. Only the Release workflow publishes to Releases: a `v*` tag on main with its `CHANGELOG.md` section, Apple Development-signed and not notarized. Main pushes never publish (2026-12-06). Notes flag a store schema change, since alpha has no migrations. Never edit or delete an earlier release. Never copy GPL code, including Zed app or openhuman.
- **2026-12-07 In-place update trust.** Hull updates itself from this repository's GitHub Releases over TLS. The zip must match the release's `SHA256SUMS.txt` and carry a valid signature with the same identifier and Team ID as the running bundle; any failure deletes the download and leaves the running app untouched. No separate update server or signing key. The release asset names (`Hull-$TAG-macos-arm64.zip`, `SHA256SUMS.txt`) are a contract with the updater.
- **2026-12-05 Revisions.** Keep `expected_revision` where writers genuinely race or the user sees a conflict: file edits, skills and definitions, host MCP management (content hash), the seat todo plan (a seat can replace another seat's plan), routine edit (stale-draft notice; one-off occurrences key off the routine revision), and decision answers and Away triage. Last write wins for routine pause and delete, and a seat has one saved model route.
