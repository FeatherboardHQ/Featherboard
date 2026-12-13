mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use featherboard::auth::github::GithubClientImpl;
use featherboard::email::Mailer;
use featherboard::error::AppError;
use featherboard::{app_router, session_store};
use lettre::Message;
use std::sync::Arc;
use tower::ServiceExt;
use tower_sessions::Session;
use tower_sessions_sqlx_store::SqliteStore;

use crate::common::{test_db, test_environment};

struct TestMailer;

impl Mailer for TestMailer {
    fn sender(&self) -> &str {
        "test@example.com"
    }

    fn send(&self, _message: &Message) -> Result<(), AppError> {
        Ok(())
    }
}

async fn session_cookie(db: &sqlx::SqlitePool, user_id: i64) -> String {
    session_store(db).await;
    let store = Arc::new(SqliteStore::new(db.clone()));
    let session = Session::new(None, store, None);
    session.insert("user_id", user_id).await.unwrap();
    session.save().await.unwrap();
    session.id().unwrap().to_string()
}

fn request(uri: &str, method: &str, cookie: &str, body: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .uri(uri)
        .method(method)
        .header("Cookie", format!("id={cookie}"));

    if body.is_some() {
        builder = builder.header("Content-Type", "application/x-www-form-urlencoded");
    }

    builder
        .body(Body::from(body.unwrap_or_default().to_string()))
        .unwrap()
}

#[tokio::test]
async fn admin_can_validate_create_list_view_and_delete_changelog() {
    let db = test_db().await;
    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name, is_admin)
         VALUES (1, 1, 'github', '1', 'admin@example.com', 'Admin', 1)",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO changelogs (id, org_id, title, description)
         VALUES (1, 1, 'Existing release', 'An existing release description')",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO ideas (id, org_id, title, description, changelog_id)
         VALUES (20, 1, 'Shipped idea', 'An idea description', NULL)",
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
            "/default/changelogs",
            "POST",
            &cookie,
            Some("title=x&description=short"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let response = app
        .clone()
        .oneshot(request(
            "/default/changelogs",
            "POST",
            &cookie,
            Some("title=Release&description=A+published+release+description"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let changelog_id: i64 =
        sqlx::query_scalar("SELECT id FROM changelogs WHERE org_id = 1 AND title = 'Release'")
            .fetch_one(&db)
            .await
            .unwrap();

    sqlx::query("UPDATE ideas SET changelog_id = ? WHERE id = 20")
        .bind(changelog_id)
        .execute(&db)
        .await
        .unwrap();

    let response = app
        .clone()
        .oneshot(request("/default/changelogs", "GET", &cookie, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request(
            &format!("/default/changelogs/{changelog_id}"),
            "GET",
            &cookie,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .oneshot(request(
            &format!("/default/changelogs/{changelog_id}"),
            "DELETE",
            &cookie,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let remaining_idea: (i64, Option<i64>) =
        sqlx::query_as("SELECT id, changelog_id FROM ideas WHERE id = 20")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(remaining_idea, (20, None));
}

#[tokio::test]
async fn non_admin_cannot_open_changelog_creation_form() {
    let db = test_db().await;
    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name, is_admin)
         VALUES (1, 1, 'github', '1', 'user@example.com', 'User', 0)",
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
        .oneshot(request("/default/changelogs/new", "GET", &cookie, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn admin_changelog_routes_render_forms_and_send_creation_notifications() {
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
        Some(Arc::new(TestMailer)),
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = app
        .clone()
        .oneshot(request("/default/changelogs/new", "GET", &cookie, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request(
            "/default/changelogs",
            "POST",
            &cookie,
            Some("title=Release&description=A+published+release+description"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let location = response
        .headers()
        .get("Location")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(location.starts_with("/default/changelogs/"));

    let response = app
        .clone()
        .oneshot(request("/default/changelogs", "GET", "", None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .oneshot(request("/default/changelogs/99999", "GET", "", None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
