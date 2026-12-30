use super::subscription::upsert_from_stripe;
use crate::AppState;
use crate::email::{
    Mailer, PaymentFailedEmail, PaymentSuccessEmail, notify_payment_failed, notify_payment_success,
};
use crate::error::AppError;
use crate::models::SubscriptionStatus;
use crate::org::CurrentOrg;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

type HmacSha256 = Hmac<Sha256>;
pub fn webhooks_router() -> Router<AppState> {
    Router::new().route("/stripe", post(stripe_webhook))
}

#[derive(serde::Deserialize)]
struct StripeEvent {
    #[serde(rename = "type")]
    event_type: String,
}
#[derive(serde::Deserialize)]
struct StripeSubscriptionEvent {
    created: i64,
    data: StripeEventData,
}

#[derive(serde::Deserialize)]
struct StripeSessionObject {
    #[serde(default)]
    metadata: HashMap<String, String>,
}

#[derive(serde::Deserialize)]
struct StripeSessionData {
    object: StripeSessionObject,
}

#[derive(serde::Deserialize)]
struct StripeSessionEvent {
    data: StripeSessionData,
}

#[derive(serde::Deserialize)]
struct StripeEventData {
    object: StripeSubscriptionObject,
}

#[derive(serde::Deserialize)]
struct StripeSubscriptionObject {
    id: String,
    customer: String,
    status: String,

    #[serde(default)]
    metadata: HashMap<String, String>,
}

async fn stripe_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    let Some(signature) = headers
        .get("stripe-signature")
        .and_then(|value| value.to_str().ok())
    else {
        tracing::warn!("rejected stripe webhook: missing Stripe-Signature header");
        return Ok((StatusCode::BAD_REQUEST, "missing Stripe-Signature header").into_response());
    };

    let Some(stripe) = &state.environment.stripe else {
        tracing::error!("rejected stripe webhook: stripe is not configured on this server");
        return Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    };

    if !verify_stripe_signature(&body, signature, &stripe.webhook_secret) {
        tracing::warn!(
            signature_header = signature,
            body_len = body.len(),
            "rejected stripe webhook: signature verification failed"
        );
        return Ok((StatusCode::BAD_REQUEST, "invalid signature").into_response());
    }

    let Ok(event_type) = serde_json::from_slice::<StripeEvent>(&body).map(|e| e.event_type) else {
        tracing::warn!("rejected stripe webhook: could not parse event type from payload");
        return Ok((StatusCode::BAD_REQUEST, "invalid JSON").into_response());
    };

    match event_type.as_str() {
        "customer.subscription.created"
        | "customer.subscription.updated"
        | "customer.subscription.deleted" => {
            handle_subscription_event(&event_type, &body, &state.db).await
        }
        "checkout.session.expired" => handle_session_event(&body, &state.db).await,
        "invoice.payment_failed" => {
            handle_invoice_payment_failed(&state, &body, &state.db, state.email_client.clone())
                .await
        }
        "invoice.paid" => {
            handle_invoice_paid(&state, &body, &state.db, state.email_client.clone()).await
        }
        _ => Ok(StatusCode::OK.into_response()),
    }
}

async fn handle_invoice_paid(
    state: &AppState,
    body: &Bytes,
    db: &SqlitePool,
    email_client: Option<Arc<dyn Mailer + Send + Sync>>,
) -> Result<Response, AppError> {
    let Ok(event) = serde_json::from_slice::<StripeInvoiceEvent>(body) else {
        tracing::warn!("rejected invoice.paid webhook: could not parse payload");
        return Ok((StatusCode::BAD_REQUEST, "invalid subscription event").into_response());
    };

    let stripe_subscription_id = event.data.object.subscription;
    let Some(org_id) = find_org_id_by_subscription_id(db, &stripe_subscription_id).await? else {
        tracing::warn!(
            subscription_id = %stripe_subscription_id,
            "rejected invoice.paid webhook: no organization found for subscription"
        );
        return Ok((StatusCode::NOT_FOUND, "subscription not found").into_response());
    };

    let Some(current_org) = CurrentOrg::from_id(db, org_id).await? else {
        tracing::warn!(
            org_id,
            "rejected invoice.paid webhook: organization not found"
        );
        return Ok((StatusCode::NOT_FOUND, "organization not found").into_response());
    };

    let Some(email_client) = email_client else {
        tracing::warn!(
            org_id,
            "skipped invoice.paid email: no email client configured"
        );
        return Ok(StatusCode::OK.into_response());
    };

    let Some(public_url) = &state.environment.public_url else {
        tracing::error!(
            org_id,
            "cannot build invoice.paid email: public_url is not configured"
        );
        return Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    };

    let subscription_url = format!("{}{}", public_url, current_org.path("/settings/site"));

    notify_payment_success(
        db,
        &current_org,
        email_client,
        PaymentSuccessEmail { subscription_url },
    )
    .await?;

    Ok(StatusCode::OK.into_response())
}

