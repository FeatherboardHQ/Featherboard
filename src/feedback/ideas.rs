use super::admin::{self, idea_admin_router};
use super::comments::{self, CommentWithReplies};
use crate::AppState;
use crate::domain::user::CurrentUser;
use crate::error::AppError;
use crate::feedback::is_admin;
use crate::models::{Changelog, Idea, IdeaStatus};
use crate::org::CurrentOrg;
use crate::templates::{HtmlTemplate, Layout};
use crate::validation::{self, DESCRIPTION_MAX, DESCRIPTION_MIN, TITLE_MAX, TITLE_MIN};
use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;
use sqlx::SqlitePool;
use std::collections::{HashMap, HashSet};
use tower_sessions::Session;

pub fn ideas_router() -> Router<AppState> {
    Router::new()
        .route("/", post(create_idea))
        .route("/new", get(new_idea_form))
        .route("/{id}", get(idea_detail).delete(delete_idea))
        .route("/{id}/vote", post(vote))
        .route("/{id}/edit", get(edit_idea_form).post(update_idea))
        .merge(comments::comments_router())
        .merge(idea_admin_router())
}

#[derive(sqlx::FromRow)]
struct IdeaRow {
    id: i64,
    org_id: i64,
    title: String,
    description: String,
    status: String,
    created_at: String,
    vote_count: i64,
    comment_count: i64,
    changelog_id: Option<i64>,
    user_id: Option<i64>,
}

impl IdeaRow {
    fn into_idea(self) -> Idea {
        Idea {
            id: self.id,
            org_id: self.org_id,
            title: self.title,
            description: self.description,
            status: self.status,
            created_at: self.created_at,
            changelog_id: self.changelog_id,
        }
    }
}

struct IdeaListItem {
    idea: Idea,
    vote_count: i64,
    comment_count: i64,
    voted: bool,
}

/// Session ids are only assigned once the session store has actually persisted
/// a record. Anonymous visitors who haven't voted yet may have no id yet, in
/// which case they can't have voted on anything either.
async fn voted_idea_ids(state: &AppState, session: &Session) -> Result<HashSet<i64>, AppError> {
    let Some(voter_id) = session.id() else {
        return Ok(HashSet::new());
    };
    let ids: Vec<i64> = sqlx::query_scalar("SELECT idea_id FROM votes WHERE voter_id = ?")
        .bind(voter_id.to_string())
        .fetch_all(&state.db)
        .await?;
    Ok(ids.into_iter().collect())
}

struct StatusCount {
    status: IdeaStatus,
    count: i64,
}

#[derive(Template)]
#[template(path = "pages/idea_list.html")]
pub struct IdeaListTemplate {
    layout: Layout,
    ideas: Vec<IdeaListItem>,
    current_status: String,
    current_sort: String,
    status_counts: Vec<StatusCount>,
    total_count: i64,
}

#[derive(Deserialize)]
pub struct IdeaListQuery {
    status: Option<String>,
    sort: Option<String>,
}

pub async fn list_ideas(
    current_org: CurrentOrg,
    State(state): State<AppState>,
    session: Session,
    Query(query): Query<IdeaListQuery>,
) -> Result<HtmlTemplate<IdeaListTemplate>, AppError> {
    let status_filter: Option<IdeaStatus> = query.status.as_deref().and_then(IdeaStatus::parse);
    // Sort direction is picked via a Rust match over a fixed whitelist, never
    // string-interpolated from the raw query param directly: column/direction
    // can't be parameter-bound, so that would be a SQL-injection-shaped hole.
    let is_top_sort = query.sort.as_deref() == Some("top");
    let order_by = if is_top_sort {
        "vote_count DESC, i.id DESC"
    } else {
        "i.created_at DESC"
    };

    let mut sql = r#"
            SELECT
                i.id,
                i.org_id,
                i.title,
                i.description,
                i.status,
                i.created_at,
                i.changelog_id,
                COUNT(v.id) AS vote_count,
                (SELECT COUNT(*) FROM comments c WHERE c.idea_id = i.id) AS comment_count,
                i.user_id
            FROM ideas i
                LEFT JOIN votes v ON v.idea_id = i.id
            WHERE i.org_id = ?
        "#
    .to_string();
    if status_filter.is_some() {
        sql.push_str(" AND i.status = ?");
    }
    sql.push_str(&format!(" GROUP BY i.id ORDER BY {order_by}"));

    let mut q = sqlx::query_as::<_, IdeaRow>(&sql).bind(current_org.id);
    if let Some(status) = status_filter {
        q = q.bind(status.as_str());
    }
    let rows: Vec<IdeaRow> = q.fetch_all(&state.db).await?;

    let voted_ids = voted_idea_ids(&state, &session).await?;
    let ideas = rows
        .into_iter()
        .map(|row| {
            let voted = voted_ids.contains(&row.id);
            let vote_count = row.vote_count;
            let comment_count = row.comment_count;
            IdeaListItem {
                idea: row.into_idea(),
                vote_count,
                comment_count,
                voted,
            }
        })
        .collect();

    // A separate, unfiltered query: the sidebar needs every status's count
    // at once regardless of which status the list above is filtered to, so
    // it can't reuse the filtered rows above.
    let status_count_rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT status, COUNT(*) FROM ideas WHERE org_id = ? GROUP BY status")
            .bind(current_org.id)
            .fetch_all(&state.db)
            .await?;
    let counts_by_status: HashMap<String, i64> = status_count_rows.into_iter().collect();
    let status_counts: Vec<StatusCount> = IdeaStatus::ALL
        .into_iter()
        .map(|status| StatusCount {
            status,
            count: *counts_by_status.get(status.as_str()).unwrap_or(&0),
        })
        .collect();
    let total_count: i64 = status_counts.iter().map(|sc| sc.count).sum();

    Ok(HtmlTemplate(IdeaListTemplate {
        layout: Layout::load(&state.db, &current_org, &session).await?,
        ideas,
        current_status: status_filter
            .map(IdeaStatus::as_str)
            .unwrap_or("")
            .to_string(),
        current_sort: if is_top_sort { "top" } else { "new" }.to_string(),
        status_counts,
        total_count,
    }))
}

