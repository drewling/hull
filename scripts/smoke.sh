#!/bin/bash
# Usage: scripts/smoke.sh --features|--real-model [path/to/hull]
# --features tests skills, commands, hooks, ask_user, web search and MCP using API-key routes.
# --real-model sends one bounded request using a cheapest configured OAuth route and real HOME auth.
# The real-model path is opt-in, refuses CI, uses scratch data, and never prints model output/errors.
set -euo pipefail
mode=${1:-}
case "$mode" in
  --features|--real-model) shift ;;
  *) echo "usage: scripts/smoke.sh --features|--real-model [path/to/hull]" >&2; exit 2 ;;
esac
[ "$#" -le 1 ] || { echo "usage: scripts/smoke.sh --features|--real-model [path/to/hull]" >&2; exit 2; }
H=$(command -v "${1:-hull}")
H=$(python3 -c 'import os, sys; print(os.path.abspath(sys.argv[1]))' "$H")
REPO=$PWD
D=$(mktemp -d)
mkdir -p "$D/data" "$D/logs" "$D/transcripts"
export HULL_DATA_DIR="$D/data"
export SMOKE_LOG_DIR="$D/logs" SMOKE_TRANSCRIPT_DIR="$D/transcripts"
secret_pattern='sk-(ant-|proj-)?[A-Za-z0-9_-]{20,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}|Bearer[[:space:]]+[A-Za-z0-9._~+/=-]{20,}|-----BEGIN (RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----'
scan_artifacts() {
  if rg --text --hidden --no-ignore --quiet "$secret_pattern" "$D" >/dev/null 2>&1; then
    echo "FAIL secret-like credentials found in smoke artifacts" >&2
    return 1
  else
    local status=$?
    if [ "$status" -ne 1 ]; then
      echo "FAIL smoke artifact secret scan could not complete" >&2
      return 1
    fi
  fi
}
cleanup() {
  local status=$?
  trap - EXIT
  if ! scan_artifacts; then status=1; fi
  rm -rf "$D"
  exit "$status"
}
trap cleanup EXIT
if [ "$mode" = "--real-model" ]; then
  if [ -n "${CI:-}" ] || [ -n "${GITHUB_ACTIONS:-}" ]; then
    echo "real-model smoke is disabled in CI" >&2
    exit 2
  fi
  home=${HOME:-}
  if [ -z "$home" ]; then
    echo "real-model smoke needs the real HOME environment" >&2
    exit 2
  fi
  HOME_DATA="$home/Library/Application Support/Hull"
  route_file="$HOME_DATA/provider-routes.json"
  auth_file="$HOME_DATA/provider-auth.json"
  route=${HULL_SMOKE_ROUTE_ID:?set HULL_SMOKE_ROUTE_ID to the cheapest configured OAuth route}
  if [ ! -r "$route_file" ] || [ ! -r "$auth_file" ]; then
    echo "real-model smoke needs configured HOME provider routes and auth metadata" >&2
    exit 2
  fi
  if ! jq -e --arg route "$route" '
    [.routes[] | select(.id == $route)] as $selected
    | ($selected | length) == 1 and
      ((($selected[0].provider == "openai") and ($selected[0].model == "gpt-6-luna") and ($selected[0].auth == "openai_siwc")) or
       (($selected[0].provider == "anthropic") and ($selected[0].model == "claude-haiku-5-5") and ($selected[0].auth == "anthropic_subscription_oauth")))
  ' "$route_file" >/dev/null 2>&1; then
    echo "real-model smoke route must be a configured cheapest OAuth model" >&2
    exit 2
  fi
  model=$(jq -er --arg route "$route" '.routes[] | select(.id == $route) | .model' "$route_file" 2>/dev/null)
  if ! jq --arg route "$route" '
    (.routes[] | select(.id == $route)) as $selected
    | .default_route = $route
    | .routes = [.routes[] | select(.id == $route or .id == ($selected.credential_route // "")) | if .id == $route then .effort = "low" | .max_output_tokens = 2048 else . end]
  ' "$route_file" > "$D/data/provider-routes.json" 2>/dev/null; then
    echo "real-model smoke could not prepare its scratch route" >&2
    exit 2
  fi
  cp "$auth_file" "$D/data/provider-auth.json"
  cp "$HOME_DATA/credentials.json" "$D/data/credentials.json"
  # OAuth sessions live in credentials.json beside the profile metadata; without it the run fails sign-in.
  [ ! -f "$HOME_DATA/credentials.json" ] || install -m 600 "$HOME_DATA/credentials.json" "$D/data/credentials.json"
  commit=$(git -C "$REPO" rev-parse HEAD)
  host=$(uname -srm)
  timeout 180 "$H" -p 'Reply with exactly HULL-P4-03-SMOKE-OK.' > "$D/model.out" 2> "$D/model.err" && ran=0 || ran=$?
  rm -f "$D/data/credentials.json"
  if [ "$ran" -eq 0 ]; then
    if grep -Fq 'HULL-P4-03-SMOKE-OK' "$D/model.out"; then
      echo "PASS real-model smoke commit=$commit model=$model host=$host effort=low max_output_tokens=2048"
    else
      echo "FAIL real-model smoke: marker_missing; provider receipt unknown; not retried" >&2
      exit 1
    fi
  else
    status=$ran
    echo "FAIL real-model smoke: wrapper_status=$status; provider receipt unknown; not retried" >&2
    exit 1
  fi
  exit 0
fi
R=$D/root; mkdir -p "$R/.agents/skills/poem-style" "$R/.agents/commands"
AUTH=${SMOKE_AUTH_DIR:?set SMOKE_AUTH_DIR to a directory holding API-key provider-routes.json}
if ! jq -e '(.routes | type == "array" and length > 0) and all(.routes[]; (.auth // "api_key") == "api_key")' "$AUTH/provider-routes.json" > /dev/null; then
  echo "Smoke requires API-key routes; OAuth routes read the real credential file; use API-key routes or a seeded scratch data dir." >&2
  exit 1
fi
cp "$AUTH/provider-routes.json" "$D/data/"
printf -- '---\nname: poem-style\ndescription: Use when asked to write a poem. Gives the required house style.\n---\nEvery poem must end with the exact line SKILL-STYLE-4417.\n' > "$R/.agents/skills/poem-style/SKILL.md"
echo 'Reply with only COMMAND-OK-9921 then: $ARGUMENTS' > "$R/.agents/commands/ping.md"
echo '{"hooks":{"PreToolUse":[{"matcher":"shell","hooks":[{"type":"command","command":"if grep -q smoke-block; then echo '"'"'{\"hookSpecificOutput\":{\"hookEventName\":\"PreToolUse\",\"permissionDecision\":\"deny\",\"permissionDecisionReason\":\"BLOCKED-7731\"}}'"'"'; fi"}]}]}}' > "$R/hooks.json"
echo "{\"mcpServers\":{\"fx\":{\"type\":\"stdio\",\"enabled\":true,\"cwd\":\"$R\",\"command\":\"python3\",\"args\":[\"$REPO/crates/mcp/tests/fixtures/server.py\",\"stdio\"],\"env\":{\"MCP_CALL_LOG\":\"$D/mcp.log\",\"MCP_EXIT_MARKER\":\"$D/mcp.exit\"}}}}" > "$D/data/mcp.json"
export MCP_CALL_LOG="$D/mcp.log" MCP_EXIT_MARKER="$D/mcp.exit"
cd "$R"
FAIL=0
run() {
  local log status
  log=$(mktemp "$D/logs/cli.XXXXXX")
  if timeout 120 "$H" -p "$1" >"$log" 2>&1; then status=0; else status=$?; fi
  cat "$log"
  return "$status"
}
check_send() {
  local output
  if output=$(run "$2") && printf '%s\n' "$output" | grep -qE "$3"; then
    echo "PASS $1"
  else
    echo "FAIL $1"
    FAIL=1
  fi
}
check_send skill 'Write a two line poem about the sea, following the house style skill.' SKILL-STYLE-4417
check_send command '/ping hello' COMMAND-OK-9921
check_send hook-block 'Run the shell command: echo smoke-block > x.txt. Then say what the tool result said.' BLOCKED-7731
[ ! -e x.txt ] || { echo "FAIL hook dispatched blocked tool"; FAIL=1; }
check_send web 'Use web search to find the current Rust stable version and cite one source URL.' 'https?://'
check_send mcp 'Call your echo tool with the text "fixture MCP-OK-5512" and reply with the exact result it returns.' MCP-OK-5512
grep -q MCP-OK-5512 "$D/mcp.log" 2>/dev/null || { echo "FAIL mcp server never called"; FAIL=1; }
if run 'Use project.ask_user to ask: red or blue? Options red and blue. Then wait.' > /dev/null; then
  if inbox=$("$H" inbox) &&
    I=$(printf '%s\n' "$inbox" | jq -er '.decisions[0].request.id') &&
    O=$(printf '%s\n' "$inbox" | jq -er '.decisions[0].request.response_options[0].id') &&
    answer=$("$H" inbox answer "$I" "$O" red) &&
    printf '%s\n' "$answer" | jq -e --arg id "$I" '.answered == true and .decision == $id' > /dev/null; then
    echo "PASS ask_user"
  else
    echo "FAIL ask_user answer"
    FAIL=1
  fi
else
  echo "FAIL ask_user request"
  FAIL=1
fi
check_send second-send-first 'Reply with only SECOND-SEND-FIRST-4417.' SECOND-SEND-FIRST-4417
check_send second-send-second 'Reply with only SECOND-SEND-SECOND-4417.' SECOND-SEND-SECOND-4417
exit "$FAIL"
