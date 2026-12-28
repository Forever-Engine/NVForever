# Is the held weapon drawn while a script's first-person idle plays?

Priority: P3
Needs: a save with a drawn weapon, xNVSE and JIP LN; the mods B42 Loot, B42 Interact or
B42 Inject for steps 1 to 3 (their idles are the reported ones); a person at the keyboard;
screenshots or a short video. Step 0 needs only the mods' files and `fnvtool`.
Spec: #9284; docs/spec-notes/idles.md, "The held weapon under a script's first-person idle".

What NVForever does now (`engine/nvforever/src/player_body.rs` `show_weapon_parts`):

- The weapon stays in the hand under such an idle unless the idle's own clip takes it away:
  a visibility track (`NiVisController`) on the `Weapon` node, or on a `##` node of the
  weapon's model, hides it while it says so [documented: nif.xml, a hidden node hides what
  is under it; hypothesis: that the original's clips find these nodes by name, animation.md
  §9.8]; a track that moves or scales the `Weapon` node moves or scales the weapon.
- With a clip that says nothing of the weapon it is drawn as before the idle. Whether the
  original does the same is not known: that is the question.
- A Land Mine weapon (the frag mine) keeps the turn and offset fitted to its aim clip in
  first person (`land_mine_grip`, animation.md §9.11) under an idle too, also when the
  idle's clip moves the `Weapon` node itself. Whether that is right is not known.

Step 0, from the files alone: `fnvtool nif decode` one first-person clip of each of the
three mods. Report, for each clip, only whether it has a track on the node `Weapon`
(moved, scaled, switched off, and from when to when), which other nodes it switches off, and
its text keys' names and times. The log says the same of every such idle as it starts
(`idle: … says of the held weapon: …`). If the clips take the weapon away themselves, the
steps below only confirm it.

In the original, in first person, standing, then once more sneaking:

1. A 9mm pistol drawn: use a stimpak with B42 Inject, pick up an item with B42 Loot and
   work a switch or a door with B42 Interact. In each, is the pistol seen while the idle
   plays? If it goes, does it go at the idle's first frame, by a holster animation before
   it, or part of the way through, and when does it come back? What does `IsWeaponOut` say
   half way through (`player.IsWeaponOut` in the console, or a script that prints it)?
2. The same with a frag mine equipped and drawn, as in the report. Is the mine in the hand
   seen during the idle, and at the same place in the hand as before it?
3. The same with the weapon holstered: does anything appear in the hand?
4. Without the mods: `player.ForcePlayIdle` of a vanilla IDLE whose clip lies in a
   first-person folder and has no track on `Weapon`, with the pistol drawn. Is the pistol
   drawn throughout?

Report what was seen for each, with a time into the idle where something changed.