#[derive(Template)]
#[template(path = "pages/roadmap.html")]
pub struct RoadmapTemplate {
    layout: Layout,
    groups: Vec<(IdeaStatus, Vec<IdeaListItem>)>,
}

pub async fn roadmap(
    State(state): State<AppState>,
    current_org: CurrentOrg,
    session: Session,
) -> Result<HtmlTemplate<RoadmapTemplate>, AppError> {
    let sql = r#"
        SELECT
            i.id,
            i.org_id,
            i.title,
            i.description,
            i.status,
            i.created_at,
            i.changelog_id,
            COUNT(v.id) AS vote_count,
            (SELECT COUNT(*) FROM comments c WHERE c.idea_id = i.id) AS comment_count,
            i.user_id
        FROM ideas i
            LEFT JOIN votes v ON v.idea_id = i.id
        WHERE i.org_id = ?
        GROUP BY i.id
        ORDER BY vote_count DESC, i.id DESC
    "#;

    let rows: Vec<IdeaRow> = sqlx::query_as(&sql)
        .bind(current_org.id)
        .fetch_all(&state.db)
        .await?;

    let voted_ids = voted_idea_ids(&state, &session).await?;
    let mut groups: Vec<(IdeaStatus, Vec<IdeaListItem>)> = IdeaStatus::ROADMAP
        .into_iter()
        .map(|s| (s, Vec::new()))
        .collect();

    for row in rows {
        let Some(status) = IdeaStatus::parse(&row.status) else {
            continue;
        };
        let voted = voted_ids.contains(&row.id);
        let vote_count = row.vote_count;
        let comment_count = row.comment_count;
        let item = IdeaListItem {
            idea: row.into_idea(),
            vote_count,
            comment_count,
            voted,
        };
        if let Some((_, items)) = groups.iter_mut().find(|(s, _)| *s == status) {
            items.push(item);
        }
    }

    Ok(HtmlTemplate(RoadmapTemplate {
        layout: Layout::load(&state.db, &current_org, &session).await?,
        groups,
    }))
}

#[derive(Template)]
#[template(path = "pages/idea_detail.html")]
struct IdeaDetailTemplate {
    layout: Layout,
    item: IdeaListItem,
    comments: Vec<CommentWithReplies>,
    comment_error: bool,
    is_admin: bool,
    author_name: Option<String>,
    all_statuses: [IdeaStatus; 5],
    all_changelogs: Vec<Changelog>,
    all_ideas: Vec<Idea>,
    can_edit: bool,
}

#[derive(Deserialize)]
pub struct IdeaDetailQuery {
    comment_error: Option<String>,
}

#[derive(Deserialize)]
struct IdParam {
    id: i64,
}

