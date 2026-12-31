"""Reference evaluator of the guardrail rules (ADR-0063, docs/spec/guardrails.md).

Slow and readable on purpose: it fixes what a rule means. The gateway must give the same
answer for every vector in spec/fixtures/guardrails/0.1/vectors.json, which
spec/tools/validate_documents.py replays.

  request(dialect, body, levels)  -> what the rules on requests find in the body as received
  stream(events, levels)          -> what the rules on responses find, event by event
  mcp_request(...)                -> what every rule finds in a call to an MCP server
  mcp_result(result, levels)      -> what the rules on responses find in what the server gave
  labels(matches, unread)         -> the `guardrails` member of the receipt

`levels` is the list of rule sets of the chain, as in the snapshot: organization, project,
key. Every rule of every level applies.

Usage:
  python3 spec/tools/guardrails.py --card-odds
      print how often random digits pass for a card number, whole and in a stream
"""
import random
import re
import sys
from urllib.parse import unquote

LEVELS = ("organization", "project", "key")
LABEL_LEVEL = {"organization": "org", "project": "project", "key": "key"}
SEVERITY = {"flag": 0, "local": 1, "block": 2}
MAX_LABELS = 8
# How much of each block of a stream is kept, in characters, to find a match that spans events.
TAIL = 4096


# --------------------------------------------------------------------------- detectors
def luhn(digits):
    total = 0
    for i, c in enumerate(reversed(digits)):
        d = int(c) * (2 if i % 2 else 1)
        total += d - 9 if d > 9 else d
    return total % 10 == 0


def network(digits):
    """Prefix and length of a card network: Visa, Mastercard, American Express, Diners, Discover, JCB, UnionPay."""
    n, two, three, four = len(digits), int(digits[:2]), int(digits[:3]), int(digits[:4])
    return ((digits[0] == "4" and n in (13, 16, 19))
            or (n == 16 and (51 <= two <= 55 or 2221 <= four <= 2720))
            or (n == 15 and two in (34, 37))
            or (n == 14 and (300 <= three <= 305 or two in (36, 38, 39)))
            or (16 <= n <= 19 and (four == 6011 or 644 <= three <= 649 or two in (62, 65) or 3528 <= four <= 3589)))


def cards(text):
    """Card numbers inside a run of digits, as (start, end).

    The run may hold more than the number: "4111 1111 1111 1111 12/25". A card is one group
    of digits, or groups as they are printed: four digits, then groups of three to six.
    """
    groups = [m.span() for m in re.finditer("[0-9]+", text)]
    out, i = [], 0
    while i < len(groups):
        found, digits = None, ""
        for j in range(i, len(groups)):
            start, end = groups[j]
            if j > i and not (groups[i][1] - groups[i][0] == 4 and 3 <= end - start <= 6):
                break
            digits += text[start:end]
            if len(digits) > 19:
                break
            if len(digits) >= 13 and network(digits) and luhn(digits):
                found = j
        if found is None:
            i += 1
        else:
            out.append((groups[i][0], groups[found][1]))
            i = found + 1
    return out


def iban_valid(compact):
    if not 15 <= len(compact) <= 34:
        return False
    return int("".join(str(int(c, 36)) for c in compact[4:] + compact[:4])) % 97 == 1


def iban(text):
    """The longest prefix that is valid: the pattern can run into the next word in capitals."""
    ends = [i + 1 for i, c in enumerate(text) if c != " "]
    compact = text.replace(" ", "")
    return next(([(0, ends[n - 1])] for n in range(len(compact), 14, -1) if iban_valid(compact[:n])), [])


def phone(text):
    """The longest run of whole groups with 8 to 15 digits: another number may follow."""
    ends = [m.end() for m in re.finditer("[0-9]+", text)]
    return next(([(0, end)] for end in reversed(ends) if 8 <= len(re.sub("[^0-9]", "", text[:end])) <= 15), [])


