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
  <img src="assets/app.svg" alt="The Kasumi settings window" width="880">
</p>

## Use it

1. Download the newest `Kasumi.exe` from the [releases page](../../releases/latest) and run it.
2. Press `Alt+K` in a game to show or hide the overlay.
3. Windows asks for administrator rights each time Kasumi starts. It needs them to read frame timing, and to draw over games that run as administrator.

If Kasumi closes by itself, look for `C:\ProgramData\Kasumi\crash.log` and add it to your report. It stays on your PC.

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

## Credits

- [PresentMon](https://github.com/GameTechDev/PresentMon) by Intel, for the present, flip and vsync event tracking.
- [Special K](https://github.com/SpecialKO/SpecialK) by Kaldaien, whose latency and frame pacing widgets Kasumi's are modelled on.
- [Tokyo Night](https://github.com/enkia/tokyo-night-vscode-theme) by enkia, the default theme.
- [Catppuccin](https://github.com/catppuccin/catppuccin), [Flexoki](https://github.com/kepano/flexoki) by Steph Ango, [Gruvbox](https://github.com/morhetz/gruvbox) by morhetz, [Kanagawa](https://github.com/rebelot/kanagawa.nvim) by rebelot, [Nord](https://github.com/nordtheme/nord) and [Rosé Pine](https://github.com/rose-pine), whose colours the themes of those names use. Vercel uses [Geist](https://vercel.com/geist/colors)'s colours and Retro Arcade is based on [Solarized](https://github.com/altercation/solarized) by Ethan Schoonover. Several others started from the themes of [tweakcn](https://github.com/jnsahaj/tweakcn).
- [Lucide](https://lucide.dev) icons, [Inter](https://rsms.me/inter/) by Rasmus Andersson and [Maple Mono](https://github.com/subframe7536/maple-font) by subframe7536.

## License

[MIT](LICENSE)
