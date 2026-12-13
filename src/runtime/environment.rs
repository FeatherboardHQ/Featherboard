use std::env;

#[derive(Clone)]
pub struct Environment {
    pub database_url: String,
    pub port: u16,
    pub public_url: Option<String>,
    pub smtp: Option<SmtpConfig>,
    pub stripe: Option<StripeConfig>,
    pub allow_org_creation: bool,
}

impl Environment {
    pub fn load() -> Result<Environment, ConfigError> {
        let database_url = env::var("DATABASE_URL")
            .unwrap_or_else(|_| "sqlite:featherboard.db?mode=rwc".to_string());

        let port = env::var("PORT")
            .ok()
            .and_then(|port| port.parse().ok())
            .unwrap_or(3000);

        let public_url = env::var("PUBLIC_URL")
            .ok()
            .map(|url| url.trim().trim_end_matches('/').to_string())
            .filter(|url| !url.is_empty());

        let smtp = SmtpConfig::load()?;
        let stripe = StripeConfig::load()?;

        if smtp.is_some() && public_url.is_none() {
            panic!("configuration error, you need to have public URL in order to use SMTP")
        }

        if stripe.is_some() && public_url.is_none() {
            panic!("configuration error, you need to have public URL in order to use Stripe")
        }

        let allow_org_creation: bool =
            parse_allow_org_creation(env::var("ALLOW_ORG_CREATION").ok().as_deref());

        Ok(Self {
            database_url,
            port,
            public_url,
            smtp,
            stripe,
            allow_org_creation,
        })
    }
}

fn parse_allow_org_creation(value: Option<&str>) -> bool {
    value
        .map(str::trim)
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
}

#[derive(Clone)]
pub struct SmtpConfig {
    pub sender: String,
    pub password: String,
    pub smtp: String,
    pub port: u16,
}

#[derive(Clone)]
pub struct StripeConfig {
    pub secret_key: String,
    pub price_id: String,
    pub webhook_secret: String,
}

impl StripeConfig {
    fn load() -> Result<Option<Self>, ConfigError> {
        let configured = [
            "STRIPE_SECRET_KEY",
            "STRIPE_PRICE_ID",
            "STRIPE_WEBHOOK_SECRET",
        ]
        .iter()
        .any(|name| env::var_os(name).is_some());

        if !configured {
            return Ok(None);
        }

        Ok(Some(Self {
            secret_key: required_env("STRIPE_SECRET_KEY")?,
            price_id: required_env("STRIPE_PRICE_ID")?,
            webhook_secret: required_env("STRIPE_WEBHOOK_SECRET")?,
        }))
    }
}

