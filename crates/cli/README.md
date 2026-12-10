# hull-cli

The headless `hull` binary: `-p`, `run`, seat, work, inbox and auth commands, and `hull mcp`, a stdio MCP server that forwards to the running app ([src/mcp_server.rs](src/mcp_server.rs)).

- Entry: [src/main.rs](src/main.rs); clap grammar in [src/args.rs](src/args.rs).
- Allowed deps: `hull-core`, `hull-runtime`. [src/remote.rs](src/remote.rs) forwards to or serves the running app; [src/install.rs](src/install.rs) links the bundled command into `~/.local/bin`. Owns tracing init and dotenv loading.
- Trap: usage errors exit 2, runtime errors exit 1; `hull voice --help` stays a usage error.
