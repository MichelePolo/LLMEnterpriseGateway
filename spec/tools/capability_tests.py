"""Reference evaluation of the capability tests (ADR-0056, docs/spec/capability-tests.md).

A capability test sends the requests of one probe of the suite
(spec/fixtures/capability-tests/0.1/suite.json) to a deployment and judges what came back.
This module is the reference for three things the node and the control plane must do the
same way:

  evaluate()   the outcome and code of a probe from what the node saw for each request
  estimate()   the cost ceiling of a set of probes from a price of the snapshot
  allowed()    whether the cost cap lets the next request go

Evaluation of one request, in this order (the first rule that decides wins):

  1. a node condition (budget, cost cap, snapshot, expiry...)          -> inconclusive
  2. a parameter_dropped warning of the adapter on a field of the
     probe's feature, or without a field, before sending               -> failed dropped_by_adapter
  3. a canonical error, also inside a stream: by category              -> see CATEGORY
  4. a stream without response_end                                     -> inconclusive stream_interrupted
     tool argument fragments that do not give the final call            -> failed stream_mismatch
  5. the same warning on the response                                  -> failed dropped_by_adapter
  6. stop reason refusal or content_filter, or a refusal block         -> inconclusive refused
     stop reason context_exceeded                                      -> inconclusive context_exceeded
  7. the condition of the probe on the first choice; when it fails and
     the stop reason is max_tokens                                     -> inconclusive truncated

A probe with two requests (vision) takes the worst outcome: failed, then inconclusive, then
passed; the code is the one of the first request with that outcome. The node stops a probe at
its first failed request, or at a node condition: the outcome cannot get better.

Usage:
  python3 spec/tools/capability_tests.py
      check the suite and replay the cases; spec/tools/validate_documents.py does the same
"""
import base64
import json
import pathlib
import re
import struct
import sys
import zlib
from decimal import ROUND_CEILING, Decimal

from jsonschema import Draft202012Validator

ROOT = pathlib.Path(__file__).resolve().parents[2]
SUITE = "spec/fixtures/capability-tests/0.1/suite.json"
CASES = "spec/fixtures/capability-tests/0.1/cases.json"
SUITE_SCHEMA = "spec/schemas/capability-tests/0.1/suite.schema.json"
CASES_SCHEMA = "spec/schemas/capability-tests/0.1/cases.schema.json"
RESULT_SCHEMA = "spec/schemas/capability-tests/0.1/result.schema.json"
CANONICAL = "spec/schemas/canonical/0.2"

COLORS = ("red", "green", "blue", "yellow")
TOOL_NAME = "record_number"
TOOL_VALUE = 7

# Canonical error category -> (outcome, code).
CATEGORY = {
    "invalid_request": ("failed", "rejected_by_provider"),
    "unsupported_feature": ("failed", "dropped_by_adapter"),
    "authentication": ("inconclusive", "credentials"),
    "permission": ("inconclusive", "credentials"),
    "not_found": ("inconclusive", "model_not_found"),
    "rate_limited": ("inconclusive", "rate_limited"),
    "quota_exceeded": ("inconclusive", "rate_limited"),
    "timeout": ("inconclusive", "timeout"),
    "provider_error": ("inconclusive", "provider_error"),
    "provider_overloaded": ("inconclusive", "provider_error"),
    "internal": ("inconclusive", "provider_error"),
    "context_exceeded": ("inconclusive", "context_exceeded"),
    "content_filter": ("inconclusive", "refused"),
}
RANK = {"failed": 0, "inconclusive": 1, "passed": 2}
DECIMALS = Decimal("0.0000000001")
MILLION = Decimal(1_000_000)


def png(rgb, size=64):
    """The PNG of a solid color, byte for byte: no ancillary chunks, zlib level 9."""
    raw = b"".join(b"\x00" + bytes(rgb) * size for _ in range(size))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(raw, 9))
            + chunk(b"IEND", b""))


def load(path):
    """A JSON document as RFC 8259 reads it: Python would accept NaN, the nodes would not."""
    return strict_json((ROOT / path).read_text())


def probe_of(suite, name):
    return next(p for p in suite["probes"] if p["name"] == name)


