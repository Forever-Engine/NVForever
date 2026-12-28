# Does a talk through an intercom end the speaker's Dialogue package?

Priority: P2
Needs: a save outside the REPCONN test site's upstairs door before the intercom talk (Come Fly With Me, VMS01, below stage 15), base game; a person at the keyboard for the talk, or the console for the stages; a second run with the talk left out.
Spec: #10301; docs/spec-notes/packages.md §3 (Dialogue packages)

Chris Haversam (0x000840C8, in `RocketLabTop`) has the Dialogue package `REPCONIntercomDialogPackage` (0x000CD681) at the player directly above his sandbox `REPCONGhoulSandboxPACKAGE`. It has no conditions and no trigger location, and his first greeting there (INFO 0x000CD87F) asks for a talk that is not through an activator [documented: FalloutNV.esm]. The intercom outside speaks with his voice.

NVForever now [read in its code, not run in the game]:

- When a conversation with the player ends, a Dialogue package that is the speaker's current one is done, and is not chosen again until its conditions fail or a ResetAI (`Game::let_go_talked_package`). It does not ask whether the talk went through a talking activator. This package has no conditions to fail, so a talk at the intercom while it is his current one keeps Chris in his sandbox for good.
- Out of the player's sight he does have it as his current package most of the time: with no way to the player he keeps it and tries again for 180 s, then it is set aside for one game hour and chosen again. A door unlocked gives it back at once. So "passed over while the player was elsewhere" can hold him for at most that hour.

What the original does is not known. The greeting's condition speaks for his coming to the player after the intercom talk; the package's name speaks for the intercom talk being the one it is for.

In the original, with no other plugin:

1. Before the intercom talk, outside the door: `000840C8.GetIsCurrentPackage 000CD681` and `GetCurrentAIPackage` on 0x000840C8 (34 is Dialogue, 36 Sandbox), his cell and his position.
2. Talk through the intercom to its end. Sample the same every 0.5 s for 30 s, still outside. Does the package stop being current, and when? Does he move towards the player?
3. Go in by the door, stand still just inside, and sample for 60 s: package, `GetCurrentAIProcedure`, his distance to the player, `GetStage VMS01`. Does he come to the player and start the talk by himself? After how many seconds, and with which line (INFO)?
4. If he came: end the talk, go out and come in again. Does he come a second time?
5. The save from before the intercom talk again: go in without having used the intercom (`unlock` the door in the console if it is locked). Steps 3 and 4.
6. If he did not come in step 3: `000840C8.ResetAI`, and sample 30 s more. Does he come now?

Report the samples, which of steps 3 and 5 has him come, and the stage after each. If step 3 has him come, a talk through an activator does not end the package; if only step 5 does, NVForever is right as it is.
