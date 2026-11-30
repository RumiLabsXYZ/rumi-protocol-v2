# Borrower 3USD repayment — exact deployment scope for approval

**Recommendation: approve the bounded release below after reviewing these pins. Nothing has been deployed or funded by this task.** Adrian owns backend and combined preparation; Ellis owns frontend. Merritt presents the single release decision. This packet is preparation under Rob's instruction to implement and test borrower 3USD repayment and bring back the exact deployment scope. It does not itself authorize execution, merge or a funded smoke test.

Borrowers holding 3USD can reduce vault debt without a separate manual conversion. The implementation values LP tokens at the protocol pool's replicated virtual price, displays LP payment separately from icUSD credit and keeps collateral in the vault, including after full debt repayment. There is no liquidation, seizure, penalty, LP redemption, automatic conversion or additional protocol repayment surcharge. Current ledger fee must be zero; a changed nonzero fee fails before payment.

The outcome is **implemented, focused-tested and built; release pending approval**. Customer signing and actual debt reduction are not established. Full frontend typecheck remains at the inherited 34 errors / 67 warnings; the production build passed and no typecheck error was introduced.

## Exact targets and frozen identities

| Item | Frozen candidate identity |
| --- | --- |
| Working branch | `codex/borrower-3usd-repayment-20261128` |
| Backend source | `e4d5b47d5d2412eb1c864cd75290fa7afd2c4e9d` |
| Backend tree | `9b262a85f7b721b6b70a10e0e8b2345451b446c8` |
| Backend target | `tfesu-vyaaa-aaaap-qrd7a-cai`, mainnet |
| Backend upload | `rumi_protocol_backend.wasm.gz`, 2,823,705 bytes |
| Upload SHA256 | `157cb8321100b7656106a50254c7629a0b08916e928a5d9a9b5e54a584edbc21` |
| Decompressed / installed module SHA256 | `33c5489f6b3d4062c8b944365daf09ebeff7ef21390f330e31089a2ac8efef1f` |
| Embedded Candid SHA256 | `1a41982b85ce36995b7514a84f0c9969a6fc8f8684c7e60b435b8360bfd376b5` |
| Typed upgrade argument SHA256 | `636ae0528a13b5a9c62959e80d1c0621d605290ed890b001ef1eda408043f71b` |
| Encoded argument hex-file SHA256 | `aaf4ab3d9c2e205326bf773fde39a2ab4a2c87cc69d88d8943f69f4dc609639c` |
| Frontend source | `c57968baee294d150322ab6f676e5502d5ab2ea1` |
| Frontend tree | `c2bc7d645d380f75e7dfad090a3f5872e8443a69` |
| Frontend target | `tcfua-yaaaa-aaaap-qrd7q-cai`, mainnet assets only |
| Frontend version | `1796017176307` |
| 766-file manifest SHA256 | `3f3030472c1cac87198cbea52c4c876f22f038122935171c4b73663623cd0aa6` |
| Exact frontend dispatch-plan SHA256 | `27b77a6280a945463334f202bcd2a4f72d8e61a3cc3ca30e84b48f0efca10d0e` |
| Prior entry rollback-manifest SHA256 | `78af7d9f677931c2243749225d7f155cdc8b650081ec4a4858546062d7fdbee6` |

Evidence-only commits after the build sources do not change build inputs. The independent [artifact checks](evidence/three-usd-repayment-20261129/independent-artifact-checks.json) establish the current source trees, all physical file hashes, exact generated bindings, four actual Wasm exports and byte-identical embedded Candid. Use these frozen artifacts; do not substitute a fresh build after approval. Retained private artifact paths are in [artifact locations](evidence/three-usd-repayment-20261129/artifact-locations.json).

The existing `rumi_identity` principal is `fd7h3-mgmok-dmojz-awmxl-k7eqn-37mcv-jjkxp-parnt-ehngl-l2z3m-kae`. Read-only status proves backend controller membership. Independent asset permission lists prove explicit **Commit and Prepare** membership; it has no ManagePermissions membership. No permission grant is proposed. Existing capability alone is not release authorization.

## Scope of the proposed approval

Approval would cover this sequence, in order, using the existing operator and exact targets above:

