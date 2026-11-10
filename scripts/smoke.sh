#!/bin/bash
# Hull smoke: configured provider route, scratch store, CLI only. Usage: scripts/smoke.sh [path/to/hull]
# Covers skill, command, hook block, ask_user answer, web search, MCP stdio.
# Needs API-key routes in SMOKE_AUTH_DIR/provider-routes.json and their key environment variables.
# OAuth metadata is rejected because copied references still share the real Keychain session.
set -euo pipefail
H=$(command -v "${1:-hull}")
H=$(python3 -c 'import os, sys; print(os.path.abspath(sys.argv[1]))' "$H")
D=$(mktemp -d)
trap 'rm -rf "$D"' EXIT
R=$D/root; mkdir -p "$D/data" "$R/.agents/skills/poem-style" "$R/.agents/commands"
AUTH=${SMOKE_AUTH_DIR:?set SMOKE_AUTH_DIR to a directory holding API-key provider-routes.json}
if ! jq -e '(.routes | type == "array" and length > 0) and all(.routes[]; (.auth // "api_key") == "api_key")' "$AUTH/provider-routes.json" > /dev/null; then
  echo "Smoke requires API-key routes; OAuth references share the real Keychain session." >&2
  exit 1
fi
cp "$AUTH/provider-routes.json" "$D/data/"
printf -- '---\nname: poem-style\ndescription: Use when asked to write a poem. Gives the required house style.\n---\nEvery poem must end with the exact line SKILL-STYLE-4417.\n' > "$R/.agents/skills/poem-style/SKILL.md"
echo 'Reply with only COMMAND-OK-9921 then: $ARGUMENTS' > "$R/.agents/commands/ping.md"
echo '{"hooks":{"PreToolUse":[{"matcher":"shell","hooks":[{"type":"command","command":"if grep -q smoke-block; then echo BLOCKED-7731 >&2; exit 2; fi"}]}]}}' > "$R/hooks.json"
echo "{\"mcpServers\":{\"fx\":{\"command\":\"python3\",\"args\":[\"$PWD/crates/mcp/tests/fixtures/server.py\",\"stdio\"],\"env\":{\"MCP_CALL_LOG\":\"$D/mcp.log\",\"MCP_EXIT_MARKER\":\"$D/mcp.exit\"}}}}" > "$R/.mcp.json"
export HULL_DATA_DIR="$D/data" MCP_CALL_LOG="$D/mcp.log" MCP_EXIT_MARKER="$D/mcp.exit"
cd "$R"
FAIL=0
run() { timeout 120 "$H" -p "$1" 2>&1; }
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
check_send mcp 'Call the echo tool from the fx MCP server with text MCP-OK-5512 and reply with its result.' MCP-OK-5512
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
