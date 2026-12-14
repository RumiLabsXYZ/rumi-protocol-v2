//! One-shot correction for vault 207, liquidation event 513415. Ledger
//! blocks 180–182 consumed 1,711,000,000 units from a 1,710,000,000 budget.
//! Block 180 was also credited to the wrong asset. The original deposit,
//! event and legacy receipt index must remain intact.
use super::{
    call_ledger_transfer_exact, transfer_error_proves_no_effect, with_state, with_state_mut,
    Account, AssetType, DepositType, LedgerError, Principal, TransferArg, TransferOutcome,
    TreasuryAction,
};
use crate::state::TreasuryState;
use candid::{CandidType, Deserialize, Nat};

const TREASURY: &str = "tlg74-oiaaa-aaaap-qrd6a-cai";
const BACKEND: &str = "tfesu-vyaaa-aaaap-qrd7a-cai";
const LEDGER: &str = "efmc5-wyaaa-aaaar-qb3wa-cai";
const DEPOSIT: u64 = 2076;
const EVENT: u64 = 1854;
const CREDIT_TIME: u64 = 1_791_482_028_615_987_624;
const MISCLASSIFIED: u64 = 3_385_043;
const SHORTFALL: u64 = 1_000_000;
const FEE: u64 = 1_000_000;
const MEMO: &[u8] = b"rumi:ckDOGE:207:180:v1";

#[derive(Clone, Debug, CandidType, Deserialize, PartialEq, Eq)]
pub enum RepairStatus {
    // Includes lost callbacks. Every status is terminal for dispatch.
    Submitted,
    Confirmed(Nat),
    Rejected(String),
    Ambiguous,
}

#[derive(Clone, Debug, CandidType, Deserialize, PartialEq, Eq)]
pub struct CkDogeRepair {
    controller: Principal,
    deposit_id: u64,
    event_id: u64,
    reversed_icp_e8s: u64,
    ledger: Principal,
    recipient: Principal,
    amount: u64,
    fee: u64,
    memo: Vec<u8>,
    created_at_time: u64,
    status: RepairStatus,
}

pub fn receipt(s: &TreasuryState) -> Result<Option<CkDogeRepair>, String> {
    let bytes = s.ckdoge_207_repair.get();
    if bytes.is_empty() {
        return Ok(None);
    }
    candid::decode_one(bytes)
        .map(Some)
        .map_err(|_| "Unreadable ckDOGE repair receipt".into())
}

fn persist(s: &mut TreasuryState, row: &CkDogeRepair) {
    // Trap on failure to roll back the entire message, including the book entry.
    s.ckdoge_207_repair
        .set(candid::encode_one(row).expect("encode repair"))
        .expect("persist repair");
}

fn check(s: &TreasuryState, canister: Principal, caller: Principal) -> Result<(), String> {
    if canister != Principal::from_text(TREASURY).unwrap()
        || caller == Principal::anonymous()
        || s.get_config().is_paused
        || s.active_withdrawal_intent().is_some()
        || !s.ckdoge_207_repair.get().is_empty()
    {
        return Err("Repair unavailable or previously submitted; inspect receipt".into());
    }
    let d = s.deposits.get(&DEPOSIT).ok_or("Missing original deposit")?;
    let e = s
        .events
        .get(&EVENT)
        .ok_or("Missing original deposit event")?;
    if d.id != DEPOSIT
        || d.asset_type != AssetType::ICP
        || d.deposit_type != DepositType::LiquidationFee
        || d.block_index != 180
        || d.amount != MISCLASSIFIED
        || d.timestamp != CREDIT_TIME
        || d.memo.is_some()
        || e.id != EVENT
        || e.timestamp != CREDIT_TIME
        || e.caller != Principal::from_text(BACKEND).unwrap()
        || !matches!(
            e.action,
            TreasuryAction::Deposit {
                asset_type: AssetType::ICP,
                deposit_type: DepositType::LiquidationFee,
                amount: MISCLASSIFIED
            }
        )
    {
        return Err("Original treasury credit does not match block 180".into());
    }
    Ok(())
}

