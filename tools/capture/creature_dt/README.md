# Creatures' hits, guns and armor

How much Health a hit takes from the player at a given DT and DR, and how often creatures strike,
in the original and in NVForever (#10889, #10893). What came out is in
[combat-rules.md](../../../docs/spec-notes/combat-rules.md) §10.2; the printed output behind it is
in [counts/](counts/).

| File | What it is |
|---|---|
| `make_scripts.py` | writes the in-game scripts of a job; its header explains every log line |
| `run_original.py` | plays them in a copy of the original |
| `analyze.py` | reads a log and prints the hits beside the rule, and the pace |
| `jip-all-off.ini` | JIP LN's game patches, all switched off |
| `counts/` | `analyze.py`'s output for each run |

The scripts use script functions only. They read and patch no game program, nor its memory. The
raw logs hold paths of the PC they were made on and are not here.

## The runs

December 29, 2026, 8:41 to 9:33 PM US Eastern, one Windows 11 PC. Place: the Searchlight
Airport runway, WastelandNV 37000, -117160, one creature at a time. The player is level 1, stands still with
nothing worn (except in the `worn` cases) and has 50,000 Health and full poison resistance.

| Output in `counts/` | Program | JIP's patches | Job | Length | Remarks |
|---|---|---|---|---|---|
| `original-full` | original | off | `full`, first version | 7.6 min | worn cases skipped, the spore carrier never struck |
| `original-full-jip-defaults` | original | defaults | `full`, first version | 5.8 min | worn cases skipped |
| `original-extra` | original | off | `extra` | 4.4 min | worn cases void, see "Runs that failed" |
| `original-guns` | original | off | `guns` | 1.0 min | |
| `original-worn` | original | off | `worn` | 1.3 min | |
| `original-wear` | original | off | `wear` | 1.4 min | |
| `nvforever-0.10.2-full`, `-guns`, `-worn` | NVForever 0.10.2 | not applicable | `full`, `guns`, `worn` | 6.2, 0.9, 1.4 min | |
| `nvforever-5fff421f6-full`, `-guns`, `-worn` | our build of main at 5fff421f6 | not applicable | `full`, `guns`, `worn` | 7.0, 0.9, 1.2 min | |

- **First version**: the scripts of the first two runs were an earlier state of
  `make_scripts.py`. It didn't log the game's clock, waited longer between cases, gave the Hard
  and DR 30 cases two DT steps of four hits, looked for the helmet in the wrong slot and placed the
  spore carrier too far away. The measuring lines were the same. The other jobs' scripts are byte for
  byte what `make_scripts.py` writes today.
- **Original**: Fallout: New Vegas 1.4.0.525 (Steam), English, no mods, xNVSE 6.4.8, JIP LN NVSE
  57.30, about 99 frames a second. The window was set to 800x600 in
  `FalloutPrefs.ini`; on this PC another program most likely stretched it over the 5120x2160 monitor (seen in
  a later run with the same settings, not checked in these). A small plugin of our own was loaded too,
  which logs the frame rate. The scripts don't use it, and it isn't here.
- **NVForever** ran the same scripts on the same game data with a new settings folder, at about
  165 frames a second, window 1280x720. The `JIP` line of its logs shows stored values only.
- **The PC**: nobody used it during the original's `full`, `guns`, `worn` and `wear` runs, nor during
  `nvforever-5fff421f6-worn`. During
  `original-full-jip-defaults`, `original-extra` and the `full` and `guns` runs of 5fff421f6 there was some keyboard or
  mouse input to the PC, and a video played on another monitor during NVForever's. Whether any
  input reached a game isn't known. No hit is out of line.
- **Crashes while closing**: Windows' log shows that the original crashed in `nvse_1_4.dll` as it closed,
  after each of its six runs above. Every log had its `DONE` line before that, so no measurement was cut short.
- **Small losses**: in NVForever's `guns` and `worn` runs the player also lost tiny amounts of Health,
  frame by frame, in the first seconds of the first case: 33.94 in all in `nvforever-5fff421f6-guns`, about 1 in
  the runs of 0.10.2. They blur that case (16.10 to 16.14 in place of 16.06). The cause was not looked into.

| File | SHA-256 |
|---|---|
| FalloutNV.exe 1.4.0.525 | `3a87f92f011e5dc9179ddf733cf08be2b39ea6e5b7a8a9e3a9a72dafcc1b104d` |
| nvse_1_4.dll 6.4.8 | `8070015bd8bda83db203d606bb06f7c86cf04f35edc21cdf18e49ca6628dc66e` |
| jip_nvse.dll 57.30 | `9d2779647ed0ce63043390f47fc978e3234af8e558dc6cb6bcb231478a2d74d4` |
| nvforever.exe 0.10.2 | `459f243d5af326a4337c7968d775ed5d894b0ee23a928c45e1630648b88cdf90` |
| nvforever.exe, our build of 5fff421f6 | `0082b71973e4a54ffc7e99b07db0ceac43c86d8c490cadfabd8f9d4ced0b02bd` |

## Repeating it in the original

1. Make a copy of the game with xNVSE and JIP LN as [casino_luck](../casino_luck/README.md)
   describes (its steps 1 to 4).
2. With Steam running, from the root of this repository:

   ```
   python tools/capture/creature_dt/run_original.py C:\CreatureDT extra guns worn
   python tools/capture/creature_dt/analyze.py C:\CreatureDT\creaturedt-extra.log C:\CreatureDT\creaturedt-guns.log C:\CreatureDT\creaturedt-worn.log
   ```

   About 7 minutes. `full` plays all six creatures at six DT values, about 8 minutes more. Leave the PC alone
   meanwhile.
3. With JIP LN's defaults: `run_original.py C:\CreatureDT short --jip-defaults`, about 45 seconds.

The copy's settings must name your graphics card. The script takes the name from your own
`Documents\My Games\FalloutNV\FalloutPrefs.ini`, which it only reads; without one there, start the game
once from Steam or add `--device "<name>"`. It stops if the game opens its launcher all the same, and closes that launcher.

The scripts start a new game, travel to the runway and close the game by themselves. The
window is set to 800x600, as in the first runs; the frame rate can differ on another PC.

If the game crashes in the middle of a job, the script starts that job again, three starts at most, and
keeps the cut-off log.

**`run_original.py` has not finished a run yet.** The runs above were started by another script of
ours. Its two tries with the game failed (below); starting a job again was only tried on a stand-in
(`tests/test_creature_dt.py`).

**What counts as agreement**: at 30 DR and 20 DT the radscorpion takes 22 (64 on a critical) with
JIP's patches off, and 28 (70) with its defaults. The amounts don't vary, so one hit of each is
enough. The pace does vary: compare averages over many gaps, by the game's clock.

## Repeating it in NVForever

```
python tools/capture/creature_dt/make_scripts.py OUT full moveto
nvforever.exe --play --cell 9,-29 --data "<Data>" --mod-layer "OUT\Data" --window windowed --size 1280x720 --fps
```

with `NVFOREVER_HOME=<new empty folder>`, `NVF_REPORTS=0`, `NVF_PLAY_TEST_MUTE=1`,
`NVF_PLAY_TEST_UNATTENDED=1` and `NVF_FPS_LOG=5`. The log is
`<home>\mods\GameRoot\creaturedt.log`.

## Runs that failed

None of these is used.

- First try: xNVSE refused a script, because a variable had the name of a command. Nothing measured.
- A trial: the runway marker exists only once its cell is loaded, so the player never left the start
  house. Nothing measured.
- One run was stopped after 106 seconds: a helper that kept the game behind other windows slowed it
  to 14.5 frames a second.
- One run failed at its second case: a check asked for full Health, and `SetAV` doesn't heal.
- The worn cases of the two `full` runs of the original: the check looked for the helmet in the wrong slot.
- The worn cases of `original-extra`: no DT applied, 60 a hit. The script had set DamageThreshold to 0
  with `SetAV` before the armor went on. The last case of `original-worn` repeats this on purpose,
  with the same result.
- `run_original.py`, first try, 9:34 PM: the game quit before its main menu and opened its launcher, and
  the launcher rewrote the user's own `FalloutPrefs.ini` with the same content. The copy's settings had no
  `sD3DDevice` line, unlike those of the runs above; that this was the cause is a [hypothesis].
- `run_original.py guns`, second try, 9:40 PM, with that line: no launcher, but the original crashed
  (access violation in `FalloutNV.exe`) after 49 seconds, just after the trooper of the fourth and last
  case was placed. Why is not known: the scripts were the same as in `original-guns`. The three cases it finished
  gave the same amounts as there. The copy differed from that run's in window size, autosaves (on here,
  off there), graphics settings and our frame rate plugin; none was tested as the cause. A later run of ours
  that isn't used here crashed in the same place by Windows' log, also as a trooper with a gun was placed or had just
  started, in the first copy with autosaves off. So the second copy's settings can't be the only cause;
  most such cases ran through. The script now turns autosaves off too.
- NVForever, first try from the start house: `MoveToCell` doesn't move the player there. Started
  outdoors instead.
