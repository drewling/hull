"""Strict stdlib reader for the known OpenRig judgment YAML shape, not general YAML."""
import datetime as dt
import hashlib
import json
from pathlib import Path
import re


class ReceiptError(ValueError):
    pass


FIELDS = {"version", "scope", "sequence", "operationId", "itemId", "itemRevision",
          "policyRevision", "policySource", "previous", "actor", "provenance", "at",
          "verdict", "reason", "evidence", "subject", "intent", "id"}
HEX = re.compile(r"[a-f0-9]{64}\Z")


def digest(value):
    # Rig hashes JSON.stringify(payload), preserving insertion order, not sorted keys.
    return hashlib.sha256(json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode("utf-8")).hexdigest()


def scalar(value):
    """Only JSON-compatible quoted strings or unambiguous plain strings."""
    if value.startswith('"'):
        result = json.loads(value)
        if not isinstance(result, str):
            raise ReceiptError("expected a string")
        return result
    if value.startswith("'"):
        if not re.fullmatch(r"'(?:[^']|'')*'", value):
            raise ReceiptError("invalid single-quoted scalar")
        return value[1:-1].replace("''", "'")
    if (not value or value[0] in "!&*{}[]|>@`%#\"'" or ": " in value
            or re.search(r"(?:^|\s)#(?:\s|$)", value)
            or value.lower() in ("null", "true", "false", "~")
            or re.fullmatch(r"[-+]?\d+(?:\.\d+)?", value)):
        raise ReceiptError("unsupported YAML scalar")
    return value


def string_field(line, prefix):
    if not line.startswith(prefix):
        raise ReceiptError("unexpected key or nesting: " + line)
    return scalar(line[len(prefix):])


def parse_receipt(text):
    match = re.match(r"\A---\n([\s\S]*?)\n---(?:\n|$)", text)
    if not match:
        raise ReceiptError("incomplete judgment frontmatter")
    lines = match[1].splitlines()
    record = {}
    index = 0
    while index < len(lines):
        line = lines[index]
        field = re.fullmatch(r"([A-Za-z]+):(?: (.*))?", line)
        if not field or field[1] not in FIELDS or field[1] in record:
            raise ReceiptError("unknown/duplicate key or nesting: " + line)
        key, value = field[1], field[2]
        index += 1
        if key == "evidence":
            if value == "[]":
                record[key] = []
                continue
            if value is not None:
                raise ReceiptError("expected evidence block list")
            evidence = []
            while index < len(lines) and lines[index].startswith(" "):
                ref = string_field(lines[index], "  - ref: ")
                index += 1
                if index == len(lines):
                    raise ReceiptError("missing evidence sha256")
                sha = string_field(lines[index], "    sha256: ")
                index += 1
                evidence.append({"ref": ref, "sha256": sha})
            record[key] = evidence
        elif key == "subject":
            if value is not None:
                raise ReceiptError("expected subject mapping")
            subject = {}
            while index < len(lines) and lines[index].startswith(" "):
                nested = re.fullmatch(r"  (kind|ref|comparison): (.+)", lines[index])
                if not nested or nested[1] in subject:
                    raise ReceiptError("unknown/duplicate subject key or nesting")
                subject[nested[1]] = scalar(nested[2])
                index += 1
            record[key] = subject
        elif key in ("version", "sequence"):
            if value is None or not re.fullmatch(r"[1-9][0-9]*", value):
                raise ReceiptError("expected positive integer: " + key)
            record[key] = int(value)
        elif key == "previous" and value == "null":
            record[key] = None
        else:
            if value is None:
                raise ReceiptError("expected scalar: " + key)
            # YAML.stringify folds long plain/quoted reason strings with two spaces.
            # Other multiline/block shapes deliberately fail rather than guess.
            if key == "reason":
                while index < len(lines) and lines[index].startswith("  "):
                    continuation = lines[index]
                    if continuation.startswith("   ") or not continuation.strip():
                        raise ReceiptError("unsupported reason indentation")
                    value += " " + continuation[2:]
                    index += 1
            record[key] = scalar(value)
    if set(record) != FIELDS:
        raise ReceiptError("missing judgment fields")
    return record


