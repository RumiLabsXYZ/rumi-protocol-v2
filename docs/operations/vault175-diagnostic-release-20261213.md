# Vault 175 bot diagnostic — exact release proposal, December 13, 2026

**Preparation is complete; execution is not authorized.** The proposed release adds one private operator lookup needed to prepare the actual vault 175 recovery. It does not settle debt or release the vault lock. No personal payment amount or destination is proven, and Rob should not send funds based on the earlier conditional coverage estimate.

The existing approval covered source, validation, artifact and recovery preparation. Merritt's handoff explicitly retains installation, financial, replay, clearance and unpause holds. The following is the new bounded installation/read scope for Rob's decision through Merritt.

## Proposed action

Upgrade only liquidation bot `nygob-3qaaa-aaaap-qttcq-cai` on mainnet, using existing operator `rumi_identity`, then make one admin-only `get_vault175_recovery_diagnostic()` query. The query reads only the saved key 175 claim/payment records and has no state transition or external call. Keep the full response in durable private operator custody; derive only the specifically authorized 175 findings from it. Do not invoke either collection endpoint.

The procedure includes setting this bot's processing pause true if needed, stopping it, creating one additional on-canister snapshot, upgrading the exact frozen package, starting it while paused, and verifying the new module/query. Existing snapshots stay intact. No snapshot download, replacement, deletion or restore is included. Backend, Stability Pool and frontend deployment, allowance revocation/reapproval, funding/payment, recovery retry, clearance and unpause remain held.

## Exact source and bytes

No hosted CI was run and this branch is not merged. The completed proof is source/native/interface/Wasm verification; this proposal requests no merge or main-branch deployment.

Artifact build source: `fd5c6f69a26771f9e41a663ecbe516756ecb9c15`, on `codex/vault175-diagnostic-artifact-20261213`. It starts at retained root `43056c653a78f711588a01324a0e2857484c8379`, with only the six tested/generated bot paths changed. The backend dependency stays at `9b262a85f7b721b6b70a10e0e8b2345451b446c8`; SP and frontend production source stay at that baseline. The separate backend 215 diagnostic is excluded. [Composition proof](evidence/vault175-targeted-preparation-20261213/artifact-source-composition.json).

| Frozen item | SHA256 | Bytes |
|---|---|---:|
| Canonical shrunk Wasm | `f3e247183fd46eb846badf0f56da7accfbb90261a0d19e4d818c32a2ddc9bae5` | 2,468,329 |
| Deterministic gzip submitted package | `2041657c769a5db1c2baee6e969ab0f568a96d987bdabae55c72dd90b8789f57` | 695,264 |
| Embedded/current Candid | `7842cb0d79006662912bff28ed3ec2281ab7e9b0bad20d41e6ad6728fbc88ef8` | frozen in manifest |
| Upgrade argument binary | `7df4a0c1f5847c8634347c8b49036b5908f77fa3a94b6c3a661adb2e67448add` | 128 |

