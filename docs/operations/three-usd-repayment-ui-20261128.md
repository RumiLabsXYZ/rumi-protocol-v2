# 3USD borrower repayment — frontend evidence

Owner: Ellis. Backend, accounting, Candid and generated declarations: Adrian.
Baseline: `e3374fdd02284db9c881abca4d4c93414dd8d95f`.
Working branch: `codex/3usd-repayment-ui-20261128`.

## Accepted user flow

A borrower with 3USD can reduce icUSD debt without first converting manually.
The assumption is that the missing repayment rail is the blocker. Mocked delivery
evidence does not establish customer consent or an actual reduction in debt.
Reassess this assumption after the first authorized customer attempt; reconcile
an uncertain payment before retrying it.

The existing repayment selector gains 3USD. Its separate pane uses the raw
eight-decimal token balance and a replicated anonymous backend quote. It shows
quoted 3USD payment, estimated icUSD debt covered, the maximum authorized token
amount, and a 1% minimum-coverage tolerance (or remaining debt when lower).
Full repayment keeps the vault and collateral open. No liquidation method,
collateral transfer or automatic close is used.

MAX first quotes the raw spendable wallet balance, adds the larger of 0.01 LP
or 0.1% of the quoted LP payment for interest, caps at the wallet balance, and
requotes that exact token maximum. The backend caps actual payment by live debt.
The UI never substitutes the wallet's displayed USD valuation for raw 3USD.

## Signing and recovery

- The existing click-owned OISY agent serves allowance, receipt lookup and
  repayment. Wallet/session/view changes stop undispatched calls.
- Exact deployment/owner-bound operation arguments persist before approval.
  The signed request explicitly names the quoted ledger; historical requests
  retain their stored ledger for recovery after later configuration changes.
  A submitted or unknown request cannot be replaced with a fresh operation ID.
- The latest backend receipt is checked before a new payment or exact retry.
  A completed retained operation returns its result without another debit.
- Only a request marked unsubmitted may be cancelled locally. The UI explains
  that any allowance remains. Cancellation/replacement during approval stops
  repayment dispatch.
- Submitted and NeedsReconciliation receipts stay pending. The pane offers
  status inspection and, when required, verification of the exact ledger block.
  Only Completed produces confirmation; refresh failures do not invite payment
  replay or turn confirmation into failure.
- The API fails closed if persistent storage is unavailable, the quote is
  expired/mismatched, or its ledger fee is nonzero. Token approval is bounded
  to the exact maximum, using the existing expiry policy.

## Focused verification

Run in `src/vault_frontend` using the already-installed dependency tree:

```sh
node ../../node_modules/@sveltejs/kit/svelte-kit.js sync
node ../../node_modules/vitest/vitest.mjs run --config vitest.config.ts \
  src/lib/services/protocol/apiClient.repay.spec.ts \
  src/lib/components/vault/VaultCard.repayRefresh.spec.ts --maxWorkers 1
```

Result: **2 files, 64 tests passed** (30 API/service, 34 real-Svelte rendered).
This includes existing icUSD/ckStable repayment regressions and new exact LP,
quote, MAX, pending, replay, wallet-switch, cancellation and proof-recovery
coverage. `git diff --check` passed. The two reported unused VaultCard CSS
selectors are pre-existing. No dependency or lockfile changes.

The earlier copy-only repayment commit `c28c211e` is preserved as `40ca8114`.
The separate issue #372 copy branch is not bundled.

## Release boundary

These tests use mocked backend/ledger/wallet responses. Generated backend
bindings, typed integration and the one coordinated production build belong to
the composed backend/frontend candidate; they are not claimed here yet.
No CI run, merge, build artifact, publication, live wallet approval, funded
repayment, debt settlement or hold release is established by these results.

Expected deployment units for the combined feature are the protocol backend
and vault-frontend assets. Adrian's combined contract/packet pins the final
source, accounting scope, compatibility checks and exact approval request.
No 3pool/3USD ledger upgrade, Stability Pool deployment, bot change, reserve
activation, customer transaction or repayment is authorized by this source work.
