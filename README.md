# Kasumi

A transparent, click-through, always-on-top frame statistics overlay for Windows. It reads frame
timing from Windows event tracing (ETW) and hardware counters from NVML and Windows performance
counters, so nothing is injected into games.

## Running it

Everything is one executable, `kasumi.exe`. Build it with `cargo build --release`; the program is
`target/release/kasumi.exe`. The build embeds `assets/kasumi.ico` (drawn by `assets/make-icon.ps1`)
when the Windows SDK's `rc.exe` is installed.

| Command | What it does |
|---|---|
| `kasumi.exe` | Starts the overlay, the tray icon and the settings window. |
| `kasumi.exe --settings` | Opens only the settings window. |
| `kasumi.exe --demo` | Shows the overlay and widgets with made-up game data, to check a layout without a game. Needs no tracing, service or admin rights. |
| `kasumi.exe --quit` | Closes every running copy, overlay and settings, even one running as admin. Use it before a rebuild, which cannot replace a running exe. |
| `kasumi.exe --install-service`, `--uninstall-service` | Install or remove the background service (see below). Run as admin. |
| `kasumi.exe --frametest` | Runs the frame timing diagnostic. Add `--load-gfx` to load the graphics stack first. |

The overlay collects frame stats and hardware readouts on a background thread and draws over the
game while the game is in front, even if focus moves to another monitor. The tray icon opens a
menu with **Settings**, **Show / hide overlay** and **Quit**, and a double click opens the settings
window.

The settings window runs as its own process (the same exe with `--settings`), tied to the
overlay's lifetime. Closing it leaves the overlay running. Closing the overlay, or pressing the
quit hotkey, closes it too.

Event tracing needs admin rights. A portable or development copy asks for them (UAC) each time it
starts. An installed copy reads frame data from the background service instead.

## Background service

Install it from the **Background service** card on the Settings tab, with one administrator
prompt. It copies the program to `C:\Program Files\Kasumi\kasumi-service.exe` and registers it as
a LocalSystem service, like Intel PresentMon's. Program Files is used because only administrators
can change it. A service program in a folder the user can write to would let any program running
as the user take over the PC.

- The service does not start with Windows. The overlay starts it when it opens, and it stops
  itself 10 s after the overlay closes.
- The overlay only uses a service installed from the same build. Otherwise it runs as admin.
- The card's Remove button, or `kasumi.exe --uninstall-service`, removes it.

## Widgets

Each widget is its own floating window, placed on one of nine spots on the game's monitor.

- **Stats panel**: fps and frame time, 1% and 0.1% lows, frame generation, the frame-time graph,
  GPU, CPU, VRAM and RAM rows, latency and the bottleneck verdict. It comes in three styles:
  - **Card** is the full panel.
  - **Bar** is one slim line: the running frame generation (DLSS in green, FSR in red, XeSS in
    blue), the fps, frame time, lows, then GPU, CPU, VRAM and RAM, muted. It stays plain until
    something goes wrong. A hitch then shows its frame time in red, and the limiting part gets a
    tint.
  - **Notch** is a compact strip with its own, leaner set of groups.
- **Frame pacing** (laid out like Special K's): how long the session has run and its average fps,
  the 1% and 0.1% lows as bars against that average, the average frame time (and the cap's when a
  limiter holds the game), render latency, the latest frame times (one point per frame, as RTSS
  draws) with their variation, and how much of each real frame the GPU and CPU are busy.
- **Latency** (laid out like Special K's): the GPU and CPU with the fps each could reach on its
  own. Then the latest frames of where a frame's time goes (simulation and render submit with
  Reflex, present to screen, GPU and CPU busy) on a scale in ms and fps, with the GPU and CPU busy
  levels as bold lines and the verdict on the limiting one. Then simulation-to-screen latency, the
  frame interval and a bar of the latency's parts.

The lows are measured as Special K measures them, everywhere they show. Over the last 1000 frames,
the 1% low is the frame rate of the mean of the slowest 1% of those frames, and the 0.1% low is
that of the slowest 0.1% (it shows once 500 frames are in). The average fps is the mean frame time
of the same 1000 frames. The 1% and 0.1% are fixed, as in Special K.

## Hotkeys

Change them under **Hotkeys** in the settings window: click a key, then press the new
combination. Esc cancels and Backspace removes it. The overlay lets its hotkeys go while the
settings window is in front, so they can be recorded. Defaults:

| Keys | Action |
|---|---|
| `Ctrl+Shift+F11` | Hide or show the overlay. With no game in front, it shows or hides the waiting and error panel. |
| `Ctrl+Shift+F8` | Hide or show the stats panel. |
| `Ctrl+Shift+F9` | Hide or show frame pacing. |
| `Ctrl+Shift+F10` | Hide or show latency. |
| `Ctrl+Shift+F12` | Quit. |

## Settings

The settings window edits `%APPDATA%\Kasumi\config.json`. Set the `KASUMI_CONFIG` environment
variable to use another file. The overlay picks up changes while it runs.

The stage on the left is a mock game screen. It shows every widget that is on, with sample data,
where it will sit. Drag a widget to move it, and it snaps to the nearest spot. Click a widget to
open its card. Switched-off widgets stay on the stage, faded. The button left of the window
controls slides the stage out, leaving only the settings column, and back in. The window
remembers which way it was left.

The settings column has two tabs.

- **Widgets**: show in game (the same switch as the show/hide hotkey and the tray menu), then a
  card per widget with its on/off switch. The selected widget's card opens up with its options:
  for the stats panel its style and which sections it shows.
- **Settings**: the theme, whether the background is Transparent or Opaque (shared by every
  widget), the hotkeys, the background service, whether closing the settings window quits Kasumi
  or leaves the overlay in the tray (debug builds always quit, so a rebuild never finds a copy
  still running), and Reset to the built-in values.

## Themes

The theme picker has Kasumi's own theme (Tokyo Night, the default) and 23 more, named after
shadcn.io's presets. A theme sets the colours of the settings window and the widgets, and the
tray, title bar and taskbar icon take its accent.

- Kasumi and Catppuccin (Mocha) use their own published palettes.
- The others take their surfaces and text from the shadcn base the preset sits on (Neutral,
  Zinc, Mauve, Taupe, Olive, Mist or Stone), lifted off black. The accent is the preset's
  primary hue.
- The stat colours (GPU, CPU, VRAM, RAM, good, bad) keep their categories in every theme. Outside
  Kasumi and Catppuccin they are [Open Color](https://yeun.github.io/open-color/) hues
  at the shade that matches the accent's weight.

The themes are in `src/theme.rs` (how they are built) and `src/themes_data.rs` (the shadcn
values). The picker shows them four to a row, so the total stays a multiple of four.
