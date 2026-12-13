# Featherboard

A self-hosted feedback board: submit ideas, vote, discuss, and track them on a public roadmap and changelog.

Read the [Featherboard documentation](https://docs.featherboard.net/) for installation, configuration, and operations guides.

## Configuration

Featherboard is configured via environment variables.

| Variable | Required | Default | Description                                                                                                        |
|---|---|---|--------------------------------------------------------------------------------------------------------------------|
| `DATABASE_URL` | No | `sqlite:featherboard.db?mode=rwc` | SQLite database connection string.                                                                                 |
| `PORT` | No | `3000` | Port the server listens on.                                                                                        |
| `PUBLIC_URL` | Only for email notifications and Stripe Checkout | — | Public base URL used to build setup/login links, notification links, and Stripe Checkout return URLs. |
| `SMTP_ADDRESS` | Only for email notifications | — | SMTP server host used to send setup links and notification emails to admins, submitters, and voters.       |
| `SMTP_PORT` | Only for email notifications | — | SMTP server port. All four `SMTP_*` variables must be set to enable email notifications.                            |
| `SMTP_USER` | Only for email notifications | — | SMTP auth username.                                                                                                |
| `SMTP_PASSWORD` | Only for email notifications | — | SMTP auth password.                                                                                                |
| `ALLOW_ORG_CREATION` | No | `false` | Allow the setup flow to create additional organizations after the first administrator has been created. |
| `STRIPE_SECRET_KEY` | Only for Stripe billing | — | Stripe secret API key used to create Checkout Sessions and customer portal sessions.                              |
| `STRIPE_PRICE_ID` | Only for Stripe billing | — | Recurring Stripe Price ID used for the hosted subscription plan.                                                  |
| `STRIPE_WEBHOOK_SECRET` | Only for Stripe billing | — | Stripe webhook signing secret used to verify incoming events. All three Stripe variables must be set together.    |

SMTP is enabled only when all four `SMTP_*` variables are present. If they are not configured, the application starts with email features disabled.

Stripe billing is enabled only when all three `STRIPE_*` variables are present. If they are not configured, billing remains unavailable.

On a fresh database, the setup flow uses the seeded `default` organization for the first organization and administrator. After an administrator exists, setup is disabled by default. Set `ALLOW_ORG_CREATION=true` only when the instance should allow the setup flow to create additional organizations.

Note: GitHub OAuth login is **not** configured via environment variables — each organization registers its own GitHub OAuth app, with the client ID/secret stored per-organization in the database rather than as a global env var.

## Testing and CI

Run the local verification commands with:

```bash
cargo fmt --all -- --check
cargo test
npm run test:e2e
```

To measure Rust coverage locally, install the LLVM coverage runner once and run:

```bash
cargo install cargo-llvm-cov --version 0.9.4
cargo llvm-cov --workspace --all-features --summary-only
```

The initial baseline was 56.58% line coverage and 50.81% region coverage.
Coverage work is ongoing; the target is 100% meaningful application-code
coverage, with browser tests continuing to cover real user journeys that line
coverage cannot express.

Pull requests run the Rust checks and full non-Stripe Playwright suite on Ubuntu. Pushes to `master` also build the release binary and verify the Docker image.

Visual regression baselines are platform-specific. If a screenshot test is added or intentionally changed, use **Actions → Regenerate Linux screenshots** to generate Ubuntu baselines. Download the `linux-visual-snapshots` artifact, copy the relevant `*-linux.png` files into `e2e/`, review them, and commit them with the test change.

Versioned releases are published by GitHub Actions. Releases publish `featherboard/featherboard` for `linux/amd64` and `linux/arm64`, and create a GitHub Release with the Linux binary and checksum.
