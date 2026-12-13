<p align="center">
  <a href="https://featherboard.net/">
    <img src="static/readme-logo.svg" alt="Featherboard logo" width="360" height="96">
  </a>
</p>

<p align="center">A lightweight feedback platform for product teams.</p>

[![CI](https://github.com/FeatherboardHQ/Featherboard/actions/workflows/pull-request.yml/badge.svg)](https://github.com/FeatherboardHQ/Featherboard/actions/workflows/pull-request.yml)
[![Latest release](https://img.shields.io/github/v/release/FeatherboardHQ/Featherboard?sort=semver)](https://github.com/FeatherboardHQ/Featherboard/releases)
[![Docker image](https://img.shields.io/docker/v/featherboard/featherboard?sort=semver&label=Docker)](https://hub.docker.com/r/featherboard/featherboard)
[![License](https://img.shields.io/badge/license-AGPL--3.0-blue)](LICENSE)

## A lightweight feedback platform for product teams

Featherboard is an open-source, self-hosted customer feedback board. Give customers one clear place to submit ideas, vote, discuss feedback, follow a public roadmap, and see what has shipped.

It is built in Rust, runs as a single binary, and uses SQLite by default. You can run it with Docker or download a release binary. There is no separate database server to manage.

<p align="center">
  <a href="https://app.featherboard.net/default">
    <img src="https://featherboard.net/screen-1.png" alt="Featherboard feedback board" width="840">
  </a>
</p>

## Try Featherboard

- **Hosted service:** [featherboard.net](https://featherboard.net/)
- **Hosted demo:** [app.featherboard.net/default](https://app.featherboard.net/default)
- **Documentation:** [docs.featherboard.net](https://docs.featherboard.net/)
- **Latest release:** [GitHub Releases](https://github.com/FeatherboardHQ/Featherboard/releases)
- **Docker image:** [featherboard/featherboard](https://hub.docker.com/r/featherboard/featherboard)
- **Project website:** [featherboard.net](https://featherboard.net/)

## Choose how to run it

### Hosted

Choose hosted Featherboard when you want managed infrastructure and a ready-to-use feedback board. Visit the [Featherboard website](https://featherboard.net/) to see the hosted offering and get started.

[Explore the hosted offering](https://featherboard.net/) · [Open the demo](https://app.featherboard.net/default)

### Self-hosted

Run Featherboard on your own server, NAS, or local machine. The self-hosted edition is free under the AGPL-3.0 license, and the official Docker image supports `linux/amd64` and `linux/arm64`.

## What it includes

- Feedback boards with ideas, voting, comments, search, filtering, and statuses.
- Public roadmaps and changelogs that close the loop with users.
- Organization-scoped routing, permissions, branding, and settings.
- Passwordless email login and optional per-organization GitHub OAuth.
- SMTP notifications for admins, submitters, and voters, with user preferences.
- Optional Stripe billing for hosted deployments.
- SQLite storage with automatic migrations.
- Multi-architecture Docker images and Linux release binaries.

## Quick start with Docker

Create a `compose.yaml` file:

```yaml
services:
  featherboard:
    image: featherboard/featherboard:<VERSION>
    environment:
      DATABASE_URL: sqlite:/data/featherboard.db?mode=rwc
      PORT: 3000
      PUBLIC_URL: https://feedback.example.com
    ports:
      - "3000:3000"
    volumes:
      - ./data:/data
    restart: unless-stopped
```

Replace `<VERSION>` with the release you want to run, such as `0.1.5`. Use an explicit version tag in production so upgrades are deliberate and reversible.

Start the application:

```bash
docker compose up -d
```

The database and migrations are created automatically on first startup. Keep the `/data` volume when upgrading so the SQLite database and uploaded state are preserved.

For the complete deployment, configuration, backup, SMTP, reverse-proxy, and upgrade instructions, see the [self-hosting documentation](https://docs.featherboard.net/self-hosting/docker.html).

## Configuration

Featherboard is configured through environment variables. The application can run without email or Stripe, but the corresponding features remain unavailable until their complete configuration is supplied.

| Variable | Required when | Description |
|---|---|---|
| `DATABASE_URL` | Never | SQLite connection string. Defaults to `sqlite:featherboard.db?mode=rwc`. |
| `PORT` | Never | Port to listen on. Defaults to `3000`. |
| `PUBLIC_URL` | Email or Stripe is enabled | Public base URL used for login links, notifications, and Stripe return URLs. |
| `SMTP_ADDRESS` | Email is enabled | SMTP server hostname. |
| `SMTP_PORT` | Email is enabled | SMTP server port. |
| `SMTP_USER` | Email is enabled | SMTP authentication username. |
| `SMTP_PASSWORD` | Email is enabled | SMTP authentication password. |
| `ALLOW_ORG_CREATION` | Additional organizations are needed | Set to `true` to allow the setup flow to create organizations after the first administrator exists. Defaults to `false`. |
| `STRIPE_SECRET_KEY` | Stripe billing is enabled | Stripe secret API key. |
| `STRIPE_PRICE_ID` | Stripe billing is enabled | Recurring Stripe Price ID. |
| `STRIPE_WEBHOOK_SECRET` | Stripe billing is enabled | Stripe webhook signing secret. |

GitHub OAuth is configured per organization in the application settings. Its client ID and secret are stored in the database rather than as global environment variables. Treat SQLite backups as sensitive because they contain organization OAuth credentials.

See the [configuration guide](https://docs.featherboard.net/self-hosting/configuration.html) for the complete rules and examples.

## Development

The application stack is Rust, Axum, SQLx, SQLite, Askama, and HTMX. Templates are compiled into the binary and there is no client-side framework.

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

Pull requests run the Rust checks and full non-Stripe Playwright suite on Ubuntu. Pushes to `master` also build the release binary and verify the Docker image. Version tags publish the multi-architecture Docker image and a GitHub Release with the Linux binary and checksum.

Visual regression baselines are platform-specific. If a screenshot test is added or intentionally changed, use **Actions → Regenerate Linux screenshots**, review the generated artifact, and commit the relevant Linux baselines with the test change.

## Contributing

Issues, pull requests, and thoughtful feedback are welcome. Before proposing a large feature, please check the [documentation](https://docs.featherboard.net/) and existing [issues](https://github.com/FeatherboardHQ/Featherboard/issues) so the change fits the project’s self-hosting and simplicity goals.

## License

Featherboard is available under the [AGPL-3.0 license](LICENSE).
