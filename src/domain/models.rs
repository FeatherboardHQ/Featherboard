#[derive(sqlx::FromRow)]
#[allow(dead_code)]
pub struct Changelog {
    pub id: i64,
    pub org_id: i64,
    pub title: String,
    pub description: String,
    pub created_at: String,
}

impl Changelog {
    pub fn excerpt(&self) -> String {
        const MAX_CHARS: usize = 140;
        if self.description.chars().count() <= MAX_CHARS {
            return self.description.clone();
        }
        let truncated: String = self.description.chars().take(MAX_CHARS).collect();
        format!("{}…", truncated.trim_end())
    }

    pub fn identifier(&self) -> Option<i64> {
        Some(self.id)
    }

    pub fn created_date(&self) -> &str {
        self.created_at.get(..10).unwrap_or(&self.created_at)
    }
}
#[derive(sqlx::FromRow)]
#[allow(dead_code)]
pub struct Idea {
    pub id: i64,
    pub org_id: i64,
    pub title: String,
    pub description: String,
    pub status: String,
    pub created_at: String,
    pub changelog_id: Option<i64>,
}

impl Idea {
    pub fn status_label(&self) -> &'static str {
        IdeaStatus::parse(&self.status)
            .map(IdeaStatus::label)
            .unwrap_or("Unknown")
    }

    pub fn status_class(&self) -> &'static str {
        IdeaStatus::parse(&self.status)
            .map(IdeaStatus::css_class)
            .unwrap_or("status-unknown")
    }

    pub fn created_date(&self) -> &str {
        self.created_at.get(..10).unwrap_or(&self.created_at)
    }

    pub fn excerpt(&self) -> String {
        const MAX_CHARS: usize = 140;
        if self.description.chars().count() <= MAX_CHARS {
            return self.description.clone();
        }
        let truncated: String = self.description.chars().take(MAX_CHARS).collect();
        format!("{}…", truncated.trim_end())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum IdeaStatus {
    Open,
    Planned,
    InProgress,
    Done,
    Declined,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum SubscriptionStatus {
    Incomplete,
    IncompleteExpired,
    Trialing,
    Active,
    PastDue,
    Canceled,
    Unpaid,
    Paused,
}

#[allow(dead_code)]
impl SubscriptionStatus {
    pub const ALL: [SubscriptionStatus; 8] = [
        Self::Incomplete,
        Self::IncompleteExpired,
        Self::Trialing,
        Self::Active,
        Self::PastDue,
        Self::Canceled,
        Self::Unpaid,
        Self::Paused,
    ];

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "incomplete" => Some(Self::Incomplete),
            "incomplete_expired" => Some(Self::IncompleteExpired),
            "trialing" => Some(Self::Trialing),
            "active" => Some(Self::Active),
            "past_due" => Some(Self::PastDue),
            "canceled" => Some(Self::Canceled),
            "unpaid" => Some(Self::Unpaid),
            "paused" => Some(Self::Paused),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Incomplete => "incomplete",
            Self::IncompleteExpired => "incomplete_expired",
            Self::Trialing => "trialing",
            Self::Active => "active",
            Self::PastDue => "past_due",
            Self::Canceled => "canceled",
            Self::Unpaid => "unpaid",
            Self::Paused => "paused",
        }
    }
}

impl IdeaStatus {
    pub const ALL: [IdeaStatus; 5] = [
        Self::Open,
        Self::Planned,
        Self::InProgress,
        Self::Done,
        Self::Declined,
    ];

    /// Statuses shown on the public roadmap — "what's coming", not the
    /// raw inbox (Open) or rejected items (Declined). Those stay visible
    /// via the board page's status filter, just not here.
    pub const ROADMAP: [IdeaStatus; 3] = [Self::Planned, Self::InProgress, Self::Done];

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "open" => Some(Self::Open),
            "planned" => Some(Self::Planned),
            "in_progress" => Some(Self::InProgress),
            "done" => Some(Self::Done),
            "declined" => Some(Self::Declined),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Planned => "planned",
            Self::InProgress => "in_progress",
            Self::Done => "done",
            Self::Declined => "declined",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Planned => "Planned",
            Self::InProgress => "In Progress",
            Self::Done => "Done",
            Self::Declined => "Declined",
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            Self::Open => "status-open",
            Self::Planned => "status-planned",
            Self::InProgress => "status-in-progress",
            Self::Done => "status-done",
            Self::Declined => "status-declined",
        }
    }
}

