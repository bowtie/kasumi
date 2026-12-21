# Changelog

## Unreleased

### Added
- **PC latency.** For games with NVIDIA Reflex the latency widget shows the time from your input to the frame on screen, as NVIDIA and PresentMon define it. It replaces *Input age*, which newer games no longer report.
- **Why the GPU is slowing down.** When power, heat or voltage holds the graphics card's clocks back, the verdict says so (*GPU bound · power limit*), and the panel tints the watts or the temperature. NVIDIA cards.
- **Busiest CPU core.** The panel's CPU row shows it under the game's share: a game held up by one thread shows there while the whole CPU looks idle.
- **Stutter as a share of time.** Frame pacing shows how much of the last minute went into frames over 2.5 times the average, as CapFrameX's overlay does.
- **G-Sync / VRR status.** The presentation mode names what makes the display refresh at the game's pace: *MPO flip (G-Sync)* for NVIDIA's own hardware, *(VRR)* for FreeSync and G-Sync Compatible monitors. NVIDIA cards, driver 525 or newer.
- **Log frames to a file.** An item in the tray menu writes one CSV line per frame to `%ProgramData%\Kasumi\frames`, for checking the figures against PresentMon or another tool. It switches itself off at 100 MB and when Kasumi restarts.
- **GPU latency in the latency widget.** Shows how long the GPU takes from the game's Present call until that frame's GPU work is done (PresentMon's *Render Present Latency*), separately from the time to reach the screen. The widget now calls that time *To screen* instead of *Scanout*; its frame-interval cell was removed because Frame pacing already shows it.

### Changed
- **Readouts update at a readable pace.** The numbers on the panel and widgets now refresh ten times a second by default, like PresentMon's overlay (*Readouts* on the General page: 0.1 s, 0.5 s, 1 s or 2 s) instead of thirty times a second; the graphs keep their own faster clock.
- **Lows cover the last minute.** They were worked out over the last 1000 frames, which is 17 seconds at 60 fps but only 3 at 360. A low shows once it is the average of at least two frames, so the 0.1% low takes about 25 seconds to appear at 60 fps.
- **Lows and hitches follow the screen with frame generation.** They now use the times frames reach the display instead of the Present calls, which come in uneven pairs. Frame pacing's graph and variation do too.
- **Lost data is shown.** When Windows drops tracing events, the panel and widgets say so, leave out the figures that would be wrong and keep those frames out of the lows.
- **Graphs draw evenly at any refresh rate.** 90 Hz, 144 Hz and 240 Hz displays now redraw the graphs at a steady rate (90, 72 and 120 times a second) rather than dropping to uneven steps.

### Faster
- **Less CPU while a game runs.** Readouts and the latency widget's numbers redraw only when their clock ticks, and the collector no longer gathers per-frame averages nothing displays.

### Fixed
- **The overlay no longer blinks when focusing or unfocusing the game.** It returns above the game on the next display refresh, shows its first frame complete, and stops re-inserting itself into the z-order when nothing changed.
- **Clicking the game no longer makes the widgets vanish for a moment.** They now stay above the game while it takes focus, and step behind another window only where that window covers them.
- **A capped game no longer reads as CPU bound.** For games without NVIDIA Reflex, CPU busy leaves out the time the game only waits, for example for its own frame limiter, and the latency widget names the cap (*60 fps cap*).
- **To screen and Anim error keep going when the game loses focus.**
- **Only real frames count.** Test and failed present calls are left out, and a second window of the same game (a launcher, a video) no longer mixes its frames with the game's.
- **Overlay-plane (MPO) presentation is recognised.** It was always shown as an ordinary independent flip.
- **Time to screen is the moment the display shows the frame.** For games that tear (no vsync) it was the moment the frame was handed over, which can be milliseconds early. Where the NVIDIA driver holds frames back to space them out, that wait is counted too.
- **GPU busy is charged to the frame that caused it**, so the latency graph's GPU line follows single frames.
- **The stats panel no longer stays behind the game** while the other widgets show, which happened when another window had covered the game.
- **The settings window opens about a second sooner** the first time after Kasumi starts.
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
