# Using ScreenBridge

## Host, client and the main window (PC)

**Nothing connects on its own.** The PC is the host: its monitors, keyboard and mouse. The main window (opens when you
start ScreenBridge by hand, and from the tray) has a **Home** tab: pick the client (a Mac seen on the network) and press
**Start sharing**. That links to that Mac, turns every enabled display on and shares the keyboard and mouse.
**Stop sharing** turns all of it off. Linux machines (Steam Deck, server) can be the client too: Start shows their
extra monitor full screen on the PC's main monitor and moves the keyboard and mouse onto it; Pause/Break comes back to
the PC, the switch hotkey goes over again. The first time, the Linux machine may ask on its own screen to allow screen
sharing. ScreenBridge there starts at desktop login (the Deck: Desktop Mode only). Ticking "Turn off its own screen
while sharing" under a Linux machine darkens its own screens while its extra monitor is on the PC; they come back on
when sharing stops or the PC drops away.
The other tabs (Displays, Layout, Keys, Clipboard, Machines) are the settings.

While sharing, each display still toggles on its own from either computer, and the link survives the Mac sleeping and
waking and short network drops (displays that were on come back).

## The tray icon (PC)

| Action | Result |
|---|---|
| Double-click | Open the main window |
| Right-click / click | Menu: status, one checkable item per display while sharing, **Turn all displays on/off**, **Start sharing with <Mac>/Stop sharing**, **Open ScreenBridge…**, **Start with Windows**, **Quit** |
| Hover | Current status |

A balloon appears only when you need to act (click Allow on the Mac) or something failed, with the reason.
Closing a viewer window (Alt+F4) turns that display off; the link stays up.

## The menu-bar icon (Mac)

Status line, one checkable item per display the PC offers (click to turn it on/off; the PC opens or closes its window),
**Disconnect from <PC>** (the PC stays disconnected until you connect it again), **Allowed PCs** (remove one to make it ask
again; removing the PC that is linked disconnects it), **Open at Login**, **Quit**.
The icon shows two displays while any display is on.

## In a viewer window

| Key / action | Result |
|---|---|
| **F11** | Fullscreen ↔ window |
| **F10** or right-click | Settings menu, applied live: bitrate, codec, frame rate, encoder priority, rate control, cursor overlay, refresh picture, close |
| **Alt+F4** | Close this viewer. That display turns off; the link to the Mac stays up. |

Viewers are ordinary windows (not always on top). Mouse and keyboard input in them is ignored.

**Draw the cursor on the PC (lower pointer lag)** is on by default. The Mac sends pointer position and shape separately
from the video, and the PC draws the pointer over the latest picture without waiting for another video frame. Toggle
it per viewer with F10; turning it off returns to the pointer captured in the Mac's video. This does not send mouse input.

The title bar shows live numbers, for example `60 fps · Mac encode 12.8 ms (max 19.8) · decode 0.3 ms · present 0.8 ms · 31.2 Mbps · H.264`.
`N lost` means that many frames were damaged and the stream re-synced.

## Settings (tray → Settings…)

| Setting | Notes |
|---|---|
| **Connect in the background** | Link to the Mac as soon as ScreenBridge starts. Off = connect from the tray menu when you want. |
| **Mac** | *Automatic* picks the first Mac found. Choose a specific one if you have several. *Manual address* is for a Mac that can't be discovered (another subnet, VPN): `192.168.1.104` or `host:47800`. |
| **Displays** | One row per virtual display: enabled (offered in the menus), size, which PC monitor shows it, start fullscreen, **On at connect** (turns on by itself whenever the link comes up). Up to 4. *Match monitor* sets the size to that monitor's native resolution, which gives the sharpest text. |
| **Codec** | H.264 works everywhere. HEVC gives better quality per Mbps but needs the HEVC Video Extensions on the PC. AV1 and VP9 are encoded on the Mac's CPU (about 2.7 and 3.7 cores per 1440p display), have no frame-rate ceiling from the single hardware encoder and finish desktop frames faster; they need the AV1 / VP9 Video Extensions on the PC. See [CODECS.md](CODECS.md). |
| **Bitrate** | 20–40 Mbps is plenty on wired gigabit for a 1440p desktop. |
| **Frame rate** | 60 is right for most monitors. 120 halves the capture wait and looks smoother on a 120/144 Hz monitor, at more GPU cost on the Mac. |
| **Prioritize encoding speed** | Trades some quality for lower encode time. |
| **Apple low-latency rate control** | Off by default (encoding measured faster without it). The Mac pref `enc.llrc` overrides this when set. |
| **Draw the cursor on the PC (lowest pointer lag)** | On by default. Draw the Mac pointer separately from video for lower pointer lag; the starting value for each viewer. |