#[derive(serde::Deserialize)]
struct StripeInvoiceObject {
    subscription: String,
}

#[derive(serde::Deserialize)]
struct StripeInvoiceData {
    object: StripeInvoiceObject,
}

#[derive(serde::Deserialize)]
struct StripeInvoiceEvent {
    data: StripeInvoiceData,
}

async fn handle_invoice_payment_failed(
    state: &AppState,
    body: &Bytes,
    db: &SqlitePool,
    email_client: Option<Arc<dyn Mailer + Send + Sync>>,
) -> Result<Response, AppError> {
    let Ok(event) = serde_json::from_slice::<StripeInvoiceEvent>(body) else {
        tracing::warn!("rejected invoice.payment_failed webhook: could not parse payload");
        return Ok((StatusCode::BAD_REQUEST, "invalid subscription event").into_response());
    };

    let stripe_subscription_id = event.data.object.subscription;

    let Some(org_id) = find_org_id_by_subscription_id(db, &stripe_subscription_id).await? else {
        tracing::warn!(
            subscription_id = %stripe_subscription_id,
            "rejected invoice.payment_failed webhook: no organization found for subscription"
        );
        return Ok((StatusCode::NOT_FOUND, "subscription not found").into_response());
    };

    let Some(current_org) = CurrentOrg::from_id(db, org_id).await? else {
        tracing::warn!(
            org_id,
            "rejected invoice.payment_failed webhook: organization not found"
        );
        return Ok((StatusCode::NOT_FOUND, "organization not found").into_response());
    };

    let Some(email_client) = email_client else {
        tracing::warn!(
            org_id,
            "skipped invoice.payment_failed email: no email client configured"
        );
        return Ok(StatusCode::OK.into_response());
    };

    let Some(public_url) = &state.environment.public_url else {
        tracing::error!(
            org_id,
            "cannot build invoice.payment_failed email: public_url is not configured"
        );
        return Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    };

    let payment_url = format!("{}{}", public_url, current_org.path("/settings/site"));

    notify_payment_failed(
        db,
        &current_org,
        email_client,
        PaymentFailedEmail { payment_url },
    )
    .await?;

    Ok(StatusCode::OK.into_response())
}

async fn find_org_id_by_subscription_id(
    db: &SqlitePool,
    subscription_id: &str,
) -> Result<Option<i64>, AppError> {
    let sql = r#"
        SELECT org_id
        FROM subscriptions
        WHERE stripe_subscription_id = ?
    "#;
    let subscription = sqlx::query_scalar::<_, i64>(sql)
        .bind(subscription_id)
        .fetch_optional(db)
        .await?;

    Ok(subscription)
}

async fn handle_session_event(body: &Bytes, db: &SqlitePool) -> Result<Response, AppError> {
    let Ok(event) = serde_json::from_slice::<StripeSessionEvent>(body) else {
        tracing::warn!("rejected checkout.session.expired webhook: could not parse payload");
        return Ok((StatusCode::BAD_REQUEST, "invalid subscription event").into_response());
    };

    let Some(idempotency_key) = event.data.object.metadata.get("idempotency_key") else {
        tracing::warn!(
            "rejected checkout.session.expired webhook: missing idempotency_key metadata"
        );
        return Ok((StatusCode::BAD_REQUEST, "missing organization metadata").into_response());
    };

    delete_checkout_attempt(db, idempotency_key).await?;

    Ok(StatusCode::OK.into_response())
}

async fn delete_checkout_attempt(
    db: &SqlitePool,
    idempotency_key: &String,
) -> Result<(), AppError> {
    let sql = r#"
        DELETE FROM checkouts_attempts WHERE idempotency_key = ?
    "#;
    sqlx::query(sql).bind(idempotency_key).execute(db).await?;
    Ok(())
}

