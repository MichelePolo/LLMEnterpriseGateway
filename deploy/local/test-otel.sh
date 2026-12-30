#!/usr/bin/env bash
# Temporary daily installation. --docker uses real containers with a unique project
# name; systemd and the Rust services are always simulated. No live credentials.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
export LGW_CONFIG_DIR=$work/conf LGW_DATA_DIR=$work/data
export OTEL_PROJECT="lgw-otel-test-$$" TEST_MODE=${1:-mock}
export REAL_DOCKER=$(command -v docker || true) REAL_CURL=$(command -v curl)
export LGW_BIFROST_PORT=19090
deploy=$LGW_DATA_DIR/deploy
mkdir -p "$deploy" "$LGW_CONFIG_DIR" "$work/bin"
cp deploy/local/{compose.yaml,compose.otel.yaml,bifrost-config.json} deploy/dev/otel-collector.yaml \
    crates/lgw-cli/src/bifrost-otel-plugin.json "$deploy/"
touch "$LGW_CONFIG_DIR/gateway.env"
cat > "$LGW_CONFIG_DIR/compose.env" <<ENV
LGW_DB_PASSWORD=unused
LGW_BIFROST_ADMIN_PASSWORD=$(openssl rand -hex 24)
LGW_BIFROST_SETUP_TOKEN=$(openssl rand -hex 24)
ENV
cleanup() {
    if [[ $TEST_MODE == --docker ]]; then
        "$REAL_DOCKER" compose -p "$OTEL_PROJECT" --env-file "$LGW_CONFIG_DIR/compose.env" \
            -f "$deploy/compose.yaml" -f "$deploy/compose.otel.yaml" down -v || true
    fi
    rm -rf "$work"
}
trap cleanup EXIT
cat > "$work/bin/docker" <<'SH'
#!/usr/bin/env bash
set -eu
[[ "$1 $2 $3" == "compose -p lgw-local" ]]
shift 3
echo "$*" >>"$LGW_DATA_DIR/calls"
if [[ $TEST_MODE == --docker ]]; then exec "$REAL_DOCKER" compose -p "$OTEL_PROJECT" "$@"; fi
case " $* " in
  *" ps "*) printf 'jaeger\notel-collector\nbifrost\n' ;;
  *" up "*) if [[ -e $LGW_DATA_DIR/fail && $* == *--force-recreate* ]]; then
    rm "$LGW_DATA_DIR/fail"; exit 1
  fi ;;
esac
SH
cat > "$work/bin/curl" <<'SH'
#!/usr/bin/env bash
if [[ $TEST_MODE == --docker && $* != *:9173/* && $* != *:9088/* ]]; then
    exec "$REAL_CURL" "${@/:9090\//:19090/}"
fi
if [[ $* == *api/v3/services* ]]; then echo '{"services":["lgw-gateway","lgw-bifrost"]}'; fi
SH
printf '#!/usr/bin/env bash\necho "$*" >>"$LGW_DATA_DIR/systemctl"\n' >"$work/bin/systemctl"
chmod +x "$work/bin/"*
export PATH=$work/bin:$PATH
otel() { deploy/local/lgw-local otel "$@"; }

otel status | grep -q disattivato
if otel unknown; then exit 1; fi
if [[ $TEST_MODE == mock ]]; then
    echo OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 >"$LGW_CONFIG_DIR/gateway.env"
    if otel enable; then exit 1; fi
    : >"$LGW_CONFIG_DIR/gateway.env"
    touch "$LGW_DATA_DIR/fail"
    if otel enable; then exit 1; fi
    [[ ! -e $LGW_CONFIG_DIR/otel.env ]]
fi
otel enable
grep -qx 'OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:14318' "$LGW_CONFIG_DIR/otel.env"
grep -qx 'LGW_LOCAL_JAEGER=1' "$LGW_CONFIG_DIR/otel.env"
python3 - "$deploy" <<'PY'
import json
import sys
from pathlib import Path
directory = Path(sys.argv[1])
config = json.loads((directory / 'bifrost-otel.json').read_text())
plugin, = config.pop('plugins')
assert config == json.loads((directory / 'bifrost-config.json').read_text())
assert plugin["enabled"] and plugin["name"] == "otel"
c = plugin["config"]
assert c["disable_content_logging"] and not c["export_raw_payloads"] and not c["request_headers"]
assert c["collector_url"] == "http://otel-collector:4318/v1/traces" and c["traces_enabled"]
PY
before=$(grep -c -- --force-recreate "$LGW_DATA_DIR/calls")
otel enable
[[ $(grep -c -- --force-recreate "$LGW_DATA_DIR/calls") == "$before" ]]
if [[ $TEST_MODE == --docker ]]; then
    # A rejected request exercises Bifrost without ever calling a provider.
    python3 - <<'PY'
import json, time, urllib.request, urllib.error, uuid
trace = uuid.uuid4().hex
parent = "1234567890abcdef"
# Send a synthetic gateway parent through the host listener, as the real node does.
now = time.time_ns()
batch = {"resourceSpans": [{
    "resource": {"attributes": [{"key":"service.name","value":{"stringValue":"lgw-gateway"}}]},
    "scopeSpans": [{"spans": [{"traceId":trace, "spanId":parent, "name":"chat test", "kind":3,
                               "startTimeUnixNano":str(now - 1000000), "endTimeUnixNano":str(now)}]}],
}]}
urllib.request.urlopen(urllib.request.Request("http://127.0.0.1:14318/v1/traces",
    data=json.dumps(batch).encode(), headers={"Content-Type":"application/json"}),timeout=5).close()
marker = "private-" + uuid.uuid4().hex
post = urllib.request.Request("http://127.0.0.1:19090/v1/chat/completions",
    data=json.dumps({"model":"openai/gpt-x", "messages":[{"role":"user","content":marker}]}).encode(),
    headers={"Content-Type":"application/json","traceparent":f"00-{trace}-{parent}-01"})
try:
    urllib.request.urlopen(post, timeout=5)
    raise AssertionError("request without a key unexpectedly succeeded")
except urllib.error.HTTPError as e:
    assert e.code == 400, e.code
for _ in range(40):
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:26686/api/v3/traces/{trace}",timeout=3) as r:
            data = [group for line in r for group in json.loads(line).get("result", {}).get("resourceSpans", [])]
        names = {a["value"]["stringValue"] for group in data
                 for a in group["resource"]["attributes"] if a["key"] == "service.name"}
        if {"lgw-gateway", "lgw-bifrost"} <= names:
            assert marker not in json.dumps(data)
            assert any(span.get("parentSpanId") == parent and span["traceId"] == trace
                       for group in data for scope in group["scopeSpans"] for span in scope["spans"])
            break
    except urllib.error.HTTPError as e:
        if e.code != 404:
            raise
    time.sleep(1)
else:
    raise AssertionError("missing Bifrost trace")
PY
else
    touch "$LGW_DATA_DIR/fail"
    if otel disable; then exit 1; fi
    [[ -f $LGW_CONFIG_DIR/otel.env ]]
fi
otel status
otel disable
otel disable
[[ ! -e $LGW_CONFIG_DIR/otel.env ]]
cmp "$deploy/bifrost-config.json" deploy/local/bifrost-config.json
grep -q -- '--user restart lgw-control-plane lgw-gateway' "$LGW_DATA_DIR/systemctl"
echo OK
