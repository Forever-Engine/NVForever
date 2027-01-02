# Where is the glint in a character's eye, how bright is it, and what moves or dims it?

Priority: P2
Needs: Veronica at the 188 Trading Post (`VeronicaREF` 0x000E32A9), not yet hired; a person at
the keyboard; screenshots close up on her eyes as in dialogue, and one from about 300 units;
for the last step an add-on folder with a loose test texture in a capture setup (never in the
owner's game folder)
Spec: #10669, [nif.md](../../spec-notes/nif.md) §6 "Eye glint"

Ours: the game's `textures\effects\eyereflection.dds` is added over eyes that ask for a
reflection and name none, as bright in every light. It is read by the reflected view direction
in the camera's own axes [hypothesis], so the spot stays put on the eyeball as the camera sees it.

**Mostly answered** (2026-12-29, p199_veronica_eye_glint_10669; 2026-12-30, p199b) [observed];
nif.md §6 "Eye glint" has the values. The spot mostly stays with the eye as the camera goes
round, which contradicts ours, and it is brighter in a lit room.
Open, most useful first: whether the spot stays on the eyeball or moves with the iris when only
the eyes turn; a turned head; the coloured test picture; a ghoul and a child; the far view.

**In the original**, with the same place, hour, weather and camera for both games, report:

- by day: whether each eye has a bright spot, where it lies against the pupil, how large it is
  against the iris, and how bright (display values, kept private);
- whether it moves when the camera circles her head, when her head turns, and when only her
  eyes turn;
- the same view at midnight and in a dim room: is the spot dimmer, and by how much; and with
  the Pip-Boy light on;
- whether it is still there from about 300 units;
- one ghoul and one child: whether they have it too;
- with a plainly coloured picture in place of `eyereflection.dds`: whether the eyes take the
  colour. If they do not, the glint comes from somewhere else.
