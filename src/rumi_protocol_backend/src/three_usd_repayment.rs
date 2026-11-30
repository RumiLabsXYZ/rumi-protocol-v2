//! Borrower-owned 3USD repayment. No liquidation or collateral movement.
//! A retained ICRC-2 tuple excludes the vault until exact settlement is known.
use candid::{CandidType, Nat, Principal};
use icrc_ledger_types::icrc1::account::Account;
use icrc_ledger_types::icrc2::transfer_from::{TransferFromArgs, TransferFromError};
use num_traits::ToPrimitive;
use serde::{Deserialize, Serialize};

use crate::{
    numeric::ICUSD,
    state::{mutate_state, read_state, State, ThreeUsdReserveIngressTuple},
    ProtocolError,
};

const SCALE: u128 = 1_000_000_000_000_000_000;
const QUOTE_TTL_NS: u64 = 5 * 60 * 1_000_000_000;
const MAX_OWNERS: usize = 10_000;

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreeUsdRepaymentArg {
    pub vault_id: u64,
    pub operation_id: u64,
    pub ledger: Principal,
    pub max_three_usd_e8s: u64,
    pub min_debt_reduction_e8s: u64,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreeUsdRepaymentQuote {
    pub vault_id: u64,
    pub owner: Principal,
    pub ledger: Principal,
    pub max_three_usd_e8s: u64,
    pub three_usd_amount_e8s: u64,
    pub debt_reduction_e8s: u64,
    pub debt_e8s: u64,
    pub virtual_price_e18: Nat,
    pub ledger_fee_e8s: u64,
    pub expires_at_ns: u64,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThreeUsdRepaymentPhase {
    Submitted,
    Completed,
    Rejected,
    NeedsReconciliation,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreeUsdRepaymentReceipt {
    pub operation_id: u64,
    pub vault_id: u64,
    pub ledger: Principal,
    pub three_usd_amount_e8s: u64,
    pub debt_reduction_e8s: u64,
    pub phase: ThreeUsdRepaymentPhase,
    pub block_index: Option<Nat>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    pub owner: Principal,
    pub request: ThreeUsdRepaymentArg,
    pub quote: ThreeUsdRepaymentQuote,
    pub tuple: ThreeUsdReserveIngressTuple,
    pub receipt: ThreeUsdRepaymentReceipt,
}

impl Journal {
    pub fn blocks_vault(&self) -> bool {
        matches!(
            self.receipt.phase,
            ThreeUsdRepaymentPhase::Submitted | ThreeUsdRepaymentPhase::NeedsReconciliation
        )
    }
}

fn err(message: impl Into<String>) -> ProtocolError {
    ProtocolError::GenericError(message.into())
}

fn definitive_rejection(error: &TransferFromError, first_dispatch: bool) -> bool {
    first_dispatch
        && matches!(
            error,
            TransferFromError::BadFee { .. }
                | TransferFromError::BadBurn { .. }
                | TransferFromError::InsufficientFunds { .. }
                | TransferFromError::InsufficientAllowance { .. }
                | TransferFromError::CreatedInFuture { .. }
        )
}

/// Integer-only floor value and ceiling payment: never credit unfunded debt.
pub fn amounts(debt: u64, maximum: u64, price: u128) -> Result<(u64, u64), ProtocolError> {
    if debt == 0 || maximum == 0 || price == 0 {
        return Err(err("Debt, 3USD amount and virtual price must be positive"));
    }
    let value = u128::from(maximum)
        .checked_mul(price)
        .ok_or_else(|| err("3USD value overflow"))?
        / SCALE;
    let covered = value.min(u128::from(debt)) as u64;
    if covered == 0 {
        return Err(err("3USD amount has no repayable value"));
    }
    if covered < crate::vault::REPAY_RESIDUAL_THRESHOLD_E8S && covered != debt {
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: crate::vault::REPAY_RESIDUAL_THRESHOLD_E8S,
        });
    }
    let numerator = u128::from(covered) * SCALE;
    let payment = numerator / price + u128::from(numerator % price != 0);
    let payment = u64::try_from(payment).map_err(|_| err("3USD payment overflow"))?;
    if payment == 0 || payment > maximum {
        return Err(err("3USD payment exceeds authorization"));
    }
    Ok((payment, covered))
}

fn check_vault(
    state: &State,
    vault_id: u64,
    owner: Option<Principal>,
) -> Result<(), ProtocolError> {
    let vault = state
        .vault_id_to_vaults
        .get(&vault_id)
        .ok_or_else(|| err("Vault not found"))?;
    if owner.is_some_and(|p| p != vault.owner) {
        return Err(ProtocolError::CallerNotOwner);
    }
    if state.frozen {
        return Err(ProtocolError::TemporarilyUnavailable(
            "Protocol is frozen".into(),
        ));
    }
    if state
        .get_collateral_status(&vault.collateral_type)
        .is_some_and(|status| !status.allows_repay())
    {
        return Err(err("Repayment is not allowed for this collateral type"));
    }
    // Even an expired XRP reservation may retain an already-burned proof.
    // New 3USD repayment cannot compete with that proof-bound completion.
    if state.sp_xrp_absorb_preflights.contains_key(&vault_id) {
        return Err(err(
            "Reconcile the existing XRP liquidation reservation before 3USD repayment",
        ));
    }
    if vault.bot_processing || state.bot_claims.contains_key(&vault_id) {
        return Err(err("Vault has an unresolved bot liquidation"));
    }
    Ok(())
}

pub fn quote_in_state(
    state: &State,
    vault_id: u64,
    maximum: u64,
    price: u128,
    now: u64,
) -> Result<ThreeUsdRepaymentQuote, ProtocolError> {
    check_vault(state, vault_id, None)?;
    let vault = &state.vault_id_to_vaults[&vault_id];
    let ledger = state
        .three_pool_canister
        .ok_or_else(|| err("3USD pool is not configured"))?;
    let debt = state
        .plan_single_vault_accrual(vault_id, now)
        .map_err(|_| err("Current vault debt cannot be quoted"))?
        .map(|(debt, _)| debt.to_u64())
        .unwrap_or(vault.borrowed_icusd_amount.to_u64());
    let (payment, covered) = amounts(debt, maximum, price)?;
    Ok(ThreeUsdRepaymentQuote {
        vault_id,
        owner: vault.owner,
        ledger,
        max_three_usd_e8s: maximum,
        three_usd_amount_e8s: payment,
        debt_reduction_e8s: covered,
        debt_e8s: debt,
        virtual_price_e18: Nat::from(price),
        ledger_fee_e8s: 0,
        expires_at_ns: now.saturating_add(QUOTE_TTL_NS),
    })
}

/// Public replicated read; client quotes carry no authority to debit anyone.
pub async fn quote(vault_id: u64, maximum: u64) -> Result<ThreeUsdRepaymentQuote, ProtocolError> {
    let ledger = read_state(|s| {
        check_vault(s, vault_id, None)?;
        s.three_pool_canister
            .ok_or_else(|| err("3USD pool is not configured"))
    })?;
    let price = crate::management::three_pool_virtual_price(ledger)
        .await
        .map_err(err)?;
    let fee = crate::management::get_ledger_fee(ledger)
        .await
        .map_err(err)?;
    if fee != 0 {
        return Err(err("Nonzero 3USD ledger fees are unsupported"));
    }
    read_state(|s| {
        if s.three_pool_canister != Some(ledger) {
            return Err(err("3USD pool changed during quote"));
        }
        quote_in_state(s, vault_id, maximum, price, ic_cdk::api::time())
    })
}

pub fn existing(
    state: &State,
    owner: Principal,
    request: &ThreeUsdRepaymentArg,
) -> Result<Option<Journal>, ProtocolError> {
    if owner == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    if request.operation_id == 0 {
        return Err(err("Repayment operation ID must be nonzero"));
    }
    if let Some(row) = state.three_usd_repayments.get(&owner) {
        if row.request.operation_id == request.operation_id {
            if &row.request != request {
                return Err(err(
                    "Repayment operation ID is already bound to different arguments",
                ));
            }
            return Ok(Some(row.clone()));
        }
        if row.blocks_vault() {
            return Err(err(
                "Reconcile the existing 3USD repayment before starting another",
            ));
        }
        if request.operation_id < row.request.operation_id {
            return Err(err("Stale 3USD repayment operation ID"));
        }
    } else if state.three_usd_repayments.len() >= MAX_OWNERS {
        return Err(err("3USD repayment journal capacity exhausted"));
    }
    Ok(None)
}

fn save(state: &mut State, journal: Journal) {
    crate::storage::record_pending_payout_event(
        &crate::event::PendingPayoutEvent::BorrowerThreeUsdRepayment {
            journal: journal.clone(),
        },
    );
    state.three_usd_repayments.insert(journal.owner, journal);
}

pub fn admit(
    state: &mut State,
    owner: Principal,
    protocol: Principal,
    request: ThreeUsdRepaymentArg,
    price: u128,
    now: u64,
) -> Result<Journal, ProtocolError> {
    if let Some(row) = existing(state, owner, &request)? {
        return Ok(row);
    }
    check_vault(state, request.vault_id, Some(owner))?;
    if !crate::event::record_borrow_interest_accrual(state, request.vault_id, now) {
        return Err(err(
            "Current vault interest cannot be recorded before payment",
        ));
    }
    let quote = quote_in_state(
        state,
        request.vault_id,
        request.max_three_usd_e8s,
        price,
        now,
    )?;
    if quote.ledger != request.ledger {
        return Err(err(
            "Authorized 3USD ledger does not match the configured pool",
        ));
    }
    if quote.debt_reduction_e8s < request.min_debt_reduction_e8s.min(quote.debt_e8s) {
        return Err(err(
            "3USD valuation is below the authorized minimum debt reduction",
        ));
    }
    let pending = state
        .three_usd_repayments
        .values()
        .filter(|row| row.blocks_vault())
        .try_fold(0u64, |total, row| {
            total.checked_add(row.quote.three_usd_amount_e8s)
        })
        .ok_or_else(|| err("3USD reserve capacity exhausted"))?;
    state
        .protocol_3usd_reserves
        .checked_add(pending)
        .and_then(|n| n.checked_add(quote.three_usd_amount_e8s))
        .ok_or_else(|| err("3USD reserve capacity exhausted"))?;
    let nonce = state.next_op_nonce_at(now);
    let row = Journal {
        owner,
        request: request.clone(),
        tuple: ThreeUsdReserveIngressTuple {
            spender_owner: protocol,
            spender_subaccount: None,
            source: Account {
                owner,
                subaccount: None,
            },
            destination: Account {
                owner: protocol,
                subaccount: None,
            },
            amount_e8s: quote.three_usd_amount_e8s,
            fee_e8s: Some(0),
            ledger_fee_e8s: 0,
            memo: nonce.to_be_bytes(),
            created_at_time_ns: now,
            op_nonce: nonce,
            parent_absorb_id: request.operation_id,
        },
        receipt: ThreeUsdRepaymentReceipt {
            operation_id: request.operation_id,
            vault_id: request.vault_id,
            ledger: quote.ledger,
            three_usd_amount_e8s: quote.three_usd_amount_e8s,
            debt_reduction_e8s: quote.debt_reduction_e8s,
            phase: ThreeUsdRepaymentPhase::Submitted,
            block_index: None,
            error: None,
        },
        quote,
    };
    save(state, row.clone());
    Ok(row)
}

fn hold(
    owner: Principal,
    message: String,
    block: Option<Nat>,
) -> Result<ThreeUsdRepaymentReceipt, ProtocolError> {
    mutate_state(|s| {
        let mut row = s
            .three_usd_repayments
            .get(&owner)
            .cloned()
            .ok_or_else(|| err("Repayment journal missing"))?;
        row.receipt.phase = ThreeUsdRepaymentPhase::NeedsReconciliation;
        row.receipt.error = Some(message);
        if block.is_some() {
            row.receipt.block_index = block;
        }
        save(s, row.clone());
        Ok(row.receipt)
    })
}

pub fn commit(
    state: &mut State,
    expected: &Journal,
    block: u64,
    now: u64,
) -> Result<(ThreeUsdRepaymentReceipt, ICUSD, Principal), ProtocolError> {
    let mut row = state
        .three_usd_repayments
        .get(&expected.owner)
        .cloned()
        .ok_or_else(|| err("Repayment journal missing"))?;
    if row.request != expected.request || row.tuple != expected.tuple {
        return Err(err("Repayment binding changed"));
    }
    if row.receipt.phase == ThreeUsdRepaymentPhase::Completed {
        return Ok((row.receipt, ICUSD::new(0), Principal::anonymous()));
    }
    let vault = state
        .vault_id_to_vaults
        .get(&row.request.vault_id)
        .ok_or_else(|| err("Repayment vault disappeared"))?;
    if vault.owner != row.owner
        || vault.borrowed_icusd_amount.to_u64() < row.quote.debt_reduction_e8s
    {
        return Err(err(
            "Repayment vault changed; exact receipt requires reconciliation",
        ));
    }
    let collateral = vault.collateral_type;
    if !row.blocks_vault() {
        return Err(err("Repayment was rejected before payment"));
    }
    state
        .protocol_3usd_reserves
        .checked_add(row.quote.three_usd_amount_e8s)
        .ok_or_else(|| err("3USD reserve capacity exhausted"))?;
    state
        .borrower_3usd_reserves_by_ledger
        .get(&row.quote.ledger)
        .copied()
        .unwrap_or(0)
        .checked_add(row.quote.three_usd_amount_e8s)
        .ok_or_else(|| err("3USD borrower reserve capacity exhausted"))?;
    let interest = crate::event::record_three_usd_repayed_to_vault(
        state,
        row.request.vault_id,
        ICUSD::new(row.quote.debt_reduction_e8s),
        block,
        row.quote.ledger,
        row.quote.three_usd_amount_e8s,
        row.request.operation_id,
        row.owner,
        now,
    );
    row.receipt.phase = ThreeUsdRepaymentPhase::Completed;
    row.receipt.block_index = Some(Nat::from(block));
    row.receipt.error = None;
    save(state, row.clone());
    Ok((row.receipt, interest, collateral))
}

async fn prove_and_commit(
    row: Journal,
    candidate: Nat,
) -> Result<ThreeUsdRepaymentReceipt, ProtocolError> {
    let Some(index) = candidate.0.to_u64() else {
        return hold(
            row.owner,
            "3USD block index exceeds the proof API range".into(),
            Some(candidate),
        );
    };
    let proof = crate::icrc3_proof::fetch_icrc3_block_direct(row.quote.ledger, index)
        .await
        .and_then(|block| {
            crate::icrc3_proof::validate_three_usd_reserve_ingress_block(&block, &row.tuple)
        });
    if let Err(error) = proof {
        return hold(
            row.owner,
            format!("Exact 3USD receipt not verified: {error}"),
            Some(candidate),
        );
    }
    match mutate_state(|s| commit(s, &row, index, ic_cdk::api::time())) {
        Ok((receipt, interest, collateral)) => {
            // This routine reserves every distribution tuple synchronously
            // before its first await, in the same callback as the debt commit.
            let _ = crate::treasury::distribute_interest(interest, collateral).await;
            Ok(receipt)
        }
        Err(error) => hold(
            row.owner,
            format!("Verified payment needs reconciliation: {error:?}"),
            Some(candidate),
        ),
    }
}

pub async fn execute(
    request: ThreeUsdRepaymentArg,
) -> Result<ThreeUsdRepaymentReceipt, ProtocolError> {
    let owner = ic_cdk::caller();
    let previous = read_state(|s| existing(s, owner, &request))?;
    let first_dispatch = previous.is_none();
    if let Some(row) = &previous {
        if !row.blocks_vault() {
            return Ok(row.receipt.clone());
        }
    }
    let _caller = crate::guard::GuardPrincipal::new(owner, "three_usd_repayment")?;
    let _vault = crate::guard::VaultLiquidationGuard::new_for_three_usd_repayment(
        request.vault_id,
        owner,
        request.operation_id,
    )?;
    let row = if let Some(row) = previous {
        row
    } else {
        read_state(|s| check_vault(s, request.vault_id, Some(owner)))?;
        crate::vault::reject_active_xrp_sp_absorb_preflight(request.vault_id, ic_cdk::api::time())?;
        let ledger = read_state(|s| s.three_pool_canister)
            .ok_or_else(|| err("3USD pool is not configured"))?;
        if ledger != request.ledger {
            return Err(err("Authorized 3USD ledger changed; refresh the quote"));
        }
        let price = crate::management::three_pool_virtual_price(ledger)
            .await
            .map_err(err)?;
        let fee = crate::management::get_ledger_fee(ledger)
            .await
            .map_err(err)?;
        if fee != 0 {
            return Err(err("Nonzero 3USD ledger fees are unsupported"));
        }
        mutate_state(|s| {
            if s.three_pool_canister != Some(ledger) {
                return Err(err("3USD pool changed before payment"));
            }
            let now = ic_cdk::api::time();
            admit(s, owner, ic_cdk::id(), request, price, now)
        })?
    };
    if let Some(block) = row.receipt.block_index.clone() {
        return prove_and_commit(row, block).await;
    }
    // A retry can only send this exact deduplicated tuple. After the original
    // window it holds for a positive proof, never creates a new timestamp.
    let args = TransferFromArgs {
        spender_subaccount: row.tuple.spender_subaccount,
        from: row.tuple.source,
        to: row.tuple.destination,
        amount: Nat::from(row.tuple.amount_e8s),
        fee: Some(Nat::from(0u64)),
        memo: Some(icrc_ledger_types::icrc1::transfer::Memo(
            row.tuple.memo.to_vec().into(),
        )),
        created_at_time: Some(row.tuple.created_at_time_ns),
    };
    let result: Result<(Result<Nat, TransferFromError>,), _> =
        ic_cdk::call(row.quote.ledger, "icrc2_transfer_from", (args,)).await;
    match result {
        Ok((Ok(block),))
        | Ok((Err(TransferFromError::Duplicate {
            duplicate_of: block,
        }),)) => prove_and_commit(row, block).await,
        Ok((Err(error),)) if definitive_rejection(&error, first_dispatch) => mutate_state(|s| {
            let mut rejected = row.clone();
            rejected.receipt.phase = ThreeUsdRepaymentPhase::Rejected;
            rejected.receipt.error = Some(format!("{error:?}"));
            save(s, rejected.clone());
            Ok(rejected.receipt)
        }),
        other => hold(
            row.owner,
            format!("Payment outcome requires exact reconciliation: {other:?}"),
            None,
        ),
    }
}

pub async fn reconcile(
    operation_id: u64,
    block: Nat,
) -> Result<ThreeUsdRepaymentReceipt, ProtocolError> {
    let owner = ic_cdk::caller();
    if owner == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    let row = read_state(|s| s.three_usd_repayments.get(&owner).cloned())
        .ok_or_else(|| err("Repayment journal not found"))?;
    if row.request.operation_id != operation_id {
        return Err(err("Repayment operation ID mismatch"));
    }
    if !row.blocks_vault() {
        return Ok(row.receipt);
    }
    let _vault = crate::guard::VaultLiquidationGuard::new_for_three_usd_repayment(
        row.request.vault_id,
        owner,
        operation_id,
    )?;
    prove_and_commit(row, block).await
}

/// Borrower funds in the protocol default account are never free SP refund liquidity.
/// Reserve the whole uncertain incoming tuple until it is either proven or rejected.
pub fn default_account_obligation(state: &State, ledger: Principal) -> Option<u128> {
    state
        .three_usd_repayments
        .values()
        .filter(|row| row.blocks_vault() && row.quote.ledger == ledger)
        .try_fold(
            u128::from(
                state
                    .borrower_3usd_reserves_by_ledger
                    .get(&ledger)
                    .copied()
                    .unwrap_or(0),
            ),
            |sum, row| sum.checked_add(u128::from(row.quote.three_usd_amount_e8s)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn owner() -> Principal {
        Principal::from_slice(&[10])
    }
    fn pool() -> Principal {
        Principal::from_slice(&[20])
    }
    fn protocol() -> Principal {
        Principal::from_slice(&[30])
    }
    fn setup(debt: u64) -> State {
        let mut state = State::default();
        state.three_pool_canister = Some(pool());
        state.vault_id_to_vaults.insert(
            1,
            crate::vault::Vault {
                owner: owner(),
                vault_id: 1,
                collateral_amount: 500_000_000,
                borrowed_icusd_amount: ICUSD::new(debt),
                collateral_type: state.icp_ledger_principal,
                last_accrual_time: 0,
                accrued_interest: ICUSD::new(0),
                bot_processing: false,
            },
        );
        state
    }
    fn request(maximum: u64) -> ThreeUsdRepaymentArg {
        ThreeUsdRepaymentArg {
            vault_id: 1,
            operation_id: 1,
            ledger: pool(),
            max_three_usd_e8s: maximum,
            min_debt_reduction_e8s: 0,
        }
    }
    fn admitted(state: &mut State, maximum: u64) -> Journal {
        admit(state, owner(), protocol(), request(maximum), SCALE, 0).unwrap()
    }

    #[test]
    fn valuation_uses_floor_value_and_ceiling_payment() {
        assert_eq!(
            amounts(100_000_000, 200_000_000, SCALE * 11 / 10).unwrap(),
            (90_909_091, 100_000_000)
        );
        assert_eq!(
            amounts(200_000_000, 100_000_000, SCALE * 11 / 10).unwrap(),
            (100_000_000, 110_000_000)
        );
        assert_eq!(
            amounts(100_000_000, 200_000_000, SCALE * 9 / 10).unwrap(),
            (111_111_112, 100_000_000)
        );
        for price in [SCALE / 3, SCALE * 11 / 10, SCALE * 3] {
            let (paid, credit) = amounts(123_456_789, 999_999_999, price).unwrap();
            assert!(u128::from(paid) * price / SCALE >= u128::from(credit));
            assert!(paid <= 999_999_999);
            assert!(u128::from(paid - 1) * price / SCALE < u128::from(credit));
        }
    }

    #[test]
    fn invalid_zero_overflow_and_unfunded_dust_fail_before_payment() {
        for (d, m, p) in [
            (0, 1, SCALE),
            (1, 0, SCALE),
            (1, 1, 0),
            (u64::MAX, u64::MAX, u128::MAX),
        ] {
            assert!(amounts(d, m, p).is_err());
        }
        assert!(amounts(100_000_000, 1, SCALE).is_err());
        assert_eq!(amounts(1, 1, SCALE).unwrap(), (1, 1));
    }

    #[test]
    fn auth_conflicting_id_and_held_operation_cannot_allocate_new_payment() {
        let mut s = setup(200_000_000);
        assert!(admit(
            &mut s,
            Principal::anonymous(),
            protocol(),
            request(100_000_000),
            SCALE,
            0
        )
        .is_err());
        assert!(admit(&mut s, pool(), protocol(), request(100_000_000), SCALE, 0).is_err());
        let row = admitted(&mut s, 100_000_000);
        let counter = s.op_nonce_counter;
        assert_eq!(
            admit(
                &mut s,
                owner(),
                protocol(),
                row.request.clone(),
                SCALE * 2,
                99
            )
            .unwrap(),
            row
        );
        assert_eq!(s.op_nonce_counter, counter);
        assert!(existing(
            &s,
            owner(),
            &ThreeUsdRepaymentArg {
                operation_id: 2,
                ..row.request.clone()
            }
        )
        .is_err());
        assert!(existing(
            &s,
            owner(),
            &ThreeUsdRepaymentArg {
                max_three_usd_e8s: 42,
                ..row.request
            }
        )
        .is_err());
    }

    #[test]
    fn slippage_owner_frozen_and_bot_checks_run_before_admission() {
        let mut s = setup(200_000_000);
        let mut arg = request(100_000_000);
        arg.min_debt_reduction_e8s = 110_000_000;
        assert!(admit(&mut s, owner(), protocol(), arg, SCALE, 0).is_err());
        s.frozen = true;
        assert!(admit(&mut s, owner(), protocol(), request(100_000_000), SCALE, 0).is_err());
        s.frozen = false;
        s.vault_id_to_vaults.get_mut(&1).unwrap().bot_processing = true;
        assert!(admit(&mut s, owner(), protocol(), request(100_000_000), SCALE, 0).is_err());
        assert!(s.three_usd_repayments.is_empty());
    }

    #[test]
    fn signed_ledger_and_even_expired_xrp_reservations_fail_closed() {
        let mut s = setup(200_000_000);
        let mut arg = request(100_000_000);
        arg.ledger = protocol();
        assert!(admit(&mut s, owner(), protocol(), arg, SCALE, 0).is_err());
        s.sp_xrp_absorb_preflights.insert(
            1,
            crate::state::StoredXrpSpAbsorbPreflight {
                caller: pool(),
                vault_id: 1,
                icusd_burn_e8s: 100_000_000,
                total_to_seize_drops: 1000,
                collateral_received_drops: 900,
                collateral_price_e8s: 100_000_000,
                expires_at_ns: 0,
            },
        );
        assert!(admit(&mut s, owner(), protocol(), request(100_000_000), SCALE, 1).is_err());
        assert!(s.three_usd_repayments.is_empty());
    }

    #[test]
    fn lower_remaining_debt_caps_the_authorized_slippage_floor_and_payment() {
        let mut s = setup(100_000_000);
        let row = admit(
            &mut s,
            owner(),
            protocol(),
            ThreeUsdRepaymentArg {
                min_debt_reduction_e8s: 200_000_000,
                ..request(200_000_000)
            },
            SCALE,
            0,
        )
        .unwrap();
        assert_eq!(row.tuple.amount_e8s, 100_000_000);
        assert_eq!(row.quote.debt_reduction_e8s, 100_000_000);
    }

    #[test]
    fn retained_tuple_survives_upgrade_and_excludes_all_other_vault_operations() {
        let mut s = setup(200_000_000);
        let row = admitted(&mut s, 100_000_000);
        assert_eq!(
            row.tuple.source,
            Account {
                owner: owner(),
                subaccount: None
            }
        );
        assert_eq!(
            row.tuple.destination,
            Account {
                owner: protocol(),
                subaccount: None
            }
        );
        assert_eq!(row.tuple.spender_owner, protocol());
        assert_eq!(row.tuple.fee_e8s, Some(0));
        let mut bytes = Vec::new();
        ciborium::ser::into_writer(&s, &mut bytes).unwrap();
        let restored: State = ciborium::de::from_reader(bytes.as_slice()).unwrap();
        assert_eq!(
            existing(&restored, owner(), &row.request)
                .unwrap()
                .unwrap()
                .tuple,
            row.tuple
        );
        assert!(restored.has_unresolved_sp_liquidation_for_vault(1));
        crate::state::replace_state(restored);
        assert!(crate::guard::VaultLiquidationGuard::new(1).is_err());
        assert!(
            crate::guard::VaultLiquidationGuard::new_for_three_usd_repayment(1, pool(), 1).is_err()
        );
        assert!(
            crate::guard::VaultLiquidationGuard::new_for_three_usd_repayment(1, owner(), 1).is_ok()
        );
    }

    #[test]
    fn partial_repayment_credits_reserves_once_and_never_seizes_collateral() {
        let mut s = setup(200_000_000);
        s.vault_id_to_vaults.get_mut(&1).unwrap().accrued_interest = ICUSD::new(20_000_000);
        let row = admitted(&mut s, 100_000_000);
        let (receipt, interest, _) = commit(&mut s, &row, 123, 0).unwrap();
        assert_eq!(interest.0, 10_000_000);
        assert_eq!(receipt.phase, ThreeUsdRepaymentPhase::Completed);
        assert_eq!(
            s.vault_id_to_vaults[&1].borrowed_icusd_amount.0,
            100_000_000
        );
        assert_eq!(s.vault_id_to_vaults[&1].collateral_amount, 500_000_000);
        assert_eq!(s.protocol_3usd_reserves, 100_000_000);
        assert_eq!(s.borrower_3usd_reserves_by_ledger[&pool()], 100_000_000);
        assert_eq!(commit(&mut s, &row, 123, 0).unwrap().1 .0, 0);
        assert_eq!(s.protocol_3usd_reserves, 100_000_000);
    }

    #[test]
    fn full_repayment_preserves_vault_and_collateral_and_receipt_after_close() {
        let mut s = setup(100_000_000);
        let row = admitted(&mut s, 200_000_000);
        let receipt = commit(&mut s, &row, 123, 0).unwrap().0;
        assert_eq!(s.vault_id_to_vaults[&1].borrowed_icusd_amount.0, 0);
        assert_eq!(s.vault_id_to_vaults[&1].collateral_amount, 500_000_000);
        s.vault_id_to_vaults.remove(&1);
        assert_eq!(commit(&mut s, &row, 123, 0).unwrap().0, receipt);
    }

    #[test]
    fn uncertain_receipts_are_not_available_as_sp_refund_liquidity() {
        let mut s = setup(200_000_000);
        let row = admitted(&mut s, 100_000_000);
        assert_eq!(default_account_obligation(&s, pool()), Some(100_000_000));
        commit(&mut s, &row, 123, 0).unwrap();
        assert_eq!(default_account_obligation(&s, pool()), Some(100_000_000));
        s.three_usd_repayments
            .get_mut(&owner())
            .unwrap()
            .request
            .operation_id = 5;
        assert!(existing(&s, owner(), &request(100_000_000)).is_err());
        // Backing is retained independently of the per-owner receipt window.
        s.three_usd_repayments.clear();
        assert_eq!(default_account_obligation(&s, pool()), Some(100_000_000));
        assert_eq!(
            crate::management::three_usd_legacy_refund_fee_buffer_sufficient(&s, pool(), 0, 0),
            Some(true)
        );
    }

    #[test]
    fn no_effect_reply_after_lost_reply_never_releases_a_payment_hold() {
        for error in [
            TransferFromError::InsufficientAllowance {
                allowance: Nat::from(0u64),
            },
            TransferFromError::BadFee {
                expected_fee: Nat::from(1u64),
            },
        ] {
            assert!(definitive_rejection(&error, true));
            assert!(!definitive_rejection(&error, false));
        }
        assert!(!definitive_rejection(&TransferFromError::TooOld, true));
        assert!(!definitive_rejection(
            &TransferFromError::TemporarilyUnavailable,
            true
        ));
    }

    #[test]
    fn exact_positive_proof_binds_owner_spender_amount_time_memo_and_destination() {
        let mut s = setup(200_000_000);
        let row = admitted(&mut s, 100_000_000);
        let block = crate::icrc3_proof::DecodedBlock {
            btype: Some("2xfer".into()),
            op: "xfer".into(),
            from: Some(row.tuple.source),
            to: Some(row.tuple.destination),
            spender: Some(Account {
                owner: protocol(),
                subaccount: None,
            }),
            amount: u128::from(row.tuple.amount_e8s),
            fee: Some(0),
            created_at_time: Some(row.tuple.created_at_time_ns),
            memo: Some(row.tuple.memo.to_vec()),
        };
        assert!(
            crate::icrc3_proof::validate_three_usd_reserve_ingress_block(&block, &row.tuple)
                .is_ok()
        );
        for selector in 0..7 {
            let mut bad = block.clone();
            match selector {
                0 => {
                    bad.from = Some(Account {
                        owner: pool(),
                        subaccount: None,
                    })
                }
                1 => {
                    bad.to = Some(Account {
                        owner: pool(),
                        subaccount: None,
                    })
                }
                2 => bad.spender = None,
                3 => bad.amount += 1,
                4 => bad.fee = Some(1),
                5 => bad.created_at_time = Some(1),
                _ => bad.memo = Some(vec![9; 16]),
            }
            assert!(
                crate::icrc3_proof::validate_three_usd_reserve_ingress_block(&bad, &row.tuple)
                    .is_err(),
                "selector {selector}"
            );
        }
    }

    #[test]
    fn old_state_without_new_fields_and_new_journal_round_trip() {
        let s = setup(100_000_000);
        let mut value = ciborium::Value::serialized(&s).unwrap();
        if let ciborium::Value::Map(fields) = &mut value {
            fields.retain(|(k, _)| !matches!(k, ciborium::Value::Text(name) if name == "three_usd_repayments" || name == "borrower_3usd_reserves_by_ledger"));
        }
        let mut old_bytes = Vec::new();
        ciborium::ser::into_writer(&value, &mut old_bytes).unwrap();
        let decoded: State = ciborium::de::from_reader(old_bytes.as_slice()).unwrap();
        assert!(decoded.three_usd_repayments.is_empty());
        assert!(decoded.borrower_3usd_reserves_by_ledger.is_empty());
    }
}
