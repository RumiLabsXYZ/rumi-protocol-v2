# Vault 175 — complete bot-only recovery procedure

**Prepared for a separate production and financial decision. Nothing in this record authorizes installation, allowance change, transfer, cancellation or resumption.** The user authorized implementation, offline testing, necessary private build coordination with Cody and sanitized proposal publication. Historical denied handoffs/publication attempts remain preserved; the new explicit authorization is recorded separately. This publication contains only the sanitized proposal. Implementation, generated interfaces and detailed supporting records remain in private local custody; their publication was not authorized.

## Outcome and recommendation

This serves the borrower whose vault remains reserved and Rob as operator. The original diagnostic recovered the exact claim identity. The last bounded ledger reconciliation observed all 0.77971928 ICP net collateral unspent, no swap output and a positive pool allowance. That is conservation through the observed tips, not proof against a future debit. No personal payment is established as necessary.

The earlier fence-only proposal has been published unchanged at `1b96bcd0`; it is historical preparation, not the artifact proposed here. This complete continuation adds the missing runtime collection, persistent return tuple, scoped execution and proof/cancellation reconciliation. It does not weaken the existing whole-bot pause or old-pool reapproval guard. Recommend one bot-only upgrade, then separately approved allowance fencing, preparation and exact return/proof/cancel steps, each with durable readbacks. Any newly observed swap debit/output invalidates this no-effect return route.

## New contract

- `admin_fence_vault175_pool()` remains the exact no-argument, original-identity allowance-zero operation. It stores the whole-bot guard before external reads and permits at most one 10,000 e8s fee-bearing approval tuple. Subsequent uncertain-dispatch entry only reads allowance; no new approval identity is generated.
- `admin_prepare_vault175_return()` authenticates the configured admin and holds the existing processing guard. It reads only pinned ledger/index/pool services, verifies zero allowance and an actual saved successful approval receipt, uses no polling loop and requires both indices already caught up to causally later captured tips. ICP account history must show that saved approval immediately followed by the original claim; an intervening debit is a stop. ckUSDC account history and pre-swap balance must remain unchanged, and both pool unused balances must be zero. After revalidating current claim/configuration/obligations, it atomically persists one original-generation full-gross return tuple and its authorization. It sends no tokens. Calling preparation again uses the retained identity and does not allocate another tuple.
- `admin_execute_vault175_return()` separately authorizes dispatch/continuation of that retained tuple. Before first dispatch it repeats the bounded reconciliation and fee/balance checks, then persists a dispatch-started marker. The normal return machinery sends exactly the stored tuple, records the actual receipt, obtains backend proof acceptance, and only then cancels the claim. Unknown return outcomes retain the same timestamp/memo/amount/explicit fee; no replacement or fee increase occurs. Expired dedup windows and typed no-effect/fee-mismatch outcomes are held.
- `get_vault175_return_status()` is an admin-only, vault-specific private status read for acknowledgement loss. It exposes preparation, dispatch, completion, verified return block and current return status without scanning a collection or exposing claim generation/memos.

The runtime collector does not accept operator booleans or caller-selected principals, blocks, amounts, generations or fees. It obtains replicated canister-call responses from fixed index/ledger identities and checks index-to-ledger bindings. Requests are bounded: ICP account prefix at most three entries, ckUSDC one, ledger-tip requests zero blocks; any missing, lagging or unexpected response stops. These are trusted service responses, not a new cryptographic index-completeness proof.

## Accounting and funding

The return sender is bot `nygob-3qaaa-aaaap-qttcq-cai`; the recipient is backend `tfesu-vyaaa-aaaap-qrd7a-cai`, using default accounts on native ICP ledger `ryjl3-tyaaa-aaaaa-aaaba-cai`. The allowance fence targets only spender `mohjv-bqaaa-aaaag-qjyia-cai`.

Original gross claim: 77,981,928 e8s = 0.77981928 ICP. Original net custody: 77,971,928 e8s = 0.77971928 ICP. The original 10,000 e8s outbound fee has been spent. The backend requires full gross credit and fees paid separately; returning only net is rejected.

