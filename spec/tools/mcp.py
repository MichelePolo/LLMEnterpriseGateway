"""Reference implementation of the MCP gateway rules (ADR-0064, docs/spec/mcp.md).

Slow and readable on purpose. The gateway must give the same answer for every vector in
spec/fixtures/mcp/0.1/vectors.json, which spec/tools/validate_documents.py replays.

  problem(kind, definition)          -> why a definition cannot be approved, or None
  matches(template, uri)             -> whether a template admits an address
  encode(value) / decode(value)      -> the Base64 form of Mcp-Name and Mcp-Param-*
  parameter_headers(schema, args)    -> the Mcp-Param-* headers of a call
  answer(server, method, headers, body, forbidden)
                                     -> (status, body) of what the node answers without
                                        calling the server; FORWARD when it would call it
  outbound(server, body)             -> what the node sends to a server of the new protocol
  deliver(server, body, reply)       -> the message for the client, or the code of the stop
  stopped(body, code, text)          -> the message for the client of a stopped call

`server` is an entry of `mcp_servers` of the snapshot; `forbidden` holds the names and the
decoded addresses that the policies and the guardrails take away from the key.
"""
import base64
import json
import re

MODERN = "2026-07-28"
LEGACY = ("2025-11-25", "2025-06-18", "2025-03-26")
META = "io.modelcontextprotocol/"
FORWARD = "forward"
CLIENT_INFO = {"name": "llm-enterprise-gateway", "version": "0.0.0"}
MAX_DEFINITION = 64 * 1024
# Deeper, a definition that parses alone could make the whole snapshot unreadable.
MAX_DEPTH = 64
MAX_URI = 2048
SAFE_INTEGER = 2**53 - 1
# (list method, member of the snapshot and of the answer, key of the element)
LISTS = {
    "tools/list": ("tools", "tools", "name"),
    "resources/list": ("resources", "resources", "uri"),
    "resources/templates/list": ("resource_templates", "resourceTemplates", "uriTemplate"),
    "prompts/list": ("prompts", "prompts", "name"),
}
CALLS = {"tools/call": "name", "resources/read": "uri", "prompts/get": "name"}
# The member a result must have.
CONTENT = {"tools/call": "content", "resources/read": "contents", "prompts/get": "messages"}
STOPS = {"guardrail_blocked": 40001, "rate_limited": 42901, "server_unavailable": 50201,
         "server_unauthorized": 50202, "server_invalid_response": 50203, "response_too_large": 50204,
         "input_not_allowed": 50205, "timeout": 50401}


# --------------------------------------------------------------------------- addresses
def parse_template(template):
    """The template as literals and (operator, name) pairs, or None if it is not supported."""
    parts = re.split(r"(\{[^{}]*\})", template)
    out, names = [], set()
    for part in parts:
        if not part:
            continue
        if not part.startswith("{"):
            if "{" in part or "}" in part:
                return None
            out.append(part)
            continue
        m = re.fullmatch(r"\{(\+?)([A-Za-z0-9_]+)\}", part)
        if not m or m.group(2) in names or (out and isinstance(out[-1], tuple)):
            return None
        names.add(m.group(2))
        out.append((m.group(1), m.group(2)))
    if not names or not re.match(r"[A-Za-z][A-Za-z0-9+.-]*:", out[0] if isinstance(out[0], str) else ""):
        return None
    return out


def well_formed(uri):
    return 0 < len(uri) <= MAX_URI and not re.search(r"[\x00-\x20\x7f-\x9f\\]|\s", uri)


def readable(uri):
    """The address decoded once, or None when it has no single reading: a `%` that opens no
    pair, bytes that are not UTF-8, or pairs that are still there after decoding."""
    if re.search(r"%(?![0-9A-Fa-f]{2})", uri):
        return None
    raw = re.sub(rb"%([0-9A-Fa-f]{2})", lambda m: bytes([int(m.group(1), 16)]), uri.encode())
    try:
        text = raw.decode()
    except UnicodeDecodeError:
        return None
    return None if re.search(r"%[0-9A-Fa-f]{2}", text) else text


