# Windows release lane

The Windows release lane is opt-in while clean-install qualification and publisher key custody are open. `HULL_WINDOWS_RELEASE_ENABLED` is an unset repository variable by default. With it unset, the existing Mac release workflow remains unchanged. Do not set it to `true` until the Windows release candidate has passed a clean Windows installation, provider-backed file edit, signed managed update, and same-project/chat reopen.

PR runs test Windows and smoke-test an unsigned preview. No PR artifact is uploaded or eligible for publication.

When enabled on a `chore(release): vMAJOR.MINOR.PATCH-beta.N` main commit, `checks.yml` builds the Windows app, CLI, and updater with the static Visual C++ runtime and `HULL_VERSION` set to that tag. The app compiles in the 64-hex-character `HULL_WINDOWS_UPDATE_PUBLIC_KEY` repository variable. The Windows job checks the fixed archive layout, executable hashes and imports, then uploads a `release-windows` candidate from the same successful main CI run as the Mac `release-app` artifact.

The main-only `release` environment job verifies the checked-out tag resolves to that main commit and downloads both artifacts by the same successful `ci.yml` push run ID. If the flag was unset at build time there is no Windows artifact: do not enable it retroactively.

The release workflow requires the matching Ed25519 private key from the `release` environment, signs `windows-release.json`, verifies its signature, and publishes the Windows ZIP, manifest, signature, and a combined `SHA256SUMS.txt` alongside the notarized Mac ZIP. Once enabled, a failure building, preparing or signing Windows assets also blocks Mac publication. With the flag unset, the Windows release steps are skipped.

The private key is a PEM PKCS#8 Ed25519 key, base64 encoded as the `release` environment secret `HULL_WINDOWS_UPDATE_PRIVATE_KEY_PEM_B64`. The matching raw 32-byte public key is lowercase hexadecimal in the repository variable `HULL_WINDOWS_UPDATE_PUBLIC_KEY`. Generate and back up the key on a trusted owner-controlled machine. Keep the private PEM and its base64 value out of the repository, issue comments, logs, and chat. The release signer checks that the secret matches the compiled public key before writing release assets. Publisher key rotation needs a transition design because installed builds pin the old key.

Only the update manifest is signed. The Windows executables are not Authenticode signed. This avoids a certificate purchase and must be stated in the Windows download notes. The GitHub release page and `SHA256SUMS.txt` are the manual download verification path. The current PR preview remains unsigned and is not a public update channel.

The website and README should link to the Windows asset only after a signed public release has passed the clean-install acceptance path. Issue #6733 remains open until that release and its website handoff are verified.
