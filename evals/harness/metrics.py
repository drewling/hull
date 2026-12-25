"""Read aggregate measurements from a completed eval's isolated store and debug trace."""

import json
import re
import sqlite3
from collections import Counter
from contextlib import closing
from pathlib import Path


def measure(data, stderr, retry):
    db = (Path(data) / "hull.sqlite").resolve()
    with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
        rows = conn.execute("""
            SELECT model, context_total, input_tokens, cache_read_tokens,
                   cache_write_tokens, output_tokens, cost_microusd
              FROM usage ORDER BY id
        """).fetchall()
        actions = []
        calls = {}
        trace = []
        shell_failed = shell_recovered = False
        errors = compactions = 0
        for (raw,) in conn.execute("SELECT message_json FROM transcripts ORDER BY id"):
            message = json.loads(raw)
            compactions += bool(message.get("covered_up_to"))
            for block in message["content"]:
                if block["type"] == "tool_call":
                    call = block["value"]
                    calls[call["id"]] = call
                    actions.append(call["name"])
                elif block["type"] == "tool_result":
                    result = block["value"]
                    call = calls.get(result["call_id"], {})
                    name = call.get("name", "unknown")
                    status = result["outcome"]["status"]
                    errors += status != "success"
                    trace.append((name, status))
                    if name == "shell" and retry and retry in call["arguments"].get("command", ""):
                        shell_recovered |= shell_failed and status == "success"
                        shell_failed |= status == "error"

    sizes = Counter()
    requests = 0
    for line in stderr.splitlines():
        if "provider request serialized sizes" in line:
            requests += 1
            plain = re.sub(r"\x1b\[[0-9;]*m", "", line)
            sizes.update({k: int(v) for k, v in re.findall(r"(\w+)_bytes=(\d+)", plain)})
    if "seat" in sizes:
        sizes["base"] = sizes.pop("system") - sizes["seat"] - sizes["file"] - sizes["index"]
        sizes["schema"] -= sizes["mcp"]
    return {
        "models": sorted({row[0] for row in rows}),
        "first": rows[0][1] if rows else None,
        "peak": max((row[1] for row in rows if row[1] is not None), default=None),
        "input": sum(row[2] + row[3] + row[4] for row in rows),
        "cached": sum(row[3] for row in rows),
        "output": sum(row[5] for row in rows),
        "cost_microusd": sum(row[6] for row in rows)
        if rows and all(row[6] is not None for row in rows)
        else None,
        "calls": max(requests, len(rows)),
        "tool_calls": len(actions),
        "trace": trace,
        "successful_actions": sorted({name for name, status in trace if status == "success"}),
        "shell_recovered": shell_recovered,
        "errors": errors,
        "compactions": compactions,
        "sources": dict(sizes),
    }
