# ckDOGE retirement and vault 203

## Mainnet evidence on December 14, 2026

The owner needs to close debt-free vault 203 without subsidizing another vault's liquidation. The reported 0.99 is the shared backend default balance. The ledger fee is 1,000,000 koinu and matches configuration. Recheck the ledger before any payment. A different balance, fee, recipient or unaccounted transaction invalidates the settlement calculation.

[NNS motion 144151](https://ic-api.internetcomputer.org/api/v3/proposals/144151) executed October 4 at 08:46:47 UTC. The motion itself made no software changes. The subsequent scan through proposal 145694 and minter events 0–242 found no implementation disabling minting. The withdrawal window lasts three months from disablement. A published snapshot and Foundation custody follow, with claims for 12 months from the snapshot. Separate proposals stop services. No calendar deadline was established. The observed 50 ckDOGE withdrawal minimum exceeds these balances. Returning ckDOGE does not redeem native DOGE.

## Ledger reconciliation

Ledger efmc5-wyaaa-aaaar-qb3wa-cai has eight decimals. Inspection of transactions 0–185 found no archived range or funded non-default subaccount for the configured Rumi canisters. Only the backend and treasury held ckDOGE.

| Evidence | Accounting in koinu |
| --- | --- |
| Vault 203 events 459997, 459998, 498343 and 507920 | Block 139 credited 6,900,000,000. Borrowing was repaid at icUSD block 36973. Block 177 paid 6,799,000,000 plus 1,000,000 fee. Remaining claim 100,000,000. |
| Vault 207 event 489828 | Block 155 credited 1,710,000,000. After block 177 the shared balance was 1,810,000,000. |
| Vault 207 liquidation event 513415 | Blocks 180, 181 and 182 share created_at_time 1791482025669305036. Net payouts were 3,385,043 to treasury, 1,612,913,284 to liquidator and 91,701,673 to borrower. Three fees brought the total to 1,711,000,000. |
| Backend after block 182 | 99,000,000 held against 100,000,000. No later backend debit or credit through block 185. |
| Treasury deposit 2076 and event 1854 | Block 180 sent the entire protocol allocation and charged its fee on top. The treasury also credited 3,385,043 units to ICP by mistake. |

The historical unsupported-token fallback was removed in 4f281e1e. The installed backend holds unsupported fees and deducts ledger fees from supported gross liquidation allocations. Neither change corrected these historical balances.

One of 31 open vaults held ckDOGE, with zero debt and interest. The global pending transfer metric, pending treasury collateral count and unsupported receipt list were empty. The remaining bot claim concerned vault 175. Stable reserves showed only ckUSDC and ckUSDT. The pool held zero ckDOGE. All 12 positions and pool events 0–4834 showed no ckDOGE gains or claims. The pending claim query is owner-scoped. Two backend log entries 607132–607133 near an ICP redemption failed to decode. These are limits on the event scan. Pool registration event 4834 changed Active to Sunset with mainnet readback. Earlier opt-in records still contribute to displayed legacy capacity until the pool upgrade.

## Approved reconciliation pending execution

1. Recheck the exact ledger history, vault and treasury records. Use only the reviewed treasury release. Require a null repair receipt, no active withdrawal and the expected balances. Keep the original deposit, event and legacy receipt index. Reverse 3,385,043 e8s on the ICP books only. At sampling, ICP available would go from 463,423,460 to 460,038,417 against 605,086,377 on ledger. No ICP moves. The remaining difference is unexplained.
2. Only with explicit funding authority invoke repair_ckdoge_207 once. Treasury pays 1,000,000 to tfesu-vyaaa-aaaap-qrd7a-cai and 1,000,000 in fees. Inspect get_ckdoge_207_repair and verify the ledger block, memo, timestamp, accounts, amount, fee and balances independently. Stop on uncertainty. A rejected transfer does not undo the correction to ICP accounting. No automatic retry.
3. Require 100,000,000 in custody and an unchanged sole claim. After the reviewed backend upgrade the owner signs withdraw_and_close_vault(203). Expect 99,000,000 net and a 1,000,000 fee. Independently verify the block, closure events, zero vaults, zero custody and no pending transfers. For a lost reply, the owner may present a candidate ledger block to reconcile_owner_withdrawal. It verifies the exact tuple without resending. Absent positive proof the withdrawal remains locked.
4. Treasury retains 1,385,043 after funding. Rob directed the treasury to hold the remainder pending a destination. No arbitrary recipient or second transfer is included in the repair.
5. After settlement verify pool retirement, no selectable product or minter integration, accessible historical records and no DOGE price polling. Preserve the installed e4d5b47d backend repayment and XRP behavior. Follow the drained upgrade runbook, preserve the SP liquidation pause and archive and verify the designated full snapshot before any authorized replacement.

## Other ICRC accounts

All nine live fees and decimal precisions matched configuration. At 08:22 UTC the backend default account minus open collateral was zero for ckBTC, ckETH, nICP and ckXAUT. Differences in native units were ICP −363,142,232, EXE −1,100,000, BOB −61,968,259 and ckSOL +52,901. This comparison excludes other accounts and external claims. It establishes neither causation nor spendable surplus. Investigate those ledgers separately. No cross-asset funding or change to their balances is authorized by this record.
