#!/usr/bin/python3
"""Stands in front of the throwaway Navidrome and misbehaves when told to (`nd.py NAME fault …`).

What's wrong is a list in faults.json, read again whenever it changes, so it takes effect at once, on open connections too.
Every request is written to requests.log, without its secrets.
"""
import http.client, http.server, json, os, re, socket, socketserver, sys, threading, time, urllib.parse

DIR, PORT, BEHIND = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
FAULTS = f"{DIR}/faults.json"
SECRET = {"u": False, "p": True, "t": True, "s": True, "jwt": True, "apikey": True}
HOP = {"connection", "keep-alive", "transfer-encoding", "te", "trailer", "upgrade", "proxy-connection"}


class Faults:
    def __init__(self):
        self.seen, self.list, self.lock = None, [], threading.Lock()

    def now(self):
        with self.lock:
            try:
                m = os.stat(FAULTS).st_mtime_ns
                if m != self.seen:
                    self.list, self.seen = json.load(open(FAULTS)), m
            except (OSError, ValueError):
                pass
            return self.list

    def take(self, path):
        """The faults for this request, using up one of each one's turns."""
        out = []
        for f in self.now():
            if f["what"] == "refuse" or not re.search(f.get("match") or "", path):
                continue
            with self.lock:
                if f.get("times") is not None:
                    if f["times"] <= 0:
                        continue
                    f["times"] -= 1
            out.append(f)
        return out

    def refusing(self):
        return any(f["what"] == "refuse" for f in self.now())


