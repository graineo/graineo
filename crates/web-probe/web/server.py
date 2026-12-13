# Local test server for the browser probe: 127.0.0.1 only, COOP/COEP for SharedArrayBuffer (wasm threads).
# Serves this folder (page, worker, the packages of scripts/build-web.sh next to it) and /w/... from a work folder (copies
# of test photos), POST /result appends the run's output to results.txt here.
# usage: python3 server.py <port> <work folder>
import http.server, os, sys, urllib.parse
HERE = os.path.dirname(os.path.abspath(__file__))
WORK = os.path.abspath(sys.argv[2])
class H(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *a, **k):
        super().__init__(*a, directory=HERE, **k)
    def end_headers(self):
        self.send_header('Cross-Origin-Opener-Policy', 'same-origin')
        self.send_header('Cross-Origin-Embedder-Policy', 'require-corp')
        self.send_header('Cache-Control', 'no-store')
        super().end_headers()
    def translate_path(self, path):
        p = urllib.parse.unquote(urllib.parse.urlparse(path).path)
        if p.startswith('/w/'):
            full = os.path.normpath(os.path.join(WORK, p[3:]))
            if full.startswith(WORK):
                return full
        return super().translate_path(path)
    def do_POST(self):
        n = int(self.headers.get('Content-Length', 0))
        body = self.rfile.read(n).decode('utf-8', 'replace')
        with open(os.path.join(HERE, 'results.txt'), 'a') as f:
            f.write(body + '\n')
        self.send_response(204); self.end_headers()
    def log_message(self, *a):
        pass
http.server.ThreadingHTTPServer(('127.0.0.1', int(sys.argv[1])), H).serve_forever()
