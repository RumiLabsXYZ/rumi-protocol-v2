# Swap price-impact fix — live result, December 5, 2026

**Merged and deployed.** The approved display correction is reachable from the public `/swap` route at version **`1796448370733`**. Activation completed December 5 at 1:14 PM Pacific; final served-byte verification passed. No rollback was needed.

The retained 251.10580216 icUSD quote renders **0.01%** without an adverse warning and retains **250.203100 ckUSDC** net receive in the existing real-component offline fixture. Production now serves that verified implementation. No new live quote, wallet approval or swap was performed, so this report does not claim customer transaction success or recovery of the historical reference behind 4.23%.

## Approval, source and CI

Rob's original Merritt reply `01a247fd-0b1f-7342-8ae7-bbf72ad4189e` (“both”) was independently read against the preceding exact question. It approved required-green-CI merge and publication under the [frozen packet](https://github.com/RumiLabsXYZ/rumi-protocol-v2/blob/2d5308df66f949ae4730e06b97c89f844a6a7e65/docs/operations/swap-price-impact-publication-packet-20261204.md), SHA256 `d9624af4ccd159c930fa163debf3ea1e164bc368f68c1c15b30e8e0a2c6d7dad`.

- [PR #678](https://github.com/RumiLabsXYZ/rumi-protocol-v2/pull/678) merged as `270fd2945b2217fe1960c99090018282087893b0`. It contains exactly six frontend files, with no backend, declaration, dependency or workflow changes. Actual squash tree `b3f02c0c3e56bf2ecdf74195a55f4fa771e9f05d` matches the tested canonical source.
- [Frontend CI run 47569436315](https://github.com/RumiLabsXYZ/rumi-protocol-v2/actions/runs/47569436315), attempt 1, passed its sole standard Ubuntu frontend job: five regression files / 22 tests, build and authentication/discovery checks. Actual checkout `09c299e3f712b478ce77ea80cb9aed82cbaff38f` has ordered parents `e3374fdd`, `d407d103` and the same tree. Cody independently reconciled logs, terminal jobs and checkout, then released HOSTED. No rerun occurred.
- The prior **53 targeted passing checks** were reused, with their original 52-pass/one-fixture-failure history and focused one-case completion-wait pass preserved. They are not represented as a new full-suite run.
- Production uses the **existing frozen served-lineage build** from `3c0f4876df7556c68cbd3d1f0c827775f999635c`, not CI output. All 763 files were rehashed at publication admission against manifest SHA256 `9797f4c7040b0c8055d94b8d48e114b3e6a3a028e16a1968256519f809cdfbbc`. Earlier independent build/freeze proofs remain in the packet. No new local test or build was run.

The two independent pre-dispatch publisher reviews passed without blocking issues. Their then-missing execution receipts were correctly held until actual CI, merge and admission evidence existed; the completed receipts below supersede that historical pending state. [Approval/merge](evidence/swap-price-impact-delivery-20261205/approval-and-merge.json), [CI verification](evidence/swap-price-impact-delivery-20261205/hosted-ci-verification.json), [independent hosted closure](evidence/swap-price-impact-delivery-20261205/independent-hosted-closure.json), [reviews](evidence/swap-price-impact-delivery-20261205/adversarial-review.json).

## Exact publication executed

Target: existing frontend asset canister `tcfua-yaaaa-aaaap-qrd7q-cai`, `app.rumiprotocol.com`, existing `rumi_identity` publisher. Fresh full inventory, module/controllers, entry/version/discovery and explicit Commit permission matched the approved baseline. All six actual old entry/version rollback bodies were retained and rechecked. No permissions were granted or changed.

| Phase | Actual batch | New keys | Content sets | Chunk calls | Body bytes |
| --- | --- | ---: | ---: | ---: | ---: |
| Immutable stage | `722` | 33 | 99 | 2 | 994,809 |
| Entry/version activation | `723` | 0 | 6 | 1 | 5,786 |
| Total | | 33 | 105 | 3 | 1,000,595 |

All **seven asset mutation calls** returned native exit 0 and typed replies. A separate decoder checked actual Candid input bytes, every uploaded body hash/size, returned chunk IDs and commit operations against the exact approved plan SHA256 `ffae5b0f62f1b287a4f88f6f8060f8ece8b3b940c5e82e432da9fa56cd615cb6`. Immutable staging was verified before changing the six entry/version encodings. No unknown outcome, retry or rollback occurred. [Admission](evidence/swap-price-impact-delivery-20261205/publication-admission.json), [operation receipts](evidence/swap-price-impact-delivery-20261205/asset-operation-receipts.json), [stage inputs](evidence/swap-price-impact-delivery-20261205/actual-stage-input-verification.json), [activation inputs](evidence/swap-price-impact-delivery-20261205/actual-activate-input-verification.json).

## Served proof and preservation

Final readback contains **2,509 keys / 4,708 encodings**. All **2,476 prior keys**, their properties and unplanned encodings are preserved, including standalone compressed keys and historical assets absent from this build. There were zero deletes, unsets, property changes, permission changes or module/controller changes.

Every one of the **105 changed content encodings** was fetched and matched to its frozen hash and size. Public root and version matched, plus **40 additional HTTP route/bundle/protected-file checks**. `/swap`, `/vaults` and `/points` serve the new entry. The served route manifest reaches the fixed swap node and exact-fee chunk; all 54 reachable swap/layout identity dependencies match the final certified inventory. Existing authentication/domain/discovery bytes are preserved.

- Live version: `1796448370733`.
- Live index SHA256: `ade306c7d1ead5fbd486a7f9c771ce336545ccba26d753ca44915763d2a97c6d`.
- Fixed swap node: `/_app/immutable/nodes/57.BcDOJ6iK.js`, SHA256 `ef53c73d23b371425ab3ae567c7bf55d8aa3be51236c68de4147f3f4e6329c1c`.
- Exact-fee chunk: `/_app/immutable/chunks/OLFo0Ywi.js`, SHA256 `c983fbc88701a5004e919bd288d0ce1d8694b19d977a920992e7f2cd764e7678`.
- Asset-canister module remains `04e565b3425fe7510ee16b02adcfe3f01abc9a2725c82a21cb08969241debd62`; certified controllers unchanged.

[Fresh baseline reconciliation](evidence/swap-price-impact-delivery-20261205/baseline-reconciliation.json), [served verification](evidence/swap-price-impact-delivery-20261205/served-verification.json), [route binding](evidence/swap-price-impact-delivery-20261205/route-binding-verification.json), [complete evidence index](evidence/swap-price-impact-delivery-20261205/evidence-index.json).

Cody also independently fetched the public certified-origin root, `/swap`, version and both corrected code files and matched each byte-for-byte to the frozen artifact; he separately confirmed the merged source. [Independent public readback](evidence/swap-price-impact-delivery-20261205/independent-public-readback.json), SHA256 `9326f5037c771d2cab38a0df72c869ea5fb2e7dad72f848a2824863f8e2fa120`. No additional release mutation followed.

This closes the approved swap display delivery. Source, targeted checks, required CI, merge and served publication are verified separately. Customer wallet/signing/broadcast/settlement are untested. No backend, pool, bot, reserve or wallet mutation was performed; all separate financial and release holds remain intact. The existing customer case is updated; live Lookout publication is not claimed by this report.
