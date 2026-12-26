"""Exercise the smoke shell against a CLI fixture, without credentials or a model."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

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
    leak_location = os.environ.get("LEAK_SECRET_LOCATION")
    if leak_location:
        secret = "sk-" + "A" * 24
        destinations = {
            "data": Path(os.environ["HULL_DATA_DIR"]) / "transcript.sqlite",
            "logs": Path(os.environ["SMOKE_LOG_DIR"]) / "provider.log",
            "transcripts": Path(os.environ["SMOKE_TRANSCRIPT_DIR"]) / "turn.jsonl",
        }
        destinations[leak_location].write_text(secret)
    if "HULL-P4-03-SMOKE-OK" in prompt:
        data = Path(os.environ["HULL_DATA_DIR"])
        config = json.loads((data / "provider-routes.json").read_text())
        route = config["routes"][0]
        auth = json.loads((data / "provider-auth.json").read_text())
        if (config["default_route"] != "cheap" or route["id"] != "cheap"
                or route["model"] != "gpt-6-luna" or route["effort"] != "low" or route["max_output_tokens"] != 2048
                or not auth["profiles"].get("cheap")
                or str(data).startswith(str(Path(os.environ["HOME"])) )):
            sys.exit("real-smoke scratch route/auth limits were not applied")
        saved = json.loads((data / "credentials.json").read_text())["openai-siwc/opaque-test-ref"]
        if saved["refresh_token"] == "synthetic-refresh" or saved["access_token"] != "synthetic-access":
            sys.exit("real-smoke scratch sign-in could renew the installed one")
        Path(os.environ["SMOKE_CALL_LOG"]).write_text(prompt)
        if "REAL_SMOKE_EXIT" in os.environ:
            print("MODEL-DETAIL-SENTINEL", file=sys.stderr)
            sys.exit(int(os.environ["REAL_SMOKE_EXIT"]))
        if os.environ.get("REAL_SMOKE_MISSING_MARKER"):
            print("MODEL-DETAIL-SENTINEL")
            print("MODEL-DETAIL-SENTINEL", file=sys.stderr)
            sys.exit(0)
        print("HULL-P4-03-SMOKE-OK")
        print("SECRET-ERROR-MUST-NOT-ESCAPE", file=sys.stderr)
        sys.exit(0)
    tokens = {
        "poem": "SKILL-STYLE-4417", "/ping": "COMMAND-OK-9921",
        "smoke-block": "BLOCKED-7731", "web search": "https://example.com",
        "echo tool": "MCP-OK-5512", "SECOND-SEND-FIRST": "SECOND-SEND-FIRST-4417",
        "SECOND-SEND-SECOND": "SECOND-SEND-SECOND-4417",
    }
    Path(os.environ["HULL_DATA_DIR"], "provider-auth.json").write_text("changed")
    for key, token in tokens.items():
        if key in prompt:
            if key == "echo tool":
                Path(os.environ["MCP_CALL_LOG"]).write_text(token + "\\n")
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
            ["bash", str(repository / "scripts/smoke.sh"), "--features", str(binary)],
            cwd=repository, env={**environment, **overrides}, capture_output=True, text=True,
        )
        assert result.returncode == expected, result.stdout + result.stderr
        assert (auth / "provider-auth.json").read_text() == original
    for location in ("data", "logs", "transcripts"):
        result = subprocess.run(
            ["bash", str(repository / "scripts/smoke.sh"), "--features", str(binary)],
            cwd=repository,
            env={**environment, "LEAK_SECRET_LOCATION": location},
            capture_output=True,
            text=True,
        )
        assert result.returncode == 1
        assert "secret-like credentials found" in result.stderr
        assert "sk-" not in result.stdout + result.stderr
    (auth / "provider-routes.json").write_text('{"routes":[{"auth":"openai_siwc"}]}')
    result = subprocess.run(
        ["bash", str(repository / "scripts/smoke.sh"), "--features", str(binary)],
        cwd=repository, env=environment, capture_output=True, text=True,
    )
    assert result.returncode == 1 and "Smoke requires API-key routes" in result.stderr

    home = root / "fake HOME"
    home_data = home / "Library" / "Application Support" / "Hull"
    home_data.mkdir(parents=True)
    (home_data / "provider-routes.json").write_text(json.dumps({"default_route": "other", "routes": [{
        "id": "cheap", "provider_id": "openai-siwc", "provider": "openai",
        "endpoint": "https://api.openai.com/v1", "model": "gpt-6-astra",
        "auth": "openai_siwc", "effort": "high", "max_output_tokens": 8192,
    }]}))
    (home_data / "provider-auth.json").write_text(
        '{"version":1,"profiles":{"cheap":{"provider":"openai","credential_ref":"opaque-test-ref"}}}'
    )
    def sign_in(expires_at):
        text = json.dumps({"openai-siwc/opaque-test-ref": {
            "access_token": "synthetic-access", "refresh_token": "synthetic-refresh",
            "expires_at": int(expires_at),
        }})
        (home_data / "credentials.json").write_text(text)
        return text

    saved_sign_in = sign_in(time.time() + 3600)
    calls = root / "real-smoke-calls"
    real_environment = {
        **os.environ, "HOME": str(home), "HULL_SMOKE_ROUTE_ID": "cheap",
        "SMOKE_CALL_LOG": str(calls), "TMPDIR": str(scratch),
        "CI": "", "GITHUB_ACTIONS": "",
    }
    result = subprocess.run(
        ["bash", str(repository / "scripts/smoke.sh"), "--real-model", str(binary)],
        cwd=repository, env={**real_environment, "CI": "true"}, capture_output=True, text=True,
    )
    assert result.returncode == 2 and "disabled in CI" in result.stderr
    assert not calls.exists()
    result = subprocess.run(
        ["bash", str(repository / "scripts/smoke.sh"), "--real-model", str(binary)],
        cwd=repository, env=real_environment, capture_output=True, text=True,
    )
    assert result.returncode == 0, result.stdout + result.stderr
    assert "PASS real-model smoke" in result.stdout and "model=gpt-6-luna" in result.stdout
    assert "SECRET" not in result.stdout + result.stderr
    assert calls.read_text().count("HULL-P4-03-SMOKE-OK") == 1
    assert (home_data / "credentials.json").read_text() == saved_sign_in
    sign_in(time.time() - 1)
    result = subprocess.run(
        ["bash", str(repository / "scripts/smoke.sh"), "--real-model", str(binary)],
        cwd=repository, env=real_environment, capture_output=True, text=True,
    )
    assert result.returncode == 2 and "Open Hull" in result.stderr, result.stderr
    assert "synthetic-" not in result.stdout + result.stderr
    assert calls.read_text().count("HULL-P4-03-SMOKE-OK") == 1
    sign_in(time.time() + 3600)
    for exit_code in ("7", "124"):
        result = subprocess.run(
            ["bash", str(repository / "scripts/smoke.sh"), "--real-model", str(binary)],
            cwd=repository,
            env={**real_environment, "REAL_SMOKE_EXIT": exit_code},
            capture_output=True,
            text=True,
        )
        assert result.returncode == 1
        assert f"wrapper_status={exit_code}; provider receipt unknown; not retried" in result.stderr
        assert "MODEL-DETAIL-SENTINEL" not in result.stdout + result.stderr
    result = subprocess.run(
        ["bash", str(repository / "scripts/smoke.sh"), "--real-model", str(binary)],
        cwd=repository,
        env={**real_environment, "REAL_SMOKE_MISSING_MARKER": "1"},
        capture_output=True,
        text=True,
    )
    assert result.returncode == 1
    assert "marker_missing; provider receipt unknown; not retried" in result.stderr
    assert "MODEL-DETAIL-SENTINEL" not in result.stdout + result.stderr
    bad_route_config = json.loads((home_data / "provider-routes.json").read_text())
    bad_route_config["routes"][0]["auth"] = "api_key"
    (home_data / "provider-routes.json").write_text(json.dumps(bad_route_config))
    result = subprocess.run(
        ["bash", str(repository / "scripts/smoke.sh"), "--real-model", str(binary)],
        cwd=repository, env=real_environment, capture_output=True, text=True,
    )
    assert result.returncode == 2 and "configured OAuth account" in result.stderr
    assert calls.read_text().count("HULL-P4-03-SMOKE-OK") == 1
print("PASS smoke script: feature suite, bounded opt-in real mode, scratch auth, CI/secret guards")
