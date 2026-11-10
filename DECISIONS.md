# Decisions

Live calls that still shape the build. Older history is in git. Add new entries at the top: date, decision, one line of why. Mark `REVISIT` if Tayo should look again.

## Product and UX

- **2026-11-10 Agents coordinate by messaging (Tayo).** One send_message tool for every seat and the Hull lead; delegation, handoff and wakes become messages. Like OpenRig's rig send.
- **2026-11-09 New Work stays an ad-hoc composer (Product partner).** Request → project → Send is the primary path, not the only visible controls. Project selection in the composer is only the submission target and does not change the shell's active project. Keep compatible Seat · Auto or explicit seat, model, Run now/Schedule, voice, and approved example controls secondary to Send. Keep slash-command and skill discovery and invocation in the composer. Composer choices, examples, transcripts, and slash-command or skill requests never dispatch by themselves. Submit explicitly with Send, Cmd-Enter, or the existing palette Start action when available. Remove only the unimplemented Defined/Open-ended mission-mode proposal. Missions and slices remain optional, with no mission selector in New Work. Schedule remains the existing V1 follow-up, not a new routine mode. Why: preserve supported capabilities while making the ad-hoc path and explicit dispatch clear.
- **2026-11-06 No take-control mode (Tayo).** No take-control or hand-back mode, lease, typing guard or held queue. Seat chat sends normally, a mid-run message goes in for the seat's next turn, and automatic messages never touch an unsent draft. Why: the mode added state and UI for little value. Supersedes GOAL.md's old typing-guard line and seat-view's control states.
- **2026-10-23 Projects-first app map.** `docs/design/ia.md` is the UX authority. Inbox on top of a projects-first sidebar; pods are not a nav level; seat rows lead with the task title. Supersedes the slice 04 workbench brief.
- **2026-10-23 Toolkit.** `gpui-pre` 0.3.9 with `gpui-kit` / `gpui-component` 0.8.0 on Rust 1.99.1 (`rust-toolchain.toml`). Commit to it and fix defects in place; no second renderer.
- **2026-10-22 Icons.** Lucide (ISC). Status marks are Hull's own SVGs.
- **2026-10-22 Obvious defaults.** When a choice has a clear modern open-source default, pick the current maintained one and proceed. Escalate only paid, irreversible or direction-changing choices.

## Providers and auth

- **2026-11-10 Claude auth (Tayo, replaces 2026-11-09).** Claude by API key, Console credits, or the user's Claude subscription through Hull's own OAuth (or an imported Claude Code login, with consent). The subscription request shape follows jcode: Claude Code's billing marker as the first system block and the oauth and feature betas, no identity sentence. OpenAI keeps Sign in with ChatGPT.
- **2026-10-22 One working provider is enough** to keep moving. OpenAI is proven live.

## Runtime and store

- **2026-10-29 Hull global instructions.** The new canonical file is `AGENTS.md` under the effective Hull data directory, including an explicit data-dir override. Missing is normal. Do not automatically read other tools' global configs; portable seat instructions retain their pinned source path/hash as authority.
- **2026-10-21 One SQLite store** (bundled rusqlite, WAL). One Hull process per data directory, enforced by a file lock. Authored files stay readable. Store is synchronous; Runtime owns async. One Tokio runtime with CancellationToken.
- **2026-11-10 A restart interrupts, nothing re-runs.** A restart marks unfinished tool calls interrupted with an unknown outcome and appends a synthetic error result; no tool re-runs automatically, and fallback retries only an attempt that dispatched no tool (audit P2-06).
- **2026-10-21 MCP** via official RMCP, stdio and Streamable HTTP.
- **2026-10-21 Scheduling runs while Hull is running and the Mac is awake.** Launch reconciles missed runs into one catch-up (24 h window). REVISIT if unattended wake is needed.
- **2026-10-22 Routines** use Jiff with the bundled tz database; fold picks the earlier instant, a real gap is a visible skip, anything else is a visible error.
- **2026-10-22 Only an explicit user action accepts work.**
- **2026-10-22 Decision urgency** is Normal or Urgent, set by the asker. Notifications only for newly actionable items, generic previews by default.
- **2026-10-21 Native deps** (SQLite, AWS-LC, sherpa-onnx) are fine behind Rust boundaries. Hull's own code is Rust.

## User model and autonomy

- **2026-10-22 User model caps:** 16 KiB and 64 beliefs active; active plus one previous revision kept.
- **2026-10-25 One autonomy switch (Tayo, updated 2026-10-30).** Seats do ordinary project and machine work without approval prompts. Shell and configured MCP are ordinary tools. What the user asks Hull to do is the authorization. Spending money and client-facing sends are not default approval gates. Discourage irreversible harm outside the project. There is no ask-first list or per-action approval gate. Keep project-root checks and a transcript record of everything. This supersedes the separate self-answer/evaluation unlock and six-class approval design.
- **2026-10-25 Away and return.** The one app-wide switch enables ordinary automatic decisions. The return briefing comes from actual transcript/events, including decisions and basis, results, failures and anything still waiting.

## Voice

- **2026-10-23 Local sherpa-onnx Parakeet** first. Push-to-talk, editable transcript, no silent upload. Pin the model archive hash in `crates/voice/src/install.rs`. Voice ships in alpha behind the app's default-on `voice` feature; the CLI never builds sherpa.
- **2026-11-10 `vendor/sherpa-onnx-sys` is the macOS static path only**, because Hull ships only on macOS and the Tauri, Android, iOS, Windows and shared-link code was dead weight; the SHA-256-pinned archive stays.

## Process

- **2026-11-09 Flow (Tayo, replaces 2026-10-23).** Feature branch, PR to main with required checks, one review, merge. dev and staging are collapsed. No status files, proof folders, ADRs or grade PRs.
- **2026-11-09 Quality gates (Tayo, replaces 2026-10-22).** CI is fmt, clippy, tests, `scripts/check` (counts may only go down) and `scripts/pr-rules`. Keep tests that cover real product behaviour.
- **2026-10-21 CI runs on the self-hosted Mac runner** (`hull-local`) because GitHub Actions billing is capped. The temporary runner uses GitHub's stock runner application; see [Adding self-hosted runners](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/add-runners) for its install and registration flow. REVISIT if billing is restored.
- **2026-10-21 One GitHub account**, so the reviewer's written OK on the PR is the approval of record.
- **2026-11-09 Licence: Apache-2.0; notarisation later** (Tayo). Add LICENSE and third-party notices before the first public tag. Builds stay local until a Developer ID is bought. Never copy GPL code (Zed app, openhuman).
