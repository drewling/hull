# Retraction: Jcode-credential live provider proof

Date: 2026-10-22

`docs/qa/live-provider-proof.md` (merged in #128) and the rows that cite it in `docs/reports/slice-03.md` (item 1, GOAL row 3, the credentialed live-provider proof line) are RETRACTED as proof of Hull-owned auth.

That run used a Jcode-owned credential read from another tool's files and a borrowed client identity (Claude Code and Codex user agents, headers and system lines, and the Codex backend endpoint). Hull may not authenticate that way, see DECISIONS.md "Reference repos are study-only".

What it still shows: the provider adapters can stream a response and a tool call. What it does not show: Hull-owned credentials working against a provider.

Those two files are left unedited on purpose. Existing slice 03 judgments pin their hashes, and the immutable-evidence rule forbids rewriting cited proof. A later judgment cites this file, and the live proof is redone on Hull Keychain or API-key credentials under slice 03 F3c before item 1 can be accepted.
