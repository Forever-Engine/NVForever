# IsSoundPlayingFromPath

[observed: 2026-12-29, Fallout: New Vegas 1.4.0.525, xNVSE 6.4.9,
JIP LN NVSE 57.30, JohnnyGuitarNVSE 5.28, ShowOffNVSE Plugin 1.84, ten official masters in catalog order]
Isolated game-loop callback with a compiled function. The capture used a file
sink for the catalog's console line. Unprefixed calls inherit callback context.
Compare a looping path immediately and on later callbacks, first in 2D, then on a reference, then after stopping.

```text
PROBE|pathstate|1,0|
PROBE|two_d|1,0,1|
PROBE|three_d|1,1,0|
PROBE|stopped|0,0|
```

[method] Before replay, stage Data/w2_test.wav in the isolated copy.
Use one second of silent PCM (22,050 mono signed 16-bit samples, 22,050 Hz).
The console emitter handles text fixtures only. Supply this WAV manually.
Each subsequent line comes from a separate callback ten frames apart.

[observed] The first pair is play result and immediate status. Subsequent
queries check 2D without a source, with a source and with changed case,
then 3D without a source, with the playing source and with a missing path,
then both source forms after stopping.

[decision] Join the path IDs registered by the play commands to acknowledged
script playback in SoundState. Reuse the existing playing window (precise
frame boundaries remain a hypothesis). A queued request alone is insufficient.
Only the two path commands were tested. PlaySoundFile and record sounds are
outside this contract.
