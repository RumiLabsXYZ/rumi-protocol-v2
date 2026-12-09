# XRP claim-form feedback — live result

The fix is deployed and publicly reachable on [Vaults](https://app.rumiprotocol.com/vaults), version `1796801852704`. Public root, Vaults entry, version, app route manifest, root layout and corrected component `/_app/immutable/nodes/61.uU26UkNl.js` match the frozen build byte for byte. No customer withdrawal or settlement was attempted or verified.

Progress and errors now remain beside the active form; pending buttons say Submitting or Checking. An uncertain result keeps an adjacent Check claim status action, and another payout requires fresh owner-scoped state. Blank optional destination tags remain accepted. Services, owner/session/replay guards, receipt verification and backend are unchanged. The original customer's stopped-submission cause remains unverified.

[PR #680](https://github.com/RumiLabsXYZ/rumi-protocol-v2/pull/680) merged at `3fbb34f83edb0a5824302a5cdafdf674c2b482bb`, with the exact tested tree. One baseline reproduction plus 17 candidate checks passed. Required [CI 48254111852](https://github.com/RumiLabsXYZ/rumi-protocol-v2/actions/runs/48254111852), attempt 1, and one production frontend build passed, including auth/domain/discovery checks. Earlier setup/resource aborts collected no passing assertions and remain preserved.

Stage726 added33 immutable keys/99 encodings. Following full staged verification, activation727 replaced only six entry/version encodings. Every call returned native0; actual typed inputs and returned chunk IDs matched frozen bytes. Final verification checked105 content bodies and40 public served checks. All2596 prior keys/properties/unplanned encodings are preserved; final2629keys/5068encodings. Module/controllers/existingCommitpermission and protectedauth/discovery are unchanged. No rollback, deletion, backend/pool/permission or financial action.

Artifact manifest SHA256 `b8665468b7a2ef8f16e08d8baac9ec66a9df3f9ef81427a8f6d4d2447ef28ba0`; dispatch SHA256 `25161356ef8f1e6e9846f4d0d78db17ef4b8165d1709128cd1ea644766d0e71e`; entry SHA256 `6a8204df998b89f41cb15e891766c19b170018f19d43b26f104410e69d1a9548`. See [sanitized evidence](evidence/xrp-claim-feedback-20261208/delivery-summary.json).

The existing local customer-case result is updated. Live Lookout publication was not performed: the scoped reader exposes only the security board, and the ordinary frontend publisher identity was rejected with “board read access required.” No permission change or alternate access was attempted after that rejection.

Cody independently fetched 68 public bodies across the bounded Vaults layout/page dependency graph (60 JS modules plus CSS, route entries and four protected files). Every body matched frozen bytes; the actual Vaults mapping and all four new feedback markers passed. [Unchanged independent proof](evidence/xrp-claim-feedback-20261208/independent-public-vaults-verification.json), SHA256 `6ca8cec4053fcf9d4befe0822826af80fb45caa2213dde29e8333b1dc17a0c8d`.

Cody also independently reconciled all old keys/properties/unplanned encodings and all 99 new plus six entry encodings against the frozen manifest: [unchanged final preservation proof](evidence/xrp-claim-feedback-20261208/independent-final-preservation.json), SHA256 `ae89d1e611ba1869ef1a87a98e0825f5b8b51134270aacce0ff766075811e806`.
