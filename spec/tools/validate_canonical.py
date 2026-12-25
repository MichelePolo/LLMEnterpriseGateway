"""Valida i casi in spec/fixtures/canonical contro lo schema canonico e controlla le invarianti degli stream.
Uso: python3 spec/tools/validate_canonical.py spec/schemas/canonical/0.2 spec/fixtures/canonical/0.2
Richiede: jsonschema >= 4.18 (con referencing)."""
import base64, json, os, struct, sys, glob, re
from jsonschema import Draft202012Validator
from referencing import Registry, Resource
SCH, FIX = sys.argv[1], sys.argv[2]
reg = Registry()
schemas = {}
for f in glob.glob(os.path.join(SCH, "*.schema.json")):
    s = json.load(open(f)); reg = reg.with_resource(s["$id"], Resource.from_contents(s)); schemas[os.path.basename(f)] = s
def v(name): return Draft202012Validator(schemas[name], registry=reg, format_checker=Draft202012Validator.FORMAT_CHECKER)
VAL = {"request": v("request.schema.json"), "response": v("response.schema.json"),
       "stream": v("stream.schema.json"), "error": v("error.schema.json"),
       "embedding-request": v("embedding-request.schema.json"),
       "embedding-response": v("embedding-response.schema.json")}
errors = 0; checked = 0
SUPPORTED_CASE_VERSIONS = ("0.1.0", "0.2.0", "0.2.2")
def embedding_vectors(d):
    """The base64 vectors of the provider and of the client decode to the canonical float32 numbers."""
    canon = os.path.join(d, "canonical.embedding-response.json")
    if not os.path.exists(canon): return
    vectors = {e["index"]: e["vector"] for e in json.load(open(canon))["embeddings"]}
    for name in ("embeddings.provider-response.json", "embeddings.response.json"):
        f = os.path.join(d, name)
        if not os.path.exists(f): continue
        for item in json.load(open(f))["data"]:
            got = item["embedding"]
            if isinstance(got, str):
                raw = base64.b64decode(got)
                got = list(struct.unpack(f"<{len(raw) // 4}f", raw))
            if got != vectors.get(item["index"]):
                fail(os.path.relpath(f, FIX), f"il vettore {item['index']} non corrisponde a quello canonico")
def fail(f, msg):
    global errors; errors += 1; print(f"ERRORE {f}: {msg}")
def stream_invariants(f, ev, aborted):
    if ev[0]["type"] != "response_start": fail(f, "il primo evento non è response_start")
    last = ev[-1]["type"]
    if not aborted and last not in ("response_end", "error"): fail(f, "l'ultimo evento non è response_end/error")
    open_blocks = {}; acc = {}; seen = {}; ended_choices = set()
    for e in ev[1:]:
        t = e["type"]; ch = e.get("choice", 0); key = (ch, e.get("index"))
        if t == "block_start":
            exp = seen.get(ch, -1) + 1
            if e["index"] != exp: fail(f, f"indice {e['index']} non consecutivo nella scelta {ch}")
            seen[ch] = e["index"]; open_blocks[key] = e["block"]; acc[key] = {"text": "", "raw": "", "reasoning": ""}
        elif t in ("text_delta", "tool_input_delta", "reasoning_delta", "reasoning_summary_delta", "opaque_delta"):
            if key not in open_blocks: fail(f, f"{t} fuori da un blocco aperto {key}")
            if t == "text_delta": acc[key]["text"] += e["text"]
            if t == "tool_input_delta": acc[key]["raw"] += e["raw"]
            if t == "reasoning_delta": acc[key]["reasoning"] += e["text"]
        elif t == "block_end":
            if key not in open_blocks: fail(f, f"block_end senza block_start {key}"); continue
            b = e["block"]; a = acc[key]
            if b["type"] != open_blocks[key]["type"]: fail(f, f"tipo diverso tra block_start e block_end {key}")
            if b["type"] == "text" and a["text"] and b["text"] != a["text"]: fail(f, f"block_end.text diverso dalla somma dei delta {key}")
            if b["type"] == "tool_use" and a["raw"] and b["input"]["raw"] != a["raw"]: fail(f, f"block_end.input.raw diverso dalla somma dei delta {key}")
            if b["type"] == "reasoning" and a["reasoning"] and b.get("text") != a["reasoning"]: fail(f, f"block_end.text del ragionamento diverso {key}")
            del open_blocks[key]
        elif t == "choice_end":
            if any(k[0] == ch for k in open_blocks): fail(f, f"choice_end con blocchi aperti nella scelta {ch}")
            if ch in ended_choices: fail(f, f"choice_end ripetuto per la scelta {ch}")
            ended_choices.add(ch)
        elif t == "response_end":
            if open_blocks: fail(f, "response_end con blocchi aperti")
            if not ended_choices: fail(f, "response_end senza choice_end")
            if set(seen.keys()) - ended_choices: fail(f, "scelte senza choice_end")
    if aborted and not open_blocks: fail(f, "caso di interruzione senza blocchi aperti: atteso stream troncato")
for f in sorted(glob.glob(os.path.join(FIX, "*", "*"))):
    rel = os.path.relpath(f, FIX); base = os.path.basename(f)
    if base.endswith(".json"):
        try: obj = json.load(open(f))
        except Exception as e: fail(rel, f"JSON non valido: {e}"); continue
        m = re.match(r"canonical\.(embedding-request|embedding-response|request|response|stream|error)", base)
        if m:
            for err in VAL[m.group(1)].iter_errors(obj):
                fail(rel, f"{list(err.absolute_path)}: {err.message[:200]}")
            checked += 1
            if m.group(1) == "stream":
                stream_invariants(rel, obj, aborted=rel.startswith("09-"))
        if base == "case.json":
            d = os.path.dirname(f)
            # A case written for an earlier minor version stays valid: minors only add.
            if obj.get("schema_version") not in SUPPORTED_CASE_VERSIONS: fail(rel, "schema_version mancante o diversa")
            embedding_vectors(d)
    elif base.endswith(".sse"):
        for i, line in enumerate(open(f).read().splitlines()):
            if line.startswith("data: "):
                p = line[6:]
                if p != "[DONE]":
                    try: json.loads(p)
                    except Exception as e: fail(rel, f"riga {i+1}: data non JSON")
            elif line and not line.startswith("event: ") and not line.startswith(":"):
                fail(rel, f"riga {i+1} non SSE")
print(f"file canonici validati: {checked}, errori: {errors}")
sys.exit(1 if errors else 0)
