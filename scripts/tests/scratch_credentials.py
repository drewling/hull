"""A scratch copy of Hull's sign-ins cannot renew them, and an expired one is refused."""
import json
from pathlib import Path
import subprocess
import tempfile
import time

script = Path(__file__).resolve().parents[1] / "scratch-credentials"
with tempfile.TemporaryDirectory() as temporary:
    host, scratch = Path(temporary, "host"), Path(temporary, "scratch")
    host.mkdir()
    scratch.mkdir()
    (scratch / "provider-routes.json").write_text(
        '{"default_route":"main","routes":[{"id":"main","auth":"openai_siwc"}]}'
    )
    (host / "provider-auth.json").write_text('{"profiles":{"main":{"credential_ref":"ref"}}}')

    def copy(expires_at):
        saved = json.dumps({"openai-siwc/ref": {
            "access_token": "synthetic-access", "refresh_token": "synthetic-refresh",
            "expires_at": int(expires_at),
        }})
        (host / "credentials.json").write_text(saved)
        result = subprocess.run([str(script), str(host), str(scratch)], capture_output=True, text=True)
        assert (host / "credentials.json").read_text() == saved
        assert "synthetic-" not in result.stdout + result.stderr
        return result

    result = copy(time.time() - 1)
    assert result.returncode != 0 and "Open Hull" in result.stderr, result.stderr
    assert not (scratch / "credentials.json").exists()
    result = copy(time.time() + 3600)
    assert result.returncode == 0, result.stderr
    entry = json.loads((scratch / "credentials.json").read_text())["openai-siwc/ref"]
    assert entry["access_token"] == "synthetic-access"
    assert entry["refresh_token"] != "synthetic-refresh"
    assert (scratch / "credentials.json").stat().st_mode & 0o777 == 0o600

print("PASS scratch credentials: no renewal, expired sign-in refused")