def matches(template, uri):
    parts = parse_template(template)
    text = readable(uri)
    if parts is None or text is None or not well_formed(uri):
        return False
    # The characters no variable can hold, encoded: controls, `\`, `?` and `#`.
    if re.search(r"[\x00-\x1f\x7f-\x9f\\]", text) or re.search(r"%3[Ff]|%23", uri):
        return False
    if any(s in (".", "..") for s in re.split(r"[/?#]", text)):
        return False
    # The host is free of variables only when the first literal goes past it.
    if not re.match(r"[A-Za-z][A-Za-z0-9+.-]*://[^/?#]*[/?#]", parts[0]) and not one_host(text):
        return False
    pattern, paths, query = "", [], ""
    for n, part in enumerate(parts):
        if isinstance(part, str):
            pattern += re.escape(part)
            # After a `?` a value adds no parameter of its own, and `+` is not a space.
            query = "&;=+" if "?" in part else query
        elif part[0] == "+":
            pattern += rf"([^?#{query}]+)"
            # Only after a bare `scheme://` a value may start with `/`.
            paths.append(re.fullmatch(r"[A-Za-z][A-Za-z0-9+.-]*://", parts[n - 1]) is not None)
        else:
            pattern += rf"(?:(?!%2[Ff])[^/?#{query}])+"
    m = re.fullmatch(pattern, uri)
    return m is not None and all(solid(readable(v), rooted) for v, rooted in zip(m.groups(), paths))


def solid(path, rooted):
    """No empty segment: `a//b`, `/a` and `a/` are other writings of `a/b` and `a`, and joining
    `/a` to a folder leaves the folder. An address may start with its `scheme://`."""
    if not one_host(path):
        return False
    path = re.sub(r"^[A-Za-z][A-Za-z0-9+.-]*://", "", path)
    return all((path.removeprefix("/") if rooted else path).split("/"))


def one_host(text):
    """Whether the host of a decoded address has a single writing: `file://localhost/a` is
    `file:///a`, and `HTTPS://X.example.com:443` is `https://x.example.com`. Schemes that do
    not name a host are the server's own, and pass."""
    scheme, colon, rest = text.partition(":")
    if not colon or scheme.lower() not in ("file", "http", "https", "ws", "wss", "ftp") or not scheme.isascii():
        return True
    if scheme != scheme.lower() or not rest.startswith("//"):
        return False
    host = re.split(r"[/?#]", rest[2:])[0]
    if scheme == "file":
        return host == ""
    if not re.fullmatch(r"[a-z0-9_-]+(\.[a-z0-9_-]+)*", host):
        return False
    # A last label that starts with a digit is read as an IPv4 address, `127.1` included.
    octet = r"(25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9])"
    return not re.match(r"[0-9]", host.split(".")[-1]) or re.fullmatch(rf"{octet}(\.{octet}){{3}}", host) is not None


# ----------------------------------------------------------------------- header values
def encode(value):
    plain = re.fullmatch(r"[\x20-\x7e\t]*", value) and value == value.strip(" \t")
    if plain and not (value.startswith("=?base64?") and value.endswith("?=")):
        return value
    return "=?base64?" + base64.b64encode(value.encode()).decode() + "?="


def decode(value):
    """The value of a header, or None if it is not valid."""
    if value.startswith("=?base64?") and value.endswith("?=") and len(value) >= 11:
        try:
            return base64.b64decode(value[9:-2], validate=True).decode()
        except ValueError:
            return None
    return value if re.fullmatch(r"[\x20-\x7e\t]*", value) else None


def annotated(schema):
    """The (path, header name, type) of each x-mcp-header, or None if one breaks the rules."""
    found, seen = [], set()

    def count(node):
        if isinstance(node, dict):
            return ("x-mcp-header" in node) + sum(count(v) for v in node.values())
        return sum(count(v) for v in node) if isinstance(node, list) else 0

    def walk(node, path):
        for name, prop in (node.get("properties") or {}).items():
            if not isinstance(prop, dict):
                continue
            if "x-mcp-header" in prop:
                header = prop["x-mcp-header"]
                if (not isinstance(header, str) or not re.fullmatch(r"[!#$%&'*+.^_`|~0-9A-Za-z-]+", header)
                        or header.lower() in seen or prop.get("type") not in ("string", "integer", "boolean")):
                    return False
                seen.add(header.lower())
                found.append((path + [name], header, prop["type"]))
            if walk(prop, path + [name]) is False:
                return False
        return True

    # An annotation anywhere else than along `properties` makes the definition invalid.
    if walk(schema, []) is False or count(schema) != len(found):
        return None
    return found


