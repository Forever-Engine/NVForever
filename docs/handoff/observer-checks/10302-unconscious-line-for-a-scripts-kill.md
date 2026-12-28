# Is "is unconscious" shown for an essential actor a script downs, and for one out of the player's place?

Priority: P3
Needs: the original with xNVSE, any save in a town with an essential actor beside the player; unattended, with a screenshot every 0.5 s for the corner messages.
Spec: #10302; [unconscious.md](../../spec-notes/unconscious.md) §4

NVForever shows a corner message for every essential knockout, whatever caused it [design], but none for an actor who is not in the player's place: the same interior, or outside in the same worldspace [design].

Each with an actor flagged essential, five times, 30 s apart:

1. Beside the player, downed by a hit.
2. Beside the player, downed by a script's `Kill` with no attacker, then with the player as the attacker.
3. In the same worldspace but far outside the loaded area, by `Kill`.
4. In an interior the player is not in, by `Kill`.
5. Beside the player, by `Kill`, with the player moved to another interior by the same script right after it.

Report for each whether the message comes, its words, and whether the actor is down (GetUnconscious, GetKnockedState, GetDead) after 1 s.
