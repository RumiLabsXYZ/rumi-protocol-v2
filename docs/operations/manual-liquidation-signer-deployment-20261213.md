# Manual-liquidation OISY signer frontend release

A manual liquidator could encounter “The sender must match the owner of the signer” because the approval and liquidation actors were acquired separately from cached wallet state. Availability refresh then cleared the error. This release uses one click-owned OISY channel bound to the connected account/provider/session, verifies its owner before either mutation and keeps action feedback visible through refreshes.

Unknown approval/backend results and stale-session results retain an account-and-vault stop marker. The page and handler both prevent another submission, including after reload. A storage write failure retains the visible/in-memory stop and tells the user to keep the page open. The marker grants no replay or clearance authority. Verified sufficient allowance avoids repeating approval; approval sizes, expiry, liquidation terms and backend remain unchanged.

## Exact source and checks

- Source: `e201dc50ef78f1ae6979bf2b604414d86a7c79c2`; tree `6384a59ccd1351f3d4d02bcf405dacb7b2c3f4cc`; base main `740f02784ca2b361629c464a3cf37427122c894f`.
- PR: [#685](https://github.com/RumiLabsXYZ/rumi-protocol-v2/pull/685), exactly six frontend files. All other tracked files equal the base.
- Original 21 offline mocked cases passed. Independent review found one missing reload hold; that correction was verified by strengthening and rerunning only the existing session/remount case. Final credit: 20 retained plus one corrected passing case.
- Two bounded independent source reviews passed after correction. Required frontend CI run `49228944856`, attempt 1, passed: 25 assertions in five files, normal frontend build, login/domain checks and discovery generation. Actual checkout `083f7e6d35e103b1f6ac0a3f0d99a9096cc26e6b` has ordered parents base/source and exact source tree.
- A filtered-case driver expected “pending” assertion labels while Vitest reported seven deliberately filtered siblings as “skipped.” The selected test's native exit was zero and its exact assertions passed. The raw wrapper failure is retained; no passing test was repeated to change reporting.

## Frozen production artifact

Version `1797230211252`. Manifest SHA256 `0025af14cfa6bc667c44ac0aeb56ef17796277c43cae431897f7dad78c3a6e11`.

Index SHA256 `754c76e80adebbb9b58e7db098efba1b4e90461d3caa8f9a3544a74e121784f0`. Exactly 763 physical files, 11,408,043 bytes; 490 gzip/Brotli pairs decoded and matched. All four protected login/domain/discovery bodies equal the prior release. Production uses this frozen local artifact, never a substitute CI artifact.

## Publication scope and preservation

Target asset canister `tcfua-yaaaa-aaaap-qrd7q-cai`. Current asset module `04e565b3425fe7510ee16b02adcfe3f01abc9a2725c82a21cb08969241debd62` and controllers must remain unchanged. Existing publisher's explicit Commit permission was read and confirmed; no permission grant is included.

The stable double-read baseline contains 2771 keys and 5494 encodings. Predecessor version `1797120938328`, index SHA256 `235ccd5d3cea895f215954e7face598b55040184e3de404e62262b78f038547b`.

Dispatch plan SHA256 `c87b175f5b067bd217fef63da98ea0b3a5624397a67d39cf30bd1234e8579bad`:

- Stage exactly 86 new immutable keys and 258 encoding sets. Verify every staged body and every old property/unplanned encoding before activating.
- Activate exactly six identity/Brotli/gzip sets across `/index.html` and `/_app/version.json`.
- Preserve every old key, property and unplanned encoding. Zero deletes, unsets, permission changes, canister module/settings changes or whole-canister installation.
- Total upload content 4,329,683 bytes in 5 bounded chunk calls, with exact typed arguments bound to actual returned batch/chunk IDs.

Fresh source/CI/merge, module/controllers, permissions, stable inventory, prior served entries and frozen hashes must match before dispatch. Stop on drift or any unknown mutation result and inspect the retained receipt before doing anything else; no blind retry.

## Rollback and public finish line

The six prior entry payloads were fetched and hash/length verified privately. Narrow rollback restores only those six sets if a known committed activation fails verification and the active entry is still this release. It must not overwrite an intervening publication. Staged immutable keys remain; no deletion is needed.

Final verification must match the public root, version and `/liquidations?tab=manual` entry plus its actual selected route/dependency graph to the frozen corrected component/API/stop-marker bytes. Preserve Vaults/XRP, Stability Pool, Explorer, swap, header and login/discovery behavior. Report byte reachability separately from real wallet or transaction behavior.

No real wallet/signing/approval/liquidation, funds movement, backend/Stability Pool change, vault175 action, pause change, allowance change or recovery/clearance is included. The previous customer attempt's financial outcome is not established by these software checks.

Rob's direct instruction authorizes ordinary green merge and this frontend delivery if checks pass. This packet is the concrete reviewable implementation of that existing scope; publication has not yet occurred at packet preparation.
