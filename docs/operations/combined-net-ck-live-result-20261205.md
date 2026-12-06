# Net position + ckStable Max — combined live release, December 5, 2026

**Both fixes are merged and live**, together at frontend version **`1796535006608`**. Entry activation completed December 5 at 9:46 PM Pacific; all final preservation, body, route and feature-dependency checks passed. No rollback was needed.

Connected users now receive the Net position display in the shared collapsed subheader, with the expanded vault equity + Stability Pool + directly wallet-held 3USD breakdown and pool-only support. ckUSDC/ckUSDT repayment Max uses exact six-decimal raw-unit arithmetic, reserves approval and transfer fees plus protocol surcharge, and waits for a valid fee before enabling stable repayment. Publication is proven; a particular user's displayed live balance, wallet approval, successful repayment and debt reduction were not exercised by this release.

## Direct authority and source preservation

Rob's original Cody instruction `01a249ca-f348-7e30-81d0-544fcdf4e3a3`, **“Get the net-position subheader and ckStable Max fix live.”**, was independently read. It superseded the intermediate standalone feature publication holds and the unsent net-only build handoff gate. It did not authorize wallet/repayment/fund movements or unrelated held actions.

The release uses one new combined build, not either older standalone artifact. Product build source is **`43056c653a78f711588a01324a0e2857484c8379`**, tree **`d546f9ee5b4590b102f1298c291c339bddb57426`**. It adds exactly **ten** already-validated frontend files to served source `3c0f4876`: four net-position files byte-identical to validated `e5dd0770`, plus six ckStable files byte-identical to the already-available hash-pinned `5e584df5` source. Every other tracked file is identical to the served tree, preserving swap, 3USD repayment, vault layout, Season invitation, XRP claims and authentication/discovery.

