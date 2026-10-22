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

Ported files are listed below as they land (source path, SHA, Hull path).

| Source (SHA) | Hull path | Use |
|---|---|---|
| No provider authentication implementation is ported from Jcode. | N/A | Provider credentials and request identity are Hull-owned. PR2 provides API-key fallback storage in Hull's Keychain. Future OpenAI and Anthropic sign-in are separate Hull implementations per the current owner decision. No other tool's credential files, environment, client identity, headers, prompts, or user agent are used. |

## OpenAI Sign in with ChatGPT (2026-10-22)

Hull's OpenAI plan sign-in follows the first-party [Registration and sign-in guide](https://developers.openai.com/siwc/token-sharing-open-source/sign-in), checked 2026-10-22. It specifies `dynamic_agent_client` only for initial registration, persisting and reusing the issued `oaiapp` client ID, a stable per-host `ext_agent_host_id`, an HTTP `127.0.0.1` callback at `/auth/callback`, PKCE S256, the `openid profile email offline_access resource.invoke chatgpt.tokens.use.direct` scopes, and resource `https://api.openai.com/v1`. The [Accounts and sessions guide](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions), checked 2026-10-22, informs per-account session persistence and refresh behavior. Hull stores its own issued client ID and validated token set in its dedicated Keychain service. No Codex client ID, backend, identity header, or prompt is reused.

## Anthropic subscription sign-in source check (2026-10-22)

The owner directed a future Hull-owned Claude subscription OAuth/PKCE flow. Anthropic's [Claude plan guidance](https://support.claude.com/en/articles/15036540-use-the-claude-agent-sdk-with-your-claude-plan), updated 2026-10-07 and checked 2026-10-22, says third-party app usage can draw from a Claude subscription plan. A first-party implementation is publicly available in Anthropic's [`anthropic-cli` repository](https://github.com/anthropics/anthropic-cli/tree/c7b182d2034beb1892dc1a1b51ff12035e31c7ea), release 2.1.0, commit `c7b182d2034beb1892dc1a1b51ff12035e31c7ea` (published 2026-10-21, checked 2026-10-22). Its [`cmd_auth.go`](https://github.com/anthropics/anthropic-cli/blob/c7b182d2034beb1892dc1a1b51ff12035e31c7ea/pkg/cmd/cmd_auth.go#L31-L45) publishes the `ant` CLI production OAuth client ID `41077d10-94b8-4194-be48-d251e9eb21b4`, authorization base `https://platform.claude.com`, API base `https://api.anthropic.com`, and default scopes `user:profile user:inference user:developer`. The same source constructs the authorization-code URL at `https://platform.claude.com/oauth/authorize` with PKCE S256 ([authorize request construction](https://github.com/anthropics/anthropic-cli/blob/c7b182d2034beb1892dc1a1b51ff12035e31c7ea/pkg/cmd/cmd_auth.go#L263-L288)) and sends code and refresh-token grants to `{API base}/v1/oauth/token`, which defaults to `https://api.anthropic.com/v1/oauth/token` ([refresh grant](https://github.com/anthropics/anthropic-cli/blob/c7b182d2034beb1892dc1a1b51ff12035e31c7ea/pkg/cmd/cmd_auth.go#L1186-L1202), [authorization-code exchange](https://github.com/anthropics/anthropic-cli/blob/c7b182d2034beb1892dc1a1b51ff12035e31c7ea/pkg/cmd/cmd_auth.go#L1299-L1342)). This corrects the earlier statement that no public client ID or endpoint could be found. These values are published for Anthropic's own `ant` CLI; the source does not state a separate third-party reuse grant. They are recorded here as first-party flow evidence for the owner-directed PR4 research, not as a Hull-specific registration or as authorization beyond the owner's explicit direction.

Anthropic's [official CLI authentication docs](https://platform.claude.com/docs/en/cli-sdks-libraries/cli/authentication) and [CLI scripting docs](https://platform.claude.com/docs/en/cli-sdks-libraries/cli/scripting) separately describe `ant auth login` and using its Console/API access token with `https://api.anthropic.com/v1/messages`. The [API authentication reference](https://platform.claude.com/docs/en/manage-claude/authentication) also documents API keys, Workload Identity Federation, and App Attest; its `/v1/oauth/token` documentation includes the WIF flow. No other tool's local credential files, tokens, client identity, headers, prompts, or user agent were accessed or copied.
