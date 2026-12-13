# Local server of the browser demo: 127.0.0.1 only, with COOP/COEP (SharedArrayBuffer for the wasm threads).
# Serves this folder (page, workers, the packages in pkg/). Optionally /w/... from a work folder (copies of test photos,
# only for automated measurements with ?test=opfs). Never expose it to a network.
#
# Test route ?folder=<absolute path> (page opened from 127.0.0.1/localhost): the page lists and reads the photos of that
# local folder through this server instead of the browser's folder dialog, read only:
#   /local/list?folder=<abs>               JSON {folder, files: [{name, size}]} of the image files in the folder and its
#                                          subfolders (`name` relative: "a.jpg", "Tag 1/b.raf"; hidden folders skipped)
#   /local/file?folder=<abs>&name=<rel>    one of those files (byte ranges supported)
# Only image files inside the given folder are served (no "..", no hidden files or folders, no links leading
# elsewhere); nothing is ever written.
# Delivery rules as on the real host (deploy/rules.mjs, deploy/worker.js): NAME.br / NAME.gz next to a file (build.sh
# pack) are sent instead of it when the browser accepts them (Content-Encoding, Vary); names with a content hash are
# immutable for a year, everything else is revalidated (no-cache, 304 when unchanged).
# usage: python3 server.py <port> [<work folder>]
import http.server, json, os, re, sys, urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
WORK = os.path.abspath(sys.argv[2]) if len(sys.argv) > 2 else None
HASHED = re.compile(r'(\.[0-9a-f]{12}\.(wasm|js)$)|(/(film|assets)-[0-9a-f]{12}/)')
IMAGES = re.compile(r'\.(x3f|x3i|raf|dng|cr2|cr3|crw|arw|nef|nrw|orf|rw2|pef|srw|jpg|jpeg|tif|tiff|png|webp|avif)$', re.I)


def local_folder(q):
    """The folder of a /local request: an existing absolute directory, or None."""
    folder = (q.get('folder') or [''])[0]
    if not folder or not os.path.isabs(folder):
        return None
    folder = os.path.realpath(folder)
    return folder if os.path.isdir(folder) else None


def local_file(folder, name):
    """The image file `name` (relative, '/' between folders) inside `folder` (its real path stays in the folder), or
    None."""
    parts = (name or '').split('/')
    if not name or any(p in ('', '.', '..') or p.startswith('.') for p in parts) or not IMAGES.search(name):
        return None
    path = os.path.realpath(os.path.join(folder, *parts))
    if not path.startswith(folder + os.sep) or not os.path.isfile(path):
        return None
    return path


def local_names(folder, limit=20000):
    """Relative names of the image files in `folder` and its subfolders (hidden ones skipped), sorted, at most `limit`."""
    out = []
    for root, dirs, files in os.walk(folder):
        dirs[:] = sorted(d for d in dirs if not d.startswith('.'))
        rel = os.path.relpath(root, folder)
        for f in sorted(files):
            out.append(f if rel == '.' else f'{rel}/{f}'.replace(os.sep, '/'))
            if len(out) >= limit:
                return out
    return out


