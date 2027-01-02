# When does the original fire `ShowOff:OnShowCornerMessage` for a burst of messages?

Priority: P2

Needs: any save standing unpaused in GameMode; xNVSE and ShowOffNVSE; unattended.

Spec: #11364, [ext-showoff.md](../../spec-notes/ext-showoff.md) §12,
`engine/nvf-play/src/corner_messages.rs`, `crates/fnv-extender/src/nvse_hud.rs`

NVForever fires `SetShowOffOnCornerMessageEventHandler` (and `ITR:OnCornerMessage`) at queue
time, and paces `ShowOff:OnShowCornerMessage` one message at a time as each notice enters
`showing` — honoring `SetDefaultMessageTime` for default durations [design, #11364]. With ten
messages queued at once and the default 2 s duration plus fade, the tenth now reaches
`ShowOff:OnShowCornerMessage` after roughly 20 seconds rather than immediately.

In the original:

1. Register both `SetShowOffOnCornerMessageEventHandler` and `ShowOff:OnShowCornerMessage`
   handlers that print the message text and the elapsed time (e.g. `GetSecondsPassed` sum or
   frame count).
2. Queue three to five `MessageEx` calls in the same frame and let them finish displaying.
3. Wait until the corner queue is empty, run `SetDefaultMessageTime 1`, and repeat step 2.

Report:

- For each message in both runs, the time and frame index when
  `SetShowOffOnCornerMessageEventHandler` ran and when `ShowOff:OnShowCornerMessage` ran.
- Whether `ShowOff:OnShowCornerMessage` fires at queue time or as each message appears on
  screen, and whether `SetDefaultMessageTime 1` changes the interval between calls.
