# Vault 215 diagnostic preparation and exact validation handoff — December 7, 2026

> Historical December 7 snapshot. The coordination request was answered by Rob on December 12, and the four focused tests, canonical Candid test and generated-interface checks passed. See the [current two-vault evidence update](vault175-215-evidence-update-20261212.md). Original request and denial receipts below are preserved; no installation or recovery execution is authorized.

**Source preparation is implemented; native tests and Candid generation have not run. This is not an installation-ready release packet.** Rob directly authorized local vault-215 read-only diagnostic preparation and one separately scoped protected bot read for vault 175 in original message `01a2543a-225c-71c1-b529-5bfa9ceaa28b`. No install, recovery execution, payment or retry is authorized.

## Why this small query

This serves the operator and the borrower blocked by vault 215's unresolved Stability Pool journal. Existing status queries require the missing exact request ID; the backend status also requires the registered SP canister caller. The backend already has the record that causes the guard to reject manual operations. The assumption is that reading only that stored record's references will identify the right operation without replaying it. If no matching record remains, an empty result means only that this journal map currently has no retained vault-215 entry; it does not establish external settlement or overall manual eligibility.

The proposed query is `get_vault215_sp_liquidation_diagnostic()` with **no caller-supplied vault or request ID**. It is pinned to 215 and authenticates against the existing configured non-anonymous `state.developer_principal`. No new role, controller or permission is introduced. It returns only matching stored journal references, including any terminal rows:

- original request ID and stored SP caller;
- phase projected to the existing phase enum, without private free-form error text;
- payment ledger and optional recorded payment block index;
- optional payout operation ID, payout ledger and payout block index.

There are no amounts, balances, source/destination accounts, memos, timestamps, quotes or other vault rows in this projection. Existing unknown optional references remain `None`, not invented zeros. The existing global 2,048-row admission cap bounds the read; an over-cap map returns an error instead of truncating. The method contains no await, external call, state mutation, timer, transition, cancellation or retry. Existing SP-caller status and all financial gates remain unchanged.

## Exact source, preservation and current verification

Working branch: `codex/vault215-read-diagnostic-20261207`. Rust implementation source: **`9a3bebf70f7c9e712fa190902ae4b9292bfc9cc5`**, backend tree **`cc08f858454fe82fa574aa573f61df4414558c0b`**. It is based on preserved root `43056c653a78f711588a01324a0e2857484c8379`, whose backend tree `9b262a85f7b721b6b70a10e0e8b2345451b446c8` is the retained installed lineage. Main's backend tree differs, so no unrelated main-only code was imported. This is a source/retained-record binding, not a new live module read.

Only two production Rust files changed: the query wrapper in `src/rumi_protocol_backend/src/main.rs`, and the minimal projection/helper plus four focused tests in `src/rumi_protocol_backend/src/sp_liquidation.rs`. Stable structs, migrations, Cargo manifests/lock, financial entrypoints, frontend and deployment configuration are untouched. Do not merge the entire served-lineage branch into lagging main; any later canonical integration must preserve current deployed backend behavior separately.

`git diff --check` passed. Only the added fragments were formatted with rustfmt, preserving unrelated legacy formatting. The four written tests cover:

1. Anonymous, wrong-operator and unconfigured-operator denial.
2. Vault filtering, exact known/unknown references, terminal rows, deterministic results, Candid value roundtrip and unchanged input journals.
3. Omission of private memo/error text and an empty collection.
4. Rejection of over-cap state without truncation.

**None has executed yet; no compiler or test producer was started.** Existing generated Candid/declarations are intentionally still the baseline. After a permitted normal allocation, export from the real Rust through the existing canonical `check_candid_interface_compatibility` test using `RUMI_REGEN_DID_PATH`, then use the existing additive interface projector for exactly this one query and official `didc` bindings. Do not hand-invent generated interfaces or add unrelated source-only methods. Check old service compatibility and update the canonical backend DID and its three generated copies together. Current tool observations: Rust/Cargo 1.92.0, didc 0.4.0. No production Wasm was built or selected, and no release/installation approval is requested by this packet.

