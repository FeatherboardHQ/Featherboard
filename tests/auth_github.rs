mod common;

use async_trait::async_trait;
use featherboard::app_router;
use featherboard::auth::github::{
    GithubAccessToken, GithubClient, GithubEmail, GithubToken, GithubUser,
};
use featherboard::error::AppError;
use std::sync::Arc;
use tower::ServiceExt;
use tower_sessions_sqlx_store::SqliteStore;

use crate::common::{test_db, test_environment};
use tower_sessions::{Session, SessionManagerLayer};

#[tokio::test]
async fn github_login_requires_configuration_and_oauth_state() {
    let db = test_db().await;
    let store = SqliteStore::new(db.clone());
    store.migrate().await.unwrap();
    let app = app_router(
        db.clone(),
        SessionManagerLayer::new(store.clone()).with_secure(false),
        None,
        test_environment(),
        Arc::new(FakeGithubClient),
    );

    let request = axum::http::Request::builder()
        .uri("/default/auth/github")
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );

    let request = axum::http::Request::builder()
        .uri("/default/auth/github/callback?code=1&state=missing")
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );

    sqlx::query("UPDATE organizations SET github_client_id = 'client-id' WHERE id = 1")
        .execute(&db)
        .await
        .unwrap();
    let request = axum::http::Request::builder()
        .uri("/default/auth/github")
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);

    let request = axum::http::Request::builder()
        .uri("/default/auth/github/callback?code=1&state=missing")
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );

    sqlx::query("UPDATE organizations SET github_client_secret = 'client-secret' WHERE id = 1")
        .execute(&db)
        .await
        .unwrap();
    let request = axum::http::Request::builder()
        .uri("/default/auth/github")
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);
    let location = response
        .headers()
        .get("Location")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(location.starts_with("https://github.com/login/oauth/authorize?"));
    assert!(location.contains("client_id=client-id"));
    assert!(location.contains(
        "redirect_uri=http%3A%2F%2Flocalhost%3A3000%2Fdefault%2Fauth%2Fgithub%2Fcallback"
    ));

    let request = axum::http::Request::builder()
        .uri("/default/auth/github/callback?code=1&state=missing")
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn github_callback_handles_provider_failures_and_email_fallback() {
    let db = test_db().await;
    sqlx::query(
        "UPDATE organizations SET github_client_id = 'client-id', github_client_secret = 'client-secret' WHERE id = 1",
    )
    .execute(&db)
    .await
    .unwrap();
    let store = SqliteStore::new(db.clone());
    store.migrate().await.unwrap();

    let run_callback = |client: ConfigurableGithubClient, email: Option<String>| {
        let db = db.clone();
        let store = store.clone();
        async move {
            let app = app_router(
                db.clone(),
                SessionManagerLayer::new(store.clone()).with_secure(false),
                None,
                test_environment(),
                Arc::new(client),
            );
            let state = "oauth-state";
            let session = Session::new(None, Arc::new(store), None);
            session.insert("github_oauth_state", state).await.unwrap();
            session.save().await.unwrap();
            let request = axum::http::Request::builder()
                .uri(format!(
                    "/default/auth/github/callback?code=1&state={state}"
                ))
                .header("Cookie", format!("id={}", session.id().unwrap()))
                .body(axum::body::Body::empty())
                .unwrap();
            let response = app.oneshot(request).await.unwrap();
            if let Some(email) = email {
                let stored: String = sqlx::query_scalar(
                    "SELECT email FROM users WHERE provider = 'github' ORDER BY id DESC LIMIT 1",
                )
                .fetch_one(&db)
                .await
                .unwrap();
                assert_eq!(stored, email);
            }
            response
        }
    };

    let response = run_callback(
        ConfigurableGithubClient {
            access_token_ok: false,
            user_ok: true,
            primary_email: true,
        },
        None,
    )
    .await;
    assert_eq!(response.status(), axum::http::StatusCode::UNAUTHORIZED);

    let response = run_callback(
        ConfigurableGithubClient {
            access_token_ok: true,
            user_ok: false,
            primary_email: true,
        },
        None,
    )
    .await;
    assert_eq!(response.status(), axum::http::StatusCode::UNAUTHORIZED);

    let response = run_callback(
        ConfigurableGithubClient {
            access_token_ok: true,
            user_ok: true,
            primary_email: true,
        },
        Some("fallback@example.com".to_string()),
    )
    .await;
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);

    let response = run_callback(
        ConfigurableGithubClient {
            access_token_ok: true,
            user_ok: true,
            primary_email: false,
        },
        None,
    )
    .await;
    assert_eq!(response.status(), axum::http::StatusCode::UNAUTHORIZED);

    let session = Session::new(None, Arc::new(store.clone()), None);
    session
        .insert("github_oauth_state", "expected-state")
        .await
        .unwrap();
    session.save().await.unwrap();
    let request = axum::http::Request::builder()
        .uri("/default/auth/github/callback?code=1&state=wrong-state")
        .header("Cookie", format!("id={}", session.id().unwrap()))
        .body(axum::body::Body::empty())
        .unwrap();
    let app = app_router(
        db,
        SessionManagerLayer::new(store).with_secure(false),
        None,
        test_environment(),
        Arc::new(FakeGithubClient),
    );
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn github_accounts_are_org_scoped() {
    let db = test_db().await;

    sqlx::query(
        "UPDATE organizations SET github_client_id = ?, github_client_secret = ? WHERE slug = ?",
    )
    .bind("github-client-key")
    .bind("github-client-secret")
    .bind("default")
    .execute(&db)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO organizations (id, name, slug, github_client_id, github_client_secret) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(2)
    .bind("Second Org")
    .bind("second")
    .bind("github-client-key")
    .bind("github-client-secret")
    .execute(&db)
    .await
    .unwrap();

    let store = SqliteStore::new(db.clone());
    store.migrate().await.unwrap();

    let session_layer = SessionManagerLayer::new(store.clone()).with_secure(false);
    let app = app_router(
        db.clone(),
        session_layer,
        None,
        test_environment(),
        Arc::new(FakeGithubClient),
    );

    let response = authenticate(&app, &store, "default").await;
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);

    let response = authenticate(&app, &store, "second").await;
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);

    let users: Vec<(i64, i64)> =
        sqlx::query_as("SELECT org_id, id FROM users WHERE provider = 'github' ORDER BY org_id")
            .fetch_all(&db)
            .await
            .unwrap();

    assert_eq!(users.len(), 2);
    assert_eq!(users[0].0, 1);
    assert_eq!(users[1].0, 2);
    assert_ne!(users[0].1, users[1].1);
}

