"""Exercise the smoke shell against a CLI fixture, without credentials or a model."""
import os
from pathlib import Path
import subprocess
import tempfile

repository = Path(__file__).resolve().parents[2]
with tempfile.TemporaryDirectory() as temporary:
    root = Path(temporary)
    auth = root / "auth"
    auth.mkdir()
    original = '{"fixture":true}'
    (auth / "provider-auth.json").write_text(original)
    (auth / "provider-routes.json").write_text('{"routes":[{"auth":"api_key"}]}')
    binary = root / "fake hull"
    binary.write_text('''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
args = sys.argv[1:]
if args[0] == "-p":
    prompt = args[1]
    tokens = {
        "poem": "SKILL-STYLE-4417", "/ping": "COMMAND-OK-9921",
        "smoke-block": "BLOCKED-7731", "web search": "https://example.com",
        "echo tool": "MCP-OK-5512", "SECOND-SEND-FIRST": "SECOND-SEND-FIRST-4417",
        "SECOND-SEND-SECOND": "SECOND-SEND-SECOND-4417",
    }
    Path(os.environ["HULL_DATA_DIR"], "provider-auth.json").write_text("changed")
    for key, token in tokens.items():
        if key in prompt:
            print(token)
            sys.exit(1 if os.environ.get("FAIL_MARKER") == key else 0)
    sys.exit(0)
if args == ["inbox"]:
    print(json.dumps({"decisions":[{"request":{"id":"question", "response_options":[{"id":"red"}]}}]}))
elif args[:2] == ["inbox", "answer"]:
    print(json.dumps({"decision":"question", "answered":not bool(os.environ.get("BAD_ANSWER"))}))
else:
    sys.exit("unexpected obsolete command")
''')
    binary.chmod(0o700)
    scratch = root / "scratch space"
    scratch.mkdir()
    environment = {**os.environ, "SMOKE_AUTH_DIR": str(auth), "TMPDIR": str(scratch)}
    for overrides, expected in [({}, 0), ({"FAIL_MARKER": "poem"}, 1), ({"BAD_ANSWER": "1"}, 1)]:
        result = subprocess.run(
            ["bash", str(repository / "scripts/smoke.sh"), str(binary)],
            cwd=repository, env={**environment, **overrides}, capture_output=True, text=True,
        )
        assert result.returncode == expected, result.stdout + result.stderr
        assert (auth / "provider-auth.json").read_text() == original
    (auth / "provider-routes.json").write_text('{"routes":[{"auth":"openai_siwc"}]}')
    result = subprocess.run(
        ["bash", str(repository / "scripts/smoke.sh"), str(binary)],
        cwd=repository, env=environment, capture_output=True, text=True,
    )
    assert result.returncode == 1 and "Smoke requires API-key routes" in result.stderr
print("PASS smoke script: exits, answers, isolated credentials, OAuth rejection")
