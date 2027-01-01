"""Serve a read-only, local preview of the actual SwiftUI dashboard on macOS."""
import argparse
import base64
import json
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

TABS = {"system", "docker", "sessions", "errors", "alerts", "settings"}
DETAILS = {"limits", "activity", "storage", "all-apps", "memory-details", "week", "details"}


def render(options):
    tab = options["tab"]
    metric = options["metric"]
    theme = options["theme"]
    flags = set(options["flags"])
    if (tab not in TABS or metric not in {"auto", "cpu", "memory", "swap"}
            or theme not in {"light", "dark"} or not flags <= DETAILS):
        raise ValueError("Unsupported view")
    narrow = int(options["width"]) < 700
    compact = narrow and tab == "system"
    width = max(400 if compact else 700, min(2560, int(options["width"])))
    height = max(500, min(1800, int(options["height"])))
    # Give the dashboard room to lay out all disclosures. The browser scrolls
    # the content at its native point size and clips after the final control.
    if tab == "system":
        height = max(height, 860 if width >= 960 else 1240)
        if flags:
            height = max(height, 1800 if len(flags) == 1 else 2800)
    with TemporaryDirectory() as folder:
        png, links = (Path(folder) / n for n in ("view.png", "links.json"))
        args = [str(binary), "--render-dashboard", str(png), "--with-sidebar",
                "-guardian.dashboard.selection", tab, "--render-links", str(links),
                "--width", str(width), "--height", str(height), "--" + theme,
                "--metric", metric] + ["--" + flag for flag in flags]
        if compact:
            args.remove("--with-sidebar")
        subprocess.run(args, check=True, timeout=15, stdout=subprocess.DEVNULL)
        return dict(width=width, height=None if compact else height, links=json.loads(links.read_text()),
                    image=base64.b64encode(png.read_bytes()).decode("ascii"))


class Preview(BaseHTTPRequestHandler):
    def respond(self, mime, body):
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.send_header("Content-Security-Policy", "frame-ancestors 'none'; default-src 'self'; img-src data:; script-src 'unsafe-inline'; style-src 'unsafe-inline'")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path != "/" or self.headers.get("Host") != host:
            return self.send_error(404)
        self.respond("text/html; charset=utf-8", Path(__file__).with_name("index.html").read_bytes())

    def do_POST(self):
        if (self.path != "/view" or self.headers.get("Host") != host
                or self.headers.get("Origin") != "http://" + host
                or self.headers.get("Content-Type") != "application/json"):
            return self.send_error(403)
        try:
            length = int(self.headers["Content-Length"])
            if not 0 < length <= 2048:
                raise ValueError()
            view = render(json.loads(self.rfile.read(length)))
        except (ValueError, KeyError, TypeError):
            return self.send_error(400)
        except (OSError, subprocess.SubprocessError):
            return self.send_error(503)
        self.respond("application/json", json.dumps(view).encode())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=8765)
    parser.add_argument("--binary", type=Path, default=Path.home() / "Applications/Guardian.app/Contents/MacOS/Guardian")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    server = HTTPServer(("127.0.0.1", args.port), Preview)
    host = "127.0.0.1:" + str(server.server_port)
    print("http://" + host, flush=True)
    server.serve_forever()
