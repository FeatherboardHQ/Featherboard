use crate::AppState;
use crate::error::AppError;
use crate::org::{CurrentOrgRejection, get_current_org};
use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use tower_sessions::Session;

#[derive(Debug, sqlx::FromRow)]
pub struct User {
    pub id: i64,
    pub org_id: i64,
    pub email: String,
    pub name: String,
    pub is_admin: bool,
}
pub struct CurrentUser(pub Option<User>);

pub enum CurrentUserRejection {
    Session(StatusCode, &'static str),
    Organization(CurrentOrgRejection),
    Error(AppError),
}

impl IntoResponse for CurrentUserRejection {
    fn into_response(self) -> Response {
        match self {
            Self::Session(status, message) => (status, message).into_response(),
            Self::Organization(rejection) => rejection.into_response(),
            Self::Error(e) => e.into_response(),
        }
    }
}

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = CurrentUserRejection;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let session = Session::from_request_parts(parts, state)
            .await
            .map_err(|(status, message)| CurrentUserRejection::Session(status, message))?;

        let current_org = get_current_org(parts, state)
            .await
            .map_err(CurrentUserRejection::Organization)?;

        let Some(user_id) = session
            .get::<i64>("user_id")
            .await
            .map_err(|e| CurrentUserRejection::Error(e.into()))?
        else {
            return Ok(Self(None));
        };

        let sql = r#"
            SELECT
                id,
                org_id,
                email,
                name,
                is_admin
            FROM users
            WHERE id = ? AND org_id = ?
        "#;

        let user: Option<User> = sqlx::query_as::<_, User>(sql)
            .bind(user_id)
            .bind(current_org.id)
            .fetch_optional(&state.db)
            .await
            .map_err(|e| CurrentUserRejection::Error(e.into()))?;

        Ok(CurrentUser(user))
    }
}