class H(http.server.SimpleHTTPRequestHandler):
    extensions_map = {**http.server.SimpleHTTPRequestHandler.extensions_map, '.wasm': 'application/wasm', '.js': 'text/javascript', '.json': 'application/json', '.npy': 'application/octet-stream', '.lut': 'application/octet-stream'}

    def __init__(self, *a, **k):
        super().__init__(*a, directory=HERE, **k)

    def end_headers(self):
        # cross-origin isolation (SharedArrayBuffer for the wasm threads) – required on every response of the page
        self.send_header('Cross-Origin-Opener-Policy', 'same-origin')
        self.send_header('Cross-Origin-Embedder-Policy', 'require-corp')
        self.send_header('Cross-Origin-Resource-Policy', 'same-origin')
        # names with a content hash (build.sh pack) never change: cached for a year without asking again; everything
        # else (page, scripts, manifest.json, plain package names) is revalidated (304 when unchanged)
        path = urllib.parse.urlparse(self.path).path
        immutable = HASHED.search(path) is not None
        self.send_header('Cache-Control', 'public, max-age=31536000, immutable' if immutable else 'no-cache')
        super().end_headers()

    def do_GET(self):
        u = urllib.parse.urlparse(self.path)
        if u.path in ('/local/list', '/local/file'):
            return self.local(u)
        if self.precompressed(u):
            return
        return super().do_GET()

    def precompressed(self, u):
        """Serves NAME.br / NAME.gz (build.sh pack) for NAME when the browser accepts it; False if there is none."""
        if 'Range' in self.headers:
            return False
        path = self.translate_path(u.path)
        if not os.path.isfile(path):
            return False
        accept = self.headers.get('Accept-Encoding') or ''
        for enc, ext in (('br', '.br'), ('gzip', '.gz')):
            if not re.search(rf'(^|[\s,]){enc}(\s*(;|,|$))', accept) or not os.path.isfile(path + ext):
                continue
            body = open(path + ext, 'rb').read()
            self.send_response(200)
            self.send_header('Content-Type', self.guess_type(path))
            self.send_header('Content-Encoding', enc)
            self.send_header('Content-Length', str(len(body)))
            self.send_header('Vary', 'Accept-Encoding')
            self.send_header('Last-Modified', self.date_time_string(int(os.path.getmtime(path))))
            self.end_headers()
            self.wfile.write(body)
            return True
        return False

    def do_HEAD(self):
        if urllib.parse.urlparse(self.path).path.startswith('/local/'):
            return self.send_error(405)
        return super().do_HEAD()

    def local(self, u):
        # only for a page of this computer (the server listens on 127.0.0.1 anyway; the Host check keeps out pages that
        # reach it under another name)
        host = (self.headers.get('Host') or '').rsplit(':', 1)[0]
        if host not in ('127.0.0.1', 'localhost'):
            return self.send_error(403)
        q = urllib.parse.parse_qs(u.query)
        folder = local_folder(q)
        if folder is None:
            return self.send_error(404, 'no such folder')
        if u.path == '/local/list':
            out = []
            for name in local_names(folder):
                path = local_file(folder, name)
                if path:
                    out.append({'name': name, 'size': os.path.getsize(path)})
            body = json.dumps({'folder': os.path.basename(folder) or folder, 'files': out}).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        path = local_file(folder, (q.get('name') or [''])[0])
        if path is None:
            return self.send_error(404, 'no such image file')
        size = os.path.getsize(path)
        start, end = 0, size - 1
        m = re.fullmatch(r'bytes=(\d+)-(\d*)', self.headers.get('Range') or '')
        if m:
            start = int(m.group(1))
            end = min(int(m.group(2)), size - 1) if m.group(2) else size - 1
            if start >= size or end < start:
                self.send_response(416)
                self.send_header('Content-Range', f'bytes */{size}')
                self.end_headers()
                return
        self.send_response(206 if m else 200)
        self.send_header('Content-Type', 'application/octet-stream')
        self.send_header('Content-Length', str(end - start + 1))
        self.send_header('Accept-Ranges', 'bytes')
        if m:
            self.send_header('Content-Range', f'bytes {start}-{end}/{size}')
        self.end_headers()
        with open(path, 'rb') as f:
            f.seek(start)
            left = end - start + 1
            while left > 0:
                chunk = f.read(min(left, 1 << 20))
                if not chunk:
                    break
                self.wfile.write(chunk)
                left -= len(chunk)

    def translate_path(self, path):
        p = urllib.parse.unquote(urllib.parse.urlparse(path).path)
        if p.startswith('/w/') and WORK:
            full = os.path.normpath(os.path.join(WORK, p[3:]))
            if full.startswith(WORK + os.sep):
                return full
            return os.path.join(HERE, '__nothing__')
        if p == '/privacy':  # the host serves privacy.html under /privacy (static assets, auto-trailing-slash)
            return os.path.join(HERE, 'privacy.html')
        return super().translate_path(path)

    def log_message(self, *a):
        pass


port = int(sys.argv[1])
srv = http.server.ThreadingHTTPServer(('127.0.0.1', port), H)
print(f'graineo web demo: http://127.0.0.1:{port}/', flush=True)
srv.serve_forever()