def whole(text):
    return [(0, len(text))]


# Pattern and check: the check gives the valid parts of a match, or none.
DETECTORS = {
    "secret": [
        # The first line is enough: a private key is longer than the tail of a stream.
        (r"-----BEGIN [A-Z ]*PRIVATE KEY-----", whole),
        (r"\beyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}", whole),
        (r"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]{16,}", whole),
        (r"\b(?:sk-(?:ant-|proj-)?[A-Za-z0-9_-]{20,}|lgw_[A-Za-z0-9_]{20,}|AKIA[0-9A-Z]{16}"
         r"|gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{40,}|xox[abprs]-[A-Za-z0-9-]{10,}"
         r"|AIza[0-9A-Za-z_-]{35}|glpat-[A-Za-z0-9_-]{20,})", whole),
    ],
    "email": [(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}\b", whole)],
    "iban": [(r"\b[A-Z]{2}[0-9]{2}(?: ?[A-Z0-9]){11,30}\b", iban)],
    "card": [(r"\b[0-9](?:[ -]?[0-9]){12,}\b", cards)],
    "phone": [(r"\+[0-9]{1,3}(?:[ .-]?\(?[0-9]{1,4}\)?){2,5}[0-9]", phone)],
}


def scan(pattern, valid, text):
    """Ends of the valid matches. The search goes on from the end of the valid part: the pattern
    can run into the next IBAN. One that fails its check hides nothing: the search goes on from
    its second word, not from its end ("AB12 IT60 X054..."). Its matches have a maximum length,
    so the time stays linear; `cards` has already looked inside the whole run."""
    regex, position, ends = re.compile(pattern), 0, []
    while m := regex.search(text, position):
        parts = valid(m.group())
        ends += [m.start() + end for _, end in parts]
        if parts:
            position = m.start() + parts[-1][1]
        elif valid is iban:
            position = m.start() + re.match(r"\w+", m.group()).end()
        else:
            position = m.end()
    return ends


def find(check, text):
    """Ends of the matches of a text check, in order of search."""
    if check["type"] == "pattern":
        return [m.end() for m in re.finditer(check["pattern"], text)]
    return [end for name in check["detectors"] for pattern, valid in DETECTORS[name]
            for end in scan(pattern, valid, text)]


def count(check, text):
    """How many matches in a text of a request. A tool often gives JSON inside a string: a text
    with a backslash is read as it is and with the escapes decoded, and the higher count is the
    one that holds. The escape of "\\nIT60..." must not hide the IBAN."""
    readings = [text, unescape(text)] if "\\" in text else [text]
    if check["type"] == "pattern":
        return max(len(find(check, t)) for t in readings)
    return sum(max(len(find({**check, "detectors": [d]}, t)) for t in readings) for d in check["detectors"])


# ------------------------------------------------------------------------------- tools
def listed(entries, identifier):
    return any(identifier.startswith(e[:-1]) if e.endswith("*") else identifier == e for e in entries)


def forbidden(check, name, kind=None):
    """`kind` is the type of a tool the provider runs. A deny list looks at both, and an entry
    covers the versions of a type. An allow list trusts the name only when it is the type
    without its date (`web_search_20260318`): the client writes the name, the type decides what
    the provider does.

    The name of a remote MCP server is the prefix of its tools: a deny list takes it if one of
    them may be denied. The client writes that label too, so only the type allows it."""
    if "deny" in check:
        return (listed(check["deny"], name)
                or kind is not None and (listed(check["deny"], kind)
                                         or any(kind.startswith(e + "_") for e in check["deny"]))
                or kind == "mcp" and any(e.startswith(name) for e in check["deny"]))
    if kind is None:
        return not listed(check["allow"], name)
    return not (listed(check["allow"], kind) or (re.fullmatch(re.escape(name) + "_[0-9][0-9_]*", kind) and listed(check["allow"], name)))


def declared_tools(dialect, body, namespace=""):
    """Name and type of every declared tool, read where the dialect puts them. A tool in a
    namespace goes by its flattened name."""
    out = []
    for t in body.get("tools") or []:
        kind = t.get("type")
        if kind == "namespace" and dialect == "responses":
            out += declared_tools(dialect, t, f"{t['name']}__")
        elif dialect == "chat_completions":
            out.append((t[kind]["name"], None))
        elif kind == "mcp":
            out.append((f"mcp__{t.get('server_label', '')}__", kind))
        elif kind in (None, "function", "custom"):
            out.append((namespace + t["name"], None))
        else:
            out.append((t.get("name") or kind, kind))
    return out


# ------------------------------------------------------------------- text of a request
MEDIA = {"image": "image", "image_url": "image", "input_image": "image",
         "document": "document", "file": "document", "input_file": "document"}


ESCAPE = re.compile(r"\\(?:u([0-9a-fA-F]{4})|(.))", re.S)
# The start of an escape at the end of a fragment.
CUT_ESCAPE = re.compile(r"(?<!\\)(?:\\\\)*(\\(?:u[0-9a-fA-F]{0,3})?)$")


def unescape(raw):
    """JSON text with the escapes of its strings decoded: "\\nIT60..." must not hide an IBAN
    behind the letter of the escape."""
    def char(m):
        if m[1]:
            code = int(m[1], 16)
            return "\ufffd" if 0xD800 <= code <= 0xDFFF else chr(code)
        return {"n": "\n", "t": "\t", "r": "\r", "b": "\b", "f": "\f"}.get(m[2], m[2])
    return ESCAPE.sub(char, raw)


def texts(dialect, body):
    """Every text of the body, and the kinds of content that are not text."""
    found, unread = [], set()

    def opaque(node, keys):
        """Skips the fields the provider encrypted, when they are what they should be."""
        skip = [k for k in keys if isinstance(node.get(k), str)]
        if any(node[k] for k in skip):
            unread.add("encrypted")
        walk_fields(node, skip)

    def media(node, kind):
        """The node carries bytes or a pointer to them. Its other fields are read."""
        source = node.get("source")
        if node["type"] == "document" and isinstance(source, dict) and source.get("type") in ("text", "content"):
            return walk_fields(node, ())
        unread.add(kind)
        nested = [k for k in ("source", "file", "image_url") if isinstance(node.get(k), dict)]
        for holder in (node, *(node[k] for k in nested)):
            if holder is not None:
                strings = [k for k in ("data", "file_data", "image_url", "url") if isinstance(holder.get(k), str)]
                walk_fields(holder, strings + (nested if holder is node else []))
                for key in ("url", "image_url"):
                    address(holder.get(key))
        return None

    def address(value):
        if isinstance(value, str) and not value.startswith("data:"):
            found.append(value)

    def walk_fields(node, skip):
        for key, value in node.items():
            if key in skip:
                continue
            # What a tool gets or declares is data, whatever its fields are called.
            walk(value, key in ("input", "tools") and node is not body or key == "tools")

    def walk(node, data=False):
        if isinstance(node, str):
            found.append(node)
        elif isinstance(node, int) and not isinstance(node, bool):
            found.append(str(node))
        elif isinstance(node, list):
            for value in node:
                walk(value, data)
        elif isinstance(node, dict) and data:
            for value in node.values():
                walk(value, data)
        elif isinstance(node, dict):
            kind = node.get("type")
            if kind in MEDIA and ("source" in node or kind not in ("image", "document")):
                media(node, MEDIA[kind])
            else:
                # The signature of a thinking block carries the whole reasoning, encrypted.
                opaque(node, {"thinking": ("signature",), "redacted_thinking": ("data",)}.get(
                    kind, ("encrypted_content",)))

    if dialect == "embeddings":
        value = body.get("input")
        entries = value if isinstance(value, list) else [value]
        if any(isinstance(e, (int, list)) for e in entries):
            unread.add("tokens")
            body = {k: v for k, v in body.items() if k != "input"}
    # The fields of the body itself are never encrypted by a provider.
    walk_fields(body, ())
    return found, unread


# -------------------------------------------------------------------------- evaluation
def rules(levels, side):
    ordered = sorted(levels, key=lambda s: LEVELS.index(s["level"]))
    return [(s["level"], r) for s in ordered for r in s["rules"] if side in r["on"]]


def match(level, rule, side, count):
    return {"level": level, "rule": rule["name"], "action": rule["action"], "on": side, "matches": count}


def request(dialect, body, levels):
    """The matches and the unread kinds. The most severe action of the matches is applied."""
    active = rules(levels, "request")
    found, unread = texts(dialect, body)
    out = []
    for level, rule in active:
        check = rule["check"]
        if check["type"] == "tools":
            n = sum(forbidden(check, *t) for t in declared_tools(dialect, body))
        else:
            n = sum(count(check, text) for text in found)
        if n:
            out.append(match(level, rule, "request", n))
    reads_text = any(r["check"]["type"] != "tools" for _, r in active)
    return out, sorted(unread) if reads_text else []


def stream(events, levels):
    """The matches and the index of the event that is not sent, or None.

    An event is {"block": n, "text": "..."} for text, reasoning, refusals and the free text a
    tool gets; {"block": n, "arguments": "..."} for arguments in JSON, as the provider writes
    them; or {"block": n, "tool": "name"} when a call starts, with the flattened name
    (`namespace__name`) for a tool in a namespace. A whole response is checked as a stream with
    one event per block.
    """
    active = rules(levels, "response")
    counts = [0] * len(active)
    tails, cut = {}, {}
    for index, event in enumerate(events):
        stop = False
        if "arguments" in event:
            # An escape cut between two events waits for its end.
            raw = cut.pop(event["block"], "") + event["arguments"]
            if m := CUT_ESCAPE.search(raw):
                cut[event["block"]], raw = m[1], raw[:m.start(1)]
            event = {"block": event["block"], "text": unescape(raw)}
        for i, (_, rule) in enumerate(active):
            check = rule["check"]
            if check["type"] == "tools":
                hits = int("tool" in event and forbidden(check, event["tool"]))
            elif "text" in event:
                # Each rule has its own tail: after a match it starts again, so that a
                # match that grows with the next event counts once.
                tail = tails.get((i, event["block"]), "") + event["text"]
                ends = find(check, tail)
                hits = len(ends)
                tails[i, event["block"]] = tail[max(ends):] if ends else tail[-TAIL:]
            else:
                hits = 0
            counts[i] += hits
            stop |= hits > 0 and rule["action"] == "block"
        if stop:
            break
    else:
        index = None
    return [match(lv, r, "response", c) for (lv, r), c in zip(active, counts) if c], index


# ------------------------------------------------------------------- calls to MCP servers
def data(node):
    """Every string and whole number of a value, whatever its fields are called."""
    if isinstance(node, str):
        return [node]
    if isinstance(node, int) and not isinstance(node, bool):
        return [str(node)]
    values = node.values() if isinstance(node, dict) else node if isinstance(node, list) else ()
    return [text for value in values for text in data(value)]


def content(node):
    """The texts of a block of content, or of the contents of a resource, and what is binary."""
    if not isinstance(node, dict):
        return data(node), set()
    found, unread = [], set()
    binary = {"image": "image", "audio": "document"}.get(node.get("type") if isinstance(node.get("type"), str) else None)
    for key, value in node.items():
        if key == "data" and binary and isinstance(value, str):
            unread.add(binary)
        elif key == "blob" and isinstance(value, str):
            unread.add("document")
        elif key == "resource":
            texts_, unread_ = content(value)
            found, unread = found + texts_, unread | unread_
        else:
            found += data(value)
    return found, unread


def result_texts(result):
    found, unread = [], set()
    for key, value in result.items():
        # Words of the gateway: a rule on "private" must not stop every resource.
        if key in ("resultType", "cacheScope"):
            continue
        blocks = value if key in ("content", "contents", "messages") and isinstance(value, list) else None
        if blocks is None:
            found += data(value)
            continue
        for block in blocks:
            if key == "messages" and isinstance(block, dict):
                found += data({k: v for k, v in block.items() if k != "content"})
                inner = block.get("content")
                parts = inner if isinstance(inner, list) else [inner]
            else:
                parts = [block]
            for part in parts:
                texts_, unread_ = content(part)
                found, unread = found + texts_, unread | unread_
    return found, unread


def stopper(matches, on_premises):
    """The label of the rule that stops the call, or None. `local` stops the calls that leave."""
    stops = [m for m in matches if m["action"] == "block" or m["action"] == "local" and not on_premises]
    if not stops:
        return None
    first = max(stops, key=lambda m: SEVERITY[m["action"]])
    return f"{LABEL_LEVEL[first['level']]}/{first['rule']}"


def mcp_request(server, on_premises, tool, params, levels):
    """The matches of a call, the rule that stops it and whether a list shows the tool.

    The name of a tool is checked here by every rule on tools, whatever its `on`: the gateway
    runs the call. The address of a resource is read decoded, like the policies do."""
    if "uri" in params:
        params = {**params, "uri": unquote(params["uri"])}
    found = data(params)
    name = f"mcp__{server}__{tool}"
    out, of_the_name = [], []
    ordered = sorted(levels, key=lambda s: LEVELS.index(s["level"]))
    for level, rule in [(s["level"], r) for s in ordered for r in s["rules"]]:
        check = rule["check"]
        if check["type"] == "tools":
            n = int(tool is not None and forbidden(check, name))
        else:
            n = sum(count(check, text) for text in found) if "request" in rule["on"] else 0
        if n:
            out.append(match(level, rule, "request", n))
            if check["type"] == "tools":
                of_the_name.append(out[-1])
    return out, stopper(out, on_premises), stopper(of_the_name, on_premises) is None


def mcp_result(result, levels):
    """The matches, what no rule can read and the rule that stops the result. Every result,
    error or notification of the server is read on its own."""
    active = [(level, r) for level, r in rules(levels, "response") if r["check"]["type"] != "tools"]
    found, unread = result_texts(result)
    out = [match(level, r, "response", n) for level, r in active if (n := sum(count(r["check"], t) for t in found))]
    return out, sorted(unread) if active else [], stopper(out, True)


def outcome(matches):
    return max((m["action"] for m in matches), key=SEVERITY.get, default=None)


def labels(matches, unread):
    """At most MAX_LABELS labels, the most severe first, and how many were left out."""
    def of(action):
        return [f"{action}:{LABEL_LEVEL[m['level']]}/{m['rule']}" for m in matches
                if m["action"] == action and m["on"] == "request"]
    every = of("block") + of("local") + [f"unread:{k}" for k in unread] + of("flag")
    return every[:MAX_LABELS], max(0, len(every) - MAX_LABELS)


def card_odds(samples=100_000):
    rng = random.Random(1)
    for length in (16, 19):
        numbers = [str(rng.randint(1, 9)) + "".join(rng.choices("0123456789", k=length - 1)) for _ in range(samples)]
        grown = [[n[:k] for k in range(13, length + 1)] for n in numbers]
        print(f"{length} digits: checksum alone {sum(map(luhn, numbers)) / samples:.1%}, "
              f"digit by digit {sum(any(map(luhn, g)) for g in grown) / samples:.1%}, "
              f"digit by digit with the network {sum(any(map(cards, g)) for g in grown) / samples:.1%}")


if __name__ == "__main__":
    if sys.argv[1:] != ["--card-odds"]:
        sys.exit(__doc__)
    card_odds()
