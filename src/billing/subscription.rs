use super::BillingStatus;
use crate::AppState;
use crate::error::AppError;
use crate::feedback::is_admin;
use crate::models::SubscriptionStatus;
use crate::org::CurrentOrg;
use crate::plan::Plan;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::post;
use axum::{Form, Router};
use serde::Deserialize;
use sqlx::SqlitePool;
use tower_sessions::Session;
use uuid::Uuid;

pub fn subscriptions_router() -> Router<AppState> {
    Router::new()
        .route("/checkout", post(stripe_checkout))
        .route("/portal", post(subscriptions_portal))
}

async fn subscriptions_portal(
    State(state): State<AppState>,
    current_org: CurrentOrg,
    session: Session,
) -> Result<Response, AppError> {
    if !is_admin(&state.db, &session, current_org.id).await? {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }

    let Some(stripe) = &state.environment.stripe else {
        return Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    };

    let Some(public_url) = &state.environment.public_url else {
        return Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    };

    let Some(stripe_customer_id) = get_stripe_customer_id(&state.db, current_org.id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };

    let return_url = format!("{}{}", public_url, current_org.path("/settings/site"));

    let form = [("return_url", return_url), ("customer", stripe_customer_id)];

    let client = reqwest::Client::new();
    let response = client
        .post("https://api.stripe.com/v1/billing_portal/sessions")
        .basic_auth(&stripe.secret_key, Some(""))
        .form(&form)
        .send()
        .await?
        .error_for_status()?
        .json::<CheckoutSessionResponse>()
        .await?;

    let checkout_url = response.url;

    let Some(checkout_url) = checkout_url else {
        return Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    };

    Ok(Redirect::to(checkout_url.as_str()).into_response())
}

async fn get_stripe_customer_id(db: &SqlitePool, org_id: i64) -> Result<Option<String>, AppError> {
    let sql = r#"
        SELECT stripe_customer_id
        FROM subscriptions
        WHERE org_id = ?
    "#;

    let stripe_customer_id: Option<String> = sqlx::query_scalar(sql)
        .bind(org_id)
        .fetch_optional(db)
        .await?;

    Ok(stripe_customer_id)
}

#[derive(Deserialize)]
struct CheckoutSessionResponse {
    url: Option<String>,
}

#[derive(Deserialize)]
struct StripeCheckoutRequest {
    idempotency_key: String,
}

async fn stripe_checkout(
    State(state): State<AppState>,
    current_org: CurrentOrg,
    session: Session,
    Form(checkout_form): Form<StripeCheckoutRequest>,
) -> Result<Response, AppError> {
    if !is_admin(&state.db, &session, current_org.id).await? {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }

    let Some(stripe) = &state.environment.stripe else {
        return Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    };

    let Some(public_url) = &state.environment.public_url else {
        return Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    };

    let Some(idempotency_key) =
        validate_idempotency_key(&checkout_form.idempotency_key, &state.db, current_org.id).await?
    else {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    };

    if has_ongoing_subscription(&state.db, current_org.id).await? {
        return Ok(current_org.redirect("/settings/site").into_response());
    }

    let success_url = format!("{}{}", public_url, current_org.path("/settings/site"));
    let cancel_url = format!("{}{}", public_url, current_org.path("/settings/site"));

    let form = [
        ("success_url", success_url),
        ("cancel_url", cancel_url),
        ("line_items[0][price]", stripe.price_id.clone()),
        ("line_items[0][quantity]", "1".to_owned()),
        ("mode", "subscription".to_owned()),
        (
            "subscription_data[metadata][featherboard_org_id]",
            current_org.id.to_string(),
        ),
        (
            "subscription_data[metadata][idempotency_key]",
            idempotency_key.clone(),
        ),
        ("metadata[idempotency_key]", idempotency_key.clone()),
    ];

    let client = reqwest::Client::new();
    let response = client
        .post("https://api.stripe.com/v1/checkout/sessions")
        .header("Idempotency-Key", idempotency_key)
        .basic_auth(&stripe.secret_key, Some(""))
        .form(&form)
        .send()
        .await?
        .error_for_status()?
        .json::<CheckoutSessionResponse>()
        .await?;

    let checkout_url = response.url;

    let Some(checkout_url) = checkout_url else {
        return Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    };

    Ok(Redirect::to(checkout_url.as_str()).into_response())
}

