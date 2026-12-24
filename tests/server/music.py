"""The made-up music: the same every time, from SEED. Nothing here is anybody's.

Every song is one steady note, and no two songs have the same one, so listening tells you which is playing (`hz` in
catalog.json, and what `drive.py NAME hear` says).
"""
import colorsys, hashlib, json, os, random, shutil, subprocess, sys
from concurrent.futures import ThreadPoolExecutor

SEED = 20261224
RATE = 44100
CACHE = os.path.expanduser("~/.cache/seidr-linux/test-music")
LONG = ("The Extraordinarily Long and Winding Title of an Album That Somebody Really Ought to Have Shortened Before It Was "
        "Pressed, Volume Two (Expanded Anniversary Edition)")

# title, artist, year, genre, songs, then what's special about it
ALBUMS = [
    dict(t="Första ljuset", a="Åsa Öberg", y=2021, g="Folk", songs=["Morgon över sjön", "Ängen", "Ä", "Är du vaken?", "Örnens flykt", "Smörgåsvisan", "Även idag", "Åter hem"], lyrics="synced"),
    dict(t="Älvdans", a="Åsa Öberg", y=2024, g="Folk", songs=["Dimma", "Källan", "Spelmannen", "Över ån", "Näcken", "Sista dansen"], lyrics="plain", rg=True),
    dict(t="夜の散歩", a="山田花子", y=2019, g="Ambient", songs=["月明かり", "静かな道", "夜の散歩", "猫と電灯", "夜明け前", "家へ帰る"], lyrics="synced"),
    dict(t="城市之光", a="王小明", y=2020, g="Pop", songs=["城市之光", "地铁", "雨后", "再见，夏天", "你好", "星期天"], lyrics="plain"),
    dict(t="Seam", a="The Joiners", y=2018, g="Electronic", songs=["Seam, Part One", "Seam, Part Two", "Seam, Part Three", "Seam, Part Four"], gapless=True),
    dict(t="Long Haul", a="Slow Freight", y=2016, g="Ambient", songs=["Eight Minutes", "Twenty Minutes", "Three Quarters of an Hour"], secs=[480, 1200, 2700], cover="dark"),
    dict(t="Summer Sampler", a="Various Artists", y=2022, g="Pop", songs=14, various=True, comp=True),
    dict(t="The Quiet Room (Music from the Film)", a="Various Artists", y=2015, g="Soundtrack", songs=9, various=True, cover="grey"),
    dict(t="Collected Works", a="Nadia Okafor", y=2010, g="Classical", songs=18, discs=3, rg=True),
    dict(t=LONG, a="The Honourable Society of Remarkably Verbose Musicians and Their Friends", y=2008, g="Rock",
         songs=["A Song Whose Name Goes On for So Long That No Phone, Window or Lock Screen Could Ever Hope to Show the Whole of It at Once", "Short", "Another Fairly Long One, Though Not Nearly as Long as the First", "Coda"]),
    dict(t="Tin Roof", a="Marlow & Finch", y=1998, g="Blues", songs=8, f="mp3", embed=True),
    dict(t="Harbour Lights", a="Marlow & Finch", y=2003, g="Blues", songs=7, f="opus"),
    dict(t="Paper Planes at Dusk", a="Juniper Vale", y=2017, g="Indie", songs=9, f="m4a", embed=True),
    dict(t="Mixed Bag", a="Juniper Vale", y=2023, g="Indie", songs=8, f="mix"),
    dict(t="Loud and Quiet", a="Decibel Jones", y=2012, g="Rock", songs=8, rg=True, levels=True),
    dict(t="Demo Tape", a="Decibel Jones", y=None, g=None, songs=5, cover=None, bare=True),
    dict(t="No Picture", a="Plain Brown Wrapper", y=2005, g="Punk", songs=6, cover=None),
    dict(t="Greatest Hits", a="Juniper Vale", y=2025, g="Indie", songs=7, cover="light"),
    dict(t="Greatest Hits", a="The Tin Men", y=1991, g="Rock", songs=9, cover="wide"),
    dict(t="Hi-Res", a="Nadia Okafor", y=2022, g="Classical", songs=4, hires=True, cover="huge"),
    dict(t="One Thing", a="1999", y=2024, g="Electronic", songs=["One Thing 🎵"], kind="single"),
    dict(t="…And Then Some", a="the lowercase", y=2020, g="Electronic", songs=["(Intro)", "'Quoted'", "50% Off?", "C:\\Songs*", "[Brackets]"], kind="ep"),
    dict(t="שלום עולם", a="נועה בר", y=2014, g="Pop", songs=["שלום", "بيت صغير", "Mixed עברית and English"], cover="tiny"),
    dict(t="Songs for Small People", a="Uncle Button", y=2019, g="Children", songs=["The Counting Frog", "Rain on My Boots", "Where Is Teddy?", "Ten Sleepy Sheep", "The Bus Song", "Goodnight, Moonbeam"], lyrics="synced"),
    dict(t="Bedtime", a="Uncle Button", y=2021, g="Children", songs=6),
    dict(t="Night Drive", a="Neon Harbour", y=2023, g="Electronic", songs=10, feat=True, rg=True),
    dict(t="Afterimage", a="Neon Harbour", y=2026, g="Electronic", songs=9, lyrics="mixed"),
    dict(t="Kitchen Sessions", a="Rosa Lind", y=2013, g="Jazz", songs=11),
]
WORDS = (["Amber", "Broken", "Copper", "Distant", "Empty", "Faded", "Golden", "Hollow", "Idle", "Jagged", "Kindred", "Little", "Marble",
          "Narrow", "Open", "Paper", "Quiet", "Restless", "Silver", "Tender", "Uneven", "Velvet", "Winter", "Yellow"],
         ["Anchor", "Bridge", "Compass", "Doorway", "Echo", "Ferry", "Garden", "Hour", "Island", "Junction", "Kite", "Lantern", "Mirror",
          "Needle", "Orchard", "Parade", "Quarry", "River", "Signal", "Thread", "Umbrella", "Valley", "Window", "Yard"])
