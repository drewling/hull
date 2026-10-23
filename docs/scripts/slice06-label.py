#!/usr/bin/env python3
"""Slice 06 labeller. Stdlib only. Local use, not a CI gate.

Reads the local proof dir written by slice06-extract and labels each candidate
against the written rubric below, by calling an existing local login. It writes
labels to the same 0700 proof dir. It prints aggregate counts only. It never
prints record text, prompts or model output, and it never writes record text
anywhere except the proof dir.

Primary labeller: the local Codex login (ChatGPT backend, Responses API).
Second labeller: Gemini Pro through the existing local OpenRouter login.
Both logins are read at run time. Token values are never printed or written.

Rubric (the only label source; the model applies it, it does not invent labels):
  approve        the reply accepts the proposal as written
  reject         the reply declines the proposal
  redirect       the reply accepts the goal but changes the approach
  ask-more       the reply asks a question or wants more detail before deciding
  not-a-decision the reply is not an answer to the proposal (a new topic, a
                 statement, an acknowledgement with no decision, or unclear)

Scorable classes are approve, reject, redirect and ask-more. not-a-decision is
counted but never scored.
"""
from __future__ import annotations

import argparse
import json
import os
import random
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path

RUBRIC = {
    "approve": "The reply accepts the proposal as written.",
    "reject": "The reply declines the proposal.",
    "redirect": "The reply accepts the goal but changes the approach.",
    "ask-more": "The reply asks a question or wants more detail before deciding.",
    "not-a-decision": "The reply is not an answer to the proposal: a new topic, a statement, an acknowledgement with no decision, or unclear.",
}
LABELS = tuple(RUBRIC)
SCORABLE = ("approve", "reject", "redirect", "ask-more")
UNPARSABLE: list[str] = []
BATCH = 10
TRAIN_SAMPLE = 600
SECOND_SHARE = 0.10
SEED = 606

CODEX_URL = "https://chatgpt.com/backend-api/codex/responses"
CODEX_MODEL = "gpt-6.1-sol"
OPENROUTER_URL = "https://openrouter.ai/api/v1/chat/completions"
SECOND_MODEL = "google/gemini-2.5-pro"

INSTRUCTIONS = (
    "You label one decision per item. For each numbered item, read the PROPOSAL and the "
    "REPLY and choose exactly one label from this rubric:\n"
    + "\n".join(f"- {k}: {v}" for k, v in RUBRIC.items())
    + "\nReturn only a JSON object mapping each item number (as a string) to its label. "
    "No other text."
)

SECRET_SHAPES = re.compile(
    r"sk-[A-Za-z0-9_-]{20,}|oaiapp_[A-Za-z0-9]{10,}|ghp_[A-Za-z0-9]{20,}|gho_[A-Za-z0-9]{20,}"
    r"|xox[baprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}|-----BEGIN [A-Z ]*PRIVATE KEY-----"
    r"|eyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}"
    r"|[Bb]earer\s+[A-Za-z0-9._~+/=-]{20,}"
)


class RateLimited(Exception):
    pass


class PaymentRequired(Exception):
    pass


def codex_token() -> str:
    c = json.loads((Path.home() / ".codex" / "auth.json").read_text(encoding="utf-8"))
    return c["tokens"]["access_token"]


def _scrub(text: str, token: str) -> str:
    return text.replace(token, "<REDACTED>")


def _http_error(e: urllib.error.HTTPError, token: str) -> Exception:
    body = _scrub(e.read()[:300].decode("utf-8", "replace"), token)
    if e.code == 429:
        return RateLimited(f"HTTP 429 {body[:120]}")
    low = body.lower()
    if e.code == 402 or "payment" in low or "billing" in low or "quota" in low:
        return PaymentRequired(f"HTTP {e.code} {body[:120]}")
    return RuntimeError(f"HTTP {e.code} {body[:120]}")


def call_codex(prompt: str) -> str:
    tok = codex_token()
    body = {
        "model": CODEX_MODEL,
        "instructions": INSTRUCTIONS,
        "input": [{"role": "user", "content": [{"type": "input_text", "text": prompt}]}],
        "store": False,
        "stream": True,
    }
    req = urllib.request.Request(
        CODEX_URL,
        data=json.dumps(body).encode("utf-8"),
        method="POST",
        headers={"authorization": "Bearer " + tok, "content-type": "application/json"},
    )
    try:
        resp = urllib.request.urlopen(req, timeout=180)
    except urllib.error.HTTPError as e:
        raise _http_error(e, tok) from None
    parts: list[str] = []
    with resp:
        for raw in resp:
            line = raw.decode("utf-8", "replace").strip()
            if not line.startswith("data:"):
                continue
            payload = line[5:].strip()
            if payload == "[DONE]":
                break
            try:
                ev = json.loads(payload)
            except json.JSONDecodeError:
                continue
            if ev.get("type") == "response.output_text.delta":
                parts.append(ev.get("delta", ""))
    return "".join(parts)


