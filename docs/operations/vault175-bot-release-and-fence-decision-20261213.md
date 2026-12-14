# Vault 175 — release and allowance-fence decision

**The complete 0.77971928 ICP net claim remains unspent through the checked ledger tips. No personal payment is established as necessary. The fence build is complete, but it is not an end-to-end recovery: activating it locks the whole bot indefinitely and cannot create the missing collateral-return journal. Recommend preparing the narrow return continuation before activating this package.**

This serves the borrower waiting to regain vault access and Rob as operator. The diagnostic recovered the original identity, and reconciliation has conserved the net collateral through the observed range. The remaining obstacle is an executable, proof-bound return transition, not missing swap proceeds established by these observations. Any later ledger debit or output changes that conclusion and stops this route.

## Current decision and authority

This packet completes authorized preparation and read-only preflight. No upgrade, snapshot creation, approval, fee, return, cancellation, replay or unpause was performed. The original diagnostic deployment remains complete. The newly approved one offline recovery build completed once and its allocation is closed; prior denied handoffs and revoked grants remain preserved, not retried.

Two scopes are deliberately separate:

| Scope | Exact effect | Recommendation |
| --- | --- | --- |
| A — bot upgrade only | Stop the named bot; add one snapshot without replacing any existing snapshot; install the exact frozen upgrade; start paused and verify. No token allowance call or token fee. | Technically prepared, but does not release vault 175. Prefer one complete bot-only continuation proposal over installing this intermediate step. |
| B — fence and bounded fee | One `admin_fence_vault175_pool()` call. Persist a whole-bot guard before external reads; if needed, submit one exact allowance-to-zero approval with fee at most 0.0001 ICP. | Hold pending acceptance of the permanent guard consequence and a concrete return continuation. Not included in A. |

No backend, Stability Pool, frontend, controller, permission, replacement pool, customer payment or unrelated deployment is included. Liquidation holds remain. Exact prepared operator commands are in private custody; their manifest SHA256 is `69dea2bcde539292898c02fb89a325468a5cf611bd9ae5c0993231e12f83ee7c`. The manifest contains no automatic execution authority.

## Read-only preflight

Observed through **December 13, 2026, 11:49 p.m. Pacific** (`2026-12-14T07:49:16Z`). Nineteen anonymous public queries, one local operator-principal read, two management metadata reads and two public certificate reads completed. No private claim/config lookup was repeated. Raw identities, generation, memos, pricing limits, account totals and snapshot IDs stay private. [Read receipts](evidence/vault175-release-preflight-20261213/read-receipt-index.json), [reconciliation](evidence/vault175-release-preflight-20261213/ledger-reconciliation.json).

