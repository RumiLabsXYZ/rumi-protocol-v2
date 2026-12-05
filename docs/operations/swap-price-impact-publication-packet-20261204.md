# Swap price-impact frontend decision packet — December 4, 2026

The corrected frontend is **implemented, verified by 53 targeted passing checks, built once, and frozen**. The retained customer quote now renders **0.01%**, without an adverse warning, and preserves the **250.203100 ckUSDC** receive estimate. Nothing has been uploaded or published.

This packet completes the [earlier preparation](swap-price-impact-release-preparation-20261204.md). Its former unallocated-build status is historical: the build passed and Cody independently accepted both process closure and every frozen file. Canonical integration and production publication remain held for the next explicit decision.

## Recommended next decision — not yet authorized

Advance the narrow six-file frontend PR under the existing hosted-CI allocation process; merge only after its required frontend workflow passes. Separately authorize the exact assets-only publication below, or include it in the same explicit decision conditional on green CI and unchanged publication preflight. Do not infer either action from previous test/build grants or prior unrelated releases. No PR, CI, merge, upload or activation is performed by this packet.

| Item | Exact identity |
| --- | --- |
| Narrow canonical branch | `codex/swap-impact-main-integration-20261204`, head `d407d103ada7a37e4be37eff42e6937ba277a796`, based on main `e3374fdd02284db9c881abca4d4c93414dd8d95f` |
| Frozen build source | `3c0f4876df7556c68cbd3d1f0c827775f999635c`, tree `36ba5c2043a9b76a5d329838339ae1843c46583b`, on `codex/swap-price-impact-20261204` |
| Candidate version | `1796448370733` — built, not live |
| Candidate index SHA256 | `ade306c7d1ead5fbd486a7f9c771ce336545ccba26d753ca44915763d2a97c6d` |
| Frozen manifest SHA256 | `9797f4c7040b0c8055d94b8d48e114b3e6a3a028e16a1968256519f809cdfbbc` |
| Exact asset plan SHA256 | `ffae5b0f62f1b287a4f88f6f8060f8ece8b3b940c5e82e432da9fa56cd615cb6` |
| Target | Existing frontend asset canister `tcfua-yaaaa-aaaap-qrd7q-cai`, `app.rumiprotocol.com` |

The canonical branch contains only the three runtime swap files and three accompanying test files listed in the earlier packet. Their blobs match the tested runtime candidate. It has no backend, declaration, dependency or workflow changes. Opening its PR triggers the existing frontend validation workflow, not the backend-Wasm or pool-proof workflows. Prepared PR text is retained with the original owner; no CI run or extra credit use is inferred.

**Publish only the frozen served-lineage artifact.** A build from the narrow canonical branch is not a substitute: main is behind delivered 3USD repayment, vault layout, Season 2 invitation and XRP claims-panel source. Those features, existing authentication/discovery, and unrelated fixes are preserved in this artifact. The separate unpublished net-position and manual-SP changes are excluded. Later document-only commits do not change the frozen build source or artifact.

## Evidence reused and newly completed

The original offline run passed 52 of 53 assertions, including the exact customer quote and its displayed warning. A fixture asserted before the current reference quote had finished rendering. Its only correction waits for the public final DOM value, preserving the stale-loading assertion and exact `-0.02%` expectation. The one-case recheck passed; seven siblings were deliberately filtered. This is combined **53 targeted passing evidence**, not a new full-suite run. Product code did not change during the fixture correction. [Validation summary](evidence/swap-price-impact-preparation-20261204/validation-summary.json).

The admitted frontend build ran exactly once: native exit 0, 19.109 seconds, peak owned RSS 2,550,415,360 bytes, physical growth 40,460,288 bytes. Authentication/custom-domain checks and generation of two discovery assets for seven approved services passed. Cody independently confirmed clean source/pins, an empty owned process group, and released the allocation. No test suite, install, backend command or live quote was replayed.

The frozen artifact has **763 physical files / 11,389,377 bytes**. All file SHA256/size rows match Cody's independent build-output manifest. All 490 paired compressed bodies decode to their recorded identity files. Four identity/domain/discovery payloads match the prior served artifact. [Build/freeze proof](evidence/swap-price-impact-publication-20261204/build-and-freeze-verification.json), [complete frozen manifest](evidence/swap-price-impact-publication-20261204/artifact-manifest.json), [compiled marker checks](evidence/swap-price-impact-publication-20261204/compiled-marker-verification.json).

