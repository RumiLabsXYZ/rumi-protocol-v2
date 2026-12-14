# Vault 175 targeted recovery preparation — December 13, 2026

> Historical preparation record: the [approved diagnostic deployment and one private lookup completed](vault175-diagnostic-live-result-20261213.md). The [current source/test reconciliation proposal](vault175-pool-fence-proposal-20261213.md) supersedes the installation/identity status below. Financial execution and the new fence build remain held.


> Update: the source-matched bot Wasm is now built and independently verified. See the [exact diagnostic release proposal](vault175-diagnostic-release-20261213.md); installation and financial actions remain held.

**There is no proven personal-payment amount or destination yet.** A direct transfer would not release the held claim. The narrow operator diagnostic is implemented and passes three focused tests plus the canonical bot Candid-export check. It is not installed, and this is not an installation-ready packet. No financial transition, permission, processing pause or claim has been changed.

This serves Rob and the borrower waiting to regain manual access to vault 175. The existing failed swap claim blocks that flow, while the original temporary private receipt copy is unavailable. The smallest current change reads the exact saved claim/payment identity for only vault 175, without repeating the consumed all-claims query. The assumption is that the original journal still exists. If the query eventually returns no row, that means no stored row in those two maps; it does not establish settlement or permit a force-clear.

## Scope and source

The single new endpoint is `get_vault175_recovery_diagnostic()` with no arguments. It rejects anonymous, wrong and unconfigured admins before map inspection, uses only key 175 in `pending_claims` and `pending_payments`, and rejects an inconsistent row/key binding. The success record contains the fixed vault ID and the existing optional claim and payment journal types. These include the stored memo/generation/amount/receipt references needed for exact recovery; they are private admin data. Other customer rows are neither scanned nor cloned. Optional missing values remain missing.

The method is synchronous and read-only: no external call, state serialization/migration, mutation, allowance change, payment, retry or clearance. It uses the existing configured bot admin; it creates no role or new access grant. A result is journal evidence, not a ledger settlement proof. The full response must stay in durable ignored operator custody, with only the specifically authorized incident findings shared.

Rust source pin: `368912a875f2b39af6555e5e30583bae5f42420b`; bot tree `c77c14fe083509fd43b5b7005ab7408324e6b2a1`. The only changed bot source files are `src/liquidation_bot/src/recovery_diagnostic.rs` and the query/module wrapper in `src/liquidation_bot/src/lib.rs`. The existing test-only exporter now accepts `RUMI_REGEN_BOT_DID_PATH`, so generation writes privately instead of changing frozen source during validation.

The base bot tree `f8aab244318773e3605ccf2e53e3d4552decadc9` is byte-identical in the retained incident source and current origin/main bot source. A fresh certified public read_state, verified against the agent's pinned mainnet root and normal time checks, observed unchanged deployed bot module `941cd13a3d4024349844d888a8aa1452483aa5dc49cc5599605c7a2fccbab17a`. This binds the current module to the retained incident observation; it is not a new reproduction of the old artifact. The tested preparation branch also preserves the previously tested backend 215 diagnostic, but that ancestry is not authority to install the backend or unrelated code. Any proposed bot deployment targets only `nygob-3qaaa-aaaap-qttcq-cai` and needs a separately frozen bot artifact and explicit installation approval.

## Actual validation

The single bounded native run passed: three focused tests (admin denial; exact target/private-field preservation/Candid roundtrip/no mutation/unknowns; inconsistent target binding), then one existing canonical Rust Candid-export test. Both exits were 0. The run took 241.95 seconds, peak owned RSS 2,441,560,064 bytes and owned physical growth 1,740,697,600 bytes, within the agreed bounds. Exact runner-owned groups 48097 and 53368 were independently confirmed absent after completion. Cody independently verified the native results and exact process closure, then released LOCAL. No backend 215 tests or broad suite were repeated.

Actual native export SHA256: `864ddf15c0036b10121fa95aba1dd7676503d9d191daed78b6874422ec70e031`. Official didc checks establish old-service compatibility and strict structural equality of all 37 existing methods. The only added method is the new query. Canonical bot DID text matches the actual Rust export, preserving the normal bot export-equality test; official JS/TypeScript bindings were generated together. No hand-merged bindings, dependency changes, production Wasm, installation or live private diagnostic query occurred. `git diff --check` flags one generated blank comment line (`// `) in each identical DID copy. This is formatting emitted by the canonical Rust exporter, not a wire or runtime defect; the exact exported text is preserved. No such enforced check appears in the checked-in scripts examined here; the formatting note remains disclosed for later PR checks. A formatting-only exporter change and another native run are deferred under the demo-first policy.