async fn idea_detail(
    State(state): State<AppState>,
    current_org: CurrentOrg,
    session: Session,
    Path(id): Path<IdParam>,
    current_user: CurrentUser,
    Query(query): Query<IdeaDetailQuery>,
) -> Result<Response, AppError> {
    let sql = r#"
        SELECT
            i.id,
            i.org_id,
            i.title,
            i.description,
            i.status,
            i.created_at,
            i.changelog_id,
            COUNT(v.id) AS vote_count,
            (SELECT COUNT(*) FROM comments c WHERE c.idea_id = i.id) AS comment_count,
            i.user_id
        FROM ideas i
            LEFT JOIN votes v ON v.idea_id = i.id
        WHERE i.id = ? AND i.org_id = ?
        GROUP BY i.id
    "#;
    let row: Option<IdeaRow> = sqlx::query_as(&sql)
        .bind(id.id)
        .bind(current_org.id)
        .fetch_optional(&state.db)
        .await?;

    let Some(row) = row else {
        return Ok((StatusCode::NOT_FOUND, "idea not found").into_response());
    };

    let voted = voted_idea_ids(&state, &session).await?.contains(&row.id);
    let vote_count = row.vote_count;
    let comment_count = row.comment_count;
    let is_author = matches!(
        (row.user_id, current_user.0.as_ref().map(|user| user.id)),
        (Some(author_id), Some(current_user_id)) if author_id == current_user_id
    );

    let item = IdeaListItem {
        idea: row.into_idea(),
        vote_count,
        comment_count,
        voted,
    };
    let comments =
        comments::comments_for_idea(&state, id.id, &session, current_org.id, current_user).await?;
    let is_admin = is_admin(&state.db, &session, current_org.id).await?;

    let sql = r#"
        SELECT
            id,
            org_id,
            title,
            description,
            created_at
        FROM changelogs
        WHERE org_id = ?
        ORDER BY title ASC;
    "#;

    let all_changelogs: Vec<Changelog> = sqlx::query_as(&sql)
        .bind(current_org.id)
        .fetch_all(&state.db)
        .await?;

    let sql = r#"
        SELECT
            id,
            org_id,
            title,
            description,
            status,
            created_at,
            changelog_id,
            user_id
        FROM ideas
        WHERE org_id = ? AND id != ?
        ORDER BY title ASC;
    "#;

    let all_ideas: Vec<Idea> = sqlx::query_as(&sql)
        .bind(current_org.id)
        .bind(id.id)
        .fetch_all(&state.db)
        .await?;

    let comment_error = query.comment_error.is_some();
    let all_statuses = IdeaStatus::ALL;

    let author_name = get_current_user_name(&state.db, &session).await?;

    Ok(HtmlTemplate(IdeaDetailTemplate {
        layout: Layout::load(&state.db, &current_org, &session).await?,
        item,
        comments,
        is_admin,
        author_name,
        all_statuses,
        comment_error,
        all_changelogs,
        all_ideas,
        can_edit: is_admin || is_author,
    })
    .into_response())
}

async fn get_current_user_name(
    db: &SqlitePool,
    session: &Session,
) -> Result<Option<String>, AppError> {
    if let Some(user_id) = session.get::<i64>("user_id").await? {
        let sql = r#"
            SELECT name
            FROM users
            WHERE id = ?
        "#;
        let result = sqlx::query_scalar(&sql)
            .bind(user_id)
            .fetch_optional(db)
            .await?;

        return Ok(result);
    };

    Ok(None)
}

#[derive(Template)]
#[template(path = "htmx/vote_button.html")]
struct VoteButtonTemplate {
    layout: Layout,
    item: IdeaListItem,
}

