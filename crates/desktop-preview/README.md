# Hull desktop preview

Native Windows x64 diagnostic entry, separate from the agent app.
Build: `cargo build --locked -p hull-desktop-preview --no-default-features`.
Requires an absolute `--scratch-profile` run identifier named `hull-desktop-preview-NAME`.
The input is memory-only; the profile directory is not opened, read or written.
No Runtime, services, voice, projects, tools, process execution or provider sign-in.
See `docs/windows-desktop-preview.md` for the native smoke plan and exact limits.
