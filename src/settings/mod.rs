use crate::AppState;
use axum::Router;

mod site;
mod user;

pub fn settings_router() -> Router<AppState> {
    Router::new()
        .nest("/site", site::site_settings_router())
        .nest("/user", user::user_settings_router())
}