async fn vote(
    State(state): State<AppState>,
    session: Session,
    current_org: CurrentOrg,
    Path(id): Path<IdParam>,
) -> Result<Response, AppError> {
    if session.id().is_none() {
        // Writing data marks the session modified, which is what makes the
        // tower-sessions middleware actually emit a Set-Cookie header for it
        // once the handler returns (an id with no modification is invisible
        // to the client). Saving immediately (rather than waiting for the
        // middleware to do it after we return) is what makes the id
        // available synchronously, right here, for the INSERT below.
        session.insert("has_voted", true).await?;
        session.save().await?;
    }
    let voter_id = session
        .id()
        .expect("session id is assigned immediately after save()")
        .to_string();

    let already_voted: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM votes WHERE idea_id = ? AND voter_id = ?)")
            .bind(id.id)
            .bind(&voter_id)
            .fetch_one(&state.db)
            .await?;

    let voted = if already_voted {
        sqlx::query("DELETE FROM votes WHERE idea_id = ? AND voter_id = ?")
            .bind(id.id)
            .bind(&voter_id)
            .execute(&state.db)
            .await?;
        false
    } else {
        let user_id = session.get::<i64>("user_id").await?;
        let user_id = get_org_user_id(&state.db, &current_org, user_id).await?;

        sqlx::query("INSERT INTO votes (idea_id, voter_id, user_id) VALUES (?, ?, ?)")
            .bind(id.id)
            .bind(&voter_id)
            .bind(&user_id)
            .execute(&state.db)
            .await?;
        true
    };

    let sql = r#"
      SELECT
            i.id,
            i.org_id,
            i.title,
            i.description,
            i.status,
            i.created_at,
            i.changelog_id,
            COUNT(v.id) AS vote_count,
            (SELECT COUNT(*) FROM comments c WHERE c.idea_id = i.id) AS comment_count,
            i.user_id
      FROM ideas i
            LEFT JOIN votes v ON v.idea_id = i.id
      WHERE i.id = ? and i.org_id = ?
      GROUP BY i.id
    "#;

    let row: Option<IdeaRow> = sqlx::query_as(&sql)
        .bind(id.id)
        .bind(current_org.id)
        .fetch_optional(&state.db)
        .await?;

    let Some(row) = row else {
        return Ok((StatusCode::NOT_FOUND, "idea not found").into_response());
    };

    let vote_count = row.vote_count;
    let comment_count = row.comment_count;
    let item = IdeaListItem {
        idea: row.into_idea(),
        vote_count,
        comment_count,
        voted,
    };

    Ok(HtmlTemplate(VoteButtonTemplate {
        layout: Layout::load(&state.db, &current_org, &session).await?,
        item,
    })
    .into_response())
}

#[derive(Template)]
#[template(path = "pages/idea_form.html")]
struct IdeaFormTemplate {
    id: Option<i64>,
    layout: Layout,
    title: String,
    description: String,
    title_error: Option<String>,
    description_error: Option<String>,
}

async fn edit_idea_form(
    State(state): State<AppState>,
    session: Session,
    current_org: CurrentOrg,
    Path(id): Path<IdParam>,
    current_user: CurrentUser,
) -> Result<Response, AppError> {
    let Some(current_user) = current_user.0 else {
        return Ok((StatusCode::NOT_FOUND, "idea not found").into_response());
    };

    let sql = r#"
        SELECT title, description, user_id
        FROM ideas
        WHERE id = ? AND org_id = ?
    "#;

    let Some((title, description, user_id)) =
        sqlx::query_as::<_, (String, String, Option<i64>)>(&sql)
            .bind(id.id)
            .bind(current_org.id)
            .fetch_optional(&state.db)
            .await?
    else {
        return Ok((StatusCode::NOT_FOUND, "idea not found").into_response());
    };

    let is_admin = admin::is_admin(&state.db, &session, current_org.id).await?;

    if !is_admin && Some(current_user.id) != user_id {
        return Ok((StatusCode::FORBIDDEN, "not allowed to edit").into_response());
    }

    Ok(HtmlTemplate(IdeaFormTemplate {
        id: Some(id.id),
        layout: Layout::load(&state.db, &current_org, &session).await?,
        title,
        description,
        title_error: None,
        description_error: None,
    })
    .into_response())
}

async fn new_idea_form(
    State(state): State<AppState>,
    session: Session,
    current_org: CurrentOrg,
) -> Result<Response, AppError> {
    Ok(HtmlTemplate(IdeaFormTemplate {
        id: None,
        layout: Layout::load(&state.db, &current_org, &session).await?,
        title: String::new(),
        description: String::new(),
        title_error: None,
        description_error: None,
    })
    .into_response())
}

async fn delete_idea(
    State(state): State<AppState>,
    current_org: CurrentOrg,
    session: Session,
    current_user: CurrentUser,
    Path(id_path): Path<IdParam>,
) -> Result<Response, AppError> {
    let Some(current_user) = current_user.0 else {
        return Ok((StatusCode::NOT_FOUND, "idea not found").into_response());
    };

    let is_author = is_idea_author(&state, current_org.id, id_path.id, current_user.id).await?;
    let is_admin = is_admin(&state.db, &session, current_org.id).await?;

    if !is_admin && !is_author {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }

    sqlx::query("DELETE FROM ideas WHERE id = ? AND org_id = ?")
        .bind(id_path.id)
        .bind(current_org.id)
        .execute(&state.db)
        .await?;

    Ok((StatusCode::OK, current_org.hx_redirect("")).into_response())
}

async fn is_idea_author(
    state: &AppState,
    org_id: i64,
    idea_id: i64,
    user_id: i64,
) -> Result<bool, AppError> {
    let sql = r#"
        SELECT user_id
        FROM ideas
        WHERE id = ? AND org_id = ?
    "#;

    let idea_user_id: Option<i64> = sqlx::query_scalar(&sql)
        .bind(idea_id)
        .bind(org_id)
        .fetch_optional(&state.db)
        .await?
        .flatten();

    let is_author = Some(user_id) == idea_user_id;
    Ok(is_author)
}

