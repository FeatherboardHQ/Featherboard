mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use featherboard::auth::github::GithubClientImpl;
use featherboard::{app_router, session_store};
use http_body_util::BodyExt;
use std::sync::Arc;
use tower::ServiceExt;
use tower_sessions::Session;
use tower_sessions_sqlx_store::SqliteStore;

use crate::common::{test_db, test_environment};

async fn session_cookie(db: &sqlx::SqlitePool, user_id: i64) -> String {
    session_store(db).await;
    let store = Arc::new(SqliteStore::new(db.clone()));
    let session = Session::new(None, store, None);
    session.insert("user_id", user_id).await.unwrap();
    session.save().await.unwrap();
    session.id().unwrap().to_string()
}

fn request(uri: &str, body: &str, cookie: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method("POST")
        .header("Cookie", format!("id={cookie}"))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn user_settings_render_and_clear_notification_preferences() {
    let db = test_db().await;
    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name, is_admin,
         notify_comments, notify_status_changes, notify_shipped)
         VALUES (1, 1, 'github', '1', 'user@example.com', 'User', 0, 1, 1, 1)",
    )
    .execute(&db)
    .await
    .unwrap();

    let cookie = session_cookie(&db, 1).await;
    let app = app_router(
        db.clone(),
        session_store(&db).await,
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/default/settings/user")
                .header("Cookie", format!("id={cookie}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8(body.to_vec()).unwrap();
    assert!(body.contains("User settings"));
    assert!(body.contains("name=\"notify_comments\" checked"));
    assert!(body.contains("name=\"notify_status_changes\" checked"));
    assert!(body.contains("name=\"notify_shipped\" checked"));

    let response = app
        .oneshot(request("/default/settings/user/notifications", "", &cookie))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let preferences: (bool, bool, bool) = sqlx::query_as(
        "SELECT notify_comments, notify_status_changes, notify_shipped FROM users WHERE id = 1",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(preferences, (false, false, false));
}

#[tokio::test]
async fn user_settings_require_authentication() {
    let db = test_db().await;
    let app = app_router(
        db.clone(),
        session_store(&db).await,
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/default/settings/user")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/default/settings/user/notifications")
                .method("POST")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn admin_can_update_branding_and_github_settings() {
    let db = test_db().await;
    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name, is_admin)
         VALUES (1, 1, 'github', '1', 'admin@example.com', 'Admin', 1)",
    )
    .execute(&db)
    .await
    .unwrap();

    let cookie = session_cookie(&db, 1).await;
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
            "/default/settings/site/branding",
            "accent_color=%23ff00aa&logo_url=https%3A%2F%2Fexample.com%2Flogo.svg",
            &cookie,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let branding: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT accent_color, logo_url FROM organizations WHERE id = 1")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(branding.0.as_deref(), Some("#ff00aa"));
    assert_eq!(branding.1.as_deref(), Some("https://example.com/logo.svg"));

    let response = app
        .clone()
        .oneshot(request(
            "/default/settings/site/github",
            "github_client_id=client-id&github_client_secret=client-secret",
            &cookie,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let credentials: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT github_client_id, github_client_secret FROM organizations WHERE id = 1",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(credentials.0.as_deref(), Some("client-id"));
    assert_eq!(credentials.1.as_deref(), Some("client-secret"));

    let response = app
        .clone()
        .oneshot(request(
            "/default/settings/site/github",
            "github_client_id=updated-id&github_client_secret=%2A%2A%2A%2A%2A%2A%2A%2A",
            &cookie,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let credentials: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT github_client_id, github_client_secret FROM organizations WHERE id = 1",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(credentials.0.as_deref(), Some("updated-id"));
    assert_eq!(credentials.1.as_deref(), Some("client-secret"));

    let response = app
        .oneshot(
            Request::builder()
                .uri("/default/settings/site")
                .header("Cookie", format!("id={cookie}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8(body.to_vec()).unwrap();
    assert!(body.contains("updated-id"));
    assert!(body.contains("********"));
    assert!(body.contains("/default/auth/github/callback"));

    let mut environment = test_environment();
    environment.public_url = None;
    let app = app_router(
        db.clone(),
        session_store(&db).await,
        None,
        environment,
        GithubClientImpl::arc(),
    );
    let response = app
        .oneshot(
            Request::builder()
                .uri("/default/settings/site")
                .header("Cookie", format!("id={cookie}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8(body.to_vec()).unwrap();
    assert!(!body.contains("/default/auth/github/callback"));
}

#[tokio::test]
async fn non_admin_cannot_update_site_settings() {
    let db = test_db().await;
    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name, is_admin)
         VALUES (1, 1, 'email', '1', 'user@example.com', 'User', 0)",
    )
    .execute(&db)
    .await
    .unwrap();

    let cookie = session_cookie(&db, 1).await;
    let app = app_router(
        db.clone(),
        session_store(&db).await,
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    for (uri, body) in [
        (
            "/default/settings/site/branding",
            "accent_color=%23ff00aa&logo_url=https%3A%2F%2Fexample.com%2Flogo.svg",
        ),
        (
            "/default/settings/site/github",
            "github_client_id=client-id&github_client_secret=client-secret",
        ),
    ] {
        let response = app
            .clone()
            .oneshot(request(uri, body, &cookie))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
}
