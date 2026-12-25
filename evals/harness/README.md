# Live harness evaluation

Use two trusted signed Hull CLI builds and a working default provider in the same profile.
This uses real model calls, project files and shell commands. Run on demand before changing
the harness and before release. Never run in CI. Keep generated output outside the repository.

```sh
scripts/eval-harness --check
scripts/eval-harness --binary /path/to/before/hull --compare /path/to/after/hull \
  --include-holdouts --repeats 2 --output /tmp/review/hull.json
```

Omit `--compare` for one build. Day-to-day runs omit two holdouts. Use `--only messy-records,edit-brief`
for a targeted experiment. Keep prompts out of the agent instructions. Avoid changing provider
settings during a run. Both builds use the same source profile and default effort. A model change
or unpaired tasks invalidate the comparison.

Each attempt starts with an empty home, a project and a separate temporary data directory.
The runner copies only provider configuration and authentication files from `--host-data`
(default `~/Library/Application Support/Hull`), with every refresh token replaced so a run cannot
renew a sign-in; if the default route's access token has expired, use it once in Hull first. It
never opens the original store. These are
temporary directories, not a security sandbox. Use a dedicated test account for sensitive work.
The signed CLI uses `hull -p` for ordinary tasks. The longer scenarios use seat messages, an
explicit compaction and work assigned through the project lead.

## Reading results

The JSON files contain each task's files and action checks, timing, usage and a path to a
private action transcript for failures. Transcripts omit arguments, message content and
provider reasoning. The comparison prints pass rates by ability and repeat, their range in
percentage points, and costs including failed attempts per completed task. A single failed
task counts against each ability it exercises. With just two runs the range is descriptive.
Review failures before drawing conclusions. Plain checks can miss poor explanations or a
superficial edit, especially in planning and status reports.

First and peak refer to reported input tokens. Input includes cache reads and writes. Cached
is the read subset. A null price means the provider did not report a cost. Source sizes are
approximate serialized bytes across ordinary model requests. They separate base instructions
and framing, seat instructions, instruction files, the skill index, tool schemas and MCP
signatures, history, tool arguments, results, loaded skills and provider replay. Older builds
only report aggregate system size. Summary calls contribute to usage even when the ordinary
request trace excludes them. Image payloads are excluded.

See the [initial baseline and removal trial](baseline.md).
