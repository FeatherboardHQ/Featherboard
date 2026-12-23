use super::ideas::get_idea_title;
use crate::AppState;
use crate::domain::user::CurrentUser;
use crate::email::{EmailNotifier, NewCommentEmail};
use crate::error::AppError;
use crate::feedback::is_admin;
use crate::models::Comment;
use crate::org::CurrentOrg;
use crate::validation::{
    self, AUTHOR_NAME_MAX, AUTHOR_NAME_MIN, COMMENT_BODY_MAX, COMMENT_BODY_MIN,
};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Form, Router};
use serde::Deserialize;
use sqlx::SqlitePool;
use std::collections::HashMap;
use tower_sessions::Session;

pub fn comments_router() -> Router<AppState> {
    Router::new()
        .route("/{id}/comments", post(create_comment))
        .route(
            "/{id}/comments/{comment_id}",
            post(edit_comment).delete(delete_comment),
        )
}

async fn delete_comment(
    State(state): State<AppState>,
    Path(path): Path<CommentPath>,
    session: Session,
    current_org: CurrentOrg,
    current_user: CurrentUser,
) -> Result<Response, AppError> {
    let Some(current_user) = current_user.0 else {
        return Ok(StatusCode::FORBIDDEN.into_response());
    };

    let comment_user_id: Option<i64> = sqlx::query_scalar::<_, Option<i64>>(
        r#"
      SELECT c.user_id
      FROM comments c
      JOIN ideas i ON i.id = c.idea_id
      WHERE c.id = ? AND c.idea_id = ? AND i.org_id = ?
      "#,
    )
    .bind(path.comment_id)
    .bind(path.id)
    .bind(current_org.id)
    .fetch_optional(&state.db)
    .await?
    .flatten();

    let admin = is_admin(&state.db, &session, current_org.id).await?;

    if !admin && comment_user_id != Some(current_user.id) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }

    let result = sqlx::query("DELETE FROM comments WHERE id = ? AND idea_id = ?")
        .bind(path.comment_id)
        .bind(path.id)
        .execute(&state.db)
        .await?;

    if result.rows_affected() == 0 {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }

    Ok(StatusCode::OK.into_response())
}

#[derive(Deserialize)]
pub struct EditCommentForm {
    body: String,
}

async fn edit_comment(
    State(state): State<AppState>,
    Path(path): Path<CommentPath>,
    session: Session,
    current_org: CurrentOrg,
    current_user: CurrentUser,
    Form(form): Form<EditCommentForm>,
) -> Result<Response, AppError> {
    let sql = r#"
        SELECT EXISTS (SELECT id FROM ideas WHERE id = ? AND org_id = ?)
    "#;

    let exists: bool = sqlx::query_scalar(sql)
        .bind(path.id)
        .bind(current_org.id)
        .fetch_one(&state.db)
        .await?;

    if !exists {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }

    let Some(current_user) = current_user.0 else {
        return Ok(StatusCode::FORBIDDEN.into_response());
    };

    let comment_user_id: Option<i64> = sqlx::query_scalar::<_, Option<i64>>(
        r#"
      SELECT c.user_id
      FROM comments c
      JOIN ideas i ON i.id = c.idea_id
      WHERE c.id = ? AND c.idea_id = ? AND i.org_id = ?
      "#,
    )
    .bind(path.comment_id)
    .bind(path.id)
    .bind(current_org.id)
    .fetch_optional(&state.db)
    .await?
    .flatten();

    let admin = is_admin(&state.db, &session, current_org.id).await?;

    if !admin && comment_user_id != Some(current_user.id) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }

    let body = form.body.trim().to_string();
    if let Err(message) =
        validation::validate_len(&body, "Comment", COMMENT_BODY_MIN, COMMENT_BODY_MAX)
    {
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, message).into_response());
    }

    let sql = r#"
        UPDATE comments
        SET body = ?
        WHERE id = ? AND idea_id = ?
    "#;

    let result = sqlx::query(sql)
        .bind(body)
        .bind(path.comment_id)
        .bind(path.id)
        .execute(&state.db)
        .await?;

    if result.rows_affected() == 0 {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }

    Ok(current_org
        .redirect(&format!("/ideas/{}", path.id))
        .into_response())
}

pub struct CommentView {
    pub comment: Comment,
    pub can_edit: bool,
}
pub struct CommentWithReplies {
    pub comment: CommentView,
    pub replies: Vec<CommentView>,
}

