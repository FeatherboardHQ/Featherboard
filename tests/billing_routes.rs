mod common;

use axum::body::Body;
use axum::http::Request;
use featherboard::auth::github::GithubClientImpl;
use featherboard::{app_router, session_store};
use std::sync::Arc;
use tower::ServiceExt;
use tower_sessions::Session;
use tower_sessions_sqlx_store::SqliteStore;

use crate::common::{test_db, test_environment, test_stripe_environment};

async fn admin_cookie(db: &sqlx::SqlitePool) -> String {
    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name, is_admin)
         VALUES (1, 1, 'github', 'admin', 'admin@example.com', 'Admin', 1)",
    )
    .execute(db)
    .await
    .unwrap();

    session_store(db).await;
    let store = Arc::new(SqliteStore::new(db.clone()));
    let session = Session::new(None, store, None);
    session.insert("user_id", 1_i64).await.unwrap();
    session.save().await.unwrap();
    session.id().unwrap().to_string()
}

fn request(uri: &str, cookie: &str, body: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header("Cookie", format!("id={cookie}"))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn checkout_and_portal_validate_configuration_before_calling_stripe() {
    let db = test_db().await;
    let cookie = admin_cookie(&db).await;
    let app = app_router(
        db.clone(),
        session_store(&db).await,
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = app
        .clone()
        .oneshot(request(
            "/default/subscriptions/checkout",
            &cookie,
            "idempotency_key=anything",
        ))
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    );

    let response = app
        .oneshot(request("/default/subscriptions/portal", &cookie, ""))
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    );
}

#[tokio::test]
async fn checkout_rejects_unknown_idempotency_keys_without_network_call() {
    let db = test_db().await;
    let cookie = admin_cookie(&db).await;
    let session_layer = session_store(&db).await;
    let app = app_router(
        db.clone(),
        session_layer,
        None,
        test_stripe_environment("whsec_test"),
        GithubClientImpl::arc(),
    );

    let response = app
        .oneshot(request(
            "/default/subscriptions/checkout",
            &cookie,
            "idempotency_key=not-a-uuid",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn portal_requires_public_url_and_existing_customer() {
    let db = test_db().await;
    let cookie = admin_cookie(&db).await;
    let mut environment = test_stripe_environment("whsec_test");
    environment.public_url = None;
    let session_layer = session_store(&db).await;
    let app = app_router(
        db.clone(),
        session_layer,
        None,
        environment,
        GithubClientImpl::arc(),
    );

    let response = app
        .clone()
        .oneshot(request("/default/subscriptions/portal", &cookie, ""))
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    );

    let mut environment = test_stripe_environment("whsec_test");
    environment.public_url = Some("http://localhost:3000".to_string());
    let app = app_router(
        db.clone(),
        session_store(&db).await,
        None,
        environment,
        GithubClientImpl::arc(),
    );
    let response = app
        .oneshot(request("/default/subscriptions/portal", &cookie, ""))
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);

    sqlx::query(
        "INSERT INTO subscriptions
         (org_id, stripe_customer_id, stripe_subscription_id, status)
         VALUES (1, 'cus_test', 'sub_test', 'active')",
    )
    .execute(&db)
    .await
    .unwrap();

    let mut environment = test_stripe_environment("whsec_test");
    environment.public_url = Some("http://localhost:3000".to_string());
    let app = app_router(
        db.clone(),
        session_store(&db).await,
        None,
        environment,
        GithubClientImpl::arc(),
    );
    let response = app
        .oneshot(request("/default/subscriptions/portal", &cookie, ""))
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    );
}

#[tokio::test]
async fn checkout_requires_public_url_after_validating_the_attempt() {
    let db = test_db().await;
    let cookie = admin_cookie(&db).await;
    let idempotency_key = "550e8400-e29b-41d4-a716-446655440000";
    sqlx::query("INSERT INTO checkouts_attempts (org_id, idempotency_key) VALUES (1, ?)")
        .bind(idempotency_key)
        .execute(&db)
        .await
        .unwrap();

    let mut environment = test_stripe_environment("whsec_test");
    environment.public_url = None;
    let app = app_router(
        db.clone(),
        session_store(&db).await,
        None,
        environment,
        GithubClientImpl::arc(),
    );

    let response = app
        .oneshot(request(
            "/default/subscriptions/checkout",
            &cookie,
            &format!("idempotency_key={idempotency_key}"),
        ))
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    );
}
