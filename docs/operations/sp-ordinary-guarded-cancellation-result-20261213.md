# Guarded ordinary cancellation — verified result

The single privately bound ordinary operation reached terminal cancellation through the existing guarded SP method. Its ordinary pending count changed from **one to zero**; every other reported claim-guard count is zero, public operational health is true, and the state-consistency query passed. The original global collateral-claim accounting hold is released. No customer claim or manual liquidation was submitted, so customer payout/settlement remains unverified.

This executed the previously reviewed [one-operation proposal](sp-ordinary-guarded-cancellation-proposal-20261213.md), source commit `f77187e86a7276d3abb26426d28e890d9e2c1c0f`, SHA256 `c8b7dcf977e3874dafed78c95d9bf27881036cdb4d6d9a44ec429d3c8a7acb57`, after the originating user's exact execution approval was independently read. It does not authorize another cancellation, replay, liquidation, claim or payment.

## Execution and accounting evidence

The operator reconciled the absence of a prior dispatch, refreshed the original sealed argument and exact saved identity/flags, verified current modules/interfaces and application-admin authority without changing access, and ran immediate guards again before dispatch. A durable pending-outcome receipt preceded the **one external cancellation update**. Its native exit was zero and its saved typed reply decoded to `Ok`.

The expected liquidation-result fields were `success=false`, `admitted=false`, zero stablecoin-consumption rows and zero collateral gained: cancellation succeeded without performing a liquidation. The same exact saved status then showed terminal cancellation. The backend terminal-disposition grade is the source-verified mandatory identity check inside the SP's admitted cancellation transition; no operator impersonation or direct caller-protected backend query was used. Completed-status attempted flags are a projection and were not treated as evidence of a new dispatch.

Before/after reconciliation confirmed:

- All four pool-owned stablecoin balances and aggregate stablecoin books are unchanged.
- The selected pool-owned collateral balance, existing allowance and selected vault's debt, collateral and accrued-interest amounts are unchanged.
- No approval fee or liquidation-history entry was added. Cumulative liquidations and depositor count are unchanged.
- Modules, Candid interfaces, controllers, registries, observed configuration and chain-auto configuration are unchanged.
- All **11 registered liquidation-capacity checks remain false**. Liquidations remain paused.

There was no transfer, token approval, allowance revoke, new request, liquidation replay, forced clearance, unpause, installation, permission change or snapshot action. The denied private handoff remains parked; raw identifiers, actual error text, argument bytes, receipts and customer rows remain local. This sanitized result contains no production request, vault, account, canister, ledger or transaction identifier.

## Read-only manual eligibility

The selected vault is returned by the existing public economic-candidate query. The observed collateral status is active; global freeze, liquidation freeze and the breaker flag are false. The cancellation removed the selected SP reservation through its identity-matched terminal disposition.

This is **read-only economic eligibility, not full manual transaction admission**. The candidate function uses cached prices and does not expose every hidden bot/reservation guard. A normal manual transaction still performs its current caller/lock, amount, price-refresh and payment checks. No dry-run update, manual liquidation or customer signing was performed. The liquidation pause was not lifted to obtain this observation.

## What a manual liquidator would supply

The following values reuse the already recorded public candidate at **2026-12-13 16:49:07 PST**; no extra quote, wallet or funding call was made for this section.

| Observed term | Value |
| --- | --- |
| Debt principal / recommended debt liquidation | **1.00608713 icUSD** |
| Available collateral | **0.017959199 ckSOL** |
| Cached collateral price | **$57.54800233 per SOL** |
| Gross collateral value | **$1.033516** |
| Gross collateral value above debt | **$0.027429**, about **2.74 cents**, before fees/cuts |

The cancellation itself required no token payment. A separate icUSD manual liquidation would supply the finalized debt principal through the normal protocol flow; applicable ledger/approval costs are not an all-in quoted amount here. The icUSD source path has no ckStable surcharge. For an enabled six-decimal stablecoin path, this observed debt rounds upward to **1.006088** stablecoin principal before the current configured surcharge and applicable ledger/approval fees. The live surcharge amount, full transfer fees, bonus/protocol share and exact net collateral payout were not captured by these read-only observations and must not be invented.

At this cached price there is no gross debt-versus-collateral value shortfall, but the small headroom is not a guaranteed liquidator profit. Collateral seizure is capped by available collateral, and fees/protocol deductions affect the net result. These values are not a fresh executable quote, allowance instruction, personal top-up request or payment destination. No amount for repairing a separate incident is inferred from them.

Source semantics: [manual icUSD route](https://github.com/RumiLabsXYZ/rumi-protocol-v2/blob/f77187e86a7276d3abb26426d28e890d9e2c1c0f/src/rumi_protocol_backend/src/vault.rs#L12032), [stable principal rounding](https://github.com/RumiLabsXYZ/rumi-protocol-v2/blob/f77187e86a7276d3abb26426d28e890d9e2c1c0f/src/rumi_protocol_backend/src/vault.rs#L1781), [stable manual pull](https://github.com/RumiLabsXYZ/rumi-protocol-v2/blob/f77187e86a7276d3abb26426d28e890d9e2c1c0f/src/rumi_protocol_backend/src/vault.rs#L12629), [economic-candidate limits](https://github.com/RumiLabsXYZ/rumi-protocol-v2/blob/f77187e86a7276d3abb26426d28e890d9e2c1c0f/src/rumi_protocol_backend/src/lib.rs#L2532).

## Verification grade and remaining boundary

The [sanitized verification](sp-ordinary-guarded-cancellation-result-20261213/sanitized-verification.json) records the operator's reconciled outcome, invariant comparisons and decimal calculations. Two independent source/document reviews passed the cancellation-result interpretation, reporting limits and exact decimal arithmetic. They used only the sanitized files and public source, and did not independently inspect private receipts or perform live verification. Exact private preflight/argument/reply/status hashes remain in operator custody. This is executed cancellation and observed claim-guard release, distinct from source-only review, economic quotation, manual admission and customer settlement. No raw private state or denied payload is published.

A customer claim, a manual liquidation and any other incident's recovery remain separate authorized actions with their own receipts. The operator cancellation did not automatically perform them.
