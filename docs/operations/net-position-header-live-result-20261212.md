# Compact Net Position header — live result, December 12, 2026

The approved compact header is deployed at https://app.rumiprotocol.com/vaults, version **1797112919613**. The Net Position label is mint, the signed dollar amount is larger and neutral, supporting collateral/debt/CR metrics are quieter, and health warnings remain visible. The info button opens a small accessible overlay for Vault equity, Stability Pool and 3USD in wallet; Escape and outside interaction dismiss it without moving content.

The release changes only PositionStrip and its rendered tests. Existing calculations, pool valuation, refresh/session protections and the live XRP signer correction are preserved. The XRP Vaults node remains byte-identical: `04657df20e09b806f51d193d5a4e5e80ee4c05bc80a7b764dd3f9c451590b8f3`.

## Exact source and artifact

- Served predecessor: main `f2935362b15ccdf31210eaf8ae10b1404f64757d`, version `1797110187509`.
- Header source: `e4df86c8c5696fdf0166164083c8fea10815c638`, tree `40e37387c42eef2f5540d483f68fc99cb1a1df90`. Its two header blobs equal browser-tested `634e5ba6`; all other paths equal the served predecessor.
- PR [#682](https://github.com/RumiLabsXYZ/rumi-protocol-v2/pull/682), merged as `edc09a37abb50c61a8f92926ef1bfdd79f778a0d` after required green checks.
- Frozen artifact: 763 physical files, 11,397,808 bytes, 490 compression pairs verified. Manifest SHA256 `6eec3d636a00c0839228f96f5760946c3b51598de6f7d2716682ee5ccd65287b`.
- Entry SHA256 `b0a37ef7b90ed7b490fb368c0d7adbeed6d5fad164b2cdd42b5faa7510beae90`. Exact additive plan SHA256 `6a9d3aab211f68223bcdebc2b79e8fde80f3b46a0d2b1bfa811816c6f4b3b899`.

## Verification and publication

19 mocked component cases passed on `4dffdc93`. A subsequent CSS-only three-token contrast adjustment was covered by 12 actual synthetic browser scenarios at 1440, 390 and 320px: normal, negative, unknown and pool-only values; keyboard/outside dismissal; no clipping, overflow or layout shift. These are retained complementary proofs. A successful browser cleanup record omitted an optional failure key; the wrapper reported a KeyError while browser native0 and all 12 observations passed. Independent reconciliation preserved that raw wrapper failure and verified all owned processes/profile closed without replay. Earlier execution-permission and missing-private-TMP stops collected zero observations and remain retained.

One current-source production build passed, including auth and discovery postbuild checks. Required CI run [49032026625](https://github.com/RumiLabsXYZ/rumi-protocol-v2/actions/runs/49032026625), attempt 1, passed its sole standard public-runner frontend job. Actual checkout `4a53329197169437f588e90eb3bc6fcd6291cec9` has ordered parents `[f2935362,e4df86c8]` and the exact source tree.

Stage batch 730 created 32 immutable keys and set 96 encodings. Actual typed inputs and returned chunk IDs match 1,016,048 bytes of frozen content. After staged content and old-state preservation passed, activation batch 731 set only six entry/version encodings, 5,864 bytes. No deletion, property change, permission grant, canister reinstall, backend or pool action occurred. Six predecessor entry bodies were archived; rollback was unnecessary.

Final readback verified 102 stored encodings and 39 public checks. All 2,661 old keys, properties and unplanned encodings are preserved; final inventory is 2,693 keys / 5,260 encodings. Module, controllers and protected auth/domain/discovery bodies remain unchanged. Independent public verification matched 12 actual anonymous TLS-verified bodies, including root and Vaults entries, actual app-manifest mapping, new header JavaScript/CSS and unchanged XRP node. Independent final inventory reconciliation passed separately.

Independent public proof SHA256: `00f760e60c61aa8130a5dbdd52b84642a68cc5e2e27986e768cabacbe50db57d`. Independent preservation proof SHA256: `c835c92e8c32446bb92d5ad5461d8a9f162cf3242c07a2a4e5d9f2691d0b92ff`. Both files are included unchanged.

## Limits and case status

This proves software delivery and public route reachability. Real account display, customer wallet consent, XRP settlement and customer balances were not exercised. All browser amounts were synthetic. No economic change or financial action was made. The existing case record is updated; live Lookout customer-card publication is not claimed because the existing scoped identity lacks that board access.

The frozen artifact, raw failures, publication receipts and rollback bodies remain retained privately. Public finite receipts and their exact hashes are in [the evidence index](evidence/net-position-header-release-20261212/evidence-index.json). No further build, test, CI or publication is required for this release.