1. **Refresh admission and privately archive the one replaceable snapshot.** Recheck source/artifact hashes, existing identity, controllers/settings, current backend module/Candid, pool/ledger configuration, fee/decimals, current holds, supported pending-operation observations, snapshot list and frontend inventory/permissions. Compare against the captured baseline below. Protocol balances, prices and accrued debt can change normally: record the actual pre-upgrade state rather than require old monetary totals to remain fixed. Save the last successful application readbacks before stop and the management/snapshot evidence after Stopped; stopped canisters do not serve normal application queries. An unexplained code/configuration/property change, insufficient backing, unknown mutation or conflicting active release stops execution for reconciliation. The latest caller receipt cannot establish the absence of all users' pending payments.
2. **Export snapshot `00000000000000210000000001f088fe0101` in full to a private release directory**, verifying successful completion, metadata, all emitted file sizes/hashes and complete exported memory/module data. This is the incident-owned Nov 18 backup, timestamp `1795032554211333099`, size `114207526` bytes. Ten snapshot slots are occupied. Do not replace anything if this archive is partial or unverifiable. Preserve all other nine snapshots, IDs ending `18` through `20`, byte-for-byte and without deletion.
3. **Stop only backend `tfesu-vyaaa-aaaap-qrd7a-cai` once and verify Stopped and the expected old module.** Stop waits for platform call contexts to drain; it does not prove every application-level financial journal is resolved. Preserve existing journals and rails. Atomically create the fresh stopped pre-install snapshot by replacing **only** the archived `21` slot. Capture the returned new snapshot ID; fully export, verify and hash that fresh snapshot before installing. Retain both local archives privately. Do not call standalone snapshot delete, upload or restore. Confirm the other nine snapshot IDs/metadata remain unchanged.
4. **Install exactly one backend upgrade while Stopped**, using the frozen gzip and typed argument below. Verify installed module hash, embedded/public Candid and unchanged settings/controllers before starting. If install outcome or readback is uncertain, leave the backend stopped and inspect; never blindly repeat install or start. Once the verified installation is complete, **start the backend once** and perform the readbacks below.
5. **Stage frontend immutable assets while the old entry remains active**, only after backend readback succeeds: 105 new keys and 315 content-encoding sets, one stage batch, four bounded chunk calls. Verify every staged key/encoding/hash/property against the frozen plan and every unplanned old key/encoding/property against the refreshed baseline before activation. Preserve the old index/version until this check passes.
6. **Activate only `/index.html` and `/_app/version.json`**, each in identity, gzip and brotli: six encoding sets, one activation batch and one bounded chunk call. Total proposed stage + activation upload is **5,370,689 bytes in five chunk calls**. Map actual returned batch/chunk IDs to the approved file/hash rows; the offline Candid previews contain synthetic IDs and must never be submitted unchanged. Confirm served entry/version and referenced route bytes as described below.
7. **Contingency included only for frontend:** if the new entry fails verification after activation, restore exactly the six frozen prior entry/version encodings using the rollback manifest above, retaining new immutable assets and all backend state. Verify rollback bytes and version. This does not reverse a backend upgrade or repayment.

The snapshot create/download and install syntax was checked against the installed **icp CLI 1.3.0**. At execution, use explicit mainnet, `rumi_identity`, target principal, `--mode upgrade`, explicit frozen Wasm and `--args-file` with the pinned Candid; never install/reinstall/auto mode or implicit build output. The existing drained-upgrade helper is not a substitute for the snapshot/export and pre-start checks above. Its historical artifact checker pins an older release and is not evidence for this artifact.

The [typed argument](evidence/three-usd-repayment-20261129/upgrade-args.did) is:

```candid
(variant {
  Upgrade = record {
    mode = null;
    preserve_sp_liquidation_pause = opt true;
    description = opt "Borrower 3USD repayment; preserve installed XRP behavior and existing holds"
  }
})
```

Starting this backend makes the new borrower API available before UI activation. Borrowers may transact independently once exposed. There is no additional enable switch or configuration mutation in this release; operator-funded repayment and wallet approval are excluded. Do not interpret lack of a smoke transaction as proof that nobody else has paid.

## State migration, recovery and boundaries

The upgrade adds serde-defaulted caller journals and a permanent per-ledger borrower LP backing map. Old state starts with empty new maps; existing balances, vaults and rails are preserved. No one-off admin balance assignment, replay of a customer payment or manual compensation is proposed. Exact interest accrual and the full caller/ledger/vault/operation/payment tuple are persisted before the debit. Completion commits debt credit, reserve backing and receipt together. Per-ledger backing survives replacement of the latest caller receipt and is excluded from SP refund liquidity, as are uncertain incoming borrower payments.

