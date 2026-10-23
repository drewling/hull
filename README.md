# Hull

A fast, lightweight desktop app, fully in Rust, for running teams of AI agents. Missions and slices, seats and pods, a decision inbox, routines, a deep model of the user, away mode and voice. macOS first.

Status: pre-alpha. The build brief is [GOAL.md](GOAL.md). Plans, specs and progress live in [missions/](missions/). Every decision made without the owner is logged in [DECISIONS.md](DECISIONS.md).

## Inspired by

Hull learns from these open projects. Where Hull uses code, the licence is listed in [docs/PROVENANCE.md](docs/PROVENANCE.md). Projects marked "study only" informed design and were not copied.

- [jcode](https://github.com/1jehuang/jcode) (MIT): agent protocol and design ideas.
- [OpenRig](https://github.com/mvschwarz/openrig) (Apache-2.0): team, seat and queue model.
- [Zed](https://github.com/zed-industries/zed) (GPL-3.0 app crates, Apache-2.0 GPUI): workspace, dock and panel patterns. Study only. Hull never copies Zed application code and uses GPUI as a dependency.
- [Zeron](https://github.com/zeronsh/zeron) (MIT at repository root): closest analogue for an agent-control app. Look only, pending a licence check of `crates/ui`.
- [gpui-component](https://github.com/longbridge/gpui-component) (Apache-2.0): widgets and theme tokens.
- [runner](https://github.com/yicheng47/runner) (MIT): multi-agent seat surfaces.
- [arbor](https://github.com/penso/arbor) (MIT): worktree, terminal and diff panes.
- [tty7](https://github.com/l0ng-ai/tty7) (Apache-2.0): session survival and palette.
- [zedis](https://github.com/vicanso/zedis) (Apache-2.0): tables, forms and settings.
- [hummingbird](https://github.com/hummingbird-player/hummingbird) (Apache-2.0): list and motion polish.
- [waku](https://github.com/egoist/waku) (GPL-3.0): agent session list and chat surfaces. Study only.
- [sonora](https://github.com/sonorahq/sonora) (GPL-3.0): visual design. Study only.