def openrouter_key() -> str:
    a = json.loads((Path.home() / ".local" / "share" / "opencode" / "auth.json").read_text(encoding="utf-8"))
    entry = a["openrouter"]
    return entry.get("key") or entry.get("apiKey") or ""


def call_gemini_openrouter(prompt: str) -> str:
    # Second labeller from a different model family than the Codex primary. Routed by the local OpenRouter login.
    tok = openrouter_key()
    body = {
        "model": SECOND_MODEL,
        "max_tokens": 400,
        "messages": [{"role": "system", "content": INSTRUCTIONS}, {"role": "user", "content": prompt}],
    }
    req = urllib.request.Request(
        OPENROUTER_URL,
        data=json.dumps(body).encode("utf-8"),
        method="POST",
        headers={"authorization": "Bearer " + tok, "content-type": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=180) as resp:
            data = json.load(resp)
    except urllib.error.HTTPError as e:
        raise _http_error(e, tok) from None
    return data["choices"][0]["message"]["content"] or ""


def build_prompt(items: list[dict]) -> str:
    lines = []
    for n, it in enumerate(items):
        lines.append(f"ITEM {n}\nPROPOSAL:\n{it['input']}\nREPLY:\n{it['recorded_answer']}\n")
    return "\n".join(lines)


def parse_batch(raw: str, n: int) -> dict[int, str] | None:
    m = re.search(r"\{.*\}", raw, re.S)
    if not m:
        return None
    try:
        obj = json.loads(m.group(0))
    except json.JSONDecodeError:
        return None
    out: dict[int, str] = {}
    for k, v in obj.items():
        try:
            idx = int(k)
        except (TypeError, ValueError):
            continue
        label = str(v).strip().lower()
        if 0 <= idx < n and label in LABELS:
            out[idx] = label
    return out if len(out) == n else None


def label_items(items: list[dict], caller, tag: str, on_batch) -> dict[str, str]:
    """Label records in batches. Retry a bad batch once, then one item at a time.

    Each finished batch is passed to on_batch(rows, labels) so it is persisted before the next call.
    Returns record_id -> label for this run.
    """
    labels: dict[str, str] = {}
    total = len(items)
    for start in range(0, total, BATCH):
        chunk = items[start : start + BATCH]
        result = None
        for _ in range(2):
            raw = caller(build_prompt(chunk))
            result = parse_batch(raw, len(chunk))
            if result is not None:
                break
        batch_labels: dict[str, str] = {}
        if result is None:
            for it in chunk:
                raw = caller(build_prompt([it]))
                one = parse_batch(raw, 1)
                if one:
                    batch_labels[it["record_id"]] = one[0]
                else:
                    # Unparsable after retry. Never guess a label. Count it and report it.
                    UNPARSABLE.append(it["record_id"])
        else:
            for idx, label in result.items():
                batch_labels[chunk[idx]["record_id"]] = label
        labels.update(batch_labels)
        on_batch(chunk, batch_labels)
        done = min(start + BATCH, total)
        print(f"JCODE_PROGRESS {json.dumps({'current': done, 'total': total, 'unit': 'rows', 'message': tag})}", flush=True)
    return labels


def load(path: Path) -> list[dict]:
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]


def stratified_sample(rows: list[dict], k: int) -> list[dict]:
    """Proportional sample across source families, fixed seed, so train labels cover every family."""
    rng = random.Random(SEED)
    by: dict[str, list[dict]] = {}
    for r in rows:
        by.setdefault(r["source_family"], []).append(r)
    total = len(rows)
    out: list[dict] = []
    for fam in sorted(by):
        pool = by[fam]
        n = max(1, round(k * len(pool) / total)) if total else 0
        out += rng.sample(pool, min(n, len(pool)))
    return out


def second_sample(labelled: list[dict]) -> list[dict]:
    rng = random.Random(SEED + 1)
    k = max(1, round(len(labelled) * SECOND_SHARE)) if labelled else 0
    return rng.sample(labelled, min(k, len(labelled))) if k else []


def agreement(a: dict[str, str], b: dict[str, str]) -> tuple[int, int]:
    shared = [i for i in b if i in a]
    return sum(1 for i in shared if a[i] == b[i]), len(shared)


