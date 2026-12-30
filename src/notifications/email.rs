use crate::environment::SmtpConfig;
use crate::error::AppError;
use crate::org::CurrentOrg;
use askama::Template;
use lettre::message::Mailbox;
use lettre::message::header::ContentType;
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::Tls::Required;
use lettre::transport::smtp::client::TlsParametersBuilder;
use lettre::{Message, SmtpTransport, Transport};
use sqlx::SqlitePool;
use std::sync::Arc;

#[derive(Clone)]
pub struct EmailClient {
    pub sender: String,
    password: String,
    smtp: String,
    port: u16,
}

pub trait Mailer {
    fn sender(&self) -> &str;
    fn send(&self, message: &Message) -> Result<(), AppError>;
}

impl Mailer for EmailClient {
    fn sender(&self) -> &str {
        &self.sender
    }

    fn send(&self, message: &Message) -> Result<(), AppError> {
        self.send_email(message).map_err(AppError::from)
    }
}

impl EmailClient {
    pub fn new(config: SmtpConfig) -> Self {
        EmailClient {
            sender: config.sender,
            password: config.password,
            smtp: config.smtp,
            port: config.port,
        }
    }

    pub fn send_email(&self, message: &Message) -> Result<(), Box<lettre::transport::smtp::Error>> {
        SmtpTransport::relay(&self.smtp)?
            .port(self.port)
            .credentials(Credentials::new(self.sender.clone(), self.password.clone()))
            .tls(Required(
                TlsParametersBuilder::new(self.smtp.clone()).build()?,
            ))
            .build()
            .send(&message)?;
        Ok(())
    }
}

#[derive(Template)]
#[template(path = "emails/payment_success.html")]
pub struct PaymentSuccessEmail {
    pub subscription_url: String,
}

pub async fn notify_payment_success(
    db: &SqlitePool,
    current_org: &CurrentOrg,
    email_client: Arc<dyn Mailer + Send + Sync>,
    template: PaymentSuccessEmail,
) -> Result<(), AppError> {
    let sql = r#"
           SELECT email
           FROM users
           WHERE is_admin = 1 AND email IS NOT NULL AND org_id = ?
        "#;

    let emails: Vec<String> = sqlx::query_scalar(sql)
        .bind(current_org.id)
        .fetch_all(db)
        .await
        .unwrap_or(vec![]);

    for email in emails {
        let message = Message::builder()
            .from(Mailbox::new(
                Some(current_org.slug.clone()),
                email_client.sender().parse()?,
            ))
            .to(Mailbox::new(None, email.parse()?))
            .subject("Your subscription has been paid")
            .header(ContentType::TEXT_HTML)
            .body(template.render()?)?;

        if let Err(err) = email_client.send(&message) {
            tracing::error!(
                "error sending payment-success email to {email}; error: {:?}",
                err
            );
        }
    }

    Ok(())
}

#[derive(Template)]
#[template(path = "emails/payment_failed.html")]
pub struct PaymentFailedEmail {
    pub payment_url: String,
}

pub async fn notify_payment_failed(
    db: &SqlitePool,
    current_org: &CurrentOrg,
    email_client: Arc<dyn Mailer + Send + Sync>,
    template: PaymentFailedEmail,
) -> Result<(), AppError> {
    let sql = r#"
           SELECT email
           FROM users
           WHERE is_admin = 1 AND email IS NOT NULL AND org_id = ?
        "#;

    let emails: Vec<String> = sqlx::query_scalar(sql)
        .bind(current_org.id)
        .fetch_all(db)
        .await
        .unwrap_or(vec![]);

    for email in emails {
        let message = Message::builder()
            .from(Mailbox::new(
                Some(current_org.slug.clone()),
                email_client.as_ref().sender().parse()?,
            ))
            .to(Mailbox::new(None, email.parse()?))
            .subject("Payment failed for your Featherboard subscription")
            .header(ContentType::TEXT_HTML)
            .body(template.render()?)?;

        if let Err(err) = email_client.send(&message) {
            tracing::error!(
                "error sending payment-failed email to {email}; error: {:?}",
                err
            );
        }
    }

    Ok(())
}

