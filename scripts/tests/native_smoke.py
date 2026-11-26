"""Check native smoke child cleanup without starting Hull."""
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time

script = Path(__file__).resolve().parents[1] / "native-smoke.sh"
with tempfile.TemporaryDirectory() as temporary:
    root = Path(temporary)
    app = root / "fake app"
    app.write_text('''#!/bin/bash
printf '%s' "$$" > "$2/pid"
echo preserved-evidence
exec sleep 60
''')
    app.chmod(0o700)
    quick = root / "quick"
    quick.write_text("#!/bin/bash\necho finished\nexit 7\n")
    quick.chmod(0o700)
    result = subprocess.run([str(script), str(quick), str(root / "quick evidence")])
    assert result.returncode == 7
    assert (root / "quick evidence/app.log").read_text() == "finished\n"
    unrelated = subprocess.Popen(["sleep", "60"])
    wrapper = subprocess.Popen([str(script), str(app), str(root / "evidence")])
    try:
        pid_file = root / "evidence/data/pid"
        deadline = time.monotonic() + 10
        while not pid_file.exists() and time.monotonic() < deadline:
            time.sleep(0.01)
        assert pid_file.exists(), "child did not start"
        child = int(pid_file.read_text())
        wrapper.send_signal(signal.SIGTERM)
        assert wrapper.wait(timeout=10) == 143
        try:
            os.kill(child, 0)
        except ProcessLookupError:
            pass
        else:
            raise AssertionError("child survived wrapper termination")
        assert unrelated.poll() is None
        assert "preserved-evidence" in (root / "evidence/app.log").read_text()
    finally:
        if wrapper.poll() is None:
            wrapper.kill()
            wrapper.wait()
        unrelated.terminate()
        unrelated.wait()
