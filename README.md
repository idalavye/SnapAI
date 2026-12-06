<p align="center"><img src="assets/AppIcon.png" width="128" alt="SnapAI icon"></p>

# SnapAI

Fast macOS screenshot & screen-recording tool written in Rust, built for handing
captures to AI agents (Claude Code, Cursor, etc.). Everything lands on the
clipboard immediately; files are written to `~/Pictures/SnapAI` as well.

* Single binary: menu-bar daemon **and** CLI (Raycast / skhd / scripts).
* Screenshot → clipboard gets a **PNG downscaled for AI** (long edge 1568 px by default),
  so `Cmd+V` in Claude Code pastes the picture. Full-resolution PNG goes to disk and its
  path is printed on stdout (set `clipboard.mode = "image+path"` to also copy the path).
* Recording → H.264 MP4 on disk; clipboard gets the **path** and a **keyframe contact sheet PNG**
  (agents can't watch video, but they can read a grid of frames).
* Native ScreenCaptureKit, no Electron, no Swift runtime; capture-to-clipboard is
  typically well under 100 ms.

## Install

Download `SnapAI-<version>-arm64.dmg` from [the latest release](https://github.com/idalavye/SnapAI/releases/latest),
open it and drag SnapAI to Applications. Releases are signed with a Developer ID and notarized. SnapAI tells you when a
newer version is out (menu bar → Check for Updates…, or `snapai update`); "Update and Relaunch" downloads it, checks
its checksum, signature, team and notarization, swaps it in and reopens. What changed is in [CHANGELOG.md](CHANGELOG.md);
how releases are made is in [RELEASING.md](RELEASING.md).

## Build from source

```bash
cargo build --release            # target/release/snapai
scripts/bundle.sh --install      # SnapAI.app in /Applications + ~/.local/bin/snapai
```

First run asks for **Screen Recording** permission (System Settings → Privacy & Security).
Run `scripts/make-signing-cert.sh` once first: it creates a self-signed "SnapAI Dev"
certificate so the permission survives rebuilds (ad-hoc signatures change every build and
macOS then forgets the grant), resets the stale permission entry, reinstalls the app and
opens the Screen Recording pane. Toggle SnapAI on there, then **quit and reopen SnapAI**:
macOS caches the answer per process, so a grant only takes effect after a relaunch.

If SnapAI shows as enabled in System Settings but still reports "permission denied", the
toggle belongs to an older build's signature. Run the script above (or
`tccutil reset ScreenCapture dev.snapai.app`, reinstall, re-grant, relaunch).

SnapAI uses the **native macOS screenshot shortcuts**. Hand them over once with

```bash
scripts/macos-shortcuts.sh disable     # `restore` brings the Apple shortcuts back
```

Until you do, macOS answers the same keystroke: registering a hotkey does not take it away
from the system. On Cmd+Shift+4 the macOS crosshair takes the drag, saves a file on the
Desktop and copies nothing, so SnapAI's overlay would never get a selection. SnapAI
therefore skips its overlay on a colliding press and shows "macOS took Cmd+Shift+4"
instead. `snapai doctor` lists which hotkeys still collide.

### Capture banners

After every capture SnapAI slides a small card into the bottom-right corner with a
thumbnail: **click it** to open the file with its default app (Preview / QuickTime),
or press **Finder** to reveal it. It fades out after 7 s. This is an in-app panel, so it
needs no permission.

Native macOS notifications (Notification Center) are only used when the app is signed
with an **Apple-issued** certificate: for self-signed or ad-hoc builds macOS rejects the
authorization request. If you want real notifications, get a free "Apple Development"
certificate (Xcode → Settings → Accounts → add your Apple ID → Manage Certificates);
`scripts/bundle.sh` picks it up automatically, or set `SNAPAI_SIGN_IDENTITY`.

## Usage

```bash
snapai                       # start the menu-bar daemon (hotkeys + IPC)
snapai shot                  # region select (uses the daemon if running)
snapai shot screen           # display under the cursor
snapai shot window           # window under the cursor
snapai rec                   # toggle recording (region select on start)
snapai rec --duration 10     # standalone: record 10 s and exit
snapai ctl rec stop          # raw daemon command; also: ping, shot region, quit
snapai config --init         # create ~/.config/snapai/config.toml
snapai doctor                # do macOS screenshot shortcuts still fire on the hotkeys?
```

Every command prints `ok <path>` (or `err <reason>`) and exits non-zero on error, so it
composes with Raycast script commands and skhd:

```
# skhdrc
ctrl + alt - 4 : ~/.local/bin/snapai shot
ctrl + alt - r : ~/.local/bin/snapai rec
```

### Default hotkeys (daemon)

| Action          | Hotkey       | (macOS default it replaces) |
|-----------------|--------------|-----------------------------|
| Region          | Cmd+Shift+4  | area screenshot             |
| Screen          | Cmd+Shift+3  | full screenshot             |
| Record toggle   | Cmd+Shift+5  | screenshot/recording toolbar|
| Window          | Cmd+Shift+6  | Touch Bar screenshot        |

Overlay: drag to select, **Enter/Space** = whole display, **Esc / right-click** = cancel.

### With Claude Code

1. `Cmd+Shift+4`, drag a region.
2. In the Claude Code prompt press **Cmd+V** — the downscaled PNG is attached.
3. Need the full-res file instead? `snapai shot` prints the path; or set
   `clipboard.mode = "image+path"` in the config (then some inputs paste the path text
   rather than the image).

For recordings the clipboard holds the keyframe contact sheet image; the MP4 path is
printed on stdout (`ok <mp4> <frames.png>`).

## Config

`~/.config/snapai/config.toml` (run `snapai config --init` for a commented default):

```toml
output_dir = "~/Pictures/SnapAI"

[clipboard]
mode = "image"           # image | image+path | path
max_long_edge = 1568

[screenshot]
show_cursor = false
png_compression = "fast"

[record]
fps = 30
scale = 1.0              # 1.0 = native pixels, 0.5 = half
codec = "h264"           # or hevc
keyframe_interval_secs = 2.0
max_keyframes = 12
thumb_width = 640

[hotkeys]
region = "Cmd+Shift+4"
screen = "Cmd+Shift+3"
window = "Cmd+Shift+6"
record = "Cmd+Shift+5"

[notify]
banner = true
sound = true
```

## Layout

```
src/main.rs      clap CLI, daemon/oneshot dispatch
src/app.rs       main-thread state machine (all events posted to the main queue)
src/capture.rs   ScreenCaptureKit screenshots (display / window), window hit-test
src/overlay.rs   region-selection overlay (borderless NSWindow, custom NSView)
src/record.rs    SCStream + SCRecordingOutput, keyframe tap for the contact sheet
src/image.rs     BGRA→RGBA, resize (fast_image_resize), PNG, contact sheet
src/clipboard.rs NSPasteboard (PNG + string + file URL)
src/tray.rs      menu bar item, src/hotkeys.rs global hotkeys, src/ipc.rs unix socket
src/notify.rs    banners (native UNUserNotificationCenter when authorized, else src/toast.rs)
src/toast.rs     in-app capture card (animated NSPanel, bottom-right): click opens, "Finder" reveals
```
