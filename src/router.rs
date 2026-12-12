use crate::AppState;
use crate::auth::auth_router;
use crate::changelog::changelog_router;
use crate::error::AppError;
use crate::ideas::{ideas_router, list_ideas, roadmap};
use crate::login::login_router;
use crate::settings::settings_router;
use crate::setup::setup_router;
use crate::static_assets;
use crate::subscription::subscriptions_router;
use crate::webhooks::webhooks_router;
use axum::Router;
#[cfg(feature = "e2e")]
use axum::extract::Path;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
#[cfg(feature = "e2e")]
use axum::routing::post;
use sqlx::Pool;
use sqlx::Sqlite;
use std::sync::Arc;
use tower_http::trace::{DefaultMakeSpan, DefaultOnResponse, TraceLayer};
use tower_sessions::SessionManagerLayer;
use tower_sessions_sqlx_store::SqliteStore;
use tracing::Level;

pub fn app_router(
    db: Pool<Sqlite>,
    session_layer: SessionManagerLayer<SqliteStore>,
    email_client: Option<Arc<dyn crate::email::Mailer + Send + Sync>>,
    environment: crate::environment::Environment,
    github_client: Arc<dyn crate::auth_github::GithubClient + Send + Sync>,
) -> Router {
    let app = Router::new().route("/", get(root_redirect));

    #[cfg(feature = "e2e")]
    let app = app
        .route("/e2e/billing/{slug}/{status}", post(e2e_set_billing_status))
        .route("/e2e/organizations/{slug}/id", get(e2e_get_org_id));

    let app = app
        .nest("/{slug}", org_router())
        .nest("/webhooks", webhooks_router())
        .route("/static/{*path}", get(static_assets::serve))
        .route("/healthz", get(healthz))
        .route("/version", get(version))
        .merge(if email_client.is_some() {
            Router::new().nest("/setup", setup_router())
        } else {
            Router::new()
        })
        .with_state(AppState {
            environment,
            db,
            email_client,
            github_client,
        })
        .layer(session_layer)
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(DefaultMakeSpan::new().level(Level::INFO))
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        );
    app
}

#[cfg(feature = "e2e")]
async fn e2e_get_org_id(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Response, AppError> {
    let org_id: Option<i64> = sqlx::query_scalar("SELECT id FROM organizations WHERE slug = ?")
        .bind(slug)
        .fetch_optional(&state.db)
        .await?;

    match org_id {
        Some(org_id) => Ok((StatusCode::OK, org_id.to_string()).into_response()),
        None => Ok(StatusCode::NOT_FOUND.into_response()),
    }
}

#[cfg(feature = "e2e")]
async fn e2e_set_billing_status(
    State(state): State<AppState>,
    Path((slug, status)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let org_id: Option<i64> = sqlx::query_scalar("SELECT id FROM organizations WHERE slug = ?")
        .bind(&slug)
        .fetch_optional(&state.db)
        .await?;

    let Some(org_id) = org_id else {
        return Ok(StatusCode::NOT_FOUND);
    };

    if status == "free" {
        sqlx::query("DELETE FROM subscriptions WHERE org_id = ?")
            .bind(org_id)
            .execute(&state.db)
            .await?;
        return Ok(StatusCode::OK);
    }

    let Some(status) = crate::models::SubscriptionStatus::parse(&status) else {
        return Ok(StatusCode::BAD_REQUEST);
    };

    crate::subscription::upsert_from_stripe(
        &state.db,
        org_id,
        &format!("e2e-customer-{org_id}"),
        &format!("e2e-subscription-{org_id}"),
        status,
        1,
    )
    .await?;

    Ok(StatusCode::OK)
}

fn org_router() -> Router<AppState> {
    Router::new()
        .route("/", get(list_ideas))
        .route("/roadmap", get(roadmap))
        .nest("/ideas", ideas_router())
        .nest("/changelogs", changelog_router())
        .nest("/auth", auth_router())
        .nest("/subscriptions", subscriptions_router())
        .nest("/settings", settings_router())
        .merge(login_router())
}

async fn root_redirect(State(state): State<AppState>) -> Result<Response, AppError> {
    let sql = r#"
        SELECT slug
        FROM organizations
        ORDER BY id ASC
        LIMIT 1
    "#;

    let slug = sqlx::query_scalar::<_, String>(&sql)
        .fetch_optional(&state.db)
        .await?;

    match slug {
        None => Ok((StatusCode::NOT_FOUND, "organization not found").into_response()),
        Some(slug) => Ok(Redirect::to(&format!("/{}", slug)).into_response()),
    }
}

async fn version() -> Result<&'static str, AppError> {
    Ok(env!("CARGO_PKG_VERSION"))
}

async fn healthz(State(state): State<AppState>) -> Result<&'static str, AppError> {
    sqlx::query("SELECT 1").execute(&state.db).await?;
    Ok("ok")
}
