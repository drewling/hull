"""Paired live runs. The observed range is descriptive, not a confidence interval."""

from collections import Counter
from statistics import mean


def breakdown(rows):
    completed = sum(row["passed"] for row in rows)
    metrics = [row["metrics"] for row in rows]
    result = {
        "completed": completed,
        "attempts": len(rows),
        "seconds": round(sum(row["seconds"] for row in rows), 2),
    }
    for key in ("input", "cached", "output", "calls", "tool_calls", "cost_microusd"):
        values = [(item or {}).get(key) for item in metrics]
        result[key] = sum(values) if None not in values else None
    for key in ("input", "cost_microusd", "seconds"):
        total = result[key]
        result[key + "_per_completion"] = (
            round(total / completed, 2) if completed and total is not None else None
        )
    return result


def summarize(first, second):
    def sample(rows):
        return Counter((row["task"], row["repeat"], tuple(row["abilities"])) for row in rows)

    if not first or sample(first) != sample(second):
        raise ValueError("compare the same tasks and repeats on both builds")
    for task in {row["task"] for row in first}:
        models = {
            tuple(row["metrics"]["models"])
            for row in first + second
            if row["task"] == task and row["metrics"] and row["metrics"]["models"]
        }
        if len(models) > 1:
            raise ValueError(f"model changed during {task}: {sorted(models)}")

    report = {}
    for name, rows in (("before", first), ("after", second)):
        abilities = {}
        for ability in sorted({a for row in rows for a in row["abilities"]}):
            subset = [row for row in rows if ability in row["abilities"]]
            rates = [
                round(100 * mean(row["passed"] for row in subset if row["repeat"] == repeat), 2)
                for repeat in sorted({row["repeat"] for row in subset})
            ]
            abilities[ability] = {
                **breakdown(subset),
                "pass_percent_by_repeat": rates,
                "spread_points": round(max(rates) - min(rates), 2),
            }
        report[name] = {
            "abilities": abilities,
            "cost": breakdown(rows),
            "failures": [
                {"task": row["task"], "repeat": row["repeat"], "receipt": row["receipt"]}
                for row in rows
                if not row["passed"]
            ],
        }
    return report
