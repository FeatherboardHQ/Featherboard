mod common;

use crate::common::test_db;
use axum::response::IntoResponse;
use featherboard::org::CurrentOrg;

#[tokio::test]
async fn current_org_loads_and_builds_scoped_urls() {
    let db = test_db().await;
    let org = CurrentOrg::from_id(&db, 1).await.unwrap().unwrap();

    assert_eq!(org.slug, "default");
    assert_eq!(org.path("/ideas"), "/default/ideas");
    assert_eq!(
        org.hx_redirect("/ideas"),
        [("HX-Redirect", "/default/ideas".to_string())]
    );
    let org = CurrentOrg::from_id(&db, 1).await.unwrap().unwrap();
    assert_eq!(org.redirect("/settings").into_response().status(), 303);

    assert!(CurrentOrg::from_id(&db, 999).await.unwrap().is_none());
}
