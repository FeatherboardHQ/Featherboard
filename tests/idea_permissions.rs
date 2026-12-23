mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use featherboard::auth::github::GithubClientImpl;
use featherboard::{app_router, session_store};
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

fn request(uri: &str, method: &str, cookie: Option<&str>, body: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().uri(uri).method(method);

    if let Some(cookie) = cookie {
        builder = builder.header("Cookie", format!("id={cookie}"));
    }
    if body.is_some() {
        builder = builder.header("Content-Type", "application/x-www-form-urlencoded");
    }

    builder
        .body(Body::from(body.unwrap_or_default().to_string()))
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

async fn insert_users(db: &sqlx::SqlitePool) {
    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name, is_admin)
         VALUES (1, 1, 'github', '1', 'admin@example.com', 'Admin', 1),
                (2, 1, 'github', '2', 'owner@example.com', 'Owner', 0),
                (3, 1, 'github', '3', 'other@example.com', 'Other', 0)",
    )
    .execute(db)
    .await
    .unwrap();
}

#[tokio::test]
async fn idea_author_can_edit_and_delete_their_own_idea() {
    let db = test_db().await;
    insert_users(&db).await;
    sqlx::query(
        "INSERT INTO ideas (id, org_id, title, description, user_id)
         VALUES (10, 1, 'Original title', 'Original description', 2)",
    )
    .execute(&db)
    .await
    .unwrap();

    let cookie = session_cookie(&db, 2).await;
    let app = app(&db).await;

    let response = app
        .clone()
        .oneshot(request(
            "/default/ideas/10/edit",
            "GET",
            Some(&cookie),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request(
            "/default/ideas/10/edit",
            "POST",
            Some(&cookie),
            Some("title=Updated+title&description=Updated+description"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let title: String = sqlx::query_scalar("SELECT title FROM ideas WHERE id = 10")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(title, "Updated title");

    let response = app
        .oneshot(request("/default/ideas/10", "DELETE", Some(&cookie), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let deleted: Option<i64> = sqlx::query_scalar("SELECT id FROM ideas WHERE id = 10")
        .fetch_optional(&db)
        .await
        .unwrap();
    assert_eq!(deleted, None);
}

#[tokio::test]
async fn admin_can_edit_and_delete_another_users_idea() {
    let db = test_db().await;
    insert_users(&db).await;
    sqlx::query(
        "INSERT INTO ideas (id, org_id, title, description, user_id)
         VALUES (10, 1, 'Original title', 'Original description', 2)",
    )
    .execute(&db)
    .await
    .unwrap();

    let cookie = session_cookie(&db, 1).await;
    let app = app(&db).await;

    let response = app
        .clone()
        .oneshot(request(
            "/default/ideas/10/edit",
            "GET",
            Some(&cookie),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request(
            "/default/ideas/10/edit",
            "POST",
            Some(&cookie),
            Some("title=Admin+title&description=Admin+description"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let response = app
        .oneshot(request("/default/ideas/10", "DELETE", Some(&cookie), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn non_owner_cannot_edit_or_delete_another_users_idea() {
    let db = test_db().await;
    insert_users(&db).await;
    sqlx::query(
        "INSERT INTO ideas (id, org_id, title, description, user_id)
         VALUES (10, 1, 'Original title', 'Original description', 2)",
    )
    .execute(&db)
    .await
    .unwrap();

    let cookie = session_cookie(&db, 3).await;
    let app = app(&db).await;

    let response = app
        .clone()
        .oneshot(request(
            "/default/ideas/10/edit",
            "GET",
            Some(&cookie),
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .clone()
        .oneshot(request(
            "/default/ideas/10/edit",
            "POST",
            Some(&cookie),
            Some("title=Changed&description=Changed"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .oneshot(request("/default/ideas/10", "DELETE", Some(&cookie), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn anonymous_visitors_cannot_edit_or_delete_an_idea() {
    let db = test_db().await;
    insert_users(&db).await;
    sqlx::query(
        "INSERT INTO ideas (id, org_id, title, description, user_id)
         VALUES (10, 1, 'Original title', 'Original description', 2)",
    )
    .execute(&db)
    .await
    .unwrap();

    let app = app(&db).await;

    let response = app
        .clone()
        .oneshot(request("/default/ideas/10/edit", "GET", None, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let response = app
        .oneshot(request("/default/ideas/10", "DELETE", None, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}
