# What does Mr. House's penthouse screen show when it is hit?

Priority: P3
Needs: a save in the Lucky 38 penthouse with a gun and a melee weapon, screenshots or video, audio
Spec: #10555, docs/spec-notes/actor-flags.md §11

NVForever shows the weapon's glass impact, with its sound and no blood [design: the owner
asked for sparks or broken glass]. The screens' records give an organic impact material, so
the original may show blood [hypothesis].

1. Shoot the screen (Lucky38MrHouseREF, 0x001264C5) and hit it with a melee weapon.
2. Do the same to Yes Man's screen (YesManMainframeREF, 0x0016A21E) once it is there.
3. If the save allows it, hit Mr. House in his opened chamber (NVCRMrHouse01REF).

Report for each: blood, sparks, glass or nothing at the point hit; the sound; and whether
the wall behind is stained.
