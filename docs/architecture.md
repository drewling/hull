# Architecture

How Hull fits together. Rules for writing the code live in [RUST.md](RUST.md), which owns them.
Product intent lives in [GOAL.md](../GOAL.md).

## Crates

```
hull-core  <-  hull-store, hull-providers, hull-mcp, hull-voice  <-  hull-runtime  <-  hull-cli  <-  hull-app (library edge only)
```

The graph and the edge rules are in [RUST.md#layering](RUST.md#layering), enforced by
`scripts/check-deps`. The headless `hull` CLI is the `hull-cli` crate
(`crates/cli/src/main.rs`). With the app open, the app serves CLI commands on `hull.sock` in the data dir (`crates/cli/src/remote.rs`) and the CLI forwards to it, so both run one `execute` path on one Runtime. Each crate README says what it owns and where to start.

The macOS Runtime reads named project secrets through `vendor/hull-keychain`. Its manifest builds only the vendored Apple Keychain module, keeping GPUI and Metal out of headless tools. Each project has one Keychain item. New project shell commands inherit its values as environment variables. Only the names belong in model context. Literal output masking is a safeguard against accidental echoes. Commands and their children can read, transform or forward values, so only use secrets in trusted projects.

## One store, one process

- All operational state is one SQLite file per data dir, owned by `hull-store`. Store is
  synchronous; `hull-runtime` reaches it through `spawn_blocking`.
- One process owns a data dir. A second opener fails on the store lock instead of sharing it.
  Test: `second_process_cannot_open_an_active_store` (store/tests/integration/coordinator.rs).
- Schema 113 is the frozen beta baseline. `Store::open` upgrades a Hull database at or above it
  step by step after copying it, refuses one from a newer Hull, and moves aside one from before
  the baseline; anything unidentified is moved aside too. See RUST.md invariant 9.
- Every conversation (Hull chat, project leads, seats, the CLI) runs the one harness in
  `hull-runtime`. A crash loses at most the in-flight turn.

## Busy seats

A busy seat reads everything waiting for it before its next model request, after the current
generation or tool batch: user messages, teammate updates, new requests from Hull or a
teammate, and results coming back, whichever work they belong to. Hull chat follows the same
rule, except that the answers of one grouped handoff are read together once all have arrived.

A foreground shell command does not hold a message back. Once something is waiting, the command
has two seconds to finish, then moves to the background and wakes the seat when it exits.
Stopping the run that was waiting for it still stops it. A request that run was serving stays open
until the turn the exit wakes answers it.

Send and Return steer by default. Settings > Input can switch them to Queue, which saves a
separate turn. Command-Return reverses the choice once. A steered message belongs to the seat,
not to one run, so if the turn ends first the next turn reads it at its first request.

A turn ends with one answer, which goes to everyone whose request joined it. Work passed on
keeps the turn's first request open until the result returns, and the turn that reads the
result answers it. A seat cannot end such a turn by waiting: it answers the other requests
first. A turn that ends by asking the user answers nothing: requests that joined
it get their own turn. A finished answer to a request goes out before anything new is read,
so a late message cannot replace it.
If a reader fails, its saved messages from other seats return to delivery. Stop Seat
removes pending work before cancelling the reader.

Only an explicit interrupt stops the current turn. For an urgent `send_message` to a
project seat, save the instruction and put it ahead of waiting work before cancelling
the original run. Preserve the relative order of the other messages. Words such as
“urgent” have no effect on scheduling.

## GPUI is a viewport

`hull-app` renders projections from `Runtime` and submits intent methods back. It holds no
queue, retry policy or orchestration, and never names `hull_store` types. Selection, scroll and
focus are presentation state and never wake a seat. View rules: [RUST.md#gpui](RUST.md#gpui).
Screens and references: [design/ia.md](design/ia.md). Hull keeps its branded spinner animated by default, static for reduced motion and increased contrast; use toolkit widgets elsewhere.

## Safety invariants

The nine invariants and the test guarding each are in [RUST.md#invariants](RUST.md#invariants).

## Performance budgets

Targets, not measurements. Measure the release app on a recorded host with a real Runtime;
a missing measurement is not a pass, and a miss means investigate, not relabel.

| Metric | Target |
|---|---|
| Cold launch to usable shell | median under 2 s, no observed startup stall |
| Main-thread work per demanded frame | p95 5 ms, p99 8.3 ms |
| Scroll at 60 Hz | at most 1% missed frames, no stall over 100 ms |
| Scroll input to visible update | p95 50 ms, p99 100 ms |
| Local command and selection feedback | p95 100 ms, p99 200 ms |
| Idle UI RSS over a blank AppKit and Metal window, same size and scale | median 64 MiB at 1 seat |
| Extra UI RSS over Runtime | median 128 MiB at 20 active seats; peak 256 MiB at 100-seat render stress |

Startup, idle RSS and idle CPU at 1, 5 and 20 seats: `crates/cli/examples/footprint.rs` (the
command is in its doc comment).

Memory while working: `scripts/measure-seats --periods 3` repeats work and idle periods in one
Runtime process and reports peak and settled RSS beside live heap bytes per period, so retained
allocations are told apart from allocator high-water marks; growth that keeps climbing across
periods in both columns is the thing to investigate before calling it a leak. Adding
`--app --app-rounds 200` opens a scratch store, never Application Support, in the signed Dev
`hull-app` (build it with `scripts/ui-capture/dev.sh build`) with each seat holding a finished run
of that many tool replies, and reports the app's peak from launch, its settled median and its child
processes apart. Keep the measurement window visible. Both idle and stream measurements
wait for the first usable shell frame before settling. A startup error or a 90-second wait
without a usable frame fails the measurement. Compare the app's settled figure minus the Runtime's idle figure at the same seat
count with the "Extra UI RSS over Runtime" row, in like units (`ps` reports KiB). `--app-stream N` streams one reply of N deltas through the app's default seat from a loopback
chat-completions server (loopback `http://127.0.0.1:<port>` is accepted for `chat_completions` routes),
sent with the `hull` CLI over `hull.sock`, and reports idle, peak and settled app RSS. The script does
not drive the windowed app's UI. `--app-ui N` instead plays N cycles of seat switching and opening and closing the file preview
(`UI_CYCLE` in the script) through the Dev app's offscreen scenario driver (`scripts/ui-capture/dev.sh shot`, scratch store) and
reports idle, peak and settled app RSS; the app there has no native window, so it is the same Runtime, store and views without
the window server's share.

App rows also report the app's private physical footprint when macOS supplies it. It is diagnostic
context for clean shared mappings; it does not replace the RSS release budget.

Measured 2026-12-12 on an Apple M5, 24 GB, macOS 27.2, signed Dev build of db87df67c, one seat, a busy host (load 4 to 20):
streaming 300 deltas over about 6 s in the windowed app: idle 92 to 114 MB, peak 105 to 121 MB, settled 102 to 122 MB. Seat
switching and preview open/close, offscreen: 20 cycles idle 116.5, peak 129.3, settled 129.3 MB; 60 cycles idle 116.7, peak
131.5, settled 131.5 MB, so more cycles added about 2 MB and no growth that keeps climbing. Against the Runtime's 14.6 MB idle
that is roughly 80 to 102 MB extra, over the 64 MiB median target (a miss to investigate, not a pass); streaming itself added
7 to 15 MB, and switching and previews about 13 MB over idle.

On 2026-12-13, signed Dev build 40768042d on the same host, `scripts/measure-seats --app --idle 5 --app-settle 5
--app-seconds 10 --app-stream 300 --app-ui 20` gave these medians in MiB, excluding child processes.

| Idle seats | Runtime RSS | Windowed app RSS | Extra UI RSS |
|---|---:|---:|---:|
| 1 | 14.5 | 114.0 | 99.5 |
| 5 | 14.7 | 113.9 | 99.2 |
| 20 | 14.8 | 114.1 | 99.3 |

One idle seat exceeded the 64 MiB target by 35.5 MiB. One 300-delta stream started at 114.3 MiB, peaked at 121.5 during
streaming and settled at 121.8. In a separate windowed run, 20 seeded workers each streamed 300 deltas from the same
loopback fixture via concurrent `hull seat … send` calls. Median RSS across 65 samples with all 20 streams active was
136.2 MiB, or 121.4 MiB above the 20-seat idle Runtime, within the 128 MiB target for this workload.

For attribution (#7049), `vmmap -summary` and `footprint` on signed Dev build 9671567c1 showed about 110 MiB RSS and
47 MiB physical footprint at idle. Shared and clean mappings contribute to RSS. Dirty memory included about 16 MiB of
window IOSurface, 15 MiB of malloc allocations, 4 MiB of GPU buffers and 6 MiB of static data. The footprint helps
explain the gap. The RSS target still applies and reducing retained memory remains open.

On 2026-12-13, three fresh scratch launches of signed Dev build `389fa403d`, each settled for ten seconds, measured
100.1, 111.8 and 112.1 MiB RSS on an Apple M5, 24 GB, macOS 27.2 host with a load average from 8 to 17. The median
111.8 MiB app RSS minus the matching 14.6 MiB one-seat Runtime RSS is 97.2 MiB of idle UI overhead. The same app was
112.2 MiB before a 300-delta stream, peaked at 119.4 MiB and settled at 119.1 MiB. Its fresh physical footprint was
49 MiB, with 16 MiB IOSurface, 15 MiB malloc and 1.4 MiB graphics allocations. Heap reported 12.6 MiB allocated,
with no single retained application allocation that can account for the remaining RSS. This remains above the 64 MiB
idle target.

On 2026-12-13, signed Dev build `50d7c2c92` measured 111.7, 111.1 and 111.5 MiB app RSS at
one, five and 20 idle seats, beside 14.5, 14.3 and 14.7 MiB for the matching Runtime processes.
That is 97.2, 96.8 and 96.8 MiB idle UI overhead, respectively. A 300-delta stream began at
111.6 MiB, peaked at 118.3 MiB and settled at 118.5 MiB. Twenty offscreen preview cycles began
at 113.5 MiB, peaked at 125.3 MiB and settled at 125.2 MiB. The preview cache fix releases the
decoded image after its close animation, but these RSS figures remain above the one-seat target.
The scratch CLI targeted the global Lead project and rejected sends to the seeded workers, so this
run could not verify the 128 MiB target for 20 active seats.

On 2026-12-14, signed Dev build `3972ac9f7` on the M5 (24 GB, macOS 27.2) used 256-pixel
glyph and icon pages with the existing image packing limit. At one, five and 20 idle seats,
median app RSS was 111.5, 111.3 and 111.4 MiB. Subtracting matching Runtime RSS of 14.8,
14.6 and 15.0 MiB gives 96.7, 96.7 and 96.4 MiB of UI overhead. One idle seat still exceeds
budget by 32.7 MiB. In separate one-seat samples, `footprint` reported 48 MiB vs 49 MiB
on `5f672c083`. Both included 16 MiB of IOSurface and 15 MiB of small malloc allocations.
Dirty IOAccelerator memory was 1,424 vs 1,456 KiB. This comparison cannot isolate the RSS
effect of the smaller pages.

`scripts/measure-seats --app --idle 5 --app-settle 5 --app-seconds 10 --app-stream 300 --app-ui 20`
measured 111.6 MiB before streaming, 118.6 peak during streaming and 118.7 settled. Offscreen
preview cycles measured 113.7 / 126.5 / 126.5 MiB (idle / peak / settled) at 20 cycles and
113.4 / 136.2 / 115.1 MiB at 60. For 20 active seats, set the scratch CLI project ID to
Measure, send one loopback stream per worker and sample every 100 ms. All 20 completed.
The 65 samples while all streams overlapped had median RSS 128.1 MiB, or 113.1 MiB over
the matching idle Runtime, within the 128 MiB budget.

On 2026-12-14, a fresh one-seat launch of signed Dev build `8ef611a41` measured 112.0 MiB
RSS after seven seconds. `footprint` reported 48.9 MiB. Its dirty memory was 15.9 MiB of
window IOSurface, 15.3 MiB of malloc (12.3 MiB allocated and 3.0 MiB fragmentation),
1.4 MiB of IOAccelerator and 0.9 MiB of graphics-owned memory. Font data was 2 KiB and
image data under 0.4 MiB. GPUI's 64 MiB inactive image-atlas allowance was not populated
in this idle launch, so lowering it is not an evidenced reduction. The remaining RSS is
mostly shared clean mappings, window backing storage and allocator residency. The 64 MiB
one-seat target remains unmet.

On 2026-12-14, signed Dev build `45c53f534` measured median app RSS of 111.7, 111.5 and
111.3 MiB at one, five and 20 idle seats. The matching Runtime medians were 14.7, 14.6 and
15.0 MiB, leaving about 97, 97 and 96.3 MiB of UI overhead. A 300-delta stream measured
112.1 / 119.0 / 119.1 MiB (idle / peak / settled). Preview cycles measured 113.8 / 154.3 /
126.3 MiB at 20 cycles and 113.6 / 127.8 / 127.8 MiB at 60. All 20 concurrent 300-delta
streams completed. Across 65 samples while they overlapped, median app RSS was 128.7 MiB,
or 113.7 MiB over the 20-seat Runtime baseline, within the 128 MiB active-work target.
The standard `measure-seats` sampler did not retain enough Runtime samples on this run even
though its helper completed every phase, so the idle figures above use ten explicit one-second
samples after a ten-second settle from the same helper and signed app.

On 2026-12-14, signed Dev build `5f1a18a9f` compiled hull-app as one release codegen unit.
The binary shrank from 111,205,744 to 104,799,264 bytes compared with `e0180face`.
In preliminary one-seat builds with the same profile change, vmmap showed 24.1 vs 22.0 MiB resident in the executable’s
`__TEXT` segment. Both used 16 MiB of IOSurface and 15 MiB of small malloc allocations.
A single codegen unit limits parallel compilation of the app.

On the same M5, `scripts/measure-seats --app --idle 5 --app-settle 5 --app-seconds 10
--app-stream 300 --app-ui 20` gave median app RSS of 109.4, 109.1 and 109.2 MiB at one,
five and 20 idle seats. Matching Runtime medians were 14.7, 14.6 and 14.7 MiB, leaving
94.7, 94.5 and 94.5 MiB of UI overhead. One idle seat remains 30.7 MiB over budget (#7049).
The sampler uses elapsed time and cannot confirm that a covered window has drawn the ready shell.

Separately, three launches with a confirmed ready frame and Inbox navigation via accessibility
gave median one-seat RSS of 139.1 MiB (124.4 MiB over Runtime). This includes navigation and
accessibility work. A 300-delta stream measured 109.8 MiB idle, 116.0 during streaming and
116.1 settled. Preview cycles settled at 123.9 MiB after 20 and 125.8 after 60 in separate runs.
All 20 simultaneous loopback streams completed. Median RSS across 65 overlapping samples
was 125.2 MiB, or 110.5 MiB above Runtime, within the 128 MiB active target.

On 2026-12-14, signed Dev `dc785f956` optimized hull-runtime for size with one codegen
unit. The signed app measured 97,890,768 bytes vs 104,799,296 for `aa6653dc9`. One-seat
`vmmap` samples showed 21.7 vs 22.0 MiB resident in the executable’s `__TEXT`. Both had
16 MiB of IOSurface and 15 MiB of small malloc allocations. Four launches each in ABBA
ABBA order gave median app RSS of 109.15 vs 109.3 MiB. This difference is within the
observed variation. A single codegen unit also reduces build parallelism.

On the same M5 with the preceding sampler settings, one seat measured 99.0 MiB app RSS
(109.3 peak) minus 14.2 MiB Runtime, or 84.8 MiB. A repeat measured 109.3 minus 14.1,
or 95.2 MiB. Five and 20 idle seats measured 108.8 and 109.0 minus 14.3 each, or 94.5
and 94.7 MiB. Three separate launches with a confirmed ready frame and Inbox navigation
gave a median 139.4 MiB app RSS, 125.2 MiB over the first Runtime sample. The 64 MiB
idle target remains unmet (#7049).

One 300-delta stream measured 109.6 / 115.4 / 115.5 MiB idle, peak and settled. All 20
concurrent streams completed with median RSS of 124.5 MiB across 65 overlapping samples,
110.2 MiB over the matching Runtime, within the 128 MiB target. Preview cycles measured
110.8 / 163.4 / 123.4 MiB at 20 cycles and 110.9 / 125.1 / 125.1 MiB at 60.

On 2026-12-14, signed Dev `a9b053679` started Metal buffers at 64 KiB, retained at most
two idle buffers and used one release codegen unit each for GPUI and gpui-component.
Four launches each in ABBA ABBA order on the same M5 gave median one-seat RSS of
109.05 MiB on the alpha.52 source and 108.75 MiB on the candidate. This small difference
is within launch variation. Sampled resident executable `__TEXT` went from 21.7 to
21.3 MiB, IOAccelerator from 1,424 to 1,232 KiB and IOSurface stayed at 15.9 MiB.

Separate preview runs on that build measured 110.9 / 155.2 / 122.8 MiB idle, peak and
settled at 20 cycles and 110.9 / 122.0 / 112.8 MiB at 60. After the reply change, signed
Dev `2be48834b` measured 110.5 / 122.9 / 122.8 MiB at 20 cycles. With the same sampler
settings, one, five and 20 idle seats measured 108.5, 108.8 and 109.0 MiB minus 14.1,
14.1 and 14.4 MiB Runtime. One-seat overhead was 94.4 MiB, 30.4 MiB above target
(#7049). Three launches with confirmed Inbox navigation gave a median 138.8 MiB RSS,
124.7 MiB over Runtime. One 300-delta stream measured 109.1 / 114.8 / 114.6 MiB.
All 20 concurrent streams completed with median RSS of 124.75 MiB across 65 overlapping
samples, 110.4 MiB over Runtime, within the 128 MiB target.

On 2026-12-14, signed Dev `3fd7af7c5` capped the first GPUI arena chunk at 256 KiB
and released unused chunks after smaller frames. At one idle seat, `heap` reported
11.9 MiB allocated vs 12.4 MiB on `2be48834b`. The two 1 MiB allocations became
two 256 KiB allocations and one 1 MiB allocation. Both mapped 21.4 MiB of resident
executable text and a 15.9 MiB window surface. Four one-seat launches each in ABBA
ABBA order gave median RSS of 109.1 vs 109.0 MiB. The heap reduction did not produce
a measurable RSS saving. With the same sampler settings, 20 and 60 preview cycles
measured 111.1 / 123.5 / 123.5 and 111.2 / 123.4 / 111.7 MiB (idle / peak / settled).

After the Work Plan fix, signed Dev `f63ea4c3a` on the same M5 measured 108.8 and
109.2 MiB median app RSS at one and 20 idle seats vs 14.3 and 14.4 MiB for Runtime.
That leaves 94.5 and 94.8 MiB of UI overhead. One seat remains 30.5 MiB above target
(#7049). Three separate launches with Inbox navigation confirmed through accessibility
gave median app RSS of 142.5 MiB, 128.2 MiB above Runtime. One 300-delta stream measured
109.0 / 114.8 / 114.7 MiB and 20 preview cycles measured 110.5 / 123.2 / 123.2 MiB.
All 20 concurrent 300-delta streams completed. The 70 samples during overlap had median
RSS of 125.1 MiB, 110.7 MiB above Runtime and within the 128 MiB active target.

On 2026-12-14, signed Dev `f59ce82be` grew GPUI arenas in 256 KiB chunks for ordinary
overflow. At one idle seat the 1 MiB allocation in the previous profile was gone and
there were three 256 KiB allocations. Live heap was 11.2 MiB, resident executable text
21.4 MiB and the window surface 15.9 MiB. On the same M5 with the same sampler settings,
one, five and 20 idle seats measured 109.2, 109.0 and 109.1 MiB app RSS vs 14.2, 14.2
and 14.4 MiB Runtime. The one-seat difference of 95.0 MiB still exceeds the target
by 31.0 MiB (#7049). Three separate launches with Inbox navigation confirmed through
accessibility gave a median 142.8 MiB app RSS, 128.6 MiB above Runtime. The first
navigation attempt never exposed the project to accessibility and was excluded.

Four launches each in ABBA ABBA order gave median one-seat app RSS of 109.1 MiB on
`44a05aa82` (same tree as alpha.54) and 109.0 MiB on the candidate, within launch variation.
One 300-delta stream measured 109.3 / 115.1 / 115.1 MiB idle, peak and settled.
Twenty preview cycles measured 110.8 / 153.0 / 123.3 MiB vs 110.5 / 123.2 / 123.2
on `f63ea4c3a`. All 20 concurrent streams completed. Median app RSS during overlap
was 124.2 MiB across 66 samples, 109.8 MiB above Runtime and within the active target.

On 2026-12-14, signed Dev `fe7ac3011` started the event arena at 16 KiB. At one
idle seat, `heap` showed two 256 KiB allocations instead of three and 10.9 MiB
allocated overall. Resident executable text was 21.4 MiB and IOSurface was
15.9 MiB. On the same M5, app RSS at one, five and 20 idle seats was 109.2,
109.2 and 109.0 MiB against 14.1, 14.3 and 14.7 MiB for Runtime. The one-seat
overhead of 95.1 MiB exceeds the target by 31.1 MiB (#7049). The timed sampler
does not verify that a frame has drawn. With Inbox navigation confirmed through
accessibility, three launch medians ranged from 128.3 to 143.0 MiB during
compilation. Their median was 130.7 MiB, 116.6 MiB over Runtime.

Four launches each in ABBA ABBA order during compilation gave median one-seat
app RSS of 109.24 MiB for `7eea4be1b` (alpha.55 tree) and 109.29 MiB for
`fe7ac3011`. The reduction in reserved memory made no measurable difference to RSS.

After the project prompt change, signed Dev `ecbf92c18` measured 109.1, 109.1
and 109.2 MiB app RSS at one, five and 20 idle seats against 14.2, 14.2 and
14.4 MiB for Runtime. One seat still exceeded the target by 30.9 MiB.
One 300-delta stream measured 108.9 / 114.7 / 114.7 MiB idle, peak and settled.
Twenty preview cycles measured 110.6 / 163.5 / 123.3 MiB against 110.8 / 153.0 /
123.3 MiB on `f59ce82be`. All 20 concurrent 300-delta streams completed. Across
66 overlapping samples, median app RSS was 124.2 MiB, 109.8 MiB above Runtime
and within the 128 MiB active target.

On 2026-12-14, signed Dev `09f971b63` optimized hull-app for minimum code size.
The app shrank from 97,099,872 bytes on `761813f01` (alpha.56 tree) to 94,218,272.
Resident executable text fell from 21.4 to 20.8 MiB. Both launches used 15.9 MiB
of IOSurface and 10.9 MiB of live heap. Four launches each in ABBA ABBA order
gave median one-seat RSS of 109.28 vs 108.46 MiB. An earlier comparison during
compilation was noisy (105.96 vs 108.27 MiB). Three separate launches of the
earlier candidate `e537152eb` with confirmed Inbox navigation gave median RSS
of 140.0 MiB. The timed sampler alone cannot verify a ready frame.

On the same M5 with the same sampler settings, one, five and 20 idle seats
measured 108.2, 108.6 and 108.3 MiB vs 14.1 MiB for Runtime at each count.
UI overhead was 94.1, 94.5 and 94.2 MiB. One seat remains 30.1 MiB above
target (#7049). One 300-delta stream measured 108.0 / 113.8 / 113.8 MiB
idle, peak and settled. Twenty preview cycles measured 109.7 / 162.2 / 122.2 MiB
vs 110.6 / 163.5 / 123.3 on `ecbf92c18`. All 20 concurrent 300-delta streams
completed. Across 66 overlapping samples, median app RSS was 123.1 MiB,
109.0 MiB over Runtime and within the 128 MiB active target.

On 2026-12-14, signed Dev `6ba2ffca2` optimized GPUI and its UI dependencies
for minimum code size. The app shrank from 94,218,272 bytes on `f5af1120f`
(alpha.57) to 91,527,360. Resident executable text fell from 20.8 to 18.9 MiB.
Both launches used 15.9 MiB of IOSurface and 10.9 MiB of live heap. Four
launches each in ABBA ABBA order during compilation gave median one-seat
app RSS of 108.51 vs 106.71 MiB. Twenty offscreen preview cycles measured
108.2 / 121.0 / 120.6 MiB idle, peak and settled vs 108.1 / 150.0 / 109.1
at 60 cycles.

After the status-check prompt fix, signed Dev `1fe16a666` on the same M5
with the same sampler settings measured 106.6, 106.4 and 106.4 MiB at one,
five and 20 idle seats against 14.1, 14.1 and 14.2 MiB for Runtime. UI overhead
was 92.5, 92.3 and 92.2 MiB. One seat remains 28.5 MiB above target (#7049).
Timed samples do not confirm a ready frame. One 300-delta stream measured
106.6 / 112.2 / 112.3 MiB and 20 preview cycles measured 107.8 / 120.2 /
120.2 MiB. All 20 simultaneous 300-delta streams completed. Median app RSS
during overlap was 121.5 MiB across 65 samples, 107.3 MiB over Runtime
and within the 128 MiB active target.

On 2026-12-14, signed Dev `f6aca0883` used ThinLTO and size optimization across
crates. The signed app shrank from 91,527,360 bytes on `ecee4a06f` (alpha.58)
to 87,553,904. Four one-seat launches each in ABBA ABBA order on the M5
gave median app RSS of 106.73 vs 106.05 MiB. Each launch settled for five
seconds before five samples a second apart. The Runtime benchmark compiled
during part of the comparison. In separate launches, resident executable text
fell from 18.9 to 18.3 MiB. Both had 10.9 MiB of live heap, 15.9 MiB for the
2560 × 1600 Metal drawable and a 48 MiB physical footprint.

With `scripts/measure-seats --check --app --idle 5 --app-settle 5 --app-seconds 10 --app-stream 300 --app-ui 20`,
one, five and 20 idle seats measured 105.9, 105.9 and 106.0 MiB app RSS
against 13.6, 13.7 and 14.0 MiB for Runtime. UI overhead was 92.3, 92.2
and 92.0 MiB. One seat remains 28.3 MiB over budget (#7049). One stream
measured 105.9 / 111.1 / 111.1 MiB idle, peak and settled. All 20 concurrent
300-delta streams finished. Median app RSS across 70 overlapping samples
was 120.6 MiB, 106.6 MiB over Runtime and within the 128 MiB active target.

Timed launches cannot establish readiness. After compilation, two launches
each in ABBA order with Inbox navigation confirmed via accessibility gave
median app RSS of 137.9 vs 137.3 MiB (123.7 MiB over Runtime on the candidate).
Earlier unpaired launches varied from 127.3 to 138.1 MiB during baseline
compilation and 137.1 to 137.2 MiB on the candidate.

Offscreen seat switching and previews measured 107.3 / 159.7 / 119.7 MiB
at 20 cycles and 107.2 / 161.5 / 121.5 at 60. Alpha.58 during compilation
measured 90.3 / 118.3 / 112.9 and 108.1 / 118.3 / 109.6 respectively.
The sampler includes the final PNG and can miss brief peaks. A repeat at
20 cycles reached 119.5 MiB before the last two seconds and 159.5 only
in the final sample. These runs do not establish a preview memory saving.

On 2026-12-14, signed Dev `c35eea745` optimized hull-runtime for minimum code
size on the same M5. The signed app fell from 87,553,904 to 85,813,056 bytes.
Four one-seat launches per build in ABBA ABBA order with the alpha.59 timings
gave 105.90 vs 105.67 MiB median app RSS. This is a small difference within
launch variation. Resident executable text measured 18.3 vs 18.0 MiB, live
heap 10.9 vs 11.0 MiB and the Metal drawable 15.9 MiB on both.

With the same measure-seats command as alpha.59, one, five and 20 idle seats
measured 105.2, 105.5 and 105.6 MiB app RSS against 13.6, 13.8 and 13.7 MiB
for Runtime. Overhead was 91.6, 91.7 and 91.9 MiB. The one-seat result
exceeds the 64 MiB target by 27.6 MiB (#7049). Timed launches do not confirm
readiness. With Inbox navigation confirmed via accessibility, ABBA launches
gave 137.7 vs 137.1 MiB median app RSS, or 123.5 MiB over Runtime on the
candidate. Other measurement and live chat windows were open during sampling.

One 300-delta stream measured 105.9 / 110.2 / 110.2 MiB idle, peak and settled.
All 20 simultaneous streams finished. Across 70 overlapping samples the median
app RSS was 120.45 MiB, about 106.8 MiB over Runtime and within the 128 MiB
target. Offscreen seat switching and previews measured 106.8 / 155.5 / 118.8
MiB at 20 cycles and 106.9 / 118.6 / 110.9 at 60. Sampling includes the final PNG and can miss brief peaks.

On 2026-12-14, signed Dev `9752fa3a2` used full link-time optimization.
On the same M5, four one-seat launches per build in ABBA ABBA order gave
105.52 MiB median app RSS on alpha.60 and 102.45 on the candidate. Separate
profiles during compilation showed 18.2 vs 15.8 MiB of resident executable
text, 12.6 MiB live heap and 31.8 MiB IOSurface on both. Timed samples do
not confirm readiness. With Inbox navigation confirmed via accessibility,
two launches each in ABBA order gave median app RSS of 133.0 vs 124.4 MiB
(111.9 MiB over Runtime on the candidate). Other measurement windows were open during
parts of these runs.

With the alpha.59 measure-seats command, one, five and 20 idle seats used
102.2, 102.3 and 104.5 MiB app RSS vs 12.5, 12.5 and 12.7 MiB for Runtime.
Overhead was 89.7, 89.8 and 91.8 MiB. One seat remains 25.7 MiB over the
64 MiB budget (#7049). One 300-delta stream measured 102.8 / 107.1 / 96.8
MiB idle, peak and settled. All 20 simultaneous streams finished. Median
app RSS during 65 overlapping samples was 117.0 MiB, 104.3 MiB over Runtime
and within the 128 MiB target. Offscreen seat switching and previews measured
104.3 / 135.0 / 115.1 MiB over 20 cycles and 104.0 / 136.2 / 108.4 over 60. Peaks
include the final PNG when sampled.

Long tool-heavy runs (#6921), `measure_seats` release example, one seat, 100 `project.read_file` rounds, tool results of
128 KiB (13.1 MB of results) and 2 KiB: peak live heap bytes 14.3 MB and 1.2 MB, so the loop holds each result once plus about
10% overhead and nothing is dropped; the model still sees every result until compaction. A run with four 1 MiB screenshots
attached to the first message, before the shipped attachment reuse (alpha.29) and after: peak live 8.27 MB and 7.86 MB, wall
about 0.51 s and 0.18 to 0.28 s for the 100 rounds, so attachments are read once per run instead of once per round. The text
runs were unchanged in wall time (0.23 to 0.27 s). The post-tool hook borrows the result from the shared message (no clone of the
owned outcome); `run_post_tool_use_hooks` now also skips encoding the result when no handler matches. `MEASURE_RESULT_BYTES`,
`MEASURE_IMAGES` and `MEASURE_IMAGE_BYTES` size these runs. With the project host context registered in both runs, 100 reads of 128 KiB peaked
at 14.73 MB live without a hook (`MEASURE_HOOK=0`) and 15.00 MB with a command consuming each result (`MEASURE_HOOK=1`).
The latter transcript recorded 100 completed PostToolUse invocations. Use a fresh scratch directory for each run.

On 2026-12-14 the signed Dev candidate used 512 × 512 pages (1 MiB) for small Metal images (#7049).
Idle UI overhead for 1, 5 and 20 seats measured 92.2, 92.1 and 89.6 MiB, above the 64 MiB budget.
App RSS before, during and after 300 streamed deltas was 104.4, 109.8 and 109.6 MiB. For 20 preview
cycles it was 104.0, 153.3 and 113.2 MiB. Concurrent builds and UI changes prevent attributing a
saving to the atlas. Discard the 60-cycle sample because its 30.5 MiB starting RSS was inconsistent.

On 2026-12-14, signed Dev `fb93cb040` deferred editing rules and grammar queries (#7049).
Four one-seat launches each in ABBA ABBA order with the alpha.59 timings gave
104.91 MiB median app RSS on beta.3 and 104.39 on the candidate. In the first pair,
resident executable text was 15.8 vs 15.3 MiB, IOSurface was 31.8 MiB on both and
live heap was 12.5 vs 12.5 MiB. Timed launches can still show “Starting Hull”.
With Inbox navigation confirmed separately, two launches each in ABBA order gave
125.4 vs 122.9 MiB (110.5 MiB over Runtime on the candidate). Builds and other
measurement windows overlapped those checks, so the difference is inconclusive.

With the alpha.59 measure-seats command on the same M5, one, five and 20 idle
seats measured 104.5, 104.4 and 104.5 MiB app RSS vs 12.4, 12.4 and 12.6 MiB
for Runtime. One seat added 92.1 MiB, still 28.1 MiB over budget. One 300-delta
stream measured 103.7 / 109.2 / 108.9 MiB idle, peak and settled. All 20 concurrent
streams finished. Median app RSS over 66 samples with all streams active was
120.34 MiB, 107.7 MiB over Runtime and within the 128 MiB target. Offscreen
seat switching and previews measured 103.0 / 113.5 / 113.5 MiB over 20 cycles
and 103.2 / 116.2 / 116.2 over 60. Sampling can miss brief peaks during PNG capture.

On 2026-12-15, signed Dev 1a7f9a3fc measured 125.7 MiB app RSS and a 115 MB physical footprint with one
empty seat, and 124.9 MiB and 114 MB with 600 tool calls of history. No build ran during either sample.
A minimal AppKit and Metal window with no Hull code, the same 1280 × 800 at 2×, measured 84 MiB RSS and
95 MB footprint. It holds the same two 16 MB drawables and about 39 MB of driver-owned GPU memory. Hull
added about 19 MB of footprint: 17 MB of live heap, the rest fonts, metadata and allocator slack. The
window alone exceeds 64 MiB on a Retina display, so the idle budget now counts what Hull adds above it:
about 41 MiB RSS here (#7049). Earlier idle entries used the old basis, RSS over Runtime.

## GOAL item to modules

Numbers are the requirement numbers in GOAL.md.

| GOAL | Modules |
|---|---|
| 2 MCP | `mcp`, `runtime/project_mcp_config.rs`, `runtime/tool_dispatch/` |
| 3 Providers, fallback, cost | `providers`, `runtime/provider_*.rs`, `store/usage.rs` |
| 4, 5 UI, seats, chat | `app/shell/`, `app/seat_view/`, `app/transcript/`, `runtime/seat_view/` |
| 6, 9 Work, Hull chat, inbox | `runtime/host_conversation/`, `runtime/project_lead.rs`, `store/decision/`, `app/decisions_view/` |
| 7 Routines | `runtime/routines/`, `runtime/routine_scheduler.rs`, `store/routine/` |
| 8 User model | `core/user_model/`, `store/user_model/`, `app/user_model_view/` |
| 10 Away, briefing | `core/away.rs`, `store/away.rs`, `store/briefing/` |
| 11 Restart, idle shutdown | `store/restart_interrupt.rs`, `runtime/lifecycle.rs` |
| 12 Voice | `voice`, `app/voice_capture/`, `core/voice.rs` |
| 13 Light footprint | `cli/examples/footprint.rs`, `mcp` session keys |
| 14 Harness and tools | `runtime/generation_*.rs`, `runtime/tool_dispatch/`, `runtime/project_*.rs`, `runtime/cli/`, `runtime/todo/` |
