mod common;

use featherboard::app_router;
use featherboard::auth::github::GithubClientImpl;
use featherboard::email::Mailer;
use featherboard::error::AppError;
use http_body_util::BodyExt;
use lettre::Message;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tower::ServiceExt;
use tower_sessions_sqlx_store::SqliteStore;
use uuid::Uuid;

use crate::common::{test_db, test_environment};
use tower_sessions::SessionManagerLayer;

struct TestMailer;

impl Mailer for TestMailer {
    fn sender(&self) -> &str {
        "test@example.com"
    }

    fn send(&self, _message: &Message) -> Result<(), AppError> {
        Ok(())
    }
}

#[tokio::test]
async fn login_routes_render_send_magic_link_and_logout() {
    let db = test_db().await;
    let store = SqliteStore::new(db.clone());
    store.migrate().await.unwrap();
    let app = app_router(
        db.clone(),
        SessionManagerLayer::new(store.clone()).with_secure(false),
        Some(Arc::new(TestMailer)),
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/default/login")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);

    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/default/login")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(axum::body::Body::from("email=not-an-email"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);

    sqlx::query(
        "UPDATE organizations SET github_client_id = ?, github_client_secret = ? WHERE id = 1",
    )
    .bind("client-id")
    .bind("client-secret")
    .execute(&db)
    .await
    .unwrap();
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/default/login")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = String::from_utf8(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(body.contains("Continue with GitHub"));

    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/default/login")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(axum::body::Body::from("email=User%40Example.com"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers().get("Location").unwrap(),
        "/default/login/check-email"
    );

    let magic_email: String = sqlx::query_scalar("SELECT email FROM magic_links LIMIT 1")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(magic_email, "user@example.com");

    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/default/login/check-email")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);

    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name) VALUES (1, 1, 'email', 'user@example.com', 'user@example.com', 'User')",
    )
    .execute(&db)
    .await
    .unwrap();
    let session = tower_sessions::Session::new(None, Arc::new(store.clone()), None);
    session.insert("user_id", 1_i64).await.unwrap();
    session.save().await.unwrap();
    let response = app
        .oneshot(
            axum::http::Request::builder()
                .uri("/default/logout")
                .header("Cookie", format!("id={}", session.id().unwrap()))
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);
    assert_eq!(response.headers().get("Location").unwrap(), "/default");
}

#[tokio::test]
async fn login_submission_requires_smtp() {
    let db = test_db().await;
    let store = SqliteStore::new(db.clone());
    store.migrate().await.unwrap();
    let app = app_router(
        db,
        SessionManagerLayer::new(store).with_secure(false),
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = app
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/default/login")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(axum::body::Body::from("email=user%40example.com"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn login_submission_requires_public_url_for_email_links() {
    let db = test_db().await;
    let store = SqliteStore::new(db.clone());
    store.migrate().await.unwrap();
    let mut environment = test_environment();
    environment.public_url = None;
    let app = app_router(
        db,
        SessionManagerLayer::new(store).with_secure(false),
        Some(Arc::new(TestMailer)),
        environment,
        GithubClientImpl::arc(),
    );

    let response = app
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/default/login")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(axum::body::Body::from("email=user%40example.com"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    );
}

#[tokio::test]
async fn email_accounts_are_org_scoped() {
    let db = test_db().await;

    sqlx::query("INSERT INTO organizations (id, name, slug) VALUES (?, ?, ?)")
        .bind(2)
        .bind("Second Org")
        .bind("second")
        .execute(&db)
        .await
        .unwrap();

    let store = SqliteStore::new(db.clone());
    store.migrate().await.unwrap();

    let app = app_router(
        db.clone(),
        SessionManagerLayer::new(store).with_secure(false),
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = confirm_email(&app, &db, 1, "default", "user@example.com").await;
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);

    let response = confirm_email(&app, &db, 2, "second", "user@example.com").await;
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);

    let users: Vec<(i64, i64)> =
        sqlx::query_as("SELECT org_id, id FROM users WHERE provider = 'email' ORDER BY org_id")
            .fetch_all(&db)
            .await
            .unwrap();

    assert_eq!(users.len(), 2);
    assert_eq!(users[0].0, 1);
    assert_eq!(users[1].0, 2);
    assert_ne!(users[0].1, users[1].1);
}

#[tokio::test]
async fn email_account_is_reused_within_one_org() {
    let db = test_db().await;
    let store = SqliteStore::new(db.clone());
    store.migrate().await.unwrap();

    let app = app_router(
        db.clone(),
        SessionManagerLayer::new(store).with_secure(false),
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = confirm_email(&app, &db, 1, "default", "user@example.com").await;
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);

    let response = confirm_email(&app, &db, 1, "default", "user@example.com").await;
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);

    let users: Vec<(i64, i64)> =
        sqlx::query_as("SELECT org_id, id FROM users WHERE provider = 'email' ORDER BY id")
            .fetch_all(&db)
            .await
            .unwrap();

    assert_eq!(users.len(), 1);
    assert_eq!(users[0].0, 1);
}