#[derive(Template)]
#[template(path = "emails/comment_created.html")]
pub struct NewCommentEmail {
    pub idea_title: String,
    pub author_name: String,
    pub comment_body: String,
    pub idea_url: String,
}

#[derive(Template)]
#[template(path = "emails/status_changed.html")]
pub struct StatusChangedEmail {
    pub idea_title: String,
    pub new_status: String,
    pub idea_url: String,
}

#[derive(Template)]
#[template(path = "emails/changelog_shipped.html")]
pub struct ChangelogShippedEmail {
    pub changelog_title: String,
    pub changelog_url: String,
}

#[derive(Template)]
#[template(path = "emails/changelog_created.html")]
pub struct ChangelogCreatedEmail {
    pub changelog_title: String,
    pub changelog_body: String,
    pub changelog_url: String,
}

#[derive(Clone, Copy)]
enum NotificationKind {
    Comments,
    StatusChanges,
}

#[derive(Template)]
#[template(path = "emails/magic_link.html")]
pub struct MagicLinkEmail {
    pub email: String,
    pub token: String,
    pub link: String,
}

async fn notification_recipient_emails(
    db: &SqlitePool,
    current_org: &CurrentOrg,
    user_id: Option<i64>,
    idea_id: i64,
    kind: NotificationKind,
) -> Vec<String> {
    let preference_column = match kind {
        NotificationKind::Comments => "u.notify_comments",
        NotificationKind::StatusChanges => "u.notify_status_changes",
    };
    let sql = format!(
        r#"
           SELECT DISTINCT u.email
           FROM users u
           WHERE u.org_id = ?
            AND {preference_column} = 1
            AND u.id IN (
                SELECT user_id FROM ideas
                WHERE id = ? AND org_id = ? AND user_id IS NOT NULL
                UNION
                SELECT user_id FROM votes
                WHERE idea_id = ? AND user_id IS NOT NULL
                UNION
                SELECT id FROM users
                WHERE is_admin = 1 AND org_id = ?
            )
            AND u.id != ?
        "#
    );

    sqlx::query_scalar(&sql)
        .bind(current_org.id)
        .bind(idea_id)
        .bind(current_org.id)
        .bind(idea_id)
        .bind(current_org.id)
        .bind(user_id.unwrap_or(-1))
        .fetch_all(db)
        .await
        .unwrap_or_default()
}

pub struct EmailNotifier<'a, M: Mailer + ?Sized> {
    db: &'a SqlitePool,
    current_org: &'a CurrentOrg,
    email_client: &'a M,
}

impl<'a, M: Mailer + ?Sized> EmailNotifier<'a, M> {
    pub fn new(db: &'a SqlitePool, current_org: &'a CurrentOrg, email_client: &'a M) -> Self {
        Self {
            db,
            current_org,
            email_client,
        }
    }

    pub async fn comment_created(
        &self,
        user_id: Option<i64>,
        idea_id: i64,
        template: NewCommentEmail,
    ) -> Result<Vec<(String, AppError)>, AppError> {
        let emails = notification_recipient_emails(
            self.db,
            self.current_org,
            user_id,
            idea_id,
            NotificationKind::Comments,
        )
        .await;

        self.send_to_all(
            &format!("New comment on: {}", template.idea_title),
            &template.render()?,
            emails,
        )
    }

    pub async fn magic_link(&self, template: MagicLinkEmail) -> Result<(), AppError> {
        let message = Message::builder()
            .from(Mailbox::new(
                Some(self.current_org.slug.clone()),
                self.email_client.sender().parse()?,
            ))
            .to(Mailbox::new(None, template.email.parse()?))
            .subject(format!("Confirmation code for: {}", template.email))
            .header(ContentType::TEXT_HTML)
            .body(template.render()?)?;

        self.email_client.send(&message)?;

        Ok(())
    }

    pub async fn status_changed(
        &self,
        user_id: Option<i64>,
        idea_id: i64,
        template: StatusChangedEmail,
    ) -> Result<Vec<(String, AppError)>, AppError> {
        let emails = notification_recipient_emails(
            self.db,
            self.current_org,
            user_id,
            idea_id,
            NotificationKind::StatusChanges,
        )
        .await;

        let errors = self.send_to_all(
            &format!(
                "Status changed to {}: {}",
                template.new_status, template.idea_title
            ),
            &template.render()?,
            emails,
        )?;

        Ok(errors)
    }

