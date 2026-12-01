# 3USD repayment frontend — verified live November 30, 2026

**The approved frontend is published and its stored/served bytes are verified.**
Version `1796017176307` is live on `https://app.rumiprotocol.com` with index
SHA256 `f4de2ece1c64659d7d369311bc6d914dc7869be71707a999ce39f52819fc770b`.
This establishes release delivery, not a customer-approved repayment or cleared
debt. No funded repayment or wallet test was performed.

## Authority and release sequence

Rob's approval is message `01a22ff8-8f07-7fa2-9cdf-443b461e3bb7` in Merritt's
chat, immediately after the exact deployment question. Ellis independently read
both. The approved packet is `9f975b861bb012b588371d57b103f8a108d32a30`,
`docs/operations/three-usd-repayment-deployment-20261129.md`, SHA256
`0e265cde2d9e228e43dfbf7f6f218a572dda6c5dda9b0bee07eee97113eec7a6`.

Fresh frontend admission matched all 766 frozen files, the complete approved
2,154-key / 3,643-encoding baseline, existing properties, old served entry,
permissions, publisher principal and six old-entry payloads. No upload occurred
until Adrian reported verified backend Running and passing application
readbacks, with the existing SP hold preserved.

| Actual operation | Batch | Result |
| --- | --- | --- |
| Stage immutable assets | 716 | 105 creates, 315 encoding sets, four chunk calls; typed replies all successful |
| Verify stage before entry change | — | All 315 staged bodies match; all old properties/encodings retained; old version `1795899335500` still served |
| Activate entry/version | 717 | Six encoding sets on two existing keys, one chunk call; typed reply successful |
| Final readbacks | — | 2,259 keys / 3,958 encodings; all preservation and served-byte checks pass |

There were exactly two create-batch calls, five chunk calls and two commit
calls: nine state-changing asset calls. Upload content totals **5,370,689
bytes**. Actual Candid request payloads were decoded offline and checked against
the frozen files and actual returned chunk IDs: every create property and all
321 content sets match the approved plan. No synthetic IDs were submitted.

## Verification and preserved behavior

- All **2,154 old keys**, all existing properties and all **3,637 unplanned old
  encodings** remain unchanged. Only the six approved entry/version encodings
  changed; 315 new encodings were added on 105 immutable keys.
- Every one of the **321 planned encoding bodies** was fetched from the
  canister and matched by hash and byte length.
- Primary-domain HTTP checks matched all **105 new identity assets**, the
  `/vaults` and `/points` entries, four protected auth/discovery assets, and
  root/version: **113 checks**. All 13 built repayment, saved-request recovery,
  preserved XRP receipt and current-season markers are bound to actual served
  hashes.
- Certified asset module hash remains
  `04e565b3425fe7510ee16b02adcfe3f01abc9a2725c82a21cb08969241debd62`;
  controllers and explicit Commit/Prepare permission lists are unchanged.
  No module, settings, permission, existing-property, deletion or unset operation
  was performed by the frontend release.
- Adrian independently checked 57 served files/routes, all 13 markers, the real
  stage/activation Candid inputs and returned IDs. His fresh management reads
  confirm unchanged frontend settings/controllers/module and the preserved
  backend SP hold. Backend installation and snapshot evidence remain his
  separate result.

Rollback was **not used**. No extra build was substituted. Frozen frontend
source is `c57968baee294d150322ab6f676e5502d5ab2ea1`; manifest SHA256 remains
`3f3030472c1cac87198cbea52c4c876f22f038122935171c4b73663623cd0aa6`, and dispatch
SHA256 remains
`27b77a6280a945463334f202bcd2a4f72d8e61a3cc3ca30e84b48f0efca10d0e`.

## Reconciled local executor error

The first create-batch call returned successfully with valid Candid identifying
batch 716. The local Node decoder then mishandled a pooled Buffer view. Execution
stopped before any chunk upload. The saved reply was positively decoded offline
through an isolated exact ArrayBuffer, independently checked by Adrian, and the
adapter was corrected. The same known batch 716 was continued. **Create-batch
was never retried**, no substitute batch was created, and the original failed
executor/admission hashes were retained. This was a local decoder error, not a
tool approval denial or an unknown remote outcome. No unresolved mutation
outcome remains.

## Evidence and limits

[Frontend result](evidence/three-usd-frontend-live-20261130/frontend-result.json),
[actual call bindings](evidence/three-usd-frontend-live-20261130/actual-call-bindings-verified.json),
[verification summary](evidence/three-usd-frontend-live-20261130/verification-summary.json),
[served markers](evidence/three-usd-frontend-live-20261130/served-markers-verified.json),
[decoder reconciliation](evidence/three-usd-frontend-live-20261130/decoder-reconciliation.json)
and the [private receipt hash index](evidence/three-usd-frontend-live-20261130/private-receipt-hash-index.json)
retain exact evidence. Raw execution receipts and unchanged frozen artifacts
remain private; no snapshot material is included in this frontend result.

The accepted source/build result remains 71 passing focused tests and a passing
production build. Full typecheck still has the disclosed 34 inherited errors /
67 warnings, with zero introduced errors. No CI/merge or real wallet/ledger
repayment is inferred from publication. No liquidation hold, reserve activation,
funded test or unrelated financial workflow was released. Customer consent,
completed payment proof and refreshed debt/balances are still needed to claim
a successful customer repayment; this release does not claim that no other
borrower could have transacted independently.