#[derive(sqlx::FromRow)]
#[allow(dead_code)]
pub struct Comment {
    pub id: i64,
    pub idea_id: i64,
    pub parent_comment_id: Option<i64>,
    pub user_id: Option<i64>,
    pub author_name: String,
    pub body: String,
    pub created_at: String,
}

impl Comment {
    pub fn created_date(&self) -> &str {
        self.created_at.get(..10).unwrap_or(&self.created_at)
    }
}

#[cfg(test)]
mod tests {
    use super::{Changelog, Comment, Idea, IdeaStatus, SubscriptionStatus};

    fn changelog(description: &str, created_at: &str) -> Changelog {
        Changelog {
            id: 42,
            org_id: 7,
            title: "Release".to_string(),
            description: description.to_string(),
            created_at: created_at.to_string(),
        }
    }

    fn idea(status: &str, description: &str, created_at: &str) -> Idea {
        Idea {
            id: 42,
            org_id: 7,
            title: "Idea".to_string(),
            description: description.to_string(),
            status: status.to_string(),
            created_at: created_at.to_string(),
            changelog_id: None,
        }
    }

    #[test]
    fn changelog_helpers_handle_excerpts_identifiers_and_dates() {
        let short = changelog("A short description", "2026-12-12T10:20:30Z");
        assert_eq!(short.excerpt(), "A short description");
        assert_eq!(short.identifier(), Some(42));
        assert_eq!(short.created_date(), "2026-12-12");

        let long = changelog(&format!("{}   ", "x".repeat(140)), "short");
        assert_eq!(long.excerpt(), format!("{}…", "x".repeat(140)));
        assert_eq!(long.created_date(), "short");

        let unicode = changelog(&"é".repeat(141), "2026-12-12");
        assert_eq!(unicode.excerpt(), format!("{}…", "é".repeat(140)));
    }

    #[test]
    fn idea_helpers_map_known_and_unknown_statuses() {
        let statuses = [
            ("open", "Open", "status-open"),
            ("planned", "Planned", "status-planned"),
            ("in_progress", "In Progress", "status-in-progress"),
            ("done", "Done", "status-done"),
            ("declined", "Declined", "status-declined"),
        ];

        for (status, label, css_class) in statuses {
            let item = idea(status, "description", "2026-12-12T10:20:30Z");
            assert_eq!(item.status_label(), label);
            assert_eq!(item.status_class(), css_class);
            assert_eq!(item.created_date(), "2026-12-12");
        }

        let unknown = idea("unknown", "description", "short");
        assert_eq!(unknown.status_label(), "Unknown");
        assert_eq!(unknown.status_class(), "status-unknown");
        assert_eq!(unknown.created_date(), "short");

        let long = idea("open", &"x".repeat(141), "2026-12-12");
        assert_eq!(long.excerpt(), format!("{}…", "x".repeat(140)));
    }

    #[test]
    fn idea_statuses_round_trip_and_expose_expected_groups() {
        assert_eq!(IdeaStatus::ALL.len(), 5);
        assert_eq!(IdeaStatus::ROADMAP.len(), 3);

        for status in IdeaStatus::ALL {
            assert!(IdeaStatus::parse(status.as_str()) == Some(status));
        }
        assert!(IdeaStatus::parse("missing").is_none());
    }

    #[test]
    fn subscription_statuses_round_trip() {
        assert_eq!(SubscriptionStatus::ALL.len(), 8);

        for status in SubscriptionStatus::ALL {
            assert!(SubscriptionStatus::parse(status.as_str()) == Some(status));
        }
        assert!(SubscriptionStatus::parse("missing").is_none());
    }

    #[test]
    fn comment_created_date_handles_full_and_short_values() {
        let comment = Comment {
            id: 1,
            idea_id: 2,
            parent_comment_id: None,
            user_id: None,
            author_name: "Rafal".to_string(),
            body: "Comment".to_string(),
            created_at: "2026-12-12T10:20:30Z".to_string(),
        };
        assert_eq!(comment.created_date(), "2026-12-12");

        let short_comment = Comment {
            created_at: "short".to_string(),
            ..comment
        };
        assert_eq!(short_comment.created_date(), "short");
    }
}
