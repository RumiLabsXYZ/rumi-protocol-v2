# 3USD repayment — frozen frontend approval evidence

Ellis owns this frontend preparation. Adrian owns the combined backend/frontend
deployment packet. **No upload, activation, merge, permission change, wallet
approval or funded repayment has occurred.** The packet is for review; production
execution remains held.

Borrowers holding 3USD need to reduce icUSD debt without a manual conversion.
This candidate adds that repayment choice with an LP-valued quote, bounded raw
token maximum and exact-request recovery. A Completed receipt proves funded
credit; the refreshed vault debt determines whether repayment was full.
Customer consent and debt reduction remain unverified.

## Frozen source and build

| Item | Exact identity |
| --- | --- |
| Build source | `c57968baee294d150322ab6f676e5502d5ab2ea1` |
| Frontend tree | `c2bc7d645d380f75e7dfad090a3f5872e8443a69` |
| Backend tree, unchanged by UI work | `9b262a85f7b721b6b70a10e0e8b2345451b446c8` |
| Frontend version | `1796017176307` |
| Target asset canister | `tcfua-yaaaa-aaaap-qrd7q-cai` |
| Asset manifest SHA256 | `3f3030472c1cac87198cbea52c4c876f22f038122935171c4b73663623cd0aa6` |
| Dispatch plan SHA256 | `27b77a6280a945463334f202bcd2a4f72d8e61a3cc3ca30e84b48f0efca10d0e` |

One production build ran with the existing warm dependencies, `GOMAXPROCS=1`,
`DFX_NETWORK=ic` and `NODE_ENV=production`. It exited zero. Internet Identity and
custom-domain asset verification passed; discovery generation covers the same
seven approved services. The immutable local artifact is retained at
`/private/tmp/rumi-3usd-frontend-prep-20261129/frozen-dist`.

The [artifact manifest](evidence/three-usd-frontend-20261129/artifact-manifest.json)
binds all 766 physical files, their bytes/hashes, runtime/type declarations,
lockfile and tool versions. Compression sidecars are encodings of base assets;
they are not new standalone keys. Existing legacy standalone keys are retained.

## Proposed asset operations, if approved

| Phase | New keys | Content encoding sets | Proposed batch operations |
| --- | ---: | ---: | --- |
| Stage immutable assets | 105 | 315 | 105 CreateAsset + 315 SetAssetContent |
| Activate entry/version | 0 | 6 | 6 SetAssetContent |
| Optional reviewed entry rollback | 0 | 6 | Restore the six prior encodings only |

Activation changes only `/index.html` and `/_app/version.json`, each with
identity, gzip and brotli encodings. Proposed publication uses two batches,
four bounded stage chunk calls and one entry chunk call: 5,370,689 upload bytes
if approved. The [dispatch plan](evidence/three-usd-frontend-20261129/dispatch-manifest.json)
contains every key, encoding, hash, byte count, new-key property template and
chunk grouping. Offline Candid previews validate 420 stage operations
(200,779 encoded bytes) and six activation operations (565 bytes). Their batch
and chunk IDs are explicitly synthetic, not executable authorization; actual
returned IDs must be mapped to the approved content hashes.

The baseline has 2,154 keys and 3,643 encodings. This plan retains **every old
key, old property and unplanned encoding**, with zero deletes, unsets or
SetAssetProperties operations. Projected totals are 2,259 keys and 3,958
encodings. All four auth/discovery files remain byte-identical. Existing
headers/CSP, raw-access and aliasing properties are inherited rather than
reconfigured. The asset-canister Wasm, settings and controllers are untouched.

Before any future execution, compare the then-current asset state with the
frozen baseline and stop for a material mismatch. Stage and verify immutable
assets before entry activation. Reuse Adrian's current module/settings proof;
this preparation does not require another backend or pool read.

## Existing authority and rollback material

The current CLI principal for `rumi_identity` has explicit **Commit** and
**Prepare** membership, established by read-only permission-list calls. It is
also a controller, but upload authority was verified independently of controller
membership. No ManagePermissions membership, grant or permission change is
claimed. See [authority proof](evidence/three-usd-frontend-20261129/publisher-authority.json)
and [permission lists](evidence/three-usd-frontend-20261129/permissions-before.json).
Existing technical capability does not authorize this release.

The [rollback manifest](evidence/three-usd-frontend-20261129/rollback-entry-manifest.json)
binds the six prior entry/version payload files, saved from the canister and
checked against the baseline hashes. It restores version `1795899335500` and
the prior index SHA256
`303076264d87c2ede9a252f5bcd4aeb91aa0000fa8c99e7c38d68e8df982bcb7`.
If included in release approval, rollback changes only those entry encodings;
new immutable keys stay retained. No backend rollback/downgrade is included.

## Preservation and verification

The currently served release was independently matched to retained source
`a0dc00e6be6e4491443ec2d1cebffc7a5a81c359`: index, version and **all 763
publishable files/encodings** match the fresh inventory. The candidate initially
lacked that release's current-season display. Eight frontend files were
preserved byte-for-byte; Adrian separately preserved its three existing Season2
declaration files at `8f79a007`. This introduces no points accounting, claims
change or additional canister deployment. See the
[preservation record](evidence/three-usd-frontend-20261129/frontend-preservation.json)
and [served-source comparison](evidence/three-usd-frontend-20261129/served-source-comparison.json).

- **71 focused tests pass:** 64 repayment tests and seven existing preserved
  season-status tests. Wallet/backend responses are mocked; Svelte components
  are actually mounted.
- **Full type-check is not green:** both pre-UI `bc6b591c` and the final candidate
  report 34 errors / 67 warnings. The diagnostic multiset is unchanged; one
  existing config diagnostic moved down a line with the preserved constant.
  There are zero introduced errors. The
  [comparison](evidence/three-usd-frontend-20261129/typecheck-comparison.json)
  records the inherited diagnostics without suppressing them.
- **13 frozen route checks pass:** `/vaults` reaches the new quote/recovery
  controls and runtime methods plus all eight previously delivered XRP receipt
  markers; `/points` retains the current-season status. This is built-code
  reachability, not a live wallet or settlement demonstration.
- `git diff --check` passes. No dependency or lockfile changes were made.
- The required guarded cleanup removed zero worktrees; all protected work was
  preserved. No second production build or backend rebuild was performed.

The [evidence index](evidence/three-usd-frontend-20261129/evidence-index.json)
binds the preparation scripts and reports. The baseline is losslessly
property-deduplicated for review; its original full-inventory hash is retained.
The combined packet must retain the separate backend installation, source
compatibility and financial/action holds. These results do not establish
publication, customer consent, a completed repayment or a zero debt balance.
