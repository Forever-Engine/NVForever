# Does `SetUnconscious 0` bring a dead actor back?

Priority: P2
Needs: any save next to an ordinary NPC, unattended; a probe or the console
Spec: #10223, [unconscious.md](../../spec-notes/unconscious.md) "Wave 6D-7 Live Observation"

NVForever brings a dead actor back for `SetUnconscious 1` only [observed for 1: capture
w6d7_40_set_unconscious_dead_and_get_life_state_all]. For 0 it leaves the actor dead
[hypothesis: Tale of Two Wastelands' lab Protectrons run it in every frame of their fight].

1. Kill an NPC. Read `GetDead`, `GetLifeState` and `GetUnconscious`, call `SetUnconscious 0` on
   the body, and read them again in the same frame, a second later and ten seconds later.
2. The same with an NPC that was unconscious (`SetUnconscious 1`) when it was killed.
3. The same with a robot, from a script that calls it in every GameMode frame.

Report the values of each reading, and whether the body stands up.