#[tokio::test]
async fn github_account_is_reused_within_one_org() {
    let db = test_db().await;

    sqlx::query(
        "UPDATE organizations SET github_client_id = ?, github_client_secret = ? WHERE slug = ?",
    )
    .bind("github-client-key")
    .bind("github-client-secret")
    .bind("default")
    .execute(&db)
    .await
    .unwrap();

    let store = SqliteStore::new(db.clone());
    store.migrate().await.unwrap();

    let session_layer = SessionManagerLayer::new(store.clone()).with_secure(false);
    let app = app_router(
        db.clone(),
        session_layer,
        None,
        test_environment(),
        Arc::new(FakeGithubClient),
    );

    let response = authenticate(&app, &store, "default").await;
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);

    let response = authenticate(&app, &store, "default").await;
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);

    let users: Vec<(i64, i64)> =
        sqlx::query_as("SELECT org_id, id FROM users WHERE provider = 'github' ORDER BY id")
            .fetch_all(&db)
            .await
            .unwrap();

    assert_eq!(users.len(), 1);
    assert_eq!(users[0].0, 1);
}

async fn authenticate(
    app: &axum::Router,
    store: &SqliteStore,
    org_slug: &str,
) -> axum::response::Response {
    let state = format!("{:x}", rand::random::<u64>());
    let session = Session::new(None, Arc::new(store.clone()), None);
    session.insert("github_oauth_state", &state).await.unwrap();
    session.save().await.unwrap();
    let session_id = session.id().unwrap().to_string();

    let request = axum::http::Request::builder()
        .uri(format!(
            "/{org_slug}/auth/github/callback?code=1&state={state}"
        ))
        .header("Cookie", format!("id={session_id}"))
        .method("GET")
        .body(axum::body::Body::empty())
        .unwrap();

    app.clone().oneshot(request).await.unwrap()
}

struct FakeGithubClient;

#[async_trait]
impl GithubClient for FakeGithubClient {
    async fn access_token(&self, _form: &GithubAccessToken) -> Result<GithubToken, AppError> {
        Ok(GithubToken {
            access_token: "fake-access-token".to_string(),
            token_type: "bearer".to_string(),
            scope: "read:user user:email".to_string(),
        })
    }

    async fn github_user(&self, _access_token: &str) -> Result<GithubUser, AppError> {
        Ok(GithubUser {
            id: 123,
            email: Some("example@email.com".to_string()),
            name: Some("Example Name".to_string()),
            login: "Example".to_string(),
        })
    }

    async fn github_email(&self, _access_token: String) -> Result<Option<GithubEmail>, AppError> {
        Ok(Some(GithubEmail {
            email: "example@email.com".to_string(),
            primary: true,
        }))
    }
}

struct ConfigurableGithubClient {
    access_token_ok: bool,
    user_ok: bool,
    primary_email: bool,
}

#[async_trait]
impl GithubClient for ConfigurableGithubClient {
    async fn access_token(&self, _form: &GithubAccessToken) -> Result<GithubToken, AppError> {
        if !self.access_token_ok {
            return Err(anyhow::anyhow!("access token failed").into());
        }
        Ok(GithubToken {
            access_token: "fake-access-token".to_string(),
            token_type: "bearer".to_string(),
            scope: "read:user user:email".to_string(),
        })
    }

    async fn github_user(&self, _access_token: &str) -> Result<GithubUser, AppError> {
        if !self.user_ok {
            return Err(anyhow::anyhow!("user lookup failed").into());
        }
        Ok(GithubUser {
            id: 456,
            email: None,
            name: None,
            login: "fallback-user".to_string(),
        })
    }

    async fn github_email(&self, _access_token: String) -> Result<Option<GithubEmail>, AppError> {
        Ok(self.primary_email.then(|| GithubEmail {
            email: "fallback@example.com".to_string(),
            primary: true,
        }))
    }
}
