# Stability Pool / XRP release result — December 12, 2026

The approved Stability Pool upgrade and matching frontend are deployed. Future XRP payout preferences now use the separate guarded Update/Disable flow; collateral claims retain their accounting hold. Liquidations remain paused. Software delivery is verified; actual customer preference changes and claim settlement are not.

The read-only diagnosis identifies **one retained ordinary liquidation request** as a sufficient cause of the global collateral-claim lock. RAM liquidation guard, native-XRP, 3USD and chain pending counts are zero, and the authorized legacy-quarantine inventory is empty. This is a category-level finding: the exact ordinary request ID, vault, saved phase and external payment outcome remain unknown. No association with another vault incident is inferred.

## Exact delivered identities

| Item | Verified identity |
| --- | --- |
| Approved preparation packet | `953f4c13dcfd9fb5b45da55de24418d30582d9e6`, report SHA256 `cad466a93bc20297312596af39543ef13450012daca9afdf7af151090f146c71` |
| Production build source | `f4fb4dc8e029432dee28405853c272e573c7358e` |
| Test-corrected CI head | `0b7a394850baf15f4d02b7100d38c8759def11be` |
| Ordinary green source merge | [PR #684](https://github.com/RumiLabsXYZ/rumi-protocol-v2/pull/684), `740f02784ca2b361629c464a3cf37427122c894f`, tree `2cfba0da20fd6fb99324fee8371e74de4ac89442` |
| SP target | `tmhzi-dqaaa-aaaap-qrd6q-cai` |
| Running SP module | SHA256 `1442a5c0d1e02b6d44b144c5696c94fab1dd4584ba6133f75e38a204e69cab94`, 5,480,751 bytes |
| Unchanged public Candid | SHA256 `46b90cfbd25c3c1760dc1cd1e2d39a272ef9af587a1f3fae9092741eddb9b3d7` |
| Exact typed upgrade arguments | SHA256 `39bb871e25c4b86ac9520d2dced77e74ee7d7013836da4eced6cce0e3e849c1f`, 36 bytes |
| Frontend target | `tcfua-yaaaa-aaaap-qrd7q-cai` |
| Live frontend version | `1797120938328` |
| Served index | SHA256 `235ccd5d3cea895f215954e7face598b55040184e3de404e62262b78f038547b` |
| Frozen physical manifest | SHA256 `ed5a173740db4163e0c0e33713947755c5088437678beacd7bd2f89f2953245d`, 763 files |
| Exact additive dispatch plan | SHA256 `592da6aaa85e4e55377db36bf772ee2990b9ac116284b569ff4c5e1ad5edf3bb` |

No replacement build or CI artifact was installed. The two post-packet Rust changes are test-only: a scoped readiness-fixture pause override and meaningful assertions. The production pause function/body, Cargo/Candid inputs, frontend and both frozen production payloads are unchanged. All eight new-head CI Wasm files independently match the original packet-head CI files byte-for-byte; those CI files remain reference evidence only.

## Backup, installation and preservation

The preflight verified the installed module, controller/settings baseline, seven retained snapshots, capacity and exact payloads. A single stop was verified before a new snapshot was created without replacement or deletion. The private download completed natively; component sizes, snapshot metadata, old-module hash, chunk hashes, full file hashes and completion markers were verified. Directories are 0700 and files 0600. Cody independently reconciled the descriptor, native receipts, snapshot inventory and custody metadata without reading raw customer-state files. Raw backup data is not published.

There are now eight snapshots. Every prior record is unchanged, and the final eight-record inventory exactly matches the inventory after creation. One exact upgrade and one start each returned native success. The stopped new module and Candid were checked before start; management then reported Running on the approved module. Settings, controllers, public interface, registry/configuration, aggregate stablecoin books and nine observed pool-owned ICRC balances are unchanged. The internal consistency query returned `Ok: Pool state is consistent`.

All 11 registered assets still report no liquidation capacity. The fixed liquidation pause continues to gate liquidation/recovery timers; chain auto configuration is unchanged and disabled. Depositor count remains 12 and cumulative liquidations remain 65. Existing post-upgrade timer behavior was included in the approved scope; no operator payment, retry, clearance or unpause was submitted.

“Backing preserved” means exact preservation of the observed books and nine pool-default ICRC balances. It does not prove full solvency, every outstanding liability or native XRP backing. `PoolStatus.collateral_gains` is a cumulative sum of liquidation history (`state.rs:5375`), not current unclaimed liability, so comparing that history to current balances cannot establish a shortfall. Native XRP underlying backing and customer settlement remain unknown.

## CI and frontend verification

The first required CI run is retained as failed: 322 SP tests passed, two failed and one was ignored. Four existing readiness fixtures assumed an unpaused fixed policy; two expectations failed and two cases had stopped before exercising their intended readiness checks. The correction preserves the production constant, the default test policy and dynamic emergency pause, and scopes the fixture override with a restoring thread-local guard. Assertions now prove the intended readiness calls occurred.

The focused local filter collected six passing tests: the four intended cases and two unchanged state cases. The raw expected-count wrapper failure remains preserved; no tests were replayed merely to repair that count. On the corrected head, the normal three workflows and four jobs all passed on their first attempts:

- [Frontend validation](https://github.com/RumiLabsXYZ/rumi-protocol-v2/actions/runs/49068842403): 22 tests across five files plus build/auth checks.
- [Stability Pool proof](https://github.com/RumiLabsXYZ/rumi-protocol-v2/actions/runs/49068842407): 324 SP tests passed, one ignored; PocketIC 14 passed, six ignored; backend/AMM/treasury security job passed.
- [Release Wasms](https://github.com/RumiLabsXYZ/rumi-protocol-v2/actions/runs/49068842393): eight files and source provenance verified.

The earlier 32 focused native checks, four synthetic rendered preference cases and two independent source reviews remain credited where source is unchanged. Ignored tests are not claimed as coverage. Included standard public runners were used; no paid fallback or access/settings change occurred.

Frontend batch 734 created exactly 47 keys and set 141 encodings. After complete stage preservation/body verification, batch 735 changed exactly six entry/version encodings. Actual typed inputs, returned chunk IDs and commit bindings were decoded and matched to the frozen files. All native mutation receipts succeeded. No rollback was needed.

Final inventory is 2,771 keys and 5,494 encodings. All 2,724 prior keys, properties and unplanned encodings remain. All 147 planned stored encodings were read back, with 54 owner HTTP checks. A separate bounded public graph check matched 93 bodies against the frozen build. `/stability-pool` and `/liquidations` reach `BUAMoDjT.js` with the new Update/Disable/readback feedback. The current header, Explorer notification filter, Vaults/XRP signer and protected auth/domain assets remain in the served graph. Cody independently fetched 18 public HTTP bodies, parsed the actual served manifest/route bindings and matched the bodies to the frozen build. He also independently recomputed old/final inventory preservation. Both exact independent proof files are included unchanged in the evidence directory. These are served-byte and reachability checks, not an authenticated customer transaction.

## Claim lock and remaining finish line

The public new metrics report ordinary=1, RAM=0, native-XRP=0, 3USD=0 and chain=0. The operator's authorized read-only legacy-quarantine query returned an empty vector. Aggregate interest recovery reports 237/237 packets and `live_interest_only=true`; its separate bootstrap flag is not exposed by that query.

The causal source path is direct: `deposits.rs:1967` checks the global balance guard before caller lookup or ledger dispatch; `lib.rs:58` includes pending pool absorbs; `state.rs:2230` includes ordinary intents; `state.rs:2442` derives the count from the retained ordinary-request map. The retained request is therefore a sufficient claim blocker. Its automatic recovery timer remains paused as instructed (`lib.rs:453`). Native payout preference edits now retain their active-liquidation/quarantine guards while separating future preference edits from unrelated retained balance operations.

The current ordinary-status query requires the existing exact 32-byte request ID and offers no ordinary inventory query. No new ID was manufactured, no raw backup/customer rows were mined, and no vault/phase/payment outcome was guessed. The safe next step is to locate the exact retained request identity from authorized operation evidence, read its saved phase and prepare a separate evidence-bound recovery decision. A status miss never authorizes a new payment or request.

No customer Update, Disable, wallet consent, claim, funded transfer, liquidation retry, clearance, permission change, restore or unpause was performed. Customer preference readback and collateral settlement remain separate unverified outcomes. Keep the customer “everything is resolved” message on hold.

See the [sanitized evidence index](sp-xrp-live-20261212/evidence-index.json). Private raw receipts, backups, customer fixture history and restricted coordination payloads remain outside this report.