async fn validate_idempotency_key(
    idempotency_key: &str,
    db: &SqlitePool,
    org_id: i64,
) -> Result<Option<String>, AppError> {
    let idempotency_key = Uuid::parse_str(idempotency_key)
        .ok()
        .map(|el| el.to_string());

    let Some(idempotency_key) = idempotency_key else {
        return Ok(None);
    };

    let sql = r#"
        SELECT EXISTS (SELECT 1 FROM checkouts_attempts WHERE idempotency_key = ? AND org_id = ?)
    "#;

    if !sqlx::query_scalar::<_, bool>(sql)
        .bind(&idempotency_key)
        .bind(org_id)
        .fetch_one(db)
        .await?
    {
        return Ok(None);
    }

    Ok(Some(idempotency_key))
}

async fn has_ongoing_subscription(db: &SqlitePool, org_id: i64) -> Result<bool, AppError> {
    let sql = r#"
        SELECT status
        FROM subscriptions
        WHERE org_id = ?
    "#;

    let Some(status) = sqlx::query_scalar::<_, String>(sql)
        .bind(org_id)
        .fetch_optional(db)
        .await?
    else {
        return Ok(false);
    };

    let status = SubscriptionStatus::parse(&status)
        .ok_or_else(|| anyhow::anyhow!("unknown subscription status in database: {status}"))?;

    let result = !matches!(
        status,
        SubscriptionStatus::Canceled | SubscriptionStatus::IncompleteExpired
    );

    Ok(result)
}

#[derive(sqlx::FromRow)]
#[allow(dead_code)]
pub struct Subscription {
    pub id: i64,
    pub org_id: i64,
    pub stripe_customer_id: String,
    pub stripe_subscription_id: String,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
    pub stripe_event_created_at: i64,
}

impl Subscription {
    pub fn created_date(&self) -> &str {
        self.created_at.get(..10).unwrap_or(&self.created_at)
    }
}

pub struct BillingView {
    pub plan: Plan,
    pub status: BillingStatus,
    pub subscription: Option<Subscription>,
    pub idempotency_key: Option<String>,
    pub can_upgrade: bool,
}

pub async fn get_billing_view(
    db: &SqlitePool,
    org_id: i64,
    stripe_configured: bool,
) -> Result<BillingView, AppError> {
    let subscription = get_valid_subscription(db, org_id).await?;
    let has_config = stripe_configured;

    if has_config && let Some(subscription) = subscription {
        let status = SubscriptionStatus::parse(&subscription.status)
            .ok_or_else(|| anyhow::anyhow!("unknown subscription status"))?;
        let status = BillingStatus::from_subscription_status(&status);
        let plan = status.plan();
        let (subscription, idempotency_key, can_upgrade) = if plan == Plan::Free {
            (None, Some(find_idempotency_key(db, org_id).await?), true)
        } else {
            (Some(subscription), None, false)
        };

        Ok(BillingView {
            plan,
            status,
            subscription,
            idempotency_key,
            can_upgrade,
        })
    } else if has_config {
        Ok(BillingView {
            plan: Plan::Free,
            status: BillingStatus::Free,
            subscription: None,
            idempotency_key: Some(find_idempotency_key(db, org_id).await?),
            can_upgrade: true,
        })
    } else {
        Ok(BillingView {
            plan: Plan::Free,
            status: BillingStatus::NotConfigured,
            subscription: None,
            idempotency_key: None,
            can_upgrade: false,
        })
    }
}

async fn find_idempotency_key(db: &SqlitePool, org_id: i64) -> Result<String, AppError> {
    let sql = r#"
        INSERT INTO checkouts_attempts (org_id, idempotency_key)
        VALUES (?, ?)
        ON CONFLICT (org_id) DO NOTHING
    "#;

    sqlx::query(sql)
        .bind(org_id)
        .bind(Uuid::new_v4().to_string())
        .execute(db)
        .await?;

    let sql = r#"
        SELECT idempotency_key
        FROM checkouts_attempts
        WHERE org_id = ?
    "#;

    let idempotency_key = sqlx::query_scalar::<_, String>(sql)
        .bind(org_id)
        .fetch_one(db)
        .await?;

    Ok(idempotency_key)
}