[Native result](evidence/vault175-targeted-preparation-20261213/native-validation.json), [interface evidence](evidence/vault175-targeted-preparation-20261213/interface-evidence.json), [public readbacks](evidence/vault175-targeted-preparation-20261213/public-readbacks.json), [authority and holds](evidence/vault175-targeted-preparation-20261213/authority-status.json). Raw private account pages and operator records are excluded from Git.

## What a personal payment would need to accomplish

The earlier 1.306391 ckUSDC figure is historical debt coverage plus the observed fee, not a verified current net shortfall. `process::shortfall_residual` requires the original short-payment receipt; it does not treat an absent receipt as zero credit. The no-dispatch funding branch instead requires the saved `PaymentShortfall` identity and unique `TransferFailed` history match. The retained ambiguous-swap case has not been shown to satisfy either path.

The backend proof path verifies the registered bot as sender, backend as receiver, pinned ledger, original claim generation/memo, amount and created-at-time before changing debt. A direct personal transfer to the backend would have the wrong sender. A donation into the bot's shared account would increase its balance without assigning a claim allocation or crediting debt. Accordingly, no personal payment instruction is issued.

After obtaining the exact saved tuple, the proposal must identify any already verified credit, the exact remaining net amount and separate live fee, the authorized source allocation, and the bot-generated transfer/receipt that the backend will accept. If those facts cannot be established, the net shortfall stays unavailable, not zero and not the earlier estimate.

## Practical recovery boundary discovered

An anonymous, read-only ICP allowance lookup for the bot default account and incident pool returned a positive allowance of 18,446,744,064,230,413,389 raw units with no expiry at 21:41:25UTC on December 13. The prior synced account histories showing no swap transfer do not remove that spend permission. The allowance value is a permission limit, not a token balance.

A possible bounded recovery can first revoke that allowance while processing remains paused, then inspect exact post-fence ledger/pool evidence before returning collateral or authorizing a generation-bound debt payment. ICRC-2 approval resets the spender allowance; a transfer-from requires sufficient allowance at execution. Reapproval must remain blocked until the old pool attempt is terminal, or it could revive the old spend path. [ICRC-2 specification](https://github.com/dfinity/ICRC-1/blob/main/standards/ICRC-2/README.md).

That is a proposed recovery design, not an executed or completed financial contract. It still needs the saved vault 175 identity, exact fee/allocation accounting, original-attempt reconciliation and a reviewable execution packet. No revocation, return, funding, new swap or clearance has been made. The diagnostic alone does not unblock manual liquidation.

## Vault 215 and remaining decisions

Ellis owns the existing scoped Stability Pool investigation; Adrian has not duplicated it. Automatic approval review rejected Ellis's detailed production-request handoff to Adrian because it said the approval did not explicitly name that cross-chat disclosure. The rejected payload is not used or relayed here. Merritt has only the control gate and stated reason to handle any exact sharing decision centrally. No private 215 production fields are included in this report.

The existing 215 diagnostic's 4+1 native/interface proof remains valid for its tested source. Whether it is needed, and how its minimal delta must be composed onto the then-current verified backend lineage, remain separate from this 175 bot query. Do not install the old broad branch as a current backend release.

Next: finish the source-matched bot artifact and exact read-only diagnostic-install scope if that is the selected recovery path, then obtain the separately approved targeted read. Use its result to prepare the actual return/cancel or funded-credit procedure. Installation and all financial operations remain held. No additional full-suite campaign, speculative audit or new team is proposed.

Artifact composition: the separate bot artifact branch starts at retained root `43056c653a78f711588a01324a0e2857484c8379` and restores only the six byte-identical tested/generated bot files. Backend dependency tree `9b262a85f7b721b6b70a10e0e8b2345451b446c8`, Stability Pool and frontend production source remain at that baseline. The backend 215 diagnostic is excluded. [Exact composition proof](evidence/vault175-targeted-preparation-20261213/artifact-source-composition.json). Native query tests are reused for their unchanged bot bytes; any eventual Wasm binds this exact artifact composition separately.
