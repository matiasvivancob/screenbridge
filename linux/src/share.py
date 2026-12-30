# Run by share.rs: adds a virtual monitor through the desktop portal (which asks on this screen the first time), or,
# if the desktop can't or won't make one, mirrors one of its screens (SB_SHARE_MIRROR=1 mirrors straight away), and
# writes it to stdout as H.264 NAL units, each behind a 4-byte big-endian length. Arguments: kbps, token file, and the
# viewer's screen if it said: width, height, width in points, and 1 to turn this machine's own screens off while it
# shows (only beside a virtual monitor). `share.py restore <token file>` turns them back on (share.rs, after each share
# and at start, so a crash can't leave them off).
import ctypes, json, math, os, random, shutil, signal, subprocess, sys

import gi
gi.require_version("Gst", "1.0")
from gi.repository import Gio, GLib, Gst

token_file = sys.argv[2]
kbps = 0 if sys.argv[1] == "restore" else int(sys.argv[1])
blanked = os.path.join(os.path.dirname(token_file), "blanked.json")
signal.signal(signal.SIGTERM, signal.SIG_DFL)
# Dies with ScreenBridge (even a SIGKILL), so the portal session and its virtual monitor go too.
ctypes.CDLL(None).prctl(1, signal.SIGKILL)  # PR_SET_PDEATHSIG
if os.getppid() == 1:
    sys.exit(1)
Gst.init(None)
loop = GLib.MainLoop()


def fail(why):
    print("share:", why, file=sys.stderr, flush=True)
    os._exit(1)


def kscreen(*args):
    """KDE's display settings; from a distrobox, on the host."""
    cmd = ["kscreen-doctor"] if shutil.which("kscreen-doctor") else ["distrobox-host-exec", "kscreen-doctor"]
    return subprocess.run([*cmd, *args], capture_output=True, text=True, timeout=5, check=True).stdout


def mutter(method, args=None):
    """GNOME's display settings."""
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    d = "org.gnome.Mutter.DisplayConfig"
    return bus.call_sync(d, "/" + d.replace(".", "/"), d, method, args, None, 0, 5000, None).unpack()


def screens():
    """The desktop ("kde" or "gnome") and the names of its screens that are on."""
    try:
        return "kde", [o["name"] for o in json.loads(kscreen("-j"))["outputs"] if o.get("enabled")]
    except Exception:
        _, _, logical, _ = mutter("GetCurrentState")
        return "gnome", sorted({m[0] for l in logical for m in l[5]})


def has_virtual(desk, names):
    """An enabled virtual screen outside the set we are about to turn off."""
    active = screens()[1]
    if desk == "kde":
        return any(n.endswith(".ScreenBridge") and n not in names for n in active)
    return any(n.startswith("Meta-") for n in active)


def turn(desk, names, on):
    """Turns these screens on or off. Off only while another screen (the virtual monitor) stays on."""
    if not names:
        return
    if desk == "kde":
        if not on and not has_virtual(desk, names):
            raise RuntimeError("no virtual screen would stay on")
        kscreen(*(f"output.{n}.{'enable' if on else 'disable'}" for n in names))
        return
    serial, monitors, logical, _ = mutter("GetCurrentState")
    if not on:  # it may also turn on screens that were off (a closed laptop panel): all but the virtual ones go
        names = [c[0] for l in logical for c in l[5] if not c[0].startswith("Meta-")]
    mode = {m[0][0]: next((x for x in m[1] if x[6].get("is-current")), None) or next((x for x in m[1] if x[6].get("is-preferred")), m[1][0]) for m in monitors}
    keep = logical if on else [l for l in logical if not {c[0] for c in l[5]} & set(names)]
    out = [(l[0], l[1], l[2], l[3], l[4], [(c[0], mode[c[0]][0], {}) for c in l[5]]) for l in keep]
    if on:  # The virtual screen may already be gone. Start at (0, 0) if nothing is left.
        x = max((l[0] + round(mode[l[5][0][0]][1] / l[2]) for l in keep), default=0)
        for n in names:
            if n in mode and n not in {c[0] for l in keep for c in l[5]}:
                scale = mode[n][4]
                out.append((x, 0, scale, 0, False, [(n, mode[n][0], {})]))
                x += round(mode[n][1] / scale)
    if not out:
        raise RuntimeError("no screen would be on")
    left, top = min(l[0] for l in out), min(l[1] for l in out)
    out = [(l[0] - left, l[1] - top, l[2], l[3], l[4] or (i == 0 and not any(o[4] for o in out)), l[5]) for i, l in enumerate(out)]
    mutter("ApplyMonitorsConfig", GLib.Variant("(uua(iiduba(ssa{sv}))a{sv})", (serial, 1, out, {})))  # 1: until the next change, not saved


def restore():
    try:
        with open(blanked) as f:
            desk, names = json.load(f)
    except OSError:
        return
    on = screens()[1]
    turn(desk, [n for n in names if n not in on], True)
    os.remove(blanked)
    print("share: own screens back on", file=sys.stderr, flush=True)