The caller must own the vault. For raw LP cap M, accrued icUSD debt D and virtual price P scaled by 1e18, credit is `min(D, floor(M*P/1e18))`; LP debit is `ceil(credit*1e18/P)`, never above the signed cap. Existing partial minimum and full-debt/dust rules apply. The UI shows exact raw LP balance/input/MAX, a bounded MAX buffer and a 1% minimum-credit tolerance. It uses the existing repayment-owned signer, exact ledger/spender approval and persistent owner/deployment-bound request. A Completed receipt reports funded icUSD credit; only refreshed zero debt establishes that debt is cleared. Full repayment keeps the vault open.

Same-operation retry must retain the exact original arguments, memo and timestamp. New IDs while unresolved, conflicting/stale IDs and retained XRP preflights fail closed. Recovery requires exact positive ICRC-3 proof binding ledger, owner, spender, default destination, zero fee, amount, memo and time. Archived-only, unavailable, very wide-index or uncertain evidence remains held. Reconciliation sends no new transfer. There is no automatic negative-proof unlock. An absent UI response is not proof that payment failed.

**No automatic backend downgrade or snapshot restore is included**, either before or after starting. After new API admission, old code cannot safely retain the new journals and backing. A rollback or restore could erase financial history. If backend verification fails, preserve state, keep frontend activation held (or use the narrowly scoped entry rollback if already activated), reconcile actual outcomes and present a concrete corrective scope. Existing in-flight operations and autonomous timers may still progress after start; no claim of a global halt is made.

## Captured live baseline and preservation

These are read-only observations on Nov 29 PST / Nov 30 UTC, not timeless execution admission. Full selected status/settings, snapshots and source-evidence hashes are in [live baseline](evidence/three-usd-repayment-20261129/live-baseline.json).

| Observation | Captured value |
| --- | --- |
| Installed backend module | `4409bfb7d3bd04aab2fd48f22a850656a0fefda471f285b616f6562444effdde` |
| Installed Candid SHA256 | `0279b1f5395cf323e479ba18d842419232b371e8850eb246429fad4e8792ebb6` |
| SP writedown-disabled flag | `true`, explicitly preserved by the typed upgrade argument |
| Liquidation-frozen / protocol-frozen | `false` / `false`, no change proposed |
| Mode | GeneralAvailability, no override proposed |
| Vault count | 46 |
| Configured 3pool / LP ledger | `fohh4-yyaaa-aaaap-qtkpa-cai` |
| 3USD decimals / ledger fee | 8 / 0 |
| Virtual price e18 | `1132927346859129301` |
| Protocol LP reserve book e8s | `8219310823` |
| Backend default LP balance e8s | `8471101833`; surplus is not spending authority |
| Asset canister module | `04e565b3425fe7510ee16b02adcfe3f01abc9a2725c82a21cb08969241debd62`, unchanged |
| Served frontend version | `1795899335500` |
| Served index SHA256 | `303076264d87c2ede9a252f5bcd4aeb91aa0000fa8c99e7c38d68e8df982bcb7` |

The SP writedown-disabled flag is not a universal pause for every liquidation rail. **This release does not resume the Stability Pool, liquidation bot or any held financial workflow.** No pool, SP, treasury, points, bot or other canister install is included. No controller/settings/permission change, mint/burn, claim, reserve withdrawal, refund, compensation, customer wallet signature, operator-funded repayment or unrelated financial execution is authorized by the proposed scope. Private snapshot data is not published to Git.

Fresh main lacked changes already in production. Candidate commit `bc6b591c` preserves the exact installed XRP runtime delta from installed source `67a5be7a650ad21ef9f013307d7aa0e897508724`; existing liquidation access gates remain intact. Current served frontend was independently bound to source `a0dc00e6be6e4491443ec2d1cebffc7a5a81c359` across all 763 publishable files/encodings. Eight already-served season UI files and their three exact generated declaration blobs were preserved; no new points accounting or points deployment is included. The previous repayment copy removal and existing OISY/ckStable/icUSD paths are retained.

## Required readbacks if approved and executed

