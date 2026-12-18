# Kasumi

A transparent, click-through, always-on-top frame statistics overlay for Windows. It reads frame
timing from Windows event tracing (ETW) and hardware counters from NVML / Windows performance
counters, so nothing is injected into games.

## Program

Everything is one executable, `kasumi.exe`:

- It collects frame stats and hardware readouts on a background thread and draws the overlay over
  the game while the game is in front (even if focus moves to another monitor). Event tracing
  needs admin rights: a portable or development copy asks for them (UAC) each time it starts.
  An installed copy reads frame data from the Kasumi background service instead (see below).
- The tray icon opens a menu: **Settings**, **Show / hide overlay**, and **Quit**. Double-clicking
  the tray icon opens the settings window.
- It starts the GPUI settings window in its own process (the same exe with `--settings`), tied to
  the overlay's lifetime. Closing the settings window leaves the overlay running; closing the
  overlay (or pressing the quit hotkey) closes the settings window too.
- `kasumi.exe --settings` opens only the settings window.
- `kasumi.exe --demo` shows the overlay and widgets with made-up game data, to check a layout
  without a game (no tracing, service or admin rights needed).
- `kasumi.exe --quit` closes every running copy, overlay and settings, even one running as admin
  (handy before a rebuild, which cannot replace a running exe).
- `kasumi.exe --frametest` runs the frame timing diagnostic (add `--load-gfx` to load the
  graphics stack first).

Build with `cargo build --release`; the program is `target/release/kasumi.exe`. The build embeds
`assets/kasumi.ico` (drawn by `assets/make-icon.ps1`) when the Windows SDK's rc.exe is installed.

## Background service

Install it from the **Background service** card on the Settings tab (one administrator prompt), or
run `kasumi.exe --install-service` as admin from an installer. It copies the program to
`C:\Program Files\Kasumi\kasumi-service.exe` and registers it as a LocalSystem service, like
Intel PresentMon's. Program Files is used because only administrators can change it: a service
program in a folder the user can write to would let any program running as the user take over
the PC. The service does not start with Windows: the overlay starts it when it opens (users
signed in at the PC may start it, nothing more), and it stops itself 10 s after the overlay
closes. The overlay only uses a service installed from the same build; otherwise it runs as
admin. The card's Remove button, or `kasumi.exe --uninstall-service`, removes it.

## Widgets

Each widget is its own floating window, placed on one of nine spots on the game's monitor:

- **Stats panel**: fps and frame time, 1% / 0.1% lows, frame generation, the frame-time graph,
  GPU, CPU, VRAM and RAM rows, latency and the bottleneck verdict. Its look (Bar or Card) is
  picked on its card in the settings window.
- **Frame pacing** (laid out like Special K's): how long the session has run, its average fps, the
  1% and 0.1% lows as bars against that average, the average frame time (and the cap's when a
  limiter holds the game), render latency, the latest frame times (one point per frame, as RTSS draws) and their variation, and
  how much of each real frame the GPU and CPU are busy.
- **Latency** (laid out like Special K's): the GPU and CPU with the fps each could reach on its own;
  the latest frames of where a frame's time goes (simulation and render submit with Reflex, present to screen,
  GPU and CPU busy) on a scale in ms and fps, with the GPU and CPU busy levels as bold lines and the
  verdict on the limiting one; then simulation-to-screen latency, the frame interval, and a bar of
  the latency's parts.

The lows are measured as Special K measures them, everywhere they show (stats panel, Bar and frame
pacing): over the last 1000 frames, the 1% low is the frame rate of the mean of the slowest 1% of
those frames, and the 0.1% low that of the slowest 0.1% (it shows once 500 frames are in). The average
fps is the mean frame time of the same 1000 frames. They are fixed at 1% and 0.1%, as in Special K.

## Hotkeys

Change them under **Hotkeys** in the settings window: click a key, then press the new
combination (Esc cancels, Backspace removes it). The overlay lets its hotkeys go while the settings
window is in front, so they can be recorded. Defaults:

- `Ctrl+Shift+F11` - hide/show the overlay. When no game is in front, it shows/hides the
  waiting/error panel instead.
- `Ctrl+Shift+F8` / `F9` / `F10` - hide/show the stats panel / frame pacing / latency.
- `Ctrl+Shift+F12` - quit.

## Settings

The settings window edits `%APPDATA%\Kasumi\config.json` (override the location with the
`KASUMI_CONFIG` environment variable). The overlay picks up changes while running. The stage on
the left is a mock game screen showing every widget that is on, with sample data, where it will
sit; drag a widget to move it, and it snaps to the nearest spot. The button left of the window
controls slides the stage out (only the settings column stays) and back in; the window remembers
which way it was left.

The settings column has two tabs, **Widgets** and **Settings**:

- **Widgets**: show in game (the same switch as the show/hide hotkey and the tray menu), then a
  card per widget with its on/off switch. The selected widget's card opens up with its options:
  for the stats panel its style (Bar is one slim line: the frame generation running (its name, DLSS in green, FSR in
  red, XeSS in blue) left of the fps while it runs, frame time, lows, then
  GPU, CPU, VRAM and RAM, muted; it stays plain until something goes wrong, when a hitch shows its frame time
  in red and the limiting part gets a tint. Card is the full panel) and which sections it shows.
  The style changes only the stats panel. Drag widgets on the stage to move them.
- **Settings**: the theme, whether the background is Transparent or Opaque (shared by every widget), the hotkeys (see above), the background service, whether
  closing the settings window quits Kasumi or leaves the overlay in the tray (debug builds always
  quit, so a rebuild never finds a copy still running), and Reset to the built-in values.

Click a widget on the stage to open its card. Switched-off widgets stay on the stage, faded.