fn reserve(
    s: &mut TreasuryState,
    canister: Principal,
    caller: Principal,
    now: u64,
    treasury: Nat,
    backend: Nat,
    fee: Nat,
) -> Result<CkDogeRepair, String> {
    check(s, canister, caller)?;
    if treasury != Nat::from(MISCLASSIFIED)
        || backend != Nat::from(99_000_000u64)
        || fee != Nat::from(FEE)
    {
        return Err("ckDOGE balances or fee changed; reconcile before proceeding".into());
    }
    let row = CkDogeRepair {
        controller: caller,
        deposit_id: DEPOSIT,
        event_id: EVENT,
        reversed_icp_e8s: MISCLASSIFIED,
        ledger: Principal::from_text(LEDGER).unwrap(),
        recipient: Principal::from_text(BACKEND).unwrap(),
        amount: SHORTFALL,
        fee: FEE,
        memo: MEMO.to_vec(),
        created_at_time: now,
        status: RepairStatus::Submitted,
    };
    // Correct a false book credit independently of whether the subsequent
    // ckDOGE transfer succeeds. No ICP is sent. Never restore the false credit.
    let b = s
        .balances
        .get(&AssetType::ICP)
        .ok_or("Missing ICP balance")?;
    if b.total.checked_sub(b.reserved) != Some(b.available) || b.available < MISCLASSIFIED {
        return Err("Cannot reverse the ICP credit".into());
    }
    s.withdraw(AssetType::ICP, MISCLASSIFIED)?;
    persist(s, &row);
    Ok(row)
}

fn transfer(row: &CkDogeRepair) -> TransferArg {
    TransferArg {
        from_subaccount: None,
        to: Account::from(row.recipient),
        amount: row.amount.into(),
        fee: Some(row.fee.into()),
        memo: Some(row.memo.clone().into()),
        created_at_time: Some(row.created_at_time),
    }
}

fn classify(result: Result<TransferOutcome, LedgerError>) -> RepairStatus {
    match result {
        Ok(TransferOutcome::Applied(block) | TransferOutcome::Duplicate(block)) => {
            RepairStatus::Confirmed(block.into())
        }
        Ok(TransferOutcome::ConfirmedUnrepresentable(block)) => {
            RepairStatus::Confirmed(block.parse().expect("decimal Nat"))
        }
        Err(LedgerError::Ledger(e)) if transfer_error_proves_no_effect(&e) => {
            RepairStatus::Rejected(format!("{e:?}"))
        }
        Err(_) => RepairStatus::Ambiguous,
    }
}

async fn balance(ledger: Principal, account: Principal) -> Result<Nat, String> {
    let (value,): (Nat,) = ic_cdk::call(ledger, "icrc1_balance_of", (Account::from(account),))
        .await
        .map_err(|_| "Could not verify ckDOGE balance")?;
    Ok(value)
}

