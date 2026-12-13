# Stability Pool / XRP preparation — review only

The intended users are Stability Pool depositors who need to change or disable their future XRP payout preference. The existing global balance guard also blocks those preference edits when an unrelated retained operation exists. This candidate separates future preference edits from balance changes while keeping existing burn membership, claims, amounts and destinations fixed. Actual customer success remains unverified until a separately authorized deployment and customer attempt.

## Verified live diagnosis and limit

Anonymous public queries at 2026-12-12 23:35:06 UTC found 12 depositors, 65 cumulative liquidations, zero reported pending chain absorbs, sufficient cycles above the configured low-watermark, and `healthy=false`. The current certified SP module is `23c3a49226c757c633246f7bbd39afe59b05e518b947078ca5c0d90220337360`, matching the retained November 21 liquidation-only-pause release.

The installed code derives operational health from the global pool-balance guard. These observations establish that guard is blocked; 65 is historical, not an active-operation count. The old public API does not identify RAM/native-XRP/ordinary/3USD/quarantine branch or an operation ID. Those values remain unknown. No private customer state was queried. The existing claim entrypoints return SystemBusy before caller lookup or ledger dispatch when this guard is set; this does not reconcile earlier unknown transaction outcomes.

## Candidate behavior

- Retain active-liquidation and legacy-quarantine holds for native payout preference edits. Balance operations and collateral claims keep their original global guard.
- Before a future preference edit, save legacy native-XRP intent membership, including depositors whose rounded XRP allocation is zero. Retained retries keep original payout addresses, destination tags, allocations and burn timestamps.
- Validate and plan the complete stablecoin debit before mutating balances. Future opt-in/out cannot redirect an existing claim or escape its retained burn membership.
- UI supports edit, clear, cancel, update and disable. It prepares the signer channel synchronously, binds dispatch and readback to the captured session, and reports saved success only after verified matching state. Unknown outcomes require readback rather than blind resubmission.
- Add aggregate pending-operation metrics, without publishing customer identifiers. This enables a later permitted read to narrow the claim-lock branch; it does not clear any operation.
- Preserve the installed liquidation-only pause and current frontend header, Explorer filter and XRP withdrawal signer behavior. No obsolete header change is included.

## Evidence

The original selected native run collected 32 tests: 30 passed, two failed. Static diagnosis found outdated retained-allocation expectations and an absent zero-balance map entry. Only those test bodies changed; production prefixes and Cargo inputs remained byte-identical. Both exact corrected cases passed on the next allocated run, retaining the other 30 greens. No full-suite replay is claimed.

The four existing rendered XRP preference cases passed with deterministic synthetic checksum-valid addresses. Historical focused frontend results are credited only for unchanged selected source; excluded old header tests are not evidence for this candidate. Two isolated read-only source reviewers returned PASS with no confirmed blocker. No actual wallet consent, update, disable, claim settlement, upgrade or frontend publication is proved by this evidence.

The optional stable membership field uses serde(default); missing-field legacy intent decoding and full-state roundtrip after preference edits are covered. Source Candid and generated declarations are unchanged. The existing deployed pause patch passes reverse-check-only comparison. The installed module's actual Candid metadata equals the source Candid. A real installed upgrade rehearsal has not been run.

## Release and recovery boundary

This work is authorized for testing, investigation and a reviewable artifact packet only. No backend/SP installation, frontend publication, permission change, funded action, claim retry, liquidation retry or unpause is authorized here. Both exact artifacts are now built, frozen and verified. This is a prepared packet, not a deployment approval request or a live release receipt.

Before any future authorized installation, refresh exact module/settings/owner controls, the pause and current frontend baseline. Back up the current stable state privately only when the separate upgrade approval covers that backup; raw customer state must not be published. Install only the approved artifact, verify running hash, interface, pause/capacity and aggregate readbacks, then stage and verify the exact additive frontend assets before entry activation. No deletion or whole-frontend reinstall is proposed.

Frontend rollback is restricted to the six saved entry/version encodings, preserving all old immutable keys and properties. Backend downgrade is not an automatic safe rollback once preferences have changed: the predecessor ignores saved membership. Prefer a compatible forward repair; restoring a snapshot over subsequent writes requires a separate explicit decision. No rollback, snapshot export or install has been performed.

Customer finish line: after a separately approved release, future XRP preference Update and Disable must show matching saved readback without changing existing pending claim destinations. The collateral claim remains a separate held outcome until the exact pending branch and retained operation can be identified and its safe recovery separately authorized. Nothing in this packet authorizes replaying it or promises settlement.

## Exact prepared identities

