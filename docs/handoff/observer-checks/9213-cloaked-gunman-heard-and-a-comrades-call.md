# Does an NPC that has only heard a cloaked enemy fight it once shot at, or once a comrade fights it?

Priority: P2
Needs: a save in an open flat place in daylight, unattended with the console and a sample every
game loop
Spec: #9213, #10085, [actor-behaviour.md](../../spec-notes/actor-behaviour.md) §2.3,
[combat-groups.md](../../spec-notes/combat-groups.md) §1 and §5

Known for the **player** as the target [observed]: a standing, cloaked player is fought by a real
enemy from 500 units within 1 s, before it reads as detected (#10085); an uncloaked shot landing
150 units beside an unaware hostile puts it in Combat, one that flies on past does not (#9445);
comrades join a fight with the player without detecting them (#9443). Nobody tried an NPC as the
target, nor a hostile that searches already.

Ours [design]: an NPC that heard a cloaked enemy's shot goes to Alert and searches; detecting the
enemy starts no fight. A hit, a script or a comrade's call does, but a call is dropped when the
hearer has an alarm about that enemy already.

In the original, the player out of the way and unseen (`tdetect`). A and B are of one faction,
both Aggressive with Assistance Helps Friends and Allies; C is their enemy, in god mode, with a
gun that is not silenced and Chameleon 75 by script. Each case with and without the cloak on C,
five trials, everyone put back in between:

1. **Missed shots, A alone.** A stands 700 units from C, facing it. C is set on A by
   `StartCombat` and misses (a low Guns skill, a worn gun). Turn A's AI on only for C's first shot.
2. **The same with A facing away.**
3. **A comrade's fight after the noise.** B stands 300 units to A's side, C 1,200 units from both.
   C fires twice at nobody (`FireWeapon`) so that A hears it and searches; 3 s later B is hit by
   C and fights it.
4. **A comrade's fight without the noise.** As 3 without the two shots.

Sample A's `IsInCombat`, `GetCombatTarget`, `GetDetected C`, `GetDetectionValue C`,
`IsWeaponOut`, `GetCurrentAIProcedure` and position, B's `IsInCombat`, and C's shots.

Report for each trial: whether and when A gets C as its combat target, whether A detected C by
then, whether A was hit first (throw that trial out), where C's shots landed, and how long A only
searched.
