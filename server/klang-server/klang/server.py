"""The HTTP side of klang-server: one ThreadingHTTPServer for all routes.

  /healthz                    always
  /klang-requests/...         wishes and history (see wishes.py)
  /klang-echo/...             Echo casting, only when echo_on() (else 404)
  /k/<token>/alexa, /stream/, /art/, /queue   the Alexa skill, only when alexa_on()

Caddy puts /klang-requests and /klang-echo behind the optional API key and
exposes /k/, /stream/ and /art/ only with the `alexa` profile.
"""

import hmac
import http.server
import json
import logging
import re
import socketserver
import urllib.error
import urllib.parse
import urllib.request

from . import alexa, config, wishes

log = logging.getLogger("klang")
STREAM = re.compile(r"/(stream|art)/([0-9]+-[0-9]+-[0-9a-f]{32})/([^/]+)")
BODY_LIMIT = 1 << 20


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "klang-server"

    def log_message(self, fmt, *args):  # never log path tokens or signatures
        pass

    def send_json(self, code, value):
        body = json.dumps(value, ensure_ascii=False).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def read_body(self):
        length = int(self.headers.get("Content-Length") or 0)
        if length > BODY_LIMIT:
            raise ValueError("body too large")
        return self.rfile.read(length) if length else b""

    def queue_token_ok(self):
        given = self.headers.get("X-Klang-Token", "")
        return bool(config.QUEUE_TOKEN) and hmac.compare_digest(given.encode(), config.QUEUE_TOKEN.encode())

    def route(self, method):
        parts = urllib.parse.urlsplit(self.path)
        path = parts.path
        body = b""
        if method == "POST":
            try:
                body = self.read_body()
            except ValueError:
                return self.send_json(413, {"error": "too large"})

        if path == "/healthz":
            return self.send_json(200, {"ok": True})

        if path == "/klang-requests" or path.startswith("/klang-requests/"):
            value = None
            if method == "POST":
                try:
                    value = json.loads(body or b"{}")
                except ValueError:
                    return self.send_json(400, {"error": "JSON erwartet"})
            answer = wishes.handle("GET" if method == "HEAD" else method, path, value)
            return self.send_json(*(answer or (404, {"error": "not found"})))

        if path.startswith("/klang-echo/"):
            answer = alexa.echo_handle("GET" if method == "HEAD" else method, path, parts.query, body) \
                if config.echo_on() else None
            return self.send_json(*(answer or (404, {"error": "not found"})))

        if config.alexa_on():
            if method == "POST" and path in (f"/k/{config.ALEXA_PATH_TOKEN}/alexa", f"/k/{config.ALEXA_PATH_TOKEN}/"):
                return self.send_json(*alexa.skill_request(self.headers, body, test=self.queue_token_ok()))
            match = STREAM.fullmatch(path) if method in ("GET", "HEAD") else None
            if match:
                return self.proxy(match.group(1), match.group(2), urllib.parse.unquote(match.group(3)))
            if path == "/queue" and config.QUEUE_TOKEN:
                if not self.queue_token_ok():
                    return self.send_json(401, {"error": "unauthorized"})
                return self.send_json(*(alexa.queue_post(body) if method == "POST" else alexa.queue_get()))

        self.send_json(404, {"error": "not found"})

    def do_GET(self):
        self.route("GET")

    def do_HEAD(self):
        self.route("HEAD")

    def do_POST(self):
        self.route("POST")

    def proxy(self, kind, token, ident):
        source, error = alexa.stream_source(kind, token, ident, self.headers.get("Range"))
        if error:
            return self.send_json(*error)
        url, headers = source
        try:
            upstream = urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=30)
        except urllib.error.HTTPError as http_error:
            upstream = http_error
        except Exception as other:
            log.warning("stream upstream failed: %s", type(other).__name__)
            return self.send_json(502, {"error": "navidrome unreachable"})
        with upstream:
            self.send_response(upstream.status)
            for header in ("Content-Type", "Content-Length", "Content-Range", "Accept-Ranges",
                           "Last-Modified", "ETag"):
                if upstream.headers.get(header):
                    self.send_header(header, upstream.headers[header])
            self.send_header("Cache-Control", "private, max-age=3600")
            if not upstream.headers.get("Content-Length"):
                self.send_header("Connection", "close")
                self.close_connection = True
            self.end_headers()
            if self.command == "HEAD":
                return
            try:
                while True:
                    chunk = upstream.read(65536)
                    if not chunk:
                        break
                    self.wfile.write(chunk)
            except (BrokenPipeError, ConnectionResetError):
                pass


class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def main():
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s: %(message)s")
    config.warn_incomplete(log)
    wishes.start()
    alexa.start_up()
    log.info("klang-server on :%d (%s)", config.PORT, config.summary())
    Server(("", config.PORT), Handler).serve_forever()