[PR #679](https://github.com/RumiLabsXYZ/rumi-protocol-v2/pull/679) merged as **`3d840391527a572b4646c8f4629803180c4458fe`** after required frontend CI passed. Its 30 frontend/interface paths also preserve previously served frontend and six generated frontend interfaces missing from main. All frontend/declaration/script/package build inputs exactly match the production source. No backend implementation, Cargo, dependency, workflow, canister configuration or permissions change was made. [Source preservation](evidence/combined-net-ck-release-20261205/source-preservation.json), [canonical integration](evidence/combined-net-ck-release-20261205/canonical-integration.json), [actual merge](evidence/combined-net-ck-release-20261205/ci-merge.json).

One private owner handoff was rejected by automatic review for missing exact payload/recipient authority. It was not retried, relayed or obtained through another route. Existing source/evidence already held in the authorized release path sufficed; the rejected private exchange was not a delivery dependency. Original denial evidence remains with its owner. [Authority/control record](evidence/combined-net-ck-release-20261205/authority.json).

## Reused checks, one new combined build and required CI

- **42 net-position focused tests** and **18 synthetic responsive observations** were reused. Their raw harness count/geometry/string-predicate failures and independent evidence-only reconciliation are retained in the [source-validation report](https://github.com/RumiLabsXYZ/rumi-protocol-v2/blob/9b0c5a38eac2ec4f431e20e44a222a299fc1600d/docs/operations/net-position-subheader-validation-20261205.md); these were not falsely relabelled wrapper passes or repeated here.
- **91 ckStable focused tests** on unchanged feature bytes were reused from the existing source evidence. No speculative audit or broad suite was added. The earlier ckStable full typecheck disclosed 34 inherited errors / 67 warnings; combined full typecheck was not rerun or claimed green.
- The one new combined offline frontend build exited **0**, with one build marker, **19.273 seconds**, peak owned RSS **2,648,227,840 bytes** and physical growth **7,614,464 bytes**. Existing auth checks and discovery generation passed. Source stayed clean. Owner and Cody independently confirmed empty PG60335, and LOCAL was released.
- Frozen artifact: **763 physical files / 11,394,789 bytes**. All hashes/sizes were checked locally and independently by Cody; all 490 paired compressed bodies decode to their identity files. Four auth/domain/discovery payloads match the prior live bytes. Manifest SHA256 **`34f3a293c564124421cc2703c9692b78e2ada1f348e0a2a4b911a7ef6b673ec6`**.
- [Frontend validation run 47613759244](https://github.com/RumiLabsXYZ/rumi-protocol-v2/actions/runs/47613759244), attempt **1**, passed its sole standard public Ubuntu frontend job: **5 files / 22 existing required regression tests**, frontend build and auth/discovery checks. Actual checkout `2d3c066471ddd69f21c2598af1a463b3397da821` has ordered parents `270fd294`, `29223172`, tree `c0c9259a94b288519eafd58778dc03c7f335de5d`. Cody independently reconciled all terminal jobs/logs and released HOSTED. No rerun or CI-output substitution occurred.

[Build closure](evidence/combined-net-ck-release-20261205/CODY-COMBINED-BUILD-CLOSURE.json), [independent frozen check](evidence/combined-net-ck-release-20261205/CODY-FROZEN-COMBINED-ARTIFACT-VERIFIED.json), [CI verification](evidence/combined-net-ck-release-20261205/ci-terminal-verification.json), [independent CI closure](evidence/combined-net-ck-release-20261205/CODY-CI-TERMINAL-AND-HOSTED-RELEASE.json), [frozen manifest](evidence/combined-net-ck-release-20261205/artifact-manifest.json).

## Actual additive publication

Target remained existing frontend canister **`tcfua-yaaaa-aaaap-qrd7q-cai`**, serving `app.rumiprotocol.com`, using the known existing publisher. Fresh full baseline, public entry/version, certified module/controllers, explicit Commit role, actual CLI identity, all frozen files and six retained old entry/version bodies were checked before admission. No permissions were granted.

Exact dispatch SHA256: **`e98c5ad6b5c59c16f8dd90ffafac437c19ac2dd19c583957680fbabb06f66b32`**.

| Phase | Actual batch | New keys | Content sets | Chunk calls | Body bytes |
| --- | --- | ---: | ---: | ---: | ---: |
| Immutable stage | `724` | 87 | 261 | 4 | 4,429,498 |
| Entry/version activation | `725` | 0 | 6 | 1 | 5,867 |
| Total | | 87 | 267 | 5 | 4,435,365 |

All **nine asset mutation calls** returned native 0 and typed replies. Separate decoding checked actual Candid input bytes, every uploaded body and real returned chunk ID against the frozen plan. All 261 staged bodies and the complete preserved old state were verified while the old entry remained active; only then were the six entry/version encodings activated. No unknown mutation, blind retry, additional content/property operation or rollback occurred. Old rollback material remains retained, six bodies /5,786bytes, unused.

[Exact dispatch](evidence/combined-net-ck-release-20261205/dispatch-manifest.json), [admission](evidence/combined-net-ck-release-20261205/admission.json), [nine actual receipts](evidence/combined-net-ck-release-20261205/actual-asset-operation-receipts.json), [actual stage input bindings](evidence/combined-net-ck-release-20261205/actual-stage-input-verification.json), [actual activation bindings](evidence/combined-net-ck-release-20261205/actual-activate-input-verification.json), [retained rollback manifest](evidence/combined-net-ck-release-20261205/rollback-entry-manifest.json).

## Live body, route, feature and preservation proof

Final inventory is **2,596 keys / 4,969 encodings**. Every one of the **2,509 prior keys**, its properties and every unplanned encoding remain intact, including standalone compressed keys and historical assets absent from this build. Zero deletes, unsets, property changes, permission changes or canister upgrades occurred. Certified module remains **`04e565b3425fe7510ee16b02adcfe3f01abc9a2725c82a21cb08969241debd62`**; controllers unchanged.

All **267 planned content-encoding bodies** matched frozen hashes/lengths. Public root/version plus **94 additional HTTP route/new-identity/protected-file checks** passed. `/vaults`, `/swap` and `/points` serve the combined entry. The feature graph binds **67 reachable identity assets** to final canister inventory, including the new referenced net-position stylesheet. Historical preservation uses complete inventory hash/length/property comparisons, not a claim that every historic asset body was refetched.

| Live identity | SHA256 |
| --- | --- |
| Entry, version `1796535006608` | `6a106a5cc9ecd7944169198c4c7b1de2be4068107da00c6b75168793fb4d29f6` |
| Net node `0.1wo9ZgKD.js` | `cdacd0989e836ff90882cf7a06851239291106ade01e19e94ff5d19a7f6bbe3c` |
| Max chunk `CG-pVYKQ.js` | `77119b0073fbc505265294a14105dbcd493904f46ab359fad852a485d7844c12` |
| Preserved swap node `57.faV87dUk.js` | `25d47c9cc19edd28fa11646f4a8fa4b0bf1d9de47c419c99849a6c26461aff91` |

The compiled net labels/breakdown, raw two-fee integer/surcharge/formatting markers and prior swap correction are reachable from the relevant served routes. Marker/byte proof does not establish a signed wallet operation or actual repayment result.

Cody independently compared public `/`, `/vaults`, `/swap`, version and both feature files byte-for-byte with this frozen artifact: **all six passed**. He separately confirmed the actual merged PR and read the typed real-ID, preservation and feature-binding receipts. Independent public proof SHA256 **`bfd86b00648eb55ab4864fe4dd2159b126cdd57b3b4a2e19e3e64d2ec1ffeabd`**. [Public readback](evidence/combined-net-ck-release-20261205/independent-public-readback.json), [full served summary](evidence/combined-net-ck-release-20261205/served-verification.json), [feature bindings](evidence/combined-net-ck-release-20261205/feature-binding-verification.json), [baseline preservation](evidence/combined-net-ck-release-20261205/baseline-and-preservation.json).

This completes the directly authorized joint **software delivery**. Real wallet balances, signing, broadcast, repayment settlement and customer debt reduction remain unexercised. All unrelated financial, pool, recovery and denied-private-exchange holds remain intact. Existing case and board closeout should use this finite receipt; live Lookout publication is not claimed here. No additional build/test/CI/publication is needed for this accepted delivery. [Complete evidence index](evidence/combined-net-ck-release-20261205/evidence-index.json).
