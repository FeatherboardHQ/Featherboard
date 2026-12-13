mod common;

use featherboard::auth::get_user_id;
use featherboard::session_store;
use featherboard::templates::Layout;
use std::sync::Arc;
use tower_sessions::Session;
use tower_sessions_sqlx_store::SqliteStore;

use crate::common::test_db;

#[tokio::test]
async fn layout_loads_branding_and_scoped_user_permissions() {
    let db = test_db().await;
    sqlx::query(
        "UPDATE organizations
         SET name = 'Branded Org', accent_color = '#123456', logo_url = 'https://example.com/logo.svg'
         WHERE id = 1",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO organizations (id, name, slug) VALUES (2, 'Other Org', 'other')")
        .execute(&db)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO users (id, org_id, provider, provider_user_id, email, name, is_admin)
         VALUES (1, 1, 'email', 'admin@example.com', 'admin@example.com', 'Admin', 1),
                (2, 1, 'email', 'member@example.com', 'member@example.com', 'Member', 0),
                (3, 2, 'email', 'other@example.com', 'other@example.com', 'Other', 1)",
    )
    .execute(&db)
    .await
    .unwrap();

    let session_layer = session_store(&db).await;
    let store = Arc::new(SqliteStore::new(db.clone()));
    let session = Session::new(None, store.clone(), None);
    session.save().await.unwrap();

    let org = featherboard::org::CurrentOrg::from_id(&db, 1)
        .await
        .unwrap()
        .unwrap();
    let layout = Layout::load(&db, &org, &session).await.unwrap();
    assert_eq!(layout.org_name, "Branded Org");
    assert_eq!(layout.org_slug, "default");
    assert!(!layout.is_logged_in);
    assert!(!layout.is_admin);
    assert_eq!(layout.accent_color.as_deref(), Some("#123456"));
    assert_eq!(
        layout.logo_url.as_deref(),
        Some("https://example.com/logo.svg")
    );

    session.insert("user_id", 1_i64).await.unwrap();
    let layout = Layout::load(&db, &org, &session).await.unwrap();
    assert!(layout.is_logged_in);
    assert!(layout.is_admin);

    session.insert("user_id", 2_i64).await.unwrap();
    let layout = Layout::load(&db, &org, &session).await.unwrap();
    assert!(layout.is_logged_in);
    assert!(!layout.is_admin);

    session.insert("user_id", 3_i64).await.unwrap();
    let layout = Layout::load(&db, &org, &session).await.unwrap();
    assert!(!layout.is_logged_in);
    assert!(!layout.is_admin);

    drop(session_layer);
}

#[tokio::test]
async fn get_user_id_reads_optional_session_identity() {
    let db = test_db().await;
    let session_layer = session_store(&db).await;
    let store = Arc::new(SqliteStore::new(db));
    let session = Session::new(None, store, None);

    assert_eq!(get_user_id(&session).await.unwrap(), None);
    session.insert("user_id", 42_i64).await.unwrap();
    assert_eq!(get_user_id(&session).await.unwrap(), Some(42));

    drop(session_layer);
}
