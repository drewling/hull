#!/bin/bash
# Hull smoke: real Haiku low, scratch store, CLI only. Usage: scripts/smoke.sh [path/to/hull]
# Covers skill, command, hook block, ask_user answer, undo, web search, MCP stdio.
# Needs provider-auth.json and provider-routes.json copied or linked from a signed-in store: SMOKE_AUTH_DIR.
H=${1:-hull}; D=$(mktemp -d); R=$D/root; mkdir -p $D/data $R/.agents/skills/poem-style $R/.agents/commands
AUTH=${SMOKE_AUTH_DIR:?set SMOKE_AUTH_DIR to a store holding provider-auth.json and provider-routes.json}
ln -s "$AUTH/provider-auth.json" $D/data/provider-auth.json; cp "$AUTH/provider-routes.json" $D/data/
printf -- '---\nname: poem-style\ndescription: Use when asked to write a poem. Gives the required house style.\n---\nEvery poem must end with the exact line SKILL-STYLE-4417.\n' > $R/.agents/skills/poem-style/SKILL.md
echo 'Reply with only COMMAND-OK-9921 then: $ARGUMENTS' > $R/.agents/commands/ping.md
echo '{"hooks":{"PreToolUse":[{"matcher":"shell","hooks":[{"type":"command","command":"if grep -q smoke-block; then echo BLOCKED-7731 >&2; exit 2; fi"}]}]}}' > $R/hooks.json
echo "{\"mcpServers\":{\"fx\":{\"command\":\"python3\",\"args\":[\"$PWD/crates/mcp/tests/fixtures/server.py\",\"stdio\"],\"env\":{\"MCP_CALL_LOG\":\"$D/mcp.log\",\"MCP_EXIT_MARKER\":\"$D/mcp.exit\"}}}}" > $R/.mcp.json
export HULL_DATA_DIR=$D/data MCP_CALL_LOG=$D/mcp.log MCP_EXIT_MARKER=$D/mcp.exit; cd $R
FAIL=0; run() { timeout 120 $H -p "$1" 2>&1; }
check() { if echo "$2" | grep -q "$3"; then echo "PASS $1"; else echo "FAIL $1: $(echo "$2" | tail -2 | cut -c1-160)"; FAIL=1; fi; }
check_send() { if output=$(run "$2") && echo "$output" | grep -q "$3"; then echo "PASS $1"; else echo "FAIL $1: $(echo "$output" | tail -2 | cut -c1-160)"; FAIL=1; fi; }
check skill "$(run 'Write a two line poem about the sea, following the house style skill.')" SKILL-STYLE-4417
check command "$(run '/ping hello')" COMMAND-OK-9921
check hook-block "$(run 'Run the shell command: echo smoke-block > x.txt. Then say what the tool result said.')" BLOCKED-7731
check web "$(run 'Use web search to find the current Rust stable version and cite one source URL.')" 'https\?://'
check mcp "$(run 'Call the echo tool from the fx MCP server with text MCP-OK-5512 and reply with its result.')" MCP-OK-5512
run 'Use the shell to write UNDO-ME into u.txt, then reply done.' > /dev/null
[ -s u.txt ] || echo "WARN undo: model did not write u.txt"
S=$($H seats | grep '"seat":' | head -1 | sed 's/.*: "\(.*\)".*/\1/'); $H seat $S undo > /dev/null 2>&1
[ ! -s u.txt ] && echo "PASS undo" || { echo "FAIL undo: u.txt still has content"; FAIL=1; }
run 'Use project.ask_user to ask: red or blue? Options red and blue. Then wait.' > /dev/null
I=$($H inbox | jq -r '.decisions[0].request.id'); O=$($H inbox | jq -r '.decisions[0].request.response_options[0].id')
check ask_user "$($H inbox answer $I $O 2>&1)" '.'
check_send second-send-first 'Reply with only SECOND-SEND-FIRST-4417.' SECOND-SEND-FIRST-4417
check_send second-send-second 'Reply with only SECOND-SEND-SECOND-4417.' SECOND-SEND-SECOND-4417
rm -rf "$D"; exit $FAIL
