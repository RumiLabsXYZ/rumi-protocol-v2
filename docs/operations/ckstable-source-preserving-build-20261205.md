# ckStable Max one-build preparation — served source preserved

Rob's December 5 original reply `01a249ad-7cb8-77c3-9f90-7643b36a71ef` (“approved on both”) is recorded as approval of the named coordination work. It has not been reclassified as unanswered. **No build has started and no fresh grant has been received.** The attempted private handoff to Cody was rejected by automatic approval review; the exact disclosure remains held rather than being relayed through another sender or tool.

## Current source and preservation

The served frontend changed while the original request was waiting. Its current build source is `3c0f4876df7556c68cbd3d1f0c827775f999635c`, version `1796448370733`, with the swap price-impact correction. Building the old `fb8fd989` input would omit that served feature.

The corrected one-build source is **`5e584df53687f444facbcf556bc5be1a2d9a7c13`**, tree `bd374ff53294ab3d72fac38f3e88ef770e57a156`, on the existing `codex/ckstable-repay-max-20261204` branch. Six files from the served swap source were copied byte-for-byte, with no new swap behavior. All six ckStable implementation/test files remain byte-identical to tested `2ae94c81`; the existing **91 passing tests are reused**, not rerun. The complete difference from the served build inputs is those six ckStable files. Backend, declarations, scripts, dependencies, auth/discovery and other frontend features are unchanged. [Source proof](evidence/ckstable-build-20261205/source-preservation.json).

Fresh public HTTP root/version and both corrected swap bundles match the retained release artifact. All **272 base identity files** from that artifact match the fresh full asset inventory. This check does not claim each physical compressed build file was independently published; unchanged old compressed encodings remain preserved by the asset plan. [HTTP proof](evidence/ckstable-build-20261205/public-served-bindings.json), [identity binding](evidence/ckstable-build-20261205/served-artifact-binding.json).

## Frozen public baseline and no-runtime readiness

Anonymous double inventory reads matched: **2,509 keys / 4,708 encodings** on existing asset canister `tcfua-yaaaa-aaaap-qrd7q-cai`. Module remains `04e565b3425fe7510ee16b02adcfe3f01abc9a2725c82a21cb08969241debd62`; controllers are captured. Entry SHA256 is `ade306c7d1ead5fbd486a7f9c771ce336545ccba26d753ca44915763d2a97c6d`. The complete inventory is preserved losslessly; decompressed JSON SHA256 is `195e987d36c21eb6a85cfd14cd0f8d7a4a801f065acdb658816299bf5db1395c`. [Baseline](evidence/ckstable-build-20261205/baseline-summary.json).

Six current entry/version rollback encodings are frozen, hash/length checked: **5,786 bytes**. Known publisher permissions were read anonymously and explicitly include Commit and Prepare; none changed. [Rollback manifest](evidence/ckstable-build-20261205/rollback-before.json).

The same accepted runner's read-only preflight passed: tracked-clean exact source, unchanged pinned Node/npm versions, `39_743_012_864` free bytes and **no child started**. [Preflight](evidence/ckstable-build-20261205/preflight.json). These are admission prerequisites, not an allocation.

## Exact private exchange requiring clarification after rejection

Recipient is existing Cody chat **`01a0eeee-d768-71b1-8090-0ca4e680e5b3`**. The intended direct Adrian–Cody exchange is limited to:

- Adrian sends the private ckStable checkout/preparation paths, exact source/tree and input hashes, unissued build request and runner hashes, and readiness/result/closure details for this one offline build.
- Cody returns one fresh serial LOCAL allocation and scheduling/closure details, after Ellis's already-approved net-position validation. No consumed allocation or alternate executor is reused.

Current request: [PREPARED-BUILD-REQUEST.json](evidence/ckstable-build-20261205/PREPARED-BUILD-REQUEST.json), SHA256 **`beb6a1d02f25dafd8ad4f78e7ada12ef2b8c88a2648408aba1e3cb507f9b44aa`**, physically retained in `/private/tmp/rumi-ckstable-release-prep-20261205`. This supersedes the old source request `1c4c309e...`, which remains preserved and unissued.

Unchanged runner SHA256: **`52add2cff2e1ad014767db8dd1fa78b52bd1c79a582b601eecb460debd5d1b85`**. It requires a fresh `ISSUED_NOT_STARTED` allocation, source/tree/file/runner pins, unconsumed prefix and start deadline. Its `--preflight-only` mode started no runtime. The source checkout is `/private/tmp/rumi-ckstable-repay-max-20261204`; prefix for a future allocation is `/private/tmp/rumi-ckstable-release-prep-20261205/build-1`.

The request remains exactly one offline `npm run build --workspace=src/vault_frontend`, including existing auth/discovery postbuild checks. It reuses warm dependencies and the 91-test result. Limits remain 900 seconds including 60 seconds closure, 6 GiB owned RSS, 4 GiB growth, 4 MiB log and a 20 GiB free-space floor. No dependency install, new worker, extra test campaign, paid fallback, CI, publication or live transaction.

[Actual handoff rejection](evidence/ckstable-build-20261205/handoff-review-rejection.json): automatic approval review said the private checkout paths, hashes, allocation/build details and source status were not covered by the trusted scope shown, which it classified as Vault 208 or a generic test exchange. No message was delivered. The original named approval was independently checked, but no clearer original private-disclosure question was established from the accessible records. No retry, relay, alternative sender or tool has been used.

The requested clarification is **explicit permission for this exact private Adrian–Cody exchange**, preserving the recorded build/coordination approval. It is not permission for more builds, publication or wallet actions. This packet is for Rob's review; it must not be used as an indirect delivery of the rejected handoff.

## What follows after a permitted fresh allocation

Run the accepted one-use runner once; inspect the native exit and owned-process closure before any new work. A failed/unknown attempt is inspected rather than replayed. On success freeze actual physical file hashes, version and manifest, and compute the exact immutable stage and index/version activation delta with the prepared offline preservation planner. Preserve every prior key/property/unplanned encoding. Recheck baseline drift before proposing publication, including any later frontend release. No current asset counts or new version are claimed before the build.

Publication and live customer transactions remain separate decisions. No upload, batch, activation, permissions, wallet or financial action occurred here. Prior frontend, XRP freeze/source and vault incident evidence remain intact. Guarded cleanup removed zero worktrees; no new worktree was created for this continuation.
