# How long does a package's end idle last, and does a waiting package change it?

Priority: P3
Needs: base game only; a job script like p87c_next_package_during_the_end_idle_9506's.
Spec: #9506; [idles.md §15.1](../../spec-notes/idles.md); `crates/fnv-actor/src/idle_play.rs`

In p87c the stock wave (IDLE 0x00089448) of a Must Complete package lasted some 3.4 s before the actor walked: 0.7 s to the package's removal and 2.7 s after it [observed: p87c_next_package_during_the_end_idle_9506]. NVForever's lasts 2.2 s: one pass of the 2.03 s clip and the fade-out. The clip loops from 0.67 to 2.00 s, and the record asks for no extra loops [observed: FalloutNV.esm IDLE 0x00089448 and its clip, `fnvtool`]. One more pass of that loop would make about 3.4 s [hypothesis].

In the original, sample `IsIdlePlaying`, `IsMoving`, the position and `GameHour` every few frames, three times each:

1. The package of p87c with Must Complete set, left alone: nothing taken off or added. How long does the idle play?
2. The same, the package taken off 0.7 s into the idle, so that the actor's own list waits. Is it as long as in 1?
3. The same as 2, taken off 2.5 s into the idle. Does the idle end at the same time as in 2?
4. The same idle by `PlayIdle`, with no package waiting. How long does it play?
5. 1 and 2 with the package 0x00127A67, whose end idle (0x0005DB32) has a clip of 1.67 s without a loop. Is the difference gone?

NVForever now: 2.2 s for the wave in 1 to 4, and 1.9 s for the idle of 5.