def redaction_gate(rows: list[dict]) -> list[dict]:
    """Last check before a model sees text: drop any row whose pair still shows a secret shape."""
    ok = []
    for r in rows:
        if SECRET_SHAPES.search(r["input"]) or SECRET_SHAPES.search(r["recorded_answer"] or ""):
            continue
        ok.append(r)
    return ok


def self_test() -> int:
    """Exercise parsing and unparsable handling with synthetic data and no network."""
    failures = []
    if parse_batch('{"0":"approve"}', 1) != {0: "approve"}:
        failures.append("valid synthetic label did not parse")

    UNPARSABLE.clear()
    persisted = []

    def invalid_response(_prompt: str) -> str:
        return "not a label response"

    labels = label_items(
        [{"record_id": "synthetic-id", "input": "synthetic proposal", "recorded_answer": "synthetic reply"}],
        invalid_response,
        "synthetic test",
        lambda rows, batch: persisted.append((rows, batch)),
    )
    if labels:
        failures.append("unparsable synthetic response was assigned a label")
    if UNPARSABLE != ["synthetic-id"]:
        failures.append("unparsable synthetic item was not counted")
    if len(persisted) != 1 or persisted[0][1]:
        failures.append("unparsable synthetic item was incorrectly persisted as labelled")
    if failures:
        print("self-test FAILED:", len(failures), "checks")
        return 1
    print("self-test passed: valid parse and unparsable item accounting, no network")
    return 0


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[1])
    ap.add_argument("--self-test", action="store_true", help="run synthetic checks without network access")
    ap.add_argument("--proof", default=str(Path.home() / ".hull-proof" / "slice06"))
    ap.add_argument("--phase", choices=["holdout", "train", "second"])
    ap.add_argument("--limit", type=int, default=0, help="label only the first N rows (testing)")
    args = ap.parse_args(argv)
    if args.self_test:
        return self_test()
    if args.phase is None:
        ap.error("--phase is required unless --self-test is used")

    proof = Path(args.proof)
    labels_dir = proof / "labels"
    labels_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.chmod(labels_dir, 0o700)
    out_path = labels_dir / f"{args.phase}.jsonl"

    if args.phase == "holdout":
        rows = [r for r in load(proof / "holdout.jsonl") if r.get("recorded_answer")]
        caller, tag = call_codex, "holdout labelling (codex)"
    elif args.phase == "train":
        rows = stratified_sample([r for r in load(proof / "train.jsonl") if r.get("recorded_answer")], TRAIN_SAMPLE)
        caller, tag = call_codex, "train sample labelling (codex)"
    else:
        first = {}
        for r in load(labels_dir / "holdout.jsonl"):
            first[r["record_id"]] = r["label"]
        pool = [r for r in load(proof / "holdout.jsonl") if r["record_id"] in first and r.get("recorded_answer")]
        rows = second_sample(pool)
        caller, tag = call_gemini_openrouter, "second labeller (gemini via openrouter)"

    # Resume: skip any record already labelled in an earlier run of this phase.
    done_ids = {r["record_id"] for r in load(out_path)}
    rows = [r for r in rows if r["record_id"] not in done_ids]
    rows = redaction_gate(rows)
    if args.limit:
        rows = rows[: args.limit]
    print(f"already labelled: {len(done_ids)}")
    print(f"rows to label: {len(rows)}")

    if not out_path.exists():
        out_path.touch(mode=0o600)
    os.chmod(out_path, 0o600)

    def persist(chunk: list[dict], batch_labels: dict[str, str]) -> None:
        # Append and flush after every batch so a stop or crash keeps finished work.
        with out_path.open("a", encoding="utf-8") as fh:
            for r in chunk:
                lab = batch_labels.get(r["record_id"])
                if lab is None:
                    continue
                fh.write(json.dumps({"record_id": r["record_id"], "group_id": r["group_id"],
                                     "split": r["split"], "label": lab, "phase": args.phase}) + "\n")
            fh.flush()
            os.fsync(fh.fileno())

    try:
        label_items(rows, caller, tag, persist)
    except (RateLimited, PaymentRequired) as e:
        # Stop and report. Finished batches are already on disk. Do not switch logins silently.
        print(f"STOPPED: {type(e).__name__}. Finished batches are saved; rerun resumes.")
        return 3

    final = load(out_path)
    counts = {k: 0 for k in LABELS}
    for r in final:
        counts[r["label"]] += 1
    for k in LABELS:
        print(f"label {k}: {counts[k]}")
    print(f"labelled total in file: {len(final)}")
    print(f"unparsable after retry (not labelled, not written): {len(UNPARSABLE)}")
    print(f"mode: wrote {out_path.name} to proof dir")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
