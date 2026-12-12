# Vault 175 and Vault 215 — December 12 evidence update

This continues the existing two-vault case. The December 12 human approval permits Adrian, Cody and Merritt to exchange the necessary technical details, complete the bounded diagnostic validation and obtain scoped read-only settlement evidence. It does not permit production changes, money movement, liquidation retries or changing holds. The earlier automatic-review rejections remain historical evidence; approval and actual execution are recorded separately.

## Vault 175: no observed swap ledger legs; recovery remains held

Fresh public record 281 still reports `ConfirmFailed` for vault 175. Its historical debt cover is 129,639,012 icUSD e8 (1.29639012 icUSD); claimed gross collateral is 77,981,928 ICP e8. The failed call requested 74,437,295 ICP e8. The trap itself is not proof of no effect.

The independently ledger-identified indexes reported exactly the observed ledger chain lengths: ICP 41,060,687 blocks and ckUSDC 833,867 blocks. Bounded account pages and subsequent one-row readbacks after those tip checks agree that the bot's latest ICP transaction is block 40,848,628 and its latest ckUSDC transaction predates the December 3 incident. There is no observed outgoing bot ICP transfer after the incoming collateral, and no observed bot ckUSDC receipt or payment since the incident through those observed indexed heights.

The ICP ledger advertised archive `q3fc5-haaaa-aaaaa-aaahq-cai` for block 40,848,628. Its one-block reply matches the index: backend default account to bot default account, 77,971,928 e8 net, 10,000 e8 fee, no spender; memo and created-at-time agree between archive and index. The gross/net amount and timing are consistent with the public claim. This does not reconstruct the missing private claim generation.

The pool's metadata identifies native ICP as token0 and ckUSDC as token1. The bot's two unused balances are both zero. The retained interface's owner-filtered transaction method is not installed (IC0536); that failed query was not retried as an update or replaced with a broad transaction collection. Public installed metadata has no exact owner/intent swap-status query. No pool queue/finality proof was obtained.

These observations support that the incoming ICP has not left the bot account. They do not prove that the pool has no queued work or cannot later dispatch under a retained allowance, and they do not release collateral or authorize spending from a shared wallet. No swap output is attributable to this claim from the observed ledger records.

At the observed ckUSDC fee of 10,000 e6 (0.01 ckUSDC), rounding the historical debt upward to six decimals gives 1,296,391 e6 net plus 10,000 e6 fee: **1.306391 ckUSDC total**. This is a conditional coverage calculation, not an executable quote or authorization. The retained bot source's generic no-dispatch funding path requires a `PaymentShortfall` claim and a uniquely matched `TransferFailed` zero-payment history row; the retained ambiguous-swap/`ConfirmFailed` case does not satisfy those gates. No funding, swap replay, return, cancellation or force-clear call was made.

The original operator-only private collection files are absent from the formerly recorded temporary custody path. A bounded lookup found no retained copy; cause and recoverability are unknown. The all-claims read was not repeated. Missing generation, memo, saved minimum-output, attempt timestamp and prior balance prevent a fresh exact claim/intent binding. New raw receipts are in durable Git-ignored private storage with directory 0700/file 0600 modes, not in the public evidence tree.

Recommended next step: recover the already-held original claim excerpt from the operator's durable backup, and obtain an exact pool-attempt terminal/no-future-dispatch proof through its authorized operator. Then prepare a narrowly bound recovery using the original generation and immutable intent, rather than applying the generic shortfall endpoint. If no original excerpt exists, identify a new per-vault diagnostic scope explicitly; do not silently repeat the consumed all-claims read. All financial execution remains a separate decision.

## Vault 215: focused tests and bindings passed; not installed

Installed public backend Candid was read on December 12. It does not contain `get_vault215_sp_liquidation_diagnostic`. Its existing `stability_pool_liquidation_status(blob)` requires the configured Stability Pool caller and the original request ID, according to the preserved source. No caller impersonation, retry or substitute update was used.

The existing diagnostic source at `9a3bebf70f7c9e712fa190902ae4b9292bfc9cc5` remains unchanged: one no-argument query, configured-operator authentication before projection, vault 215 only rows, a hard existing journal bound, and only stored request/caller/phase/payment/payout references. No stable state, amount, memo, accounts, error text, financial gate or settlement behavior is changed. The packet at `259feb00cf6d9992473963b66ef471dce0ef270d` differs from this source only in documentation.

The single fresh allocation completed in 327.10 seconds: all four focused host tests passed, followed by the canonical native Candid-export compatibility test. Both native exits were zero. Peak owned RSS was 2,915,893,248 bytes; owned physical growth was 2,258,370,560 bytes; minimum free space was 67,995,111,424 bytes. Both exact runner-created process groups were independently confirmed absent after native completion. Cody independently verified the native logs, hashes and process closure, then released LOCAL. No other process arguments were collected by the corrected runner. The initially submitted monitor was held unstarted for host-wide census/shared-target corrections; its historical preflight is retained separately.

The actual Rust export SHA256 is `03412e01072e5a93b66a7e69795aa9ba89677482722017517d51510fb4423ee0`. The existing interface projector added exactly `get_vault215_sp_liquidation_diagnostic`, preserved all 436 existing published method declarations, removed none, and introduced no intentional drift. Official didc 0.4.0 passed old-service compatibility and strict structural equality of the new query graph against the real Rust export, then generated the JS/TypeScript bindings. The canonical backend DID and three declaration files were updated together. No production Wasm, installation or live diagnostic query was performed. This is source/native/interface verification, not installation readiness or a resolved customer incident.

[Native result](evidence/vault215-diagnostic-validation-20261212/native-validation.json), [interface evidence](evidence/vault215-diagnostic-validation-20261212/interface-evidence.json), [public settlement observations and raw receipt hashes](evidence/vault215-diagnostic-validation-20261212/vault175-public-observations.json), [answered authority status](evidence/vault215-diagnostic-validation-20261212/authority-status.json). Raw account pages and private operator material are excluded from Git.

## Remaining closure boundaries

175: exact original private claim identity and terminal pool-attempt evidence remain unavailable; no existing generic recovery endpoint was established as applicable. The dollar calculation above is conditional.

215: focused tests/export/bindings passed; this does not reveal the live request ID because the diagnostic is not installed. A separately reviewed source/artifact/installation scope or delivery of the already-held original request/phase is required before a live operator diagnostic can be obtained.

Liquidation and money-movement holds remain unchanged. Delivery evidence is distinct from actual debt settlement or borrower impact.

Proposed durable lesson for the existing persona/catalog owner: retain private incident receipts in durable ignored custody before a handoff and treat temporary paths as disposable copies; preserve an immutable hash index and a redacted case anchor. This is a proposed instruction improvement, not an added release gate.
