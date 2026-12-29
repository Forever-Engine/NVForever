# Does an extender function called on an empty reference stop the script?

Priority: P2

**Answered.** The file stays until the engine follows the answer
([#10586](https://github.com/LootJunkieAzza/NVForever/issues/10586)).

Spec: [#10551](https://github.com/LootJunkieAzza/NVForever/issues/10551), ext-values.md §5,
scripts.md §4.2, script-language.md §7.3 row 1.

## Answer

A call on an empty reference on a line of its own stops a quest script, whether the
function is an extender's or the game's own; an object script goes on. `set`, `if` and
`let` lines go on everywhere [observed: capture `p169_empty_reference_calls_10551`,
[the results on the issue](https://github.com/LootJunkieAzza/NVForever/issues/10551#issuecomment-8170208994);
1.4.0.525, xNVSE 6.4.9, JIP LN 57.30]. `rNone` is a `ref` that is never set:

| Line | Quest script, GameMode | Object script, GameMode, placed reference | Function, `Call` from a quest script |
|---|---|---|---|
| 1. `rNone.TogglePurgeOnUnload 1` (JIP LN) | stops | goes on | stops |
| 2. `rNone.EquipMe` (xNVSE) | stops | goes on | stops |
| 3. `rNone.SetRefCount 1` (xNVSE) | stops | goes on | stops |
| 4. `rNone.Disable` (the game's own) | stops | goes on | stops |
| 5. `set iResult to rNone.IsInventoryRef` | goes on, 7 becomes 0 | the same | the same |
| 6. `if rNone.IsInventoryRef == 0` | goes on, branch entered | the same | the same |
| 7. `let iResult := rNone.IsInventoryRef` | goes on, stays 7 | the same | the same |

- "Stops": the rest of the block does not run; the script starts again at its next run.
  When a function stops, the script that called it goes on after the `Call`.
- A variable whose reference was deleted (`Disable`, `MarkForDelete`) read 0, and line 1
  then stopped the quest script too.
- The same lines in functions that the capture plugin runs through xNVSE's `CallFunction`
  all went on, as in the earlier capture o5_00: each had a `player.` call before the empty
  one (next section).
- `EquipMe` is xNVSE's by our function list (`schemas/script/functions.json`); the comment
  on the issue calls it JIP LN's. It stands in for `ClampToGround`, which the list has as
  JIP PP LN's.

## Where NVForever differs

- The game's own functions go on in every script; in a quest script, and in a function
  called from one, the original stops at lines like 4.
- An extender's function stops every script; in an object script the original goes on.
- A `let` line with such a call stops the script; the original goes on (#9364, pull request
  [LootJunkieAzza/NVForever#9428](https://github.com/LootJunkieAzza/NVForever/pull/9428)).

## What the call acts on where the script goes on

On the reference that the last call on a line of its own used, or, with none before it, on
the object the script runs on [observed: captures `p170_empty_reference_self_10551`,
`p171_empty_reference_last_10551`, `p172_empty_reference_player_10551`,
[the results on the issue](https://github.com/LootJunkieAzza/NVForever/issues/10551#issuecomment-8170419708)].
The empty call was `rNone.SetAngle Z 123` unless another is named:

| Script | Before the empty call | Result |
|---|---|---|
| Quest | nothing; a call on `player` or on a live variable; a `set` or `if` with one; a `player.` call in the run before | stops in each case, a later GameMode block of the script too |
| Object | nothing, or `set … to player.GetPos X` | goes on, its own object turns (`rNone.Disable` disables it) |
| Object | `player.GetDisabled` | goes on, the player turns |
| Object | a call on a live reference in a variable | goes on, neither its own object nor the player turns |
| Function called from an object script | a `set` only | goes on, `rNone.Disable` disables the calling object |
| Function the capture plugin runs | nothing, or `set … to player.GetPos X` | stops |
| Function the capture plugin runs | a `player.` call on a line of its own | goes on, the player turns |

Limits: that the call after one on a live variable acts on that variable's reference is
[hypothesis] (its heading could not be read). A function called from a quest script was
tried only with no such call before the empty one. Result, stage, dialogue, terminal and
effect scripts were not measured.
