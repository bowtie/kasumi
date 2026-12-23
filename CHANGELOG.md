# Changelog

## Unreleased

### Added
- **PC latency.** For games with NVIDIA Reflex the latency widget shows the time from your input to the frame on screen, as NVIDIA and PresentMon define it. It replaces *Input age*, which newer games no longer report.
- **Why the GPU is slowing down.** When power, heat or voltage holds the graphics card's clocks back, the verdict says so (*GPU bound · power limit*), and the panel tints the watts or the temperature. NVIDIA cards.
- **Busiest CPU core.** The panel's CPU row shows it under the game's share: a game held up by one thread shows there while the whole CPU looks idle.
- **Stutter as a share of time.** Frame pacing shows how much of the last minute went into frames over 2.5 times the average, as CapFrameX's overlay does.
- **G-Sync / VRR status.** The presentation mode names what makes the display refresh at the game's pace: *MPO flip (G-Sync)* for NVIDIA's own hardware, *(VRR)* for FreeSync and G-Sync Compatible monitors. NVIDIA cards, driver 525 or newer.
- **GPU latency in the latency widget.** Shows how long the GPU takes from the game's Present call until that frame's GPU work is done (PresentMon's *Render Present Latency*), separately from the time to reach the screen. The widget now calls that time *To screen* instead of *Scanout*; its frame-interval cell was removed because Frame pacing already shows it.
- **Spike in the stats panel.** The slowest frame of the last 2 seconds, beside the latency, in red when it took over twice the usual time. It replaces the red dots on the graph and has its own switch (*Spike* among the Card's sections).
- **A new Bar.** Its names sit on solid colour, figures that belong together stand closer, and an outline marks what limits the frame rate. It replaces the old look.
- **One FPS figure.** Without frame generation it reads *FPS 100*; while it runs, *DLSS 199 / 98*: the frames on screen, then the ones the game renders itself. A box on its row in the settings picks both, only the screen's or only the real ones, for the Card and the Bar. It replaces the separate *Frame gen* figure.
- **The Notch is now the Bar at an edge.** Drag the Bar against the top or bottom edge in the preview and it snaps on, in the middle or in a corner; pull it away and it floats again. Its figures and their order stay the same. If you used the Notch before, the Bar takes over its figures.
- **Your game in the preview.** The preview shows a faded picture of the game Kasumi follows, or your wallpaper when there is none, so you can see how the widgets read over it. Pictures are only taken while the settings window is in front. The followed game has a card at the top of the widgets.
- **A preview beside the window.** The preview is a piece of its own that comes out of the settings, fades into them again, and moves along with them, on the right or, without room there, on the left, also while you drag them. Drag its outer corner to make it bigger or smaller; it keeps its shape and remembers its size. Resetting the settings brings its first size back. The settings look the same with and without it, with the overlay's switch at the top.
- **A livelier preview.** Dragging a widget shows the spots it can snap to, and it glides into place. A widget dropped on another swaps places with it, or the other moves to the nearest free spot.
- **A Card you can arrange.** Drag its GPU, CPU, VRAM and RAM rows into the order you want. The display mode at its top right has its own switch; without that and the graphics API the Card gets shorter.

### Changed
- **Reordering you can see.** Drag a figure in the Bar's list and its row moves up and down with the pointer while the others make way. The figures in the Bar slide to their new places as you do.
- **A tray menu of its own.** A right click on the tray icon opens a small menu in the settings window's look, with the overlay and each widget to switch on or off in its own colour, and the overlay no longer stands still while it is open.
- **Settings open at once.** The window is made ready in the background after Kasumi starts, so the first click on the tray icon no longer waits for it.
- **Changes you can follow.** Switching between Card and Bar turns the panel from one into the other, in the preview and over the game. Widgets you move glide to their new place over the game too, and in the preview they jump onto a spot as soon as you drag them near one, with the overlay following along. The ticks and small boxes in the settings move when clicked.
- **Pickers without pop-ups.** The themes open in the window itself, two to a row with a way back, and the game picker folds out under the game's card.
- **A tidier settings window.** The stats panel is a Card or a Bar, picked at the top of its options. Each lists its figures with its own ticks, and the graphics API, frame time and bottleneck have switches in both. *Game / System* and *Live / Hitch* are one small box on the figure's row, and starting and closing have a card of their own.
- **Panels that are easier to read over a game.** Text in the Card and the widgets loses the dark outline that filled its small letters, and is brighter; names and units are a size larger.
- **A Bar that is easier to read.** Its letters lose their dark outline, the numbers are brighter and the units larger, and the frame time has two decimals below 10 ms. A figure glides to its new width as soon as its number gains or loses a digit.
- **Graphs show spikes whole.** Their scale grows to fit the tallest frame and settles back once it has left, instead of cutting it off at the top. Frame pacing always has five times to read it by and latency six.
- **One bar for the latency's parts**, without gaps between them.
- **All graphs move at the same speed.** Frame pacing and latency moved by frames, so they raced at high frame rates; now they scroll with the clock like the stats panel's.
- **Colours mean one thing.** Limits and dropped frames are yellow, so orange is the CPU's; the latency graph's *To screen* line is purple, apart from the CPU's; a fully used GPU is no longer red. What limits the frame rate looks and reads the same in the panel and the latency widget.
- **Clearer names.** The latency widget's *Total frame* is now *Total latency*, and in the settings *Verdict* is *Bottleneck*. Frame pacing's figures cover the last 2 seconds, as its graph does, rather than 120 frames, and its title row no longer repeats the time to screen.
- **A calmer look.** Values stand out, labels and units step back but stay readable (lighter and a size larger than before), and colour is kept for the graphs and for what needs a look. Slim bars and space replace the heavy bars and divider lines, the graphs fill their boxes, frame pacing's figures each have a fixed place, and the settings window follows the same style.
- **Readouts update ten times a second.** The numbers on the panel and widgets refreshed thirty times a second, which flickered. They average the last second and now move in small, even steps; the graphs keep their own faster clock.
- **Lows cover the last minute.** They were worked out over the last 1000 frames, which is 17 seconds at 60 fps but only 3 at 360. A low shows once it is the average of at least two frames, so the 0.1% low takes about 25 seconds to appear at 60 fps.
- **Lows and hitches follow the screen with frame generation.** They now use the times frames reach the display instead of the Present calls, which come in uneven pairs. Frame pacing's graph and variation do too.
- **Lost data is shown.** When Windows drops tracing events, the panel and widgets say so, leave out the figures that would be wrong and keep those frames out of the lows.
- **Graphs draw evenly at any refresh rate.** 90 Hz, 144 Hz and 240 Hz displays now redraw the graphs at a steady rate (90, 72 and 120 times a second) rather than dropping to uneven steps.
- **The bottleneck holds still.** In a game near the line between two answers it could change several times a second. *CPU bound* now stays until the GPU takes as long as the CPU, and the other way round, and another answer shows once it was the limit for most of the last 5 seconds. What holds the graphics card back (*power limit* and the like) is held the same way, and the Card's highlight fades instead of blinking.
- **A small update icon.** When a newer version is out, Windows shows a notification from the tray, once per version and never over a game; clicking it opens the update. In the settings, a message drops out from under the title bar for a few seconds, and a download icon beside Kasumi's version leads to the update in the settings. The preview's button moves along as the preview opens, closes or changes sides.
- **Everything fades in and out.** A figure you tick, a widget you switch on or off and the whole overlay fade over the game and in the preview, while what is left closes up. The Card's list follows the Card from top to bottom, and the stats panel's options always stay open.
- **The overlay's switch** at the top shows its colour more clearly, and moves as one when you flip it: the colour, the word, the icon and the knob. The widgets' switches move the same way.
- **A tidier title bar.** The name and version line up. When there is an update, a yellow badge right beside the version pulses now and then, and reacts when you point at it. It has no tooltip.
- **Clicking a widget in the preview** points at its card in the settings: the card's icon lights up and hops. The guidelines only show while you drag.

### Faster
- **Less CPU while a game runs.** Readouts and the latency widget's numbers redraw only when their clock ticks, and the collector no longer gathers per-frame averages nothing displays.

### Fixed
- **The settings window opens where you left it.** It went back to the middle of the screen each time Kasumi started.
- **No more false spikes with frame generation.** A real frame that comes a little late holds up one of the short times between generated frames, which then looked like a spike. What counts now is the delay against the time of a real frame.
- **Loading screens and shader compiling no longer wipe the overlay.** When a game stops drawing, the last figures and graphs stay, the frame rate reads 0 and the panel says how long it has been, instead of "no frames yet". Below 8 fps the figures cover up to 3 seconds, so they hold still, and a game crawling through a load is no longer called "vsync".
- **Tabbing out and menus no longer start the lows over.** With frame generation, the average, the lows and the time they cover now wait while the game is in the background, or switches frame generation off, and go on afterwards. If it stays off, they change to figures of their own once there are 10 seconds of them. A switch is also noticed within a fraction of a second, so the slower frames of a menu no longer pull the lows down.
- **Hitches of over a second count.** They could miss the graphs and the lows.
- **Frame pacing fits slow games.** Its scale grows when frames take longer than the graph is tall.
- **The latency graph can be read.** It shows three lines (GPU busy, CPU busy, to screen) instead of seven, on a scale of round times that one spike no longer squashes flat.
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