Saved settings are picked up within a couple of seconds: a display that is on is rebuilt if its size or monitor changed;
stream settings, including cursor overlay, apply to the next display you turn on. The F10 menu changes a running display immediately and saves the choice as the new default (bitrate, codec and frame rate for that display only).

## Keyboard, mouse and clipboard (KVM)

The PC's mouse and keyboard can drive the Mac, and through Universal Control an iPad next to the Mac. Don't run
Synergy or KvmBridge at the same time.

**Turn it on:** tray → Settings… → **KVM**.

| Tab | Setting |
|---|---|
| Layout | **Share this PC's keyboard and mouse with the Mac**, the Mac's address (`auto` follows the discovered Mac) and port 47812, **Pointer speed on the Mac**. Drag the Mac block next to your monitors; the green line is the linked edge. **Jump to the iPad from**: a PC screen and side (bottom, top, left, right or off); the purple line shows it. **Allow edge continuity** (default on): off = crossing edges does nothing in either direction, only the hotkey and Pause/Break switch; **Keep iPad edge jump** keeps the purple edge working while it is off. **Allow screen change** (default on): off = edge crossings and returns leave the Mac viewers as they are (the hotkey still brings them up and minimizes them). **Mouse update rate**: 1000 Hz (default), 500 Hz or 250 Hz for raw motion sent to the Mac. **Arrange the Mac's own screens** moves the Mac displays (sent to the Mac). |
| Keys | Which PC key sends Control, Option and Command. **Switch-computer hotkey** (default Ctrl+Shift+Alt+Home) brings the Mac screens up and the input to the Mac; press it again to come back. Pause/Break always brings input back to the PC. |
| Clipboard | **Share the clipboard with the Mac**: text, images (PNG) and files up to 8 MB. |

**Using it:**
- Push the pointer through the green edge to move onto the Mac; push back through the same Mac edge to return.
  The Mac's screen viewers come up fullscreen when you cross and minimize when you return (unless **Allow screen change** is off).
- Push the purple edge for about half a second to go straight to the iPad. The first time, cross from the Mac to the
  iPad once so the Mac learns where the iPad sits; it re-learns by itself if the arrangement changes.
- Mac menu → **Network** pins ScreenBridge to one network interface (Automatic by default). Keep the PC's Mac address `auto`.

**On the Mac, the first time:** approve **Input Helper** in System Settings → General → Login Items, and grant Input
Monitoring and Accessibility (the menu shows an item for each until done). The Karabiner DriverKit VirtualHIDDevice
driver must be installed and active.

## Files

| Where | What |
|---|---|
| `%APPDATA%\ScreenBridge\config.json` | PC settings and this PC's id |
| `%APPDATA%\ScreenBridge\discovered.json` | Macs heard on the network |
| `%APPDATA%\ScreenBridge\kvm.json` | KVM settings (`ipad_side`, `ipad_screen`, `edge_continuity`, `ipad_without_edge`, `screen_change`, `poll_ms`, `local_cursor`, hotkey, keys, clipboard) |
| `%APPDATA%\ScreenBridge\kvm-state.json` | Last Mac display layout and iPad position, cached for the Layout tab |
| Mac: `defaults read com.matiasvivancob.screenbridge allowedPCs` | PCs allowed on this Mac |
| Mac: `defaults read com.matiasvivancob.screenbridge kvm.ipad` | Where the Mac thinks the iPad is (display id, edge, fraction) |
| Mac: `~/Library/Logs/ScreenBridge.log` | Mac log (KVM, displays, encoder) |