#[tokio::test]
async fn email_login_normalizes_email_identity() {
    let db = test_db().await;
    let store = SqliteStore::new(db.clone());
    store.migrate().await.unwrap();

    let app = app_router(
        db.clone(),
        SessionManagerLayer::new(store).with_secure(false),
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = confirm_email(&app, &db, 1, "default", "User@example.com").await;
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);

    let response = confirm_email(&app, &db, 1, "default", "user@example.com").await;
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);

    let users: Vec<(i64, String)> =
        sqlx::query_as("SELECT org_id, email FROM users WHERE provider = 'email' ORDER BY id")
            .fetch_all(&db)
            .await
            .unwrap();

    assert_eq!(users, vec![(1, "user@example.com".to_string())]);
}

async fn confirm_email(
    app: &axum::Router,
    db: &sqlx::SqlitePool,
    org_id: i64,
    org_slug: &str,
    email: &str,
) -> axum::response::Response {
    let token = Uuid::new_v4().to_string();
    let token_hash = hex::encode(Sha256::digest(token.as_bytes()));

    sqlx::query("INSERT INTO magic_links (org_id, email, token_hash) VALUES (?, ?, ?)")
        .bind(org_id)
        .bind(email)
        .bind(token_hash)
        .execute(db)
        .await
        .unwrap();

    let request = axum::http::Request::builder()
        .uri(format!("/{org_slug}/login/check-email/{token}"))
        .method("GET")
        .body(axum::body::Body::empty())
        .unwrap();

    app.clone().oneshot(request).await.unwrap()
}

#[tokio::test]
async fn reject_expired_magic_link() {
    let db = test_db().await;

    let store = SqliteStore::new(db.clone());
    store.migrate().await.unwrap();

    let app = app_router(
        db.clone(),
        SessionManagerLayer::new(store).with_secure(false),
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let token = Uuid::new_v4().to_string();
    let token_hash = hex::encode(Sha256::digest(token.as_bytes()));

    sqlx::query("INSERT INTO magic_links (org_id, email, token_hash, expires_at) VALUES (?, ?, ?, strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-1 second'))")
        .bind(1)
        .bind("user@example.com")
        .bind(token_hash)
        .execute(&db)
        .await
        .unwrap();

    let request = axum::http::Request::builder()
        .uri(format!("/default/login/check-email/{}", token))
        .method("GET")
        .body(axum::body::Body::empty())
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);

    let users: Vec<(i64, i64)> =
        sqlx::query_as("SELECT org_id, id FROM users WHERE provider = 'email' ORDER BY org_id")
            .fetch_all(&db)
            .await
            .unwrap();

    assert_eq!(users.len(), 0);
}

#[tokio::test]
async fn reject_reused_magic_link() {
    let db = test_db().await;
    let store = SqliteStore::new(db.clone());
    store.migrate().await.unwrap();

    let app = app_router(
        db.clone(),
        SessionManagerLayer::new(store).with_secure(false),
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let token = Uuid::new_v4().to_string();
    let token_hash = hex::encode(Sha256::digest(token.as_bytes()));

    sqlx::query("INSERT INTO magic_links (org_id, email, token_hash) VALUES (?, ?, ?)")
        .bind(1)
        .bind("email@example.com")
        .bind(token_hash)
        .execute(&db)
        .await
        .unwrap();

    let request = axum::http::Request::builder()
        .uri(format!("/default/login/check-email/{token}"))
        .method("GET")
        .body(axum::body::Body::empty())
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);

    let request = axum::http::Request::builder()
        .uri(format!("/default/login/check-email/{token}"))
        .method("GET")
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);

    let users: Vec<(i64, i64)> =
        sqlx::query_as("SELECT org_id, id FROM users WHERE provider = 'email' ORDER BY id")
            .fetch_all(&db)
            .await
            .unwrap();

    assert_eq!(users.len(), 1);
    assert_eq!(users[0].0, 1);
}

#[tokio::test]
async fn email_code_can_be_pasted_to_confirm_login() {
    let db = test_db().await;
    let store = SqliteStore::new(db.clone());
    store.migrate().await.unwrap();

    let app = app_router(
        db.clone(),
        SessionManagerLayer::new(store).with_secure(false),
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let token = Uuid::new_v4().to_string();
    let token_hash = hex::encode(Sha256::digest(token.as_bytes()));

    sqlx::query("INSERT INTO magic_links (org_id, email, token_hash) VALUES (?, ?, ?)")
        .bind(1)
        .bind("email@example.com")
        .bind(token_hash)
        .execute(&db)
        .await
        .unwrap();

    let request = axum::http::Request::builder()
        .uri("/default/login/check-email")
        .method("POST")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(axum::body::Body::from(format!("token={token}")))
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);

    let user_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM users WHERE org_id = 1 AND email = 'email@example.com'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(user_count, 1);

    let request = axum::http::Request::builder()
        .uri("/default/login/check-email")
        .method("POST")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(axum::body::Body::from(format!("token={token}")))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
}
