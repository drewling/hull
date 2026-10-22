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

Ported files are listed below as they land (source path, SHA, Hull path).

| Source (SHA) | Hull path | Use |
|---|---|---|
| No provider authentication implementation is ported from Jcode. | N/A | Provider credentials and request identity are Hull-owned. PR2 provides API-key fallback storage in Hull's Keychain. Future OpenAI and Anthropic sign-in are separate Hull implementations per the current owner decision. No other tool's credential files, environment, client identity, headers, prompts, or user agent are used. |

## Anthropic subscription sign-in source check (2026-10-22)

The owner directed a future Hull-owned Claude subscription OAuth/PKCE flow. Anthropic's [official Claude account guidance](https://support.claude.com/en/articles/13189465-log-in-to-your-claude-account) says the preferred authentication for third-party tools, including open-source projects, is API-key authentication and describes subscription use as supporting ordinary use of native Anthropic apps, including Claude Code. Anthropic's [official CLI authentication documentation](https://platform.claude.com/docs/en/cli-sdks-libraries/cli/authentication) separately documents `ant auth login`, a browser OAuth flow against the Claude Console that stores credentials locally; its [CLI scripting documentation](https://platform.claude.com/docs/en/cli-sdks-libraries/cli/scripting) documents using that Console/API access token with `https://api.anthropic.com/v1/messages`. The [official API authentication reference](https://platform.claude.com/docs/en/manage-claude/authentication) lists API keys, Workload Identity Federation, and App Attest. Its `POST /v1/oauth/token` endpoint is documented for Workload Identity Federation, not as a Claude subscription sign-in endpoint. These public primary sources do **not** publish a reusable third-party Claude subscription OAuth client ID, authorization URL, or token URL. Therefore this provenance record does not invent or borrow those values. Exact subscription OAuth values are not recorded because an official primary source for them was not found on 2026-10-22. This note records the published source boundary and does not change the owner's planned PR4 direction.
