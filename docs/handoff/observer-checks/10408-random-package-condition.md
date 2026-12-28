# How often is a running package's random condition drawn again?

Priority: P2
Needs: any save; two made-up packages in a small test plugin; unattended
Spec: #10408, [packages.md](../../spec-notes/packages.md) §3 and its open points

Partly answered (issue #10408, packages.md §3): about every 20 s in the loaded area, dropping the
walk under way; no new draw was seen far away. Open: question 3.

Ours: every choice draws GetRandomPercent (condition function 77) again, about every 20 s in the
loaded area, for the package that is running too [observed]; far away at every low-process
update [hypothesis]. A person whose packages ask it changes its mind
within a walk: Martha Simpson (TTW, Tranquility Lane) sets out and is called home about 20 s
later.

Give an actor two packages: the first, a Travel to a marker a minute's walk away without any
Must flag, on the condition GetRandomPercent below 50; the second, staying where it was placed,
without a condition. Sample its current package once a second for 20 minutes, first with the
player beside it, then with the player outside and the actor indoors, its marker outdoors.

Report:
1. How long each package lasts: about 20 s and its multiples (drawn at every choice), or until
   the walk is over or longer (the answer holds while the package runs).
2. Whether a package that is running is dropped by a later draw, or only one that has ended is
   drawn for again.
3. Whether the actor changes package as it comes into the loaded area or leaves it.