def read_receipt(path, scope):
    record = parse_receipt(path.read_text())
    if record["version"] != 1 or record["scope"] != scope:
        raise ReceiptError("unsupported version or wrong scope")
    for key in FIELDS - {"version", "sequence", "evidence", "subject", "previous"}:
        if not isinstance(record[key], str) or not record[key].strip():
            raise ReceiptError("invalid string field: " + key)
    for key in ("id", "itemRevision", "policyRevision", "intent"):
        if not HEX.fullmatch(record[key]):
            raise ReceiptError("invalid hash field: " + key)
    if record["previous"] is not None and not HEX.fullmatch(record["previous"]):
        raise ReceiptError("invalid previous hash")
    if record["verdict"] not in ("accept", "reject", "withdraw"):
        raise ReceiptError("invalid verdict")
    try:
        dt.datetime.fromisoformat(record["at"].replace("Z", "+00:00"))
    except ValueError as error:
        raise ReceiptError("invalid timestamp") from error
    subject = record["subject"]
    if (not {"kind", "ref"} <= set(subject) or subject["kind"] not in ("artifact", "commit", "patch-equivalent")
            or any(not isinstance(v, str) or not v.strip() for v in subject.values())):
        raise ReceiptError("invalid subject")
    if any(not e["ref"] or not HEX.fullmatch(e["sha256"]) for e in record["evidence"]):
        raise ReceiptError("invalid evidence")
    payload = {key: value for key, value in record.items() if key != "id"}
    if digest(payload) != record["id"]:
        raise ReceiptError("judgment receipt content hash mismatch")
    return record


def policy(root, base):
    for relative in (base / "slice.yaml", base.parent.parent / "mission.yaml", Path("project.yaml")):
        text = (root / relative).read_text()
        matches = list(re.finditer(r"(?m)^proofPolicy:\s*$", text))
        if not matches:
            continue
        if len(matches) != 1:
            raise ReceiptError("duplicate proofPolicy")
        tail = text[matches[0].end():].splitlines()
        block = []
        for line in tail:
            if not line.strip() or line.lstrip().startswith("#"):
                continue
            if not line.startswith(" "):
                break
            block.append(line)
        if not block or block[0] != "  judges:":
            raise ReceiptError("unsupported proofPolicy shape")
        judges = [string_field(line, "    - ") for line in block[1:]]
        if not judges:
            raise ReceiptError("empty proofPolicy judges")
        judges = sorted(set(judges))
        return relative.as_posix(), judges, digest(judges)
    raise ReceiptError("missing proofPolicy")


def validate_current(root, base, item, receipt):
    source, judges, revision = policy(root, base)
    expected = digest([base.as_posix(), item["id"], item["text"], revision])
    if (receipt["itemRevision"] != expected or receipt["policyRevision"] != revision
            or receipt["policySource"] != source):
        raise ReceiptError("current item/policy revision mismatch")
    if receipt["verdict"] != "accept":
        return
    if receipt["actor"] not in judges or not receipt["evidence"]:
        raise ReceiptError("acceptance actor/evidence not authorized by current policy")
    for evidence in receipt["evidence"]:
        # Current Hull receipts use whole files. Addressed fragments need rig's
        # section resolver, not an approximate offline implementation.
        if "#" in evidence["ref"]:
            raise ReceiptError("addressed evidence unsupported; use whole-file immutable evidence")
        target = (root / evidence["ref"]).resolve()
        if not target.is_relative_to(root.resolve()) or not target.is_file():
            raise ReceiptError("evidence missing or outside repository")
        if hashlib.sha256(target.read_bytes()).hexdigest() != evidence["sha256"]:
            raise ReceiptError("current acceptance evidence hash mismatch")
