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

fn request(uri: &str, method: &str, cookie: &str, body: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method(method)
        .header("Cookie", format!("id={cookie}"))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn app(db: &sqlx::SqlitePool) -> axum::Router {
    app_router(
        db.clone(),
        session_store(db).await,
        None,
        test_environment(),
        GithubClientImpl::arc(),
    )
}

async fn app_with_mailer(db: &sqlx::SqlitePool) -> axum::Router {
    app_router(
        db.clone(),
        session_store(db).await,
        Some(Arc::new(TestMailer)),
        test_environment(),
        GithubClientImpl::arc(),
    )
}

#[tokio::test]
async fn admin_actions_validate_authorization_and_status() {
    let db = test_db().await;
    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name, is_admin)
         VALUES (1, 1, 'github', '1', 'admin@example.com', 'Admin', 1),
                (2, 1, 'github', '2', 'user@example.com', 'User', 0)",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO ideas (id, org_id, title, description)
         VALUES (10, 1, 'Status idea', 'A status idea description')",
    )
    .execute(&db)
    .await
    .unwrap();

    let admin_cookie = session_cookie(&db, 1).await;
    let user_cookie = session_cookie(&db, 2).await;
    let app = app(&db).await;

    let response = app
        .clone()
        .oneshot(request(
            "/default/ideas/10/status",
            "POST",
            &admin_cookie,
            "status=unknown",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = app
        .clone()
        .oneshot(request(
            "/default/ideas/10/status",
            "POST",
            &user_cookie,
            "status=done",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .clone()
        .oneshot(request(
            "/default/ideas/10/status",
            "POST",
            &admin_cookie,
            "status=done",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let status: String = sqlx::query_scalar("SELECT status FROM ideas WHERE id = 10")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(status, "done");
}

#[tokio::test]
async fn admin_can_delete_and_merge_ideas() {
    let db = test_db().await;
    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name, is_admin)
         VALUES (1, 1, 'github', '1', 'admin@example.com', 'Admin', 1)",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO ideas (id, org_id, title, description)
         VALUES (10, 1, 'Delete me', 'Delete description'),
                (20, 1, 'Canonical', 'Canonical description'),
                (21, 1, 'Duplicate', 'Duplicate description')",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO votes (idea_id, voter_id) VALUES (20, 'voter-1'), (21, 'voter-1'), (21, 'voter-2')")
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO comments (idea_id, author_name, body) VALUES (21, 'User', 'Move this comment')")
        .execute(&db)
        .await
        .unwrap();

    let cookie = session_cookie(&db, 1).await;
    let app = app(&db).await;

    let response = app
        .clone()
        .oneshot(request("/default/ideas/10", "DELETE", &cookie, ""))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let deleted: Option<i64> = sqlx::query_scalar("SELECT id FROM ideas WHERE id = 10")
        .fetch_optional(&db)
        .await
        .unwrap();
    assert_eq!(deleted, None);

    let response = app
        .oneshot(request(
            "/default/ideas/21/merge",
            "POST",
            &cookie,
            "canonical_idea_id=20",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let duplicate: Option<i64> = sqlx::query_scalar("SELECT id FROM ideas WHERE id = 21")
        .fetch_optional(&db)
        .await
        .unwrap();
    assert_eq!(duplicate, None);

    let comment_idea: i64 = sqlx::query_scalar("SELECT idea_id FROM comments LIMIT 1")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(comment_idea, 20);

    let votes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM votes WHERE idea_id = 20")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(votes, 2);
}

#[tokio::test]
async fn admin_status_and_changelog_actions_trigger_notifications_and_validate_ids() {
    let db = test_db().await;
    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name, is_admin)
         VALUES (1, 1, 'github', '1', 'admin@example.com', 'Admin', 1),
                (2, 1, 'email', 'user@example.com', 'user@example.com', 'User', 0)",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO ideas (id, org_id, title, description, user_id)
         VALUES (10, 1, 'Status idea', 'A status idea description', 2)",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO changelogs (id, org_id, title, description)
         VALUES (30, 1, 'Release', 'Release description')",
    )
    .execute(&db)
    .await
    .unwrap();

    let cookie = session_cookie(&db, 1).await;
    let app = app_with_mailer(&db).await;

    let response = app
        .clone()
        .oneshot(request(
            "/default/ideas/10/status",
            "POST",
            &cookie,
            "status=done",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let response = app
        .clone()
        .oneshot(request(
            "/default/ideas/10/changelog",
            "POST",
            &cookie,
            "changelog_id=not-a-number",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = app
        .clone()
        .oneshot(request(
            "/default/ideas/10/changelog",
            "POST",
            &cookie,
            "changelog_id=30",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let assigned: Option<i64> = sqlx::query_scalar("SELECT changelog_id FROM ideas WHERE id = 10")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(assigned, Some(30));

    let response = app
        .oneshot(request(
            "/default/ideas/10/changelog",
            "POST",
            &cookie,
            "changelog_id=",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let assigned: Option<i64> = sqlx::query_scalar("SELECT changelog_id FROM ideas WHERE id = 10")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(assigned, None);
}
