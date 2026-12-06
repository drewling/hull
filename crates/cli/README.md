# hull-cli

The headless `hull` binary: `-p`, `run`, seat, work, inbox and auth commands.

- Entry: [src/main.rs](src/main.rs); clap grammar in [src/args.rs](src/args.rs).
- Allowed Hull deps: `hull-core`, `hull-runtime`, `hull-voice` for model
  installation. Owns tracing init and dotenv loading.
- Trap: usage errors exit 2, runtime errors exit 1; `hull voice --help` stays a usage error.
