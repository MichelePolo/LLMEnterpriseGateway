"""The outside of proxy_check.py: a corporate proxy, and behind it the Internet.

Runs in a container on two networks. Port 3128 is the proxy: it wants the credentials of
/world/password, and tunnels every destination but REFUSED. The names in FAKE lead to a TLS
server in this same container, with a certificate of the test authority; every other name is
the real one. What happens goes to stdout, one JSON object a line, without secrets.
"""
import base64, http.server, json, pathlib, socket, ssl, sys, threading, time

WORLD = pathlib.Path("/world")
PROVIDER, ANTHROPIC, IDP = "api.provider.example", "api.anthropic.com", "idp.example"
FAKE = (PROVIDER, ANTHROPIC, IDP)
REFUSED = "refused.example"
TLS_PORT = 8443
LOG = threading.Lock()


def tell(**event):
    # One write: `print` sends the newline apart, and two threads would share a line.
    with LOG:
        sys.stdout.write(json.dumps(event) + "\n")
        sys.stdout.flush()


def allowed(head: bytes) -> bool:
    wanted = b"basic " + base64.b64encode((WORLD / "password").read_bytes().strip()).lower()
    return any(line.lower().startswith(b"proxy-authorization:")
               and line.split(b":", 1)[1].strip().lower() == wanted
               for line in head.split(b"\r\n"))


def pipe(source: socket.socket, target: socket.socket):
    try:
        while data := source.recv(65536):
            target.sendall(data)
    except OSError:
        pass
    finally:
        try:
            target.shutdown(socket.SHUT_WR)
        except OSError:
            pass


def tunnel(client: socket.socket):
    with client:
        head = b""
        while b"\r\n\r\n" not in head:
            data = client.recv(4096)
            if not data:
                return
            head += data
        method, target = head.split(b"\r\n")[0].decode("latin-1").split()[:2]
        host, _, port = target.rpartition(":")
        if method != "CONNECT":
            status = "405 Method Not Allowed"
        elif not allowed(head):
            status = "407 Proxy Authentication Required"
        elif host == REFUSED:
            status = "403 Forbidden"
        else:
            status = "200 OK"
        tell(proxy=target, method=method, status=int(status[:3]))
        if status[:3] != "200":
            client.sendall(f"HTTP/1.1 {status}\r\ncontent-length: 0\r\n\r\n".encode())
            return
        try:
            where = ("127.0.0.1", TLS_PORT) if host in FAKE else (host, int(port))
            server = socket.create_connection(where, timeout=20)
        except OSError:
            client.sendall(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n")
            return
        server.settimeout(None)
        with server:
            client.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
            back = threading.Thread(target=pipe, args=(server, client), daemon=True)
            back.start()
            pipe(client, server)
            back.join()


def proxy():
    listener = socket.create_server(("", 3128), backlog=128)
    while True:
        client, _ = listener.accept()
        threading.Thread(target=tunnel, args=(client,), daemon=True).start()


class Internet(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def answer(self):
        body = self.rfile.read(int(self.headers.get("content-length", 0)))
        host = self.headers.get("host", "").split(":")[0]
        # The fake keys start with their host: which one came, never its value.
        key = self.headers.get("x-api-key") or self.headers.get("authorization", "")
        tell(server=host, method=self.command, path=self.path.split("?")[0],
             own_key=f"{host}-" in key)
        if host == PROVIDER and self.path.endswith("/models"):
            document = {"object": "list", "data": [{"id": "finto", "object": "model"}]}
        elif host == PROVIDER:
            document = {"id": "x", "object": "chat.completion", "created": 0, "model": "finto",
                        "choices": [{"index": 0, "finish_reason": "stop",
                                     "message": {"role": "assistant", "content": "dal provider"}}],
                        "usage": {"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 6}}
        elif host == ANTHROPIC:
            document = {"id": "msg_1", "type": "message", "role": "assistant",
                        "model": "claude-finto", "stop_reason": "end_turn", "stop_sequence": None,
                        "content": [{"type": "text", "text": "da Anthropic"}],
                        "usage": {"input_tokens": 5, "output_tokens": 1}}
        elif self.path.startswith("/.well-known/openid-configuration"):
            document = {"issuer": f"https://{IDP}", "jwks_uri": f"https://{IDP}/jwks",
                        "authorization_endpoint": f"https://{IDP}/authorize",
                        "token_endpoint": f"https://{IDP}/token",
                        "response_types_supported": ["code"], "subject_types_supported": ["public"],
                        "id_token_signing_alg_values_supported": ["RS256"]}
        else:
            document = {"error": "invalid_grant"} if body else {"keys": []}
        data = json.dumps(document).encode()
        self.send_response(400 if "error" in document else 200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = do_HEAD = answer


def internet():
    context = ssl.create_default_context(ssl.Purpose.CLIENT_AUTH)
    context.load_cert_chain(WORLD / "server.pem", WORLD / "server.key")
    server = http.server.ThreadingHTTPServer(("127.0.0.1", TLS_PORT), Internet)
    server.daemon_threads = True
    server.socket = context.wrap_socket(server.socket, server_side=True,
                                        do_handshake_on_connect=False)
    server.serve_forever()


if __name__ == "__main__":
    threading.Thread(target=internet, daemon=True).start()
    threading.Thread(target=proxy, daemon=True).start()
    tell(ready=True)
    while True:
        time.sleep(3600)
