# CCCSavedForm CCCSayTo CCCSetFollowState CCCSetNCCS CCCSMS CCCRunResultScripts CCCSetEquipped CCCLoadNCCS

[design] Check companion calls without a companion-control plugin, using an unrelated actor and an invalid topic.

[observed: 2026-12-28, FNV 1.4.0.525, xNVSE 6.4.9, JIP LN 57.30]
Isolated staging with the ten official masters in catalog order. Emit
[the catalog](../../tools/capture/nvse/catalogs/rm_ccc_companion_helpers.json) with
`harness.py emit`, enter GSDocMitchellHouse from the main menu and run
the emitted steps with console logging. The console reached `PROBE_DONE`.

```text
PROBE|rm_ccc_companion_helpers|mate=0,0|package=14,14|weapon=00000000,00000000
PROBE|rm_ccc_companion_helpers|slots=00000000,00000000|follow=0,0|equip=0
PROBE|rm_ccc_companion_helpers|nccs_sms_returned
PROBE|rm_ccc_companion_helpers|invalid_topic_returned
PROBE|rm_ccc_companion_helpers|loaded=00000000
PROBE|rm_ccc_companion_helpers|talk=0,1
PROBE|rm_ccc_companion_helpers|after_result=1
PROBE|rm_ccc_companion_helpers|identity=00000000|updated=00000000
```

A valid topic started speech. The other calls completed without a companion-control plugin. Avatar assignment did not populate saved slots. The process exited with an access violation after the console marker.

[design] Use ordinary scripted speech for CCCSayTo. For CCCRunResultScripts choose an eligible line with the player as listener and run both result blocks without starting speech. The live probe does not establish listener choice, phase order or whether a result executed. Saved forms, follow, equipment, NCCS and SMS still need positive observations with a configured companion. No state is inferred from the slot number alone.