impl SmtpConfig {
    fn load() -> Result<Option<Self>, ConfigError> {
        let configured = ["SMTP_USER", "SMTP_PASSWORD", "SMTP_ADDRESS", "SMTP_PORT"]
            .iter()
            .any(|name| env::var_os(name).is_some());

        if !configured {
            return Ok(None);
        }

        Ok(Some(Self {
            sender: required_env("SMTP_USER")?,
            password: required_env("SMTP_PASSWORD")?,
            smtp: required_env("SMTP_ADDRESS")?,
            port: required_env("SMTP_PORT")?
                .parse::<u16>()
                .map_err(|_| ConfigError::InvalidPort("SMTP_PORT".to_string()))?,
        }))
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Missing(String),
    Empty(String),
    InvalidPort(String),
}

fn required_env(name: &str) -> Result<String, ConfigError> {
    let value = env::var(name).map_err(|_| ConfigError::Missing(name.to_string()))?;

    let value = value.trim().to_string();

    if value.is_empty() {
        return Err(ConfigError::Empty(name.to_string()));
    }

    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::{
        ConfigError, Environment, SmtpConfig, StripeConfig, parse_allow_org_creation, required_env,
    };
    use std::env;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn with_clean_environment<T>(test: impl FnOnce() -> T) -> T {
        let _guard = ENV_LOCK.lock().unwrap();
        let names = [
            "DATABASE_URL",
            "PORT",
            "PUBLIC_URL",
            "ALLOW_ORG_CREATION",
            "SMTP_USER",
            "SMTP_PASSWORD",
            "SMTP_ADDRESS",
            "SMTP_PORT",
            "STRIPE_SECRET_KEY",
            "STRIPE_PRICE_ID",
            "STRIPE_WEBHOOK_SECRET",
        ];
        let previous: Vec<(&str, Option<String>)> = names
            .iter()
            .map(|name| (*name, env::var(name).ok()))
            .collect();

        for name in names {
            // Environment mutation is synchronized by ENV_LOCK for the test process.
            unsafe { env::remove_var(name) };
        }

        let result = test();

        for (name, value) in previous {
            match value {
                Some(value) => unsafe { env::set_var(name, value) },
                None => unsafe { env::remove_var(name) },
            }
        }

        result
    }

    #[test]
    fn organization_creation_is_disabled_by_default() {
        assert!(!parse_allow_org_creation(None));
        assert!(!parse_allow_org_creation(Some("false")));
        assert!(!parse_allow_org_creation(Some("anything")));
    }

    #[test]
    fn organization_creation_accepts_true_case_insensitively() {
        assert!(parse_allow_org_creation(Some("true")));
        assert!(parse_allow_org_creation(Some("TRUE")));
        assert!(parse_allow_org_creation(Some(" True ")));
    }

    #[test]
    fn required_environment_values_are_trimmed_and_validated() {
        with_clean_environment(|| {
            assert!(matches!(
                required_env("MISSING_ENV"),
                Err(ConfigError::Missing(name)) if name == "MISSING_ENV"
            ));

            unsafe { env::set_var("EMPTY_ENV", "  ") };
            assert!(matches!(
                required_env("EMPTY_ENV"),
                Err(ConfigError::Empty(name)) if name == "EMPTY_ENV"
            ));

            unsafe { env::set_var("VALUE_ENV", "  value  ") };
            assert_eq!(required_env("VALUE_ENV").unwrap(), "value");
        });
    }

    #[test]
    fn smtp_configuration_handles_disabled_partial_valid_and_invalid_values() {
        with_clean_environment(|| {
            assert!(SmtpConfig::load().unwrap().is_none());

            unsafe { env::set_var("SMTP_USER", "smtp-user") };
            assert!(matches!(
                SmtpConfig::load(),
                Err(ConfigError::Missing(name)) if name == "SMTP_PASSWORD"
            ));

            unsafe {
                env::set_var("SMTP_PASSWORD", "password");
                env::set_var("SMTP_ADDRESS", "mail.example.com");
                env::set_var("SMTP_PORT", "not-a-port");
            }
            assert!(matches!(
                SmtpConfig::load(),
                Err(ConfigError::InvalidPort(name)) if name == "SMTP_PORT"
            ));

            unsafe { env::set_var("SMTP_PORT", "587") };
            let smtp = SmtpConfig::load().unwrap().unwrap();
            assert_eq!(smtp.sender, "smtp-user");
            assert_eq!(smtp.password, "password");
            assert_eq!(smtp.smtp, "mail.example.com");
            assert_eq!(smtp.port, 587);
        });
    }

    #[test]
    fn stripe_configuration_handles_disabled_partial_and_valid_values() {
        with_clean_environment(|| {
            assert!(StripeConfig::load().unwrap().is_none());

            unsafe { env::set_var("STRIPE_SECRET_KEY", "secret") };
            assert!(matches!(
                StripeConfig::load(),
                Err(ConfigError::Missing(name)) if name == "STRIPE_PRICE_ID"
            ));

            unsafe {
                env::set_var("STRIPE_PRICE_ID", "price");
                env::set_var("STRIPE_WEBHOOK_SECRET", "webhook");
            }
            let stripe = StripeConfig::load().unwrap().unwrap();
            assert_eq!(stripe.secret_key, "secret");
            assert_eq!(stripe.price_id, "price");
            assert_eq!(stripe.webhook_secret, "webhook");
        });
    }

    #[test]
    fn environment_loads_defaults_and_normalizes_public_url() {
        with_clean_environment(|| {
            unsafe {
                env::set_var("PUBLIC_URL", " https://example.com/// ");
                env::set_var("PORT", "3100");
                env::set_var("DATABASE_URL", "sqlite:test.db");
                env::set_var("ALLOW_ORG_CREATION", " TRUE ");
            }

            let environment = Environment::load().unwrap();
            assert_eq!(environment.database_url, "sqlite:test.db");
            assert_eq!(environment.port, 3100);
            assert_eq!(
                environment.public_url.as_deref(),
                Some("https://example.com")
            );
            assert!(environment.smtp.is_none());
            assert!(environment.stripe.is_none());
            assert!(environment.allow_org_creation);
        });
    }

    #[test]
    fn environment_rejects_enabled_integrations_without_public_url() {
        with_clean_environment(|| {
            unsafe {
                env::set_var("SMTP_USER", "sender@example.com");
                env::set_var("SMTP_PASSWORD", "password");
                env::set_var("SMTP_ADDRESS", "mail.example.com");
                env::set_var("SMTP_PORT", "587");
            }
            let smtp_result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Environment::load()));
            assert!(smtp_result.is_err());
        });

        with_clean_environment(|| {
            unsafe {
                env::set_var("STRIPE_SECRET_KEY", "secret");
                env::set_var("STRIPE_PRICE_ID", "price");
                env::set_var("STRIPE_WEBHOOK_SECRET", "webhook");
            }
            let stripe_result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Environment::load()));
            assert!(stripe_result.is_err());
        });
    }
}
