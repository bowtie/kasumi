# Changelog

## 0.4.1

### New
- **VRR on AMD and Intel.** *VRR* now shows beside the presentation mode on FreeSync and Intel displays too. Their drivers only say that it's switched on, so Kasumi shows it while the game's frames go straight to the screen. Not tested on a real AMD or Intel card yet.

## 0.4

### New
- **More from AMD and Intel graphics cards.** Kasumi now asks AMD's and Intel's own drivers for the card's power, its temperature, and whether power or heat is holding it back. Not tested on a real AMD or Intel card yet, so tell us if something looks wrong: run *Kasumi.exe --gputest* and send us *C:\ProgramData\Kasumi\gputest.log*. If it causes trouble, an empty file named *amd-intel.off* in that folder turns it off the next time Kasumi starts.
- **Frame generation without Reflex.** Kasumi now reads the tags that mark generated frames, so real FPS can show for XeSS, FSR and AMD Fluid Motion Frames where the game or driver sends them. Not tested on a real AMD or Intel card yet.
- **A crash log.** If Kasumi closes because of an error of its own, it notes what went wrong in *C:\ProgramData\Kasumi\crash.log*. The file stays on your PC, and you can add it to a bug report.

### Better
- **The window comes back after an update**, even when Kasumi is set to start in the tray.
- **Opens a window, quits on close.** Starting Kasumi now shows its window, and closing the window quits it, until you pick *Tray*. Choices you've saved stay; *Reset* gives the new ones.
- **Fewer warnings.** The *Power limit* and *Voltage limit* labels are gone, since a busy card sits there normally. The watts still turn yellow at the power limit.
- **A calmer bottom line on the Card.** *Spike* is now a red chip beside the frame time, shown only when a frame hitches.
- **VSync only means VSync.** Below your monitor's refresh rate, a held frame rate now shows as *FPS limit*.
- **A tidier figure list.** Its rows glide between Card and Bar, and the small *Both*, *Live* and *Game* buttons take their row's colour and show that a click changes them.
- **A second look for the Bar.** With *Tags*, only the names are coloured and thin lines part the groups. Right-click the Bar in the settings preview to pick it, or to go back to *Chips*.
- **Input latency without Reflex.** The Latency widget estimates how long a mouse or key press takes to reach the screen in games without NVIDIA Reflex. It doesn't count controllers, and shows a dash ten seconds after the last press.
- **A clearer tray menu.** *Overlay* stands out and turns red while off, ticks and icons are larger, and *Settings* and *Quit* light up in their own colours.
- **Numbers that don't jolt the Bar.** A number that gains a digit gets its room first, so it never runs over its neighbour, and the room glides back when it's no longer needed. When frame generation starts or stops, the real FPS slides out of the FPS or back into it.
- **A steady limit highlight.** The lit CPU or GPU no longer shimmers, and neither does the Card's *Spike* chip.
- **A steadier frame graph.** One long frame no longer presses the rest of the line to the bottom.

### Fixed
- Older games in a borderless window are found now.
- The overlay comes back after a graphics driver restart or update instead of Kasumi closing.
- NVIDIA's library is only loaded from where the driver installs it, never from Kasumi's own folder.
- GPU figures come back after a graphics driver restart or update, instead of staying empty until Kasumi restarts.
- With several graphics cards, the figures and the name are those of the card the game runs on.
- *Check now* says so when GitHub can't give an answer, instead of *You're up to date*.
- The overlay has the right size on every monitor when they are scaled differently.
- One setting Kasumi can't read no longer resets all the others, and the file as it was is kept as *config.json.unreadable*.

## 0.3.1

### New
- **AMD and Intel graphics cards.** GPU usage and VRAM now show on these too, and the temperature if the driver reports it. Power, GPU limits and G-Sync status still need an NVIDIA card. Not tested on a real AMD or Intel card yet, so tell us if something looks wrong.

### Fixed
- Kasumi no longer takes its own window for a game when its file has another name, like *Kasumi (1).exe*.
- No more black box around the preview after updating from 0.2.

## 0.3

### New
- **A fresh look.** The overlay, the settings and the tray menu are cleaner, easier to read over a game, and move smoothly.
- **Arrange your stats.** Drag them into the order you like.
- **24 themes, 23 of them redrawn.** Each one now has its own colours everywhere, not just on the buttons. Gruvbox, Nord, Kanagawa, Rosé Pine and Flexoki are new.
- **PC latency.** See how long it takes from your click to the frame on screen, in games with NVIDIA Reflex.
- **Spike.** Shows the slowest frame of the last 2 seconds, so you can tell when a stutter was real.
- **Why your GPU is held back.** Kasumi tells you when it's power, heat or voltage (NVIDIA).
- **Your busiest CPU core.** One maxed-out core can hold a game back while the whole CPU looks idle.
- **G-Sync and VRR.** See whether they are working (NVIDIA cards).

### Better
- **A better preview.** It now shows your game or wallpaper behind the overlay. Widgets snap into place and make room for each other.
- **Clearer frame generation.** Both numbers sit side by side: *DLSS 199 / 98* means 199 fps on screen, 98 of them real.
- **Starts quietly in the tray**, so it doesn't pull you out of your game. Only the very first start opens the settings. Click the tray icon to open them, or choose *Window* under *On launch*.
- **Settings open right away**, and where you left them.
- **Calmer numbers.** Stats and the bottleneck no longer flicker between values.
- **1% and 0.1% lows cover the last minute**, and no longer start over when you tab out or open a menu.
- **Lighter on your CPU** while you play.
- **The Notch is now part of the Bar.** Drag the Bar to the top or bottom edge to turn it into one.

### Fixed
- The overlay no longer flickers or disappears behind the game when you click or tab.
- Some frames were counted twice, which made the lows and averages wrong.
- Frame generation no longer causes false spikes.
- A game with an fps cap is no longer called CPU bound.
- Loading screens no longer clear the overlay.

## 0.2

### Faster
- **Settings opens instantly from the tray.** With *Keep in tray* on, closing the settings window only hides it, so opening it again no longer starts the window over, which took a couple of seconds. It comes back where you left it.
- **Starting Kasumi is quicker.** There is no background service to start and wait for any more.
- **Less CPU while a game runs.** The overlay no longer looks up the game's name and window over and over, and draws at most about 80 times a second however fast the display refreshes.

### Added
- **Updates inside Kasumi.** *Check now* on the General page finds a newer release. *Update* downloads it and checks its SHA-256; the program is only replaced when you click *Restart*. Checking for updates is off by default.
- **Frame time: Live or Hitch.** Live (the default) shows only the current frame time; Hitch turns it red for a few seconds after a hitch.
- **The game picker lists every running game**, running ones first.

### Changed
- **Kasumi always runs as administrator** and asks at start. That lets it draw over games that run as administrator, which hid it before.
- **Hotkeys no longer take the key from the game.** They also work with the settings window open. New installs get Latency on Alt+2 and Pacing on Alt+3; existing settings keep their hotkeys.
- **Bar FPS** shows the on-screen rate when the frame generation chip is hidden.
- **Settings look and layout reworked.**

### Removed
- **The background service.** Kasumi removes it the first time it starts.