/// Two-level threading only: replies to a reply are folded onto the
/// top-level comment they ultimately belong to (enforced at write time
/// in `create_comment`, so this is just partitioning what's already flat).
pub async fn comments_for_idea(
    state: &AppState,
    idea_id: i64,
    session: &Session,
    org_id: i64,
    current_user: CurrentUser,
) -> Result<Vec<CommentWithReplies>, AppError> {
    let sql = r#"
        SELECT
            id,
            idea_id,
            parent_comment_id,
            user_id,
            author_name,
            body,
            created_at
        FROM comments
        WHERE idea_id = ?
        ORDER BY created_at
    "#;
    let all: Vec<Comment> = sqlx::query_as(sql)
        .bind(idea_id)
        .fetch_all(&state.db)
        .await?;

    let mut replies_by_parent: HashMap<i64, Vec<Comment>> = HashMap::new();
    let mut top_level = Vec::new();
    for comment in all {
        match comment.parent_comment_id {
            Some(parent_id) => replies_by_parent
                .entry(parent_id)
                .or_default()
                .push(comment),
            None => top_level.push(comment),
        }
    }

    let current_user_id = current_user.0.as_ref().map(|user| user.id);
    let is_admin = is_admin(&state.db, session, org_id).await?;

    Ok(top_level
        .into_iter()
        .map(|comment| {
            let can_edit = is_admin
                || matches!(
                (comment.user_id, current_user_id),
                (Some(author_id), Some(current_user_id))
              if author_id == current_user_id);
            let replies = replies_by_parent.remove(&comment.id).unwrap_or_default();
            CommentWithReplies {
                comment: CommentView { comment, can_edit },
                replies: replies
                    .into_iter()
                    .map(|reply| {
                        let can_edit = is_admin
                            || matches!((reply.user_id, current_user_id),
                                        (Some(author_id), Some(current_user_id))
                                        if author_id == current_user_id);
                        CommentView {
                            comment: reply,
                            can_edit,
                        }
                    })
                    .collect(),
            }
        })
        .collect())
}

#[derive(Deserialize)]
pub struct CreateCommentForm {
    author_name: String,
    body: String,
    parent_comment_id: Option<i64>,
}
#[derive(Deserialize)]
struct IdParam {
    id: i64,
}

#[derive(Deserialize)]
struct CommentPath {
    id: i64,
    comment_id: i64,
}

async fn create_comment(
    State(state): State<AppState>,
    Path(id_param): Path<IdParam>,
    session: Session,
    current_org: CurrentOrg,
    Form(form): Form<CreateCommentForm>,
) -> Result<Response, AppError> {
    let sql = r#"
        SELECT EXISTS(SELECT 1 FROM ideas WHERE id = ? AND org_id = ?)
    "#;

    let is_valid_idea: bool = sqlx::query_scalar(sql)
        .bind(id_param.id)
        .bind(current_org.id)
        .fetch_one(&state.db)
        .await?;

    if !is_valid_idea {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }

    let author_name = form.author_name.trim().to_string();
    let body = form.body.trim().to_string();

    let author_error =
        validation::validate_len(&author_name, "Name", AUTHOR_NAME_MIN, AUTHOR_NAME_MAX).err();
    let body_error =
        validation::validate_len(&body, "Comment", COMMENT_BODY_MIN, COMMENT_BODY_MAX).err();

    if author_error.is_some() || body_error.is_some() {
        return Ok(current_org
            .redirect(&format!("/ideas/{}?comment_error=1", id_param.id))
            .into_response());
    }

    // Enforce 2-level threading: a reply's parent must belong to this idea and
    // must itself be top-level. Anything else (bad id, reply-to-a-reply) is
    // silently flattened to a top-level comment rather than rejected outright.
    let parent_comment_id = match form.parent_comment_id {
        Some(parent_id) => {
            let is_valid_parent: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM comments WHERE id = ? AND idea_id = ? AND parent_comment_id IS NULL)",
            )
                .bind(parent_id)
                .bind(id_param.id)
                .fetch_one(&state.db)
                .await?;
            is_valid_parent.then_some(parent_id)
        }
        None => None,
    };

    let author_id = session.get::<i64>("user_id").await?;
    let author_name = get_author_name(&state.db, &current_org, author_id)
        .await?
        .unwrap_or_else(|| author_name);

    sqlx::query(
        "INSERT INTO comments (idea_id, parent_comment_id, user_id, author_name, body) VALUES (?, ?, ?, ?, ?)",
    )
        .bind(id_param.id)
        .bind(parent_comment_id)
        .bind(&author_id)
        .bind(&author_name)
        .bind(&body)
        .execute(&state.db)
        .await?;

    if let (Some(email_client), Some(public_url)) =
        (state.email_client, state.environment.public_url.clone())
    {
        let comment_body = body;
        let idea_title = get_idea_title(&state.db, &current_org, id_param.id).await?;

        let idea_url = current_org.path(&format!("/ideas/{}", id_param.id));
        let idea_url = format!("{}{}", public_url, idea_url);
        EmailNotifier::new(&state.db, &current_org, email_client.as_ref())
            .comment_created(
                author_id,
                id_param.id,
                NewCommentEmail {
                    idea_title,
                    author_name,
                    comment_body,
                    idea_url,
                },
            )
            .await?;
    }

    Ok(current_org
        .redirect(&format!("/ideas/{}", id_param.id))
        .into_response())
}

async fn get_author_name(
    db: &SqlitePool,
    current_org: &CurrentOrg,
    author_id: Option<i64>,
) -> Result<Option<String>, AppError> {
    if let Some(author_id) = author_id {
        let sql = r#"
            SELECT name
            FROM users
            WHERE id = ? AND org_id = ?
        "#;
        let result: Option<String> = sqlx::query_scalar(sql)
            .bind(author_id)
            .bind(current_org.id)
            .fetch_optional(db)
            .await?;
        return Ok(result);
    }

    Ok(None)
}