def as_text(value):
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, int) and abs(value) <= SAFE_INTEGER:
        return str(value)
    return value if isinstance(value, str) else None


def parameter_headers(schema, arguments):
    """The headers of a call, or None when a value cannot travel in one."""
    out = {}
    for path, header, kind in annotated(schema) or []:
        value = arguments
        for name in path:
            value = value.get(name) if isinstance(value, dict) else None
        if value is None:
            continue
        text = as_text(value)
        right = {"string": str, "integer": int, "boolean": bool}[kind]
        if text is None or type(value) is not right:
            return None
        out[f"Mcp-Param-{header}"] = encode(text)
    return out


# ------------------------------------------------------------------------- definitions
def is_text(value):
    return isinstance(value, str)


def is_object(value):
    return isinstance(value, dict)


def is_size(value):
    return isinstance(value, int) and not isinstance(value, bool) and 0 <= value < 2**64


TEXTS = {"title": is_text, "description": is_text}
# The members kept of a definition: None for those whose value `problem` judges, otherwise
# what an optional member has to be.
MEMBERS = {
    "tool": {"name": None, **TEXTS, "inputSchema": None, "outputSchema": is_object, "annotations": is_object},
    "resource": {"uri": None, "name": None, **TEXTS, "mimeType": is_text, "size": is_size, "annotations": is_object},
    "resource_template": {"uriTemplate": None, "name": None, **TEXTS, "mimeType": is_text, "annotations": is_object},
    "prompt": {"name": None, **TEXTS, "arguments": lambda v: isinstance(v, list)},
}
ARGUMENT = {"name": is_text, **TEXTS, "required": lambda v: isinstance(v, bool)}


def keep(kind, declared):
    """What is kept of a definition a server declares: the members an administrator sees. An
    optional one of the wrong type is dropped, like an argument without a name."""
    def members(value, wanted):
        return {k: v for k, v in value.items() if k in wanted and (wanted[k] is None or wanted[k](v))}

    kept = members(declared, MEMBERS[kind])
    if "arguments" in kept:
        arguments = [members(a, ARGUMENT) for a in kept["arguments"] if is_object(a)]
        kept["arguments"] = [a for a in arguments if "name" in a]
    return kept


def text_of(definition, name):
    value = definition.get(name)
    return value if is_text(value) else ""


def depth(value):
    """Objects and lists one inside the other, the outermost included."""
    if isinstance(value, dict):
        value = list(value.values())
    return 1 + max(map(depth, value), default=0) if isinstance(value, list) else 0


def problem(kind, definition):
    if depth(definition) > MAX_DEPTH:
        return "too_large"
    if len(json.dumps(definition, ensure_ascii=False, separators=(",", ":")).encode()) > MAX_DEFINITION:
        return "too_large"
    if kind in ("tool", "prompt") and not re.fullmatch(r"[A-Za-z0-9_.-]{1,128}", text_of(definition, "name")):
        return "invalid_name"
    if kind in ("resource", "resource_template") and not is_text(definition.get("name")):
        return "invalid_name"
    if kind == "tool":
        schema = definition.get("inputSchema")
        if not isinstance(schema, dict) or schema.get("type") != "object":
            return "invalid_schema"
        if annotated(schema) is None:
            return "invalid_parameter_header"
    if kind == "resource":
        uri = text_of(definition, "uri")
        if not well_formed(uri) or readable(uri) is None or not re.match(r"[A-Za-z][A-Za-z0-9+.-]*:", uri):
            return "invalid_uri"
    if kind == "resource_template":
        template = text_of(definition, "uriTemplate")
        if not well_formed(template) or readable(template) is None:
            return "invalid_uri"
        if parse_template(template) is None:
            return "unsupported_template"
    return None


# ----------------------------------------------------------------- answers of the node
def error(status, code, message, id=None, data=None):
    e = {"code": code, "message": message}
    if data is not None:
        e["data"] = data
    return status, {"jsonrpc": "2.0", "id": id, "error": e}


