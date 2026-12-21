# Changelog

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
