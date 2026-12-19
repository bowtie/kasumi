<p align="center">
  <img src="preview.png" alt="Kasumi overlay preview" width="398">
</p>

<h1 align="center">Kasumi</h1>

<p align="center">
  A Tokyo Night-themed overlay for RivaTuner Statistics Server.<br>
  Built-in limit detection marks the GPU or CPU label when that part is the bottleneck.
</p>

## Install

1. Download [`kasumi.ovl`](kasumi.ovl).
2. Copy it to:
   ```
   C:\Program Files (x86)\RivaTuner Statistics Server\Plugins\Client\Overlays
   ```
3. Open RivaTuner Statistics Server and click Setup. On the Plugins tab, enable OverlayEditor.dll, then double-click it.
4. In the Overlay Editor, open the Layouts menu, choose Load, and pick `kasumi.ovl`.

## Credits

- Frame generation detection and real fps use the formula from [TrueFrame](https://github.com/apbrandom/trueframe-overlay) by apbrandom (MIT).
- The limit chips follow the method of the latency widget in [Special K](https://github.com/SpecialKO/SpecialK): CPU and GPU busy time per frame become a CPU and a GPU frame rate, and a side counts as the limit when it is more than 15% slower. Neither chip shows when real fps is more than 15% below both of those frame rates, which means a frame cap or V-Sync is the limit.
- Driver frame generation detection uses the formula from the PresentMon sample overlays that ship with RivaTuner Statistics Server.

These readings are estimates and may be inaccurate in some games.
