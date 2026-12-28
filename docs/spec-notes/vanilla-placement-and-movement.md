# Vanilla placement, forced running and fall damage

[observed] Fallout: New Vegas PC 1.4.0.525, xNVSE 6.4.9, ten official base
masters, Goodsprings exterior, 2026-12-27. Script readbacks in a disposable
session. The following console probe fragments describe how to repeat the
measurements. Discard the session without saving.

## PlaceAtMeHealthPercent (0x11BD)

[documented] [GECK wiki](https://geckwiki.com/index.php?title=PlaceAtMeHealthPercent)
describes injured actors or items, a fraction overriding leveled health,
a count and optional distance and direction.

[observed] With a 150-health weapon, 0.4 gave 60.00. At 0.5 two references
were created and the last returned with 75.00. Armour with full health
100 gave 0.00, 50.00 and 150.00 for 0, 0.5 and 1.5. An NPC stayed alive
at 35/35 (fraction 1.0000) for those three inputs, including three ticks
later. A non-placeable form (type 69) returned null.

[design] Use the same placement loop, angle and offset rules, notifications
and explosion handling as PlaceAtMe. Keep ordinary item stacking for
PlaceAtMe. Store each conditioned item's fraction before announcing it.
The winning item supplies full health. Leave actor values alone. Accept
scene bases by record type and return null for absent or unrelated forms.
Independent leveled health selection remains unverified.

## GetForceRun (0x10D0) and SetForceRun (0x10D1)

[documented] [Setter](https://geckwiki.com/index.php?title=SetForceRun)
and [getter](https://geckwiki.com/index.php?title=GetForceRun) operate on
the calling actor's forced-run flag.

[observed] Player and NPC each started at 0. Writes of 1, 0 and 2 each
returned 1 and read back as 1, 0 and 1.

[design] Save the flag per reference, default false. Request running at
package gait selection and in player script movement before walk restrictions.
Keep controls and package flags intact. The getter reports the request even
at rest. [hypothesis] Existing trips retain their pace until replanned.

## ResetFallDamageTimer (0x1134)

[documented] The [GECK wiki](https://geckwiki.com/index.php?title=ResetFallDamageTimer)
describes restarting the fall and flags the function as broken.

[observed] Airborne (IsInAir = 1), the call returned 0. Elapsed and remaining
times stayed at 0.2590 and 4.0020 seconds respectively. Landing cost 951.97 HP.
In a separate fall JIP ResetFallTime changed elapsed time from 0.2220 to 0.
[design] Return numeric zero without queuing a physics reset.

## Console replay

[design] Use a temporary function with ref variables obj, r and who and
numeric variables pct, n, flag, ret, fe, ft and hp. Repeat with the inputs
above. Check for a non-null result before querying it, use the item or
actor read as appropriate and repeat the actor read three ticks later. Use the player and an NPC for who. For the last block record
hp before the fall, run the first five lines together while airborne, then
print damage after landing. Repeat with ResetFallTime as the control.

```text
let r := Player.PlaceAtMeHealthPercent obj pct n
PrintToConsole "ref=%i" r
PrintToConsole "curH=%.2f" (r.GetCurrentHealth)
PrintToConsole "pct=%.4f hp=%.2f baseHp=%.2f dead=%.0f" (r.GetHealthPercentage) (r.GetAV Health) (r.GetBaseAV Health) (r.GetDead)

PrintToConsole "init=%.0f" (who.GetForceRun)
let ret := who.SetForceRun flag
PrintToConsole "ret=%.0f run=%.0f" ret (who.GetForceRun)

let fe := Player.GetFallTimeElapsed
let ft := Player.GetFallTimeRemaining
let ret := Player.ResetFallDamageTimer
PrintToConsole "ret=%.0f air=%.0f" ret (Player.IsInAir)
PrintToConsole "fe=%.4f->%.4f ft=%.4f->%.4f" fe (Player.GetFallTimeElapsed) ft (Player.GetFallTimeRemaining)
PrintToConsole "dmg=%.2f" (hp - Player.GetAV Health)
```
