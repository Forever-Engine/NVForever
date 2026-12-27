# Whose line and whose voice is `Say` with an Actor argument?

Priority: P3
Needs: any interior save with two NPCs of different voice types near the player, a probe or
the console, sound recorded; best with Tale of Two Wastelands' Point Lookout as well
Spec: #10224, [script-function-params.md](../../design/script-function-params.md)

NVForever has the caller speak as the actor base `Say`'s third argument names: the line's
conditions (GetIsID, faction, voice type) and the voice file are that actor's, the sound is at
the caller, and the line's result scripts and SayToDone run on the caller [hypothesis: Tale of
Two Wastelands' hallucination scripts have an activator say lines whose conditions name
another actor]. With an actor that has no line, the caller's own line is said [design].

1. Pick a topic with one line for each of two NPCs, told apart by GetIsID. Have the first NPC
   `Say` it with the second one's base as the Actor. Whose line, and whose voice?
2. The same from an activator. Is it heard at the activator?
3. Name an actor who has no line of the topic. Is anything said?
4. Which name does the subtitle give? On whom does a result script of the line run (one that
   uses the calling reference)?

Report the line's FormID, the voice heard and the place it came from for each.