async fn handle_subscription_event(
    event_type: &str,
    body: &Bytes,
    db: &SqlitePool,
) -> Result<Response, AppError> {
    let Ok(event) = serde_json::from_slice::<StripeSubscriptionEvent>(body) else {
        tracing::warn!(
            event = event_type,
            "rejected stripe webhook: could not parse payload"
        );
        return Ok((StatusCode::BAD_REQUEST, "invalid subscription event").into_response());
    };

    let Some(status) = SubscriptionStatus::parse(&event.data.object.status) else {
        tracing::warn!(
            event = event_type,
            status = %event.data.object.status,
            "rejected stripe webhook: unknown subscription status"
        );
        return Ok((StatusCode::BAD_REQUEST, "unknown subscription status").into_response());
    };

    let Some(org_id) = event.data.object.metadata.get("featherboard_org_id") else {
        tracing::warn!(
            event = event_type,
            subscription_id = %event.data.object.id,
            "rejected stripe webhook: missing featherboard_org_id metadata"
        );
        return Ok((StatusCode::BAD_REQUEST, "missing organization metadata").into_response());
    };

    let Ok(org_id) = org_id.parse::<i64>() else {
        tracing::warn!(
            event = event_type,
            org_id,
            "rejected stripe webhook: invalid organization id format"
        );
        return Ok((StatusCode::BAD_REQUEST, "invalid organization id format").into_response());
    };

    let Some(current_org) = CurrentOrg::from_id(db, org_id).await? else {
        tracing::warn!(
            event = event_type,
            org_id,
            "rejected stripe webhook: organization not found"
        );
        return Ok((StatusCode::NOT_FOUND, "organization not found").into_response());
    };

    let idempotency_key = if matches!(event_type, "customer.subscription.created") {
        let Some(idempotency_key) = event.data.object.metadata.get("idempotency_key") else {
            tracing::warn!(
                event = event_type,
                org_id,
                "rejected stripe webhook: missing idempotency_key metadata"
            );
            return Ok((StatusCode::BAD_REQUEST, "missing organization metadata").into_response());
        };
        Some(idempotency_key)
    } else {
        None
    };

    let result = upsert_from_stripe(
        db,
        current_org.id,
        &event.data.object.customer,
        &event.data.object.id,
        status,
        event.created,
    )
    .await?;

    if let Some(idempotency_key) = idempotency_key {
        delete_checkout_attempt(db, idempotency_key).await?;
    }

    match result {
        None => tracing::debug!(
            org_id,
            subscription_id = %event.data.object.id,
            customer_id = %event.data.object.customer,
            status = %status.as_str(),
            prefix = "ignored event",
            event = %event_type
        ),
        Some(_) => tracing::debug!(
            org_id,
            subscription_id = %event.data.object.id,
            customer_id = %event.data.object.customer,
            status = %status.as_str(),
            prefix = "received event",
            event = %event_type
        ),
    }

    Ok(StatusCode::OK.into_response())
}

const TOLERANCE_SECONDS: i64 = 300;

//noinspection RsUnresolvedPath
fn verify_stripe_signature(body: &[u8], header: &str, secret: &str) -> bool {
    let mut t = None;
    let mut signatures = Vec::new();

    for part in header.split(",") {
        let Some((key, value)) = part.split_once("=") else {
            return false;
        };

        match key {
            "t" => t = Some(value),
            "v1" => signatures.push(value),
            _ => (),
        }
    }

    let Some(timestamp) = t else { return false };
    let Ok(timestamp_seconds) = timestamp.parse::<i64>() else {
        return false;
    };
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return false;
    };
    let now = now.as_secs() as i64;
    if now.abs_diff(timestamp_seconds) > TOLERANCE_SECONDS as u64 {
        return false;
    }

    if signatures.is_empty() {
        return false;
    };

    let mut signed_payload = Vec::new();
    signed_payload.extend_from_slice(timestamp.as_bytes());
    signed_payload.push(b'.');
    signed_payload.extend_from_slice(body);

    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return false;
    };

    mac.update(&signed_payload);

    signatures.iter().any(|signature| {
        let Ok(signature_bytes) = hex::decode(signature) else {
            return false;
        };

        mac.clone().verify_slice(&signature_bytes).is_ok()
    })
}

#[cfg(test)]
mod test {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn test_db() -> SqlitePool {
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();

        sqlx::query(
            r#"
            CREATE TABLE organizations
            (
                id         INTEGER PRIMARY KEY AUTOINCREMENT,
                name       TEXT NOT NULL,
                slug       TEXT NOT NULL UNIQUE,
                github_client_secret       TEXT,
                github_client_id       TEXT,
                accent_color      TEXT,
                logo_url       TEXT,
                created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
            );

            INSERT INTO organizations (id, name, slug, github_client_secret, github_client_id, accent_color, logo_url)
            VALUES (1, 'Test Org', 'test', NULL, NULL, NULL, NULL);

            CREATE TABLE checkouts_attempts (
                org_id INTEGER NOT NULL,
                idempotency_key TEXT NOT NULL UNIQUE
            );
            "#,
        )
            .execute(&db)
            .await
            .unwrap();

