# Kasumi

A transparent, click-through, always-on-top frame statistics overlay for Windows. It reads frame
timing from Windows event tracing (ETW) and hardware counters from NVML / Windows performance
counters, so nothing is injected into games.

## Program

Everything is one executable, `kasumi.exe`:

- It collects frame stats and hardware readouts on a background thread and draws the overlay over
  the game while the game is in front (even if focus moves to another monitor). Without admin
  rights it reads frame data from the Kasumi background service, which it offers to install.
- The tray icon opens a menu: **Settings**, **Show / hide overlay**, and **Quit**. Double-clicking
  the tray icon opens the settings window.
- It starts the GPUI settings window in its own process (the same exe with `--settings`), tied to
  the overlay's lifetime. Closing the settings window leaves the overlay running; closing the
  overlay (or pressing the quit hotkey) closes the settings window too.
- `kasumi.exe --settings` opens only the settings window.
- `kasumi.exe --demo` shows the overlay and widgets with made-up game data, to check a layout
  without a game (no tracing, service or admin rights needed).
- `kasumi.exe --frametest` runs the frame timing diagnostic (add `--load-gfx` to load the
  graphics stack first).

Build with `cargo build --release`; the program is `target/release/kasumi.exe`. The build embeds
`assets/kasumi.ico` (drawn by `assets/make-icon.ps1`) when the Windows SDK's rc.exe is installed.

## Widgets

Each widget is its own floating window, placed on one of nine spots on the game's monitor:

- **Stats panel**: fps and frame time, 1% / 0.1% lows, frame generation, the frame-time graph,
  GPU, CPU, VRAM and RAM rows, latency and the bottleneck verdict.
- **Frame pacing** (laid out like Special K's): how long the session has run, its average fps, the
  1% and 0.1% lows as bars against that average, the average frame time (and the cap's when a
  limiter holds the game), render latency, the last 2 s of frame times and their variation, and
  how much of each real frame the GPU and CPU are busy.
- **Latency** (laid out like Special K's): the GPU and CPU with the fps each could reach on its own;
  10 s of where a frame's time goes (simulation and render submit with Reflex, present to screen,
  GPU and CPU busy) on a scale in ms and fps, with the GPU and CPU busy levels as bold lines and the
  verdict on the limiting one; then simulation-to-screen latency, the frame interval, and a bar of
  the latency's parts.

The session average and lows count every frame since the game appeared, from frame times kept to
0.001 ms.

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

- **Show in game**: the same switch as the show/hide hotkey and the tray menu.
- **Preset**: Minimal (fps, frame time and lows), Standard (the full stats panel) or Full (the
  stats panel, frame pacing and latency in three corners).
- **Widgets**: switch each widget on or off; click one to edit it.
- **Look**: background opacity, shared by every widget.
- **Hotkeys**: see above.
- **The selected widget**: its spot, and for the stats panel which sections it shows.
- **Reset to defaults** restores the built-in values (hotkeys included) and saves them.
