<h3 align="center">
  <img src="assets/kasumi.png" width="100" alt="Kasumi logo"><br>
  Kasumi
</h3>

<p align="center">
  A frame stats overlay for Windows.<br>
  It reads frame timing from Windows event tracing and injects nothing into your games.
</p>

<p align="center">
  <img src="assets/preview.png" alt="Kasumi's settings window, full and mini" width="880">
</p>

<p align="center">
  Just want the RivaTuner overlay? <a href="#rtss-overlay">Skip to it</a>.
</p>

<p align="center">
  <img src="https://raw.githubusercontent.com/catppuccin/catppuccin/main/assets/footers/gray0_ctp_on_line.svg?sanitize=true" alt="">
</p>

## What it does

Kasumi draws small widgets over your game and hides them when you leave it.

- **Stats panel** with fps, frame time, 1% and 0.1% lows, frame generation, GPU, CPU, VRAM and
  RAM. It comes as a Card, a slim Bar or a compact Notch.
- **Frame pacing** and **Latency** widgets, laid out like Special K's.
- Drag any widget to one of nine spots on the screen. The settings window shows where it will sit.
- 24 themes, including Tokyo Night and Catppuccin.

## Use it

Build it with `cargo build --release` and run `target/release/kasumi.exe`. Windows asks for
administrator rights once per start. Install the background service from the Settings tab and it
stops asking.

| Keys | Action |
|---|---|
| `Alt+K` | Show or hide the overlay |
| `Alt+1` | Show or hide the stats panel |
| `Alt+2` | Show or hide frame pacing |
| `Alt+3` | Show or hide latency |

Change them in Settings. Quit from the tray icon.

More in [docs/details.md](docs/details.md): the command line, the service, how the lows are
measured and the settings file.

<p align="center">
  <img src="https://raw.githubusercontent.com/catppuccin/catppuccin/main/assets/footers/gray0_ctp_on_line.svg?sanitize=true" alt="">
</p>

## RTSS overlay

Not everyone wants another program. [`rtss/kasumi.ovl`](rtss/kasumi.ovl) is the same look as a
layout for RivaTuner Statistics Server. It marks the GPU or CPU label when that part limits the
frame rate.

<p align="center">
  <img src="rtss/preview.png" alt="The Kasumi RTSS overlay" width="398">
</p>

1. Copy `rtss/kasumi.ovl` to `C:\Program Files (x86)\RivaTuner Statistics Server\Plugins\Client\Overlays`.
2. Open RivaTuner Statistics Server and click Setup. On the Plugins tab, enable OverlayEditor.dll,
   then double-click it.
3. In the Overlay Editor, open the Layouts menu, choose Load and pick `kasumi.ovl`.

### Credits

- Frame generation detection and real fps use the formula from
  [TrueFrame](https://github.com/apbrandom/trueframe-overlay) by apbrandom (MIT).
- The limit chips follow the latency widget in [Special K](https://github.com/SpecialKO/SpecialK).
  CPU and GPU busy time per frame become a CPU and a GPU frame rate, and a side counts as the
  limit when it is more than 15% slower. Neither chip shows when real fps is more than 15% below
  both, which means a frame cap or V-Sync is the limit.
- Driver frame generation detection uses the formula from the PresentMon sample overlays that
  ship with RivaTuner Statistics Server.

These readings are estimates and may be inaccurate in some games.

<p align="center">
  <img src="https://raw.githubusercontent.com/catppuccin/catppuccin/main/assets/footers/gray0_ctp_on_line.svg?sanitize=true" alt="">
</p>
