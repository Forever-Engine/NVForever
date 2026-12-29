# Does an extender function called on an empty reference stop the script?

Priority: P2

Needs: xNVSE, JIP LN and a test plugin (or `CompileScript` files for the function script);
unattended, no save.

Spec: [#10551](https://github.com/LootJunkieAzza/NVForever/issues/10551), ext-values.md §5,
scripts.md §4.2, script-language.md §7.3 row 1.

A game function called on an empty `ref` gives 0 and the script goes on [observed: o5_00,
#1600]. For a function of the script extender or a plugin of it, on a line of its own, no
capture says it. NVForever stops the script there (`called on no reference`) [hypothesis,
from "stops the script silently", documented: Ref Variable, the page whose words the
game's own functions do not follow]. Inside a `Let` the line fails and the script goes on
[documented: Let; observed: w6d5_22]; ours does not yet (#9364, pull request
[LootJunkieAzza/NVForever#9428](https://github.com/LootJunkieAzza/NVForever/pull/9428)).
The case that asks: a mod's script that stopped ten times a second on
`TogglePurgeOnUnload` and never reached its MCM registration.

In the original, with `ref rNone` never set, each line below in a run of its own, a marker
before it and one after it (a `short` raised by 1 each, or `PrintC`):

1. `rNone.TogglePurgeOnUnload 1` (JIP LN)
2. `rNone.EquipMe` (xNVSE; no parameters)
3. `rNone.SetRefCount 1` (xNVSE; with a parameter)
4. `rNone.Disable` (the game's own: the control, which should go on)
5. `set iResult to rNone.IsInventoryRef`, `iResult` 7 before it
6. `if rNone.IsInventoryRef == 0`, with a marker in the branch and one after `endif`
7. `let iResult := rNone.IsInventoryRef`, `iResult` 7 before it

Run all seven in three scripts: a quest script's `GameMode` block, a `GameMode` block of an
object script on a placed reference, and a function script called with `Call`. The three
need not agree: only the function script was measured for the game's own functions, and
the quest script is still open there (observer check 14).

Report for each line and script: whether the marker after it was reached, in the first frame
and in later ones, the value of `iResult`, and any line in the console or in xNVSE's log.
One more run: line 1 with `rNone` set to a reference that was deleted (`MarkForDelete`),
which a mod's list of its own references can hold.