| Item | Frozen identity |
| --- | --- |
| Runtime source | `f4fb4dc8e029432dee28405853c272e573c7358e` |
| Runtime source tree | `685765d0e3e8094022488f10f1249a928e6f12bb` |
| Served source base | `473878c6177ce49d4508d8d01288c42960394eae` |
| SP target | `tmhzi-dqaaa-aaaap-qrd6q-cai` |
| SP raw module | SHA256 `1442a5c0d1e02b6d44b144c5696c94fab1dd4584ba6133f75e38a204e69cab94`, 5,480,751 bytes |
| SP code section | 5,149,981 bytes |
| SP embedded/public Candid | SHA256 `46b90cfbd25c3c1760dc1cd1e2d39a272ef9af587a1f3fae9092741eddb9b3d7`, byte-identical to installed metadata and source |
| Typed upgrade arguments | SHA256 `39bb871e25c4b86ac9520d2dced77e74ee7d7013836da4eced6cce0e3e849c1f`, 36 bytes, encode/decode verified |
| Frontend target | `tcfua-yaaaa-aaaap-qrd7q-cai` |
| Prepared frontend version | `1797120938328` — not live |
| Frontend index | SHA256 `235ccd5d3cea895f215954e7face598b55040184e3de404e62262b78f038547b` |
| Frontend physical manifest | SHA256 `ed5a173740db4163e0c0e33713947755c5088437678beacd7bd2f89f2953245d`, 763 files / 11,402,510 bytes / 490 compression pairs |
| Frontend dispatch manifest | SHA256 `592da6aaa85e4e55377db36bf772ee2990b9ac116284b569ff4c5e1ad5edf3bb` |

The typed argument record names the existing protocol canister and an empty admin vector. `post_upgrade(_args)` ignores decoded argument values and restores persisted configuration (`lib.rs:209–211`); this proposes neither initialization/reinstallation nor an admin change. The prepared binary/hex and roundtrip evidence are in the linked evidence directory.

The raw module is the prepared candidate payload, not a gzip hash. A later installer must preserve these exact bytes and record the actual submitted payload/chunk bindings and management readback; no substitute build is allowed. The installed CLI help supports explicit `--mode upgrade`, `--wasm` and binary argument files. ICP's documented CLI automatically uses its chunk store for a module above 2 MiB; this is transfer handling, not permission for another install. See [ICP large Wasm guide](https://docs.internetcomputer.org/guides/canister-management/large-wasm/).

## Exact frontend additive scope

The stable anonymous double-read baseline contains 2,724 keys / 5,353 encodings and serves version `1797116933052`, index `8900f2a42edbbd2c4449a60436f700550f0c4259225728c5a718c5e4de797d98`. Existing explicit Commit permission was read without loading an identity or changing access. Four protected auth/domain/discovery assets match the frozen build.

The prepared plan creates exactly **47 immutable keys**, stages **141 encoding sets**, then changes exactly **six index/version encoding sets** across two entry keys. It proposes three chunk calls and 1,710,859 uploaded bytes; zero deletes, unsets or property changes. Projected inventory: 2,771 keys / 5,494 encodings. Every old key, property and unplanned encoding remains. No upload, batch, activation or permission mutation occurred.

Local frozen route traversal proves `/stability-pool` and `/liquidations` reach `BUAMoDjT.js` containing the update/disable/uncertainty feedback. It also finds the current Explorer filter, Net Position header and Vaults node in the prepared graph. Generated filenames/import edges change; source preservation and actual graph bindings are the evidence, not an unsupported whole-bundle identity claim. These are **local artifact checks**, not served candidate bytes or authenticated UI observations.

Six baseline entry/version rollback bodies are retained and hash-verified in the evidence directory. If future execution is approved, rollback must restore only those six encodings after failed activation verification, preserving all immutable assets/properties. Baseline drift requires reconciliation before any execution.

## Proposed next decision and observable finish line

Recommendation: review this narrow software candidate for a separate guarded SP upgrade and matching frontend publication, preserving the liquidation pause and all financial holds. Do not authorize claim or liquidation retries as part of that software decision. Hosted required CI and source merge have not been performed or inferred; any later source integration follows normal required checks and fresh resource admission.

Any future upgrade scope must explicitly include the operator's private, verified pre-upgrade backup and snapshot capacity check. No snapshot may be deleted/replaced or restored over subsequent writes by this packet. If a fresh backup cannot be retained without disturbing existing snapshots, stop for that precise decision. No customer backup was collected during preparation.

The existing post-upgrade path restores state, reconciles retained migration markers and restarts existing timers (`lib.rs:209–328`). Native payout settlement and interest/ledger timers already exist; this candidate does not disable them. The liquidation-only pause continues to gate liquidation/recovery timers. A future software approval must account for this existing timer behavior; this packet grants no operator payment/claim/recovery call and performs none.

After an approved upgrade, verify exact running module, Candid, preserved configuration/pause/capacity, pool backing and aggregate new metrics before frontend activation. Those metrics can identify the hold category. They do not prove a particular customer's claim or payment outcome. If any unknown operation remains, retain it and prepare only its exact evidence-based recovery scope for a separate decision.

The customer finish line has two separately evidenced parts: (1) Update/Disable shows verified saved future preference without redirecting an existing claim, and (2) the held collateral claim is identified and safely resolved under its own authority. Neither live customer outcome is claimed here. Keep the customer assurance message on hold until both are actually established.

## Evidence files

See [the evidence index](sp-xrp-preparation-20261212/evidence-index.json), including test counts/case names and first-failure corrections, both source reviews, public observation, pause/interface preservation, exact SP and frontend identities, local feature graph, dispatch manifest and narrow rollback payloads. Raw private receipts, the unpublished customer-derived fixture history and backup material are not published.
