# Does a plain activator's `Say` with an Actor argument say that actor's line, and in whose voice?

Priority: P3
Needs: any interior save, an activator that is no talking activator near the player, a probe
or the console, sound recorded; best with Tale of Two Wastelands' Point Lookout as well
Spec: #10224, [dialogue.md](../../spec-notes/dialogue.md) §4

NVForever has any activator speak as the actor base `Say`'s third argument names: the line's
conditions (GetIsID, faction, voice type) and the voice file are that actor's, the sound is at
the caller, and the line's result scripts and SayToDone run on the caller. An NPC's or a
creature's Say ignores the argument.

**Answered** [observed, 2026-12]:
- The caller is an actor: naming another changes nothing (captures
  p123b_say_as_another_actor_10224 and its second round).
- The caller is a talking activator: the named actor's line is said and its result script runs
  at once; with nobody named, neither, 2 of 2 each (capture
  p134_say_from_a_talking_activator_10224, a line only the named NPC has).

**Still open:**
1. The same from a plain activator (ACTI) (capture p135 is under way). Tale of Two Wastelands'
   hallucination scene was not heard: its quest was probably not running, so start it first.
2. Whose voice is heard, from where, and which name does the subtitle give?
3. On whom does a result script of the line run (one that uses the calling reference)?
4. Name an actor who has no line of the topic, where the activator has one. Is anything said?

Report the line's FormID, the voice heard and the place it came from for each.
