# Season 2 invitation: exact frontend release scope

The Vaults invitation currently spans 1136px above an 800px content column. This candidate aligns the invitation with each route's column, places “Season 2 airdrop” on the left and “Join in →” on the right, and reduces the border contrast. Cassian owns the design; Ellis owns publication. The expected benefit is a clearer secondary invitation that does not compete with the account summary. Customer benefit remains unobserved until the released page is checked.

**Recommendation:** release this frozen frontend artifact after the ordinary required integration CI passes and merge is authorized. No rebuild or old #677 artifact is proposed. This packet describes the exact proposed release; nothing has been uploaded or activated.

## Source and preservation

- Build source: `858e899f6f13305b141842010ad3cbccf39955c5`, tree `5aca9ca58bc75ddd1e968c899a224ecd384c6156`, branch `codex/season-banner-release-20261207`.
- Base is current main `3d840391527a572b4646c8f4629803180c4458fe`. The only two runtime changes are `src/vault_frontend/src/routes/+layout.svelte` and `src/vault_frontend/src/lib/components/points/SeasonBar.svelte`. Both exactly match Cassian source `e83e3feaf8ba5289251ff390cc95de2c3710d7f6`.
- Every other frontend, declaration, script and package input equals the last served build source `43056c653a78f711588a01324a0e2857484c8379`. Net position, ckStable Max, swap impact, vault layout, repayment, claims and authentication behavior are preserved. Documentation commits after the build may add evidence only.
- [Design PR #677](https://github.com/RumiLabsXYZ/rumi-protocol-v2/pull/677) remains a historical design branch. Do not independently merge/publish that older lineage over the current app.

## Actual checks and their limits

Cassian's exact final source passed [frontend validation run 47994301510](https://github.com/RumiLabsXYZ/rumi-protocol-v2/actions/runs/47994301510). Its signed-out rendered checks at 320, 390 and 1440px show zero banner/card edge delta, a 44px row, no banner overflow or overlap, a 15px title, and the softer `rgba(52,211,153,.14)` border. Keyboard focus retains a visible 2px outline and the link targets `/points`. Earlier unchanged route-alignment checks are retained. Ellis independently inspected the desktop/mobile captures and verified exact source blobs.

One offline integrated production build passed in 21.13 seconds with exactly one build marker, auth/custom-domain verification and discovery generation. Its process group was independently confirmed absent. No dependency install or regression replay was performed. **The new integration branch's required PR CI has not been triggered and must pass before merge.** The older design branch's green CI does not substitute for it.

These are source/build and signed-out composition observations. The new banner is not yet live, and no wallet connection, signing, repayment or financial action was performed.

## Frozen artifact and exact publication

- Version: `1796708011907`; 763 physical files, 11,397,918 bytes. All 490 paired compressed bodies were decoded and matched their originals.
- Artifact manifest SHA256: `ada98a9ee88cd7200d450c38f2571a804ef79b4b3b5cd6b40e271663e259bdcb`.
- New index SHA256: `f2dbced0ff35221f6c7d0680cc5b56ef177df2fa32877e7ff96e4dc2bac3fec0`.
- Dispatch manifest SHA256: `a8933acf48f4502c180f47add555b89b9941ebf13be4a2cf29583000da304926`.
- Target: mainnet asset canister `tcfua-yaaaa-aaaap-qrd7q-cai`, served at `https://app.rumiprotocol.com`.
- Existing publisher `rumi_identity` has explicit Commit permission, independently distinguished from controllers. No permission grant is proposed.
- Stage 32 new immutable keys with 96 encoding sets in two chunk calls (1,020,989 content bytes), then verify staging while the old entry remains live.
- Activate exactly six encoding sets for `/index.html` and `/_app/version.json`, one chunk call (5,859 content bytes). Bind actual batch/chunk IDs to the frozen rows before commit; synthetic preview IDs are sizing only.
- Total content upload: 1,026,848 bytes. Expected final inventory: 2,628 keys / 5,065 encodings.
- Preserve all 2,596 existing keys, their properties and every unplanned encoding, including standalone compressed keys. No deletion, unset, property change, canister Wasm/settings/controller change or whole-canister reinstall.

## Admission, verification and rollback

The read-only stable double inventory currently shows version `1796535006608`, index SHA256 `6a106a5cc9ecd7944169198c4c7b1de2be4068107da00c6b75168793fb4d29f6`, 2,596 keys / 4,969 encodings, module `04e565b3425fe7510ee16b02adcfe3f01abc9a2725c82a21cb08969241debd62`. Recheck the exact baseline, explicit Commit permission, controllers and frozen hashes immediately before any upload. Stop on drift; do not overwrite another release.

Use normal required public-runner frontend CI and green source merge, then publish only this frozen artifact. Verify actual typed batch inputs, staged and activated bodies, old-key/property/encoding preservation, root/version and reachable dependencies. Check the actual public Vaults layout, including desktop/mobile banner alignment and link/focus behavior; preserve the Net position component in the published bundle. Unknown mutations require reconciliation before any retry.

Six previous entry/version encodings are already archived and hash-verified. Only if activation verification fails, restore exactly those six old bodies in a narrow entry rollback, retaining all immutable assets and properties. The archived prior version and body hashes are in the baseline summary. No rollback is currently needed.

Backend, Stability Pool controls, token balances, wallet actions, signing, funds and unrelated releases are outside this scope.

## Evidence

[Evidence index](evidence/season-banner-release-20261207/evidence-index.json) links the exact artifact/dispatch manifests, source preservation, build result, rendered checks and sanitized baseline/rollback summary. Private raw receipts and old preparation failures remain preserved locally; they are not published in this packet.
