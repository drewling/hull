# Provenance

Every source Hull ports or studies, with its licence. Update when code is ported.

| Source | Licence | Use |
|---|---|---|
| jcode (`1jehuang/jcode`, fork) | MIT | May port with attribution. Pin a committed SHA, never the dirty tree. |
| OpenRig | Apache-2.0 | May port with attribution. |
| GPUI | Apache-2.0 | May depend on. |
| Zed app code, Zeron | GPL/AGPL | Study only. Never copy. |
| Omnigel bundle (Crews, Instant-SME) | No licence granted | Concepts only. No code ported. |
| Lucide icons (`lucide-icons/lucide`, tag `1.61.0`) | ISC | Planned for slice 04 (workbench brief 3.4). Vendor the listed SVGs into `crates/app/assets/icons/` with `LICENSE.lucide`. Hull changes only `stroke-width`. |

Ported files are listed below as they land (source path, SHA, Hull path).

| Jcode source (SHA) | Hull path | Use |
|---|---|---|
| `jcode-provider-anthropic-runtime/src/lib.rs` (`bbdca493d97f6473b71a248764d13bc9c9b803fb`); `OAUTH.md` (same SHA) | `crates/providers/src/adapters/anthropic.rs`, `crates/providers/src/adapters/credentials.rs` | Adapted the documented Jcode Anthropic OAuth request contract and read-only local credential-file selection; no Jcode implementation code copied. |