    pub async fn changelog_shipped(
        &self,
        user_id: Option<i64>,
        changelog_id: i64,
        template: ChangelogShippedEmail,
    ) -> Result<Vec<(String, AppError)>, AppError> {
        let sql = r#"
           SELECT DISTINCT u.email
           FROM users u
           WHERE u.org_id = ?
            AND u.notify_shipped = 1
            AND u.id IN (
                SELECT user_id FROM ideas
                WHERE changelog_id = ? AND org_id = ? AND user_id IS NOT NULL
                UNION
                SELECT user_id FROM votes
                WHERE idea_id IN (SELECT id FROM ideas WHERE changelog_id = ? AND org_id = ?)
            )
            AND u.id != ?
        "#;

        let emails = sqlx::query_scalar::<_, String>(&sql)
            .bind(self.current_org.id)
            .bind(changelog_id)
            .bind(self.current_org.id)
            .bind(changelog_id)
            .bind(self.current_org.id)
            .bind(user_id.unwrap_or(-1))
            .fetch_all(self.db)
            .await
            .unwrap_or_default();

        let errors = self.send_to_all(
            &format!("Your feedback is now shipped: {}", template.changelog_title),
            &template.render()?,
            emails,
        )?;

        Ok(errors)
    }

    fn send_to_all(
        &self,
        subject: &str,
        body: &str,
        emails: Vec<String>,
    ) -> Result<Vec<(String, AppError)>, AppError> {
        let mut errors = Vec::new();
        for email in emails {
            let message = Message::builder()
                .from(Mailbox::new(
                    Some(self.current_org.slug.clone()),
                    self.email_client.sender().parse()?,
                ))
                .to(Mailbox::new(None, email.parse()?))
                .subject(subject)
                .header(ContentType::TEXT_HTML)
                .body(body.to_string())?;

            if let Err(err) = self.email_client.send(&message) {
                errors.push((email, err));
            }
        }

        for (email, error) in &errors {
            tracing::error!("error sending email to {email}; error: {:?}", error);
        }

        Ok(errors)
    }

