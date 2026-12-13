mod common;

use featherboard::auth::github::GithubClientImpl;
use featherboard::{app_router, session_store};
use http_body_util::BodyExt;
use tower::ServiceExt;

use crate::common::{test_db, test_environment};

#[tokio::test]
async fn root_redirects_to_the_first_organization() {
    let db = test_db().await;
    let session_layer = session_store(&db).await;
    let app = app_router(
        db,
        session_layer,
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = app
        .oneshot(
            axum::http::Request::builder()
                .uri("/")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::SEE_OTHER);
    assert_eq!(response.headers().get("Location").unwrap(), "/default");
}

#[tokio::test]
async fn root_returns_not_found_without_an_organization() {
    let db = test_db().await;
    sqlx::query("DELETE FROM organizations")
        .execute(&db)
        .await
        .unwrap();
    let session_layer = session_store(&db).await;
    let app = app_router(
        db,
        session_layer,
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = app
        .oneshot(
            axum::http::Request::builder()
                .uri("/")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"organization not found");
}

#[tokio::test]
async fn unknown_organizations_and_static_assets_return_expected_statuses() {
    let db = test_db().await;
    let session_layer = session_store(&db).await;
    let app = app_router(
        db,
        session_layer,
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/missing")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);

    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/static/favicon.svg")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    assert_eq!(
        response.headers().get("content-type").unwrap(),
        "image/svg+xml"
    );
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert!(body.starts_with(b"<svg"));

    let response = app
        .oneshot(
            axum::http::Request::builder()
                .uri("/static/does-not-exist.txt")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);
}

#[cfg(feature = "e2e")]
#[tokio::test]
async fn e2e_helpers_read_org_ids_and_control_billing_status() {
    let db = test_db().await;
    let session_layer = session_store(&db).await;
    let app = app_router(
        db.clone(),
        session_layer,
        None,
        test_environment(),
        GithubClientImpl::arc(),
    );

    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/e2e/organizations/default/id")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"1");

    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/e2e/organizations/missing/id")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);

    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/e2e/billing/default/active")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let status: String = sqlx::query_scalar("SELECT status FROM subscriptions WHERE org_id = 1")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(status, "active");

    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/e2e/billing/default/not-a-status")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);

    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/e2e/billing/missing/active")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::NOT_FOUND);

    let response = app
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/e2e/billing/default/free")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM subscriptions WHERE org_id = 1")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(count, 0);
}
