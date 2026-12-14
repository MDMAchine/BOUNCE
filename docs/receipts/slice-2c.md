# Slice 2c receipt: batch queue, presets, journal resume, UI bridge (2026-12-13)

## Deliverables
- `bounce-core::queue`: a priority queue with FIFO order inside each priority, N workers, and pause.
  - Skip: a pending item is skipped; a running item is cancelled.
  - Retry, plus "staged" items: the Explorer "Open in BOUNCE..." verb waits for the user to pick a preset.
  - Analyse jobs, and a change generation counter for the UI.
  - Crash-safe append-only journal: replay sends interrupted items back to pending, ignores a torn last line, and compacts the file. An app exit never marks a job as cancelled.
- `bounce-core::preset`: built-in presets whose ids are exactly what the Explorer menu sends, plus a user preset file that can override them.
  - Strict validation.
  - Output folder, sub-folder and suffix rules.
  - A preset can never overwrite, or skip as "existing", its own source: the output gets " (BOUNCE)".
- `bounce-core::json`: strict RFC 8259 reader and writer. It rejects surrogate abuse, control characters and nesting deeper than 64. No serde, so there are still zero third-party crates.
- `bounce-cli queue --journal F` runs a headless journalled queue. `bounce-cli serve --run` converts Explorer batches.
- `crates/bounce-ffi` (`bounce_core_ffi.dll`): the C ABI for `dart:ffi`.
  - Four functions: `bounce_open`, `bounce_call`, `bounce_free` and `bounce_close`. JSON in, JSON out.
  - It owns the pipe, so Explorer batches go straight into the queue, and a second launch forwards to the first and exits.
  - `catch_unwind` on every entry point.

## Fail-first evidence
| Test | RED (sabotage) | GREEN |
|---|---|---|
| `priority_then_fifo_with_live_bump` | FIFO pick: order a b c d e | **c e b d a** (a0 b5 c0 bumped to 10, d5 e9), each verified bit-exact |
| `skip_pending_and_cancel_running` | skip ignores the running job: **"cancel ignored"** for 10 s | cancelled at 491,520 of 28.8 M frames; **state settled 15 ms after skip**; no `long.flac` and no `.bounce.tmp`; the skipped item was never converted |
| `journal_replay_requeues_interrupted_and_ignores_torn_tail` | replay keeps `running`: **resumed 0**, item stuck | resumed 1; torn line ignored; reopen: all done, runs **[2,1,1]** (nothing finished re-ran) |
| `staged_open_waits_for_a_preset_and_analyze_runs` | | open → staged until `start`; analyse: -16.3 LUFS, -8.6 dBTP, Clean |
| `presets_round_trip_validate_and_match_the_shell_menu` | no same-file suffix: `x.flac` | every built-in round-trips; menu verbs flac / mp3-320 / aac-256 / norm-14 / analyze all exist; override and restore; four malformed files rejected with clear messages |
| `json_reader_is_strict` | trailing junk accepted: `[1] x` | 11/11 invalid documents rejected; round trip |
| `queue_resumes_after_hard_kill_without_redoing_work` (real process, TerminateProcess) | replay also re-queues finished items: **item 1 ran twice** | killed with done [1,2] and running [3]; no final file for 3; resume: **runs 1,1,2,1,1,1**; finished outputs' mtimes unchanged; 0 `.bounce.tmp`; **6/6 oracle bit-exact** (11.52 M frames each) |
| `explorer_flac_leaf_produces_bit_exact_files` | `serve --run` ignores the queue: batch arrives, **nothing converted** | Explorer leaf → pipe → queue → engine: 3 FLACs in 2.68 s, queue reports 3 done / 0 failed, **oracle bit-exact** |
| `bridge_runs_the_queue_and_reports_errors_as_json` | `bounce_call` stubbed: `add -> {"ok":true}` with no ids | 2 conversions; 5 error cases return `{"ok":false,...}`; user preset persisted; Explorer menu file written; licence check reports pure LGPL; **0 leaked reply strings** |
| `bridge_owns_the_pipe_and_a_second_launch_forwards` | pipe flag ignored: Explorer send finds **no owner** | Explorer batch acked; second launch → `forwarded:true`; one queue converts both; name free after close |

Full workspace: **63 passed, 0 failed** (+2 ignored: the opt-in RF64 test and the shell child).

## Disclosed
- Two test-construction bugs found and fixed while going green. Neither changed any threshold.
  - **Wrong reference signal.** My first oracle check compared against the generator block, but `write_wav_repeat` applies a per-repeat gain. The reference is now the oracle's own decode of the source WAV, which is more independent anyway.
  - **Log parser.** The parser rejected the new `queue` summary line it was meant to check.
- One clippy `zombie_processes` warning in the resume test is a false positive. Both exits from the poll loop kill and wait the child. It is allowed with a comment.
