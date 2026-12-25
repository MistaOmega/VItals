# VItals

**A benchmark mod for GTA VI: a check-up for your PC, inside the game.** Pick VItals in the pause menu, watch a
flight over Leonida, and get a diagnosis in plain words.

![The results](docs/results.png)

- **A live heartbeat.** Your frame times run across the bottom of the screen like an ECG. A flat line is smooth, a spike is a hitch.
- **A diagnosis in plain words.** "Healthy, but it skips a beat in Bayside in the rain."
- **A suggested frame rate cap.** Run without a cap, and VItals suggests the highest one your PC can keep up.
- **Microstutter, explained.** How often frames were late, by how much, and why when VItals knows.
- **Replay a hitch.** Select a red circle or a microstutter mark, and the camera flies past that moment again.
- **Compare runs.** An earlier run, or another runtime's, is drawn as a pencil line behind yours.
- **All the numbers.** Tab shows the details. `frames.csv` has every frame, and `report.html` works offline.

![During a run](docs/strip.png)

*Pictures come from the simulator in this repository, not from the game.*

## Status

Early. It has only been tested in the game on Vodka. The camera points of the built-in route come
from a community map and still need tuning.

## Install

You need GTA VI 1.0.2.1 running on a PC runtime, and
[ViceHook](https://github.com/0x000NULL/vicehook) 0.28.1 or newer
(0.21 works without the pause menu entry).

1. Put `VItals.asi` in the `mods` folder, next to `ViceHook.dll`.
2. Load your game and press F11. You can also pause, pick **VItals** and return to the game.

The buttons on screen match what you use: keyboard, or the game's own gamepad icons. While VItals
is open, the game gets no input except the pause button (that needs ViceHook 0.31 for a gamepad),
and its HUD is hidden, so that texts and calls don't cover the graphs.

On Windows, results are in `%LOCALAPPDATA%\VItals\results`, shared by every runtime on the PC, so
you can compare them.

### Linux

Not tested yet. VItals is a Windows plugin, so it needs a runtime that uses Wine or Proton, and
ViceHook installed in that prefix (its `install.sh` does that). It doesn't load in native Linux runtimes.

Results stay inside the prefix, in `drive_c/users/<name>/AppData/Local/VItals/results`. With Proton,
`<name>` is `steamuser`. Each prefix has its own, so runtimes in different prefixes don't see each
other's results. To share them, start every runtime with the same folder:

```
VITALS_DIR='Z:\home\you\.local\share\VItals'
```

## How it measures

- The time between accepted Presents of the game's swap chain, from its own hook in DXGI.
- **Frame generation doesn't raise the score.** The game's own frame counter tells real frames from
  generated ones. Scores, hitches and comparisons use real frames; the rate with frame generation is shown beside them.
- Microstutter is measured where you see it: Windows says at which screen refresh a frame appeared.
  Frames it doesn't report count by when they were handed over. The pacing of generated frames
  between two real ones isn't measured.
- With G-Sync or FreeSync, only the frames that Windows gives an exact time for count on screen.
- "1% low" is the average frame rate of the slowest 1% of frames.
- A hitch takes at least 25 ms, 1.45 times the median of the frames around it, and 10 ms more than it.
  Microstutter is a frame about 3 ms or more late. It never changes the FPS figures.
- A cause is named only when something measured it. Runtimes can supply that with
  [vitals-host](crates/vitals-host/README.md).
- Two runs are compared only on the same route, resolution and PC.

Drawing the live graph takes a little time. For the most exact numbers, turn it off in the menu.

## Routes

`routes/leonida.json` is the built-in one. Put your own in the `routes` folder next to
`results`, and name it in `settings.json`. A key's height can count from the ground; VItals measures
those heights on the first run and keeps them.

## Build

```
cargo build --release
```

Rename `target\release\VItals.dll` to `VItals.asi`, or run `package.ps1` for the release zip.
To try it without the game:

```
set VITALS_DIR=%TEMP%\vitals
target\release\vitals-sim larp 9 %TEMP%
```

## Credits

[ViceHook](https://github.com/0x000NULL/vicehook) (MIT) makes this possible.
Native names were checked against ViceHook's SDK and
[Kerosene](https://github.com/ACDevkit/Kerosene) (MIT).
Route positions build on "GTA VI Landmarks Data" by gtadb.org and contributors (CC BY 4.0).

Unofficial, for single-player. Not affiliated with Rockstar Games or Take-Two Interactive.
MIT licensed.