if sys.argv[1] == "restore":
    restore()
    sys.exit(0)


def fit(w, h, points):
    """Gives the new monitor the viewer's resolution (the portal always makes 1920x1080)."""
    def look():
        outs = json.loads(kscreen("-j"))["outputs"]
        me = next(o for o in outs if o["name"].endswith(".ScreenBridge"))
        return outs, me, next((m["id"] for m in me["modes"] if m["size"] == {"width": w, "height": h}), None)

    outs, me, mode = look()
    if mode and mode == me["currentModeId"]:
        return
    me_is, scale = f"output.{me['id']}.", me["scale"]
    if not mode:
        kscreen(f"{me_is}addCustomMode.{w}.{h}.60000.full")
        mode = look()[2]
        if scale == 1:  # new to KDE, which remembers what the owner sets after
            scale = round(w / points * 120) / 120
    set_ = [f"{me_is}mode.{mode}", f"{me_is}scale.{scale}"]
    # Monitors to the right or below move over if it now reaches them.
    (x, y), (ow, oh) = (me["pos"]["x"], me["pos"]["y"]), (me["size"]["width"] / me["scale"], me["size"]["height"] / me["scale"])
    right, below = math.ceil(x + w / scale), math.ceil(y + h / scale)
    for o in outs:
        ox, oy = o["pos"]["x"], o["pos"]["y"]
        if o is me or not o["enabled"]:
            continue
        if int(x + ow) <= ox < right:
            set_.append(f"output.{o['id']}.position.{right},{oy}")
        elif int(y + oh) <= oy < below:
            set_.append(f"output.{o['id']}.position.{ox},{below}")
    kscreen(*set_)


