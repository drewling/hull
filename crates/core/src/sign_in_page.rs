//! The page a browser shows after a sign-in redirect lands on Hull's loopback listener.

/// The Hull app icon (224 px PNG, base64) so the page needs no network request.
const ICON: &str = include_str!("sign_in_icon.b64");

const STYLE: &str = r#":root{color-scheme:light dark;--bg:#f7f7f5;--fg:#16161a;--muted:#6c6c74;--ok:#2f9e6b;--glow:.5}
@media(prefers-color-scheme:dark){:root{--bg:#0d0d10;--fg:#f4f4f6;--muted:#9a9aa3;--ok:#3dbb82;--glow:.6}}
*{box-sizing:border-box}
body{margin:0;min-height:100vh;display:grid;place-items:center;overflow:hidden;background:var(--bg);color:var(--fg);
font:16px/1.5 -apple-system,BlinkMacSystemFont,'SF Pro Text',system-ui,sans-serif;-webkit-font-smoothing:antialiased}
main{text-align:center;padding:24px}
.icon{position:relative;width:112px;height:112px;margin:0 auto 36px}
.icon img{display:block;width:112px;height:112px;border-radius:25%;position:relative;
box-shadow:0 1px 1px rgba(0,0,0,.18),0 10px 28px -8px rgba(0,0,0,.35);animation:rise .9s cubic-bezier(.2,.8,.2,1) both}
.icon .glow{position:absolute;inset:0;z-index:0;width:112px;height:112px;filter:blur(38px) saturate(1.5);
transform:scale(1.5);opacity:var(--glow);animation:breathe 6s ease-in-out infinite}
.icon .glow+img{z-index:1}
.ok{position:absolute;z-index:2;right:-8px;bottom:-8px;width:36px;height:36px;border-radius:50%;
background:var(--ok);display:grid;place-items:center;box-shadow:0 0 0 4px var(--bg);animation:pop .5s .5s cubic-bezier(.3,1.4,.5,1) both}
.ok svg{width:18px;height:18px;fill:none;stroke:#fff;stroke-width:3;stroke-linecap:round;stroke-linejoin:round}
h1{margin:0 0 8px;font-size:28px;font-weight:620;letter-spacing:-.022em;animation:fade .8s .15s both}
p{margin:0;color:var(--muted);font-size:15px;animation:fade .8s .3s both}
@keyframes rise{from{opacity:0;transform:translateY(14px) scale(.96);filter:blur(10px)}}
@keyframes pop{from{opacity:0;transform:scale(.4)}}
@keyframes fade{from{opacity:0;transform:translateY(6px)}}
@keyframes breathe{50%{opacity:calc(var(--glow)*.65)}}
@media(prefers-reduced-motion:reduce){*{animation:none!important}}"#;

/// Returns a complete HTTP/1.1 response for a sign-in redirect: a friendly page on success and
/// a plain refusal otherwise. The page runs no script and loads nothing from the network.
pub fn sign_in_response(accepted: bool) -> String {
    let (status, content_type, body) = if accepted {
        (
            "200 OK",
            "text/html; charset=utf-8",
            format!(
                r#"<!doctype html><html lang=en><meta charset=utf-8><title>Signed in to Hull</title>
<meta name=viewport content="width=device-width,initial-scale=1"><style>{STYLE}</style>
<main><div class=icon><img class=glow alt="" src="data:image/png;base64,{ICON}"><img alt="Hull" src="data:image/png;base64,{ICON}">
<span class=ok><svg viewBox="0 0 24 24" aria-hidden=true><path d="M5 12.5l4.5 4.5L19 7.5"/></svg></span></div>
<h1>You're signed in</h1><p>Return to Hull. You can close this tab.</p></main></html>"#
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
content-security-policy: default-src 'none'; style-src 'unsafe-inline'; img-src data:\r\n\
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
            ok.starts_with("HTTP/1.1 200 OK") && ok.contains("<img") && !ok.contains("<script")
        );
        let (head, body) = ok.split_once("\r\n\r\n").unwrap();
        assert!(head.contains(&format!("content-length: {}", body.len())));
        assert!(sign_in_response(false).starts_with("HTTP/1.1 400 Bad Request"));
    }
}
