# Slice 2a receipt: dev cert script, single-instance batch pipe, Explorer menu DLL (2026-12-13)

## Deliverables
- `tools/dev_cert_setup.ps1` with `-Install` / `-Remove` / `-Status`, for Alex to run elevated.
  - Creates a self-signed code-signing cert, `CN=MDMAchine BOUNCE Dev`, non-exportable, valid 2 years, in CurrentUser\My.
  - Trusts it in LocalMachine\TrustedPeople. It is **not** added to Root, so it cannot act as a CA.
  - Idempotent.
  - `-Remove` deletes only the certificates that match both the exact subject and the BOUNCE friendly name. It also removes the dev package.
- `crates/bounce-ipc`: the per-user named pipe `\\.\pipe\bounce-<user>`.
  - Framed batches with acks. A single owner, enforced by `FILE_FLAG_FIRST_PIPE_INSTANCE`.
  - Cold starts are handed off through a list file. Batches with the same verb are coalesced.
  - Start-up arbitration: claim ownership, or forward to the existing owner.
  - Access is restricted: SDDL `D:P(A;;GA;;;<user SID>)(A;;GA;;;SY)S:(ML;;NW;;;ME)`, and remote clients are rejected.
- `shell/win` (`bounce_shell.dll`): hand-written COM. No `windows` crate, so BOUNCE still has zero third-party runtime crates.
  - Interfaces: `IClassFactory`, `IExplorerCommand` and `IEnumExplorerCommand`.
  - It is a cascading preset menu for the Win11 package, plus a flat "Convert with BOUNCE" verb for the classic menu and Windows 10. The classic verb is registered per user in HKCU, so it needs no admin.
  - Every COM entry point runs inside `catch_unwind`. The DLL contains no FFmpeg.
  - `regsvr32` (`DllRegisterServer`) performs a per-user install.
- `bounce-cli serve` and `bounce-cli --batch-list FILE`: a headless single-instance receiver. The queue is wired in at 2c.

## Fail-first evidence
| Test | RED (sabotage / stub) | GREEN |
|---|---|---|
| `frames_round_trip_and_reject_damage` | trailing-bytes check removed: junk frame accepted | 0/1/500-path Unicode frames round-trip; **every truncation point rejected** (33,023 of 33,023 for the 500-path frame) |
| `single_owner_and_reclaim` | first-instance flag removed: a second owner starts, **and the owner's Drop hung forever** (a real bug, fixed: the listener is cancelled with `CancelSynchronousIo` and a bounded retry) | second start = AlreadyRunning; name released on drop (drop 2.1 ms) |
| `slow_reader_still_gets_ack` | flush before `DisconnectNamedPipe` removed: **0/5 acks** (all 5 batches arrived, so a real sender would relaunch and duplicate) | 5/5 acks, 5/5 batches |
| `rapid_fire_no_loss_no_duplicates` | no failure observed without the flush (informational; the slow-reader test is the deterministic one) | 500 sends, 500 unique acks, 500 paths in order (about 4 ms per send) |
| `concurrent_senders_all_arrive` | | 16 threads x 20 sends: 320/320 |
| `coalescing_merges_same_verb_only` | | a,a,b,a -> [1,2]x2, [3], [4] |
| `pipe_acl_is_user_only_with_medium_label` | | SDDL exactly as above |
| `explorer_command_500_items_is_one_batch_one_process` | Invoke stubbed: **0 batches** | cold Invoke 41.7 ms, first batch logged at 223 ms; warm Invoke 23 ms; **1 process, 2 batches x 500 paths** (Unicode names), exact FNV hash; list file cleaned; **0 leaked COM objects** |
| `cold_start_race_leaves_one_owner` | first-instance flag removed: **8 owners** | 8 simultaneous senders, 8 launched: **1 owner + 7 forwarded**, 8 parts, 400 paths |
| `hkcu_classic_verb_via_real_shell_one_batch_then_clean_uninstall` | Invoke stubbed: verb invoked, **0 batches** | real shell `IContextMenu` at medium integrity: `BOUNCE_TEST` listed with Explorer's own verbs; InvokeCommand 9.9 ms; **1 process, 1 batch of 500**, exact hash; after uninstall the CLSID and `.bouncetest` keys are both gone |

Full workspace after 2a: **53 passed, 0 failed** (+2 ignored: the opt-in RF64 test and the shell child).

## Findings along the way (disclosed)
- **This session's shell is elevated.**
  - Running "refusal without admin" against `dev_cert_setup.ps1 -Install` actually installed the cert. I reverted it immediately with `-Remove` and verified both stores were clean.
  - Net effect: the `-Install`/`-Remove` cycle is proven, and nothing is left installed. Alex still runs `-Install` himself.
- **An elevated or SAFER-restricted process ignores per-user COM registrations.**
  - Evidence: activation at high integrity fails with `REGDB_E_CLASSNOTREG`.
  - A SAFER normal-user child at medium integrity still did not see the verb.
  - Fix: the real-shell test now runs its child with a duplicate of Explorer's own token (`GetShellWindow` -> `CreateProcessWithTokenW`), which is exactly how Explorer-launched code runs. This only ever lowers privilege.
- **Test isolation.**
  - Tests use a test-only CLSID, a `.bouncetest` extension, and their own pipe, list dir and log.
  - No test ever writes the product CLSID or verbs, so the live Explorer menu is never touched.
  - A diagnostic left an empty `HKCU\Software\Classes\SystemFileAssociations\.wav\shell` key, with 0 subkeys and 0 values. It is functionally inert, and I can't prove whether it existed before, so it was left alone.