Before backend start: verify Stopped, installed module `33c5489f...`, Candid `1a41982b...`, unchanged settings/controllers and complete fresh pre-install backup. After start: verify Running, new interface and unchanged explicit holds/configuration; compare vault count, collateral/debt/reserve summaries and existing native receipt/operation state with the last successful pre-stop application readbacks and fresh stopped-snapshot evidence, explaining ordinary accrued interest/timer movements rather than silently accepting drift. Recheck backing against actual default-account LP balance. Preserve unknown outcomes.

An anonymous quote UPDATE may be used with an observed existing vault and bounded raw cap to verify real runtime interface/valuation and no debt/payment side effect. It is not a funded repayment. A caller-scoped receipt query is limited to that caller; an empty operator receipt proves nothing about other borrowers. Do not approve/sign/transfer for a test. Do not claim a verified end-to-end transaction without customer consent, ledger proof, completed receipt and refreshed debt/balance evidence.

After frontend stage and activation, re-list all keys/encodings/properties and match the exact projected plan: 2,259 keys / 3,958 encodings if baseline is unchanged. All 2,154 old keys and unplanned encodings/properties remain. Verify new index SHA256 `f4de2ece1c64659d7d369311bc6d914dc7869be71707a999ce39f52819fc770b`, version `1796017176307`, and every newly referenced asset against approved hashes, including repayment controls/recovery, existing XRP receipt UI, season status and unchanged auth/discovery assets. Check `/vaults` and `/points` reachability separately from wallet signing. The unchanged asset-canister Wasm hash alone is insufficient served-app proof.

## Actual validation and remaining limits

| Validation | Actual result |
| --- | --- |
| Focused backend 3USD/accounting/replay | 75 passed, zero failed |
| Preserved XRP tests | 150 passed, zero failed |
| Preserved pause / existing repayment residual / vault guard tests | 4 / 6 / 10 passed |
| ICRC-21 consent tests | 18 passed |
| Normal binary Candid compatibility | 1 passed; `didc check` against captured live Candid also exited zero |
| Focused accounting and retry/replay source review | PASS after fixing journaled-interest finding R3USD-ACCRUAL |
| Frontend mounted-component + API and preserved season suites | 71 passed: 64 repayment + 7 season |
| Full frontend typecheck | 34 inherited errors / 67 warnings; same diagnostic multiset, zero introduced errors; not green |
| Production builds | One backend build and one frontend build, all stages exited zero |
| Backend production marker / size | Mainnet marker passed; executable section 10,413,496 bytes, 1,907,272 bytes below the 12 MiB limit with 256 KiB reserve |
| Independent frozen artifact check | All 766 files, dispatch groups/bytes/properties, four auth assets, six rollback payloads, generated bindings, embedded Candid and actual method exports match |
| Frozen built route markers | 13 pass, including existing XRP and current-season UI |
| Diff whitespace / preserved build inputs | Pass; no runtime changes after frozen sources |
| CI / merge / deployed upgrade / live wallet / funded repayment | Not established by this task |

Backend test groups overlap and must not be summed as distinct tests. [Backend build receipt](evidence/three-usd-repayment-20261129/backend-build.json), [test names/log hashes](evidence/three-usd-repayment-20261129/backend-tests.json), [review disposition](evidence/three-usd-repayment-20261129/focused-review.json) and [evidence index](evidence/three-usd-repayment-20261129/evidence-index.json) retain the concrete proof. Frontend [readable artifact report](three-usd-frontend-artifact-20261129.md), [manifest](evidence/three-usd-frontend-20261129/artifact-manifest.json) and [dispatch plan](evidence/three-usd-frontend-20261129/dispatch-manifest.json) retain exact operations and preservation evidence. The platform [resource-limit reference](https://docs.internetcomputer.org/references/resource-limits/) was checked for the current 12 MiB code-section ceiling.

Demo-first omissions are recorded in [R3USD deferred proof](../coordination/demo-deferred/r3usd-borrower-repayment.md). Optional extra review rounds, speculative cancellation machinery and redundant builds are deferred. Real wallet/ledger execution and a real stateful upgrade were not simulated by mocked UI tests or source checks. Approval of this deployment scope would permit production exposure; it would not retroactively establish client-money acceptance.

At the next priority decision, the existing owners should compare the intended outcome with observed customer consent and debt reduction. A failed consent or uncertain receipt stays with this case. A durable lesson proposed for the existing persona/catalog is to compare releases with both installed backend source and exact served frontend bytes: main and an asset-canister module hash alone do not establish preservation. No persona or memory file was changed.