The exact historical tiny-router reference behind 4.23% was not retained. The source and offline cases verify that the corrected display rejects cross-route and stale references, uses exact pool fees consistently, and avoids tiny-output rounding amplification. Build/byte evidence does not establish customer wallet consent or a completed swap.

## Fresh baseline and publication authority

A fresh, anonymous, stable double-read inventory captured on **December 4 at 9:32 PM Pacific** contains **2,476 keys / 4,609 encodings**. The served version remains `1796279139384`; entry SHA256 remains `368b4e5277b6f51b6f85bcb2d52f330cda9ef1b165345b5049393c1189cd70d7`. Identity/discovery assets and the referenced swap node match the retained served source. Module and certified controller list match the prior release baseline.

- Inventory SHA256: `1ff0e57aff550303f1ead5537e372bef6a1832e9def50ea462fc26d921da4f3c`.
- Asset-canister module SHA256: `04e565b3425fe7510ee16b02adcfe3f01abc9a2725c82a21cb08969241debd62`.
- Existing publisher `fd7h3-mgmok-dmojz-awmxl-k7eqn-37mcv-jjkxp-parnt-ehngl-l2z3m-kae` has explicit **Commit** permission. This is verified separately from controller membership; no permission grant is requested.

Permission inspection used the anonymous semantic read-only `list_permitted` endpoint, which is implemented as an update. It changed no permissions or assets. Other inventory/entry reads were queries or static GETs. [Baseline and authority](evidence/swap-price-impact-publication-20261204/baseline-and-authority.json).

Before any later production write, recheck the approved source/artifact, current entry/version/inventory properties and encodings, module/controllers, and the actual existing publisher identity/Commit role. A changed baseline or authority is a stop-and-reconcile condition, not permission to overwrite another release or expand this plan.

## Exact held asset scope

[The frozen dispatch plan](evidence/swap-price-impact-publication-20261204/dispatch-manifest.json) binds every key, encoding, file hash/size and inherited property template. It has no executable publication call or fabricated actual batch/chunk ID.

| Phase | New keys | Content sets | Chunk groups | Body bytes |
| --- | ---: | ---: | ---: | ---: |
| Immutable stage | 33 JavaScript keys under `/_app/immutable/` | 99 identity/br/gzip encodings | 2 | 994,809 |
| Entry activation | 0 | 6 encodings across `/index.html` and `/_app/version.json` | 1 | 5,786 |
| Total | 33 | 105 | 3 | 1,000,595 |

The expected write sequence, only if approved, is two batch creations, three chunk-group calls and two commits: **seven mutation calls**. Returned real batch/chunk IDs must be bound to these exact frozen content rows before each commit. Encoded sizing currently uses batch 0 only as an explicitly labelled preview; it is not an execution input or a claimed allocated ID.

Stage additive immutable assets while the old entry remains live; verify every planned body and preservation of old properties/encodings; then atomically activate only the six reviewed entry/version sets. Preserve all 2,476 existing keys, including 2,237 absent from the new build and all standalone compressed keys. Projected final inventory is **2,509 keys / 4,708 encodings**. There are **zero deletes, unsets, property changes, permission changes or canister upgrades**.

Unknown mutation outcomes must be inspected and reconciled before any retry. Stop if actual input bytes, returned ID bindings, target/baseline or preservation checks do not match. Post-activation verification must match served entry/version/swap bundle bytes to this artifact and recheck preserved authentication/domain/discovery and module/controllers. No separate wallet or swap canary is authorized.

## Bounded rollback and exclusions

All six prior identity/br/gzip entry/version bodies are retained by the publisher, **5,776 bytes total**, with exact hashes. [Rollback manifest](evidence/swap-price-impact-publication-20261204/rollback-entry-manifest.json), original SHA256 `e4bbcff0ca2e09f7797ee964fd9479550b34ea725b2a28ecda0ad814dfd05014`. It records the correct old version `1796279139384`.

Any publication approval should explicitly cover restoration of only those six prior content encodings if this activation fails verification and the current entry still belongs to this release. Do not overwrite an intervening publication, delete the staged immutable assets, change properties or roll back/reinstall a module. Keep unresolved outcomes held until inspected. No rollback has been performed.

No backend, Stability Pool, 3pool/AMM canister, bot, reserve, ledger, controllers, permissions, funding, customer wallet, financial/recovery action or unrelated messaging scope is included. Stability Pool liquidation and all other distinct holds remain unchanged. Production publication is still held; this packet is the concrete next decision, not its approval.
