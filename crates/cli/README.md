# hull-cli

The headless `hull` binary: `hull -p`, `hull run`, seat, work, inbox and auth commands.

- Entry: [src/main.rs](src/main.rs); clap grammar in [src/args.rs](src/args.rs); commands in
  [src/lib.rs](src/lib.rs).
- Allowed deps: `hull-core`, `hull-runtime`. It owns tracing init and dotenv startup loading.
- Output goes to stdout (JSON with `--json`), diagnostics to stderr. Usage errors exit 2; invalid
  data and runtime errors exit 1.
- Trap: help and version are clap output, but `hull voice --help` stays a usage error (exit 2).