pub async fn execute() -> Result<CkDogeRepair, String> {
    let canister = ic_cdk::id();
    let controller = ic_cdk::caller();
    with_state(|s| check(s, canister, controller))?;
    let ledger = Principal::from_text(LEDGER).unwrap();
    let (fee,): (Nat,) = ic_cdk::call(ledger, "icrc1_fee", ())
        .await
        .map_err(|_| "Could not verify ckDOGE fee")?;
    let treasury = balance(ledger, canister).await?;
    let backend = balance(ledger, Principal::from_text(BACKEND).unwrap()).await?;
    if !ic_cdk::api::is_controller(&controller) {
        return Err("Controller authorization changed".into());
    }
    let mut row = with_state_mut(|s| {
        reserve(
            s,
            canister,
            controller,
            ic_cdk::api::time(),
            treasury,
            backend,
            fee,
        )
    })?;
    row.status = classify(call_ledger_transfer_exact(row.ledger, transfer(&row)).await);
    with_state_mut(|s| persist(s, &row));
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{init_state, restore_state};
    use crate::types::{DepositRecord, TreasuryInitArgs};
    fn treasury() -> Principal {
        Principal::from_text(TREASURY).unwrap()
    }
    fn actor() -> Principal {
        Principal::self_authenticating([7; 32])
    }

    fn fixture() {
        init_state(TreasuryInitArgs {
            controller: actor(),
            icp_ledger: actor(),
            icusd_ledger: actor(),
            ckbtc_ledger: None,
            ckusdt_ledger: None,
            ckusdc_ledger: None,
        });
        with_state_mut(|s| {
            s.next_deposit_id = DEPOSIT;
            s.next_event_id = EVENT;
            s.add_deposit(DepositRecord {
                id: 0,
                asset_type: AssetType::ICP,
                deposit_type: DepositType::LiquidationFee,
                amount: MISCLASSIFIED,
                block_index: 180,
                timestamp: CREDIT_TIME,
                memo: None,
            });
            s.push_event_at(
                Principal::from_text(BACKEND).unwrap(),
                TreasuryAction::Deposit {
                    asset_type: AssetType::ICP,
                    deposit_type: DepositType::LiquidationFee,
                    amount: MISCLASSIFIED,
                },
                CREDIT_TIME,
            );
            s.restore_balance(&AssetType::ICP, 500);
        });
    }
    fn attempt() -> Result<CkDogeRepair, String> {
        with_state_mut(|s| {
            reserve(
                s,
                treasury(),
                actor(),
                123,
                MISCLASSIFIED.into(),
                99_000_000u64.into(),
                FEE.into(),
            )
        })
    }
    #[test]
    fn ckdoge_preserves_history_and_blocks_second_attempt_after_upgrade() {
        fixture();
        let mut row = attempt().unwrap();
        let args = transfer(&row);
        assert_eq!(
            args.to,
            Account::from(Principal::from_text(BACKEND).unwrap())
        );
        assert_eq!(args.from_subaccount, None);
        assert_eq!(args.fee, Some(Nat::from(1_000_000u64)));
        assert_eq!(args.amount, Nat::from(1_000_000u64));
        assert_eq!(args.created_at_time, Some(123));
        assert_eq!(args.memo, Some(MEMO.to_vec().into()));
        for status in [
            RepairStatus::Submitted,
            RepairStatus::Ambiguous,
            RepairStatus::Rejected("no effect".into()),
            RepairStatus::Confirmed(186u64.into()),
        ] {
            row.status = status;
            with_state_mut(|s| persist(s, &row));
            restore_state();
            assert_eq!(with_state(receipt).unwrap().as_ref(), Some(&row));
            assert!(attempt().is_err());
            with_state(|s| {
                assert_eq!(s.balances[&AssetType::ICP].total, 500);
                assert_eq!(s.balances[&AssetType::ICP].available, 500);
                assert_eq!(s.deposits.get(&DEPOSIT).unwrap().amount, MISCLASSIFIED);
                assert_eq!(s.events.get(&EVENT).unwrap().timestamp, CREDIT_TIME);
            });
        }
    }
    #[test]
    fn ckdoge_rejects_changed_evidence_and_fee_before_debit() {
        fixture();
        with_state_mut(|s| {
            assert!(check(s, treasury(), Principal::anonymous()).is_err());
            assert!(check(s, actor(), actor()).is_err());
            for (t, b, f) in [
                (MISCLASSIFIED + 1, 99_000_000u64, FEE),
                (MISCLASSIFIED, 100_000_000, FEE),
                (MISCLASSIFIED, 99_000_000, FEE + 1),
            ] {
                assert!(
                    reserve(s, treasury(), actor(), 123, t.into(), b.into(), f.into()).is_err()
                );
            }
            let mut d = s.deposits.get(&DEPOSIT).unwrap();
            d.block_index = 181;
            s.deposits.insert(DEPOSIT, d);
        });
        assert!(attempt().is_err());
        assert_eq!(with_state(receipt).unwrap(), None);
        assert_eq!(
            with_state(|s| s.balances[&AssetType::ICP].available),
            MISCLASSIFIED + 500
        );
    }
    #[test]
    fn ckdoge_classifies_ledger_receipts() {
        assert_eq!(
            classify(Ok(TransferOutcome::Duplicate(186))),
            RepairStatus::Confirmed(186u64.into())
        );
        assert_eq!(
            classify(Ok(TransferOutcome::Applied(186))),
            RepairStatus::Confirmed(186u64.into())
        );
        assert_eq!(
            classify(Err(LedgerError::Transport("timeout".into()))),
            RepairStatus::Ambiguous
        );
        assert!(matches!(
            classify(Err(LedgerError::Ledger(
                crate::TransferError::InsufficientFunds {
                    balance: 0u64.into()
                }
            ))),
            RepairStatus::Rejected(_)
        ));
    }
}