At the observed 10,000 e8s ICP fee, returning gross plus its transfer fee requires 77,991,928 e8s. Relative to protected net collateral, the return needs exactly 20,000 e8s = 0.0002 ICP additional eligible float. A fee-bearing allowance fence adds at most 10,000 e8s = 0.0001 ICP. The combined conditional recovery allocation is therefore at most 30,000 e8s = 0.0003 ICP, with no additional swap or ckUSDC payment.

The previous shared-balance read arithmetically covered this budget; it does not by itself assign unencumbered funds. The code requires the exact sole pending claim and no pending payment/treasury obligation, sufficient current balance and the fixed fee. The eventual production decision must explicitly allocate eligible existing bot float; no personal-wallet top-up, donor transfer, reserve expansion or fee increase is included. Preparing source/tests today consumes none of that token budget.

## Durable state and retry behavior

One additive optional state field defaults to absent on old snapshots. It retains the original claim digest, exact allowance fence, reconciliation checkpoints, authorized return tuple, dispatch marker, accepted proof receipt, cancellation-attempt marker and completion. It remains after pending-claim removal. Existing balances, historical records, payments and other recovery journals remain intact.

The prepared return uses `ReturnPending`, not the automatic fee-query refresh phase. The existing exact-tuple path holds BadFee/no-effect/expired or ambiguous outcomes and never makes a replacement tuple for this recovery. Before cancellation the bot durably retains the backend's accepted full-gross proof. If cancellation succeeds but its reply is lost, only that saved accepted proof plus the exact authenticated backend `No active claim for vault #175` response can reconcile completion. A receipt candidate, generic error, another vault or missing accepted proof cannot clear anything. Repeating a cancellation after it already committed cannot restore budget twice because the backend first checks that the claim exists.

## Proposed execution sequence — still held

1. Recheck production module, operator/controller and configured admin, Running/paused state, SP liquidation hold, original public anchors and financial effects. Rehash the exact source-matched artifacts and argument file. Preserve all existing snapshots; require capacity and cycles for one additional snapshot. Do not repeat a protected collection read. Stop on drift.
2. Upgrade only the named bot: stop and confirm Stopped; create one additional snapshot without replacement/deletion/download/restore; save its actual ID; install the exact frozen gzip in upgrade mode with unchanged arguments; start paused. Verify Running, expected module/Candid, preserved old records/accounting and every previous snapshot. No backend/SP/frontend/permission deployment.
3. Under a separately approved fee allocation, invoke the allowance fence once. Save the raw reply before decoding. Require its exact successful approval receipt and zero allowance. If dispatch acknowledgement is uncertain or no receipt exists, stop for exact ledger reconciliation; a zero readback alone is not promoted into a successful receipt.
4. Invoke return preparation only with the separate fixed 0.0002 ICP float allocation accepted. Require its actual bound post-fence reconciliation and durable preparation; inspect narrow status. The implementation can be built and tested before these production observations exist, but it cannot fabricate them or prepare a live tuple without them.
5. Separately invoke exact return execution. Save response/readbacks. Require full-gross ledger credit, backend proof acceptance, claim cancellation/budget restoration and durable completed status. Do not treat a missing acknowledgement as failure; inspect the retained status and exact ledger/backend outcome before any same-tuple continuation.
6. Verify vault reservation release and unchanged debt accounting. Cancellation is a return of custody, not borrower repayment or a completed liquidation. Any later liquidation/payment is a separate financial action. Keep bot processing and Stability Pool liquidations paused.

Wrong target/module/operator, lost pause, new ledger effect, mismatched original identity, lagging indices, positive allowance, nonzero unused balances, changed output balance, changed fee, insufficient eligible float, other obligations, snapshot failure, changed tuple, expiry or unknown outcome stops the sequence. No force-clear, swap replay, new transfer identity, old-image restore, controller/allowance broadening or alternate access route is authorized.

The fence has no reset endpoint. Even after successful recovery it blocks whole-bot unpause, configuration replacement and old-pool reapproval. This operational consequence remains explicit; allowing that venue to spend again would require a later separately reviewed decision/change. It is not silently removed to mark this case closed.

