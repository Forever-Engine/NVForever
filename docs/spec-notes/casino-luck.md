# Luck at the casino games (blackjack, roulette, slots)

How the player's Luck bears on the Strip's casino games (#6600, #9923). Rules:
`fnv_game::casino` (`luck_level`), `fnv_game::slots::spin_with_luck`,
`fnv_game::blackjack::Table::luck`; the menus read the player's Luck as they open (nvf-minigames
`slots.rs`, `blackjack.rs`). The games themselves: [blackjack.md](blackjack.md),
[roulette.md](roulette.md), [slots.md](slots.md).

Sources: FalloutNV.esm and the nine other base masters (the CSNO records, GMSTs, LSCR, MESG,
AVIF and script records, read with `fnvtool esm decode`, `fnvtool esm inventory`,
`fnvtool script decompile` and a plain search of their text), the GECK wiki (owner's
export). The original game in play (§2). Nothing here
is read out of the executable.

## 1. What the data says

- **Luck influences the games, slightly.** The Luck loading screen (LSCR
  `LuckLoadScreen09` 0x0002B39D) says that Luck raises the skills and the critical chance,
  and that it also has a small effect on how gambling games turn out [observed:
  `fnvtool esm decode --edid LuckLoadScreen09`, FalloutNV.esm LSCR 0x0002B39D, its DESC].
  It is the only text in the ten base masters that ties Luck to gambling [observed: a
  search of their strings for Luck beside gambl/casino/blackjack/roulette/slot/odds]. A
  second loading screen, `CasinoLoadScreen01` (LSCR 0x00166D7B), says the casinos turn
  away players who win too much at the tables [observed: `fnvtool esm decode --edid
  CasinoLoadScreen01`, FalloutNV.esm LSCR 0x00166D7B, its DESC], which is the ban at the
  max winnings (blackjack.md §4), not a rule of play.
- **The Luck description does not mention it.** AVIF `AVLuck` (0x000003EE) describes
  Luck as raising the skills and the critical chance, and nothing more [observed:
  `fnvtool esm decode --edid AVLuck`, FalloutNV.esm AVIF 0x000003EE, its DESC].
- **No game setting.** No GMST of FalloutNV.esm names Luck with the casino games, and none
  names casino, gambling, blackjack, roulette, slots, chips, decks, bets or payouts; the
  only Luck GMSTs are the skill and critical ones (`fAVDCritLuckBase`, …) [observed:
  `fnvtool esm inventory`, the GMST Editor IDs].
- **No field of the casino record.** CSNO DATA holds the shuffle share, the blackjack
  payout, the reel stops, the decks, the max winnings, the chip, the winnings quest and the
  soft-17 flag (blackjack.md §2) [documented: schemas/fnv/objects.json, from xEdit;
  observed: all five casinos decoded]; nothing about Luck. The CHIP records are items; CDCK
  and CCRD are Caravan's decks and cards.