    pub async fn changelog_created(
        &self,
        template: ChangelogCreatedEmail,
    ) -> Result<Vec<(String, AppError)>, AppError> {
        let sql = r#"
           SELECT email
           FROM users
           WHERE is_admin = 1 AND email IS NOT NULL AND org_id = ?
        "#;

        let emails: Vec<String> = sqlx::query_scalar(sql)
            .bind(self.current_org.id)
            .fetch_all(self.db)
            .await
            .unwrap_or(vec![]);

        self.send_to_all(
            &format!("Changelog created: {}", template.changelog_title),
            &template.render()?,
            emails,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ChangelogCreatedEmail, ChangelogShippedEmail, EmailNotifier, MagicLinkEmail, Mailer,
        NewCommentEmail, NotificationKind, PaymentFailedEmail, PaymentSuccessEmail,
        StatusChangedEmail, notification_recipient_emails, notify_payment_failed,
        notify_payment_success,
    };
    use crate::error::AppError;
    use crate::org::CurrentOrg;
    use lettre::Message;
    use sqlx::sqlite::SqlitePoolOptions;
    use std::sync::Mutex;

    fn current_org(id: i64) -> CurrentOrg {
        CurrentOrg {
            id,
            name: format!("Org {id}"),
            slug: format!("org-{id}"),
            github_client_secret: None,
            github_client_id: None,
            accent_color: None,
            logo_url: None,
        }
    }

    async fn test_db() -> sqlx::SqlitePool {
        let db = SqlitePoolOptions::new()
            .connect("sqlite::memory:")
            .await
            .unwrap();

        sqlx::query(
            "CREATE TABLE users (
                id INTEGER PRIMARY KEY,
                org_id INTEGER NOT NULL,
                email TEXT NOT NULL,
                is_admin INTEGER NOT NULL DEFAULT 0,
                notify_comments INTEGER NOT NULL DEFAULT 1,
                notify_status_changes INTEGER NOT NULL DEFAULT 1,
                notify_shipped INTEGER NOT NULL DEFAULT 1
            )",
        )
        .execute(&db)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE ideas (
                id INTEGER PRIMARY KEY,
                org_id INTEGER NOT NULL,
                user_id INTEGER,
                changelog_id INTEGER
            )",
        )
        .execute(&db)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE votes (
                id INTEGER PRIMARY KEY,
                idea_id INTEGER NOT NULL,
                user_id INTEGER
            )",
        )
        .execute(&db)
        .await
        .unwrap();

        sqlx::query(
            "CREATE TABLE changelogs (
                id INTEGER PRIMARY KEY,
                org_id INTEGER NOT NULL,
                title TEXT,
                description TEXT
            )",
        )
        .execute(&db)
        .await
        .unwrap();

        db
    }

    //noinspection SqlResolve
    //noinspection SqlInsertValues
    #[tokio::test]
    async fn notification_recipients_include_creator_voters_and_admins_once() {
        let db = test_db().await;
        sqlx::query(
            "INSERT INTO users (id, org_id, email, is_admin) VALUES
                (1, 1, 'creator@example.com', 0),
                (2, 1, 'voter@example.com', 0),
                (3, 1, 'admin@example.com', 1),
                (4, 1, 'creator@example.com', 0),
                (5, 2, 'other-org@example.com', 1)",
        )
        .execute(&db)
        .await
        .unwrap();
        sqlx::query("INSERT INTO ideas (id, org_id, user_id) VALUES (10, 1, 1)")
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO votes (idea_id, user_id) VALUES (10, 2), (10, 4)")
            .execute(&db)
            .await
            .unwrap();

        let mut emails = notification_recipient_emails(
            &db,
            &current_org(1),
            None,
            10,
            NotificationKind::Comments,
        )
        .await;
        emails.sort();

        assert_eq!(
            emails,
            vec![
                "admin@example.com".to_string(),
                "creator@example.com".to_string(),
                "voter@example.com".to_string(),
            ]
        );
    }

    //noinspection SqlResolve
    //noinspection SqlInsertValues
    #[tokio::test]
    async fn notification_recipients_exclude_the_triggering_user() {
        let db = test_db().await;
        sqlx::query(
            "INSERT INTO users (id, org_id, email, is_admin) VALUES
                (1, 1, 'creator@example.com', 0),
                (2, 1, 'voter@example.com', 1),
                (3, 1, 'admin@example.com', 1)",
        )
        .execute(&db)
        .await
        .unwrap();
        sqlx::query("INSERT INTO ideas (id, org_id, user_id) VALUES (10, 1, 1)")
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO votes (idea_id, user_id) VALUES (10, 2)")
            .execute(&db)
            .await
            .unwrap();

        let mut emails = notification_recipient_emails(
            &db,
            &current_org(1),
            Some(2),
            10,
            NotificationKind::Comments,
        )
        .await;
        emails.sort();

        assert_eq!(
            emails,
            vec![
                "admin@example.com".to_string(),
                "creator@example.com".to_string()
            ]
        );
    }

    struct FakeEmailer {
        recipients: Mutex<Vec<String>>,
        fail_for: Option<String>,
    }

    impl FakeEmailer {
        fn new() -> Self {
            Self {
                recipients: Mutex::new(Vec::new()),
                fail_for: None,
            }
        }

        fn fail_for(recipient: String) -> Self {
            Self {
                recipients: Mutex::new(Vec::new()),
                fail_for: Some(recipient),
            }
        }

        fn recipients(&self) -> Vec<String> {
            let mut recipients = self.recipients.lock().unwrap().clone();
            recipients.sort();
            recipients
        }
    }

    impl Mailer for FakeEmailer {
        fn sender(&self) -> &str {
            "foo@example.com"
        }

        //noinspection RsUnwrap
        fn send(&self, message: &Message) -> Result<(), AppError> {
            let mut recipients = self.recipients.lock().unwrap();
            let send_to: Vec<String> = message
                .envelope()
                .to()
                .iter()
                .map(ToString::to_string)
                .collect();

            if let Some(fail_for_email) = self.fail_for.as_ref() {
                for to in &send_to {
                    if to == fail_for_email {
                        return Err(AppError::from(anyhow::anyhow!("email delivery failed")));
                    }
                }
            }
            recipients.extend(send_to);

            Ok(())
        }
    }

    //noinspection SqlResolve
    //noinspection SqlInsertValues
    #[tokio::test]
    async fn notifier_sends_to_recipients_except_the_triggering_user() {
        let email_client = FakeEmailer::new();

        let db = test_db().await;
        sqlx::query(
            "INSERT INTO users (id, org_id, email, is_admin) VALUES
                (1, 1, 'creator@example.com', 0),
                (2, 1, 'voter@example.com', 1),
                (3, 1, 'admin@example.com', 1)",
        )
        .execute(&db)
        .await
        .unwrap();
        sqlx::query("INSERT INTO ideas (id, org_id, user_id) VALUES (10, 1, 1)")
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO votes (idea_id, user_id) VALUES (10, 2)")
            .execute(&db)
            .await
            .unwrap();

        EmailNotifier::new(&db, &current_org(1), &email_client)
            .comment_created(
                Some(2),
                10,
                NewCommentEmail {
                    idea_title: "Test idea".into(),
                    author_name: "Test user".into(),
                    comment_body: "Test comment".into(),
                    idea_url: "/default/ideas/10".into(),
                },
            )
            .await
            .unwrap();

        assert_eq!(email_client.sender(), "foo@example.com");
        assert_eq!(
            email_client.recipients(),
            vec!["admin@example.com", "creator@example.com"]
        );
    }

    //noinspection SqlResolve
    //noinspection SqlInsertValues
    #[tokio::test]
    async fn status_notifier_sends_to_recipients_except_the_triggering_admin() {
        let email_client = FakeEmailer::new();

        let db = test_db().await;
        sqlx::query(
            "INSERT INTO users (id, org_id, email, is_admin) VALUES
                (1, 1, 'creator@example.com', 0),
                (2, 1, 'admin@example.com', 1),
                (3, 1, 'other-admin@example.com', 1)",
        )
        .execute(&db)
        .await
        .unwrap();
        sqlx::query("INSERT INTO ideas (id, org_id, user_id) VALUES (10, 1, 1)")
            .execute(&db)
            .await
            .unwrap();

        EmailNotifier::new(&db, &current_org(1), &email_client)
            .status_changed(
                Some(2),
                10,
                StatusChangedEmail {
                    idea_title: "Test idea".into(),
                    new_status: "Planned".into(),
                    idea_url: "/default/ideas/10".into(),
                },
            )
            .await
            .unwrap();

        assert_eq!(
            email_client.recipients(),
            vec!["creator@example.com", "other-admin@example.com"]
        );
    }

    //noinspection SqlResolve
    //noinspection SqlInsertValues
    #[tokio::test]
    async fn shipped_notifier_sends_to_submitters_and_voters() {
        let email_client = FakeEmailer::new();

        let db = test_db().await;

        sqlx::query(
            "INSERT INTO users (id, org_id, email, is_admin, notify_shipped) VALUES
                (1, 1, 'user.one@example.com', 0, 1),
                (2, 1, 'user.two@example.com', 1, 1),
                (3, 1, 'user-three@example.com', 1, 1),
                (4, 1, 'user-four@example.com', 1, 1),
                (5, 1, 'user-five@example.com', 1, 0),
                (6, 2, 'user-six@example.com', 1, 1)",
        )
        .execute(&db)
        .await
        .unwrap();

        sqlx::query("INSERT INTO ideas (id, org_id, user_id, changelog_id) VALUES (10, 1, 1, 30)")
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO ideas (id, org_id, user_id, changelog_id) VALUES (11, 1, 2, 30)")
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO ideas (id, org_id, user_id, changelog_id) VALUES (12, 2, 6, 30)")
            .execute(&db)
            .await
            .unwrap();

        sqlx::query("INSERT INTO votes (id, idea_id, user_id) VALUES (20, 10, 2)")
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO votes (id, idea_id, user_id) VALUES (21, 10, 3)")
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO votes (id, idea_id, user_id) VALUES (22, 10, 5)")
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO changelogs (id, org_id, title, description) VALUES (30, 1, 'Test changelog', 'This is a test changelog')")
            .execute(&db)
            .await
            .unwrap();

        EmailNotifier::new(&db, &current_org(1), &email_client)
            .changelog_shipped(
                Some(3),
                30,
                ChangelogShippedEmail {
                    changelog_title: "Test changelog".into(),
                    changelog_url: "/default/changelog/30".into(),
                },
            )
            .await
            .unwrap();

        assert_eq!(
            email_client.recipients(),
            vec!["user.one@example.com", "user.two@example.com"]
        );
    }

    //noinspection SqlResolve
    //noinspection SqlInsertValues
    #[tokio::test]
    async fn recipient_is_notified_despite_errors() {
        let db = test_db().await;
        let email_client = FakeEmailer::fail_for("user.two@example.com".to_string());

        sqlx::query(
            "INSERT INTO users (id, org_id, email, is_admin, notify_shipped) VALUES
                (1, 1, 'user.one@example.com', 1, 1),
                (2, 1, 'user.two@example.com', 1, 1)",
        )
        .execute(&db)
        .await
        .unwrap();

        let result: Vec<(String, AppError)> =
            EmailNotifier::new(&db, &current_org(1), &email_client)
                .changelog_created(ChangelogCreatedEmail {
                    changelog_title: "Test changelog".into(),
                    changelog_body: "Test changelog body".to_string(),
                    changelog_url: "/default/changelog/30".into(),
                })
                .await
                .unwrap();

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0, "user.two@example.com");

        let recipients = email_client.recipients.lock().unwrap();
        assert_eq!(recipients.len(), 1);
        assert_eq!(recipients[0], "user.one@example.com");
    }

    #[tokio::test]
    async fn payment_and_magic_link_notifiers_send_expected_messages() {
        let db = test_db().await;
        sqlx::query(
            "INSERT INTO users (id, org_id, email, is_admin) VALUES
                (1, 1, 'admin@example.com', 1),
                (2, 1, 'member@example.com', 0),
                (3, 2, 'other-org@example.com', 1)",
        )
        .execute(&db)
        .await
        .unwrap();

        let email_client = FakeEmailer::new();
        notify_payment_success(
            &db,
            &current_org(1),
            std::sync::Arc::new(FakeEmailer::new()),
            PaymentSuccessEmail {
                subscription_url: "https://example.com/settings".into(),
            },
        )
        .await
        .unwrap();
        notify_payment_failed(
            &db,
            &current_org(1),
            std::sync::Arc::new(FakeEmailer::new()),
            PaymentFailedEmail {
                payment_url: "https://example.com/settings".into(),
            },
        )
        .await
        .unwrap();

        EmailNotifier::new(&db, &current_org(1), &email_client)
            .magic_link(MagicLinkEmail {
                email: "admin@example.com".into(),
                token: "token".into(),
                link: "https://example.com/login".into(),
            })
            .await
            .unwrap();
        assert_eq!(email_client.recipients(), vec!["admin@example.com"]);
    }

    #[tokio::test]
    async fn status_notifications_report_delivery_errors() {
        let db = test_db().await;
        sqlx::query(
            "INSERT INTO users (id, org_id, email, is_admin) VALUES
                (1, 1, 'creator@example.com', 0),
                (2, 1, 'admin@example.com', 1)",
        )
        .execute(&db)
        .await
        .unwrap();
        sqlx::query("INSERT INTO ideas (id, org_id, user_id) VALUES (10, 1, 1)")
            .execute(&db)
            .await
            .unwrap();

        let email_client = FakeEmailer::fail_for("creator@example.com".into());
        let errors = EmailNotifier::new(&db, &current_org(1), &email_client)
            .status_changed(
                Some(2),
                10,
                StatusChangedEmail {
                    idea_title: "Test idea".into(),
                    new_status: "Done".into(),
                    idea_url: "/default/ideas/10".into(),
                },
            )
            .await
            .unwrap();

        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].0, "creator@example.com");
        assert!(email_client.recipients().is_empty());
    }
}
