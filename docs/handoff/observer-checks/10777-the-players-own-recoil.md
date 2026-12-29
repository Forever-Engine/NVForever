# What does the player's recoil from a blocked blow do in the original?

Priority: P2
Needs: a person at the keyboard or key input by script; screenshots or video; a person who
blocks (one with a melee weapon and one with fists)
Spec: #10777, [combat-ai.md](../../design/combat-ai.md) §14.3

What NVForever does: an ordinary melee or unarmed blow stopped by a block ends the swing at
its `Hit` key, and the player's recoil clip plays from there to its end. No attack starts
meanwhile; the player may walk, turn, block, sprint and put the weapon away [hypothesis: all of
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
