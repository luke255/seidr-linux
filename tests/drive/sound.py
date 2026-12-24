"""How loud a recording is, and its main note. Plain Python: the host has no numpy."""
import math


def describe(a, rate):
    if not a:
        return {"db": None, "hz": None}
    peak = max(max(a), -min(a))
    rms = math.sqrt(sum(x * x for x in a) / len(a))
    out = {"db": round(20 * math.log10(rms / 32768), 1) if rms else None, "peak": round(peak / 32768, 3), "hz": None,
           "seconds": round(len(a) / rate, 2)}
    if peak < 50:
        return out | {"silent": True}
    # The longest stretch without sound between two with it: a gap between songs shows here.
    first = next(i for i, x in enumerate(a) if abs(x) >= 20)
    last = next(i for i in range(len(a) - 1, -1, -1) if abs(a[i]) >= 20)
    quiet = longest = 0
    for x in a[first:last + 1]:
        quiet = quiet + 1 if -20 < x < 20 else 0
        longest = max(longest, quiet)
    out["longest_silence_ms"] = round(longest * 1000 / rate, 1)
    mid = a[max(0, len(a) // 2 - rate // 4):][:rate // 2]
    out["hz"] = round(pitch(mid, rate), 1)
    return out


def power(a, rate, hz):
    """Goertzel: how much of one frequency there is."""
    k = 2 * math.cos(2 * math.pi * hz / rate)
    s1 = s2 = 0.0
    for x in a:
        s1, s2 = x + k * s1 - s2, s1
    return s1 * s1 + s2 * s2 - k * s1 * s2


def pitch(a, rate):
    """The strongest frequency from 60 to 2000 Hz: a rough look, then closer."""
    small = a[::6]
    r = rate / 6
    n = min(len(small), 2000)
    step = r / n
    best = max((60 + i * step for i in range(int(1940 / step))), key=lambda f: power(small[:n], r, f))
    for step in (step / 3, step / 12, step / 48):
        best = max((best + i * step for i in range(-4, 5)), key=lambda f: power(small, r, f))
    return best
