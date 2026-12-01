# Borrower 3USD repayment: shared contract

Adrian owns backend/accounting/Candid and combined release preparation. Ellis owns repayment UI and wallet flow. Existing board: `docs/coordination/kanban.md`, R3USD-01/02. Direct user request in Merritt: `01a22594-be8a-7671-96de-32ab3ba81ef3`.

## User outcome

Borrowers holding 3USD want to reduce vault debt without a separate conversion. Current main offers borrower icUSD/ckUSDC/ckUSDT repayment; valued 3USD exists only on an SP liquidation rail. The assumption is that this missing borrower route blocks the task. At the next priority decision compare delivery with observed consent and debt reduction, then recommend continue, narrow, change or stop. A failed consent or uncertain settlement continues the existing case; shipped source is not customer success.

## API

- `get_three_usd_repayment_quote(vault_id:nat64,max_three_usd_e8s:nat64)`: anonymous-safe replicated read UPDATE, no funds or debt mutation. Quote: vault_id, owner, ledger, max_three_usd_e8s, three_usd_amount_e8s, debt_reduction_e8s, debt_e8s, virtual_price_e18:nat, ledger_fee_e8s, expires_at_ns. Other numeric fields are nat64. The five-minute expiry is preview freshness, not a reservation or authorization.
- `repay_to_vault_with_three_usd({vault_id,operation_id,ledger,max_three_usd_e8s,min_debt_reduction_e8s})`: owner UPDATE. Ledger is principal; other fields nat64. Signed ledger must match configuration before first debit. Nonzero IDs increase per caller. Same ID/different args and new IDs during an unresolved attempt fail closed. Old IDs cannot create a fresh payment.
- `get_my_three_usd_repayment()`: caller-scoped QUERY, optional latest receipt. Receipt: operation_id, vault_id, ledger, three_usd_amount_e8s, debt_reduction_e8s, phase (`Submitted`, `Completed`, `Rejected`, `NeedsReconciliation`), optional Nat block_index and text error. Debt reduction is funded credit; existing dust forgiveness may additionally clear a small remainder. Refresh actual debt.
- `reconcile_three_usd_repayment(operation_id:nat64,block_index:nat)`: owner UPDATE verifying an exact positive receipt. It submits no transfer.

## Accounting and wallet limits

3USD uses eight decimals. Production pool/ledger: `fohh4-yyaaa-aaaap-qtkpa-cai`; backend spender: `tfesu-vyaaa-aaaap-qrd7a-cai`. Runtime payment authority resolves current configuration and the signed ledger, not a hard-coded destination.

For virtual price P scaled by 1e18, raw LP maximum M and accrued debt D in icUSD e8s: credit = min(D,floor(M*P/1e18)); actual payment = ceil(credit*1e18/P), never above M. Only zero ledger fees are supported; no borrower protocol surcharge. Minimum partial credit follows existing repayment policy; a small full repayment is allowed. Full repayment leaves the vault and collateral intact. No liquidation, seizure, LP redemption or automatic conversion occurs.

The UI uses actual raw wallet LP balance, exact approval to the quoted ledger/backend spender, and a bounded interest buffer for MAX. It displays actual LP payment separately from icUSD credit. Ellis uses a 1% minimum-credit tolerance; execution caps that minimum by remaining debt and revalues against the replicated pool status. Quotes are not executable credentials.

Exact accrual and ICRC-2 tuple are persisted before transfer. The journal excludes conflicting vault operations across snapshots/event recovery. Retry keeps the original timestamp/memo and never allocates another identity. Direct ICRC-3 proof binds original ledger, owner, spender, default destination, amount, zero fee, memo and time. Wide, unavailable, archived-only or uncertain receipts remain held for reconciliation. A missing response is not failure. Completed backing and uncertain incoming LP are excluded from SP refund liquidity; per-ledger backing survives replacement of the latest owner receipt. Existing interest and dust rules apply; interest jobs reserve their tuples before their first external await.

## Evidence and holds

Final focused backend suite: 75 passed. Accounting/retry review passed after the journaled-interest fix; generated bindings and both production builds are frozen. Frontend: 71 focused tests passed; full check retains the same 34 errors / 67 warnings, zero introduced. Rob approved the [combined deployment packet](../operations/three-usd-repayment-deployment-20261129.md); the exact backend and frontend are now deployed and read back. The [November 30 live result](../operations/three-usd-repayment-live-result-20261130.md) binds actual backup/install/publication receipts, preservation comparisons, anonymous live quote and independently served bytes. R3USD-01/02 are deployed/read back; customer consent and funded repayment remain unverified. No merge, operator-funded payment, backend rollback, bot/SP resumption or unrelated financial change was performed. No live-board publication or customer success is claimed.