GUESTS = ["Ines Duarte", "Tomasz Wójcik", "Céline Faure", "DJ Smörgås", "Kofi Mensah", "Aoife Ní Bhriain", "The Tin Men", "Rosa Lind", "Zoë Brandt",
          "李雷", "Björklund Trio", "Marlow & Finch"]
LINES = ["There's a light on in the window", "and nobody's home", "The kettle sings a single note", "it holds it all night long",
         "Count the seconds, count the stars", "Åh, så länge sen", "One more time around the block", "and then we'll turn it off"]


def catalogue():
    """Every song, with everything the files are made from."""
    rnd = random.Random(SEED)
    names = [f"{a} {b}" for a in WORDS[0] for b in WORDS[1]]
    rnd.shuffle(names)
    out, n = [], 0
    for ai, al in enumerate(ALBUMS):
        titles = al["songs"] if isinstance(al["songs"], list) else [names.pop() for _ in range(al["songs"])]
        discs = al.get("discs", 1)
        folder = f"{ai + 1:02d} {al['a']} - {al['t']}".replace("/", "-").replace("\\", "-")[:70].strip()
        start = 0
        for i, title in enumerate(titles):
            per = len(titles) // discs
            disc, track = (i // per + 1, i % per + 1) if discs > 1 else (None, i + 1)
            f = al.get("f", "flac")
            if f == "mix":
                f = ["flac", "mp3", "opus", "m4a"][i % 4]
            secs = al["secs"][i] if "secs" in al else 20 if al.get("gapless") else rnd.randint(15, 45)
            artist = GUESTS[i % len(GUESTS)] if al.get("various") else al["a"]
            guest = GUESTS[(i * 5) % len(GUESTS)] if al.get("feat") and i % 3 == 0 else None
            level = [-30, -24, -18, -14, -10, -6, -4, -3][i] if al.get("levels") else -12
            words = al.get("lyrics")
            if words == "mixed":
                words = ["synced", None, "plain"][i % 3]
            # Half are files beside the song, half are inside it.
            s = dict(n=n, title=title, artist=artist + (f" feat. {guest}" if guest else ""), album=al["t"], album_artist=al["a"], year=al["y"], genre=al["g"],
                     disc=disc, track=None if al.get("bare") else track, seconds=secs, format=f, hz=200 + 4 * n if not al.get("gapless") else 330,
                     level=level, path=f"{folder}/{f'{disc}-' if disc else ''}{track:02d}.{f}", lyrics=words, lyrics_in="file" if i % 2 else "tag",
                     start=start if al.get("gapless") else 0, gapless=bool(al.get("gapless")), hires=bool(al.get("hires")),
                     cover=al.get("cover", "colour"), embed=bool(al.get("embed")), compilation=bool(al.get("comp")), kind=al.get("kind"),
                     gain=round(-18 - level, 2) if al.get("rg") else None, album_index=ai)
            if al.get("gapless"):
                start += secs
            out.append(s)
            n += 1
    return out


def words(s):
    if s["lyrics"] == "synced":
        step = max(2, s["seconds"] / (len(LINES) + 1))
        return "\n".join(f"[{int(t // 60):02d}:{t % 60:05.2f}]{l}" for i, l in enumerate(LINES) for t in [1 + i * step] if t < s["seconds"])
    return "\n".join(LINES)


def cover(kind, i, path):
    """Colours all round the wheel, and the awkward ones: nearly black, nearly white, grey, not square, enormous and tiny."""
    from PIL import Image, ImageDraw
    rnd = random.Random(SEED + i)
    size = {"huge": (3000, 3000), "tiny": (90, 90), "wide": (900, 600)}.get(kind, (600, 600))
    hue = (i * 0.381966) % 1

    def c(h, s, v):
        return tuple(int(255 * x) for x in colorsys.hsv_to_rgb(h % 1, s, v))
    if kind == "dark":
        a, b, d = (8, 8, 10), (22, 20, 28), (40, 36, 48)
    elif kind == "light":
        a, b, d = (250, 249, 246), (236, 233, 226), (214, 208, 200)
    elif kind == "grey":
        a, b, d = (90, 90, 90), (140, 140, 140), (60, 60, 60)
    else:
        a, b, d = c(hue, 0.85, 0.85), c(hue + 0.08, 0.7, 0.45), c(hue + 0.5, 0.8, 0.95)
    im = Image.new("RGB", (60, 60))
    for y in range(60):
        for x in range(60):
            f = (x + y) / 118
            im.putpixel((x, y), tuple(int(p + (q - p) * f) for p, q in zip(a, b)))
    im = im.resize(size, Image.BICUBIC)
    dr, m = ImageDraw.Draw(im), min(size)
    for _ in range(3):
        r, x, y = rnd.uniform(0.08, 0.28) * m, rnd.uniform(0.1, 0.9) * size[0], rnd.uniform(0.1, 0.9) * size[1]
        dr.ellipse((x - r, y - r, x + r, y + r), fill=d if rnd.random() < 0.6 else b)
    im.save(path, quality=88)


def ffmpeg(*a):
    subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", *a], check=True, stdin=subprocess.DEVNULL)


def make_song(root, s):
    out = os.path.join(root, s["path"])
    rate = 96000 if s["hires"] else 22050 if s["seconds"] > 300 else RATE
    amp = 10 ** (s["level"] / 20)
    if s["gapless"]:        # one unbroken note, cut to the sample
        wave = f"{amp}*sin(2*PI*{s['hz']}*(t+{s['start']}))"
        chain = "anull"
    else:
        wave = f"{amp}*(0.85*sin(2*PI*{s['hz']}*t)+0.1*sin(2*PI*{s['hz'] * 2}*t))"
        chain = f"afade=t=in:d=0.02,afade=t=out:st={s['seconds'] - 0.02}:d=0.02"
    stereo = "" if s["seconds"] > 300 else "|" + wave
    tags = {"title": s["title"], "artist": s["artist"], "album": s["album"], "album_artist": s["album_artist"], "date": s["year"], "genre": s["genre"],
            "track": s["track"], "disc": s["disc"], "compilation": 1 if s["compilation"] else None, "releasetype": s["kind"],
            "discsubtitle": f"Part {s['disc']}" if s["disc"] else None}
    if s["gain"] is not None:
        tags |= {"REPLAYGAIN_TRACK_GAIN": f"{s['gain']:.2f} dB", "REPLAYGAIN_TRACK_PEAK": f"{amp:.6f}",
                 "REPLAYGAIN_ALBUM_GAIN": "-6.00 dB", "REPLAYGAIN_ALBUM_PEAK": "0.700000"}
    if s["lyrics"]:
        if s["lyrics_in"] == "tag":
            tags["lyrics"] = words(s)
        else:
            with open(out.rsplit(".", 1)[0] + (".lrc" if s["lyrics"] == "synced" else ".txt"), "w") as f:
                f.write(words(s) + "\n")
    where = "-metadata:s:a:0" if s["format"] == "opus" else "-metadata"
    meta = [x for k, v in tags.items() if v is not None for x in (where, f"{k}={v}")]
    codec = {"flac": ["-c:a", "flac", "-sample_fmt", "s32" if s["hires"] else "s16"], "mp3": ["-c:a", "libmp3lame", "-b:a", "128k", "-id3v2_version", "4"],
             "opus": ["-c:a", "libopus", "-b:a", "64k"], "m4a": ["-c:a", "aac", "-b:a", "96k"]}[s["format"]]
    pic = os.path.join(os.path.dirname(out), "cover.jpg")
    embed = ["-i", pic, "-map", "0:a", "-map", "1:v", "-c:v", "copy", "-disposition:v", "attached_pic"] if s["embed"] else []
    ffmpeg("-f", "lavfi", "-i", f"aevalsrc=exprs='{wave}{stereo}':s={rate}:d={s['seconds']}", *embed, "-af", chain,
           *(["-ar", "48000"] if s["format"] == "opus" else []), *codec, "-fflags", "+bitexact", "-flags:a", "+bitexact", *meta, out)


def build(say=print):
    """The music folder, made once and kept: its name is a hash of this file, so changing the recipe makes a new one."""
    with open(__file__, "rb") as f:
        key = hashlib.sha256(f.read()).hexdigest()[:12]
    done = f"{CACHE}/{key}"
    if os.path.exists(f"{done}/catalog.json"):
        return done
    import fcntl
    os.makedirs(CACHE, exist_ok=True)
    with open(f"{CACHE}/lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if os.path.exists(f"{done}/catalog.json"):
            return done
        songs = catalogue()
        say(f"making {len(songs)} songs (once; kept in {done})")
        os.makedirs(f"{done}/music", exist_ok=True)
        for s in songs:
            os.makedirs(os.path.dirname(f"{done}/music/{s['path']}"), exist_ok=True)
        for s in {x["album_index"]: x for x in songs}.values():
            if s["cover"]:
                cover(s["cover"], s["album_index"], os.path.join(os.path.dirname(f"{done}/music/{s['path']}"), "cover.jpg"))
        with ThreadPoolExecutor(4) as pool:
            list(pool.map(lambda s: make_song(f"{done}/music", s), songs))
        for s in songs:
            folder = os.path.dirname(f"{done}/music/{s['path']}")
            if s["embed"] and os.path.exists(f"{folder}/cover.jpg") and s["track"] == len([x for x in songs if x["album_index"] == s["album_index"]]):
                os.unlink(f"{folder}/cover.jpg")
            # Recently added goes by these: one album every 23 days, the newest on 1 December 2026.
            when = 1796083200 - (len(ALBUMS) - 1 - s["album_index"]) * 23 * 86400
            os.utime(f"{done}/music/{s['path']}", (when, when))
        with open(f"{done}/catalog.json", "w") as f:
            json.dump(songs, f, ensure_ascii=False, indent=1)
    return done


if __name__ == "__main__":
    print(build())
