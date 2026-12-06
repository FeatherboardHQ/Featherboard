use featherboard::email::Mailer;
use featherboard::environment::{Environment, StripeConfig};
use featherboard::error::AppError;
use featherboard::server::build_app;
use lettre::Message;
use std::sync::Arc;

#[tokio::main]
async fn main() {
    let default_email_file = std::env::temp_dir().join("featherboard-e2e-email.eml");
    let email_file = std::env::var("E2E_EMAIL_FILE")
        .unwrap_or_else(|_| default_email_file.to_string_lossy().into_owned());
    let _ = std::fs::remove_file(&email_file);

    let default_database_file = std::env::temp_dir().join("featherboard-e2e.db");
    let database_file = std::env::var("E2E_DATABASE_FILE")
        .unwrap_or_else(|_| default_database_file.to_string_lossy().into_owned());
    let port = std::env::var("E2E_PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(3101);
    let public_url =
        std::env::var("PUBLIC_URL").unwrap_or_else(|_| format!("http://127.0.0.1:{port}"));

    let _ = std::fs::remove_file(&database_file);
    let _ = std::fs::remove_file(format!("{database_file}-shm"));
    let _ = std::fs::remove_file(format!("{database_file}-wal"));

    let stripe = match (
        std::env::var("STRIPE_SECRET_KEY").ok(),
        std::env::var("STRIPE_PRICE_ID").ok(),
        std::env::var("STRIPE_WEBHOOK_SECRET").ok(),
    ) {
        (Some(secret_key), Some(price_id), Some(webhook_secret)) => Some(StripeConfig {
            secret_key,
            price_id,
            webhook_secret,
        }),
        (None, None, None) => None,
        _ => panic!(
            "Stripe E2E requires STRIPE_SECRET_KEY, STRIPE_PRICE_ID, and STRIPE_WEBHOOK_SECRET"
        ),
    };

    let environment = Environment {
        database_url: format!("sqlite:{database_file}?mode=rwc"),
        port,
        public_url: Some(public_url),
        smtp: None,
        stripe,
        allow_org_creation: true,
    };

    let email_client: Option<Arc<dyn Mailer + Send + Sync>> =
        Some(Arc::new(FakeMailer { path: email_file }));

    build_app(environment, email_client).await;
}

struct FakeMailer {
    path: String,
}

impl Mailer for FakeMailer {
    fn sender(&self) -> &str {
        "e2e@example.com"
    }

    fn send(&self, message: &Message) -> Result<(), AppError> {
        std::fs::write(&self.path, message.formatted())?;
        Ok(())
    }
}