[Machine-readable status](evidence/vault215-diagnostic-preparation-20261207/preparation-status.json), [exact unissued validation request](evidence/vault215-diagnostic-preparation-20261207/PREPARED-VALIDATION-REQUEST.json).

## The actual boundary: private vault-215 validation coordination

Automatic approval review rejected the direct handoff to existing resource coordinator **Cody, chat `01a0eeee-d768-71b1-8090-0ca4e680e5b3`**. It said Rob's vault-read/local-preparation approval did not explicitly cover sending this private source/allocation payload to that destination. Nothing was delivered, and no alternative sender, relay, executor or route was used. [Exact rejection](evidence/vault215-diagnostic-preparation-20261207/cody-handoff-rejection.json).

Automatic review then rejected the expanded preparation report to **Merritt, chat `01a1a48c-240e-77f0-8205-91e3120e76c0`**, because the earlier findings-sharing approval did not cover this new private validation payload. That detailed message was also not delivered. A control-only denial/status notice was delivered without the rejected payload. [Second actual rejection](evidence/vault215-diagnostic-preparation-20261207/merritt-preparation-handoff-rejection.json).

The one next narrow decision is permission for **Adrian's vault-215-only coordination with both existing recipients**: send Cody the private source/build/cache/resource paths, source/tree/input/request/runner hashes, API/validation scope, preflight/readiness/results/closure and receive one fresh bounded LOCAL allocation for the already-authorized diagnostic validation; send Merritt the review packet and the same bounded source/resource/validation details and recommended next decisions. Cody may return his normal warm target, runner and allocation identities. This includes only the four focused native tests, real-Rust Candid export and official bindings under the stated limits. **No vault-175 raw collection, redacted row, generation, memo or other private excerpt is included.** Existing vault-read/local-preparation approvals are not being asked again.

This packet is for Rob's review of that exact coordination permission. It must not be relayed to either rejected recipient as a substitute for permission. No alternate sender, executor or route is authorized by this packet.

Exact prepared request SHA256: **`740725b7ad33665b8121005c6580689c206094630d124833f77e89f0c858e636`**. Private checkout: `/Users/robertripley/.codex/worktrees/rumi-vault215-diagnostic-20261207/rumi-protocol-v2`. Private preparation directory: `/private/tmp/rumi-liquidation-175-215-diagnosis-20261204/vault215-diagnostic-prep-20261207`. No runner or allocation has been issued; the request asks for the established normal monitor and a warm target, without installing dependencies or deleting caches.

The proposed bounded runtime is four filtered library tests and the existing single native Candid export check, offline/locked Cargo with one worker. Requested limits: 1,200 seconds including closure, 20 GiB free floor, 4 GiB physical growth, 6 GiB owned RSS. Cody may supply the normal stricter bounds. The future real allocation/source/runner pins, one-use start marker and closure must be checked before any producer. This does not authorize an extra full suite, Wasm build, hosted CI, new team, paid fallback, permission change, installation, canister operation, repayment or movement of funds. Unknown attempts are inspected before any retry.

## Vault 175 is a separate completed evidence-read outcome

The sole approved protected query completed once using the existing operator identity accepted by the endpoint. Its full response remains privately held by the operator; only the redacted vault-175 row was isolated for Adrian. That row matches the existing public record-281 swap-intent anchor. No other row, private generation, memo or full private response is included in this branch or packet.

The retained evidence still has no positive ICP-input and ckUSDC-output settlement receipts matched to that intent. The read establishes the journal/intent anchor, not external swap settlement or a recovery transition. The one-query authority is consumed; no second protected query, ledger/pool retrieval, payment-journal read, replay or financial action occurred. Additional settlement evidence access and eventual recovery remain separate decisions. Do not reopen the unknown historical-holder request as a substitute for those specific evidence needs.

Session inventory reported 3% free. Required guarded cleanup removed **zero** eligible worktrees (87 blocked); no historical or other owner's artifacts were reclaimed. One isolated ~49 MB tracked-source checkout was created for this code-writing task. Its optional checkout/commit Graphify hooks were not treated as validation producers; scoped checks changed no unrelated processes. No source work was done in the dirty primary checkout.
