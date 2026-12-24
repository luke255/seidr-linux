#!/usr/bin/python3
"""Makes 72 made-up covers, 900 px JPEGs as a server sends them: covers.py FOLDER. No real album's art. 24 are parts of the
photographs and drawings that come with GNOME and Fedora, so keep them on this computer."""
import colorsys, glob, math, os, random, subprocess, sys

from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

N = 900
FONT = next((f for p in ("Adwaita*Sans*.ttf", "*Inter*.ttf", "*DejaVuSans-Bold.ttf", "*.ttf") for f in sorted(glob.glob(f"/usr/share/fonts/**/{p}", recursive=True))), None)
WORDS = ["Low Tide", "Glass Hour", "Nine Lanterns", "Paper Birds", "Undertow", "Half Light", "Copper", "Wren", "Slow Rain"]


def hsv(h, s, v):
    return tuple(int(c * 255) for c in colorsys.hsv_to_rgb(h % 1, s, v))


def blend(a, b, sideways=False):
    ramp = Image.linear_gradient("L").resize((N, N))
    if sideways:
        ramp = ramp.rotate(90)
    return Image.composite(Image.new("RGB", (N, N), b), Image.new("RGB", (N, N), a), ramp)


def words(im, r, colour, size=110, at=None):
    d = ImageDraw.Draw(im)
    d.text(at or (60, r.choice([60, 640])), r.choice(WORDS).replace(" ", "\n"), fill=colour, font=ImageFont.truetype(FONT, size), spacing=0)
    return im


def grain(im, amount):
    noise = Image.effect_noise((N, N), amount).convert("RGB")
    return ImageChops.overlay(im, noise)


def made(i):
    r = random.Random(i * 7919)
    h, kind = r.random(), i % 16
    if kind == 0:  # one colour, big words
        return words(Image.new("RGB", (N, N), hsv(h, .85, .85)), r, "white", 170)
    if kind == 1:  # black, a disc
        im = Image.new("RGB", (N, N), (12, 12, 14))
        ImageDraw.Draw(im).ellipse((220, 180, 680, 640), fill=hsv(h, .9, .95))
        return words(im, r, (235, 235, 235), 70, (60, 760))
    if kind == 2:  # a dusk of two colours
        return words(grain(blend(hsv(h, .6, .35), hsv(h + .35, .7, .95)), 30), r, "white")
    if kind == 3:  # white with a small title in one colour
        im = Image.new("RGB", (N, N), (244, 243, 240))
        ImageDraw.Draw(im).rectangle((100, 140, 800, 560), fill=(40, 40, 42))
        return words(im, r, hsv(h, .9, .85), 90, (100, 620))
    if kind == 4:  # stripes
        im = Image.new("RGB", (N, N))
        for k in range(12):
            ImageDraw.Draw(im).rectangle((0, k * 75, N, k * 75 + 75), fill=hsv(h + k * .035, .75, .4 + .05 * k))
        return im
    if kind == 5:  # muted, two soft colours
        im = blend(hsv(h, .25, .45), hsv(h + .1, .3, .35))
        for k in range(40):
            x, y, s = r.randrange(N), r.randrange(N), r.randrange(20, 90)
            ImageDraw.Draw(im).ellipse((x, y, x + s, y + s), fill=hsv(h + .5, .3, .7))
        return im.filter(ImageFilter.GaussianBlur(6))
    if kind == 6:  # grey, with one thin coloured line
        im = grain(blend((20, 20, 20), (190, 190, 190)), 60)
        im = im.convert("L").convert("RGB")
        if i % 32 < 16:
            ImageDraw.Draw(im).line((200, 700, 640, 700), fill=hsv(h, .7, .8), width=4)
        return im
    if kind == 7:  # nearly black
        im = Image.new("RGB", (N, N), (8, 7, 10))
        ImageDraw.Draw(im).rectangle((400, 0, 420, N), fill=hsv(h, .8, .4))
        return im
    if kind == 8:  # pale pastel
        return words(grain(blend(hsv(h, .12, .98), hsv(h + .2, .2, .95)), 20), r, hsv(h, .5, .4))
    if kind == 9:  # a subject in the middle of another colour
        im = Image.new("RGB", (N, N), hsv(h, .5, .45))
        ImageDraw.Draw(im).ellipse((90, 90, 810, 810), fill=hsv(h + .45, .85, .85))
        return im
    if kind == 10:  # skin and hair on a plain wall, a shirt
        im = Image.new("RGB", (N, N), hsv(.58, .08, .85))
        d = ImageDraw.Draw(im)
        d.ellipse((250, 90, 650, 560), fill=(60, 42, 32)); d.ellipse((300, 150, 600, 540), fill=(214, 164, 130))
        d.rounded_rectangle((180, 540, 720, 960), 120, fill=hsv(h, .55, .7))
        return im.filter(ImageFilter.GaussianBlur(5))
    if kind == 11:  # confetti on white
        im = Image.new("RGB", (N, N), "white")
        for k in range(160):
            x, y, s = r.randrange(N), r.randrange(N), r.randrange(15, 70)
            ImageDraw.Draw(im).rectangle((x, y, x + s, y + s), fill=hsv(r.random(), .8, .9))
        return im
    if kind == 12:  # neon on night
        im = Image.new("RGB", (N, N), hsv(h, .7, .12))
        d = ImageDraw.Draw(im)
        for k in range(7):
            d.arc((60 + k * 50, 60 + k * 50, 840 - k * 50, 840 - k * 50), 20 * k, 200 + 20 * k, fill=hsv(h + .3 + k * .02, .9, 1), width=9)
        return im.filter(ImageFilter.GaussianBlur(2))
    if kind == 13:  # old paper
        return words(grain(Image.new("RGB", (N, N), (206, 184, 146)), 45), r, (92, 60, 38), 120)
    if kind == 14:  # half and half
        im = Image.new("RGB", (N, N), hsv(h, .8, .8))
        ImageDraw.Draw(im).polygon([(N, 0), (N, N), (0, N)], fill=hsv(h + .5, .8, .75))
        return im
    return words(grain(blend(hsv(h, .9, .25), hsv(h, .9, .05)), 40), r, hsv(h + .08, .9, 1), 140)  # deep, vivid words


def main(folder):
    os.makedirs(folder, exist_ok=True)
    for i in range(48):
        made(i).save(f"{folder}/{i:02}.jpg", quality=80)
    here = "/usr/share/backgrounds"
    photos = sorted(glob.glob(f"{here}/*/xe_*.jxl") + glob.glob(f"{here}/fedora-workstation/*.webp") + glob.glob(f"{here}/bluefin/*-day.jxl") + glob.glob(f"{here}/gnome/*-l.jxl"))
    random.Random(4).shuffle(photos)
    for i, photo in enumerate(photos[:24]):
        subprocess.run(["magick", photo, "-resize", "1600x1600^", "-gravity", ["center", "west", "east"][i % 3], "-extent", "1300x1300", "-resize", "900x900",
                        "-colorspace", "sRGB", "-strip", "-quality", "80", f"{folder}/{48 + i:02}.jpg"], check=True)


main(sys.argv[1])
