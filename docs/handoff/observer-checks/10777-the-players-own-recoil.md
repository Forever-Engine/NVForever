# What does the player's recoil from a blocked blow do in the original?

Priority: P2
Needs: a person at the keyboard or key input by script; screenshots or video; a person who
blocks (one with a melee weapon and one with fists)
Spec: #10777, [combat-ai.md](../../design/combat-ai.md) §14.3

What NVForever does: an ordinary melee or unarmed blow stopped by a block ends the swing at
its `Hit` key, and the player's recoil clip plays from there to its end. No attack starts
for its length and 0.04 to 0.17 s more; the player may walk, turn, block, sprint and put the weapon away [hypothesis: all of
it]. A power attack breaks the block without a recoil (the owner's rule of 2026-10-16, which
stays whatever the original does).

With a one-handed weapon, a two-handed one and fists, on a blocking person, log
`GetAnimAction` and the animation group playing on the player every frame and report:

1. Does every blocked light blow make the player recoil, or a share of them (by weapon,
   skill or chance)?
2. Does the recoil start on the frame of the hit, and does it cut the swing short?
3. How long from the hit until a press of Attack starts the next swing: the whole clip or
   less? Does a press made during the recoil count once it is over?
4. During it, can the player block, walk, sprint, jump, switch or put away the weapon, and
   use a stimpak?
5. Does a blocked power attack recoil too?
6. Does a blow with a held blade (Ripper, Chainsaw, Thermic Lance) recoil?
7. Is there anything a player's blow recoils from besides a melee block: a creature, or a
   person who raises a gun?

**Answered in part, 2026-12-29** [observed: the original]. The player's own blow is not
measured yet: the game's window got no input. All seven questions stay open for it.

- Capture `p214d_npc_blow_on_blocking_npc_10777`, an NPC's light blows on a blocking NPC.
  Every blocked blow recoiled (knife 10 of 10, bat 3 of 3, fists 3 of 3) and no other did (90
  blows). The recoil showed in the same reading as the hit. The clip ran 1.17 s,
  `GetAnimAction` stayed 8 for 1.375 s (knife) or 1.25 s (bat, fists), and the next swing
  began 1.39 to 1.42 s after the recoil did.
- Capture `p214c_recoil_without_input_10777`, the recoil forced on the player by script: the
  three clips in first and third person, 1.11 to 1.16 s; action 8 for 1.33 to 1.34 s (knife)
  or 1.20 to 1.22 s (bat, fists). Equipping another weapon by script ended it after 0.4 to
  0.86 s and the draw began at once.
