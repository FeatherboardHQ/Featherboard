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
async fn ideas_support_creation_filters_roadmap_and_voting() {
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
        .oneshot(request("/default/ideas/new", "GET", &cookie, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request(
            "/default/ideas",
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
            "/default/ideas",
            "POST",
            &cookie,
            Some("title=Planned+idea&description=A+useful+planned+idea"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let idea_id: i64 =
        sqlx::query_scalar("SELECT id FROM ideas WHERE org_id = 1 AND title = 'Planned idea'")
            .fetch_one(&db)
            .await
            .unwrap();
    sqlx::query("UPDATE ideas SET status = 'planned' WHERE id = ?")
        .bind(idea_id)
        .execute(&db)
        .await
        .unwrap();

    let response = app
        .clone()
        .oneshot(request("/default", "GET", &cookie, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request(
            "/default?status=planned&sort=top",
            "GET",
            &cookie,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request("/default/roadmap", "GET", &cookie, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request(
            &format!("/default/ideas/{idea_id}"),
            "GET",
            &cookie,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .clone()
        .oneshot(request(
            &format!("/default/ideas/{idea_id}/vote"),
            "POST",
            &cookie,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let vote_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM votes WHERE idea_id = ?")
        .bind(idea_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(vote_count, 1);

    let response = app
        .clone()
        .oneshot(request(
            &format!("/default/ideas/{idea_id}/vote"),
            "POST",
            &cookie,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let vote_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM votes WHERE idea_id = ?")
        .bind(idea_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(vote_count, 0);
}

#[tokio::test]
async fn idea_routes_return_not_found_for_other_or_missing_ideas() {
    let db = test_db().await;
    let cookie = session_cookie(&db, 0).await;
    let app = app_router(
        db.clone(),
        session_store(&db).await,
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = app
        .clone()
        .oneshot(request("/default/ideas/999", "GET", &cookie, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/default")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/default/roadmap")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}
