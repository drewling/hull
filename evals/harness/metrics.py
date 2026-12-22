"""Read aggregate measurements from a completed eval's isolated store and debug trace."""
import json
from pathlib import Path
import re
import sqlite3
from contextlib import closing
from collections import Counter


def measure(data, stderr):
    db = (Path(data) / "hull.sqlite").resolve()
    with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
        rows = conn.execute("""
            SELECT model, context_total, input_tokens, cache_read_tokens,
                   cache_write_tokens, output_tokens, cost_microusd
              FROM usage ORDER BY id
        """).fetchall()
        actions = []
        errors = compactions = 0
        for (raw,) in conn.execute("SELECT message_json FROM transcripts ORDER BY id"):
            message = json.loads(raw)
            compactions += bool(message.get("covered_up_to"))
            for block in message["content"]:
                if block["type"] == "tool_call":
                    actions.append(block["value"]["name"])
                elif block["type"] == "tool_result":
                    errors += block["value"]["outcome"]["status"] != "success"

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
        "cost_microusd": sum(row[6] for row in rows) if rows and all(row[6] is not None for row in rows) else None,
        "calls": max(requests, len(rows)),
        "tool_calls": len(actions),
        "actions": actions,
        "errors": errors,
        "compactions": compactions,
        "sources": dict(sizes),
    }
