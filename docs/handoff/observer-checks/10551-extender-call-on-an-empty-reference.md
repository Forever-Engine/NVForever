# Does an extender function called on an empty reference stop the script?

Priority: P2

**Answered for the call itself; one question open** (below): the file stays until that
is settled and the engine follows.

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
  all went on, as in the earlier capture o5_00: that one does not speak for a quest script.
- `EquipMe` is xNVSE's by our function list (`schemas/script/functions.json`); the comment
  on the issue calls it JIP LN's. It stands in for `ClampToGround`, which the list has as
  JIP PP LN's.

## Where NVForever differs

- The game's own functions go on in every script; in a quest script, and in a function
  called from one, the original stops at lines like 4.
- An extender's function stops every script; in an object script the original goes on.
- A `let` line with such a call stops the script; the original goes on (#9364, pull request
  [LootJunkieAzza/NVForever#9428](https://github.com/LootJunkieAzza/NVForever/pull/9428)).

## Still open

Does an object script's call on an empty reference fall back on the object the script runs
on, and act on it [hypothesis]? A quest script has no such object, which would explain why
it stops. Capture `p170_empty_reference_self_10551` asks; its answer comes on the same
issue and decides how the engine's rule is written, so the engine is left as it is until
then.