faults = Faults()
log = open(f"{DIR}/requests.log", "a", buffering=1)
open_now = set()


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def setup(self):
        super().setup()
        open_now.add(self.connection)

    def finish(self):
        open_now.discard(self.connection)
        super().finish()

    def log_message(self, *_):
        pass

    def note(self, status, sent, began, body, wrong):
        at, _, q = self.path.partition("?")
        ask = urllib.parse.parse_qsl(q, keep_blank_values=True)
        if not body.startswith(b"{") and (self.headers.get("Content-Type") or "").startswith("application/x-www-form"):
            ask += urllib.parse.parse_qsl(body.decode("utf-8", "replace"), keep_blank_values=True)
        log.write(json.dumps({"at": round(began, 3), "ms": round((time.time() - began) * 1000), "method": self.command, "path": at,
                              "ask": [[k, "…" if SECRET.get(k.lower()) else v] for k, v in ask], "range": self.headers.get("Range"),
                              "status": status, "bytes": sent, "fault": [f["what"] for f in wrong] or None}, ensure_ascii=False) + "\n")

    def handle_any(self):
        began = time.time()
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        full = self.path + ("&" + body.decode("latin-1") if (self.headers.get("Content-Type") or "").startswith("application/x-www-form") else "")
        wrong = faults.take(full)
        by = {f["what"]: f for f in wrong}
        status, sent = 0, 0
        try:
            if "delay" in by:
                time.sleep(by["delay"]["ms"] / 1000)
            if "hang" in by:
                self.hold(by["hang"])
            if "status" in by:
                status = by["status"]["code"]
                page = f"<html><body><h1>{status} {http.client.responses.get(status, '')}</h1></body></html>".encode()
                self.send_response(status)
                self.send_header("Content-Type", "text/html")
                self.send_header("Content-Length", str(len(page)))
                self.end_headers()
                self.wfile.write(page)
                sent = len(page)
                return
            if "sounds" in by and (reply := self.sounds()):
                status, sent = 200, len(reply)
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(sent))
                self.end_headers()
                self.wfile.write(reply)
                return
            status, sent = self.pass_on(body, by)
        except (OSError, http.client.HTTPException):
            self.close_connection = True
        finally:
            self.note(status, sent, began, body, wrong)

    do_GET = do_POST = do_PUT = do_DELETE = do_HEAD = do_PATCH = do_OPTIONS = handle_any

    def sounds(self):
        """As with AudioMuse's plugin: it lists `sonicSimilarity`, and any song sounds like whichever the server gives first."""
        at, _, q = self.path.partition("?")
        call, ask = at.rsplit("/", 1)[-1].removesuffix(".view"), dict(urllib.parse.parse_qsl(q))
        def get(what, **more):
            keep = {k: v for k, v in ask.items() if k in ("u", "p", "t", "s", "v", "c", "f")} | more
            c = http.client.HTTPConnection("127.0.0.1", BEHIND, timeout=20)
            c.request("GET", f"/rest/{what}?" + urllib.parse.urlencode(keep))
            return json.load(c.getresponse())
        if call == "getOpenSubsonicExtensions":
            all = get(call)
            all["subsonic-response"]["openSubsonicExtensions"].append({"name": "sonicSimilarity", "versions": [1]})
        elif call in ("getSonicSimilarTracks", "findSonicPath"):
            all = get("search3", query="", songCount="30", albumCount="0", artistCount="0")
            songs = all["subsonic-response"].pop("searchResult3", {}).get("song", [])
            if call == "findSonicPath":
                ends = [get("getSong", id=ask[k])["subsonic-response"]["song"] for k in ("startSongId", "endSongId")]
                songs = ends[:1] + [s for s in songs if s["id"] not in (ends[0]["id"], ends[1]["id"])][:8] + ends[1:]
            all["subsonic-response"]["sonicMatch"] = [{"entry": s, "similarity": 0.9} for s in songs if s["id"] != ask.get("id")]
        else:
            return None
        return json.dumps(all).encode()

    def hold(self, fault):
        """Says nothing until the fault's taken away, or they give up."""
        while any(f is fault for f in faults.now()):
            self.connection.settimeout(0.2)
            try:
                if self.connection.recv(1, socket.MSG_PEEK) == b"":
                    raise ConnectionResetError
            except TimeoutError:
                pass
        self.connection.settimeout(None)

    def pass_on(self, body, by):
        c = http.client.HTTPConnection("127.0.0.1", BEHIND, timeout=None)
        c.putrequest(self.command, self.path, skip_host=True, skip_accept_encoding=True)
        for k, v in self.headers.items():
            if k.lower() not in HOP:
                c.putheader(k, v)
        c.endheaders(body or None)
        r = c.getresponse()
        self.sent = 0
        try:
            length = r.getheader("Content-Length")
            whole = None
            if "truncate" in by:            # a reply that says it's complete, and isn't
                whole = r.read()
                whole = whole[:int(len(whole) * by["truncate"].get("part", 0.5))]
                length = str(len(whole))
            self.send_response_only(r.status, r.reason)
            for k, v in r.getheaders():
                if k.lower() not in HOP | {"content-length"}:
                    self.send_header(k, v)
            nobody = self.command == "HEAD" or r.status in (204, 304)
            chunked = length is None and not nobody
            if length is not None:
                self.send_header("Content-Length", length)
            elif chunked:
                self.send_header("Transfer-Encoding", "chunked")
            self.end_headers()
            if nobody:
                return r.status, 0
            slow = by.get("slow")
            while data := (whole if whole is not None else r.read1(16384)):
                whole = b"" if whole is not None else None
                for what in ("stall", "cut"):
                    if (f := by.get(what)) and self.sent + len(data) >= f.get("after", 0):
                        keep = data[:max(0, f.get("after", 0) - self.sent)]
                        self.put(keep, chunked)
                        if what == "cut":
                            self.connection.shutdown(socket.SHUT_RDWR)
                            raise ConnectionResetError
                        data = data[len(keep):]
                        by = {k: v for k, v in by.items() if k != "stall"}
                        self.hold(f)
                self.put(data, chunked)
                if slow:
                    time.sleep(len(data) / (slow["kbps"] * 125))
            if chunked:
                self.wfile.write(b"0\r\n\r\n")
        except OSError:
            self.close_connection = True
        finally:
            c.close()
        return r.status, self.sent

    def put(self, data, chunked):
        if data:
            self.wfile.write(b"%x\r\n%s\r\n" % (len(data), data) if chunked else data)
            self.wfile.flush()
            self.sent += len(data)


class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True
    request_queue_size = 128

    def handle_error(self, *_):
        pass


def main():
    server = None
    while True:
        if faults.refusing():
            if server:          # nothing listens, and what was open is dropped
                server.shutdown()
                server.server_close()
                server = None
                for c in list(open_now):
                    try:
                        c.shutdown(socket.SHUT_RDWR)
                    except OSError:
                        pass
        elif not server:
            server = Server(("127.0.0.1", PORT), Handler)
            threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True).start()
        time.sleep(0.05)


main()