- **No script.** The four scripts of FalloutNV.esm that read or set Luck are not the
  casinos' (`GetActorValue Luck` once, `GetPermanentActorValue Luck` and `ModActorValue
  Luck` once, `SetActorValue Luck` three times) [observed: `fnvtool script decompile`]; the tables' and machines'
  scripts only open the menus (blackjack.md §1, roulette.md §1, slots.md §1).
- **The help messages say nothing of Luck.** `HelpBlackjack`, `HelpRoulette` and
  `HelpSlots` explain the rules; blackjack's says the dealer makes no choices of its own
  and always plays by the rule shown on the table, slots' that each reel stops at random
  [observed: `fnvtool esm decode --formid`, FalloutNV.esm MESG 0x00172094-0x00172096, their
  DESC].
- **The GECK wiki** export has no page on Luck and no casino page mentions it
  [observed: a search of the owner's export, 2026-12-09].

So the data settles **that** Luck counts; **how** and **how much** are not in the data files.
The original in play answers that (§2), and it is not slight.

## 2. What the original does

[observed: original FNV 1.4.0.525 as Steam ships it, the ten base masters, xNVSE 6.4.8, JIP LN
57.30, 2026-12-28: scripts opened The Tops' menus and pressed their buttons, bet 1, Luck set
with `SetAV` before each table opened and read back; 79,440 rounds, sizes and tests fixed
beforehand. The scripts, the plans and the printed counts:
[tools/capture/casino_luck](../../tools/capture/casino_luck/README.md).] The share of rounds the
player won:

| Luck | Slots | Blackjack, doubling on every hand | Roulette, the 16/19 split |
|---|---|---|---|
| 1 | 12.8% | 15.1% | 5.2% |
| 2 | 16.7% | 16.4% | 5.1% |
| 3 | 17.1% | 21.2% | 3.9% |
| 4 | 19.1% | 31.5% | 4.8% |
| 5 | 22.9% | 30.9% | 5.0% |
| 6 | 23.9% | 30.2% | 5.1% |
| 7 | 26.4% | 44.1% | 4.9% |
| 8 | 28.4% | 50.0% | 5.4% |
| 9 | 31.6% | 55.5% | 5.4% |
| 10 | 35.4% | 59.2% | 5.1% |
| rounds a level | 2,000 | 2,000 | 1,500 to 7,000 |
| a level (95%) | +2.35 points (2.15 to 2.55) | +5.17 (4.94 to 5.40) | +0.01 (-0.07 to +0.08) |

- **The menus say when Luck took a hand** [observed]: "You feel lucky." before a win and "You
  feel unlucky." before a loss. At the slots the first comes from Luck 6 up, with 2%, 5%,
  8%, 13% and 17% of the spins; at blackjack the first from Luck 7 up, the second up to Luck
  3, and neither at 4 to 6. At roulette every win from Luck 6 up says it, though there are no
  more of them.
- **Slots** [observed]: one cherry grows with Luck, two cherries do not, and three of a kind
  are rare up to Luck 5 (1 in 400) and come mostly on "lucky" spins above it.
- **Blackjack** [observed]: standing on the deal won 10.1% at Luck 1, 38.2% at 5 and 49.5% at
  10. The player's naturals went from 4% of the deals at Luck 5 to 15% at 10; the dealer's
  from 4% to 8%, 10% and 12% at Luck 3, 2 and 1.
- **Luck above 10 counts as 10, and a trait's Luck counts** [observed: the same setup and
  day, always at 9 AM, 2,000 spins and 2,016 doubled hands for each entry]. The trait is
  Early Bird (OldWorldBlues.esm PERK 0x012767, which adds 2 to every S.P.E.C.I.A.L. until
  noon):

  | Base Luck | Luck read back | Slots | Blackjack, doubling |
  |---|---|---|---|
  | 8 | 8 | 28.5% | 49.5% |
  | 8 with Early Bird | 10 | 33.9% | 62.3% |
  | 10 | 10 | 36.5% | 60.9% |
  | 10 with Early Bird | 12 | 36.3% | 61.0% |

  From Luck 10 to 12 the change is -0.3 points at the slots (95%: -3.2 to +2.7) and +0.1 at
  blackjack (-2.9 to +3.2); two levels below 10 are worth about 5 and 13.
- **Limits of the count.** The game was run about 28 times as fast as normal (`iFPSClamp`); at normal
  pace only Luck 5 was checked (300 rounds each of slots and blackjack: no difference found, one of 5 to 8
  points could be missed). It crashed in 228 blackjack stretches of 40 hands, none at Luck 5, always
  as cards were dealt after the 19th hand or later; they were played again. Hands 1 to 19, which no
  crash took away, give the same shares: 14.5%, 30.4% and 59.9% at Luck 1, 5 and 10, and 18-hand
  stretches 60.9% at 10. (The worst case, every hand not seen going against the trend: 27% at Luck
  1, 50% at 10.) Counts by Luck: the README named above. Nobody else has repeated the count yet. Red and the other roulette bets were not tried, nor Luck raised by items, nor another
  casino than The Tops.

## 3. The level

The games go by the player's Luck held to 1-10: no more than 10 [observed: §2, Luck 12 pays as
10 does], no less than 1 (the range the game calculates S.P.E.C.I.A.L. with [documented: GECK
wiki GetThresholdedActorValue]), whole points only [design]. The current Luck counts: a
trait's bonus does [observed: §2], drugs, apparel and other perks likewise [hypothesis]. It is
read as the menu opens; the menu stops the game, so it cannot change during play [hypothesis]. The test aids' forced
outcomes (`NVF_PLAY_TEST_*`: stacked cards, a forced pocket, a forced line) are left alone.

## 4. Roulette

Luck does nothing: every pocket is as likely at every level [observed for the split of §2;
hypothesis for the other bets].

## 5. Slots

The kind of line is drawn first, by the shares counted in §2 (`ONE_CHERRY`, `TWO_CHERRIES`,
`THREE_ALIKE` in `fnv_game::slots`), then one of the stops that show such a line, each as
likely. A casino record with other reel stops than the shipped two of each symbol moves the
shares by as much as its reels make the kind likelier or rarer [design]. A shared (co-op)
machine still spins plain reels: its host does not know the guest's Luck [design].

## 6. Blackjack

How the original picks the cards is not known. NVForever's rule is the simplest found that gives
the outcomes counted [design]; test `luck_gives_the_originals_odds` holds the share of
hands won within 3 points of the original's at every level. The cards come from the casino's
shoe, and it keeps its cards: one that Luck picks changes places with the one drawn.

- **From Luck 7** the player's second card is the best one left (closest to 21 without a
  bust) with a chance of 8.3% a level above 6; a later card with 20%, 27%, 33% and 36%. A
  card with which the dealer would beat the player is drawn again with 10% a level above 6.
- **Up to Luck 3** the dealer's second card is the best one left with 8.3% a level below 4; a
  later card with 40%, 60% and 70% at Luck 3, 2 and 1.
- **Luck 4 to 6** deals straight, and rolls nothing for Luck.
- Pushes at Luck 7 to 10 come about 2 points too seldom.
- A shared (co-op) table plays straight: one dealer deals for every seat [design].

## 7. Open

- Red, black and the other roulette bets; Luck raised by items; other casinos; normal pace at a
  Luck other than 5.
- The two status lines of §2 are not shown yet.