        sqlx::query(
            r#"
            CREATE TABLE subscriptions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                org_id INTEGER NOT NULL UNIQUE,
                stripe_customer_id TEXT NOT NULL UNIQUE,
                stripe_subscription_id TEXT NOT NULL UNIQUE,
                status TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT 'now',
                updated_at TEXT NOT NULL DEFAULT 'now',
                stripe_event_created_at INTEGER NOT NULL DEFAULT 0
            )
            "#,
        )
        .execute(&db)
        .await
        .unwrap();

        db
    }

    async fn insert_attempt(db: &SqlitePool, org_id: i64, key: &str) {
        sqlx::query("INSERT INTO checkouts_attempts (org_id, idempotency_key) VALUES (?, ?)")
            .bind(org_id)
            .bind(key)
            .execute(db)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn expired_checkout_session_deletes_its_attempt() {
        let db = test_db().await;
        let key = "attempt-key";
        insert_attempt(&db, 1, key).await;
        let body = Bytes::from(format!(
            r#"{{"data":{{"object":{{"metadata":{{"idempotency_key":"{key}"}}}}}}}}"#
        ));

        let response = handle_session_event(&body, &db).await.unwrap();
        let remaining = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM checkouts_attempts WHERE idempotency_key = ?",
        )
        .bind(key)
        .fetch_one(&db)
        .await
        .unwrap();

        assert_eq!(StatusCode::OK, response.status());
        assert_eq!(0, remaining);
    }

    #[tokio::test]
    async fn created_subscription_upserts_and_deletes_its_attempt() {
        let db = test_db().await;
        let key = "attempt-key";
        insert_attempt(&db, 1, key).await;
        let body = Bytes::from(format!(
            r#"{{"created":1000,"data":{{"object":{{"id":"sub_test","customer":"cus_test","status":"active","metadata":{{"featherboard_org_id":"1","idempotency_key":"{key}"}}}}}}}}"#
        ));

        let response = handle_subscription_event("customer.subscription.created", &body, &db)
            .await
            .unwrap();
        let stored_subscription = sqlx::query_scalar::<_, String>(
            "SELECT stripe_subscription_id FROM subscriptions WHERE org_id = 1",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        let remaining_attempts = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM checkouts_attempts WHERE idempotency_key = ?",
        )
        .bind(key)
        .fetch_one(&db)
        .await
        .unwrap();

        assert_eq!(StatusCode::OK, response.status());
        assert_eq!("sub_test", stored_subscription);
        assert_eq!(0, remaining_attempts);
    }

    //noinspection RsUnresolvedPath
    fn signed_header(body: &[u8], timestamp: i64, secret: &str) -> String {
        let mut signed_payload = timestamp.to_string().into_bytes();
        signed_payload.push(b'.');
        signed_payload.extend_from_slice(body);

        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(&signed_payload);

        format!(
            "t={},v1={}",
            timestamp,
            hex::encode(mac.finalize().into_bytes())
        )
    }

    fn current_timestamp() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    }

    #[test]
    fn accepts_valid_signature() {
        let body = br#"{"type":"test"}"#;
        let secret = "whsec_test";
        let header = signed_header(body, current_timestamp(), secret);

        assert!(verify_stripe_signature(body, &header, secret));
    }

    #[test]
    fn rejects_wrong_secret() {
        let body = br#"{"type":"test"}"#;
        let header = signed_header(body, current_timestamp(), "whsec_real");

        assert!(!verify_stripe_signature(body, &header, "whsec_wrong"));
    }

    #[test]
    fn rejects_malformed_header() {
        let body = br#"{"type":"test"}"#;

        assert!(!verify_stripe_signature(
            body,
            "t=not-a-number",
            "whsec_test"
        ));
        assert!(!verify_stripe_signature(body, "t=123,v1", "whsec_test"));
    }

    #[test]
    fn rejects_expired_timestamp() {
        let body = br#"{"type":"test"}"#;
        let secret = "whsec_test";
        let old_timestamp = current_timestamp() - TOLERANCE_SECONDS - 1;
        let header = signed_header(body, old_timestamp, secret);

        assert!(!verify_stripe_signature(body, &header, secret));
    }
}
