use crate::auth_github::GithubClient;
use crate::email::Mailer;
use crate::environment::Environment;
use sqlx::{Pool, Sqlite, SqlitePool};
use std::sync::Arc;
use tower_sessions::cookie::SameSite;
use tower_sessions::cookie::time::Duration;
use tower_sessions::{Expiry, SessionManagerLayer};
use tower_sessions_sqlx_store::SqliteStore;

pub mod admin;
pub mod auth;
pub mod auth_github;
mod billing;
pub mod changelog;
pub mod comments;
pub mod email;
pub mod environment;
pub mod error;
pub mod ideas;
pub mod login;
pub mod models;
pub mod org;
mod plan;
mod router;
pub mod server;
mod settings;
pub mod setup;
pub mod site_settings;
pub mod static_assets;
pub mod subscription;
pub mod templates;
pub mod user_settings;
pub mod validation;
pub mod webhooks;

#[derive(Clone)]
pub struct AppState {
    pub environment: Environment,
    pub db: SqlitePool,
    pub email_client: Option<Arc<dyn Mailer + Send + Sync>>,
    pub github_client: Arc<dyn GithubClient + Send + Sync>,
}

pub use router::app_router;

pub async fn session_store(db: &Pool<Sqlite>) -> SessionManagerLayer<SqliteStore> {
    let session_store = SqliteStore::new(db.clone());
    session_store
        .migrate()
        .await
        .expect("failed to run session store migrations");

    let session_layer = SessionManagerLayer::new(session_store)
        .with_expiry(Expiry::OnInactivity(Duration::days(365)))
        .with_same_site(SameSite::Lax);
    session_layer
}
