# Changelog

## Unreleased

### Added
- **GPU latency in the latency widget.** Shows how long the GPU takes from the game's Present call until that frame's GPU work is done (PresentMon's *Render Present Latency*), separately from the time to reach the screen. The widget now calls that time *To screen* instead of *Scanout*; its frame-interval cell was removed because Frame pacing already shows it.

### Changed
- **Readouts update at a readable pace.** The numbers on the panel and widgets now refresh ten times a second by default, like PresentMon's overlay (*Readouts* on the General page: 0.1 s, 0.5 s, 1 s or 2 s) instead of thirty times a second; the graphs keep their own faster clock.
- **Graphs draw evenly at any refresh rate.** 90 Hz, 144 Hz and 240 Hz displays now redraw the graphs at a steady rate (90, 72 and 120 times a second) rather than dropping to uneven steps.

### Faster
- **Less CPU while a game runs.** Readouts and the latency widget's numbers redraw only when their clock ticks, and the collector no longer gathers per-frame averages nothing displays.

### Fixed
- **The overlay no longer blinks when focusing or unfocusing the game.** It returns above the game on the next display refresh, shows its first frame complete, and stops re-inserting itself into the z-order when nothing changed.
- **Frames are no longer counted twice.** Some frames reached the overlay's statistics a second time, which skewed the lows, the averages and the pacing and latency graphs, most at low frame rates.
- **The overlay stays with its game.** It no longer shows on the desktop before a game is found or just after one closes, and other windows over the game cover it even when Kasumi started before the game.

## 0.2

### Faster
- **Settings opens instantly from the tray.** With *Keep in tray* on, closing the settings window only hides it, so opening it again no longer starts the window over, which took a couple of seconds. It comes back where you left it.
- **Starting Kasumi is quicker.** There is no background service to start and wait for any more.
- **Less CPU while a game runs.** The overlay no longer looks up the game's name and window over and over, and draws at most about 80 times a second however fast the display refreshes.
- **Even lower CPU use while a game is shown.** The stats panel redraws only when its numbers change, the graphs are paced to the monitor, and reading frame events costs less.

### Added
- **Starts in the tray.** *On launch* on the General page chooses *Tray* (the default) or *Window*, so starting Kasumi no longer opens the settings window and takes focus from the game, and starting it again while it runs no longer brings the settings window to the front.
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
