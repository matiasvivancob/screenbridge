# Run by share.rs: adds a virtual monitor through the desktop portal (which asks on this screen the first time) and
# writes it to stdout as H.264 NAL units, each behind a 4-byte big-endian length. Arguments: kbps, token file, and the
# viewer's screen if it said: width, height, width in points.
import json, math, os, random, signal, subprocess, sys

import gi
gi.require_version("Gst", "1.0")
from gi.repository import Gio, GLib, Gst

kbps, token_file = int(sys.argv[1]), sys.argv[2]
signal.signal(signal.SIGTERM, signal.SIG_DFL)
Gst.init(None)
loop = GLib.MainLoop()


def fail(why):
    print("share:", why, file=sys.stderr, flush=True)
    os._exit(1)


def fit(w, h, points):
    """Gives the new monitor the viewer's resolution (the portal always makes 1920x1080)."""
    def kscreen(*args):
        return subprocess.run(["kscreen-doctor", *args], capture_output=True, text=True, timeout=5, check=True).stdout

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
    bus.call_sync(name, path, "org.freedesktop.host.portal.Registry", "Register", GLib.Variant("(sa{sv})", (app, {})), None, 0, -1, None)
    me = bus.get_unique_name()[1:].replace(".", "_")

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
            fail(f"{method}: not allowed on this screen")
        return result

    session = ask("CreateSession", "(a{sv})", session_handle_token="sb")["session_handle"]
    bus.signal_subscribe(name, "org.freedesktop.portal.Session", "Closed", session, None, 0, lambda *a: fail("stopped on this screen"))
    opts = {"types": 4, "cursor_mode": 2, "persist_mode": 2}  # virtual monitor, pointer in the picture, remember the answer
    try:
        opts["restore_token"] = open(token_file).read()
    except OSError:
        pass
    ask("SelectSources", "(oa{sv})", session, **opts)
    r = ask("Start", "(osa{sv})", session, "")
    if "restore_token" in r:
        with open(os.open(token_file, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as f:
            f.write(r["restore_token"])
    try:
        if len(sys.argv) > 3:
            fit(*map(int, sys.argv[3:6]))
    except Exception as e:
        print("share: keeps its resolution:", repr(e), file=sys.stderr, flush=True)

    def source():
        _, fds = bus.call_with_unix_fd_list_sync(name, path, cast, "OpenPipeWireRemote", GLib.Variant("(oa{sv})", (session, {})), None, 0, -1, None, None)
        # Plain memory: negotiating DMA-BUF with KWin 6.6 / PipeWire 1.4 fails most of the time ("unhandled format").
        return f"pipewiresrc fd={fds.get(0)} path={r['streams'][0][0]} do-timestamp=true ! video/x-raw,format=BGRx"

    return source


TEST = "videotestsrc is-live=true ! video/x-raw,format=BGRx,width=2560,height=1600,framerate=60/1"
source = (lambda: TEST) if os.getenv("SB_SHARE_TEST") else portal()
tries = 20


def start():
    global pipe
    pipe = Gst.parse_launch(
        f"{source()} ! queue max-size-buffers=1 leaky=downstream ! vapostproc ! video/x-raw(memory:VAMemory),format=NV12 ! queue max-size-buffers=1"
        f" ! vah264enc rate-control=cbr bitrate={kbps} b-frames=0 num-slices=1 key-int-max=240"
        " ! h264parse config-interval=-1 ! video/x-h264,stream-format=avc3,alignment=au ! fdsink fd=1 sync=false")
    bus = pipe.get_bus()
    bus.add_signal_watch()
    bus.connect("message::error", error)
    pipe.set_state(Gst.State.PLAYING)


def error(bus, m):
    global tries
    why = m.parse_error()[0].message
    if "unhandled format" not in why or not tries:
        fail(why)
    # pipewiresrc 1.4 can't follow a change of resolution: start over.
    tries -= 1
    bus.remove_signal_watch()
    pipe.set_state(Gst.State.NULL)
    GLib.timeout_add(100, start)


start()
loop.run()
