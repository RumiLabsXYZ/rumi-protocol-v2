# Swap price-impact integration and release preparation — December 4, 2026

The correction is implemented with **53 targeted passing checks**. For the retained customer quote, **251.10580216 icUSD → 250.203100 ckUSDC**, the mounted UI displays **0.01%** with no adverse warning. The receive estimate is unchanged. It is **not deployed**.

The next actionable step is one separately allocated production frontend build from the preserved served-source candidate. A narrow canonical integration branch is prepared independently. No PR, CI run, merge, production build or publication has been started by this preparation.

## Current served source

Public static reads on **December 4 at 9:12 PM Pacific** still show version `1796279139384`, entry SHA256 `368b4e5277b6f51b6f85bcb2d52f330cda9ef1b165345b5049393c1189cd70d7`. `/swap` serves that entry, and its referenced node `57.BGrn_IjX.js` matches the retained artifact, SHA256 `5f858e8c3163890e9303d0d78fb65451e7262b4e6a93ec19ef6e057af6e59a89`.

Identity derivation, connector discovery and all six observed security-header hashes match the prior release. These were static reads, not quotes or wallet operations. [Baseline evidence](evidence/swap-price-impact-preparation-20261204/served-baseline.json) binds the observations to published source `3f637be76d28a97996b497071ed5231ac72eee93` and the [existing live receipt](banner-claims-live-result-20261202.md). Its 2,476-key/4,609-encoding inventory is historical; no fresh complete inventory is claimed here.

## Two distinct source scopes

| Purpose | Prepared source | Exact scope |
| --- | --- | --- |
| Canonical integration | `codex/swap-impact-main-integration-20261204`, head `d407d103ada7a37e4be37eff42e6937ba277a796`, tree `b3f02c0c3e56bf2ecdf74195a55f4fa771e9f05d` | Six frontend files on freshly fetched main `e3374fdd02284db9c881abca4d4c93414dd8d95f`; no backend, declarations, workflow or dependency change. |
| Runtime asset candidate | `codex/swap-price-impact-20261204`, code/test pin `f4e2cc3e16e29d6988a08b5ad489c9932e70c660` | The currently served source lineage plus three runtime changes and three accompanying test files. Later preparation-document commits do not change these bytes. |

Do not open the full runtime branch as a PR against main: it carries earlier delivered history outside this patch. Do not publish a build from the narrow integration branch as a substitute: main is behind delivered 3USD repayment, vault action layout, Season 2 invitation and claims-panel source. The runtime candidate preserves them. Backend files inherited in that branch's history are not a deployment unit; only the frontend workspace is proposed for build.

The six integration files are:

- `src/vault_frontend/src/lib/components/swap/SwapInterface.svelte`
- `src/vault_frontend/src/lib/components/swap/swapPriceImpact.ts`
- `src/vault_frontend/src/lib/services/swapRouter.ts`
- `src/vault_frontend/src/lib/components/swap/SwapInterface.priceImpact.spec.ts`
- `src/vault_frontend/src/lib/components/swap/swapPriceImpact.spec.ts`
- `src/vault_frontend/src/lib/services/swapRouter.spec.ts`

The first three are runtime files. [Integration evidence](evidence/swap-price-impact-preparation-20261204/canonical-integration.json) proves all six files are identical between the prepared canonical branch and tested runtime candidate. [Preservation evidence](evidence/swap-price-impact-preparation-20261204/preservation-verification.json) records unchanged delivered components, authentication/discovery generation and asset rules. The separate unpublished net-position and manual-SP patches are not bundled.

## Result and evidence limits

The fix binds route, reference quote and destination-balance snapshot to amount/token/venue/wallet generation. It rejects reference-route fallback, uses exact output-denominated 3pool fees on both sides, and avoids tiny-quote rounding amplification. Favorable values do not trigger adverse warnings; unavailable comparisons are labelled. The swap executor, execution amounts and signing flow are unchanged. The historical tiny-router response producing 4.23% was not retained and is not claimed reconstructed.

[Validation summary](evidence/swap-price-impact-preparation-20261204/validation-summary.json): the first run passed 52 of 53 assertions. The remaining fixture checked before the final reference quote rendered. Its correction waits for the same public final value, preserving the stale-loading assertion and exact expected percentage. A fresh admitted recheck passed that case; seven siblings were intentionally filtered. Reuse 52 prior passes plus this pass, not a fabricated new full-suite run. Cody independently verified both runs and process closure; product code did not change during the fixture correction.

The checks ran on the runtime lineage, not on the newly prepared canonical branch. Six-file identity supports reuse but does not manufacture canonical CI. Opening its PR would trigger the existing `frontend-validation.yml` workflow: configuration generation, enforced recovery checks and frontend build/auth verification. These six paths do not match the backend-Wasm or pool-proof workflows. No hosted run or extra credits were initiated here.

## Authority and next decision

Merritt's current instruction authorizes release preparation, source reconciliation and a concrete next decision while explicitly holding production changes. Prior banner/claims deployment approval and completed offline-test grants do not authorize this publication or a new build allocation. Shared scheduling and all distinct communication, financial, recovery and pool holds remain intact.

**Recommendation:** advance the narrow six-file canonical integration decision and admit one served-lineage frontend build through the existing scheduler. Keep publication held until the resulting exact asset packet exists. The present blocker is the unallocated/unrun frontend build, not a failing test or a need to repeat the 53 green checks.

The prepared build command is:

```sh
npm run build --workspace=src/vault_frontend
```

Use the frozen served-lineage checkout and installed dependencies: Node `v24.13.1`, npm `11.8.0`, `DFX_NETWORK=ic`, `NODE_ENV=production`, `GOMAXPROCS=1`, offline npm. No install, tests replay, backend command or canister call is included. The proposed bounded runner retains source/native/log/resource checks, record-only SIGHUP/INT/TERM handling and owned-group closure. Bounds match prior frontend allocations: 900 seconds including 60 for closure, 20 GiB free floor, 4 GiB maximum physical growth, 6 GiB owned RSS, 4 MiB log. A prepared request is not an allocation; an empty registry or an old grant is not permission to start.

## Later publication packet — still held

After the build passes, freeze physical files, hashes, entry/version identities and the exact immutable-stage versus mutable-activation plan. Refresh the full paginated inventory, module/controllers and existing explicit Commit permission without changing them. Preserve old keys, properties and unplanned encodings, including standalone compressed keys, plus identity/domain/discovery assets. Final asset counts and operation hashes cannot be honestly supplied before the build exists.

If separately approved, publication would affect only frontend assets on `tcfua-yaaaa-aaaap-qrd7q-cai`: stage additive immutable assets while the old entry stays live, verify them, then activate only reviewed entry/version encodings. Six index/version sets are the prior release pattern, not a final count for this unbuilt candidate. Retain exact old-entry rollback bodies before approval. No deletion, property rewrite, permission/controller/module/backend/SP/3pool/bot change is included. Reconcile any changed baseline or expanded mutable scope before publication.

This preparation performs no production mutation and establishes no customer wallet consent or actual swap outcome.