def capabilities(server):
    out = {}
    if server.get("tools"):
        out["tools"] = {}
    if server.get("resources") or server.get("resource_templates"):
        out["resources"] = {}
    if server.get("prompts"):
        out["prompts"] = {}
    return out


def find(server, method, params):
    """The approved element a call names, or None."""
    key = params.get(CALLS[method])
    if not isinstance(key, str):
        return None
    member = {"tools/call": "tools", "resources/read": "resources", "prompts/get": "prompts"}[method]
    for item in server.get(member, []):
        if item[CALLS[method]] == key:
            return item
    if method == "resources/read":
        for item in server.get("resource_templates", []):
            if matches(item["uriTemplate"], key):
                return item
    return None


def visible(server, forbidden):
    """The server without the elements the key may not use."""
    return {**server, **{member: [i for i in server.get(member, []) if readable(i[key]) not in forbidden]
                         for member, _, key in LISTS.values()}}


def answer(server, http_method, headers, body, forbidden=()):
    forbidden = set(forbidden)
    headers = {k.lower(): v for k, v in headers.items()}
    if http_method != "POST":
        return 405, None
    if "origin" in headers:
        return 403, None
    try:
        message = json.loads(body) if isinstance(body, str) else body
    except ValueError:
        return error(400, -32700, "Parse error")
    if not isinstance(message, dict) or message.get("jsonrpc") != "2.0" or not isinstance(message.get("method"), str):
        return error(400, -32600, "Invalid request: one JSON-RPC request or notification per call")
    if "id" not in message:
        return 202, None
    id, method = message["id"], message["method"]
    if isinstance(id, bool) or not isinstance(id, (str, int)):
        return error(400, -32600, "Invalid request: id must be a string or an integer")
    params = message.get("params", {})
    if not isinstance(params, dict):
        return error(400, -32602, "Invalid params", id)
    meta = params.get("_meta") if isinstance(params.get("_meta"), dict) else {}
    version = headers.get("mcp-protocol-version")
    # What is forbidden stays forbidden under another writing and through a template.
    key = params.get(CALLS.get(method))
    allowed = visible(server, forbidden)
    if isinstance(key, str) and readable(key) in forbidden:
        allowed = {**allowed, "tools": [], "prompts": [], "resources": [], "resource_templates": []}
    server = allowed
    if META + "protocolVersion" in meta or version == MODERN:
        return modern(server, headers, id, method, params, meta)
    return legacy(server, version, id, method, params)


BAD_TOKEN = "Invalid params: progressToken must be an integer or a string of at most 256 bytes"


def token_ok(meta):
    """The token of the client comes back in every notification: a long one would cost as many
    copies as the server likes."""
    token = meta.get("progressToken", 0)
    if isinstance(token, str):
        return len(token.encode()) <= 256
    return isinstance(token, int) and not isinstance(token, bool)


def modern(server, headers, id, method, params, meta):
    def mismatch(name):
        return error(400, -32020, f"Header mismatch: {name} is missing or differs from the body", id)

    if headers.get("mcp-protocol-version") != meta.get(META + "protocolVersion"):
        return mismatch("MCP-Protocol-Version")
    if headers.get("mcp-method") != method:
        return mismatch("Mcp-Method")
    if method in CALLS:
        name = headers.get("mcp-name")
        if name is None or decode(name) != params.get(CALLS[method]):
            return mismatch("Mcp-Name")
    if meta[META + "protocolVersion"] != MODERN:
        return error(400, -32022, "Unsupported protocol version", id,
                     {"supported": [MODERN], "requested": meta[META + "protocolVersion"]})
    if not isinstance(meta.get(META + "clientCapabilities"), dict):
        return error(400, -32602, "Invalid params: _meta must declare clientCapabilities", id)
    info = {"_meta": {META + "serverInfo": server_info(server)}}
    cached = {"ttlMs": 60000, "cacheScope": "private"}
    if method == "server/discover":
        result = {"resultType": "complete", "supportedVersions": [MODERN], "capabilities": capabilities(server), **cached, **info}
        if "instructions" in server:
            result["instructions"] = server["instructions"]
        return 200, {"jsonrpc": "2.0", "id": id, "result": result}
    if method in LISTS:
        return listing(server, id, method, params, {"resultType": "complete", **cached, **info})
    if method not in CALLS:
        return error(404, -32601, "Method not found", id)
    item = find(server, method, params)
    if item is None:
        return unknown(id, method, -32602)
    if not token_ok(meta):
        return error(400, -32602, BAD_TOKEN, id)
    if method == "tools/call":
        arguments = params.get("arguments") or {}
        expected = parameter_headers(item["inputSchema"], arguments)
        if expected is None:
            return error(400, -32602, "Invalid params: an argument does not fit its header", id)
        for _, header, kind in annotated(item["inputSchema"]):
            name = f"Mcp-Param-{header}"
            sent, wanted = headers.get(name.lower()), expected.get(name)
            if sent is not None:
                sent = decode(sent)
            if wanted is not None:
                wanted = decode(wanted)
            if sent != wanted:
                return mismatch(name)
    return FORWARD, None


