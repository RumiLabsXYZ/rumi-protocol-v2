# ckStable Max correction — December 4, 2026

The reported Vault 51 failure has a confirmed source defect: Max reserves only one ckStable ledger fee, while the click-owned OISY path always approves before the backend pulls the tokens. Approval and transfer each cost one cent. A sufficient existing allowance can avoid approval for other wallets; the corrected quote conservatively reserves both fees for either path.

Source fix: `2ae94c81bd524b87fff6dc55aca8b6b7cf258d52`, branch `codex/ckstable-repay-max-20261204`, based on the actual served frontend source `3f637be76d28a97996b497071ed5231ac72eee93`. This serves borrowers who want to use Max to reduce debt without repeatedly spending approval fees on unaffordable attempts. The screenshot supports the reported input/error, but does not establish whether an approval was charged or debt changed. Customer success remains unknown.

## Verified cause and exact amounts

Anonymous public queries returned `10_000 : nat` for both ckUSDC and ckUSDT `icrc1_fee`, and `0.01 : float64` for `get_ckstable_repay_fee`. Thus the current surcharge is **1%**, not the source default of 0.05%. [Public fee receipts](evidence/ckstable-repay-max-20261204/public-fees.json).

Fresh public HTTP reads of the entry, version and repayment chunk match the retained December 2 artifact byte for byte. Version is `1796279139384`; entry SHA256 is `368b4e5277b6f51b6f85bcb2d52f330cda9ef1b165345b5049393c1189cd70d7`; repayment chunk `BxGr-T4x.js` SHA256 is `eb5f4378cbafe31dd99dbab56debaf4c7ac27a81650c27ac86a5d83d880201dc`. This binds the examined one-fee formula to the served release. [Byte comparison](evidence/ckstable-repay-max-20261204/served-baseline.json).

At 1%, an explicitly **synthetic** raw wallet balance of `400_531_464` reproduces displayed Max `396.555904`. The entered `396.555900` requires `396_555_900` base + `3_965_559` protocol surcharge + `20_000` approval/transfer fees = `400_541_459`, short by `9_995` raw units (`0.009995 ckUSDC`). The corrected Max is `396.546003`, whose total debit is `400_531_463`, leaving one raw unit. These are offline reproduction values, **not a live balance observation or a recommended retry amount**. The active surcharge at the screenshot time was not independently established.

## Change and verification

Max now uses the selected token's raw balance, reserves two ledger fees, applies the surcharge with integer division, caps the authorization against debt or the existing bounded full-claim cushion, and formats six decimals without a float conversion. It covers ceiling-rounded surcharge while the backend truncates surcharge, conservatively retaining at most one extra raw unit. Missing or invalid fees disable stable submission; a valid zero fee works. Both UI admission and submission compare the parsed bigint with the exact cap, including a regression where adjacent raw amounts have identical `Number` representations.

Backend source `stable_repay_pull_e6s` rounds principal upward after capping the authorized payment to debt, then truncates the surcharge. `transfer_stable_from` performs the incoming transfer; both approval paths leave `fee: []` to the ledger. OISY always approves on its click-owned signer; non-OISY reuses a sufficient allowance. No signing, allowance, backend, Candid, liquidation, icUSD repayment or 3USD recovery implementation changed.

Four focused files pass **91 tests**: exact reported-amount reconstruction; both stable tokens in the actual mounted Vault 51 claim pane; exact bound-API arguments; OISY approval plus backend-pull fee simulation; sufficient allowance reuse; zero/unloaded fee; debt/claim caps; existing icUSD, wallet-session and 3USD cases. New regressions failed against the old behavior before the fix. Independent bounded arithmetic/flow source reviews passed after correcting the identified float admission boundary. `git diff --check` passes.

Full `svelte-check` is **not green**: 34 errors and 67 warnings. The served source was checked with identical warm dependencies; all 101 diagnostic identities match after ignoring shifted line numbers, with zero introduced or removed diagnostics. [Comparison](evidence/ckstable-repay-max-20261204/typecheck-comparison.json). [Verification summary and exact test command](evidence/ckstable-repay-max-20261204/verification-summary.json).

## Handoff and remaining boundary

Recommend integrating this narrow frontend correction through Merritt's existing release lane. Keep Ellis's separate net-position/banner work under its existing ownership. Review the delta against `3f637be7`; do not replace already-served features with stale main. The source is implemented and offline tested; no production build, CI, merge, upload, activation, permission change, private balance query, wallet interaction or funded repayment occurred. A later release should recheck public fees against the fixed one-cent reserve and preserve the existing release holds.

Production build/publication and a refreshed, explicitly authorized customer transaction remain separate. Inspect any uncertain prior approval/payment outcome before retrying; this source fix does not reconcile it. Broad suites, repeated reviews and additional harness work were deferred under demo-first policy. Disk inventory showed 6% free; guarded cleanup found zero eligible worktrees and removed zero. One isolated worktree and existing warm dependencies were used; no dependencies were installed.

Proposed durable lesson for the existing persona/catalog owner: validate affordable authorization in the same exact raw units later signed, and budget every ledger operation on the actual wallet path. No persona or memory file was changed.
