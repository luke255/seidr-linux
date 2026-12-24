"""The command line: every method of Verbs, its arguments taken from its signature."""
import inspect, json, os, sys

USAGE = """drive.py NAME start [--app-id ID] [--size 1280x800] [--internet] [--animations] [--idle SECONDS] [--lang sv_SE.UTF-8]
                    [--share-net OTHER] [--env KEY=VALUE] [-- COMMAND ...]
drive.py NAME run [--app-id ID] [--name second] [--home second] [--env KEY=VALUE] -- COMMAND ...
drive.py NAME stop | log [app|shell|driver|...] | COMMAND ...
drive.py list
"""


def signature(verb):
    from verbs import Verbs
    f = getattr(Verbs, verb, None)
    if verb.startswith("_") or verb == "do" or not inspect.isfunction(f):
        return None
    return {k: p for k, p in inspect.signature(f).parameters.items() if k != "self"}


def bind(verb, args, kw):
    """What a call from Python means, as named arguments."""
    ps = signature(verb)
    if ps is None:
        raise AttributeError(f"there's no command called {verb}")
    out, args = dict(kw), list(args)
    for k, p in ps.items():
        if p.kind is p.VAR_POSITIONAL:
            out[k], args = args, []
        elif args and k not in out:
            out[k] = args.pop(0)
    if args:
        raise TypeError(f"{verb} got too many arguments")
    return out


def parse(verb, words, ps):
    pos, kw = [], {}
    words = list(words)
    while words:
        w = words.pop(0)
        if not (w.startswith("--") and len(w) > 2):
            pos.append(w)
            continue
        k, _, v = w[2:].partition("=")
        k = k.replace("-", "_")
        off = k.startswith("no_") and k[3:] in ps
        k = k[3:] if off else k
        if k not in ps:
            sys.exit(f"{verb} has no --{k}. {usage(verb)}")
        if ps[k].annotation is bool:
            kw[k] = not off
        else:
            kw[k] = v if _ else (words.pop(0) if words else sys.exit(f"--{k} needs a value"))
    args = bind(verb, pos, kw)
    for k, v in args.items():
        t = ps[k].annotation
        if t in (int, float) and isinstance(v, str):
            args[k] = t(v)
        elif t is bool and isinstance(v, str):
            args[k] = v in ("on", "true", "yes", "1")
    for k, p in ps.items():
        if p.default is p.empty and p.kind is not p.VAR_POSITIONAL and k not in args:
            sys.exit(usage(verb))
    return args


def usage(verb):
    from verbs import Verbs
    bits = [verb.replace("_", "-")]
    for k, p in signature(verb).items():
        bits.append(f"{k.upper()}..." if p.kind is p.VAR_POSITIONAL else k.upper() if p.default is p.empty else
                    f"[--{k}]" if p.annotation is bool else f"[--{k} {p.default!r}]" if p.default not in ("", None) else f"[--{k} ...]")
    return " ".join(bits) + "\n      " + inspect.getdoc(getattr(Verbs, verb))


def options(words, known):
    """start's and run's own options, up to `--`."""
    argv = []
    if "--" in words:
        i = words.index("--")
        words, argv = words[:i], words[i + 1:]
    out = {}
    while words:
        k = words.pop(0).removeprefix("--").replace("-", "_")
        if k not in known:
            sys.exit(f"there's no --{k}\n{USAGE}")
        if known[k] is bool:
            out[k] = True
        elif k == "env":
            a, _, b = words.pop(0).partition("=")
            out.setdefault("env", {})[a] = b
        else:
            v = words.pop(0)
            out[k] = tuple(int(x) for x in v.split("x")) if k == "size" else known[k](v)
    return out, argv


def main(words):
    from drive import KEPT, RUNS, Drive, DriveError
    from verbs import Verbs
    if not words or words[0] in ("-h", "--help", "help"):
        print(USAGE)
        for k, f in vars(Verbs).items():
            if not k.startswith("_") and k not in ("do", "run", "quit") and inspect.isfunction(f):
                print("  " + usage(k))
        return
    try:
        if words[0] == "list":
            for n in sorted(os.listdir(RUNS)) if os.path.isdir(RUNS) else []:
                print(n, "running" if Drive(n).running() else "left over: stop it")
            return
        d, verb, rest = Drive(words[0]), (words[1:] or ["state"])[0].replace("-", "_"), words[2:]
        if verb == "start":
            o, argv = options(rest, {"app_id": str, "size": str, "internet": bool, "animations": bool, "idle": int, "lang": str,
                                     "share_net": str, "env": str})
            d.start(argv or None, **o)
            print(f"{d.name} is up. Logs: {d.kept}/logs")
        elif verb == "stop":
            d.stop()
        elif verb == "run":
            o, argv = options(rest, {"app_id": str, "name": str, "home": str, "env": str})
            d.run(argv, **o)
        elif verb == "log":
            print(d._tail(rest[0] if rest else "app", int(rest[1]) if rest[1:] else 40), end="")
        else:
            ps = signature(verb)
            if ps is None:
                sys.exit(f"there's no command called {verb}. See: drive.py --help")
            args = parse(verb, rest, ps)
            for k in ("path",):
                if args.get(k):
                    args[k] = os.path.abspath(args[k])
            out = d.do(verb, **args)
            if out is False:
                print("no")
                sys.exit(1)
            if out not in (None, True, ""):
                print(out if isinstance(out, (str, int)) else json.dumps(out, ensure_ascii=False, indent=1))
    except DriveError as e:
        sys.exit(f"{e}")
