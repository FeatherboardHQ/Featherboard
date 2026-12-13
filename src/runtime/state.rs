use crate::auth::github::GithubClient;
use crate::email::Mailer;
use crate::environment::Environment;
use sqlx::{Pool, Sqlite, SqlitePool};
use std::sync::Arc;
use tower_sessions::cookie::SameSite;
use tower_sessions::cookie::time::Duration;
use tower_sessions::{Expiry, SessionManagerLayer};
use tower_sessions_sqlx_store::SqliteStore;

#[derive(Clone)]
pub struct AppState {
    pub environment: Environment,
    pub db: SqlitePool,
    pub email_client: Option<Arc<dyn Mailer + Send + Sync>>,
    pub github_client: Arc<dyn GithubClient + Send + Sync>,
}

pub async fn session_store(db: &Pool<Sqlite>) -> SessionManagerLayer<SqliteStore> {
    let session_store = SqliteStore::new(db.clone());
    session_store
        .migrate()
        .await
        .expect("failed to run session store migrations");

    SessionManagerLayer::new(session_store)
        .with_expiry(Expiry::OnInactivity(Duration::days(365)))
        .with_same_site(SameSite::Lax)
}
