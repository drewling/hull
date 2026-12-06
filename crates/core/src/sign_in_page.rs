//! The page a browser shows after a sign-in redirect lands on Hull's loopback listener.

const PATH: &str = "M304.057 244.638L160.39 206.142C147.793 202.767 139.033 191.351 139.033 178.309V8.64455C139.033 3.8703 135.163 0 130.389 0H8.64455C3.8703 0 0 3.8703 0 8.64455V600.076C0 604.85 3.87029 608.72 8.64454 608.72H130.389C135.163 608.72 139.033 604.85 139.033 600.076V333.245C139.033 331.814 140.193 330.654 141.624 330.654C142.653 330.654 143.579 331.266 144.023 332.194C150.32 345.368 162.138 355.591 176.942 359.558L304.057 391.457L431.058 359.588C445.875 355.618 457.701 345.381 463.993 332.191C464.435 331.264 465.359 330.654 466.385 330.654C467.811 330.654 468.967 331.81 468.967 333.236V600.076C468.967 604.85 472.837 608.72 477.611 608.72H599.355C604.13 608.72 608 604.85 608 600.076V8.64455C608 3.8703 604.13 0 599.355 0H477.611C472.837 0 468.967 3.87029 468.967 8.64455V178.34C468.967 191.382 460.207 202.798 447.61 206.173L304.057 244.638Z";

const STYLE: &str = "\
:root{color-scheme:light dark;--bg:#fff;--fg:#1a1a1a;--muted:#6b6b6b}\
@media(prefers-color-scheme:dark){:root{--bg:#111;--fg:#f2f2f2;--muted:#9a9a9a}}\
*{box-sizing:border-box}\
body{margin:0;min-height:100vh;display:grid;place-items:center;background:var(--bg);color:var(--fg);\
font:16px/1.5 -apple-system,BlinkMacSystemFont,'SF Pro Text',system-ui,sans-serif}\
main{text-align:center;padding:24px}\
.mark{position:relative;width:132px;height:132px;margin:0 auto 32px;display:grid;place-items:center}\
.mark::before,.mark::after{content:'';position:absolute;inset:-10px;border-radius:50%;\
background:conic-gradient(from 0deg,#d98a4b,#e060a0,#7b6cf0,#4f8cf0,#d98a4b);\
filter:blur(22px);opacity:.55;animation:spin 8s linear infinite}\
.mark::after{inset:0;filter:blur(6px);opacity:.9;\
-webkit-mask:radial-gradient(circle,transparent 58%,#000 60%);mask:radial-gradient(circle,transparent 58%,#000 60%)}\
.mark svg{position:relative;width:52px;height:auto;fill:var(--fg)}\
h1{margin:0 0 6px;font-size:24px;font-weight:650;letter-spacing:-.01em}\
p{margin:0;color:var(--muted)}\
@keyframes spin{to{transform:rotate(360deg)}}\
@media(prefers-reduced-motion:reduce){.mark::before,.mark::after{animation:none}}";

/// Returns a complete HTTP/1.1 response for a sign-in redirect: a friendly page on success and
/// a plain refusal otherwise. The page runs no script and loads nothing from the network.
pub fn sign_in_response(accepted: bool) -> String {
    let (status, content_type, body) = if accepted {
        (
            "200 OK",
            "text/html; charset=utf-8",
            format!(
                "<!doctype html><html lang=en><meta charset=utf-8><title>Signed in to Hull</title>\
<meta name=viewport content=\"width=device-width,initial-scale=1\"><style>{STYLE}</style>\
<main><div class=mark><svg viewBox=\"0 0 608 609\" aria-hidden=true><path d=\"{PATH}\"/></svg></div>\
<h1>You're signed in</h1><p>Return to Hull. You can close this tab.</p></main></html>"
            ),
        )
    } else {
        (
            "400 Bad Request",
            "text/plain; charset=utf-8",
            "Sign-in request rejected.".to_owned(),
        )
    };
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\n\
content-security-policy: default-src 'none'; style-src 'unsafe-inline'\r\n\
cache-control: no-store\r\nreferrer-policy: no-referrer\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[cfg(test)]
mod tests {
    use super::sign_in_response;

    #[test]
    fn accepted_is_a_scriptless_page_and_rejected_is_plain() {
        let ok = sign_in_response(true);
        assert!(
            ok.starts_with("HTTP/1.1 200 OK") && ok.contains("<svg") && !ok.contains("<script")
        );
        let (head, body) = ok.split_once("\r\n\r\n").unwrap();
        assert!(head.contains(&format!("content-length: {}", body.len())));
        assert!(sign_in_response(false).starts_with("HTTP/1.1 400 Bad Request"));
    }
}
