"""Everybody and everything on the throwaway server. The same every time; plays are counted back from today at noon UTC.

Who's who, and what each account is for, is in docs/TESTING.md.
"""
import base64, gzip, io, json, random, time, urllib.error, urllib.parse, urllib.request
import music

PASSWORD = "seidr"
USERS = [("admin", "Admin", True), ("alice", "Alice", False), ("Björn", "Björn Åström", False), ("kid", "Kiddo", False), ("guest", "Guest", False)]
DAY = 86400


class Api:
    def __init__(self, base, user):
        self.base, self.user, self.token = base, user, None

    def http(self, path, data=None, method=None, headers=None):
        r = urllib.request.Request(self.base + path, data=data, headers=headers or {}, method=method)
        with urllib.request.urlopen(r, timeout=60) as f:
            return f.read()

    def sub(self, call, **ask):
        q = [("u", self.user), ("p", PASSWORD), ("v", "1.16.1"), ("c", "test-setup"), ("f", "json")]
        q += [(k, x) for k, v in ask.items() if v is not None for x in (v if isinstance(v, list) else [v])]
        out = json.loads(self.http(f"/rest/{call}.view", urllib.parse.urlencode(q).encode()))["subsonic-response"]
        if out["status"] != "ok":
            raise RuntimeError(f"{call}: {out['error']}")
        return out

    def native(self, path, body=None, method=None):
        if not self.token:
            self.token = json.loads(self.http("/auth/login", json.dumps({"username": self.user, "password": PASSWORD}).encode(), headers={"Content-Type": "application/json"}))["token"]
        head = {"Content-Type": "application/json", "X-ND-Authorization": "Bearer " + self.token}
        return json.loads(self.http("/api/" + path, json.dumps(body).encode() if body is not None else None, method, head) or b"null")

    def picture(self, playlist, jpeg):
        edge = "seidrtestpicture"
        body = (f"--{edge}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"p.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n").encode() + jpeg + f"\r\n--{edge}--\r\n".encode()
        self.native("playlist?_end=1")
        self.http(f"/api/playlist/{playlist}/image", body, "POST", {"Content-Type": f"multipart/form-data; boundary={edge}", "X-ND-Authorization": "Bearer " + self.token})

    def scanned(self, songs, seconds=120):
        end = time.time() + seconds
        while time.time() < end:
            s = self.sub("getScanStatus")["scanStatus"]
            if not s["scanning"] and s.get("count", 0) >= songs:
                return
            time.sleep(0.25)
        raise RuntimeError("the scan never finished")

    def playlist(self, name, songs=(), public=False, comment=None):
        # Navidrome sets the owner from the login, and says nothing about privacy here.
        id = self.sub("createPlaylist", name=name, songId=list(songs))["playlist"]["id"]
        self.sub("updatePlaylist", playlistId=id, public=str(public).lower(), comment=comment)
        return id


def jpeg(i):
    import os, tempfile
    with tempfile.NamedTemporaryFile(suffix=".jpg") as f:
        music.cover("colour", i, f.name)
        return open(f.name, "rb").read()


def packed(prefix, note):
    return prefix + base64.b64encode(gzip.compress(json.dumps(note).encode(), mtime=0)).decode()


def fill(base, songs, say=print):
    rnd = random.Random(music.SEED)
    now = int(time.time()) // DAY * DAY + DAY // 2
    if now > time.time():
        now -= DAY
    first = Api(base, "admin")
    first.http("/auth/createAdmin", json.dumps({"username": "admin", "password": PASSWORD}).encode(), headers={"Content-Type": "application/json"})
    first.scanned(len(songs))
    for u, name, admin in USERS[1:]:
        first.native("user", {"userName": u, "name": name, "password": PASSWORD, "isAdmin": admin, "email": ""}, "POST")
    admin, alice, bjorn, kid, guest = (Api(base, u[0]) for u in USERS)

    # The server's ids, found by album and place, matched to the catalogue.
    there = {}
    for s in admin.native("song?_start=0&_end=1000&_sort=title"):
        there[s["path"]] = s
    for s in songs:
        s["id"], s["albumId"], s["artistId"] = (there[s["path"]][k] for k in ("id", "albumId", "artistId"))
    of = lambda t, a=None: [s for s in songs if s["album"].startswith(t) and (a is None or s["album_artist"] == a)]
    ids = lambda l: [s["id"] for s in l]
    pick = lambda n, pool: rnd.sample(pool, n)
    song = lambda t: next(s for s in songs if s["title"] == t)
    normal = [s for s in songs if s["seconds"] < 300]
    kids = of("Songs for Small") + of("Bedtime")

    # Kids' lists: Alice's are the real ones. Björn's is a decoy: it must never count for Alice's kid.
    alice.playlist("Seidr: Kids Approved", ids(kids + of("Första")[:3]), True)
    alice.playlist("Seidr: Kids Safe Titles", ids(of("Första")[3:] + of("Night Drive")[:4]), True)
    alice.playlist("Seidr: Kids Safe Art", ids(of("Night Drive")[2:6] + of("夜の")), True)
    bjorn.playlist("Seidr: Kids Approved", ids(of("No Picture")), True)

    # Ordinary ones.
    mix = pick(30, normal)
    made = {
        "Morning Mix": alice.playlist("Morning Mix", ids(mix), True, "For the way to work"),
        "Secret Plans": alice.playlist("Secret Plans", ids(pick(12, normal))),
        "Å, ä och ö": alice.playlist("Å, ä och ö", ids(of("Första") + of("Älv"))),
        "Everything": alice.playlist("Everything", ids(songs)),
        "Twice Over": alice.playlist("Twice Over", ids(mix[:5] + mix[:3] + [mix[0]])),
        "Empty": alice.playlist("Empty"),
        "Gapless": alice.playlist("Gapless", ids(of("Seam"))),
        "Long": alice.playlist("A Playlist with a Name So Long That It Can't Possibly Fit on One Line in a Sidebar, or Probably on Two of Them Either", ids(pick(8, normal))),
        "Bedtime for the kids": alice.playlist("Bedtime for the kids", ids(kids[:8] + of("Night Drive")[:2]), True),
        "Björn's Party": bjorn.playlist("Björn's Party", ids(pick(25, normal)), True),
        "Björn's Private": bjorn.playlist("Björn's Private", ids(pick(6, normal))),
        "Admin's Private": admin.playlist("Admin's Private", ids(pick(5, normal))),
        "My Songs": kid.playlist("My Songs", ids(kids[:4])),
    }
    alice.picture(made["Morning Mix"], jpeg(7))
    for n, r in (("Smart: Most Played", {"all": [{"gt": {"playcount": 2}}], "sort": "-playcount", "limit": 50}),
                 ("Smart: FLAC from the 2020s", {"all": [{"is": {"filetype": "flac"}}, {"any": [{"inTheRange": {"year": [2020, 2029]}}, {"contains": {"title": "é"}}]}], "sort": "artist,-year"}),
                 ("Smart: Loved Lately", {"all": [{"is": {"loved": True}}, {"inTheLast": {"dateloved": 30}}], "sort": "-dateloved"}),
                 ("Smart: Matches Nothing", {"all": [{"is": {"artist": "Nobody at All"}}]}),
                 ("Smart: From the Future", {"any": [{"gt": {"year": 2000}}, {"is": {"fieldfromthefuture": "x"}}], "sort": "title", "limit": 20})):
        try:
            made[n] = alice.native("playlist", {"name": n, "comment": "", "public": False, "rules": r}, "POST")["id"]
        except urllib.error.HTTPError as e:
            say(f"note: the server refused {n}: {e.read().decode()[:200]}")

    # What Seiðr keeps in playlists of its own. Björn has used it on other devices; Alice never has.
    alice.playlist("Bad: Songs", ids(of("Tin Roof")[:2]))
    alice.playlist("Bad: Art", ids(of("Harbour")[:1]))
    alice.playlist("Bad: Lyrics")
    ms = now * 1000
    old = ms - 40 * DAY * 1000
    profile = bjorn.playlist("Seidr: Profile", public=True, comment=json.dumps({"v": 1, "at": old, "set": {"theme": {"v": "green", "t": old}, "picture": {"v": True, "t": old}}}, separators=(",", ":")))
    bjorn.picture(profile, jpeg(3))
    bjorn.playlist("Seidr: Settings", comment=json.dumps({"v": 1, "at": old, "set": {
        "library_grid": {"v": True, "t": old}, "playlist_sort_default": {"v": "title:asc", "t": old}, "star.loved": {"v": "2026-01-05T10:00:00Z", "t": old},
        "a_setting_from_the_future": {"v": 7, "t": old}, "played": {"v": {"loved": old}, "t": old}}}, separators=(",", ":")))
    phone = "0b1d6a52-0000-4000-8000-00000000b001"
    bjorn.playlist("Seidr: Listening", public=True, comment=json.dumps({"v": 1, "devices": {phone: {"n": "Björn's phone", "k": "phone", "s": mix[0]["id"], "st": "stop", "at": old, "u": old}}}, ensure_ascii=False))
    bjorn.playlist("Seidr: Queue", comment=packed("seidr-own1:", {"v": 1, "device": phone, "name": "Björn's phone", "kind": "phone", "rev": old, "hold": None, "ask": None}))
    bjorn.playlist("Seidr: Queue", public=True, comment=packed("seidr1:", {"v": 1, "room": None, "ask": None}))
    bjorn.sub("createBookmark", id=of("Första")[0]["id"], position=0, comment="Seidr lyrics offset: +650ms")
    bjorn.sub("createBookmark", id=of("Long Haul")[1]["id"], position=600000)

    # Loves and ratings, the oldest first.
    for who, n in ((alice, 24), (bjorn, 9), (kid, 0)):
        for s in pick(n, normal):
            who.sub("star", id=s["id"])
        for s in pick(n, normal):
            who.sub("setRating", id=s["id"], rating=rnd.randint(1, 5))
    alice.sub("star", albumId=[of("Harbour")[0]["albumId"], of("夜の")[0]["albumId"], of("No Picture")[0]["albumId"]])
    alice.sub("star", artistId=[of("Seam")[0]["artistId"], of("Första")[0]["artistId"]])
    alice.sub("star", id=made["Morning Mix"])
    alice.sub("setRating", id=of("Harbour")[0]["albumId"], rating=4)
    kid.sub("star", id=ids(kids[:3]))

    # Plays. Alice: two years of them, with songs for Hot (lately), Rediscover (a lot, then nothing for half a year) and neither.
    plays = {"alice": [], "Björn": [], "kid": []}
    pool = pick(110, [s for s in normal if s["album"] not in ("Demo Tape", "Hi-Res")])
    hot, rest, others = pool[:20], pool[20:42], pool[42:]

    def play(who, s, days):
        plays[who].append((int(now - days * DAY - rnd.randint(0, 6) * 3600 - rnd.randint(0, 3000)), s["id"]))
    for i, s in enumerate(hot):
        for _ in range(12 - i // 2):
            play("alice", s, rnd.uniform(1, 85))
    for i, s in enumerate(rest):
        for _ in range(5 + (22 - i) // 3):
            play("alice", s, rnd.uniform(190, 700))
    for s in others:
        for _ in range(rnd.choice((1, 1, 2, 3, 4))):
            play("alice", s, rnd.uniform(5, 700))
    # Björn joined this year, so his log is everything he's ever played. The kid has a few; the guest and the admin none.
    joined = min(300, time.gmtime(now).tm_yday - 5) if time.gmtime(now).tm_yday > 60 else 40
    for s in pick(45, normal):
        for _ in range(rnd.randint(1, 5)):
            play("Björn", s, rnd.uniform(1, joined))
    for s in kids:
        play("kid", s, rnd.uniform(1, 60))
    for api, name in ((alice, "alice"), (bjorn, "Björn"), (kid, "kid")):
        log = sorted(plays[name])
        for i in range(0, len(log), 50):
            api.sub("scrobble", id=[x for _, x in log[i:i + 50]], time=[t * 1000 for t, _ in log[i:i + 50]], submission="true")

    # Wrapped!: a tool's, for Björn this time and for Alice the time before. Alice's newest is left for the app to make.
    t = time.gmtime(now)
    year = t.tm_year if t.tm_mon == 12 else t.tm_year - 1
    for api, who, y in ((bjorn, "Björn", year), (alice, "alice", year - 1)):
        top = pick(40, normal)
        row = lambda s, n: {"id": s["id"], "title": s["title"], "artist": s["artist"], "plays": n}
        note = {"wrapped": 1, "from": f"{y}-01-01", "to": f"{y}-11-30", "final": True, "minutes": 21600, "genres": 11,
                "topSongs": [row(s, 41 - 3 * i) for i, s in enumerate(top[:5])],
                "topArtists": [{"id": s["artistId"], "name": s["artist"], "plays": 97 - 9 * i} for i, s in enumerate(top[5:10])],
                "topAlbums": [{"id": s["albumId"], "name": s["album"], "artist": s["album_artist"], "plays": 60 - 5 * i} for i, s in enumerate(top[10:15])],
                "topGenres": [{"name": g, "plays": 210 - 30 * i} for i, g in enumerate(("Folk", "Electronic", "Indie", "Ambient", "Rock"))],
                "months": [1810, 1650, 2040, 1720, 1900, 2210, 2350, 2080, 1760, 1930, 2150, 0], "topDay": {"date": f"{y}-07-18", "minutes": 312}}
        api.playlist(f"Seidr: Wrapped! {y} ({who})", ids(top), comment=json.dumps(note, ensure_ascii=False))
    return {"playlists": made, "plays": {k: len(v) for k, v in plays.items()}, "hot": ids(hot), "rediscover": ids(rest)}