## Verification and exact release identity

Complete build input source: `2f152debeec978851754797a45166f85acdc1210`, tree `4664768792098be1e080d1488255cfd35f8fca13`. Native tests used `dfb02026142440a31b1b910b065279ac03c2e5cb`; only the actual generated interfaces changed afterward. All runtime/test bytes remain identical. Nine bot/interface paths differ from the tested fence ancestor; backend, Stability Pool, frontend, cycle manager and build manifests/lock remain unchanged. Source preservation retained privately.

| Frozen identity | SHA256 | Bytes |
| --- | --- | --- |
| Canonical raw Wasm | `7eee0ed19d202bc891046a8690d6301eb5224bc0b257e852f76e6e22b421ed8f` | 2,707,249 |
| Gzip package; prospective management module hash | `05905e526fb8daa24343b19579fccd1f93e425a17ad54f95262c0ac71e2e4299` | 746,603 |
| Embedded/source/native-export Candid | `a7cdb68ab554c07bf16f4b709147b01fe76826c31b33ad7558b9bd50e121deb3` | byte-exact |
| Unchanged upgrade argument file | `7df4a0c1f5847c8634347c8b49036b5908f77fa3a94b6c3a661adb2e67448add` | 128 |

The package is not submitted or installed. Both frozen copies are read-only; gzip decompresses exactly to the canonical cache artifact. Code section is 2,126,927 bytes; gzip transport is below 2 MiB. The compiler's unshrunk output is a different identity and is not the install package. The target is only `nygob-3qaaa-aaaap-qttcq-cai`; current module at the last live preflight was `2041657c…`, not the prospective hash above. Artifact evidence retained privately.

Fourteen focused synthetic/native tests passed, plus the canonical interface-export test. Official didc full compatibility and strict equality of the 39 prior fence-source methods passed; the installed diagnostic's 38 methods remain preserved through that retained prior proof. Official JS/TypeScript bindings match the actual export. All 42 declared method exports are present. Actual Wasm delta over the fence package is exactly two updates (prepare/execute) and one private status query; the internal timer export is unchanged. Native/interface evidence retained privately.

Cody independently verified actual test names/native results/source pins, final canonical Wasm/Candid/gzip, and closure of only the owned process groups. Both fresh allocations are released. The build exited zero in 26.400 seconds, with peak owned RSS 669,368,320 bytes and positive owned growth 4,964,352 bytes. Corrected wide-argv sampling actually observed the bot compiler; prior truncated-comm proof remains historical and no full sampling-coverage claim is made. Independent proof index retained privately.

Exact proposed operator commands remain in private custody, bound to manifest SHA256 `710a6d69aaf7c89d4f7583138b77dbc61731477607a512f2a8ea92e79fa48f99`. The sanitized execution scope retained privately separates the upgrade, first allowance fee, return float allocation and exact transfer/proof/cancel. No command in that manifest has run. Snapshot IDs, actual claim generation/memos/prebalance, aggregate wallet totals, private paths and raw responses are excluded from publication.

The last live reconciliation was December 13, 2026, 11:49 p.m. Pacific (`2026-12-14T07:49:16Z`), with net collateral unspent through the observed synced tips and six preserved snapshots. It was not refreshed during this offline implementation. Actual fence receipt, causally later ledger evidence, fresh production preflight and eligible fee allocation are still required at execution time; they are deliberately runtime gates rather than fabricated test evidence.

No PocketIC end-to-end or funded/live collector run was performed. No CI, merge, deployment, clearance, repayment or customer-success claim follows from these offline checks. Those limits retained privately remain explicit. The complete procedure is prepared for a separate decision; production and financial authority remain held even after offline completion.

## What was learned

The fence-only design contained a future-debit guard but lacked a supported return entry point. The completed source now connects containment to an exact journal, accepted proof and cancellation while retaining pause policy. Future incident proposals should verify the terminal customer transition before treating an intermediate fence as a complete recovery. Checking only the latest account event is insufficient when a later approval could hide an earlier debit; the original anchor must be included in the bounded range. These are proposed durable catalog lessons, not a new audit or cleanup prerequisite.