def request_of(suite, probe, index, colors=None, api_key_id="cpt_0123456789"):
    """The canonical request the node sends: the template plus id, model and client."""
    req = json.loads(json.dumps(probe["requests"][index]["request"]))
    slot = probe["requests"][index].get("color_slot")
    if slot is not None:
        color = (colors or ["red", "blue"])[slot]
        for message in req["messages"]:
            for block in message["content"]:
                if block.get("type") == "image" and block["source"].get("data") == "<color>":
                    block["source"]["data"] = suite["colors"][color]["png_base64"]
    return {"id": f"req_{probe['name']}_{index}", "model": "upstream-model", **req,
            "client": {"dialect": "chat_completions", "api_key_id": api_key_id}}


def without_indices(field):
    """messages[0].content[1] becomes messages[].content[], as the receipt writes it."""
    return re.sub(r"\[[0-9]+\]", "[]", field)


def is_feature(warning, fields):
    """A warning counts for the probe when the adapter dropped a parameter of the feature: code
    parameter_dropped, and no field or one of the probe's fields or a field inside one of them,
    compared without indices. Other warnings, like an approximated parameter or a dropped
    temperature, are recorded only."""
    if warning["code"] != "parameter_dropped":
        return False
    field = warning.get("field")
    if field is None:
        return True
    field = without_indices(field)
    return any(field == f or field.startswith(f + ".") or field.startswith(f + "[") for f in fields)


def reassemble(events):
    """A canonical stream as a response: the blocks of block_end in order, the stop reason of
    choice_end, the usage and warnings of response_end. Returns (response, outcome) where
    outcome is set when the stream decides by itself."""
    blocks, deltas, stop, end = {}, {}, None, None
    for e in events:
        kind = e["type"]
        if kind == "error":
            return None, CATEGORY.get(e["error"]["category"], ("inconclusive", "provider_error"))
        if e.get("choice", 0) != 0:
            continue
        if kind == "tool_input_delta":
            deltas.setdefault(e["index"], []).append(e["raw"])
        elif kind == "block_end":
            blocks[e["index"]] = e["block"]
        elif kind == "choice_end":
            stop = e["stop_reason"]
        elif kind == "response_end":
            end = e
    if end is None:
        return None, ("inconclusive", "stream_interrupted")
    for index, parts in deltas.items():
        block = blocks.get(index)
        if block is None or block.get("type") != "tool_use" or block["input"]["raw"] != "".join(parts):
            return None, ("failed", "stream_mismatch")
    response = {
        "choices": [{"index": 0, "output": {"role": "assistant",
                                            "content": [blocks[i] for i in sorted(blocks)]},
                     "stop_reason": stop or "end_turn"}],
        "usage": end["usage"],
    }
    if end.get("warnings"):
        response["warnings"] = end["warnings"]
    return response, None


def strict_json(text):
    """JSON as RFC 8259 reads it: no NaN or Infinity."""
    def refuse(constant):
        raise ValueError(constant)
    return json.loads(text, parse_constant=refuse)


def condition(probe, response, color):
    """The condition of the probe on the first choice: (outcome, code)."""
    choice = response["choices"][0]
    content = choice["output"]["content"]
    name = probe["name"]
    if name in ("tools", "streaming_tools"):
        calls = [b for b in content if b["type"] == "tool_use"]
        if not calls:
            return "failed", "no_tool_call"
        if len(calls) > 1:
            return "failed", "extra_tool_calls"
        call = calls[0]
        if call["name"] != TOOL_NAME:
            return "failed", "wrong_tool"
        schema = probe["requests"][0]["request"]["tools"][0]["parameters"]
        try:
            value = strict_json(call["input"]["raw"]) if call["input"]["kind"] == "json" else None
        except ValueError:
            value = None
        if value is None or not Draft202012Validator(schema).is_valid(value):
            return "failed", "invalid_arguments"
        if value["n"] != TOOL_VALUE:
            return "failed", "wrong_value"
        return "passed", "ok"
    text = "".join(b["text"] for b in content if b["type"] == "text")
    if name == "structured_output":
        schema = probe["requests"][0]["request"]["output_format"]["schema"]
        try:
            value = strict_json(text)
        except ValueError:
            return "failed", "invalid_json"
        if not Draft202012Validator(schema).is_valid(value):
            return "failed", "schema_mismatch"
        return "passed", "ok"
    if name == "vision":
        named = {w for w in re.findall(r"[a-z]+", text.lower()) if w in COLORS}
        return ("passed", "ok") if named == {color} else ("failed", "wrong_color")
    if name == "reasoning":
        if any(b["type"] in ("reasoning", "redacted_reasoning") for b in content) \
                or response["usage"].get("reasoning_tokens", 0) > 0:
            return "passed", "ok"
        return "failed", "no_reasoning"
    raise ValueError(f"unknown probe {name}")


