# Harness evaluation

`scripts/eval-harness` runs twelve small, mixed-domain tasks through the same CLI seat used by `hull -p`. Each task names at least two shared abilities. No domain has more than three tasks.

Run it from a signed Dev build. The script creates a temporary project and data directory per task. It copies only `provider-routes.json` from the nominated Hull data directory so the signed binary can resolve its existing Keychain credential. It never copies the owner database, credentials file, transcripts, or project files.

```sh
scripts/eval-harness --check
scripts/eval-harness --binary target/debug/hull --repeats 2 --output /tmp/hull-eval.json
```

The JSON result records only pass/fail state from plain file checks, elapsed time, and `hull -p` usage totals. It saves no answer, provider error, credential material, or provider reasoning. Failed synthetic cases receive a private 0600 receipt next to the local output. Receipts omit authentication and reasoning content. The temporary data directory is a private sibling of each workspace, so project tools cannot reach it. It contains a copied route definition and temporary 0600 credential metadata that is deleted with the directory. Keychain remains the authority. Compare builds by running the same model and repeat count, then group results by `abilities`. The two-run variation is the noise range. Keep results and receipts outside the repository.

The runner deliberately reports provider usage as emitted by `hull -p`. It cannot attribute input between prompt layers, schemas, history, tool results, or reasoning without changing the runtime telemetry. That attribution is an open follow-up, rather than an invented estimate.

The `failed-command` task supplies a deterministic failed command and checks recovery. To exercise a deliberately damaged build, run the same task set after removing a tool guide or a compaction path in a disposable branch, compare the matching ability result, and discard the branch. Do not use evaluation prompts as default instructions.
