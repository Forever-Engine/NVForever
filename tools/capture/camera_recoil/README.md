# The camera while a gun fires

Whether a shot moves the aim in the original, and how far the picture nods (#10862). What came out is in
[combat-rules.md](../../../docs/spec-notes/combat-rules.md) §3; the printed figures behind it are in
[output/](output/).

| File | What it is |
|---|---|
| `make_scripts.py` | writes the in-game scripts of a plan, and says what the log holds |
| `analyze.py` | reads a log and prints, for each gun, the aim's and the camera's movement |
| `clip_turn.py` | reads with `fnvtool nif decode` how far an animation clip turns the camera node |
| `output/recoil2.txt` | `analyze.py recoil2.log`, 2026-12-29 |
| `output/recoil3b.txt` | `analyze.py recoil3b.log`, 2026-12-29 |
| `output/clips.txt` | `clip_turn.py` on 16 clips of `Fallout - Meshes.bsa`, 2026-12-29 |

The three plans:

| Plan | How it fires | What it is for |
|---|---|---|
| `recoil2` | `player.FireWeapon`, the game behind other windows | ten guns, 80 shots; the magazines run empty, so reloads show |
| `recoil3b` | the fire and aim controls, the game in front | real shots: 13 cases, 84 shots, from the hip, aimed and in third person |
| `scopes` | the same | guns with a scope, from the hip and aimed: Sniper Rifle, Anti-Materiel Rifle, Hunting Revolver; not run yet |

`player.FireWeapon` plays no fire clip in first person: no gun nods in `recoil2`, and the same guns do in
`recoil3b`. So a repeat needs the trigger. In `recoil2` the point on the screen was fixed before firing, so
the camera's own small moves are in its reload figures; its idle camera came on after the sixth gun, whose
rows then say `-`. Its Hunting Shotgun row's reload is the round-by-round one.

Both runs: Fallout: New Vegas 1.4.0.525 as Steam ships it, xNVSE 6.4.8, JIP LN NVSE 57.30, JohnnyGuitar NVSE
5.28, no mods, Doc Mitchell's house (recoil3b: 104 frames a second). The two raw logs (1.5 MB) are not in the
repository; `make_scripts.py` writes the scripts that made them, byte for byte. A small plugin of our own
that logs the frame rate was loaded too; the scripts do not use it, and it is not here. SHA-256 of the logs:
`d408356830f3797362b600098a5e9d8cbc359ced780305a43ace32dec014958c` (recoil2) and
`e8467eaf271e1374e33511801330db964a972e0845a67f181ae060d5bf178555` (recoil3b).

## Repeating it

1. Work in a **copy** of the game's folder outside `steamapps`, with the three script extenders above and
   no mods.
2. `python tools/capture/camera_recoil/make_scripts.py <copy> recoil3b`
3. Start the copy with `nvse_loader.exe` and leave the PC alone with the game in front: from the main menu
   the script goes to the house, through the guns in about 2.5 minutes, and quits. A key press can reach the
   game.
4. `python tools/capture/camera_recoil/analyze.py <copy>/recoil3b.log`
5. Delete `Data/NVSE/Plugins/Scripts/gr_casino_luck.txt` from the copy, or the plan runs at every start.
   (The name is our runner's, from an earlier measurement.)

The clips, from the repository's root (`cargo build --release --locked -p fnvtool` first):

```
python tools/capture/camera_recoil/clip_turn.py target/release/fnvtool "<Data>/Fallout - Meshes.bsa" 2hrattack7 2hrattack9
```

`fnvtool nif decode "<Data>/Fallout - Meshes.bsa" --path "meshes\characters\_1stperson\2hrattack7.kf"
--schema schemas/nif` prints the same clip's blocks as they are stored.