async fn get_valid_subscription(
    db: &SqlitePool,
    org_id: i64,
) -> Result<Option<Subscription>, AppError> {
    let sql = r#"
        SELECT id, org_id, stripe_customer_id, stripe_subscription_id, status, created_at, updated_at, stripe_event_created_at
        FROM subscriptions
        WHERE org_id = ?
    "#;
    let subscription = sqlx::query_as::<_, Subscription>(sql)
        .bind(org_id)
        .fetch_optional(db)
        .await?;
    let Some(subscription) = subscription else {
        return Ok(None);
    };
    let status = SubscriptionStatus::parse(subscription.status.as_str());
    let Some(status) = status else {
        return Ok(None);
    };
    if !matches!(
        status,
        SubscriptionStatus::Canceled
            | SubscriptionStatus::IncompleteExpired
            | SubscriptionStatus::Incomplete
    ) {
        Ok(Some(subscription))
    } else {
        Ok(None)
    }
}

pub async fn upsert_from_stripe(
    db: &SqlitePool,
    org_id: i64,
    customer_id: &str,
    subscription_id: &str,
    status: SubscriptionStatus,
    stripe_event_created_at: i64,
) -> Result<Option<Subscription>, AppError> {
    let sql = r#"
        INSERT INTO subscriptions (
            org_id,
            stripe_customer_id,
            stripe_subscription_id,
            status,
            stripe_event_created_at
        )
        VALUES (?, ?, ?, ?, ?)
        ON CONFLICT (org_id) DO UPDATE SET
            stripe_customer_id = excluded.stripe_customer_id,
            stripe_subscription_id = excluded.stripe_subscription_id,
            status = excluded.status,
            updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
            stripe_event_created_at = excluded.stripe_event_created_at
        WHERE excluded.stripe_event_created_at >= stripe_event_created_at
        RETURNING
            id,
            org_id,
            stripe_customer_id,
            stripe_subscription_id,
            status,
            created_at,
            updated_at,
            stripe_event_created_at
    "#;

    let result = sqlx::query_as::<_, Subscription>(sql)
        .bind(org_id)
        .bind(customer_id)
        .bind(subscription_id)
        .bind(status.as_str())
        .bind(stripe_event_created_at)
        .fetch_optional(db)
        .await?;

    Ok(result)
}

#[cfg(test)]
mod test {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    struct TestUpsertData {
        org_id: i64,
        customer_id: &'static str,
        subscription_id: &'static str,
        status: SubscriptionStatus,
        stripe_event_created_at: i64,
    }

    static TEST_UPSERT_DATA: &[TestUpsertData] = &[
        TestUpsertData {
            org_id: 1,
            customer_id: "2",
            subscription_id: "3",
            status: SubscriptionStatus::Active,
            stripe_event_created_at: 1000,
        },
        TestUpsertData {
            org_id: 2,
            customer_id: "5",
            subscription_id: "6",
            status: SubscriptionStatus::Canceled,
            stripe_event_created_at: 1000,
        },
        TestUpsertData {
            org_id: 1,
            customer_id: "8",
            subscription_id: "9",
            status: SubscriptionStatus::Unpaid,
            stripe_event_created_at: 1000,
        },
        TestUpsertData {
            org_id: 1,
            customer_id: "2",
            subscription_id: "9",
            status: SubscriptionStatus::Canceled,
            stripe_event_created_at: 1000,
        },
    ];

    #[tokio::test]
    async fn upserts_from_stripe() {
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();

        sqlx::query(
            r#"
              CREATE TABLE subscriptions (
                  id INTEGER PRIMARY KEY AUTOINCREMENT,
                  org_id INTEGER NOT NULL UNIQUE,
                  stripe_customer_id TEXT NOT NULL UNIQUE,
                  stripe_subscription_id TEXT NOT NULL UNIQUE,
                  status TEXT NOT NULL,
                  created_at TEXT NOT NULL DEFAULT 'now',
                  updated_at TEXT NOT NULL DEFAULT 'now',
                  stripe_event_created_at INTEGER NOT NULL DEFAULT 0
              )
              "#,
        )
        .execute(&db)
        .await
        .expect("Failed to create table");

        for test_case in TEST_UPSERT_DATA {
            let subscription = upsert_from_stripe(
                &db,
                test_case.org_id,
                test_case.customer_id,
                test_case.subscription_id,
                test_case.status,
                test_case.stripe_event_created_at,
            )
            .await
            .expect("Error upserting customer")
            .expect("Error upserting customer");

            assert_eq!(subscription.org_id, test_case.org_id);
            assert_eq!(subscription.stripe_customer_id, test_case.customer_id);
            assert_eq!(
                subscription.stripe_subscription_id,
                test_case.subscription_id
            );
            assert_eq!(subscription.status, test_case.status.as_str());
        }
    }

    struct TestSubscriptionData {
        org_id: i64,
        status: SubscriptionStatus,
        is_ongoing: bool,
    }

