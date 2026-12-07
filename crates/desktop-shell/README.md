# Hull desktop shell

Presentation primitives shared by the normal Hull app and its native desktop preview.
Owns Hull's non-seat asset source, window geometry, and typography/spacing constants.
Asset bytes remain in `crates/app/assets`; this repository-local crate is not published.
It has no Hull Runtime, services, credential, filesystem-state or agent dependency.
