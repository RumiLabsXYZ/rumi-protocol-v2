# XRP payout preference and net position repair

Owner: Ellis, existing customer-resolution owner. Source candidate only; no production change authorized or performed in this task.

Rob wants to update or disable his XRP Stability Pool payout preference and see his net Rumi position. Both actions currently return SystemBusy; the saved-address editor also repopulates a cleared draft. The important assumption is that the common accounting guard causes the observed rejection, as the deployed entry points return SystemBusy before applying the preference. A different returned error or a remaining rejection after the guard correction changes that diagnosis. Delivery and actual customer success remain separate.

## Installed-source diagnosis

The operator readback on December 1 identifies running SP module `23c3a49226c757c633246f7bbd39afe59b05e518b947078ca5c0d90220337360`, matching the retained November 21 release: source `f72ede8195b23299c297fb24f37ac76d7d957269` plus `output/sp-liquidation-only-20261121/liquidation-only-pause.patch` in the primary checkout. The candidate explicitly retains that patch. The released frontend baseline is `c57968ba`.

Both Update and Disable reach the same global balance-mutation guard. That guard includes the in-memory liquidation lock, pending native-XRP, ordinary, chain and 3USD intents, and legacy ambiguity quarantine. The production liquidation pause also disables the recovery timers. Retained work can therefore keep preferences unavailable indefinitely.

Fresh public/operator readbacks show no pending chain absorbs, no in-flight chain auto tick, no legacy quarantine entries and zero pending/completed 3USD absorbs. The cycle balance exceeded its 3T low watermark while `healthy=false`; in this installed code that proves the pool balance-mutation guard was blocking. It does not name the remaining guard branch. The metric value65 is cumulative liquidation history, not active work. Retained controller logs span November21–25 and contain only pause messages; they do not establish the December1 intent ID. Native-XRP and ordinary pending inventories are not exposed, nor is the in-memory lock. No exact remaining branch or request ID is claimed.

Anonymous logs/status were not permitted. An initial operator attempt using the unrelated robvector identity was also rejected. After checking prior release receipts, the existing `rumi_identity` operator supplied the authorized read-only observations. No permission or identity change occurred. Private raw records remain private; sanitized observations and artifact hashes will be in the release packet.

## Correction and existing-asset invariant

A blanket guard removal is unsafe: `process_native_xrp_absorb_success_at` in the predecessor reads the live opt-in list for stablecoin debit weights, and an unburned retry rebuilds payout allocations from current preferences. Changing an address or disabling participation must never redirect an existing claim or let a depositor escape their original debit.

The candidate adds an optional membership snapshot to native-XRP intents. New intents capture it at admission. Legacy intents capture it synchronously before their first future-preference change, while their balances remain protected by the existing global guard. The snapshot includes eligible depositors whose XRP payout rounds to zero. Retried requests retain original destinations, tags, recipients, amounts and payment identity; finalization uses original membership. No burn retry, intent clearance, balance adjustment or liquidation activation is added. Active snapshot/await calculations and legacy quarantine still block preference writes. Other balance operations and collateral preferences keep the global guard.

The existing metrics interface gains separate aggregate counts for active calculation, native-XRP, ordinary and 3USD pending work. No customer identifiers or new public inventory are exposed. A subsequent approved upgrade can identify the remaining branch without asking a customer to submit a wallet action.

The frontend separates saved settings from editable drafts, binds Update/Disable to the originating owner/session, reads the saved preference back before success, and suppresses stale results. A busy error does not claim a preference change. Net position is vault equity plus SP deposit value plus directly wallet-held LP valued at the 3Pool virtual price; SP-held LP is included only in SP deposit value. Unavailable reads suppress net instead of showing a false zero. SP deposit value uses the existing SP valuation contract; this is an estimate, not a withdrawal quote.

## Verification and release boundary

Focused frontend verification passes70 tests across8 files, including four rendered XRP flows and three rendered position scenarios. A separate rendered parent-session test also passes, proving a late old-owner read cannot replace the connected owner’s data. Native regression tests and exact artifact builds remain pending the shared-host allocation. Initial rendered-test failures were a missing ResizeObserver test fixture and an obsolete source-text assertion; both were corrected. No dependencies were installed.

The eventual deployment request must pin backend and frontend artifacts, exact SP upgrade arguments, snapshot/backup plan and asset stage/entry operations. Preserve the production liquidation pause and every existing key/property/encoding. No backend protocol, 3Pool, wallet or funded operation belongs in this release.

Old-module rollback is not automatically safe after preferences change: the predecessor ignores frozen membership. After a preference edit with a retained intent, use a compatible forward correction; do not reinstall the predecessor or restore a snapshot over subsequent customer writes. A frontend rollback must preserve the new backend's historical membership handling.

Actual customer wallet consent, successful preference changes and later payout settlement remain unverified.