def legacy(server, version, id, method, params):
    if method == "initialize":
        asked = params.get("protocolVersion")
        result = {"protocolVersion": asked if asked in LEGACY else LEGACY[0],
                  "capabilities": capabilities(server), "serverInfo": server_info(server)}
        if "instructions" in server:
            result["instructions"] = server["instructions"]
        return 200, {"jsonrpc": "2.0", "id": id, "result": result}
    if version is not None and version not in LEGACY:
        return error(400, -32600, "Unsupported protocol version", id)
    if method == "ping":
        return 200, {"jsonrpc": "2.0", "id": id, "result": {}}
    if method in LISTS:
        return listing(server, id, method, params, {})
    if method not in CALLS:
        return error(200, -32601, "Method not found", id)
    item = find(server, method, params)
    if item is None:
        return unknown(id, method, -32002 if method == "resources/read" else -32602)
    if not token_ok(params["_meta"] if isinstance(params.get("_meta"), dict) else {}):
        return error(200, -32602, BAD_TOKEN, id)
    # These clients do not send the headers: the node computes them for a server that wants them.
    if method == "tools/call" and parameter_headers(item["inputSchema"], params.get("arguments") or {}) is None:
        return error(200, -32602, "Invalid params: an argument does not fit its header", id)
    return FORWARD, None


def server_info(server):
    return {"name": server["name"], "version": CLIENT_INFO["version"]}


def unknown(id, method, code):
    kind = {"tools/call": "tool", "resources/read": "resource", "prompts/get": "prompt"}[method]
    return error(200, code, f"Unknown {kind}", id)


def listing(server, id, method, params, extra):
    if "cursor" in params:
        return error(200, -32602, "Invalid cursor", id)
    member, name, key = LISTS[method]
    items = sorted(server.get(member, []), key=lambda i: i[key].encode())
    return 200, {"jsonrpc": "2.0", "id": id, "result": {name: items, **extra}}


# ------------------------------------------------------------------- towards the server
def ways_to_ask(body):
    """How the client can ask the person: the names of the protocol, and nothing else it wrote."""
    declared = body["params"].get("_meta", {}).get(META + "clientCapabilities", {}).get("elicitation")
    if not isinstance(declared, dict):
        return None
    return {way: {} for way in ("form", "url") if way in declared}


def outbound(server, body):
    """Headers and body of a call the node sends to a server of the new protocol."""
    method, params = body["method"], body["params"]
    key = CALLS[method]
    ways = ways_to_ask(body)
    asks = server.get("elicitation", False) and ways is not None
    meta = {META + "protocolVersion": MODERN, META + "clientInfo": CLIENT_INFO,
            META + "clientCapabilities": {"elicitation": ways} if asks else {}}
    if "progressToken" in params.get("_meta", {}):
        meta["progressToken"] = 1
    sent = {key: params[key]}
    if method != "resources/read" and "arguments" in params:
        sent["arguments"] = params["arguments"]
    if asks:
        sent.update({k: params[k] for k in ("inputResponses", "requestState") if k in params})
    headers = {"MCP-Protocol-Version": MODERN, "Mcp-Method": method, "Mcp-Name": encode(params[key])}
    if method == "tools/call":
        headers.update(parameter_headers(find(server, method, params)["inputSchema"], params.get("arguments") or {}))
    return headers, {"jsonrpc": "2.0", "id": 1, "method": method, "params": {**sent, "_meta": meta}}