    static TEST_SUBSCRIPTION_DATA: &[TestSubscriptionData] = &[
        TestSubscriptionData {
            org_id: 1,
            status: SubscriptionStatus::Active,
            is_ongoing: true,
        },
        TestSubscriptionData {
            org_id: 2,
            status: SubscriptionStatus::Canceled,
            is_ongoing: false,
        },
        TestSubscriptionData {
            org_id: 3,
            status: SubscriptionStatus::IncompleteExpired,
            is_ongoing: false,
        },
        TestSubscriptionData {
            org_id: 4,
            status: SubscriptionStatus::Unpaid,
            is_ongoing: true,
        },
        TestSubscriptionData {
            org_id: 5,
            status: SubscriptionStatus::PastDue,
            is_ongoing: true,
        },
        TestSubscriptionData {
            org_id: 6,
            status: SubscriptionStatus::Incomplete,
            is_ongoing: true,
        },
        TestSubscriptionData {
            org_id: 7,
            status: SubscriptionStatus::Paused,
            is_ongoing: true,
        },
        TestSubscriptionData {
            org_id: 8,
            status: SubscriptionStatus::Trialing,
            is_ongoing: true,
        },
    ];

    //noinspection SqlInsertValues
    #[tokio::test]
    async fn ongoing_subscription() {
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();

        sqlx::query(
            r#"
              CREATE TABLE subscriptions (
                  org_id INTEGER NOT NULL UNIQUE,
                  status TEXT NOT NULL
              )
              "#,
        )
        .execute(&db)
        .await
        .expect("Failed to create table");

        for test_data in TEST_SUBSCRIPTION_DATA {
            sqlx::query(
                r#"
              INSERT INTO subscriptions (org_id, status) VALUES (?, ?)
              "#,
            )
            .bind(test_data.org_id)
            .bind(test_data.status.as_str())
            .execute(&db)
            .await
            .expect("Failed to insert");

            assert_eq!(
                test_data.is_ongoing,
                has_ongoing_subscription(&db, test_data.org_id)
                    .await
                    .expect("failed querying")
            )
        }

        assert!(
            !has_ongoing_subscription(&db, 9)
                .await
                .expect("failed querying")
        );

        sqlx::query("INSERT INTO subscriptions (org_id, status) VALUES (9, 'invalid')")
            .execute(&db)
            .await
            .expect("Failed to insert invalid status");
        assert!(has_ongoing_subscription(&db, 9).await.is_err());
    }

    #[tokio::test]
    async fn find_idempotency() {
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();

        sqlx::query(
            r#"
            CREATE TABLE checkouts_attempts (
                    org_id          INTEGER NOT NULL,
                    idempotency_key TEXT    NOT NULL UNIQUE
                );
            CREATE UNIQUE INDEX idx_checkouts_attempts_org_id ON checkouts_attempts (org_id);
            INSERT INTO checkouts_attempts (org_id, idempotency_key) VALUES (1, 'Foo')
        "#,
        )
        .execute(&db)
        .await
        .expect("Failed to create table");

        let key = find_idempotency_key(&db, 1).await.unwrap();
        assert_eq!("Foo", key);
        assert_eq!(key, find_idempotency_key(&db, 1).await.unwrap());

        let key = find_idempotency_key(&db, 2).await.unwrap();
        assert!(Uuid::parse_str(&key).is_ok());
        assert_eq!(key, find_idempotency_key(&db, 2).await.unwrap());
    }

    #[tokio::test]
    async fn validate_idempotency() {
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();

        let key = Uuid::new_v4().to_string();

        sqlx::query(
            r#"
            CREATE TABLE checkouts_attempts (
                    org_id          INTEGER NOT NULL,
                    idempotency_key TEXT    NOT NULL UNIQUE
                );
            CREATE UNIQUE INDEX idx_checkouts_attempts_org_id ON checkouts_attempts (org_id);
            INSERT INTO checkouts_attempts (org_id, idempotency_key) VALUES (1, ?)
        "#,
        )
        .bind(&key)
        .execute(&db)
        .await
        .expect("Failed to create table");

        assert_eq!(
            key,
            validate_idempotency_key(&key, &db, 1)
                .await
                .unwrap()
                .unwrap()
        );
        assert!(
            validate_idempotency_key(&key, &db, 2)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            validate_idempotency_key("foo", &db, 1)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            validate_idempotency_key(&Uuid::new_v4().to_string(), &db, 1)
                .await
                .unwrap()
                .is_none()
        );
    }
}