def evaluate_one(probe, observation, color=None):
    """The outcome of one request of a probe."""
    if "node" in observation:
        return "inconclusive", observation["node"]
    fields = probe["feature_fields"]
    if any(is_feature(w, fields) for w in observation.get("request_warnings") or []):
        return "failed", "dropped_by_adapter"
    if "error" in observation:
        return CATEGORY.get(observation["error"]["category"], ("inconclusive", "provider_error"))
    if "stream" in observation:
        response, decided = reassemble(observation["stream"])
        if decided:
            return decided
    else:
        response = observation.get("response")
        if response is None:
            raise ValueError("an observation without response, stream, error or node")
    if any(is_feature(w, fields) for w in response.get("warnings", [])):
        return "failed", "dropped_by_adapter"
    choice = response["choices"][0]
    if choice["stop_reason"] in ("refusal", "content_filter") \
            or any(b["type"] == "refusal" for b in choice["output"]["content"]):
        return "inconclusive", "refused"
    if choice["stop_reason"] == "context_exceeded":
        return "inconclusive", "context_exceeded"
    outcome, code = condition(probe, response, color)
    if outcome == "failed" and choice["stop_reason"] == "max_tokens":
        return "inconclusive", "truncated"
    return outcome, code


def evaluate(probe, observations, colors=None):
    """The outcome of a probe: the worst of its requests, with the code of the first of them."""
    results = []
    for index, observation in enumerate(observations):
        slot = probe["requests"][index].get("color_slot")
        results.append(evaluate_one(probe, observation, colors[slot] if slot is not None else None))
    worst = min(results, key=lambda r: RANK[r[0]])[0]
    return next(r for r in results if r[0] == worst)


def money(value):
    """A decimal rounded up to 10 places, written without exponent or trailing zeros."""
    value = value.quantize(DECIMALS, rounding=ROUND_CEILING)
    text = format(value, "f")
    return text.rstrip("0").rstrip(".") if "." in text else text


def request_ceiling(request, price):
    p = {k: Decimal(price.get(k, "0")) for k in ("input_per_mtok", "output_per_mtok", "per_request")}
    out = request["request"]["generation"]["max_output_tokens"]
    return (request["input_tokens_estimate"] * p["input_per_mtok"] / MILLION
            + out * p["output_per_mtok"] / MILLION + p["per_request"])


def estimate(suite, probes, price):
    """The cost ceiling of these probes, or None without a price."""
    if price is None:
        return None
    total = sum((request_ceiling(r, price) for name in probes for r in probe_of(suite, name)["requests"]),
                Decimal(0))
    return money(total)


def confirmation(local, amount):
    if local:
        return "none"
    return "accept_unknown_cost" if amount is None else "max_cost"


def allowed(suite, probe_name, index, price, spent, max_cost):
    """The cap: the spending so far plus the worst case of the next request within max_cost."""
    request = probe_of(suite, probe_name)["requests"][index]
    return Decimal(spent) + request_ceiling(request, price) <= Decimal(max_cost)


def validator(path):
    schema = load(path)
    Draft202012Validator.check_schema(schema)
    return Draft202012Validator(schema)


def canonical_validators():
    """Validators of the canonical schemas, resolving their references to the shared file."""
    from referencing import Registry, Resource
    registry = Registry()
    schemas = {}
    for f in sorted((ROOT / CANONICAL).glob("*.schema.json")):
        doc = json.loads(f.read_text())
        registry = registry.with_resource(doc["$id"], Resource.from_contents(doc))
        schemas[f.name] = doc
    return {name: Draft202012Validator(doc, registry=registry) for name, doc in schemas.items()}


