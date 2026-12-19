<p align="center">
  <img src="assets/kasumi.png" width="120" alt="Kasumi logo">
</p>

<h1 align="center">Kasumi</h1>

<p align="center">
  A frame stats overlay for Windows.
</p>

<p align="center">
  It reads frame timing from Windows event tracing and injects nothing into your games.
</p>

<p align="center">
  Just want the RivaTuner overlay? <a href="#rtss-overlay">Skip to it</a>.
</p>

<p align="center">
  <img src="assets/preview.png" alt="Kasumi's settings window, full and mini" width="880">
</p>

<p align="center">
  <img src="assets/footer.svg" alt="" width="100%">
</p>

## Use it

Download the newest `kasumi.exe` from the [releases page](../../releases/latest) and run it. Press
`Alt+K` in a game to show or hide the overlay. Windows asks for administrator rights once per start. Install the
background service from the Settings tab and it stops asking.

The stats panel, frame pacing and latency widgets, the hotkeys, the themes, the command line and
how the lows are measured are in [docs/details.md](docs/details.md).

<p align="center">
  <img src="assets/footer.svg" alt="" width="100%">
</p>

## RTSS overlay

Not everyone wants another program. [`rtss/kasumi.ovl`](rtss/kasumi.ovl) is the same look as a
layout for RivaTuner Statistics Server.

<p align="center">
  <img src="rtss/preview.png" alt="The Kasumi RTSS overlay" width="398">
</p>

1. Copy `rtss/kasumi.ovl` to `C:\Program Files (x86)\RivaTuner Statistics Server\Plugins\Client\Overlays`.
2. In RivaTuner, click Setup, enable OverlayEditor.dll on the Plugins tab and double-click it.
3. In the Overlay Editor, open Layouts, choose Load and pick `kasumi.ovl`.
