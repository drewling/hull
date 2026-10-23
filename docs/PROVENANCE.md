# Provenance

Every source Hull ports or studies, with its licence. Update when code is ported.

| Source | Licence | Use |
|---|---|---|
| jcode (`1jehuang/jcode`, fork) | MIT | Study only for design ideas. Hull implements its own provider and credential behavior. Never read another tool's auth files or reuse its identity, headers, prompts, or user agent. |
| OpenRig | Apache-2.0 | May port with attribution. |
| GPUI | Apache-2.0 | May depend on. |
| Zed app code, Zeron | GPL/AGPL | Study only. Never copy. |
| Omnigel bundle (Crews, Instant-SME) | No licence granted | Concepts only. No code ported. |
| Lucide icons (`lucide-icons/lucide`, tag `1.61.0`) | ISC | Planned for slice 04 (workbench brief 3.4). Vendor the listed SVGs into `crates/app/assets/icons/` with `LICENSE.lucide`. Hull changes only `stroke-width`. |
| keyring-core 1.0.1 + apple-native-keyring-store 1.0.2 | MIT OR Apache-2.0 | Hull-owned provider API-key storage. `keyring-core` Entry API plus the Apple `keychain` feature, target-specific to macOS. Latest versions and licences checked 2026-10-22. Rust 1.85 minimum for both. [keyring-core](https://crates.io/crates/keyring-core), [Apple store](https://crates.io/crates/apple-native-keyring-store), [Apple keychain API](https://docs.rs/apple-native-keyring-store/1.0.2/apple_native_keyring_store/keychain/). |
| sha2 0.11.1 | MIT OR Apache-2.0 | PKCE S256 challenge for Hull's OpenAI Sign in with ChatGPT flow. Version and licence checked 2026-10-22. [Crate](https://crates.io/crates/sha2), [release metadata](https://docs.rs/crate/sha2/0.11.1). |
| jsonwebtoken 11.1.0 | MIT | Hull validates the SIWC ID-token signature, issuer, audience, expiry, key ID, and algorithm using its `rust_crypto` feature. Version and licence checked 2026-10-22. [Crate](https://crates.io/crates/jsonwebtoken/11.1.0). |
| Locked `jsonwebtoken` Rust crypto tree | Mixed permissive licences | `Cargo.lock` pins `ed25519-dalek` 2.2.0 (BSD-3-Clause), `p256` 0.13.2, `p384` 0.13.1, `rsa` 0.9.10, `sha2` 0.10.9, `hmac` 0.12.1, `signature` 2.2.0, and `zeroize` 1.9.1 (each MIT OR Apache-2.0 except where stated). Supporting packages include `curve25519-dalek` 4.1.3 and `subtle` 2.6.1 (BSD-3-Clause), `der` 0.7.10, `ecdsa` 0.16.9, `elliptic-curve` 0.13.8, and `pkcs8` 0.10.2 (Apache-2.0 OR MIT). Versions and SPDX licence identifiers were checked against locked crate package metadata on 2026-10-22. The complete resolved graph is reproducible with `cargo tree --locked -p hull-providers -e normal`; `Cargo.lock` is authoritative. |

Ported files are listed below as they land (source path, SHA, Hull path).

| Source (SHA) | Hull path | Use |
|---|---|---|
| No provider authentication implementation is ported from Jcode. | N/A | Provider credentials and request identity are Hull-owned. PR2 provides API-key fallback storage in Hull's Keychain. Future OpenAI and Anthropic sign-in are separate Hull implementations per the current owner decision. No other tool's credential files, environment, client identity, headers, prompts, or user agent are used. |

## OpenAI Sign in with ChatGPT (2026-10-22)

Hull's OpenAI plan sign-in follows the first-party [Registration and sign-in guide](https://developers.openai.com/siwc/token-sharing-open-source/sign-in), checked 2026-10-22. It specifies `dynamic_agent_client` only for initial registration, persisting and reusing the issued `oaiapp` client ID, a stable per-host `ext_agent_host_id`, an HTTP `127.0.0.1` callback at `/auth/callback`, PKCE S256, the `openid profile email offline_access resource.invoke chatgpt.tokens.use.direct` scopes, and resource `https://api.openai.com/v1`. The [Accounts and sessions guide](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions), checked 2026-10-22, informs per-account session persistence and refresh behavior. Hull stores its own issued client ID and validated token set in its dedicated Keychain service. No Codex client ID, backend, identity header, or prompt is reused.

## Anthropic subscription sign-in source check (2026-10-22)

Anthropic's [Claude plan guidance](https://support.claude.com/en/articles/15036540-use-the-claude-agent-sdk-with-your-claude-plan), updated 2026-10-07 and checked 2026-10-22, confirms that Claude Agent SDK, `claude -p`, and third-party app usage may draw from subscription limits. It does not document an OAuth authorization URL, client registration, scopes, token exchange, or request headers for third-party subscription clients.

Anthropic's [official ant CLI authentication docs](https://platform.claude.com/docs/en/cli-sdks-libraries/cli/authentication), checked 2026-10-22, explicitly describe interactive OAuth against Claude Console. The pinned first-party [`anthropic-cli` source, `cmd_auth.go`](https://github.com/anthropics/anthropic-cli/blob/c7b182d2034beb1892dc1a1b51ff12035e31c7ea/pkg/cmd/cmd_auth.go), release 2.1.0 (published 2026-10-21), uses client ID `41077d10-94b8-4194-be48-d251e9eb21b4`, `https://platform.claude.com/oauth/authorize`, `https://api.anthropic.com/v1/oauth/token`, PKCE S256, and scopes `user:profile user:inference user:developer`. Its source comments say `anthropic-beta: oauth-2025-04-20` is required on authorization-code grants, refresh grants, and authenticated API requests. This is evidence for Anthropic's own `ant` Console/API flow, not a documented third-party Claude-plan OAuth contract or permission to reuse that client identity.

On 2026-10-22, the Hull live consent run using the platform authorization URL displayed Anthropic CLI / Individual Org and organization billing, not the requested Claude subscription consent. The requested `https://claude.ai/oauth/authorize` endpoint and its client identity, scopes, exchange endpoint, required headers, and API request contract were not corroborated in the official Anthropic docs or the published `anthropic-cli` source checked above. The official sources establish subscription usage is possible for third-party apps, but do not establish this OAuth protocol. Therefore this change does not switch Hull to an unverified endpoint or present the Console flow as subscription sign-in. Obtain an Anthropic-published third-party OAuth contract before attempting another subscription consent. No other tool's local credential files, tokens, client identity, headers, prompts, or user agent were accessed or copied.