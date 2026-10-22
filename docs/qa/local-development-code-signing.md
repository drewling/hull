# Local development code signing

`docs/scripts/sign-dev` signs a local build with the approved `Apple Development` identity and a stable bundle identifier. It is a developer convenience only and is not used by CI.

Build the live-proof example once, sign the resulting binary, then run that same signed path:

```sh
cargo build --locked -p hull-runtime --example live_proof
./docs/scripts/sign-dev live-proof target/debug/examples/live_proof
./target/debug/examples/live_proof --provider openai --model gpt-6.1-sol
```

For the desktop app, pass its `.app` bundle with the `app` selector:

```sh
./docs/scripts/sign-dev app /path/to/Hull.app
```

The helper uses identifier `com.hull.desktop.live-proof` for the example and `com.hull.desktop` for the app, then runs strict code-signature verification. The first signed run may show a macOS Keychain authorization prompt; have the authorized operator approve it. Do not rebuild or replace the binary between approval and the run that needs the credential. The local identity is selected by its display label, `Apple Development`; no identity email or credential data belongs in repository files.

This procedure documents the intended stable signing path. The helper itself does not access Keychain, inspect credentials, or launch a browser. CI does not sign artifacts.