- Bot `nygob-3qaaa-aaaap-qttcq-cai` is Running; processing is paused. Backend `get_sp_writedown_disabled` is true, preserving the Stability Pool liquidation hold.
- Certified bot module and management status agree on `2041657c769a5db1c2baee6e969ab0f568a96d987bdabae55c72dd90b8789f57`. This is the existing diagnostic module, not the proposed package. Certified backend module remains `157cb8321100b7656106a50254c7629a0b08916e928a5d9a9b5e54a584edbc21`.
- The existing operator principal matches one of three current controllers. Its configured-admin role comes from the retained authenticated config read, not controller inference or a fresh private lookup. B authenticates that role again.
- All six snapshot metadata records are byte-exact unchanged. There is room for one additional snapshot under the ten-snapshot limit. Existing cycles are 4,505,273,040,907; memory is 199,662,317 bytes. Actual snapshot success is required before upgrade; no top-up, deletion or replacement fallback is proposed. [Management evidence](evidence/vault175-release-preflight-20261213/management-sanitized.json). Snapshot capacity does not promise a fixed creation cost. [Official snapshot guidance](https://docs.internetcomputer.org/guides/canister-management/snapshots/).
- ICP ledger/index agree at chain length 41,069,701; ckUSDC at 833,922. The newest bot ICP transaction is still the original credit at block 40,848,628. The newest ckUSDC transaction remains 822,625, before this attempt. No later input debit or output credit was observed; ckUSDC balance matches the saved pre-swap balance. Both pool unused balances are zero. Public record 281 and financial stats are unchanged.
- Pool allowance remains positive and non-expiring. The saved exact identity still matches the source fingerprint offline; its retained phase is `SwapMayHaveStarted`, with one swap intent and no return tuple. Current private state was not refreshed. B checks the current exact identity before writing anything. [Retained check](evidence/vault175-release-preflight-20261213/retained-identity-check.json).

These are bounded anonymous query/index observations, not certified terminal pool queue proofs. An allowance still permits a future debit. Zero unused balances and an unchanged account history do not alone authorize a return.

## Exact frozen release identity

Build input source: `71cc7642a7fad323c886a2b95f0ee6a9a55c9226`, tree `5467a3894c6679af7972ea0b6e0052c2768b5964`. Seven bot/interface paths change from the deployed diagnostic lineage; backend tree `9b262a85f7b721b6b70a10e0e8b2345451b446c8`, Stability Pool, frontend, cycle manager, Cargo manifests/lock and ICP recipe are preserved. Documentation after that source pin does not alter build inputs. [Existing preservation evidence](evidence/vault175-pool-fence-preparation-20261213/source-preservation.json).

| Identity | SHA256 | Size |
| --- | --- | --- |
| Canonical raw Wasm | `5612a3aeba038c24a61834d791c74450bd11c36b5f6327cb19b2f9b3ba35beb8` | 2,538,751 bytes |
| Frozen gzip submission; prospective management module hash | `40a2da0ab9c128b96d3d7d57958111003d5cfe091bbc6bd25a8cc8f104e8955b` | 712,863 bytes |
| Embedded/source/generated Candid | `a5aafdb036a81304d777e5e68c3019edefb2d74a04c7ad28fd154566e23298e0` | exact embedded text |
| Retained upgrade-argument file | `7df4a0c1f5847c8634347c8b49036b5908f77fa3a94b6c3a661adb2e67448add` | 128 bytes |

Both frozen artifacts are read-only; gzip decompresses exactly to the canonical raw Wasm. Use upgrade mode only, unchanged arguments and the installed canonical recipe; no deploy hook, substitute build or reinstall. Post-upgrade restores stable state and leaves processing paused; installing A alone does not activate the fence marker.

Four focused host cases and native Candid export passed on the earlier source. After correcting explicit-byte identity encoding, its single synthetic-vector case passed; the other three unchanged cases and interface evidence were reused. One canonical offline warm build then exited zero. Independent inspection verified actual artifact bytes, gzip, embedded Candid, all 38 old methods and only the new fence export; the existing internal timer export is unchanged. Code section is 1,983,915 bytes. No CI or merge success is claimed here. [Completed build and monitoring limitation](evidence/vault175-release-preflight-20261213/completed-build.json), [rehash](evidence/vault175-release-preflight-20261213/frozen-artifacts-rehashed.json).

## Fee source and permanent guard consequence

B can consume **at most 10,000 e8s = 0.0001 ICP**, from separately authorized, eligible existing bot fee float above the protected 77,971,928 e8s net collateral. Shared balance arithmetically covers that amount and the conditional later return budget, but it does not prove other obligations are unencumbered. Runtime validation must find exactly this claim and no other pending claim, payment or treasury obligation; otherwise it rejects before persisting the marker. There is no personal-wallet instruction or authority to spend the claim principal. [Fee evidence](evidence/vault175-release-preflight-20261213/fee-source-and-cap.json).

After that initial validation, B persists the marker **before allowance, fee or balance reads**. A read failure, changed fee, insufficient balance or already-zero allowance can therefore leave the global guard active without a fee-bearing approval. When approval is needed, it requires the exact 10,000 e8s fee and protected-net-plus-fee balance, then persists expected allowance, amount zero, ledger, pool, memo and timestamp before dispatch. Expected allowance protects against a concurrent spend changing the observed amount. [ICRC-2 standard](https://raw.githubusercontent.com/dfinity/ICRC-1/main/standards/ICRC-2/README.md).

The marker blocks **whole-bot unpause, configuration replacement and pool reapproval**, not just vault 175. There is no reset endpoint. It survives even successful claim cancellation and requires a later approved code change to exit. Source: [marker timing and dispatch](https://github.com/RumiLabsXYZ/rumi-protocol-v2/blob/71cc7642a7fad323c886a2b95f0ee6a9a55c9226/src/liquidation_bot/src/vault175_pool_fence.rs#L251-L280), and `lib.rs` lines 212, 306 and 537. This actual consequence is why this packet does not label the fence-only build complete recovery.

## Proposed safe sequence, if separately approved

1. Recheck exact artifact/source/argument hashes, operator, current module, Running/paused status, SP liquidation hold, six existing snapshots and the ledger/public-record baseline. Stop on drift; never repeat a private lookup to work around a mismatch.
2. For A only: stop this bot and verify Stopped with the old module. Create exactly one additional snapshot without replace/delete/download/restore. Save its actual `snapshot_id`; preserve all six previous IDs. If acknowledgement is unknown, reconcile snapshot metadata before any retry.
3. Upgrade using only the frozen gzip and argument file. Verify prospective module hash `40a2da0a…` and Candid `a5aafdb0…`, start paused, then require Running, processing paused, unchanged public accounting and all seven snapshots. No allowance call belongs to A.
4. For separately approved B only: accept the persistent global guard and capped fee allocation, then invoke the exact no-argument admin endpoint once. Save raw reply durably before decoding. Verify its durable outcome and allowance zero. No automatic second invocation or new approval tuple on uncertain acknowledgement; inspect saved receipt and ledger first.
5. Reconcile causally later synced ledger tips after the zero fence. Any debit/output or changed original tuple stops the planned return route. A and B authorize no return, proof submission or cancellation.

Wrong module/operator, lost pause, snapshot failure/capacity drift, new financial effect, identity drift, other obligations, inadequate eligible float, changed fee, unexpected exports/state or unknown acknowledgement are stop conditions. No rollback/restore of an old image after fence dispatch: it could erase the tombstone while ledger changes persist. No alternate caller, force-clear, pool reapproval, unpause or paid fallback is included.

## Shortest remaining return/proof/cancel route

The missing piece is one narrowly bound bot continuation that can create the original-generation return journal after allowance-zero and post-fence no-effect reconciliation. The current package does not contain it. `admin_retry_stuck_claim` holds a claim without a pending payment (`lib.rs` lines 719–767). Existing return creation requires `ReturnFeeQueryPending` (`process.rs` lines 3060–3074), whereas this claim is `SwapMayHaveStarted`. The exported return-block reconciler explicitly rejects a missing durable return tuple ([lines 4009–4017](https://github.com/RumiLabsXYZ/rumi-protocol-v2/blob/71cc7642a7fad323c886a2b95f0ee6a9a55c9226/src/liquidation_bot/src/process.rs#L4009-L4017)). Sending money externally does not create that journal.

After the fence and reconciliation, the continuation should reuse existing durable return creation, send the full **gross 0.77981928 ICP** from the registered bot with the exact original binding, verify the ledger proof through the existing backend, and cancel the claim only after proof acceptance. The installed backend source requires gross credit with fee separate (`main.rs` lines 13775–13802), and verified return before cancellation (13900 onward). No backend change is currently shown necessary. A later implementation/proposal must also specify a checked guard policy; simply deleting the old-pool tombstone after cancellation would permit reapproval and is unsafe.

At the observed 0.0001 ICP fee, gross return plus return fee needs 0.77991928 ICP. Relative to net custody, that is a **0.0002 ICP** gap: restoration of the original outbound fee plus return fee. A fee-bearing fence adds 0.0001 ICP, making a **conditional total 0.0003 ICP**. Only B's first 0.0001 is proposed in this decision; the remaining budget and any transfer require separate explicit scope and eligible funding. Unknown other obligations are not zero. No personal top-up is proven necessary.

Cancellation would release the bot reservation and restore the claim budget; it would not repay the borrower's debt. Any later liquidation remains a separate financial action. Neither bot processing nor Stability Pool liquidations resume under this packet.

## Delivery boundary and deferred work

Implemented, focused-tested, interface-checked, built once and independently artifact-verified: yes. Newly merged, CI-certified, upgraded, allowance fenced, returned, proof-accepted, claim-cleared or successfully transacted: no. Customer recovery remains pending the concrete continuation above. No additional audit campaign, broad suite, rebuild or speculative approval redesign is a delivery gate. Historical denials, original receipts, raw monitoring limitation and previous snapshots remain preserved. All evidence here is sanitized; private command paths and raw customer records are excluded.