The gzip has no filename or timestamp and decompresses byte-for-byte to the single successful canonical build. Its transport size fits the ingress budget. ICP accepts gzip Wasm directly; no substitute build or custom chunk uploader is proposed. [Official large-Wasm guidance](https://docs.internetcomputer.org/guides/canister-management/large-wasm/).

Use explicit `--mode upgrade`, exact frozen `--wasm` and `--args-file ... --args-format bin`; never use auto/install/reinstall, memory replacement, a proxy or an alternate identity. The argument binary is the canonical recipe's `BotInitArgs` placeholder shape. The unchanged zero-argument `post_upgrade` ignores those bytes, restores the existing config and journals, and persists `processing_paused=true` before starting the worker timer. Stable types and pre/post-upgrade hooks are unchanged; no migration is added.

[Private command-manifest fingerprint and public scope](evidence/vault175-diagnostic-release-20261213/decision-scope.json) binds the exact paths/arguments privately without publishing local custody paths. Artifact files are frozen read-only and must be rehashed immediately before use. Source/build-input drift requires a new decision; the reported evidence commit may add documentation only.

## Verified preparation and current preconditions

Three focused new bot tests plus the canonical Rust Candid-export test passed. Official bindings preserve strict wire equality for all 37 existing methods and add only the new query. The exact canonical build ran once with pinned icp 1.3.0, Rust/Cargo 1.92.0, ic-wasm 0.9.10 and resolved `@dfinity/rust@v3.2.0`, one job, owned offline target/cache. Native exit 0; 307.45 seconds; peak owned RSS 2,129,051,648 bytes; owned growth 718,831,616 bytes. RootCargo/lock, all source pins and 11 existing `.icp/data` fingerprints were unchanged.

Offline inspection confirms Wasm magic, code section 1,926,235 bytes, exact embedded Candid, every declared query/update export, the new query export and absence of a new 175 update export. The existing CDK timer executor is an internal self-caller-guarded export, not a newly exposed application method. Cody independently verified native/log/source/artifact/package hashes and exact process-group closure, then released LOCAL. No test or build replay is needed.

Current read-only observations: old bot module `941cd13a3d4024349844d888a8aa1452483aa5dc49cc5599605c7a2fccbab17a`, status Running, bot processing pause false, operator accepted by the existing admin-config query and present among the three controllers. Five snapshot metadata entries were returned; no contents were read. The observed backend and ledger configuration matches this incident's retained addresses. Refresh these bounded checks before mutation. [Preflight observations](evidence/vault175-diagnostic-release-20261213/preflight-observations.json).

The network currently allows up to 10 snapshots per canister; the observed five leave room for a new checkpoint. Require an available slot on the fresh read and create without `--replace`. Snapshots require the canister to be stopped. If capacity/access/preconditions differ, preserve all existing snapshots and report the concrete change. [Official snapshot guidance](https://docs.internetcomputer.org/guides/canister-management/snapshots/).

## Execution and verification boundary

1. Rehash the frozen package, decompressed Wasm, Candid, argument binary and private command manifest; verify the target, existing operator/controller/admin role and unchanged old module. Read current snapshot metadata. Stop before mutation if a prerequisite differs.
2. Set `set_processing_paused(true)` only if needed and require a true readback. Stop only this bot and wait for actual Stopped status.
3. Create one new on-canister snapshot. Retain its ID privately, preserve all five old snapshots, and save durable receipts. No state download or export is approved by this scope.
4. Install the exact gzip package in upgrade mode with the frozen 128-byte args. Inspect any unknown response before retrying. Start the same bot if needed; an unexpected module hash is a stop condition. Restarting the verified old module after a pre-install failure is permitted only with the previously established pause retained.
5. Require Running, the submitted package's expected module identity with its separately bound decompressed content hash, exact public Candid, and `get_processing_paused()==true`. Retain public history/stat readbacks; investigate any unexpected financial/history change rather than claiming success.
6. Query only `get_vault175_recovery_diagnostic()` once as the existing admin, save raw reply in durable private storage before decoding, and retain a hash receipt. Unknown fields stay unknown. No money or clearance follows automatically from the result.

On failure, keep the bot paused, preserve the snapshot and receipts, reconcile status/module before another action and report. Snapshot restoration or financial rollback requires a separate decision. This packet authorizes no execution by itself.

## What remains after the lookup

The existing funding function requires either a verified short-payment receipt or the saved PaymentShortfall/no-dispatch identity. The ambiguous swap has not been shown to qualify. Direct personal-to-backend transfers have the wrong registered-bot sender; donations to the shared bot balance do not allocate or credit a claim. The lookup supplies the exact original identity needed to select a recovery path; it is not itself a credit mechanism.

The live pool allowance remains positive and non-expiring. A proposed revocation fence followed by exact post-fence reconciliation may support a return/cancel or funded-credit procedure, with reapproval held until the old attempt is terminal. No allowance or monetary action is included here. The next financial proposal must state verified existing credit, exact net shortfall plus separate fee and the protocol-recognized receipt path before asking Rob to pay.

Vault 215 remains with Ellis's existing investigation. Automatic review blocked its detailed production-request handoff to Adrian because the approval did not explicitly name that cross-chat disclosure. The rejected payload is unused and unrelayed; no private 215 fields are included. Merritt owns that separate sharing decision centrally. This bot-only proposal does not assume a 215 backend deployment is needed.

[Source/native/interface preparation](vault175-targeted-recovery-preparation-20261213.md), [build result](evidence/vault175-diagnostic-release-20261213/build-result.json), [actual artifact inspection](evidence/vault175-diagnostic-release-20261213/artifact-inspection.json), [packaging](evidence/vault175-diagnostic-release-20261213/packaging.json), [argument evidence](evidence/vault175-diagnostic-release-20261213/upgrade-args-evidence.json). The harmless canonical-export blank-comment whitespace remains disclosed; no extra formatting/test campaign is a release gate.
