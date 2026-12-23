#!/usr/bin/env bash
# Check that a running platform answers, from the API down to the database.
#
#   docker compose up -d --wait && ./scripts/smoke-test.sh
#
# Without Docker, give an administrator token:
#   TOKEN=$(./target/debug/voip-api token root admin) ./scripts/smoke-test.sh
set -euo pipefail

api=${API_URL:-http://127.0.0.1:3000}
token=${TOKEN:-$(docker compose exec -T api voip-api token smoke-test admin 300)}

# check <description> <path> <expected text>
check() {
  local answer
  answer=$(curl -fsS --noproxy '*' -H "Authorization: Bearer $token" "$api$2")
  if [[ $answer != *"$3"* ]]; then
    echo "FAILED  $1: $answer" >&2
    exit 1
  fi
  echo "ok      $1"
}

check "every component is healthy" /health '"status":"healthy"'
check "the API reaches the signalling service" /api/v1/stats '"active_calls":'
check "the database answers" '/api/v1/users?page_size=1' '"items":'
check "the call journal answers" '/api/v1/history?page_size=1' '"items":'
