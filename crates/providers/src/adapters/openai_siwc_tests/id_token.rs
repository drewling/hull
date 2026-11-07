use super::*;

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "One integration scenario checks valid and invalid signed-token claims against the JWKS fixture."
)]
async fn id_token_validation_checks_claims_key_id_algorithm_and_signature() {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind JWKS fixture");
    let jwks_endpoint = Url::parse(&format!(
        "http://{}/jwks",
        listener.local_addr().expect("JWKS address")
    ))
    .expect("JWKS endpoint");
    let server = tokio::spawn(serve_jwks(listener, 9));
    let sessions = manager_with_jwks(
        memory_store(),
        Url::parse("http://127.0.0.1:1/token").expect("token endpoint"),
        Url::parse("https://auth.openai.com/.well-known/openid-configuration")
            .expect("discovery endpoint"),
        jwks_endpoint,
    );
    let expires_at = unix_now() + 600;
    let token = |nonce, audience, issuer, expires_at, subject, algorithm, kid| {
        signed_id_token(nonce, audience, issuer, expires_at, subject, algorithm, kid)
    };
    let valid = token(
        "nonce-test",
        "oaiapp_hull-test",
        ISSUER,
        expires_at,
        "subject-test",
        jsonwebtoken::Algorithm::RS256,
        "test-kid",
    );
    let mut invalid_signature = valid.clone();
    let signature_start = invalid_signature.rfind('.').expect("signature separator") + 1;
    let replacement = if invalid_signature.as_bytes()[signature_start] == b'A' {
        "B"
    } else {
        "A"
    };
    invalid_signature.replace_range(signature_start..=signature_start, replacement);
    let cases = [
        (
            "nonce",
            token(
                "wrong-nonce",
                "oaiapp_hull-test",
                ISSUER,
                expires_at,
                "subject-test",
                jsonwebtoken::Algorithm::RS256,
                "test-kid",
            ),
            "nonce-test",
        ),
        (
            "audience",
            token(
                "nonce-test",
                "oaiapp_other",
                ISSUER,
                expires_at,
                "subject-test",
                jsonwebtoken::Algorithm::RS256,
                "test-kid",
            ),
            "nonce-test",
        ),
        (
            "issuer",
            token(
                "nonce-test",
                "oaiapp_hull-test",
                "https://issuer.invalid",
                expires_at,
                "subject-test",
                jsonwebtoken::Algorithm::RS256,
                "test-kid",
            ),
            "nonce-test",
        ),
        (
            "expiry",
            token(
                "nonce-test",
                "oaiapp_hull-test",
                ISSUER,
                unix_now().saturating_sub(1),
                "subject-test",
                jsonwebtoken::Algorithm::RS256,
                "test-kid",
            ),
            "nonce-test",
        ),
        (
            "kid",
            token(
                "nonce-test",
                "oaiapp_hull-test",
                ISSUER,
                expires_at,
                "subject-test",
                jsonwebtoken::Algorithm::RS256,
                "unknown-kid",
            ),
            "nonce-test",
        ),
        (
            "algorithm",
            token(
                "nonce-test",
                "oaiapp_hull-test",
                ISSUER,
                expires_at,
                "subject-test",
                jsonwebtoken::Algorithm::HS256,
                "test-kid",
            ),
            "nonce-test",
        ),
        ("signature", invalid_signature, "nonce-test"),
        (
            "subject",
            token(
                "nonce-test",
                "oaiapp_hull-test",
                ISSUER,
                expires_at,
                " ",
                jsonwebtoken::Algorithm::RS256,
                "test-kid",
            ),
            "nonce-test",
        ),
    ];

    let identity = sessions
        .validate_id_token(&valid, "oaiapp_hull-test", "nonce-test")
        .await
        .expect("valid signed ID token");
    assert_eq!(identity.subject, "subject-test");
    for (claim, token, nonce) in cases {
        assert!(
            sessions
                .validate_id_token(&token, "oaiapp_hull-test", nonce)
                .await
                .is_err(),
            "invalid {claim} must be rejected"
        );
    }
    server.await.expect("JWKS fixture task");
}
