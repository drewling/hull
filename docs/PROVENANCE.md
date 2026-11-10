# Provenance

Historical source and dependency research. This is not a per-PR or per-item update requirement. The single inspiration list is in [README](../README.md). Current policy is [CONVENTIONS](CONVENTIONS.md): preserve required legal notices once with copied code and distributed dependencies, without a parallel attribution ledger. Dated rows below describe earlier inspections, not current dependency selection or restrictions on reading public source.

| Source | Licence | Use |
|---|---|---|
| jcode (upstream `1jehuang/jcode`, MIT; study checkout `tayoonabule/jcode`) | MIT | Study only for protocol and design ideas. Hull may implement compatible public protocols independently, but has no runtime dependency on jcode files, environment, binaries, branding, or tool identity. |
| OpenRig | Apache-2.0 | Learn from it. Do not copy its code. |
| GPUI | Apache-2.0 | May depend on. |
| Jiff 0.2.38 | Unlicense OR MIT | Used for routine time-zone resolution with the bundled database. The workspace pin and features are in [Cargo.toml](../Cargo.toml); routine behavior is in the [Slice 05 SPEC](../missions/hull-v1/slices/05-doing-the-work/SPEC.md) and tested in Core and Runtime. No source code copied. |
| jiff-tzdb 0.1.9 / IANA 2026e | Unlicense OR MIT for crate; retain bundled IANA notices | Bundled timezone data selected by Jiff. The resolved version is recorded in [Cargo.lock](../Cargo.lock). |
| Zed app code | GPL/AGPL | Visual study only. Never copy application code or add a runtime dependency. |
| Zeron (`zeronsh/zeron`, `4cd15917561a4d91a763e05356afd45ea6d37fff`) | MIT at repository root | Visual study only. Never copy application code or add a runtime dependency. Keep look-only pending a separate licence check of `crates/ui`. The root MIT notice does not establish that subtree's licence. Root [LICENSE](https://github.com/zeronsh/zeron/blob/4cd15917561a4d91a763e05356afd45ea6d37fff/LICENSE) checked 2026-10-23. |
| Omnigel bundle 2026-10-22 (Crews 0.2.5, Instant-SME 2.0.3, Iterative Plan Improvement 0.1.2, Omnigel 0.1.3) | No licence granted | Concepts only. No code or prompt text ported. |
| Lucide icons (`lucide-icons/lucide`, tag `1.61.0`) | ISC | Planned for slice 04 (workbench brief 3.4). Vendor the listed SVGs into `crates/app/assets/icons/` with `LICENSE.lucide`. Hull changes only `stroke-width`. |
| keyring-core 1.0.1 + apple-native-keyring-store 1.0.2 | MIT OR Apache-2.0 | Keychain storage for the OpenAI sign-in session (API keys come from the environment). `keyring-core` Entry API plus the Apple `keychain` feature, target-specific to macOS. Latest versions and licences checked 2026-10-22. Rust 1.85 minimum for both. [keyring-core](https://crates.io/crates/keyring-core), [Apple store](https://crates.io/crates/apple-native-keyring-store), [Apple keychain API](https://docs.rs/apple-native-keyring-store/1.0.2/apple_native_keyring_store/keychain/). |
| sha2 0.11.1 | MIT OR Apache-2.0 | PKCE S256 challenge for Hull's OpenAI Sign in with ChatGPT flow. Version and licence checked 2026-10-22. [Crate](https://crates.io/crates/sha2), [release metadata](https://docs.rs/crate/sha2/0.11.1). |
| jsonwebtoken 11.1.0 | MIT | Hull validates the SIWC ID-token signature, issuer, audience, expiry, key ID, and algorithm using its `rust_crypto` feature. Version and licence checked 2026-10-22. [Crate](https://crates.io/crates/jsonwebtoken/11.1.0). |
| Locked `jsonwebtoken` Rust crypto tree | Mixed permissive licences | `Cargo.lock` pins `ed25519-dalek` 2.2.0 (BSD-3-Clause), `p256` 0.13.2, `p384` 0.13.1, `rsa` 0.9.10, `sha2` 0.10.9, `hmac` 0.12.1, `signature` 2.2.0, and `zeroize` 1.9.1 (each MIT OR Apache-2.0 except where stated). Supporting packages include `curve25519-dalek` 4.1.3 and `subtle` 2.6.1 (BSD-3-Clause), `der` 0.7.10, `ecdsa` 0.16.9, `elliptic-curve` 0.13.8, and `pkcs8` 0.10.2 (Apache-2.0 OR MIT). Versions and SPDX licence identifiers were checked against locked crate package metadata on 2026-10-22. The complete resolved graph is reproducible with `cargo tree --locked -p hull-providers -e normal`; `Cargo.lock` is authoritative. |

Policy: dependencies are fine, but no code may be copied in from other repos. If any is found, remove it or keep its notices and list it here (source path, SHA, Hull path).

| Source (SHA) | Hull path | Use |
|---|---|---|
| No provider authentication implementation is ported from Jcode. | N/A | Hull implements provider credentials and request behavior in its own code. Protocol research may consult open-source implementations, but Hull does not read another tool's credential files or environment, call its binaries, or use another tool's branding, user agent, system prompt, or identity. Anthropic's public Claude subscription OAuth protocol is implemented under the owner decision recorded in `DECISIONS.md`; OAuth tokens remain in Hull's dedicated Keychain service. |

## Usage-cost catalog (2026-10-22)

The OpenAI `gpt-6.1-sol` entry in catalog revision `hull-api-standard-global-2026-10-22-v2` uses the official [API pricing table](https://developers.openai.com/api/docs/pricing), checked 2026-10-22: standard global short-context rates per million tokens are $2.00 input, $0.10 cached input, $2.50 for 30-minute cache writes, $5.00 for 12-hour cache writes, and $10.00 output. OpenAI's [model page](https://developers.openai.com/api/docs/models/gpt-6.1-sol), also checked 2026-10-22, states that prompts above 272,000 input tokens use a separately priced long-context tier, with doubled input/cache rates and 1.5x output rates. The catalog returns no cost above that threshold rather than guessing the tier. For Sign in with ChatGPT sessions, the value is an API-equivalent estimate, not a measure of subscription charges. Anthropic rates are sourced from the model and prompt-caching references listed in `crates/providers/src/pricing.rs`.

## OpenAI Sign in with ChatGPT (2026-10-22)

Hull's OpenAI plan sign-in follows the first-party [Registration and sign-in guide](https://developers.openai.com/siwc/token-sharing-open-source/sign-in), checked 2026-10-22. It specifies `dynamic_agent_client` only for initial registration, persisting and reusing the issued `oaiapp` client ID, a stable per-host `ext_agent_host_id`, an HTTP `127.0.0.1` callback at `/auth/callback`, PKCE S256, the `openid profile email offline_access resource.invoke chatgpt.tokens.use.direct` scopes, and resource `https://api.openai.com/v1`. The [Accounts and sessions guide](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions), checked 2026-10-22, informs per-account session persistence and refresh behavior. Hull stores its own issued client ID and validated token set in its dedicated Keychain service. No Codex client ID, backend, identity header, or prompt is reused.

## Anthropic error diagnostics (2026-10-22)

The diagnostic error-type allowlist follows Anthropic's [API errors reference](https://platform.claude.com/docs/en/api/errors), checked 2026-10-22: `invalid_request_error`, `authentication_error`, `billing_error`, `permission_error`, `not_found_error`, `conflict_error`, `request_too_large`, `rate_limit_error`, `api_error`, `timeout_error`, and `overloaded_error`. Hull reports only HTTP status and one of these allowlisted types; unknown values become `unknown`, and response body text is never exposed.
