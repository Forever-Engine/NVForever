# The night light's path and the lamps' Emissive Mult: the measurement

The numbers behind [world.md](../../../docs/spec-notes/world.md) §6 "The night light" and §8
"External emittance" (#10920).

| File | What it is |
|---|---|
| `jobs.py` | writes the capture jobs for the original (below) |
| `solve.py` | where the night light comes from at each hour, out of the `directions` pictures |
| `printed/solve.txt` | what it printed for the table in the note |
| `compare.py` | how far NVForever's picture of a place is from the original's |
| `printed/compare.txt` | what it printed for the pictures by night, by day, at dusk and before dawn |
| `halo.py` | how lit signs and the glow round them compare with the original's |
| `printed/halo.txt` | what it printed for the signs at 21:00 |

The pictures are not in the repository.

## The jobs

Steam's unmodified game (1.4.0.525, English, with its DLC), 2026-12-30, with xNVSE 6.4.8, JIP LN
NVSE 57.30 and our capture plugin (`tools/capture/nvse`). The save stands outdoors by the
Prospector Saloon. `python tools/capture/night_light/jobs.py <folder>` writes them;
`capture_run.py` runs one.

| Job | What it takes |
|---|---|
| `directions` | four headings at eleven hours of one night, the Sunlight Dimmer at 0 and at 2.2 |
| `lamps` | the saloon at 21:00 with the image space's Emissive Mult at five values |
| `sign` | the Vault 21 sign at 21:00 with the worldspace's Emissive Mult at four values |
| `night` | places outdoors at 21:00 |
| `indoors` | places indoors at 12:00 |
| `day` | places outdoors at 12:00, 19:50 and 05:00 |

The clock is stepped to an hour a few hours at a time. Setting a low TimeScale while a job moves
the clock crashes the game.

**The published numbers were taken with earlier one-off versions of these jobs**, which visited
the same places with the same values in smaller runs; `directions` was compared with its original
step by step (the same hours, headings, dimmer values and waits).

## NVForever's side

The same eye, hour and weather on the same data: `--play --world <world> --pos=<x,y,z> --hour <h>
--day 0 --weather <weather> --no-sun-shadows` (`--cell` indoors), `NVF_PLAY_TEST_CONSOLE` with
`tcl`, `tfc`, `tm`, `settfcposex` and `settfcangleex` for the eye, `NVF_PLAY_TEST_SHOTS` for the
picture 16 seconds in. For `solve.py` a debug build took its light direction from a file (not in
the repository): the saloon's place at 21:00, looking level along each heading with the light from
six sides in turn, the Sunlight Dimmer at 2.2, and once more at 0.

## Repeating it

```
python tools/capture/night_light/jobs.py <folder>
python tools/capture/night_light/solve.py <the original's pictures> <NVForever's pictures>
python tools/capture/night_light/compare.py <folder with the pictures> main <build>
python tools/capture/night_light/halo.py <folder with the pictures> main <build>
```