#[derive(Deserialize)]
pub struct IdeaForm {
    title: String,
    description: String,
}

async fn update_idea(
    State(state): State<AppState>,
    current_org: CurrentOrg,
    session: Session,
    current_user: CurrentUser,
    Path(id_path): Path<IdParam>,
    Form(form): Form<IdeaForm>,
) -> Result<Response, AppError> {
    let Some(current_user) = current_user.0 else {
        return Ok((StatusCode::NOT_FOUND, "idea not found").into_response());
    };

    let is_author = is_idea_author(&state, current_org.id, id_path.id, current_user.id).await?;
    let is_admin = is_admin(&state.db, &session, current_org.id).await?;

    if !is_admin && !is_author {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }

    let title = form.title.trim().to_string();
    let description = form.description.trim().to_string();

    let title_error = validation::validate_len(&title, "Title", TITLE_MIN, TITLE_MAX).err();
    let description_error = validation::validate_len(
        &description,
        "Description",
        DESCRIPTION_MIN,
        DESCRIPTION_MAX,
    )
    .err();

    if title_error.is_some() || description_error.is_some() {
        return Ok((
            StatusCode::UNPROCESSABLE_ENTITY,
            HtmlTemplate(IdeaFormTemplate {
                id: Some(id_path.id),
                layout: Layout::load(&state.db, &current_org, &session).await?,
                title,
                description,
                title_error,
                description_error,
            }),
        )
            .into_response());
    }

    let sql = r#"
        UPDATE ideas
        SET title = ?,
            description = ?
        WHERE id = ? AND org_id = ?
    "#;

    let result = sqlx::query(sql)
        .bind(&title)
        .bind(&description)
        .bind(id_path.id)
        .bind(current_org.id)
        .execute(&state.db)
        .await?;

    if result.rows_affected() == 0 {
        return Ok((StatusCode::NOT_FOUND, "idea not found").into_response());
    }

    Ok(current_org
        .redirect(&format!("/ideas/{}", id_path.id))
        .into_response())
}

async fn create_idea(
    State(state): State<AppState>,
    current_org: CurrentOrg,
    session: Session,
    Form(form): Form<IdeaForm>,
) -> Result<Response, AppError> {
    let title = form.title.trim().to_string();
    let description = form.description.trim().to_string();

    let title_error = validation::validate_len(&title, "Title", TITLE_MIN, TITLE_MAX).err();
    let description_error = validation::validate_len(
        &description,
        "Description",
        DESCRIPTION_MIN,
        DESCRIPTION_MAX,
    )
    .err();

    if title_error.is_some() || description_error.is_some() {
        return Ok((
            StatusCode::UNPROCESSABLE_ENTITY,
            HtmlTemplate(IdeaFormTemplate {
                id: None,
                layout: Layout::load(&state.db, &current_org, &session).await?,
                title,
                description,
                title_error,
                description_error,
            }),
        )
            .into_response());
    }

    let user_id = session.get::<i64>("user_id").await?;
    let user_id = get_org_user_id(&state.db, &current_org, user_id).await?;

    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ideas (org_id, title, description, user_id) VALUES (?, ?, ?, ?) RETURNING id",
    )
    .bind(current_org.id)
    .bind(&title)
    .bind(&description)
    .bind(&user_id)
    .fetch_one(&state.db)
    .await?;

    Ok(current_org
        .redirect(&format!("/ideas/{id}"))
        .into_response())
}

pub async fn get_idea_title(
    db: &SqlitePool,
    current_org: &CurrentOrg,
    idea_id: i64,
) -> Result<String, AppError> {
    let sql = r#"
        SELECT title
        FROM ideas
        WHERE id = ? AND org_id = ?
    "#;
    let result: String = sqlx::query_scalar(sql)
        .bind(idea_id)
        .bind(current_org.id)
        .fetch_one(db)
        .await?;
    Ok(result)
}

async fn get_org_user_id(
    db: &SqlitePool,
    current_org: &CurrentOrg,
    user_id: Option<i64>,
) -> Result<Option<i64>, AppError> {
    if let Some(author_id) = user_id {
        let sql = r#"
            SELECT id
            FROM users
            WHERE id = ? AND org_id = ?
        "#;
        let result: Option<i64> = sqlx::query_scalar(sql)
            .bind(author_id)
            .bind(current_org.id)
            .fetch_optional(db)
            .await?;
        return Ok(result);
    }

    Ok(None)
}