# ------------------------------------------------------------------- towards the client
def is_modern(body):
    return META + "protocolVersion" in body["params"].get("_meta", {})


def deliver(server, body, reply):
    """The answer of the server as the client gets it, or a code of STOPS."""
    method, modern_client = body["method"], is_modern(body)
    head = {"jsonrpc": "2.0", "id": body["id"]}
    if "error" in reply:
        code = reply["error"]["code"]
        # These speak of the gateway, which is the client of the server.
        if -32099 <= code <= -32020:
            return "server_invalid_response"
        return {**head, "error": {"code": code, "message": reply["error"]["message"]}}
    result = {k: v for k, v in reply["result"].items() if k != "_meta"}
    kind = result.pop("resultType", "complete")
    if server["protocol"] != MODERN:
        kind = "complete"
    if kind == "input_required":
        questions, state = result.get("inputRequests"), result.get("requestState")
        if not isinstance(questions, (dict, type(None))) or not isinstance(state, (str, type(None))):
            return "server_invalid_response"
        if questions is None and state is None:
            return "server_invalid_response"
        asks = modern_client and server.get("elicitation", False) and ways_to_ask(body) is not None
        if not asks or any(not isinstance(q, dict) or q.get("method") != "elicitation/create"
                           for q in (questions or {}).values()):
            return "input_not_allowed"
    elif kind != "complete":
        return "server_invalid_response"
    else:
        if method == "tools/call":
            result.setdefault("content", [])
        if not isinstance(result.get(CONTENT[method]), list):
            return "server_invalid_response"
    ttl = result.pop("ttlMs", None)
    cached = result.pop("cacheScope", None) is not None or ttl is not None
    if modern_client:
        result["resultType"] = kind
        if kind == "complete" and (method == "resources/read" or cached):
            result["ttlMs"] = ttl if is_size(ttl) else 0
            result["cacheScope"] = "private"
    return {**head, "result": result}


def stopped(body, code, text):
    """What the client gets of a call the gateway stopped."""
    head = {"jsonrpc": "2.0", "id": body["id"]}
    text = f"[gateway] {text}"
    if body["method"] == "tools/call":
        result = {"content": [{"type": "text", "text": text}], "isError": True}
        if is_modern(body):
            result["resultType"] = "complete"
        return {**head, "result": result}
    return {**head, "error": {"code": STOPS[code], "message": text, "data": {"code": code}}}


def replay(document):
    """The differences between this implementation and the vectors."""
    found = []

    def compare(group, name, got, expected):
        if got != expected:
            found.append(f"{group} «{name}»: il riferimento dice {got!r}, il vettore {expected!r}")

    for v in document["definitions"]:
        kept = keep(v["kind"], v["definition"])
        compare("definitions", v["name"], kept, v.get("kept", v["definition"]))
        compare("definitions", v["name"], problem(v["kind"], kept), v["problem"])
    for v in document["addresses"]:
        for uri in v["admitted"]:
            compare("addresses", f"{v['template']} {uri}", matches(v["template"], uri), True)
        for uri in v["refused"]:
            compare("addresses", f"{v['template']} {uri}", matches(v["template"], uri), False)
    for v in document["header_values"]:
        compare("header_values", v["value"], encode(v["value"]), v["header"])
        compare("header_values", v["header"], decode(v["header"]), v["value"])
    for v in document["exchanges"]:
        status, body = answer(document["servers"][v["server"]], v["request"]["method"], v["request"]["headers"], v["request"].get("body"),
                              v.get("forbidden", ()))
        compare("exchanges", v["name"], {"status": status, "body": body},
                {"status": v["response"]["status"], "body": v["response"].get("body")})
    for v in document["outbound"]:
        headers, body = outbound(document["servers"][v["server"]], v["body"])
        compare("outbound", v["name"], {"headers": headers, "body": body}, v["sent"])
    for v in document["replies"]:
        server = document["servers"][v["server"]]
        compare("replies", v["name"], deliver(server, v["request"], v["reply"]), v["delivered"])
    for v in document["stops"]:
        compare("stops", v["name"], stopped(v["request"], v["code"], v["text"]), v["delivered"])
    return found
