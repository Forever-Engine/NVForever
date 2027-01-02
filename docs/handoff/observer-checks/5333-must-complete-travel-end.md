# Does an actor at the end of a Must Complete Travel package choose again at once?

Priority: P2
Needs: Tale of Two Wastelands with The Pitt's steelyard reachable; unattended
Spec: #5333, [packages.md](../../spec-notes/packages.md) §3

Ours: only a finished Travel with Must Reach Location is followed at once [observed, #11069];
one with Must Complete waits for the actor's turn of 20 s [hypothesis: not measured]. The
steelyard scene of the slave `DLC01FF007SlaveRef` and the trog `DLC01FF007TrogRef` is a
chain of such packages, one per value of `DLC01FF.ff007stage`, so with us it takes about
87 s from the player's entering the trigger to the trog's attack [observed: our runs,
2027-01-02]. A player who leaves before that sees two people who do nothing.

Enter the trigger (ThePitt.esm REFR, file FormID 0x0800B167, near (2863, 430) in
`DLC01SteelMillExterior`) and stay about 460 units off, in sight. From the trigger on, twice
a second or more, log `DLC01FF.ff007stage`, and for both actors `GetCurrentAIPackage`,
`GetCurrentAIProcedure`, `IsTalking`, `GetPos` and `GetDead`, until one of them is dead or 150 s
have passed.

Report:
1. The seconds from the trigger to each new value of `ff007stage`, to the first hit and to
   the slave's death.
2. For each package's end: the seconds from standing at its place to the next package.
3. Once more with the trog shot, not killed, at stage 3: whom does it attack, the player or
   the slave? (Ours: the slave, who kills it.)
