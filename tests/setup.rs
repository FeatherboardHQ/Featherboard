mod common;

use crate::common::{test_db, test_environment};
use featherboard::auth::github::GithubClientImpl;
use featherboard::email::Mailer;
use featherboard::error::AppError;
use featherboard::{app_router, session_store};
use lettre::Message;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;

struct TestMailer;

impl Mailer for TestMailer {
    fn sender(&self) -> &str {
        "test@example.com"
    }

    fn send(&self, _message: &Message) -> Result<(), AppError> {
        Ok(())
    }
}

async fn setup_app(db: &sqlx::SqlitePool) -> axum::Router {
    setup_app_with_org_creation(db, false).await
}

async fn setup_app_with_org_creation(
    db: &sqlx::SqlitePool,
    allow_org_creation: bool,
) -> axum::Router {
    let mut environment = test_environment();
    environment.allow_org_creation = allow_org_creation;

    app_router(
        db.clone(),
        session_store(db).await,
        Some(Arc::new(TestMailer)),
        environment,
        GithubClientImpl::arc(),
    )
}

async fn insert_pending_organization(
    db: &sqlx::SqlitePool,
    name: &str,
    slug: &str,
    email: &str,
    expires_at: Option<&str>,
) -> String {
    let token = Uuid::new_v4().to_string();
    let token_hash = hex::encode(Sha256::digest(token.as_bytes()));

    let sql = match expires_at {
        Some(_) => {
            "INSERT INTO pending_organizations (name, slug, email, token_hash, expires_at) VALUES (?, ?, ?, ?, ?)"
        }
        None => {
            "INSERT INTO pending_organizations (name, slug, email, token_hash) VALUES (?, ?, ?, ?)"
        }
    };

    let mut query = sqlx::query(sql)
        .bind(name)
        .bind(slug)
        .bind(email)
        .bind(token_hash);

    if let Some(expires_at) = expires_at {
        query = query.bind(expires_at);
    }

    query.execute(db).await.unwrap();
    token
}

#[tokio::test]
async fn valid_setup_link_creates_admin_and_logs_them_in() {
    let db = test_db().await;
    let token = insert_pending_organization(&db, "Acme", "acme", "Admin@Example.com", None).await;
    let app = setup_app(&db).await;

    let request = axum::http::Request::builder()
        .uri(format!("/setup/confirm/{token}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();

    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);
    assert_eq!(response.headers().get("Location").unwrap(), "/acme");
    let cookie = response
        .headers()
        .get("Set-Cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let settings_request = axum::http::Request::builder()
        .uri("/acme/settings/site")
        .header("Cookie", cookie)
        .body(axum::body::Body::empty())
        .unwrap();
    let settings_response = app.oneshot(settings_request).await.unwrap();
    assert_eq!(settings_response.status(), axum::http::StatusCode::OK);

    let organization: (String, String) =
        sqlx::query_as("SELECT name, slug FROM organizations WHERE slug = 'acme'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(organization, ("Acme".to_string(), "acme".to_string()));

    let user: (String, String, String, String) = sqlx::query_as(
        "SELECT email, name, provider, provider_user_id FROM users WHERE org_id = (SELECT id FROM organizations WHERE slug = 'acme')",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(
        user,
        (
            "admin@example.com".to_string(),
            "admin@example.com".to_string(),
            "email".to_string(),
            "admin@example.com".to_string(),
        )
    );

    let pending_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pending_organizations WHERE slug = 'acme'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(pending_count, 0);

    let organization_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM organizations")
        .fetch_one(&db)
        .await
        .unwrap();

    assert_eq!(organization_count, 1);

    let default_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM organizations WHERE slug = 'default'")
            .fetch_one(&db)
            .await
            .unwrap();

    assert_eq!(default_count, 0);
}

#[tokio::test]
async fn expired_setup_link_does_not_create_anything() {
    let db = test_db().await;
    let token = insert_pending_organization(
        &db,
        "Expired",
        "expired",
        "expired@example.com",
        Some("2000-01-01T00:00:00.000Z"),
    )
    .await;
    let app = setup_app(&db).await;

    let request = axum::http::Request::builder()
        .uri(format!("/setup/confirm/{token}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();

    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);
    assert_eq!(response.headers().get("Location").unwrap(), "/");

    let organization_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM organizations WHERE slug = 'expired'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(organization_count, 0);
}

#[tokio::test]
async fn invalid_setup_link_does_not_create_anything() {
    let db = test_db().await;
    let app = setup_app(&db).await;

    let request = axum::http::Request::builder()
        .uri("/setup/confirm/not-a-real-token")
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();

    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);
    assert_eq!(response.headers().get("Location").unwrap(), "/");

    let pending_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pending_organizations")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(pending_count, 0);
}

#[tokio::test]
async fn setup_confirmation_rolls_back_when_organization_creation_fails() {
    let db = test_db().await;

    sqlx::query("INSERT INTO organizations (name, slug) VALUES ('Taken', 'taken')")
        .execute(&db)
        .await
        .expect("failed to execute database");

    let token =
        insert_pending_organization(&db, "Duplicate", "taken", "duplicate@example.com", None).await;
    let app = setup_app(&db).await;

    let request = axum::http::Request::builder()
        .uri(format!("/setup/confirm/{token}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();

    assert_eq!(
        response.status(),
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    );

    let pending_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pending_organizations WHERE email = 'duplicate@example.com'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(pending_count, 1);

    let user_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE email = 'duplicate@example.com'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(user_count, 0);
}

#[tokio::test]
async fn setup_page_returns_not_found_when_admin_exists() {
    let db = test_db().await;

    let sql = r#"
        INSERT INTO users (org_id, provider, provider_user_id, email, name, is_admin)
        VALUES (1, 'email', 'test@example.com', 'test@example.com', 'Admin', 1);
    "#;
    sqlx::query(sql).execute(&db).await.unwrap();

    let app = setup_app(&db).await;

    let request = axum::http::Request::builder()
        .uri("/setup")
        .body(axum::body::Body::empty())
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();

    assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);

    for (method, uri, body) in [
        (axum::http::Method::POST, "/setup", "name=Acme&slug=acme"),
        (axum::http::Method::GET, "/setup/admin", ""),
        (
            axum::http::Method::POST,
            "/setup/admin",
            "email=admin%40example.com",
        ),
        (axum::http::Method::GET, "/setup/confirm/token", ""),
    ] {
        let request = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(axum::body::Body::from(body))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(
            response.status(),
            axum::http::StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
}

#[tokio::test]
async fn allowing_org_creation_creates_a_second_organization() {
    let db = test_db().await;

    sqlx::query(
        "INSERT INTO users (org_id, provider, provider_user_id, email, name, is_admin) \
         VALUES (1, 'email', 'admin@example.com', 'admin@example.com', 'Admin', 1)",
    )
    .execute(&db)
    .await
    .unwrap();

    let token =
        insert_pending_organization(&db, "Acme", "acme", "new-admin@example.com", None).await;
    let app = setup_app_with_org_creation(&db, true).await;

    let request = axum::http::Request::builder()
        .uri(format!("/setup/confirm/{token}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();

    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);
    assert_eq!(response.headers().get("Location").unwrap(), "/acme");

    let organizations: Vec<(String, String)> =
        sqlx::query_as("SELECT name, slug FROM organizations ORDER BY id")
            .fetch_all(&db)
            .await
            .unwrap();
    assert_eq!(
        organizations,
        vec![
            ("Default".to_string(), "default".to_string()),
            ("Acme".to_string(), "acme".to_string()),
        ]
    );
}
