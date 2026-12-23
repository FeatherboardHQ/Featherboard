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

fn comment_request(uri: &str, body: &str, cookie: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(uri)
        .header("Content-Type", "application/x-www-form-urlencoded");
    if let Some(cookie) = cookie {
        builder = builder.header("Cookie", format!("id={cookie}"));
    }
    builder.body(Body::from(body.to_string())).unwrap()
}

fn delete_comment_request(uri: &str, cookie: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method("DELETE").uri(uri);
    if let Some(cookie) = cookie {
        builder = builder.header("Cookie", format!("id={cookie}"));
    }
    builder.body(Body::empty()).unwrap()
}

#[tokio::test]
async fn comments_validate_threading_and_authenticated_author_names() {
    let db = test_db().await;
    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name)
         VALUES (1, 1, 'email', 'user@example.com', 'user@example.com', 'Stored User')",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO ideas (id, org_id, title, description) VALUES (1, 1, 'Idea', 'Description')",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO comments (id, idea_id, parent_comment_id, author_name, body)
         VALUES (10, 1, NULL, 'Existing', 'Top level'),
                (11, 1, 10, 'Existing', 'Existing reply')",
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
        .oneshot(
            Request::builder()
                .uri("/default/ideas/1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    let body = String::from_utf8(body.to_vec()).unwrap();
    assert!(body.contains("Existing reply"));

    let response = app
        .clone()
        .oneshot(comment_request(
            "/default/ideas/1/comments",
            "author_name=&body=",
            Some(&cookie),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers().get("Location").unwrap(),
        "/default/ideas/1?comment_error=1"
    );

    let response = app
        .clone()
        .oneshot(comment_request(
            "/default/ideas/1/comments",
            "author_name=Ignored&body=A+valid+comment&parent_comment_id=10",
            Some(&cookie),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let stored: (Option<i64>, Option<i64>, String, String) = sqlx::query_as(
        "SELECT parent_comment_id, user_id, author_name, body
         FROM comments WHERE body = 'A valid comment'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(
        stored,
        (
            Some(10),
            Some(1),
            "Stored User".to_string(),
            "A valid comment".to_string()
        )
    );

    let response = app
        .clone()
        .oneshot(comment_request(
            "/default/ideas/1/comments",
            "author_name=Guest&body=Flattened+reply&parent_comment_id=11",
            Some(&cookie),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let flattened_parent: Option<i64> =
        sqlx::query_scalar("SELECT parent_comment_id FROM comments WHERE body = 'Flattened reply'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(flattened_parent, None);

    let response = app
        .clone()
        .oneshot(comment_request(
            "/default/ideas/1/comments",
            "author_name=Guest&body=Invalid+parent&parent_comment_id=999",
            Some(&cookie),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let invalid_parent: Option<i64> =
        sqlx::query_scalar("SELECT parent_comment_id FROM comments WHERE body = 'Invalid parent'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(invalid_parent, None);

    let comment_id: i64 =
        sqlx::query_scalar("SELECT id FROM comments WHERE body = 'A valid comment'")
            .fetch_one(&db)
            .await
            .unwrap();

    let response = app
        .clone()
        .oneshot(comment_request(
            &format!("/default/ideas/1/comments/{comment_id}"),
            "body=Flattened+reply+edited",
            Some(&cookie),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let body: String = sqlx::query_scalar("SELECT body FROM comments WHERE id = ?")
        .bind(comment_id)
        .fetch_one(&db)
        .await
        .unwrap();

    assert_eq!(body, "Flattened reply edited");
}

#[tokio::test]
async fn comment_edit_permissions_allow_authors_and_admins_only() {
    let db = test_db().await;
    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name, is_admin)
         VALUES (1, 1, 'email', 'admin@example.com', 'admin@example.com', 'Admin', 1),
                (2, 1, 'email', 'author@example.com', 'author@example.com', 'Author', 0),
                (3, 1, 'email', 'other@example.com', 'other@example.com', 'Other', 0)",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO ideas (id, org_id, title, description)
         VALUES (1, 1, 'Idea', 'Description')",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO comments (id, idea_id, user_id, author_name, body)
         VALUES (10, 1, 2, 'Author', 'Original comment')",
    )
    .execute(&db)
    .await
    .unwrap();

    let author_cookie = session_cookie(&db, 2).await;
    let admin_cookie = session_cookie(&db, 1).await;
    let other_cookie = session_cookie(&db, 3).await;
    let app = app_router(
        db.clone(),
        session_store(&db).await,
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = app
        .clone()
        .oneshot(comment_request(
            "/default/ideas/1/comments/10",
            "body=Author+edited",
            Some(&author_cookie),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let response = app
        .clone()
        .oneshot(comment_request(
            "/default/ideas/1/comments/10",
            "body=Admin+edited",
            Some(&admin_cookie),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let response = app
        .clone()
        .oneshot(comment_request(
            "/default/ideas/1/comments/10",
            "body=Other+edited",
            Some(&other_cookie),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .oneshot(comment_request(
            "/default/ideas/1/comments/10",
            "body=Anonymous+edited",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let body: String = sqlx::query_scalar("SELECT body FROM comments WHERE id = 10")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(body, "Admin edited");
}

#[tokio::test]
async fn comment_delete_permissions_allow_authors_and_admins_only() {
    let db = test_db().await;
    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name, is_admin)
         VALUES (1, 1, 'email', 'admin@example.com', 'admin@example.com', 'Admin', 1),
                (2, 1, 'email', 'author@example.com', 'author@example.com', 'Author', 0),
                (3, 1, 'email', 'other@example.com', 'other@example.com', 'Other', 0)",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO ideas (id, org_id, title, description)
         VALUES (1, 1, 'Idea', 'Description')",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO comments (id, idea_id, parent_comment_id, user_id, author_name, body)
         VALUES (10, 1, NULL, 2, 'Author', 'Author comment'),
                (11, 1, 10, 3, 'Other', 'Reply comment'),
                (12, 1, NULL, 2, 'Author', 'Other comment')",
    )
    .execute(&db)
    .await
    .unwrap();

    let author_cookie = session_cookie(&db, 2).await;
    let admin_cookie = session_cookie(&db, 1).await;
    let other_cookie = session_cookie(&db, 3).await;
    let app = app_router(
        db.clone(),
        session_store(&db).await,
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = app
        .clone()
        .oneshot(delete_comment_request(
            "/default/ideas/1/comments/10",
            Some(&author_cookie),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM comments")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(remaining, 1);

    let response = app
        .clone()
        .oneshot(delete_comment_request(
            "/default/ideas/1/comments/12",
            Some(&other_cookie),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .clone()
        .oneshot(delete_comment_request(
            "/default/ideas/1/comments/12",
            Some(&admin_cookie),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .oneshot(delete_comment_request("/default/ideas/1/comments/12", None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM comments")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(remaining, 0);
}

#[tokio::test]
async fn comments_allow_anonymous_authors_but_reject_other_organizations() {
    let db = test_db().await;
    sqlx::query("INSERT INTO organizations (id, name, slug) VALUES (2, 'Other', 'other')")
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO ideas (id, org_id, title, description) VALUES (1, 1, 'Idea', 'Description'), (2, 2, 'Other', 'Other')")
        .execute(&db)
        .await
        .unwrap();

    let app = app_router(
        db.clone(),
        session_store(&db).await,
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = app
        .clone()
        .oneshot(comment_request(
            "/default/ideas/1/comments",
            "author_name=Anonymous&body=Public+feedback",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);

    let anonymous: (Option<i64>, String) =
        sqlx::query_as("SELECT user_id, author_name FROM comments WHERE body = 'Public feedback'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(anonymous, (None, "Anonymous".to_string()));

    let response = app
        .oneshot(comment_request(
            "/default/ideas/2/comments",
            "author_name=Anonymous&body=Cross+tenant",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM comments WHERE body = 'Cross tenant'")
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(count, 0);
}
