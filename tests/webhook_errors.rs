mod common;

use crate::common::{test_db, test_environment, test_stripe_environment};
use featherboard::auth::github::GithubClientImpl;
use featherboard::{app_router, session_store};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH};
use tower::ServiceExt;

type HmacSha256 = Hmac<Sha256>;

fn signed_header(body: &[u8], secret: &str) -> String {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mut payload = timestamp.to_string().into_bytes();
    payload.push(b'.');
    payload.extend_from_slice(body);
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(&payload);
    format!(
        "t={timestamp},v1={}",
        hex::encode(mac.finalize().into_bytes())
    )
}

async fn webhook_app(db: &sqlx::SqlitePool) -> axum::Router {
    app_router(
        db.clone(),
        session_store(db).await,
        None,
        test_stripe_environment("whsec_test"),
        GithubClientImpl::arc(),
    )
}

async fn post_webhook(
    app: &axum::Router,
    body: &[u8],
    signature: Option<&str>,
) -> axum::response::Response {
    let mut request = axum::http::Request::builder()
        .method("POST")
        .uri("/webhooks/stripe")
        .header("Content-Type", "application/json");
    if let Some(signature) = signature {
        request = request.header("Stripe-Signature", signature);
    }
    app.clone()
        .oneshot(request.body(axum::body::Body::from(body.to_vec())).unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn webhook_entrypoint_rejects_missing_configuration_signatures_and_json() {
    let db = test_db().await;
    let app = webhook_app(&db).await;
    let body = br#"{"type":"test"}"#;

    let response = post_webhook(&app, body, None).await;
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);

    let response = post_webhook(&app, body, Some("t=1,v1=wrong")).await;
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);

    let signature = signed_header(b"not-json", "whsec_test");
    let response = post_webhook(&app, b"not-json", Some(&signature)).await;
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);

    let no_stripe_app = app_router(
        db.clone(),
        session_store(&db).await,
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );
    let signature = signed_header(body, "whsec_test");
    let response = post_webhook(&no_stripe_app, body, Some(&signature)).await;
    assert_eq!(
        response.status(),
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    );
}

#[tokio::test]
async fn subscription_and_session_webhooks_validate_payload_metadata_and_orgs() {
    let db = test_db().await;
    let app = webhook_app(&db).await;

    let cases = [
        (
            br#"{"type":"customer.subscription.created"}"#.as_slice(),
            axum::http::StatusCode::BAD_REQUEST,
        ),
        (
            br#"{"type":"customer.subscription.created","created":1,"data":{"object":{"id":"sub","customer":"cus","status":"invalid","metadata":{}}}}"#.as_slice(),
            axum::http::StatusCode::BAD_REQUEST,
        ),
        (
            br#"{"type":"customer.subscription.created","created":1,"data":{"object":{"id":"sub","customer":"cus","status":"active","metadata":{}}}}"#.as_slice(),
            axum::http::StatusCode::BAD_REQUEST,
        ),
        (
            br#"{"type":"customer.subscription.created","created":1,"data":{"object":{"id":"sub","customer":"cus","status":"active","metadata":{"featherboard_org_id":"not-an-id"}}}}"#.as_slice(),
            axum::http::StatusCode::BAD_REQUEST,
        ),
        (
            br#"{"type":"customer.subscription.created","created":1,"data":{"object":{"id":"sub","customer":"cus","status":"active","metadata":{"featherboard_org_id":"999","idempotency_key":"key"}}}}"#.as_slice(),
            axum::http::StatusCode::NOT_FOUND,
        ),
        (
            br#"{"type":"checkout.session.expired","data":{"object":{"metadata":{}}}}"#.as_slice(),
            axum::http::StatusCode::BAD_REQUEST,
        ),
        (
            br#"{"type":"checkout.session.expired"}"#.as_slice(),
            axum::http::StatusCode::BAD_REQUEST,
        ),
    ];

    for (body, expected) in cases {
        let signature = signed_header(body, "whsec_test");
        let response = post_webhook(&app, body, Some(&signature)).await;
        assert_eq!(
            response.status(),
            expected,
            "body: {}",
            String::from_utf8_lossy(body)
        );
    }
}

#[tokio::test]
async fn invoice_webhooks_reject_malformed_and_unknown_subscriptions() {
    let db = test_db().await;
    let app = webhook_app(&db).await;

    for body in [
        br#"{"type":"invoice.paid"}"#.as_slice(),
        br#"{"type":"invoice.payment_failed","data":{"object":{}}}"#.as_slice(),
    ] {
        let signature = signed_header(body, "whsec_test");
        let response = post_webhook(&app, body, Some(&signature)).await;
        assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
    }

    for event_type in ["invoice.paid", "invoice.payment_failed"] {
        let body = format!(
            r#"{{"type":"{event_type}","data":{{"object":{{"subscription":"missing"}}}}}}"#
        )
        .into_bytes();
        let signature = signed_header(&body, "whsec_test");
        let response = post_webhook(&app, &body, Some(&signature)).await;
        assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);
    }
}
