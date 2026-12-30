# The moon: what is left to compare after its place, size, brightness and fade

Priority: P3
Needs: the `nvfgsout` save (or any outdoor save); unattended; screenshots. Take the pictures
within seconds of the load. The game counts a day each time `set gamehour` goes back, and a
phase lasts three days: step the hour between 13 and 11 to reach a bright phase, by day, or
the disc keeps the phase it had.
Spec: #9448, world.md §6, "The moon"

What NVForever does now: the place, size, turn, phase order, brightness and fade are
[observed] in the original at Goodsprings under NVDefaultClimate, 2026-12-30 (capture jobs
m9448a to m9448r). What it takes over from there without a look:

1. **Another climate.** The fade keeps its distance to the climate's own sunrise begin and
   sunset end, and the path keeps to the clock [hypothesis]. In a worldspace whose climate has
   other sunrise or sunset hours, photograph the moon every ten minutes around its coming and
   going. Report the hours, and whether it still stands due east, 55° up, at midnight.
2. **When the phase changes.** The disc keeps the evening's phase past midnight [observed];
   NVForever changes it at noon [design]. Report the phase of the disc on the next evening
   when the day count passed a phase's end at midnight.
3. **A game loaded after midnight.** NVForever shows the evening's phase [hypothesis]. Load a
   save made at 02:00 on the first day of a new phase; report which phase is drawn.
4. **The full moon up close.** It was seen at field of view 75 with lamps in the picture
   [observed: job m9448w, world.md §6], and at 20 only behind a cloud. Photograph it at 00:00
   under NVWastelandClearNight, field of view 20, with nothing else bright in the picture.
   Report the disc's mean and its brightest part beside NVForever's.
5. **The night light's exact direction.** It does not come from the moon: it crosses from
   east to west while the moon stays in the east [observed: job b9448a, world.md §6]. NVForever
   lights the night from opposite the sun [hypothesis]. Photograph a post and its shadow at
   21:00, 01:00 and 04:00 on a clear night. Report the shadow's direction and length, or that
   there is none.
