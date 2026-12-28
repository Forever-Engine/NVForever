# Does a script's fast-travel ban survive a long move with no interior between?

Priority: P2

Needs: a save at the Fort with the platinum chip just given by Caesar (VMQ02 at stage 5,
the bunker not done), or any save with the console; no screenshots.

Spec: #10423, `docs/spec-notes/fast-travel.md` §2 item 1.

Ours [hypothesis]: `EnableFastTravel 0` (without its keep flag) is lifted only when the
player goes from an interior out to an exterior. The raft from the Fort back to the
Mojave is a script's move within one worldspace: SCPT 001672C8 moves the player between
the markers 00129539 (the Fort) and 00139B67 (Cottonwood Cove), both in WastelandNV
[observed: FalloutNV.esm, read by the observer session]. So the ban stays until the
player enters a building and comes out. A change of worldspace leaves it too. The player report R-XBXDHCHR found travel refused on the
Mojave side after the raft.

In the original:

1. With the chip, leave the Fort by the main gate and take the raft back. On the Mojave
   side, open the map and try to fast travel. Is it refused, and with which message? Then
   walk into any interior and out again: is it allowed now?
2. Without the quest: in the Mojave outdoors run `EnableFastTravel 0` from the console,
   then `player.moveto 00139B67` (the raft's own move, far within WastelandNV). Is fast
   travel allowed there? Then go to another worldspace without passing through an interior (a gate to Freeside
   or the Strip, or `player.moveto` a reference in another worldspace). Is fast travel
   allowed there, and after coming back the same way?
3. As 2, but walk from one exterior cell to the next in the same worldspace (a few
   thousand units). Does that lift the ban?

Report: per case, whether fast travel was allowed and the message when refused.