def portal():
    bus = portal.bus = Gio.bus_get_sync(Gio.BusType.SESSION)  # kept: the portal ends the session when this connection goes away
    name, path, cast = "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.ScreenCast"
    # Tells the portal who is asking, so its dialog and its remembered answer name ScreenBridge.
    app, entry = "app.screenbridge.ScreenBridge", os.path.expanduser("~/.local/share/applications/app.screenbridge.ScreenBridge.desktop")
    if not os.path.exists(entry):
        os.makedirs(os.path.dirname(entry), exist_ok=True)
        with open(entry, "w") as f:
            f.write(f"[Desktop Entry]\nType=Application\nName=ScreenBridge\nNoDisplay=true\nExec={os.readlink(f'/proc/{os.getppid()}/exe')}\n")
    try:
        bus.call_sync(name, path, "org.freedesktop.host.portal.Registry", "Register", GLib.Variant("(sa{sv})", (app, {})), None, 0, -1, None)
    except GLib.Error:  # portals before 1.19 (Ubuntu 24.04, Zorin 18) don't have it; the dialog just names the app less well
        pass
    me = bus.get_unique_name()[1:].replace(".", "_")

    class Refused(Exception):
        pass

    def ask(method, sig, *args, **opts):
        token = f"sb{random.randrange(1 << 30)}"
        opts = {k: GLib.Variant("u" if isinstance(v, int) else "s", v) for k, v in opts.items()}
        opts["handle_token"] = GLib.Variant("s", token)
        got = []

        def answer(*a):
            got.append(a[5].unpack())
            loop.quit()

        sub = bus.signal_subscribe(name, "org.freedesktop.portal.Request", "Response", f"{path}/request/{me}/{token}", None, 0, answer)
        bus.call_sync(name, path, cast, method, GLib.Variant(sig, (*args, opts)), None, 0, -1, None)
        loop.run()
        bus.signal_unsubscribe(sub)
        code, result = got[0]
        if code:
            raise Refused(f"{method}: not allowed on this screen")
        return result

    def start(kind):
        """One portal session: 4 = a new virtual monitor, 1 = an existing screen. Each remembers its own answer."""
        session = ask("CreateSession", "(a{sv})", session_handle_token=f"sb{kind}")["session_handle"]
        opts = {"types": kind, "cursor_mode": 2, "persist_mode": 2}  # pointer in the picture, remember the answer
        tokens = token_file if kind == 4 else token_file + ".mirror"
        try:
            opts["restore_token"] = open(tokens).read()
        except OSError:
            pass
        try:
            ask("SelectSources", "(oa{sv})", session, **opts)
            r = ask("Start", "(osa{sv})", session, "")
        except Exception:
            bus.call_sync(name, session, "org.freedesktop.portal.Session", "Close", None, None, 0, -1, None)
            raise
        if "restore_token" in r:
            with open(os.open(tokens, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as f:
                f.write(r["restore_token"])
        return session, r

    try:
        offered = bus.call_sync(name, path, "org.freedesktop.DBus.Properties", "Get", GLib.Variant("(ss)", (cast, "AvailableSourceTypes")), None, 0, -1, None).unpack()[0]
    except Exception:
        offered = 1
    try:
        restore()  # a share this one replaces may have left them off
        before = screens()
    except Exception as e:
        before = None
        print("share: can't see this machine's screens:", repr(e), file=sys.stderr, flush=True)
    kinds = [4, 1] if offered & 4 and not os.getenv("SB_SHARE_MIRROR") else [1]
    for kind in kinds:
        try:
            session, r = start(kind)
            break
        except Exception as e:
            print(f"share: {'virtual monitor' if kind == 4 else 'mirror'}: {e}", file=sys.stderr, flush=True)
    else:
        fail("not allowed on this screen")
    print(f"share: {'virtual monitor' if kind == 4 else 'mirroring a screen'}", file=sys.stderr, flush=True)
    bus.signal_subscribe(name, "org.freedesktop.portal.Session", "Closed", session, None, 0, lambda *a: fail("stopped on this screen"))
    try:
        if kind == 4 and len(sys.argv) > 3:
            fit(*map(int, sys.argv[3:6]))
    except Exception as e:
        print("share: keeps its resolution:", repr(e), file=sys.stderr, flush=True)
    tries = [40]
    sized = sized_ref

    def own_screens():
        """Run from the main loop once the video runs: GNOME only adds the virtual monitor ("Meta-0") when its stream
        starts. Retried every 250 ms until it's there (10 s at most)."""
        try:
            if kind != 4 or not before:
                return False
            desk, names = before
            if len(sys.argv) > 6 and sys.argv[6] == "1":
                if not has_virtual(desk, names):
                    tries[0] -= 1
                    if tries[0]:
                        return True
                    raise RuntimeError("the virtual monitor never appeared")
                with open(blanked, "w") as f:  # written first: restore() needs it even if this dies halfway
                    json.dump(before, f)
                turn(desk, names, False)
                print("share: own screens off", file=sys.stderr, flush=True)
            else:  # KDE may bring back an earlier "off" for this set of screens
                on = screens()[1]
                turn(desk, [n for n in names if n not in on], True)
        except Exception as e:
            print("share: own screens unchanged:", repr(e), file=sys.stderr, flush=True)
        return False

    GLib.timeout_add(250, own_screens)

    def source():
        _, fds = bus.call_with_unix_fd_list_sync(name, path, cast, "OpenPipeWireRemote", GLib.Variant("(oa{sv})", (session, {})), None, 0, -1, None, None)
        # Plain memory: negotiating DMA-BUF with KWin 6.6 / PipeWire 1.4 fails most of the time ("unhandled format").
        caps = "video/x-raw,format=BGRx"
        # GNOME makes its virtual monitor the size the stream asks for (1280x720 otherwise); KDE's is fixed (fit()).
        if kind == 4 and sized[0] and before and before[0] == "gnome" and len(sys.argv) > 5:
            caps += f",width={sys.argv[3]},height={sys.argv[4]}"  # a fixed framerate here fails to negotiate
        return f"pipewiresrc fd={fds.get(0)} path={r['streams'][0][0]} do-timestamp=true ! {caps}"

    return source


sized_ref = [True]  # cleared if the desktop won't take the viewer's size
TEST = "videotestsrc is-live=true ! video/x-raw,format=BGRx,width=2560,height=1600,framerate=60/1"
source = (lambda: TEST) if os.getenv("SB_SHARE_TEST") else portal()
tries = 20


def start():
    global pipe
    pipe = Gst.parse_launch(
        f"{source()} ! queue max-size-buffers=1 leaky=downstream ! vapostproc ! video/x-raw(memory:VAMemory),format=NV12 ! queue max-size-buffers=1"
        # cpb-size: 0.5 s of video (the smallest vah264enc accepts; its default is 2 s), so one frame can't take a big
        # burst of the link. key-int-max: the most it allows; TCP loses nothing, so a keyframe is only needed at the
        # start, and each one is a burst. target-usage 7: fastest preset (the encoder was the fps ceiling at 3024x1900).
        f" ! vah264enc rate-control=cbr bitrate={kbps} cpb-size={kbps // 2} b-frames=0 num-slices=1 key-int-max=1024 target-usage=7"
        " ! h264parse config-interval=-1 ! video/x-h264,stream-format=avc3,alignment=au ! fdsink fd=1 sync=false")
    bus = pipe.get_bus()
    bus.add_signal_watch()
    bus.connect("message::error", error)
    pipe.set_state(Gst.State.PLAYING)


def error(bus, m):
    global tries
    why = m.parse_error()[0].message
    if sized_ref[0] and any(s in why.lower() for s in ("negotiat", "no more input formats")):
        print("share: can't take the viewer's size:", why, file=sys.stderr, flush=True)
        sized_ref[0] = False
    elif "unhandled format" not in why or not tries:
        fail(why)
    # pipewiresrc 1.4 can't follow a change of resolution: start over.
    tries -= 1
    bus.remove_signal_watch()
    pipe.set_state(Gst.State.NULL)
    GLib.timeout_add(100, start)


start()
loop.run()
