# Rust ports WIP

This branch preserves incremental Rust changes and pre-existing product assets. It is not a release or a combined-runtime qualification.

| Slice | Status |
|---|---|
| Team 05 Command sources | Integrated unchanged from the submitted production patch; isolated candidate passed Rust web and Chromium gates. Not retested after combination here. |
| Team 01 reasoning cycle | Integrated unchanged from the submitted patch; isolated browser and source review are separate from branch-wide testing. |
| Team 03 Relay receipts | Repaired read-only projection is applied. After a temporary read failure, an explicit refresh with a successful identical authorized snapshot restores the unavailable receipt bodies without replacing the draft form. The original failing patch is preserved under `held/` only. |
| Desktop authority regression test | The test asserts the draft epoch changes at host grant and revocation, while rejected requests leave the view unchanged and revocation restores all other denied-state fields. No production authority change. |

Team 03 original source candidate: `39ff9df19061c3379e7bf87d25c7c3ab1d8b5465`; archived patch SHA-256 `055543d34ccc032c5e0f28a1acfdef0af5aba5144c0ac20c3246f73edf9772e5`.
The archived original reproduces the missing Inbox after a 503 and identical authorized 200; it is not the applied repair. The scoped regression driver is `ui/tests/relay_receipt_recovery.py`. It uses an authenticated disposable loopback workspace and synthetic local provider. It does not qualify native Windows/WebView2, real account or provider behavior, a live re-pair while a response is in flight, performance, capacity, or all Supervisor/Mission flows.

Applied patch SHA-256: Relay repair and driver `22ede98fdcd459bbf05f73a5c5f783bdac346e17fe1395fb797c46d8e8490940`; Desktop authority test-only correction `3b1ffc461ee1974874edef5cee64bcd7d8e568c18b3c203057aca0b9f223f70e`.
No reports, binary assets, credentials, or private runtime data are carried in this archive.

## Further received sources on this branch

Applied means the exact source hunks were staged, not that this branch was run or that every leaf is wired. Archived patches are not runtime changes. Team 02 diff is a private unconnected Rust leaf; Team 04 Knowledge, Team 06 platform, and Team 07 SLP entries are tests/fixtures. Team 08 leaves remain standalone offline qualification and do not change application authorization.

| Slice | State | Patch SHA-256 |
|---|---|---|
| t01-usage | applied | `b5e42ec84ff366cbc10715fd61d50d6405e75594c6703c92ae8da0a0166feb8a` |
| t02-diff | applied | `0c6e68cae973af848d9a81f255e6bcee928ab7742e8dee4d7cda2551fb33e020` |
| t04-knowledge | applied | `064363b76368d762ee6b9d258b26f6c3c8461559135032cc4bd238bcc3c8e644` |
| t05-shortcuts | applied | `76e8d9fce590b88a912ab30fd1b567d2a9edb1b223d9133a0adeb3955c69ca79` |
| t05-find | applied | `245676f63297216fead590b93bf4564142361ae5b0a635359b02bb35c6b8fe18` |
| t05-jump | applied | `3c19a1b255f349fcf333f6afd4545bdcc529111a60ef38c80664d53207b6445a` |
| t05-bug-report | applied | `73e94206f2b7abd1dbb8810b6e85b459e47d93ae2879df6be17ff4f7a81afa22` |
| t06-pty | applied | `717ec19208e075382c90b313c63afffdff22e8767c114a117b0b3da1f7f46593` |
| t06-window | applied | `b2f0c66275edafecd9d04343bcc3dd3c7a62722d9d691931f0ed07a864128ef8` |
| t06-pair | applied | `99d62002012329bc1cbf57dbaab8aed52b957a50d7dee97db64fcabd5908766c` |
| t07-fifo | applied | `462972f3113c44638c0ce39f5a21d90597ab4bb30d59aaa1b254e72539fcf50e` |
| t07-receipts | applied | `37f3c05e4bb507bc069807f192ddbf7be74b8643dfa8bf703e93879be1400bd4` |
| t07-approval | applied | `ba2ab89bb7baac009a4afbda5d6904f22cad475f0c62d7008a28c6c56d75cab8` |
| t08-gate | applied | `cc9888913b3be013c17d8a8536381fe06d31a374af75bbc130355484d71e22f4` |
| t08-builtin | applied | `d4b49583cbcd79ee7f47c6c517fe83a488267366a9ff8799501e3bf1134a9dd8` |
| t08-codemode | applied | `f165684c5221c4f6b0a900b78a986d6702558297f6c39caeddd8667f37a9ae1b` |
| t08-extensions | applied | `de3b7c660fb434864bd2f9c84c4d879d531c76c1d924a506c3bc38c0abd2bb7d` |
| t08-mcp_config | applied | `e8c34c4eae1adde66fe1e09d971ae3a846b2cd0eed91b8380e48b628df3d25d9` |
| t08-mcp_scope | applied | `28e092268806481d2628fb1f1fed234eff7a87993c151547c55f7b33ae5b21cb` |

Not carried: binary bundles, videos, raw private logs, reports without source diffs, unrelated vendor code, and any unverified live capability. No public CI was added or invoked.
