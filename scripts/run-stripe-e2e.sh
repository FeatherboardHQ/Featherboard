#!/usr/bin/env bash

set -Eeuo pipefail

credentials_file=".env.test.local"
if [[ -f "$credentials_file" ]]; then
  set -a
  source "$credentials_file"
  set +a
fi

: "${STRIPE_SECRET_KEY:?STRIPE_SECRET_KEY must be set for Stripe E2E tests}"
: "${STRIPE_PRICE_ID:?STRIPE_PRICE_ID must be set for Stripe E2E tests}"

exec env E2E_PROJECT=stripe STRIPE_E2E=1 playwright test "$@"
