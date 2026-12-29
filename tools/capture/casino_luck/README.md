# The casino Luck measurement

How often the player wins at the original's slots, blackjack and roulette at Luck 1 to 10
(#9923). What came out is in [casino-luck.md](../../../docs/spec-notes/casino-luck.md) §2; the
printed counts behind its tables are in [counts/](counts/).

| File | What it is |
|---|---|
| `make_scripts.py` | writes the in-game scripts of a plan, and says what the raw log holds |
| `plans.py` | the plans: which game, Luck and number of rounds, in which order |
| `analyze.py` | reads the logs and prints the counts |
| `run_repeat.py` | prepares a copy of the game and plays the small run in it |
| `counts/main-run.txt` | `analyze.py luck_full1.log … luck_full5.log`, 2026-12-28 |
| `counts/early-bird.txt` | `analyze.py --early-bird luck_eb1.log`, 2026-12-28 |

The scripts open the casino menus, press their own buttons and write down what the menus show.
They read and patch no game program. `plans.py` gives the plans that were played, and
`make_scripts.py` the scripts that ran, except for a part that looked for a way to move the
marker on the roulette table: it found none, was not used in the measurement and is left out.
The raw logs (24 MB) are not in the repository. While they were made, a small plugin of our own
was loaded too, which logged the frame rate through xNVSE's plugin interface. The scripts do not
use it, the repeat runs without it, and it is not here.

## Repeating it: Luck 1, 5 and 10

About 35 minutes at the pace of the first run (118 frames a second; each start of the game
adds some seconds). 1,000 rounds for each game and Luck, then 45 longer blackjack stretches that
count the crashes. Leave the PC alone meanwhile: a key press can reach the game.

You need Windows, the original game on Steam (1.4.0.525, English, with its DLC), Python 3.11 or
newer, [xNVSE](https://github.com/xNVSE/NVSE/releases) and
[JIP LN NVSE](https://www.nexusmods.com/newvegas/mods/58277). The first run had xNVSE 6.4.8 and
JIP LN 57.30.

1. In Steam, let it verify the game's files, so that `FalloutNV.exe` is the one Steam ships.
   Mods and a 4 GB patch must be off.
2. **Copy** the game's folder to a place outside `steamapps`, such as `C:\CasinoLuck`. Everything
   below happens in the copy, which can be deleted afterwards.
3. Put xNVSE in the copy's root and JIP LN in its `Data` folder. No other plugin.
4. With Steam running, from the root of this repository:

   ```
   python tools/capture/casino_luck/run_repeat.py C:\CasinoLuck
   ```

   It checks the copy, changes the copy's three INI files, and starts the game again after every
   crash until all blocks are done. A crash loses only the block it was in. Your own settings and
   saves in `My Games` are not used. Casino play can unlock Steam achievements.
5. Print the counts and post them, with the versions of xNVSE and JIP LN, on the pull request or
   issue that asked for the run:

   ```
   python tools/capture/casino_luck/analyze.py --repeat C:\CasinoLuck\luck_repeat.log C:\CasinoLuck\luck_crashes.log
   ```

**What counts as agreement**, fixed before any repeat: none of the six differences from the first
run is significant (Holm, 0.05), and Luck 1 wins less than 5 and 5 less than 10 at both
games. With 1,000 rounds against 2,000 a difference of about 5 points shows in four of five runs.

## The crashes of the first run

The original crashed in 228 blackjack blocks, always as cards were dealt after the 19th hand of
a block of 40 or later (hands 20 to 28), at the fast pace. Why is not known.

| Luck | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 |
|---|---|---|---|---|---|---|---|---|---|---|
| Doubling: crashes / starts | 25/75 | 15/65 | 15/65 | 25/75 | 0/120 | 23/73 | 31/81 | 26/76 | 12/62 | 25/75 |
| Standing: crashes / starts | 24/50 | | | | 0/24 | | | | | 7/33 |

(Luck 5, doubling: with the 50 blocks with traits and the 20 at normal pace.)

- The tables count whole blocks only, so the finished hands of a crashed block are left out and
  the hand it crashed in was never seen.
- **Hands 1 to 19 were seen in every block**, crashed or not, so no crash can have chosen among
  them. They give the same shares: 14.5%, 30.4% and 59.9% at Luck 1, 5 and 10, against 15.1%,
  30.9% and 59.2% in the tables.
- A run of 448 blocks of 18 hands at Luck 8 and 10 (`counts/early-bird.txt`) lost no finished
  hand; its one crash came before a first hand. Luck 10 won 60.9%.
- The worst case, every hand not seen lost at Luck 10 and won at Luck 1, would give 50% and
  27%. It would need hands 20 and later to go against hands 1 to 19.
