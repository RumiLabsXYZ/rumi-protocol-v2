# Vault 175 diagnostic deployment result — December 13, 2026

**The approved diagnostic release is deployed and verified. The bot is Running and processing remains paused. Vault 175’s accounting hold is not cleared; no personal payment amount or destination is established.**

Rob’s original reply `01a271ff-c3e5-7432-9407-f845fcd8e98f` approved the [exact frozen proposal](https://github.com/RumiLabsXYZ/rumi-protocol-v2/blob/bb71120e62d537bf4db7ab06bf65563b1ec3b579/docs/operations/vault175-diagnostic-release-20261213.md), SHA256 `6275822f4eeabc353c6b418999cb298af2f1bdaca1935de828f18a10d5866b93`. Adrian was the sole operator. Execution completed on December 13 Pacific time (receipts use December 14 UTC). The approval is separate from the immutable preparation manifest’s historical status.

## Actual deployment

Fresh target/operator/admin/controller/module/configuration and snapshot checks passed. The operator paused the bot, verified the pause, stopped it, created exactly one additional on-canister snapshot, upgraded the exact frozen gzip once, and started it while paused. All five previous snapshots were retained; six total remain. No snapshot was downloaded, replaced, deleted or restored. Every dispatched CLI step returned native exit 0 with no unresolved outcome. [Step receipts and hashes](evidence/vault175-diagnostic-live-20261213/step-receipt-index.json), [snapshot preservation](evidence/vault175-diagnostic-live-20261213/snapshot-preservation.json).

| Verified identity | SHA256 |
|---|---|
| Installed module / submitted gzip | `2041657c769a5db1c2baee6e969ab0f568a96d987bdabae55c72dd90b8789f57` |
| Decompressed canonical Wasm | `f3e247183fd46eb846badf0f56da7accfbb90261a0d19e4d818c32a2ddc9bae5` |
| Certified Candid | `7842cb0d79006662912bff28ed3ec2281ab7e9b0bad20d41e6ad6728fbc88ef8` |

Mainnet-root and certificate-time verification passed. Management status confirmed Running. Public history record 281 and the bot’s financial totals matched the saved pre-upgrade replies exactly; the final pause readback remained true. This verifies those observed records and totals, not complete external ledger settlement. [Operator verification](evidence/vault175-diagnostic-live-20261213/final-verification.json), [certificate evidence](evidence/vault175-diagnostic-live-20261213/installed-certificate.json).

Cody independently verified only the anonymous certified module/Candid and one public pause query at `2026-12-14T00:57:59.778Z`, all matching. He did not query the private diagnostic, read its response files or independently inspect management Running status or the financial history. [Unchanged independent proof](evidence/vault175-diagnostic-live-20261213/independent-public-only-verification.json), SHA256 `3455c144f1a3726869564389be4bb2d904ded4184730d224b0031392990289ea`.

## Recovered evidence and remaining recovery need

Exactly one admin-only `get_vault175_recovery_diagnostic()` call succeeded. Its raw reply was saved durably in private operator custody before decoding. The saved claim exists in `SwapMayHaveStarted`, with one original swap intent. Its debt, gross/net collateral and swap-input references match the retained public incident anchors. The exact saved identity is now retained privately. No collateral return tuple, payment journal or payment receipt is stored in this diagnostic response. [Sanitized findings](evidence/vault175-diagnostic-live-20261213/target175-sanitized-result.json).

These findings do not establish insolvency, a zero external settlement balance, or a personal payment obligation. The verified net shortfall remains unknown. The earlier conditional **1.306391 ckUSDC** debt-plus-fee figure is not a verified current deficit or payment instruction. The recovered phase has not been shown to satisfy the existing PaymentShortfall/no-dispatch or verified short-payment funding gates. A direct personal transfer or donation is not a proven claim-credit mechanism.

The remaining accounting work is to reconcile the original ambiguous swap and address its future-debit permission path before proposing a return/cancel or claim-bound funded payment. Any proposal must prove existing credit, the actual net shortfall, separate fee and protocol-recognized credit path. No financial action is authorized by this receipt.

## Execution boundaries and local reconciliation

Two local response adapters were corrected using saved bytes: Principal JSON normalization and the snapshot field name `snapshot_id`. The second correction followed a blocked local gate before any upgrade dispatch. There was no repeated snapshot creation, duplicate upgrade or repeated private lookup. Both original failures and their reconciliation remain in private custody. [Custody hashes and boundaries](evidence/vault175-diagnostic-live-20261213/custody-and-boundaries.json).

No allowance change, payment, funded transaction, replay, force-clear, recovery execution or unpause occurred. Backend, Stability Pool and frontend were not deployed by this operation. The bot remains paused; this does not independently establish the separate Stability Pool pause state. The denied private Vault 215 handoff remains unused and unrelayed. No collection endpoint was repeated. Raw claim generations, memos, min-output/prebalance details, snapshot identifiers, private paths and other customer records are excluded from this receipt.

The existing three focused tests, canonical export, strict 37-method compatibility proof and one source-matched build remain credited. No extra native suite or substitute build was run. This result records deployed diagnostic availability and successful private lookup, not completed customer recovery. Optional generated blank-comment whitespace cleanup remains deferred.
