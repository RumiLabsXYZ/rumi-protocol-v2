# ckStable Max release preparation — allocation required

The narrow frontend correction is source-tested and pushed. **A production publication decision is not ready:** no new build has run, so a new artifact hash and exact asset delta do not exist. The remaining concrete dependency is a fresh bounded LOCAL allocation. Keep publication, wallet actions, private inquiries and repeat suites held.

This follows Merritt's instruction to finish permitted release preparation, reuse the 91 tests, coordinate a normal build slot if covered, and identify a real allocation/authority boundary. No new production or customer-transaction approval is requested here.

## Frozen source and build request

Build source is `fb8fd989e60e2bcf9198d0ad07c58d742d028e6d`; implementation is `2ae94c81bd524b87fff6dc55aca8b6b7cf258d52`. Both descend directly from served source `3f637be76d28a97996b497071ed5231ac72eee93`. The only runtime changes are `VaultCard.svelte` and `repayLimits.ts`; the other four implementation files are focused tests. This preparation adds evidence only. Backend, declarations, dependencies, scripts and existing frontend features are preserved.

[Unissued build request](evidence/ckstable-release-preparation-20261204/PREPARED-BUILD-REQUEST.json) SHA256 `1c4c309e1d170fd19ab6d0f267f9628a9a256bf1549bbb5649d25310ee6b3175`.

[Unchanged prior build runner](evidence/ckstable-release-preparation-20261204/run-allocated-build.py) SHA256 `52add2cff2e1ad014767db8dd1fa78b52bd1c79a582b601eecb460debd5d1b85`. It refuses execution while the request is `PREPARED_NOT_ISSUED`, and refuses consumed/expired or mismatched source/runner pins. A future scheduler must issue a fresh one-use allocation and start deadline; this is not a grant.

The proposed execution is exactly one `npm run build --workspace=src/vault_frontend`, including existing auth-asset/discovery postbuild checks, with Node `v24.13.1`, npm `11.8.0`, `DFX_NETWORK=ic`, `NODE_ENV=production`, `GOMAXPROCS=1` and offline npm. Limits: 900 seconds including 60 seconds for closure, 6 GiB owned RSS, 4 GiB physical growth, 4 MiB log, 20 GiB free-space floor. No dependency install, backend build, new worker, CI, test replay, upload or wallet action.

[Read-only preflight](evidence/ckstable-release-preparation-20261204/build-preflight.json) passed with the source exactly pinned and tracked-clean, `59_231_801_344` free bytes and **no child started**. The 91 passing tests and unchanged-baseline typecheck comparison are [retained from the completed source task](ckstable-repay-max-fix-20261204.md). No tests or typecheck were repeated in this preparation tranche. The build checkout is reserved for the frozen source; evidence-only branch commits must not be substituted for the request's exact HEAD.

## Current public baseline and rollback

An anonymous double inventory read completed at `2026-12-04T11:14:37.148Z` and matched exactly: **2,476 asset keys / 4,609 encodings**. Target is only frontend asset canister `tcfua-yaaaa-aaaap-qrd7q-cai` on `ic`. Certified module hash is `04e565b3425fe7510ee16b02adcfe3f01abc9a2725c82a21cb08969241debd62`; controllers were captured without change. Served version is `1796279139384`; served entry SHA256 is `368b4e5277b6f51b6f85bcb2d52f330cda9ef1b165345b5049393c1189cd70d7`, still matching the retained served artifact examined by the source task.

[Baseline summary](evidence/ckstable-release-preparation-20261204/baseline-summary.json); [lossless complete inventory](evidence/ckstable-release-preparation-20261204/inventory-before.json.gz). Decompressed JSON SHA256: `ae86ce3fa00e0b8d32aed3196d5c43eb626f1d498441e9afb1f03efd826f048b`; gzip SHA256: `b8c1c0d77748c6cf1f141a6c9640d4106f5dd29d5ce7eea1c891a0b949dd48f4`.

All six current identity/br/gzip encodings of `/index.html` and `/_app/version.json` were fetched, hash/length checked and frozen: **5,776 bytes total**. [Exact rollback payload manifest and explicit permission readback](evidence/ckstable-release-preparation-20261204/rollback-before.json). The known publisher has explicit Commit and Prepare; this is independent of controller membership. No permission mutation or local signer use occurred.

Any future approved rollback should restore only those six entry/version encodings, preserving immutable assets, properties and every unplanned encoding. No backend or asset-canister module rollback is proposed. Rollback execution is not authorized by this preparation.

## Asset delta remains pending the build

The [offline preservation planner](evidence/ckstable-release-preparation-20261204/freeze-artifact.mjs) is adapted from the completed December 2 release and syntax-checked. It imports no agent, signer or publisher and makes no remote calls. It freezes every physical build file/hash, permits only new immutable keys plus index/version activation, preserves old keys/properties/unplanned encodings, rejects unexpected changes to existing assets, protects identity/discovery files and bounds encoded chunk sizes. It has **not run** because no candidate build exists.

After a permitted build, the owner must refresh this baseline if it has changed, freeze the physical-file manifest and exact stage/entry operations, pin upload counts/bytes and rollback bodies, and push the final readable publication scope for approval. Do not claim a current asset delta, publication-ready artifact or replacement approval packet from the prepared planner alone. The intended publication scope stays frontend assets only; stage immutable assets, verify them, then activate the two entry/version keys. Delete/unset/property/permission/controller/backend changes remain excluded.

## Exact boundary and recommendation

The current shared resource record has `heavyAllowed=false`, no LOCAL allocation and no active/prospective LOCAL owner. The prior banner allocation is consumed and its release complete. Available disk space and preparation authority do not grant an allocation. [Admission observation](evidence/ckstable-release-preparation-20261204/resource-admission-observation.json).

Cody remains the existing scheduler. The chat messaging tool requires direct human authorization for the destination and scope; receipt of Merritt's delegation alone does not authorize sending Cody private source/build details. The direct Adrian–Cody consent retained in this chat covers Vault 208, so it has not been extended to this ckStable request. **No new Cody message was sent and no automatic-review denial occurred in this tranche.** The original owner should verify applicable direct Adrian–Cody coordination coverage or obtain one bounded consent for this pinned request centrally. No alternate sender or route is proposed.

Recommendation: resolve that scheduler handoff/admission, issue one fresh LOCAL allocation for the exact request, run the one build, and complete the final asset/rollback packet. Keep the existing 91-test evidence. No production approval question is appropriate until those actual artifact identities and operation counts exist.

All permitted preparation above is durable on the working branch. [Machine-readable state](evidence/ckstable-release-preparation-20261204/preparation-summary.json); [complete evidence hash index](evidence/ckstable-release-preparation-20261204/evidence-index.json), SHA256 `3b3ff3d08d53111e11055c27113775112f3ef48302531200b8a30a488c69d939`.

Session inventory showed 6% free. Guarded cleanup completed with zero eligible worktrees and zero removals. No source/runtime changes, production build, publication, wallet action, private inquiry or repeat suite occurred during this preparation.