def check():
    """Errors of the suite and of the cases: (documents checked, errors)."""
    errors = checked = 0

    def report(where, message):
        nonlocal errors
        errors += 1
        print(f"{where}: {message}")

    suite, cases = load(SUITE), load(CASES)
    for path, doc, schema in ((SUITE, suite, SUITE_SCHEMA), (CASES, cases, CASES_SCHEMA)):
        checked += 1
        for e in validator(schema).iter_errors(doc):
            report(path, f"{'/'.join(map(str, e.absolute_path))}: {e.message}")
    if errors:
        return checked, errors
    validator(RESULT_SCHEMA)
    if cases["suite_version"] != suite["suite_version"]:
        report(CASES, f"suite {cases['suite_version']}, non {suite['suite_version']}")

    names = [p["name"] for p in suite["probes"]]
    if len(set(names)) != len(names):
        report(SUITE, "prove con lo stesso nome")
    for name, color in suite["colors"].items():
        if base64.b64decode(color["png_base64"]) != png(color["rgb"]):
            report(SUITE, f"il PNG di {name} non è quello di {color['rgb']}")

    canonical = canonical_validators()
    for probe in suite["probes"]:
        slots = [r.get("color_slot") for r in probe["requests"]]
        if (probe["name"] == "vision") != (slots == [0, 1]):
            report(SUITE, f"{probe['name']}: color_slot solo per vision, 0 e 1")
        for index, _ in enumerate(probe["requests"]):
            checked += 1
            for e in canonical["request.schema.json"].iter_errors(request_of(suite, probe, index)):
                report(SUITE, f"{probe['name']}[{index}]: {'/'.join(map(str, e.absolute_path))}: {e.message}")

    result = validator(RESULT_SCHEMA)
    seen = set()
    for case in cases["cases"]:
        checked += 1
        where = f"{CASES}: «{case['name']}»"
        probe = probe_of(suite, case["probe"])
        observations = case["observations"]
        if len(observations) > len(probe["requests"]) or (
                len(observations) < len(probe["requests"]) and "node" not in observations[-1]
                and evaluate_one(probe, observations[-1], (case.get("colors") or [None])[0])[0] != "failed"):
            report(where, f"{len(observations)} osservazioni per {len(probe['requests'])} richieste: "
                          "una prova si ferma prima solo dopo un fallimento o una condizione del nodo")
            continue
        if (probe["name"] == "vision") != ("colors" in case):
            report(where, "colors solo per vision")
            continue
        for obs in case["observations"]:
            for key, schema in (("response", "response.schema.json"), ("error", "error.schema.json")):
                if key in obs:
                    for e in canonical[schema].iter_errors(obs[key]):
                        report(where, f"{key}: {'/'.join(map(str, e.absolute_path))}: {e.message}")
            for event in obs.get("stream", []):
                for e in canonical["stream-event.schema.json"].iter_errors(event):
                    report(where, f"stream: {e.message}")
            for w in obs.get("request_warnings") or []:
                for e in canonical["canonical.schema.json"].evolve(
                        schema={"$ref": canonical["canonical.schema.json"].schema["$id"] + "#/$defs/Warning"}
                ).iter_errors(w):
                    report(where, f"request_warnings: {e.message}")
        record = {"name": case["probe"], "outcome": case["outcome"], "code": case["code"],
                  "requests": len(case["observations"]), "duration_ms": 0}
        for e in result.iter_errors(record):
            report(where, f"esito non valido: {e.message}")
        got = evaluate(probe, case["observations"], case.get("colors"))
        if got != (case["outcome"], case["code"]):
            report(where, f"il riferimento dice {got}, il caso {(case['outcome'], case['code'])}")
        seen.add(case["code"])
    codes = set(result.schema["$defs"]["ProbeResult"]["properties"]["code"]["enum"])
    missing = codes - seen
    if missing:
        report(CASES, f"codici senza un caso: {sorted(missing)}")

    for e in cases["estimates"]:
        checked += 1
        amount = estimate(suite, e["probes"], e.get("price"))
        if amount != e.get("amount"):
            report(f"{CASES}: stima «{e['name']}»", f"il riferimento dice {amount}, il caso {e.get('amount')}")
        if confirmation(e["local"], amount) != e["confirmation"]:
            report(f"{CASES}: stima «{e['name']}»",
                   f"conferma {confirmation(e['local'], amount)}, il caso {e['confirmation']}")
    for c in cases["caps"]:
        checked += 1
        got = allowed(suite, c["probe"], c["request"], c["price"], c["spent"], c["max_cost"])
        if got != c["allowed"]:
            report(f"{CASES}: tetto «{c['name']}»", f"il riferimento dice {got}, il caso {c['allowed']}")
    return checked, errors


def main():
    checked, errors = check()
    print(f"{checked} documenti controllati, {errors} errori")
    sys.exit(1 if errors or not checked else 0)


if __name__ == "__main__":
    main()
