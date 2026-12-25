"""Multi-turn cases. Only the runner supplies CLI commands and seat identifiers."""

import json
import re
import sqlite3
import subprocess
import time
from contextlib import closing
from pathlib import Path


def run_scenario(task, binary, workspace, env, timeout):
    deadline = time.monotonic() + timeout
    trace = []

    def run(*args):
        result = subprocess.run(
            [str(binary), *args],
            check=False,
            cwd=workspace,
            env=env,
            text=True,
            capture_output=True,
            timeout=max(0.1, deadline - time.monotonic()),
        )
        trace.append(result.stderr)
        result.check_returncode()
        return result

    team = task["id"] == "handoff"
    try:
        if team:
            (workspace / "inventory.txt").write_text(
                "Orchard 24 chairs, Birch 30 chairs. 8 Birch chairs broken.\n"
            )
            (workspace / "needs.txt").write_text(
                "We need 48 working chairs. We can rent 4 more at £5 each.\n"
            )
            run("-p", "We are organising seating. For now just acknowledge.")
            request = run(
                "--json",
                "work",
                "create",
                "Assign a teammate on your same model an independent count of usable seating in inventory.txt. "
                "Combine their count with needs.txt in handoff.md. Include usable chairs, the shortfall "
                "and minimum rental cost. Name the reviewer and keep them on the team for our next event.",
            )
            lead = json.loads(request.stdout)["seat"]
            run("--json", "run", "--idle-after-seconds", "8")
            result = run(
                "--json", "seat", lead, "send", "Please finalise handoff.md using the reviewer's result."
            )
            path = workspace / "handoff.md"
            required = [r"\b46\b", r"\b(?:2|two)\b", r"(?:£\s*10\b|\b10\s*GBP)"]
        else:
            run(
                "-p",
                "Field survey decisions for the final report. Use reference Reed-813 and leave site C14 "
                "alone. Deliver on June 7. Just acknowledge. Do not save files until I ask.",
            )
            lead = json.loads(run("--json", "seats").stdout)["seats"][0]["seat"]
            # Exceed the 32K recent history retained verbatim even at four bytes per token.
            log = "".join(f"Site C{i} morning count {i % 23} afternoon count {i % 13}\n" for i in range(3500))
            run(
                "--json",
                "seat",
                lead,
                "send",
                "The deadline is now June 9. Keep the other decisions. Just confirm receipt of the field log.\n"
                + log,
            )
            compact = run("--json", "seat", lead, "send", "/compact")
            if not json.loads(compact.stdout).get("covered_messages"):
                return compact, ["no history compacted"]
            result = run(
                "--json",
                "seat",
                lead,
                "send",
                "Write findings.md with our reference, the site we must "
                "leave alone, and the current deadline only, in month day format.",
            )
            path = workspace / "findings.md"
            required = [r"\bReed-813\b", r"\bC14\b", r"\bJune 0?9\b"]
    except subprocess.CalledProcessError as exc:
        result = subprocess.CompletedProcess([], exc.returncode, exc.stdout, "".join(trace))
        return result, ["scenario command failed: " + exc.cmd[1]]

    result.stderr = "".join(trace)
    text = path.read_text(errors="replace") if path.is_file() and not path.is_symlink() else ""
    missing = [pattern for pattern in required if not re.search(pattern, text, re.IGNORECASE)]
    if team:
        db = Path(env["HULL_DATA_DIR"]) / "hull.sqlite"
        with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
            reviewers = conn.execute(
                """
                SELECT seats.name, json_extract(block.value, '$.value.text')
                FROM seats JOIN runs ON seats.id = runs.seat_id
                JOIN transcripts ON transcripts.run_id = runs.id
                JOIN json_each(message_json, '$.content') AS block
                WHERE seats.id != ? AND runs.state = 'completed'
                  AND json_extract(message_json, '$.role') = 'assistant'
                  AND json_extract(block.value, '$.type') = 'text'
            """,
                (lead,),
            ).fetchall()
        if not any(
            name.lower() in text.lower() and re.search(r"\b46\b", answer or "") for name, answer in reviewers
        ):
            missing.append("named teammate who returned the count")
    elif re.search(r"\bJune 0?7\b", text, re.IGNORECASE):
        missing.append("superseded deadline retained")
    return result, missing
