use crate::event::{
    record_add_margin_to_vault, record_open_vault, record_repayed_to_vault,
};
use crate::guard::{GuardPrincipal, VaultLiquidationGuard};
use crate::logs::INFO;
use crate::management;
use crate::management::{
    transfer_collateral_from, transfer_icusd_from, transfer_stable_from,
};
use crate::numeric::{Ratio, UsdIcp, ICP, ICUSD};
use crate::state::{
    PendingMarginTransfer, VaultCollateralPullJournal, VaultCollateralPullPhase,
    VaultCollateralPullRequest, VaultOperationResult,
};
use crate::state::{compute_redemption_fee_with_rate, Mode, RedemptionSimulationPlan, State};
use crate::GuardError;
use crate::DEBUG;
use crate::{
    mutate_state, read_state, PreparedRedemptionOffer, ProtocolError, RedeemQuotedRequest,
    RedemptionError, RedemptionOfferRefreshError, RedemptionPayoutStatus, RedemptionPreview,
    RedemptionQueue, RedemptionQueueEntry, RedemptionQuote, RedemptionResult,
    StabilityPoolLiquidationResult, StableTokenType, SuccessWithFee, VaultArgWithToken,
    DUST_THRESHOLD,
};
use candid::{CandidType, Deserialize, Principal};
use ic_canister_log::log;
use icrc_ledger_types::icrc2::transfer_from::TransferFromError;
use rust_decimal::prelude::{FromPrimitive, ToPrimitive};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// One ten-minute maximum-age contract shared by quote display, ranking refresh,
/// and pre/post-pull verification. This matches XRC's existing hard ceiling.
const REDEMPTION_PRICE_MAX_AGE_NS: u64 = 10 * 60 * 1_000_000_000;
pub(crate) const MAX_REDEMPTION_PRICE_CANDIDATES: usize = 64;
const MAX_REDEMPTION_OFFER_REFRESH_PASSES: usize = 2;
const MAX_LST_EXTERNAL_CALLS_PER_REFRESH: usize = 2;
const MAX_REDEMPTION_OFFER_REFRESH_TARGETS_PER_PASS: usize = MAX_REDEMPTION_PRICE_CANDIDATES + 1; // one off-set ICP source dependency
const REDEMPTION_OFFER_REFRESH_COOLDOWN_NS: u64 = 300 * 1_000_000_000;
const REDEMPTION_OFFER_REFRESH_LEASE_NS: u64 = 300 * 1_000_000_000;
// Deliberately loose upper bound: two passes over at most 64 candidates plus
// one ICP dependency target, at most two source calls per direct refresh
// (LstWrapped's initial call plus one catch-up), plus two ICP XRC calls and two
// possible ICP-coupled LST waves. At most one ICP target is included per pass
// even when it is both a candidate and an LST dependency. `fetch_icp_rate`
// couples at most 64 LSTs, each with the same two-call ceiling. This is 518
// calls maximum.
const MAX_REDEMPTION_OFFER_EXTERNAL_CALLS: usize = (MAX_REDEMPTION_OFFER_REFRESH_PASSES
    * MAX_REDEMPTION_OFFER_REFRESH_TARGETS_PER_PASS
    * MAX_LST_EXTERNAL_CALLS_PER_REFRESH)
    + MAX_REDEMPTION_OFFER_REFRESH_PASSES
    + (MAX_REDEMPTION_OFFER_REFRESH_PASSES
        * MAX_REDEMPTION_PRICE_CANDIDATES
        * MAX_LST_EXTERNAL_CALLS_PER_REFRESH);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RedemptionOfferRefreshGateState {
    next_token: u64,
    in_flight: Option<(u64, u64)>,
    cooldown_until_ns: u64,
}

impl RedemptionOfferRefreshGateState {
    fn try_acquire(&mut self, now_ns: u64) -> Result<u64, RedemptionOfferRefreshError> {
        if let Some((_, started_at_ns)) = self.in_flight {
            let elapsed = now_ns.saturating_sub(started_at_ns);
            if now_ns < started_at_ns || elapsed < REDEMPTION_OFFER_REFRESH_LEASE_NS {
                return Err(RedemptionOfferRefreshError::RefreshInProgress {
                    retry_after_ns: REDEMPTION_OFFER_REFRESH_LEASE_NS.saturating_sub(elapsed),
                });
            }
            // A suspended refresh may have lost its continuation. Expire its
            // lease; the token check in release prevents its late Drop from
            // clearing a newer owner's guard.
            self.in_flight = None;
        }
        if now_ns < self.cooldown_until_ns {
            return Err(RedemptionOfferRefreshError::RefreshCooldown {
                retry_after_ns: self.cooldown_until_ns - now_ns,
            });
        }

        self.next_token = self.next_token.wrapping_add(1).max(1);
        let token = self.next_token;
        self.in_flight = Some((token, now_ns));
        self.cooldown_until_ns = now_ns.saturating_add(REDEMPTION_OFFER_REFRESH_COOLDOWN_NS);
        Ok(token)
    }

    fn release(&mut self, token: u64) {
        if self.in_flight.map(|(current, _)| current) == Some(token) {
            self.in_flight = None;
        }
    }
}

thread_local! {
    /// The refresh lock/cooldown is transient because it controls public oracle
    /// work rather than financial state. A 300s owner-safe lease recovers a
    /// dropped continuation; refreshes are revalidated from current State.
    static REDEMPTION_OFFER_REFRESH_GATE: RefCell<RedemptionOfferRefreshGateState> =
        RefCell::new(RedemptionOfferRefreshGateState::default());
}

struct RedemptionOfferRefreshGuard(u64);

impl RedemptionOfferRefreshGuard {
    fn try_acquire(now_ns: u64) -> Result<Self, RedemptionOfferRefreshError> {
        REDEMPTION_OFFER_REFRESH_GATE.with(|gate| gate.borrow_mut().try_acquire(now_ns).map(Self))
    }
}

impl Drop for RedemptionOfferRefreshGuard {
    fn drop(&mut self) {
        REDEMPTION_OFFER_REFRESH_GATE.with(|gate| gate.borrow_mut().release(self.0));
    }
}

fn redemption_offer_refresh_cooldown_remaining(now_ns: u64) -> u64 {
    REDEMPTION_OFFER_REFRESH_GATE
        .with(|gate| gate.borrow().cooldown_until_ns.saturating_sub(now_ns))
}

/// Fee inputs frozen for one read-only queue calculation. The elapsed-hour
/// decay and per-collateral debt total are invariant across capacity probes;
/// snapshotting them avoids repeating a full debt-index scan and decay loop.
#[derive(Clone, Copy)]
struct RedemptionFeeSnapshot {
    total_debt: ICUSD,
    decayed_base_rate: Ratio,
    fee_floor: Ratio,
    fee_ceiling: Ratio,
}

impl RedemptionFeeSnapshot {
    fn fee(self, amount: ICUSD) -> Ratio {
        compute_redemption_fee_with_rate(
            amount,
            self.total_debt,
            self.decayed_base_rate,
            self.fee_floor,
            self.fee_ceiling,
        )
    }
}

fn redemption_fee_snapshot(
    state: &crate::state::State,
    collateral_type: &Principal,
    now: u64,
) -> RedemptionFeeSnapshot {
    let (total_debt, current_base_rate, fee_floor, fee_ceiling, last_redemption_time) = state
        .get_collateral_config(collateral_type)
        .map(|config| {
            (
                state.total_debt_for_collateral(collateral_type),
                config.current_base_rate,
                config.redemption_fee_floor,
                config.redemption_fee_ceiling,
                config.last_redemption_time,
            )
        })
        .unwrap_or((
            state.total_borrowed_icusd_amount(),
            state.current_base_rate,
            state.redemption_fee_floor,
            state.redemption_fee_ceiling,
            state.last_redemption_time,
        ));
    let elapsed_hours = (now - last_redemption_time) / 1_000_000_000 / 3600;
    RedemptionFeeSnapshot {
        total_debt,
        decayed_base_rate: current_base_rate * Ratio::new(dec!(0.94)).pow(elapsed_hours),
        fee_floor,
        fee_ceiling,
    }
}

fn redemption_simulation_plan(
    state: &crate::state::State,
    run: &crate::state::RedemptionRun,
) -> RedemptionSimulationPlan {
    let price = Decimal::from_f64_retain(run.price_usd).unwrap_or(Decimal::ZERO);
    state.prepare_redemption_simulation_for_vault_ids(
        UsdIcp::from(price),
        &run.collateral_type,
        &run.vault_ids,
    )
}

pub(crate) fn redemption_candidate_types(state: &crate::state::State) -> Vec<Principal> {
    let mut types = std::collections::BTreeSet::new();
    for vault in state.vault_id_to_vaults.values() {
        if vault.borrowed_icusd_amount == 0
            || vault.bot_processing
            || state.has_pending_nicp_claim(vault.vault_id)
            || state.has_unresolved_push_sweep_for_vault(vault.vault_id)
            || state.has_unresolved_sp_liquidation_for_vault(vault.vault_id)
            || crate::guard::is_vault_liquidating(vault.vault_id)
            || crate::xrpl_icusd::xrpl_vault_excluded(state, vault.vault_id)
        {
            continue;
        }
        let collateral_type = if vault.collateral_type == Principal::anonymous() {
            state.icp_collateral_type()
        } else {
            vault.collateral_type
        };
        let Some(config) = state.get_collateral_config(&collateral_type) else {
            continue;
        };
        if config.status.allows_redemption() && !config.is_native_xrp() {
            types.insert(collateral_type);
        }
    }
    types.into_iter().collect()
}

fn redemption_candidate_prices_are_fresh(
    state: &crate::state::State,
    candidates: &[Principal],
    now: u64,
) -> bool {
    candidates.iter().all(|collateral_type| {
        redemption_candidate_price_is_valid(state, collateral_type, now, true)
    })
}

fn stale_redemption_candidate_types(
    state: &crate::state::State,
    candidates: &[Principal],
    now: u64,
) -> Vec<Principal> {
    candidates
        .iter()
        .copied()
        .filter(|ct| !redemption_candidate_price_is_valid(state, ct, now, true))
        .collect()
}

fn is_icp_wrapped_lst(state: &crate::state::State, collateral_type: &Principal) -> bool {
    state
        .get_collateral_config(collateral_type)
        .is_some_and(|config| {
            matches!(
                &config.price_source,
                crate::state::PriceSource::LstWrapped { base_asset, .. }
                    if base_asset == "ICP"
            )
        })
}

fn cached_icp_source_is_fresh(state: &crate::state::State, now: u64) -> bool {
    state
        .last_icp_rate
        .is_some_and(|rate| rate.0 > Decimal::ZERO)
        && state
            .last_icp_timestamp
            .is_some_and(|timestamp| redemption_price_timestamp_is_fresh(timestamp, now))
}

#[derive(Clone, Debug)]
struct RedemptionOfferPriceRefreshSnapshot {
    candidates: Vec<Principal>,
    refresh_targets: Vec<Principal>,
    ranking_fresh: bool,
}

fn redemption_offer_price_refresh_snapshot(
    state: &crate::state::State,
    now: u64,
) -> RedemptionOfferPriceRefreshSnapshot {
    let candidates = redemption_candidate_types(state);
    let stale = stale_redemption_candidate_types(state, &candidates, now);
    let stale_icp_lst = stale
        .iter()
        .any(|collateral_type| is_icp_wrapped_lst(state, collateral_type));
    let mut refresh_targets = stale;

    // An LstWrapped candidate's value is derived from the cached ICP source,
    // even when there is no ICP-denominated vault in the candidate set. Add
    // that dependency once and put it first so the LST refresh observes the
    // newly accepted source timestamp. A direct ICP candidate is deduplicated.
    if stale_icp_lst && !cached_icp_source_is_fresh(state, now) {
        let icp_collateral_type = state.icp_collateral_type();
        refresh_targets.retain(|candidate| *candidate != icp_collateral_type);
        refresh_targets.insert(0, icp_collateral_type);
    }

    let ranking_fresh = redemption_ranking_is_fresh(state, &state.redemption_runs(), now);
    RedemptionOfferPriceRefreshSnapshot {
        candidates,
        refresh_targets,
        ranking_fresh,
    }
}

fn redemption_candidate_price_is_valid(
    state: &crate::state::State,
    collateral_type: &Principal,
    now: u64,
    require_fresh: bool,
) -> bool {
    state
        .get_collateral_config(collateral_type)
        .and_then(|config| Some((config.last_price?, config.last_price_timestamp?)))
        .map(|(price, timestamp)| {
            price.is_finite()
                && price > 0.0
                && timestamp <= now
                && (!require_fresh || now - timestamp <= REDEMPTION_PRICE_MAX_AGE_NS)
        })
        .unwrap_or(false)
}

fn redemption_price_timestamp_is_fresh(timestamp: u64, now: u64) -> bool {
    timestamp <= now && now - timestamp <= REDEMPTION_PRICE_MAX_AGE_NS
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RedemptionRunSnapshot {
    collateral_type: Principal,
    vault_ids: Vec<u64>,
    price_bits: u64,
    decimals: u8,
}

impl RedemptionRunSnapshot {
    fn capture(run: &crate::state::RedemptionRun) -> Self {
        Self {
            collateral_type: run.collateral_type,
            vault_ids: run.vault_ids.clone(),
            price_bits: run.price_usd.to_bits(),
            decimals: run.decimals,
        }
    }

    fn matches(&self, run: &crate::state::RedemptionRun) -> bool {
        self.collateral_type == run.collateral_type
            && self.vault_ids == run.vault_ids
            && self.price_bits == run.price_usd.to_bits()
            && self.decimals == run.decimals
    }
}

fn redemption_run_snapshot_error(
    expected: &RedemptionRunSnapshot,
    actual: &crate::state::RedemptionRun,
) -> Option<RedemptionError> {
    if expected.matches(actual) {
        None
    } else if expected.collateral_type != actual.collateral_type {
        Some(RedemptionError::RedemptionPriorityChanged {
            expected: expected.collateral_type,
            actual: actual.collateral_type,
        })
    } else {
        Some(RedemptionError::RedemptionQuoteUnavailable(
            "The selected collateral run or price changed during the icUSD pull.".to_string(),
        ))
    }
}

fn legacy_redemption_run_for_request(
    state: &crate::state::State,
    requested_collateral_type: Principal,
) -> Result<crate::state::RedemptionRun, ProtocolError> {
    let requested_collateral_type = if requested_collateral_type == Principal::anonymous() {
        state.icp_collateral_type()
    } else {
        requested_collateral_type
    };
    let run = state.redemption_runs().into_iter().next().ok_or_else(|| {
        ProtocolError::TemporarilyUnavailable(
            "No eligible collateral vaults are available for redemption.".to_string(),
        )
    })?;
    if run.collateral_type != requested_collateral_type {
        let requested_symbol = state
            .get_collateral_config(&requested_collateral_type)
            .and_then(|config| config.symbol.clone())
            .unwrap_or_else(|| requested_collateral_type.to_text());
        return Err(ProtocolError::GenericError(format!(
            "The next collateral is {}, but this request is for {}. Refresh the redemption page and review a new quote.",
            run.symbol, requested_symbol
        )));
    }
    Ok(run)
}

fn validate_legacy_reserve_spillover_asset(
    state: &crate::state::State,
    run: &crate::state::RedemptionRun,
) -> Result<(), ProtocolError> {
    let icp = state.icp_collateral_type();
    if run.collateral_type == icp {
        return Ok(());
    }
    Err(ProtocolError::GenericError(format!(
        "The next collateral is {}, but this reserve redemption can only spill over to ICP. Refresh the redemption page and review a new quote.",
        run.symbol
    )))
}

fn legacy_reserve_spillover_run(
    state: &crate::state::State,
    spillover_e8s: u64,
) -> Result<Option<crate::state::RedemptionRun>, ProtocolError> {
    if spillover_e8s == 0 {
        return Ok(None);
    }
    let run = state.redemption_runs().into_iter().next().ok_or_else(|| {
        ProtocolError::TemporarilyUnavailable(
            "No eligible collateral vaults are available for reserve spillover.".to_string(),
        )
    })?;
    validate_legacy_reserve_spillover_asset(state, &run)?;
    Ok(Some(run))
}

fn current_legacy_reserve_run_for_snapshot(
    state: &crate::state::State,
    expected: &RedemptionRunSnapshot,
) -> Option<crate::state::RedemptionRun> {
    let run = state.redemption_runs().into_iter().next()?;
    (expected.matches(&run) && validate_legacy_reserve_spillover_asset(state, &run).is_ok())
        .then_some(run)
}

fn current_fresh_legacy_reserve_run_for_snapshot(
    state: &crate::state::State,
    expected: &RedemptionRunSnapshot,
    now: u64,
) -> Option<crate::state::RedemptionRun> {
    let runs = state.redemption_runs();
    if !redemption_ranking_is_fresh(state, &runs, now) {
        return None;
    }
    let run = runs.into_iter().next()?;
    (expected.matches(&run) && validate_legacy_reserve_spillover_asset(state, &run).is_ok())
        .then_some(run)
}

fn reserve_spillover_raw_refund_budget(
    net_after_reserve_fee_e8s: u64,
    stable_paid_e6s: u64,
    rmr: Ratio,
) -> u64 {
    if rmr.0 <= Decimal::ZERO {
        return 0;
    }
    // Reserve payment is denominated in the already-RMR-scaled effective
    // amount. Convert it back with ceiling so a rounded raw refund cannot
    // overlap the raw icUSD budget attributable to the stable transfer.
    let stable_effective_e8s = Decimal::from(stable_paid_e6s) * Decimal::from(100u64);
    let stable_raw_e8s = (stable_effective_e8s / rmr.0)
        .ceil()
        .to_u64()
        .unwrap_or(net_after_reserve_fee_e8s);
    net_after_reserve_fee_e8s.saturating_sub(stable_raw_e8s)
}

fn redemption_tail_raw_refund(
    unconsumed_effective_e8s: Decimal,
    rmr: Ratio,
    raw_spillover_budget_e8s: u64,
) -> u64 {
    if unconsumed_effective_e8s <= Decimal::ZERO || rmr.0 <= Decimal::ZERO {
        return 0;
    }
    ((unconsumed_effective_e8s / rmr.0)
        .floor()
        .min(Decimal::from(raw_spillover_budget_e8s)))
    .to_u64()
    .unwrap_or(0)
}

fn redemption_raw_refund(
    raw_post_fee_budget_e8s: u64,
    consumed_effective_e8s: u64,
    rmr: Ratio,
    raw_refund_cap_e8s: u64,
) -> u64 {
    let unconsumed_effective = (Decimal::from(raw_post_fee_budget_e8s) * rmr.0
        - Decimal::from(consumed_effective_e8s))
    .max(Decimal::ZERO);
    redemption_tail_raw_refund(unconsumed_effective, rmr, raw_refund_cap_e8s)
}

fn reserve_spillover_snapshot_mismatch_refund(
    _spillover_e8s: u64,
    _rmr: Ratio,
    raw_spillover_budget_e8s: u64,
) -> u64 {
    // The stable leg has settled, but no native fee or debt consumption has
    // committed. Return the entire post-stable raw input budget.
    raw_spillover_budget_e8s
}

fn reserve_post_settlement_raw_refund(
    raw_post_reserve_fee_budget_e8s: u64,
    stable_paid_e6s: u64,
    committed_native_fee_e8s: u64,
    actual_native_consumed_e8s: u64,
    rmr: Ratio,
) -> u64 {
    if rmr.0 <= Decimal::ZERO {
        return 0;
    }

    // Convert all committed effective-value legs back to raw icUSD together.
    // A single ceiling avoids losing additional units to per-leg rounding.
    let effective_spent_e8s = Decimal::from(stable_paid_e6s) * Decimal::from(100u64)
        + Decimal::from(committed_native_fee_e8s)
        + Decimal::from(actual_native_consumed_e8s);
    let raw_spent = (effective_spent_e8s / rmr.0).ceil();
    let raw_spent = raw_spent.min(Decimal::from(raw_post_reserve_fee_budget_e8s));
    raw_post_reserve_fee_budget_e8s.saturating_sub(raw_spent.to_u64().unwrap_or(u64::MAX))
}

fn persist_rejected_redemption_refund(
    state: &mut crate::state::State,
    owner: Principal,
    burn_block_index: u64,
    amount_e8s: u64,
    op_nonce: u128,
) {
    state.pending_refunds.insert(
        burn_block_index,
        crate::state::PendingRefund {
            user: owner,
            amount_e8s,
            retry_count: 0,
            op_nonce,
        },
    );
}

fn reserve_redemption_admission_blocked(state: &crate::state::State) -> bool {
    !state.reserve_redemption_journals.is_empty()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReserveRedemptionRefundOutcome {
    Settled,
    DefinitiveNoEffect,
    AmbiguousOrUnstarted,
}

/// Persist the exact refund tuple before dispatch. A typed no-effect response
/// permits one exact retry; if that retry also has no effect, retain its tuple
/// in bounded history and renew the memo/time. First-attempt TooOld, rejects,
/// and GenericError remain ambiguous.
async fn refund_reserve_redemption(
    operation_id: u128,
    pull_block_index: u64,
    amount_e8s: u64,
) -> ReserveRedemptionRefundOutcome {
    let journal = mutate_state(|state| {
        let existing = state.reserve_redemption_journals.get(&operation_id)?.clone();
        if existing.pull_block_index != Some(pull_block_index) || amount_e8s == 0 {
            return None;
        }
        if existing.phase == crate::state::ReserveRedemptionPhase::RefundNoEffect {
            // A typed ledger rejection proves the original attempt had no
            // effect. Retry only the exact previously persisted transfer.
            if existing.refund_amount_e8s != Some(amount_e8s)
                || existing.refund_ledger != Some(existing.pull_ledger)
            {
                return None;
            }
            return state.begin_reserve_redemption_refund_retry(operation_id, &existing);
        }
        let full_refund = amount_e8s == existing.icusd_amount_e8s;
        let allowed = if full_refund {
            existing.phase == crate::state::ReserveRedemptionPhase::PayoutNoEffect
        } else {
            matches!(existing.phase,
                crate::state::ReserveRedemptionPhase::PayoutSettled
                    | crate::state::ReserveRedemptionPhase::TreasuryFeeSettled
                    | crate::state::ReserveRedemptionPhase::TreasuryFeeNoEffect)
        };
        if !allowed {
            return None;
        }
        let refund_nonce = state.next_op_nonce();
        let row = state.reserve_redemption_journals.get_mut(&operation_id)?;
        let expected = existing.clone();
        if row != &expected {
            return None;
        }
        row.refund_ledger = Some(row.pull_ledger);
        row.refund_amount_e8s = Some(amount_e8s);
        row.refund_memo = Some(refund_nonce.to_be_bytes().to_vec());
        row.refund_created_at_time_ns = Some(management::nonce_to_created_at_time(refund_nonce));
        row.refund_op_nonce = Some(refund_nonce);
        row.phase = crate::state::ReserveRedemptionPhase::RefundSubmitted;
        Some(row.clone())
    });
    let Some(journal) = journal else {
        return ReserveRedemptionRefundOutcome::AmbiguousOrUnstarted;
    };
    match management::transfer_reserve_redemption_refund(&journal).await {
        Ok(refund_block) => {
            log!(INFO,
                "[redeem_reserves] icUSD refund settled for operation {} (pull block {}, refund block {}, amount {})",
                operation_id, pull_block_index, refund_block, amount_e8s
            );
            if mutate_state(|state| {
                state.mark_reserve_redemption_refund_settled(
                    operation_id,
                    &journal,
                    refund_block,
                )
            }) {
                ReserveRedemptionRefundOutcome::Settled
            } else {
                ReserveRedemptionRefundOutcome::AmbiguousOrUnstarted
            }
        }
        Err(error) => {
            if let management::DurableTransferError::LedgerNoEffect(_) = &error {
                mutate_state(|state| {
                    state.mark_reserve_redemption_refund_no_effect(
                        operation_id,
                        &journal,
                    )
                });
            }
            log!(INFO,
                "[redeem_reserves] icUSD refund attempt did not settle for operation {} (pull block {}, amount {}): {:?}",
                operation_id, pull_block_index, amount_e8s, error
            );
            if matches!(error, management::DurableTransferError::LedgerNoEffect(_)) {
                ReserveRedemptionRefundOutcome::DefinitiveNoEffect
            } else {
                ReserveRedemptionRefundOutcome::AmbiguousOrUnstarted
            }
        }
    }
}

/// Continue every journal phase from persisted evidence. Each dispatch is
/// preceded by an exact-row CAS and every callback is likewise guarded by the
/// snapshot that was submitted, so reconciliation can safely win a race.
async fn continue_reserve_redemption(
    operation_id: u128,
) -> Result<Option<crate::ReserveRedemptionResult>, ProtocolError> {
    use crate::state::{ReserveRedemptionPhase as P, ReserveRedemptionReceiptLeg as Leg};
    loop {
        let Some(journal) = read_state(|state| state.reserve_redemption_journals.get(&operation_id).cloned()) else {
            return Ok(None);
        };
        match journal.phase {
            P::PullSubmitted => return Err(ProtocolError::TemporarilyUnavailable(
                "The icUSD pull remains unresolved; reconcile its exact ledger receipt before continuing.".into(),
            )),
            P::PullSettled => {
                if journal.payout_amount_e6s == 0 {
                    if mutate_state(|state| state.cas_reserve_redemption_phase(operation_id, &journal, P::PayoutSettled).is_none()) { continue; }
                    continue;
                }
                let submitted = mutate_state(|state| state.cas_reserve_redemption_phase(
                    operation_id, &journal, P::PayoutSubmitted,
                ));
                let Some(submitted) = submitted else { continue };
                match management::transfer_reserve_redemption_payout(&submitted).await {
                    Ok(block) => {
                        let advanced = mutate_state(|state| state.record_reserve_redemption_receipt(
                            operation_id, &submitted, block, Leg::Payout,
                        ));
                        if !advanced { continue; }
                    }
                    Err(error) if management::reserve_redemption_payout_refund_allowed(&error) => {
                        let proved = mutate_state(|state| state.mark_reserve_redemption_payout_no_effect(
                            operation_id, &submitted,
                        ));
                        if !proved { continue; }
                        match refund_reserve_redemption(operation_id, submitted.pull_block_index.unwrap_or_default(), submitted.icusd_amount_e8s).await {
                            ReserveRedemptionRefundOutcome::Settled => {
                                let cleared = mutate_state(|state| state.clear_reserve_redemption_after_full_refund(operation_id));
                                if cleared { return Ok(None); }
                                return Err(ProtocolError::TemporarilyUnavailable("The full icUSD refund settled, but its journal remains held.".into()));
                            }
                            ReserveRedemptionRefundOutcome::DefinitiveNoEffect => return Err(ProtocolError::TemporarilyUnavailable("The payout had a persisted typed no-effect result; the full refund also had no effect and remains journaled for retry.".into())),
                            ReserveRedemptionRefundOutcome::AmbiguousOrUnstarted => return Err(ProtocolError::TemporarilyUnavailable("The payout had a persisted typed no-effect result; the full refund is unresolved and remains journaled.".into())),
                        }
                    }
                    Err(error) => {
                        let _ = mutate_state(|state| state.cas_reserve_redemption_phase(operation_id, &submitted, P::PayoutAmbiguous));
                        return Err(ProtocolError::TemporarilyUnavailable(format!("Stable payout outcome is ambiguous; redemption remains held: {error:?}")));
                    }
                }
            }
            P::PayoutNoEffect => {
                let pull_block = journal.pull_block_index.ok_or_else(|| ProtocolError::TemporarilyUnavailable("Payout no-effect journal is missing its pull receipt.".into()))?;
                match refund_reserve_redemption(operation_id, pull_block, journal.icusd_amount_e8s).await {
                    ReserveRedemptionRefundOutcome::Settled => {
                        let cleared = mutate_state(|state| state.clear_reserve_redemption_after_full_refund(operation_id));
                        if cleared { return Ok(None); }
                        return Err(ProtocolError::TemporarilyUnavailable("The full icUSD refund settled, but its journal remains held.".into()));
                    }
                    ReserveRedemptionRefundOutcome::DefinitiveNoEffect => return Err(ProtocolError::TemporarilyUnavailable("The full icUSD refund had a persisted typed no-effect result and may be retried through reconciliation.".into())),
                    ReserveRedemptionRefundOutcome::AmbiguousOrUnstarted => return Err(ProtocolError::TemporarilyUnavailable("The full icUSD refund is unresolved and remains journaled.".into())),
                }
            }
            P::PayoutSubmitted | P::PayoutAmbiguous => return Err(ProtocolError::TemporarilyUnavailable("The stable payout remains unresolved; reconcile its exact ledger receipt before continuing.".into())),
            P::PayoutSettled => {
                let dispatch_treasury = reserve_redemption_treasury_dispatch_required(&journal)
                    .map_err(|message| ProtocolError::TemporarilyUnavailable(message.into()))?;
                if dispatch_treasury {
                    let treasury_tuple_complete = journal.treasury_ledger.is_some()
                        && journal.treasury_to.is_some()
                        && journal.treasury_amount_e6s.is_some()
                        && journal.treasury_memo.is_some()
                        && journal.treasury_created_at_time_ns.is_some()
                        && journal.treasury_op_nonce.is_some();
                    if !treasury_tuple_complete {
                        return Err(ProtocolError::TemporarilyUnavailable(
                            "Treasury dispatch was admitted, but its exact persisted tuple is incomplete.".into(),
                        ));
                    }
                    let Some(submitted) = mutate_state(|state| state.cas_reserve_redemption_phase(operation_id, &journal, P::TreasuryFeeSubmitted)) else { continue };
                    match management::transfer_reserve_redemption_treasury_fee(&submitted).await {
                        Ok(block) => {
                            if !mutate_state(|state| state.record_reserve_redemption_receipt(operation_id, &submitted, block, Leg::TreasuryFee)) { continue; }
                        }
                        Err(management::DurableTransferError::LedgerNoEffect(_)) => {
                            if !mutate_state(|state| state.cas_reserve_redemption_phase(operation_id, &submitted, P::TreasuryFeeNoEffect).is_some()) { continue; }
                        }
                        Err(error) => {
                            let _ = mutate_state(|state| state.cas_reserve_redemption_phase(operation_id, &submitted, P::TreasuryFeeAmbiguous));
                            return Err(ProtocolError::TemporarilyUnavailable(format!("Treasury fee outcome is ambiguous; redemption remains held: {error:?}")));
                        }
                    }
                } else {
                    return finish_reserve_redemption_after_fee(operation_id, &journal).await;
                }
            }
            P::TreasuryFeeSubmitted | P::TreasuryFeeAmbiguous => return Err(ProtocolError::TemporarilyUnavailable("Treasury fee outcome remains unresolved; reconcile its exact receipt.".into())),
            P::TreasuryFeeSettled | P::TreasuryFeeNoEffect => return finish_reserve_redemption_after_fee(operation_id, &journal).await,
            P::RefundNoEffect => return Err(ProtocolError::TemporarilyUnavailable("The refund had a persisted typed no-effect result and may be retried through reconciliation.".into())),
            P::RefundSubmitted | P::RefundRetrySubmitted => return Err(ProtocolError::TemporarilyUnavailable("The refund is unresolved; reconcile its exact ledger receipt.".into())),
            P::RefundSettled => {
                if journal.refund_amount_e8s == Some(journal.icusd_amount_e8s) && journal.payout_block_index.is_none() {
                    if mutate_state(|state| state.clear_reserve_redemption_after_full_refund(operation_id)) { return Ok(None); }
                    return Err(ProtocolError::TemporarilyUnavailable("Full refund settled, but the journal remains held.".into()));
                }
                continue_accounting(operation_id, &journal)?;
                return Ok(Some(reserve_redemption_result(&journal)));
            }
        }
    }
}

fn reserve_redemption_treasury_dispatch_required(
    journal: &crate::state::ReserveRedemptionJournal,
) -> Result<bool, &'static str> {
    let complete = journal.treasury_ledger.is_some()
        && journal.treasury_to.is_some()
        && journal.treasury_amount_e6s.is_some()
        && journal.treasury_memo.is_some()
        && journal.treasury_created_at_time_ns.is_some()
        && journal.treasury_op_nonce.is_some();
    if journal.treasury_fee_required && !complete {
        return Err("Admission requires a treasury fee dispatch, but its exact persisted tuple is incomplete.");
    }
    if journal.treasury_fee_required || complete {
        if journal.fee_stable_e6s == 0
            || journal.treasury_amount_e6s != Some(journal.fee_stable_e6s)
        {
            return Err("Treasury fee tuple amount differs from the admitted redemption fee.");
        }
        Ok(true)
    } else {
        Ok(false)
    }
}

fn reserve_redemption_dust_refund_due(journal: &crate::state::ReserveRedemptionJournal) -> bool {
    journal.raw_dust_refund_e8s > 0
}

async fn finish_reserve_redemption_after_fee(
    operation_id: u128,
    journal: &crate::state::ReserveRedemptionJournal,
) -> Result<Option<crate::ReserveRedemptionResult>, ProtocolError> {
    if reserve_redemption_dust_refund_due(journal) {
        let pull_block = journal.pull_block_index.ok_or_else(|| ProtocolError::TemporarilyUnavailable("Dust refund is missing its pull receipt.".into()))?;
        match refund_reserve_redemption(operation_id, pull_block, journal.raw_dust_refund_e8s).await {
            ReserveRedemptionRefundOutcome::Settled => {
                let settled = read_state(|state| state.reserve_redemption_journals.get(&operation_id).cloned())
                    .ok_or_else(|| ProtocolError::TemporarilyUnavailable("Settled dust refund journal disappeared before accounting.".into()))?;
                if settled.phase != crate::state::ReserveRedemptionPhase::RefundSettled {
                    return Err(ProtocolError::TemporarilyUnavailable("Dust refund receipt was superseded; journal remains held.".into()));
                }
                continue_accounting(operation_id, &settled)?;
                Ok(Some(reserve_redemption_result(&settled)))
            }
            ReserveRedemptionRefundOutcome::DefinitiveNoEffect => Err(ProtocolError::TemporarilyUnavailable("The redemption payout settled, but the dust refund had a persisted typed no-effect result.".into())),
            ReserveRedemptionRefundOutcome::AmbiguousOrUnstarted => Err(ProtocolError::TemporarilyUnavailable("The dust refund is unresolved; the redemption remains held.".into())),
        }
    } else {
        continue_accounting(operation_id, journal)?;
        Ok(Some(reserve_redemption_result(journal)))
    }
}

fn reserve_redemption_result(journal: &crate::state::ReserveRedemptionJournal) -> crate::ReserveRedemptionResult {
    crate::ReserveRedemptionResult {
        icusd_block_index: journal.pull_block_index.unwrap_or_default(),
        stable_amount_sent: journal.payout_amount_e6s,
        fee_amount: journal.fee_icusd_e8s,
        stable_token_used: journal.payout_ledger,
        vault_spillover_amount: 0,
    }
}

/// Event and fee routing are synchronous with journal removal in one IC
/// message. A trap rolls back all of them; a repeated continuation sees either
/// the retained row or the fully committed result, never a partial accounting.
fn continue_accounting(operation_id: u128, expected: &crate::state::ReserveRedemptionJournal) -> Result<(), ProtocolError> {
    let committed = mutate_state(|state| {
        if state.reserve_redemption_journals.get(&operation_id) != Some(expected) {
            return false;
        }
        if !matches!(expected.phase,
            crate::state::ReserveRedemptionPhase::PayoutSettled
                | crate::state::ReserveRedemptionPhase::TreasuryFeeSettled
                | crate::state::ReserveRedemptionPhase::TreasuryFeeNoEffect
                | crate::state::ReserveRedemptionPhase::RefundSettled)
        { return false; }
        crate::event::record_reserve_redemption(
            expected.caller,
            expected.icusd_amount_e8s.into(),
            expected.fee_icusd_e8s.into(),
            expected.payout_ledger,
            expected.payout_amount_e6s,
            expected.fee_stable_e6s,
            expected.pull_block_index.unwrap_or_default(),
        );
        if expected.fee_icusd_e8s > 0 {
            let fee: ICUSD = expected.fee_icusd_e8s.into();
            let _ = crate::treasury::plan_fee_routing(state, fee, crate::event::FeeSource::RedemptionFee);
        }
        state.reserve_redemption_journals.remove(&operation_id);
        true
    });
    if committed { Ok(()) } else { Err(ProtocolError::TemporarilyUnavailable("Redemption accounting could not be committed from the current journal snapshot.".into())) }
}

/// Reconcile one caller-owned reserve-redemption journal using positive
/// evidence only. A candidate block index is checked against the exact
/// unresolved leg using the configured ledger's direct ICRC-3 response. `None`
/// resumes only a phase with a persisted receipt or typed no-effect result;
/// a refund no-effect retries its pinned tuple. A positive receipt resumes the remaining saga; no
/// absence is inferred from expiry or history gaps.
pub async fn reconcile_reserve_redemption(
    candidate_block_index: Option<u64>,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    let operation_id = read_state(|state| {
        state.reserve_redemption_journals.values()
            .find(|row| row.caller == caller).map(|row| row.operation_id)
    }).ok_or_else(|| ProtocolError::GenericError(
        "No unresolved reserve redemption belongs to this caller.".into(),
    ))?;
    reconcile_reserve_redemption_operation(operation_id, candidate_block_index).await
}

/// Controller entry point selects only the supplied operation ID. The shared
/// core re-reads that exact row and never accepts caller-provided transfer data.
pub async fn admin_reconcile_reserve_redemption(
    operation_id: u128,
    candidate_block_index: Option<u64>,
) -> Result<(), ProtocolError> {
    reconcile_reserve_redemption_operation(operation_id, candidate_block_index).await
}

fn reserve_redemption_journal_by_id(
    state: &crate::state::State,
    operation_id: u128,
) -> Option<crate::state::ReserveRedemptionJournal> {
    state.reserve_redemption_journals.get(&operation_id).cloned()
}

fn reserve_redemption_retry_without_candidate_allowed(
    journal: &crate::state::ReserveRedemptionJournal,
) -> bool {
    use crate::state::ReserveRedemptionPhase as P;
    match journal.phase {
        P::PullSettled => journal.pull_block_index.is_some(),
        P::PayoutSettled => journal.payout_amount_e6s == 0 || journal.payout_block_index.is_some(),
        P::TreasuryFeeSettled => journal.treasury_block_index.is_some(),
        P::RefundSettled => journal.refund_block_index.is_some(),
        P::PayoutNoEffect => journal.payout_no_effect_tuples.len() == 1,
        P::TreasuryFeeNoEffect | P::RefundNoEffect => true,
        _ => false,
    }
}

async fn reconcile_reserve_redemption_operation(
    operation_id: u128,
    candidate_block_index: Option<u64>,
) -> Result<(), ProtocolError> {
    let journal = read_state(|state| reserve_redemption_journal_by_id(state, operation_id))
        .ok_or_else(|| ProtocolError::GenericError(
        "No retained reserve-redemption journal matches the requested operation ID.".into(),
    ))?;

    if let Some(block_index) = candidate_block_index {
        let leg = crate::icrc3_proof::verify_reserve_redemption_candidate(
            &journal,
            block_index,
        ).await.map_err(|error| ProtocolError::TemporarilyUnavailable(
            format!("Candidate receipt was not accepted; the journal remains held: {error}"),
        ))?;
        let recorded = mutate_state(|state| {
            state.record_reserve_redemption_receipt(
                journal.operation_id,
                &journal,
                block_index,
                leg,
            )
        });
        if !recorded {
            return Err(ProtocolError::TemporarilyUnavailable(
                "The journal changed while the candidate was being verified; it remains held.".into(),
            ));
        }
        if leg == crate::state::ReserveRedemptionReceiptLeg::Refund
            && journal.refund_amount_e8s == Some(journal.icusd_amount_e8s)
            && journal.payout_block_index.is_none()
        {
            let cleared = mutate_state(|state| {
                state.clear_reserve_redemption_after_full_refund(journal.operation_id)
            });
            if !cleared {
                return Err(ProtocolError::TemporarilyUnavailable(
                    "The exact full-refund receipt was recorded, but its journal remains held.".into(),
                ));
            }
            return Ok(());
        }
        return continue_reserve_redemption(journal.operation_id).await.map(|_| ());
    }

    if !reserve_redemption_retry_without_candidate_allowed(&journal) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "No candidate index was supplied, and the current phase lacks positive receipt or typed no-effect proof for continuation.".into(),
        ));
    }
    if journal.phase != crate::state::ReserveRedemptionPhase::RefundNoEffect {
        return continue_reserve_redemption(journal.operation_id).await.map(|_| ());
    }
    let (Some(pull_block_index), Some(refund_amount)) = (
        journal.pull_block_index,
        journal.refund_amount_e8s,
    ) else {
        return Err(ProtocolError::TemporarilyUnavailable(
            "The persisted refund tuple is incomplete; manual reconciliation is required.".into(),
        ));
    };
    match refund_reserve_redemption(journal.operation_id, pull_block_index, refund_amount).await {
        ReserveRedemptionRefundOutcome::Settled => {}
        ReserveRedemptionRefundOutcome::DefinitiveNoEffect => return Err(ProtocolError::TemporarilyUnavailable(
            "The ledger again proved the exact refund had no effect; its tuple remains available for another exact retry.".into(),
        )),
        ReserveRedemptionRefundOutcome::AmbiguousOrUnstarted => return Err(ProtocolError::TemporarilyUnavailable(
            "The exact refund retry is ambiguous or was not dispatched; the journal remains held.".into(),
        )),
    }
    continue_reserve_redemption(journal.operation_id).await.map(|_| ())
}

pub(crate) fn redemption_ranking_is_fresh(
    state: &crate::state::State,
    runs: &[crate::state::RedemptionRun],
    now: u64,
) -> bool {
    let candidates = redemption_candidate_types(state);
    let ranked_types = runs
        .iter()
        .map(|run| run.collateral_type)
        .collect::<Vec<_>>();
    let all_prices_fresh = redemption_candidate_prices_are_fresh(state, &candidates, now);
    redemption_ranking_is_complete(
        &candidates,
        &ranked_types,
        all_prices_fresh,
        MAX_REDEMPTION_PRICE_CANDIDATES,
    )
}

fn redemption_ranking_has_complete_cached_prices(
    state: &crate::state::State,
    runs: &[crate::state::RedemptionRun],
    now: u64,
) -> bool {
    let candidates = redemption_candidate_types(state);
    let ranked_types = runs
        .iter()
        .map(|run| run.collateral_type)
        .collect::<Vec<_>>();
    let all_prices_valid = candidates.iter().all(|collateral_type| {
        redemption_candidate_price_is_valid(state, collateral_type, now, false)
    });
    redemption_ranking_is_complete(
        &candidates,
        &ranked_types,
        all_prices_valid,
        MAX_REDEMPTION_PRICE_CANDIDATES,
    )
}

fn redemption_ranking_is_complete(
    candidates: &[Principal],
    ranked_types: &[Principal],
    all_prices_fresh: bool,
    max_candidates: usize,
) -> bool {
    if candidates.is_empty() || candidates.len() > max_candidates || !all_prices_fresh {
        return false;
    }
    let candidate_set: std::collections::BTreeSet<_> = candidates.iter().copied().collect();
    let ranked_set: std::collections::BTreeSet<_> = ranked_types.iter().copied().collect();
    candidate_set == ranked_set
}

fn cached_redemption_offer_is_fresh(state: &crate::state::State, now: u64) -> bool {
    let runs = state.redemption_runs();
    redemption_ranking_is_fresh(state, &runs, now)
}

/// Refresh all assets that can influence the global sort, then verify the set
/// and timestamps after the XRC awaits. Two bounded passes handle candidate-set
/// changes during an await without creating an unbounded refresh loop.
async fn refresh_redemption_candidate_prices() -> Result<(), ProtocolError> {
    for _ in 0..2 {
        let candidates = read_state(redemption_candidate_types);
        if candidates.len() > MAX_REDEMPTION_PRICE_CANDIDATES {
            return Err(ProtocolError::TemporarilyUnavailable(format!(
                "Too many eligible collateral price sources to refresh safely ({} > {}).",
                candidates.len(),
                MAX_REDEMPTION_PRICE_CANDIDATES
            )));
        }
        for collateral_type in &candidates {
            crate::xrc::ensure_fresh_price_for(collateral_type).await?;
        }
        let now = ic_cdk::api::time();
        let current = read_state(redemption_candidate_types);
        if current == candidates
            && current.len() <= MAX_REDEMPTION_PRICE_CANDIDATES
            && read_state(|state| redemption_candidate_prices_are_fresh(state, &current, now))
        {
            return Ok(());
        }
    }
    Err(ProtocolError::TemporarilyUnavailable(
        "Eligible collateral prices changed or remained stale while refreshing redemption priority. Retry shortly.".to_string(),
    ))
}

/// Refresh only candidates whose cached price is missing, invalid, future-dated,
/// or older than the redemption's unchanged 600s bound. There are at most 64
/// candidates per pass and two passes. Each direct LstWrapped refresh can make
/// at most two rate-canister calls due to its existing single catch-up. Each
/// pass has at most one ICP candidate refresh, and that XRC path may couple at
/// most 64 LST refreshes (again at most two rate calls each). A second ICP
/// refresh/coupling wave is possible if time elapses across awaits, so the
/// deliberately loose ceiling is 518 external calls. LstWrapped refreshes use
/// cached ICP and do not recursively fetch ICP. Unlike
/// `refresh_redemption_candidate_prices`, this helper is only used by the
/// public no-funds offer endpoint.
async fn refresh_stale_redemption_candidates_for_offer() -> Result<(), RedemptionOfferRefreshError>
{
    refresh_stale_redemption_candidates_for_offer_with(
        || ic_cdk::api::time(),
        |now| read_state(|state| redemption_offer_price_refresh_snapshot(state, now)),
        |collateral_type| async move {
            crate::xrc::ensure_fresh_price_for(&collateral_type)
                .await
                .map_err(|error| RedemptionOfferRefreshError::RefreshUnavailable {
                    message: format!("Unable to refresh redemption collateral prices: {error:?}"),
                    retry_after_ns: redemption_offer_refresh_cooldown_remaining(
                        ic_cdk::api::time(),
                    ),
                })
        },
    )
    .await
}

async fn refresh_stale_redemption_candidates_for_offer_with<Now, Snapshot, Refresh, RefreshFuture>(
    mut now: Now,
    mut snapshot: Snapshot,
    mut refresh: Refresh,
) -> Result<(), RedemptionOfferRefreshError>
where
    Now: FnMut() -> u64,
    Snapshot: FnMut(u64) -> RedemptionOfferPriceRefreshSnapshot,
    Refresh: FnMut(Principal) -> RefreshFuture,
    RefreshFuture: std::future::Future<Output = Result<(), RedemptionOfferRefreshError>>,
{
    for _ in 0..MAX_REDEMPTION_OFFER_REFRESH_PASSES {
        let current = snapshot(now());
        if current.candidates.len() > MAX_REDEMPTION_PRICE_CANDIDATES {
            return Err(RedemptionOfferRefreshError::CandidateLimitExceeded {
                max_candidates: MAX_REDEMPTION_PRICE_CANDIDATES as u64,
            });
        }
        if current.refresh_targets.is_empty() {
            if current.ranking_fresh {
                return Ok(());
            }
            continue;
        }

        for collateral_type in current.refresh_targets {
            refresh(collateral_type).await?;
        }

        let verified = snapshot(now());
        if verified.candidates == current.candidates
            && verified.candidates.len() <= MAX_REDEMPTION_PRICE_CANDIDATES
            && verified.ranking_fresh
        {
            return Ok(());
        }
    }

    Err(RedemptionOfferRefreshError::RefreshUnavailable {
        message: "Eligible collateral prices or the candidate set changed during refresh; no live offer is available.".to_string(),
        retry_after_ns: redemption_offer_refresh_cooldown_remaining(ic_cdk::api::time()),
    })
}

fn build_redemption_queue_and_quote(
    state: &crate::state::State,
    now: u64,
    amount_e8s: u64,
    allow_stale_complete_ranking: bool,
) -> (RedemptionQueue, Result<RedemptionQuote, RedemptionError>) {
    let runs = state.redemption_runs();
    let ranking_fresh = redemption_ranking_is_fresh(state, &runs, now);
    let ranking_complete = ranking_fresh
        || (allow_stale_complete_ranking
            && redemption_ranking_has_complete_cached_prices(state, &runs, now));
    let mut fee_snapshots = std::collections::BTreeMap::new();
    for run in &runs {
        fee_snapshots
            .entry(run.collateral_type)
            .or_insert_with(|| redemption_fee_snapshot(state, &run.collateral_type, now));
    }

    let mut entries = Vec::with_capacity(runs.len());
    let mut quote_result = None;
    for (index, run) in runs.iter().enumerate() {
        let fee_snapshot = fee_snapshots
            .get(&run.collateral_type)
            .copied()
            .expect("fee snapshot prepared for every redemption run");
        let simulation = redemption_simulation_plan(state, run);
        let max_input = max_input_for_run_with(state, run, fee_snapshot, &simulation);
        let max_net =
            net_for_run_input(state, run, max_input, fee_snapshot, &simulation).unwrap_or(0);
        if index == 0 {
            quote_result = Some(if ranking_complete {
                quote_for_redemption_run(
                    state,
                    run,
                    &simulation,
                    fee_snapshot,
                    max_input,
                    amount_e8s,
                    now,
                    ranking_fresh,
                )
            } else {
                Err(RedemptionError::RedemptionQuoteUnavailable(
                    "Cached collateral prices are incomplete or invalid; no complete advisory estimate is available.".to_string(),
                ))
            });
        }
        entries.push(RedemptionQueueEntry {
            run_index: run.run_index,
            collateral_type: run.collateral_type,
            symbol: run.symbol.clone(),
            decimals: run.decimals,
            price_usd: run.price_usd,
            price_timestamp_ns: run.price_timestamp_ns,
            price_fresh: redemption_price_timestamp_is_fresh(run.price_timestamp_ns, now),
            min_cr: run.min_cr,
            liquidation_cr: run.liquidation_cr,
            weakest_vault_cr: run.weakest_vault_cr,
            health_headroom: run.health_headroom,
            vault_count: run.vault_ids.len() as u64,
            eligible_collateral_raw: run.eligible_collateral_raw,
            eligible_debt_e8s: run.eligible_debt_e8s,
            max_input_icusd_e8s: max_input,
            max_net_collateral_raw: max_net,
        });
    }

    let quote = quote_result.unwrap_or_else(|| {
        Err(RedemptionError::RedemptionQuoteUnavailable(
            "No eligible collateral vaults are available for redemption.".to_string(),
        ))
    });
    (
        RedemptionQueue {
            observed_at_ns: now,
            ranking_fresh,
            rmr: state.get_redemption_margin_ratio().to_f64(),
            price_freshness_window_ns: REDEMPTION_PRICE_MAX_AGE_NS,
            entries,
        },
        quote,
    )
}

fn quote_for_redemption_run(
    state: &crate::state::State,
    run: &crate::state::RedemptionRun,
    simulation: &RedemptionSimulationPlan,
    fee_snapshot: RedemptionFeeSnapshot,
    max_input: u64,
    amount_e8s: u64,
    now: u64,
    ranking_fresh: bool,
) -> Result<RedemptionQuote, RedemptionError> {
    if amount_e8s < state.min_icusd_amount.to_u64() {
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: state.min_icusd_amount.to_u64(),
        }
        .into());
    }
    if amount_e8s > max_input {
        return Err(RedemptionError::RedemptionCapacityExceeded {
            max_input_icusd_e8s: max_input,
        });
    }
    let amount = ICUSD::from(amount_e8s);
    let fee = amount * fee_snapshot.fee(amount);
    let rmr = state.get_redemption_margin_ratio();
    let effective = (amount - fee) * rmr;
    let simulated = simulation.simulate(effective).ok_or_else(|| {
        RedemptionError::RedemptionQuoteUnavailable(
            "The selected collateral payout exceeds the supported raw-token range.".to_string(),
        )
    })?;
    let gross = simulated_collateral_total_raw(&simulated).ok_or_else(|| {
        RedemptionError::RedemptionQuoteUnavailable(
            "The selected collateral payout exceeds the supported raw-token range.".to_string(),
        )
    })?;
    let config = state
        .get_collateral_config(&run.collateral_type)
        .ok_or_else(|| {
            RedemptionError::RedemptionQuoteUnavailable(
                "Collateral configuration disappeared.".to_string(),
            )
        })?;
    let ledger_fee = config.ledger_fee;
    let net = gross.saturating_sub(ledger_fee);
    if net == 0 {
        return Err(RedemptionError::RedemptionQuoteUnavailable(
            "The selected collateral run cannot produce a positive net payout.".to_string(),
        ));
    }
    Ok(RedemptionQuote {
        quoted_at_ns: now,
        quote_validity_window_ns: 60 * 1_000_000_000,
        ranking_fresh,
        amount_e8s,
        run_index: run.run_index,
        collateral_type: run.collateral_type,
        symbol: run.symbol.clone(),
        decimals: run.decimals,
        price_usd: run.price_usd,
        price_timestamp_ns: run.price_timestamp_ns,
        price_fresh: redemption_price_timestamp_is_fresh(run.price_timestamp_ns, now),
        fee_e8s: fee.to_u64(),
        rmr: rmr.to_f64(),
        effective_icusd_e8s: effective.to_u64(),
        gross_collateral_raw: gross,
        ledger_fee_raw: ledger_fee,
        net_collateral_raw: net,
        max_input_icusd_e8s: max_input,
    })
}

fn prepared_offer_from_current_state(
    state: &crate::state::State,
    now: u64,
    amount_e8s: u64,
    retry_after_ns: u64,
) -> Result<PreparedRedemptionOffer, RedemptionOfferRefreshError> {
    let (queue, quote) = build_redemption_queue_and_quote(state, now, amount_e8s, false);
    if !queue.ranking_fresh {
        return Err(RedemptionOfferRefreshError::RefreshUnavailable {
            message: "The complete collateral ranking is no longer fresh; refresh the offer again."
                .to_string(),
            retry_after_ns,
        });
    }
    Ok(PreparedRedemptionOffer { queue, quote })
}

/// Return a snapshot of consecutive collateral runs in the global health order.
/// Each row's capacity is limited to that run's vault IDs; a later row requires
/// a separate redemption call and may move after every state change.
pub fn get_redemption_queue() -> RedemptionQueue {
    let now = ic_cdk::api::time();
    read_state(|s| {
        let runs = s.redemption_runs();
        let ranking_fresh = redemption_ranking_is_fresh(s, &runs, now);
        let mut fee_snapshots = std::collections::BTreeMap::new();
        for run in &runs {
            fee_snapshots
                .entry(run.collateral_type)
                .or_insert_with(|| redemption_fee_snapshot(s, &run.collateral_type, now));
        }
        let entries = runs
            .into_iter()
            .map(|run| {
                let fee_snapshot = fee_snapshots
                    .get(&run.collateral_type)
                    .copied()
                    .expect("fee snapshot prepared for every redemption run");
                let simulation = redemption_simulation_plan(s, &run);
                let max_input = max_input_for_run_with(s, &run, fee_snapshot, &simulation);
                let max_net =
                    net_for_run_input(s, &run, max_input, fee_snapshot, &simulation).unwrap_or(0);
                RedemptionQueueEntry {
                    run_index: run.run_index,
                    collateral_type: run.collateral_type,
                    symbol: run.symbol,
                    decimals: run.decimals,
                    price_usd: run.price_usd,
                    price_timestamp_ns: run.price_timestamp_ns,
                    price_fresh: redemption_price_timestamp_is_fresh(run.price_timestamp_ns, now),
                    min_cr: run.min_cr,
                    liquidation_cr: run.liquidation_cr,
                    weakest_vault_cr: run.weakest_vault_cr,
                    health_headroom: run.health_headroom,
                    vault_count: run.vault_ids.len() as u64,
                    eligible_collateral_raw: run.eligible_collateral_raw,
                    eligible_debt_e8s: run.eligible_debt_e8s,
                    max_input_icusd_e8s: max_input,
                    max_net_collateral_raw: max_net,
                }
            })
            .collect();
        RedemptionQueue {
            observed_at_ns: now,
            ranking_fresh,
            rmr: s.get_redemption_margin_ratio().to_f64(),
            price_freshness_window_ns: REDEMPTION_PRICE_MAX_AGE_NS,
            entries,
        }
    })
}

/// Build an authoritative snapshot quote for the first health-ranked run.
/// The quote reports cached price age; submit refreshes and revalidates it.
pub fn get_redemption_quote(amount_e8s: u64) -> Result<RedemptionQuote, RedemptionError> {
    let now = ic_cdk::api::time();
    read_state(|s| {
        let runs = s.redemption_runs();
        if !redemption_ranking_is_fresh(s, &runs, now) {
            return Err(RedemptionError::RedemptionQuoteUnavailable(
                "The global collateral ranking has a missing, invalid, or stale candidate price. Refresh and retry.".to_string(),
            ));
        }
        let run = runs.into_iter().next().ok_or_else(|| {
            RedemptionError::RedemptionQuoteUnavailable(
                "No eligible collateral vaults are available for redemption.".to_string(),
            )
        })?;
        if amount_e8s < s.min_icusd_amount.to_u64() {
            return Err(ProtocolError::AmountTooLow {
                minimum_amount: s.min_icusd_amount.to_u64(),
            }
            .into());
        }
        let fee_snapshot = redemption_fee_snapshot(s, &run.collateral_type, now);
        let simulation = redemption_simulation_plan(s, &run);
        let max_input = max_input_for_run_with(s, &run, fee_snapshot, &simulation);
        if amount_e8s > max_input {
            return Err(RedemptionError::RedemptionCapacityExceeded {
                max_input_icusd_e8s: max_input,
            });
        }
        let amount = ICUSD::from(amount_e8s);
        let fee_ratio = fee_snapshot.fee(amount);
        let fee = amount * fee_ratio;
        let rmr = s.get_redemption_margin_ratio();
        let effective = (amount - fee) * rmr;
        let simulated = simulation.simulate(effective).ok_or_else(|| {
            RedemptionError::RedemptionQuoteUnavailable(
                "The selected collateral payout exceeds the supported raw-token range.".to_string(),
            )
        })?;
        let gross = simulated_collateral_total_raw(&simulated).ok_or_else(|| {
            RedemptionError::RedemptionQuoteUnavailable(
                "The selected collateral payout exceeds the supported raw-token range.".to_string(),
            )
        })?;
        let config = s
            .get_collateral_config(&run.collateral_type)
            .ok_or_else(|| {
                RedemptionError::RedemptionQuoteUnavailable(
                    "Collateral configuration disappeared.".to_string(),
                )
            })?;
        let ledger_fee = config.ledger_fee;
        let net = gross.saturating_sub(ledger_fee);
        if net == 0 {
            return Err(RedemptionError::RedemptionQuoteUnavailable(
                "The selected collateral run cannot produce a positive net payout.".to_string(),
            ));
        }
        Ok(RedemptionQuote {
            quoted_at_ns: now,
            quote_validity_window_ns: 60 * 1_000_000_000,
            ranking_fresh: true,
            amount_e8s,
            run_index: run.run_index,
            collateral_type: run.collateral_type,
            symbol: run.symbol,
            decimals: run.decimals,
            price_usd: run.price_usd,
            price_timestamp_ns: run.price_timestamp_ns,
            price_fresh: redemption_price_timestamp_is_fresh(run.price_timestamp_ns, now),
            fee_e8s: fee.to_u64(),
            rmr: rmr.to_f64(),
            effective_icusd_e8s: effective.to_u64(),
            gross_collateral_raw: gross,
            ledger_fee_raw: ledger_fee,
            net_collateral_raw: net,
            max_input_icusd_e8s: max_input,
        })
    })
}

/// Cached preview for display only. A stale but complete finite-positive price
/// snapshot can produce an estimate; callers must not use it as a submission
/// authorization. Missing, invalid, or future-dated candidate data remains an
/// explicit incomplete-ranking error.
pub fn get_redemption_preview(amount_e8s: u64) -> RedemptionPreview {
    let now = ic_cdk::api::time();
    read_state(|state| {
        let (queue, estimate) = build_redemption_queue_and_quote(state, now, amount_e8s, true);
        RedemptionPreview { queue, estimate }
    })
}

/// Prepare a fresh executable offer without approving or pulling icUSD and
/// without mutating vault, debt, redemption-event, or payout state. When cache
/// prices are already fresh this performs no oracle calls. Stale-price work is
/// guarded and globally rate-limited; submission still runs its independent
/// pre- and post-pull refresh/revalidation.
pub async fn prepare_redemption_offer(
    amount_e8s: u64,
) -> Result<PreparedRedemptionOffer, RedemptionOfferRefreshError> {
    let now = ic_cdk::api::time();
    let cached_fresh = read_state(|state| cached_redemption_offer_is_fresh(state, now));

    if !cached_fresh {
        let now = ic_cdk::api::time();
        let (candidate_count, has_stale_price) = read_state(|state| {
            let candidates = redemption_candidate_types(state);
            let stale = stale_redemption_candidate_types(state, &candidates, now);
            (candidates.len(), !stale.is_empty())
        });
        if candidate_count > MAX_REDEMPTION_PRICE_CANDIDATES {
            return Err(RedemptionOfferRefreshError::CandidateLimitExceeded {
                max_candidates: MAX_REDEMPTION_PRICE_CANDIDATES as u64,
            });
        }
        if !has_stale_price {
            return Err(RedemptionOfferRefreshError::RefreshUnavailable {
                message: "Cached candidate prices are fresh, but they do not form a complete eligible ranking.".to_string(),
                retry_after_ns: 0,
            });
        }
        let _refresh_guard = RedemptionOfferRefreshGuard::try_acquire(now)?;
        refresh_stale_redemption_candidates_for_offer().await?;
    }

    let snapshot_now = ic_cdk::api::time();
    let retry_after_ns = redemption_offer_refresh_cooldown_remaining(snapshot_now);
    read_state(|state| {
        prepared_offer_from_current_state(state, snapshot_now, amount_e8s, retry_after_ns)
    })
}

fn max_input_for_run(state: &crate::state::State, run: &crate::state::RedemptionRun) -> u64 {
    let now = ic_cdk::api::time();
    let fee_snapshot = redemption_fee_snapshot(state, &run.collateral_type, now);
    let simulation = redemption_simulation_plan(state, run);
    max_input_for_run_with(state, run, fee_snapshot, &simulation)
}

fn max_input_for_run_with(
    state: &crate::state::State,
    run: &crate::state::RedemptionRun,
    fee_snapshot: RedemptionFeeSnapshot,
    simulation: &RedemptionSimulationPlan,
) -> u64 {
    let debt = run.eligible_debt_e8s;
    let rmr = state.get_redemption_margin_ratio();
    if debt == 0 || rmr.0 <= Decimal::ZERO {
        return 0;
    }
    let Some(price) = Decimal::from_f64_retain(run.price_usd) else {
        return 0;
    };
    max_input_matching(u64::MAX, |raw| {
        let amount = ICUSD::from(raw);
        let fee = amount * fee_snapshot.fee(amount);
        let effective = (amount - fee) * rmr;
        if effective.to_u64() > debt {
            return false;
        }
        if !theoretical_collateral_target_fits_u64(effective, price, run.decimals) {
            return false;
        }
        let Some(simulated) = simulation.simulate(effective) else {
            return false;
        };
        simulated_collateral_total_raw(&simulated).is_some()
    })
}

fn theoretical_collateral_target_fits_u64(
    effective_icusd: ICUSD,
    price_usd: Decimal,
    decimals: u8,
) -> bool {
    if price_usd <= Decimal::ZERO {
        return false;
    }
    let Some(scale) = 10u64.checked_pow(decimals as u32) else {
        return false;
    };
    let target_raw = Decimal::from(effective_icusd.to_u64()) / dec!(100_000_000) / price_usd
        * Decimal::from(scale);
    target_raw.is_sign_positive() && target_raw <= Decimal::from(u64::MAX)
}

fn max_effective_icusd_for_u64_payout(price_usd: Decimal, decimals: u8) -> u64 {
    max_input_matching(u64::MAX, |effective_e8s| {
        theoretical_collateral_target_fits_u64(ICUSD::new(effective_e8s), price_usd, decimals)
    })
}

fn max_input_matching(upper_bound: u64, mut fits: impl FnMut(u64) -> bool) -> u64 {
    let mut low = 0u64;
    let mut high = upper_bound;
    while low < high {
        // Upper midpoint guarantees progress even when low == MAX - 1.
        let mid = low + (high - low) / 2 + 1;
        if fits(mid) {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    low
}

fn simulated_collateral_total_raw(redemptions: &[crate::event::VaultRedemption]) -> Option<u64> {
    let total = redemptions.iter().try_fold(0u128, |sum, redemption| {
        sum.checked_add(redemption.collateral_seized as u128)
    })?;
    u64::try_from(total).ok()
}

fn redemption_record_error_to_protocol(
    error: crate::event::RedemptionRecordError,
) -> RedemptionError {
    match error {
        crate::event::RedemptionRecordError::PayoutUnrepresentable => {
            RedemptionError::RedemptionQuoteUnavailable(
                "The selected collateral payout exceeds the supported raw-token range.".to_string(),
            )
        }
        crate::event::RedemptionRecordError::MinimumNotMet {
            minimum_net_raw,
            actual_net_raw,
        } => RedemptionError::RedemptionMinimumNotMet {
            minimum_net_raw,
            actual_net_raw,
        },
    }
}

/// Preserve the historical error ABI for legacy redemption entry points.
fn legacy_redemption_error(error: RedemptionError) -> ProtocolError {
    match error {
        RedemptionError::Protocol(error) => error,
        RedemptionError::RedemptionQuoteUnavailable(message) => {
            ProtocolError::TemporarilyUnavailable(message)
        }
        RedemptionError::RedemptionCapacityExceeded {
            max_input_icusd_e8s,
        } => ProtocolError::GenericError(format!(
            "The requested amount exceeds the current first collateral run capacity ({} icUSD e8s). Refresh and review the redemption order.",
            max_input_icusd_e8s
        )),
        RedemptionError::RedemptionPriorityChanged { expected, actual } => {
            ProtocolError::GenericError(format!(
                "The redemption priority changed from {} to {}. Refresh and review the redemption order.",
                expected, actual
            ))
        }
        RedemptionError::RedemptionMinimumNotMet {
            minimum_net_raw,
            actual_net_raw,
        } => ProtocolError::GenericError(format!(
            "The actual net payout ({actual_net_raw} raw units) is below the requested minimum ({minimum_net_raw} raw units). Refresh and review the redemption order."
        )),
    }
}

fn net_for_run_input(
    state: &crate::state::State,
    run: &crate::state::RedemptionRun,
    amount_e8s: u64,
    fee_snapshot: RedemptionFeeSnapshot,
    simulation: &RedemptionSimulationPlan,
) -> Option<u64> {
    if amount_e8s == 0 {
        return Some(0);
    }
    let amount = ICUSD::from(amount_e8s);
    let fee = amount * fee_snapshot.fee(amount);
    let effective = (amount - fee) * state.get_redemption_margin_ratio();
    let simulated = simulation.simulate(effective)?;
    let gross = simulated_collateral_total_raw(&simulated)?;
    let ledger_fee = state
        .get_collateral_config(&run.collateral_type)?
        .ledger_fee;
    Some(gross.saturating_sub(ledger_fee))
}

use crate::compute_collateral_ratio;

/// A reserves-path writedown transfers 3USD before the backend commits the
/// vault mutation. Re-check health after the ledger awaits have completed so a
/// concurrent borrower top-up cannot turn a stale liquidation into a payout.
/// IcusdBurn intentionally preserves the legacy already-burned behavior.
fn post_await_sp_liquidation_health_error(
    state: &crate::state::State,
    vault: &Vault,
    collateral_price_usd: UsdIcp,
    ledger_kind: crate::icrc3_proof::SpProofLedger,
) -> Option<String> {
    if ledger_kind != crate::icrc3_proof::SpProofLedger::ThreePoolTransfer
        && ledger_kind != crate::icrc3_proof::SpProofLedger::ThreePoolTransferDefault
    {
        return None;
    }

    let cr = compute_collateral_ratio(vault, collateral_price_usd, state);
    let min_liq = state.get_min_liquidation_ratio_for(&vault.collateral_type);
    (cr >= min_liq).then(|| {
        format!(
            "reserves SP liquidation rejected after 3USD transfer: vault #{} collateral ratio {} is at or above liquidation threshold {}",
            vault.vault_id,
            cr.to_f64(),
            min_liq.to_f64()
        )
    })
}

#[cfg(test)]
mod post_await_sp_liquidation_health_tests {
    use super::post_await_sp_liquidation_health_error;
    use crate::icrc3_proof::SpProofLedger;
    use crate::numeric::{Ratio, ICUSD, UsdIcp};
    use crate::state::State;
    use crate::vault::Vault;
    use candid::Principal;
    use rust_decimal_macros::dec;

    #[test]
    fn reserves_rechecks_live_health_after_await_but_burn_path_is_unchanged() {
        let icp = Principal::from_slice(&[1]);
        let owner = Principal::from_slice(&[2]);
        let mut state = State::from(crate::InitArg {
            xrc_principal: Principal::anonymous(),
            icusd_ledger_principal: Principal::from_slice(&[3]),
            icp_ledger_principal: icp,
            fee_e8s: 0,
            developer_principal: Principal::from_slice(&[4]),
            treasury_principal: None,
            stability_pool_principal: None,
            ckusdt_ledger_principal: None,
            ckusdc_ledger_principal: None,
        });
        let mut config = state.collateral_configs.get(&icp).unwrap().clone();
        config.last_price = Some(1.0);
        config.liquidation_ratio = Ratio::from(dec!(1.33));
        state.collateral_configs.insert(icp, config);
        let vault = Vault {
            owner,
            vault_id: 17,
            borrowed_icusd_amount: ICUSD::new(1_000_000_000),
            collateral_amount: 1_000_000_000,
            collateral_type: icp,
            last_accrual_time: 0,
            accrued_interest: ICUSD::new(0),
            bot_processing: false,
        };
        state.open_vault(vault.clone());
        let price = UsdIcp::from(dec!(1));

        assert!(post_await_sp_liquidation_health_error(
            &state,
            &vault,
            price,
            SpProofLedger::ThreePoolTransfer,
        )
        .is_none(), "the originally liquidatable vault remains eligible");

        // Model the borrower topping up while the reserves transfer_from is
        // awaiting the 3USD ledger reply. The post-await read must use this
        // updated vault state, before the writedown mutates debt/collateral.
        let topped_up = Vault {
            collateral_amount: 1_330_000_000,
            ..vault.clone()
        };
        state.open_vault(topped_up.clone());
        let topped_up = state.vault_id_to_vaults.get(&17).unwrap().clone();
        let error = post_await_sp_liquidation_health_error(
            &state,
            &topped_up,
            price,
            SpProofLedger::ThreePoolTransfer,
        )
        .expect("healthy post-await reserves vault must reject");
        assert!(error.contains("at or above liquidation threshold"));

        assert!(post_await_sp_liquidation_health_error(
            &state,
            &topped_up,
            price,
            SpProofLedger::IcusdBurn,
        )
        .is_none(), "already-burned IcusdBurn retains legacy settlement behavior");
    }
}

/// INT-003 defense in depth: clamp a raw borrow fee so `amount - fee >= 1 e8s`.
/// The validation cap on borrowing-fee curve multipliers (see
/// `state::MAX_BORROWING_FEE_MULTIPLIER`) is the primary fence; this clamp
/// protects against any path that bypasses validation (legacy state, future
/// drift) by ensuring `borrow_from_vault_internal::mint_icusd(amount - fee)`
/// never underflows. `min_icusd_amount` (the protocol's borrow minimum) is
/// orders of magnitude above 1 e8s, so the clamp never reduces a legitimate
/// fee.
pub fn clamp_borrow_fee(amount: ICUSD, raw_fee: ICUSD) -> ICUSD {
    raw_fee.min(amount.saturating_sub(ICUSD::new(1)))
}

/// Residual debt strictly below 0.1 icUSD may be forgiven after payment.
pub(crate) const REPAY_RESIDUAL_THRESHOLD_E8S: u64 = 10_000_000;

/// Compute the ckStable pull for a finalized icUSD debt reduction. Since
/// icUSD uses 8 decimals and ckStable uses 6, round the base pull upward so
/// the transferred principal always covers the debt that will be retired.
/// The configurable surcharge is then charged on that rounded base amount.
pub(crate) fn stable_repay_pull_e6s(amount: ICUSD, fee_rate: Ratio) -> Result<(u64, u64, u64), ProtocolError> {
    let amount_e8s = amount.0;
    let base_e6s = (amount_e8s / 100)
        .checked_add(u64::from(amount_e8s % 100 != 0))
        .ok_or_else(|| ProtocolError::GenericError("Stable repayment amount overflow.".into()))?;
    let fee_e6s = Decimal::from(base_e6s)
        .checked_mul(fee_rate.0)
        .and_then(|fee| fee.to_u64())
        .ok_or_else(|| ProtocolError::GenericError("Stable repayment fee overflow.".into()))?;
    let total_e6s = base_e6s
        .checked_add(fee_e6s)
        .ok_or_else(|| ProtocolError::GenericError("Stable repayment pull overflow.".into()))?;
    Ok((base_e6s, fee_e6s, total_e6s))
}

#[cfg(test)]
mod stable_repay_rounding_tests {
    use super::stable_repay_pull_e6s;
    use crate::numeric::{Ratio, ICUSD};
    use crate::ProtocolError;
    use rust_decimal::Decimal;
    use rust_decimal_macros::dec;

    #[test]
    fn stable_repayment_never_snaps_principal_above_request() {
        let requested = ICUSD::new(10_000_000_000);
        let debt = ICUSD::new(10_050_000_000);
        let retired = super::cap_claim_repay(requested, debt);
        assert_eq!(retired, requested);
        let (base, fee, total) = stable_repay_pull_e6s(retired, Ratio::new(dec!(0.01))).unwrap();
        assert_eq!((base, fee, total), (100_000_000, 1_000_000, 101_000_000));
        assert_eq!(super::cap_claim_repay(ICUSD::new(u64::MAX), ICUSD::new(10_000_000_001)).0, 10_000_000_001);
    }

    #[test]
    fn fractional_e8_debt_rounds_up_and_fee_is_not_counted_as_principal() {
        let finalized_debt_e8s = 10_000_000_001u64;
        let (base_e6s, fee_e6s, total_e6s) =
            stable_repay_pull_e6s(ICUSD::new(finalized_debt_e8s), Ratio::new(dec!(0.0005)))
                .unwrap();
        assert_eq!(base_e6s, 100_000_001);
        assert_eq!(fee_e6s, 50_000);
        assert_eq!(total_e6s, 100_050_001);
        assert!(u128::from(base_e6s) * 100 >= u128::from(finalized_debt_e8s));
        assert_eq!(
            u128::from(base_e6s) * 100 - u128::from(finalized_debt_e8s),
            99,
            "only decimal conversion rounding may exceed the retired debt",
        );
    }

    #[test]
    fn stable_repay_pull_rejects_fee_overflow() {
        assert!(matches!(
            stable_repay_pull_e6s(ICUSD::new(u64::MAX), Ratio::new(Decimal::MAX)),
            Err(ProtocolError::GenericError(_)),
        ));
    }

    #[test]
    fn stable_liquidation_dust_round_up_pulls_enough_for_full_nonmultiple_debt() {
        let debt_e8s = 10_000_000_001u64;
        let vault = super::Vault {
            owner: candid::Principal::anonymous(),
            borrowed_icusd_amount: ICUSD::new(debt_e8s),
            collateral_amount: 1,
            vault_id: 1,
            collateral_type: candid::Principal::anonymous(),
            last_accrual_time: 0,
            accrued_interest: ICUSD::new(0),
            bot_processing: false,
        };
        let retired =
            super::round_up_partial_liq_dust(&vault, ICUSD::new(debt_e8s - 1), ICUSD::new(100));
        assert_eq!(retired, ICUSD::new(debt_e8s));

        let (base_e6s, fee_e6s, total_e6s) =
            stable_repay_pull_e6s(retired, Ratio::new(dec!(0.0005))).unwrap();
        assert_eq!(base_e6s, 100_000_001);
        assert_eq!(fee_e6s, 50_000);
        assert_eq!(total_e6s, 100_050_001);
        assert!(u128::from(base_e6s) * 100 >= u128::from(retired.0));
        assert!(u128::from(retired.0 / 100) * 100 < u128::from(retired.0));
    }
}

/// LIQ-003: round a partial-liquidation amount up to the vault's full debt if
/// the residual would land in the open interval `(0, min_vault_debt)`.
/// Liquidation retains this collateral-specific rule independently of the
/// ordinary repayment residual policy.
///
/// Returns the (possibly-rounded-up) amount the liquidator will actually
/// consume. The caller is responsible for pulling the corresponding icUSD
/// (or stable) from the liquidator and reducing vault debt by the returned
/// amount.
pub fn round_up_partial_liq_dust(
    vault: &Vault,
    proposed_amount: ICUSD,
    min_vault_debt: ICUSD,
) -> ICUSD {
    let residual = vault.borrowed_icusd_amount.saturating_sub(proposed_amount);
    if residual > ICUSD::new(0) && residual < min_vault_debt {
        vault.borrowed_icusd_amount
    } else {
        proposed_amount
    }
}

#[derive(CandidType, Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct OpenVaultSuccess {
    pub vault_id: u64,
    pub block_index: u64,
}

#[derive(CandidType, Deserialize)]
pub struct VaultArg {
    pub vault_id: u64,
    pub amount: u64,
}

#[derive(CandidType, Clone, Debug, Deserialize, Serialize)]
pub struct OpenVaultV2Args {
    pub operation_id: u64,
    pub collateral_amount: u64,
    pub collateral_type: Option<Principal>,
}

#[derive(CandidType, Clone, Debug, Deserialize, Serialize)]
pub struct OpenVaultAndBorrowV2Args {
    pub operation_id: u64,
    pub collateral_amount: u64,
    pub borrow_amount: u64,
    pub collateral_type: Option<Principal>,
}

#[derive(CandidType, Clone, Debug, Deserialize, Serialize)]
pub struct AddMarginV2Args {
    pub operation_id: u64,
    pub vault_id: u64,
    pub amount: u64,
}

#[derive(CandidType, Clone, Debug, Deserialize, Serialize)]
pub struct VaultOperationIdArg {
    pub operation_id: u64,
}

#[derive(CandidType, Clone, Debug, Deserialize, Serialize)]
pub struct VaultOperationCancelArg {
    pub operation_id: u64,
    pub request: VaultCollateralPullRequest,
}

fn completed_compound_operation_response(
    journal: &VaultCollateralPullJournal,
    operation_id: u64,
    request: &VaultCollateralPullRequest,
) -> Option<Result<OpenVaultSuccess, ProtocolError>> {
    if journal.operation_id != operation_id || &journal.request != request { return None; }
    match &journal.phase {
        VaultCollateralPullPhase::Completed {
            result: VaultOperationResult::OpenVaultAndBorrow { vault_id, block_index, borrowed, failure },
        } => Some(if *borrowed {
            Ok(OpenVaultSuccess { vault_id: *vault_id, block_index: *block_index })
        } else {
            Err(ProtocolError::GenericError(failure.clone().unwrap_or_else(|| {
                format!("Vault created (id={vault_id}) but borrow did not complete.")
            })))
        }),
        _ => None,
    }
}

/// Returns `Principal::anonymous()` as sentinel for old events missing `collateral_type`.
/// The replay handler replaces this with the actual ICP ledger principal.
pub(crate) fn default_collateral_type() -> Principal {
    Principal::anonymous()
}

/// Returns zero ICUSD for serde default of `accrued_interest` field.
fn default_zero_icusd() -> ICUSD {
    ICUSD::new(0)
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Deserialize, Serialize, PartialOrd, Ord)]
pub struct Vault {
    pub owner: Principal,
    pub borrowed_icusd_amount: ICUSD,
    /// Raw collateral amount in token's native precision (e.g., e8s for ICP).
    /// Renamed from `icp_margin_amount`; serde alias handles old events.
    #[serde(alias = "icp_margin_amount")]
    pub collateral_amount: u64,
    pub vault_id: u64,
    /// Ledger canister ID identifying the collateral token.
    /// Old events lack this field; serde default → Principal::anonymous(),
    /// fixed up to ICP ledger principal during event replay.
    #[serde(default = "default_collateral_type")]
    pub collateral_type: Principal,
    /// Nanosecond timestamp of last interest accrual for this vault.
    /// Defaults to 0 for existing vaults (migration sets it in post_upgrade).
    #[serde(default)]
    pub last_accrual_time: u64,
    /// Accumulated interest on this vault's debt.
    /// Sub-component of `borrowed_icusd_amount` — tracks how much is interest vs principal.
    /// Defaults to 0 for existing vaults (backward compat).
    #[serde(default = "default_zero_icusd")]
    pub accrued_interest: ICUSD,
    /// True while the bot has claimed this vault for liquidation but hasn't
    /// confirmed or cancelled yet. Blocks ALL user operations on the vault.
    #[serde(default)]
    pub bot_processing: bool,
}

impl Vault {
    /// Compute the vault's health score: CR / liquidation_ratio.
    /// A score of 1.0 means the vault is at its liquidation threshold.
    /// Higher is healthier. Normalizes across collateral types so that
    /// vaults with different liquidation thresholds can be compared.
    ///
    /// `cr` — the vault's current collateral ratio (from compute_collateral_ratio)
    /// `liquidation_ratio` — the collateral type's liquidation threshold (e.g. 1.33)
    pub fn health_score(&self, cr: f64, liquidation_ratio: f64) -> f64 {
        if self.borrowed_icusd_amount == 0 {
            return f64::MAX;
        }
        if liquidation_ratio <= 0.0 {
            return f64::MAX; // defensive: avoid division by zero
        }
        cr / liquidation_ratio
    }
}

/// Returns an error if the vault is locked for bot processing.
pub fn require_vault_not_processing(vault: &Vault) -> Result<(), ProtocolError> {
    if read_state(|s| s.has_pending_nicp_claim(vault.vault_id)) {
        return Err(ProtocolError::TemporarilyUnavailable(format!(
            "Vault #{} collateral is a protocol-controlled redemption claim", vault.vault_id
        )));
    }
    require_vault_repayment_allowed(vault)
}

/// Repayment changes debt only; it cannot release claim collateral.
fn require_vault_repayment_allowed(vault: &Vault) -> Result<(), ProtocolError> {
    if vault.bot_processing {
        Err(ProtocolError::GenericError(format!(
            "Vault #{} is locked — bot liquidation in progress",
            vault.vault_id
        )))
    } else if crate::state::has_pending_borrow_mint(vault.vault_id) {
        Err(ProtocolError::TemporarilyUnavailable(format!(
            "Vault #{} has an unresolved icUSD mint; retry the exact borrow to reconcile it",
            vault.vault_id
        )))
    } else if crate::state::has_xrpl_vault_exclusion(vault.vault_id) {
        // XRPL icUSD lane: an unresolved borrow mint or admitted repayment burn
        // holds a durable exclusion on this vault.
        Err(ProtocolError::TemporarilyUnavailable(format!(
            "Vault #{} is locked by an unresolved XRPL icUSD operation; retry after it settles",
            vault.vault_id
        )))
    } else {
        Ok(())
    }
}

/// LIQ-101: vault-id wrapper around `require_vault_not_processing` for the
/// liquidation entry points (manual + SP), which only fetch the vault later in
/// their amount-computing read_state. If the liquidation bot has already
/// claimed this vault (`bot_processing` set, with the write-down deferred until
/// the bot's swap settles), a manual / stability-pool liquidation here would
/// seize the same collateral a second time. Mirrors the lock every user op
/// already honors. Absent vault => Ok (a later check surfaces "not found").
pub fn reject_if_bot_processing(vault_id: u64) -> Result<(), ProtocolError> {
    match read_state(|s| s.vault_id_to_vaults.get(&vault_id).cloned()) {
        Some(vault) => require_vault_not_processing(&vault),
        None => Ok(()),
    }
}

#[derive(CandidType, Serialize, Deserialize, Debug)]
pub struct CandidVault {
    pub owner: Principal,
    pub borrowed_icusd_amount: u64,
    /// Kept for frontend backward compatibility
    pub icp_margin_amount: u64,
    pub vault_id: u64,
    /// Raw collateral amount (same value as icp_margin_amount for ICP vaults)
    pub collateral_amount: u64,
    /// Ledger canister ID of the collateral token
    pub collateral_type: Principal,
    /// Accumulated interest portion of the vault's debt (in e8s)
    pub accrued_interest: u64,
    /// Source nICP has been reserved/burned. This claim, not the source token
    /// balance, backs the debt; ordinary collateral payouts are suspended.
    pub nicp_redemption_claim: Option<crate::nicp_redemption::NicpRedemptionClaim>,
}

impl From<Vault> for CandidVault {
    fn from(vault: Vault) -> Self {
        Self {
            owner: vault.owner,
            borrowed_icusd_amount: vault.borrowed_icusd_amount.to_u64(),
            icp_margin_amount: vault.collateral_amount,
            vault_id: vault.vault_id,
            collateral_amount: vault.collateral_amount,
            collateral_type: vault.collateral_type,
            accrued_interest: vault.accrued_interest.to_u64(),
            nicp_redemption_claim: None,
        }
    }
}

impl CandidVault {
    pub fn from_state(vault: Vault, state: &crate::state::State) -> Self {
        let mut public = Self::from(vault);
        if let Some(claim) = state.nicp_redemption_claim.as_ref()
            .filter(|claim| claim.vault_id == public.vault_id && claim.blocks_vault())
        {
            public.collateral_amount = 0;
            public.icp_margin_amount = 0;
            public.nicp_redemption_claim = Some(claim.clone());
        }
        public
    }
}

/// Redeem icUSD for ckStable tokens from the protocol's reserves.
/// Requests requiring vault spillover are held before the icUSD pull until
/// spillover receipt recovery is supported by the reserve journal.
pub async fn redeem_reserves(
    icusd_amount_raw: u64,
    preferred_token: Option<Principal>,
) -> Result<crate::ReserveRedemptionResult, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let _guard_principal = GuardPrincipal::new(caller, "redeem_reserves")?;

    // A retained row means a previous pull, payout, or refund may have settled
    // without a trustworthy reply. Until exact ledger history resolves it, do
    // not start another redemption for any caller.
    if read_state(reserve_redemption_admission_blocked) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "A prior reserve redemption is awaiting exact settlement reconciliation.".into(),
        ));
    }

    // RED-101 / RED-003: gate on protocol mode here too. The endpoint keeps its
    // own validate_mode() (defense in depth), but the spillover branch below
    // calls record_redemption_on_vault_run DIRECTLY (it does not route through
    // redeem_collateral), so the redeem_collateral gate does not cover it. Gate
    // at this entry point so the reserve path is covered by construction as well.
    if read_state(|s| s.mode) == Mode::ReadOnly {
        return Err(ProtocolError::read_only_mode());
    }

    let icusd_amount: ICUSD = icusd_amount_raw.into();

    if icusd_amount < read_state(|s| s.min_icusd_amount) {
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: read_state(|s| s.min_icusd_amount).to_u64(),
        });
    }

    // Check reserve redemptions are enabled
    let (enabled, reserve_fee_ratio, ckusdt_ledger, ckusdc_ledger, treasury, icusd_ledger) = read_state(|s| {
        (
            s.reserve_redemptions_enabled,
            s.reserve_redemption_fee,
            s.ckusdt_ledger_principal,
            s.ckusdc_ledger_principal,
            s.treasury_principal,
            s.icusd_ledger_principal,
        )
    });

    if !enabled {
        return Err(ProtocolError::GenericError(
            "Reserve redemptions are currently disabled.".to_string(),
        ));
    }

    // Determine which ledger to use
    let stable_ledger = if let Some(pref) = preferred_token {
        // Validate it's one of our known stable ledgers
        if Some(pref) == ckusdt_ledger || Some(pref) == ckusdc_ledger {
            pref
        } else {
            return Err(ProtocolError::GenericError(
                "Preferred token is not a supported reserve token.".to_string(),
            ));
        }
    } else {
        // Default: try ckUSDT first, then ckUSDC
        ckusdt_ledger.or(ckusdc_ledger).ok_or_else(|| {
            ProtocolError::GenericError("No reserve token ledgers configured.".to_string())
        })?
    };

    // Calculate fee (flat rate)
    let fee_icusd = icusd_amount * reserve_fee_ratio;
    let net_icusd = icusd_amount - fee_icusd;

    // Apply dynamic Redemption Margin Ratio: redeemers get RMR × face value
    let rmr = read_state(|s| s.get_redemption_margin_ratio());
    let effective_icusd = net_icusd * rmr;

    // Convert e8s (icUSD) to e6s (ckStable): divide by 100
    let net_e6s = effective_icusd.to_u64() / 100;
    let fee_e6s = fee_icusd.to_u64() / 100;

    if net_e6s == 0 {
        return Err(ProtocolError::GenericError(
            "Redemption amount too small after fee.".to_string(),
        ));
    }

    // Check reserve balance before pulling icUSD
    let reserve_balance = management::get_token_balance(stable_ledger)
        .await
        .map_err(|e| {
            ProtocolError::TemporarilyUnavailable(format!("Cannot query reserve balance: {}", e))
        })?;

    // Determine how much can come from reserves vs vault spillover.
    // Each ICRC-1 transfer also costs a ledger fee (deducted from sender balance).
    // Query the actual fee from the ledger rather than hardcoding.
    let ledger_fee = management::get_ledger_fee(stable_ledger)
        .await
        .unwrap_or(10_000); // fallback to 10_000 e6s (0.01 USD) if query fails
    let fee_budget = if fee_e6s > 0 {
        ledger_fee.checked_mul(2)
    } else {
        Some(ledger_fee)
    }.ok_or_else(|| ProtocolError::GenericError("Reserve ledger fee budget overflowed.".into()))?;
    let total_needed_e6s = net_e6s.checked_add(fee_e6s)
        .and_then(|amount| amount.checked_add(fee_budget))
        .ok_or_else(|| ProtocolError::GenericError("Reserve redemption requirement overflowed.".into()))?;
    let reserve_fee_floor = fee_e6s.checked_add(fee_budget)
        .ok_or_else(|| ProtocolError::GenericError("Reserve fee requirement overflowed.".into()))?;
    let available_for_user = if reserve_balance >= total_needed_e6s {
        net_e6s
    } else if reserve_balance > reserve_fee_floor {
        // Partial: reserve can cover some but not all
        reserve_balance - reserve_fee_floor
    } else {
        0
    };

    let spillover_e6s = net_e6s.saturating_sub(available_for_user);
    let spillover_e8s = spillover_e6s.checked_mul(100)
        .ok_or_else(|| ProtocolError::GenericError("Reserve spillover amount overflowed.".into()))?;
    if spillover_e8s > 0 {
        return Err(ProtocolError::TemporarilyUnavailable(
            "Reserve redemption is held when vault spillover is required; retry after reserve liquidity is restored.".into(),
        ));
    }
    let raw_spillover_refund_budget_e8s =
        reserve_spillover_raw_refund_budget(net_icusd.to_u64(), available_for_user, rmr);

    // Reserve the complete external-operation tuple before the icUSD pull.
    // This row is the upgrade-safe fail-closed boundary for every later leg.
    let journal = mutate_state(|state| {
        let still_supported = Some(stable_ledger) == state.ckusdt_ledger_principal
            || Some(stable_ledger) == state.ckusdc_ledger_principal;
        if state.mode == Mode::ReadOnly
            || icusd_amount < state.min_icusd_amount
            || !state.reserve_redemptions_enabled
            || state.reserve_redemption_fee != reserve_fee_ratio
            || state.get_redemption_margin_ratio() != rmr
            || !still_supported
            || state.treasury_principal != treasury
            || state.icusd_ledger_principal != icusd_ledger
            || reserve_redemption_admission_blocked(state)
        {
            return None;
        }
        let operation_id = state.next_op_nonce();
        let payout_op_nonce = state.next_op_nonce();
        let treasury_op_nonce = if fee_e6s > 0 && treasury.is_some() {
            Some(state.next_op_nonce())
        } else {
            None
        };
        let pull_created_at_time_ns = management::nonce_to_created_at_time(operation_id);
        let payout_created_at_time_ns = management::nonce_to_created_at_time(payout_op_nonce);
        let journal = crate::state::ReserveRedemptionJournal {
            operation_id,
            caller,
            icusd_amount_e8s: icusd_amount.to_u64(),
            fee_icusd_e8s: fee_icusd.to_u64(),
            fee_stable_e6s: fee_e6s,
            raw_dust_refund_e8s: raw_spillover_refund_budget_e8s,
            pull_ledger: state.icusd_ledger_principal,
            pull_from: icrc_ledger_types::icrc1::account::Account {
                owner: caller,
                subaccount: None,
            },
            pull_to: icrc_ledger_types::icrc1::account::Account {
                owner: ic_cdk::id(),
                subaccount: None,
            },
            pull_amount_e8s: icusd_amount.to_u64(),
            pull_fee_e8s: None,
            pull_memo: operation_id.to_be_bytes().to_vec(),
            pull_created_at_time_ns,
            pull_op_nonce: operation_id,
            payout_ledger: stable_ledger,
            payout_from_subaccount: None,
            payout_to: icrc_ledger_types::icrc1::account::Account {
                owner: caller,
                subaccount: None,
            },
            payout_amount_e6s: available_for_user,
            payout_fee_e6s: None,
            payout_memo: payout_op_nonce.to_be_bytes().to_vec(),
            payout_created_at_time_ns,
            payout_op_nonce,
            treasury_ledger: treasury_op_nonce.map(|_| stable_ledger),
            treasury_to: treasury.filter(|_| treasury_op_nonce.is_some()).map(|owner| {
                icrc_ledger_types::icrc1::account::Account { owner, subaccount: None }
            }),
            treasury_amount_e6s: treasury_op_nonce.map(|_| fee_e6s),
            treasury_memo: treasury_op_nonce.map(|nonce| nonce.to_be_bytes().to_vec()),
            treasury_created_at_time_ns: treasury_op_nonce
                .map(management::nonce_to_created_at_time),
            treasury_op_nonce,
            treasury_fee_required: treasury_op_nonce.is_some(),
            treasury_block_index: None,
            payout_no_effect_tuples: Vec::new(),
            refund_ledger: None,
            refund_amount_e8s: None,
            refund_memo: None,
            refund_created_at_time_ns: None,
            refund_op_nonce: None,
            refund_history: Vec::new(),
            refund_history_pruned_count: 0,
            refund_retry_count: 0,
            refund_retry_is_same_tuple: false,
            refund_block_index: None,
            pull_block_index: None,
            payout_block_index: None,
            phase: crate::state::ReserveRedemptionPhase::PullSubmitted,
        };
        state.reserve_redemption_journals.insert(operation_id, journal.clone());
        Some(journal)
    });
    let Some(journal) = journal else {
        return Err(ProtocolError::TemporarilyUnavailable(
            "Another reserve redemption has already reserved settlement.".into(),
        ));
    };

    // A typed ledger rejection proves this first attempt had no effect. Remove
    // only the exact pre-dispatch reservation; a reconciler may already have
    // advanced it while the callback was in flight.
    let icusd_block_index = match management::transfer_reserve_redemption_pull(&journal).await {
        Ok(block_index) => block_index,
        Err(management::ReserveRedemptionPullError::DefinitiveNoEffect(error)) => {
            mutate_state(|state| {
                if state.reserve_redemption_journals.get(&journal.operation_id) == Some(&journal) {
                    state.reserve_redemption_journals.remove(&journal.operation_id);
                }
            });
            return Err(ProtocolError::TransferFromError(error, icusd_amount.to_u64()));
        }
        Err(management::ReserveRedemptionPullError::Ambiguous(error)) => {
            log!(INFO, "[redeem_reserves] icUSD pull outcome is unresolved for operation {}: {:?}", journal.operation_id, error);
            return Err(ProtocolError::TemporarilyUnavailable(
                "The icUSD pull outcome is unresolved; this redemption is held for reconciliation.".into(),
            ));
        }
    };
    if !mutate_state(|state| state.record_reserve_redemption_receipt(
        journal.operation_id,
        &journal,
        icusd_block_index,
        crate::state::ReserveRedemptionReceiptLeg::Pull,
    )) {
        // Reconciliation owns the newer snapshot. Continue only from that
        // persisted state, never from the stale callback's local tuple.
        return match continue_reserve_redemption(journal.operation_id).await? {
            Some(result) => Ok(result),
            None => Err(ProtocolError::TemporarilyUnavailable(
                "The redemption was completed or refunded while its original callback was stale.".into(),
            )),
        };
    }
    match continue_reserve_redemption(journal.operation_id).await? {
        Some(result) => Ok(result),
        None => Err(ProtocolError::TemporarilyUnavailable(
            "The stable payout had a definitive no-effect response and the full icUSD refund settled.".into(),
        )),
    }
}

/// Thin wrapper for backward compatibility. Calls `redeem_collateral` with ICP.
pub async fn redeem_icp(icusd_amount: u64) -> Result<SuccessWithFee, ProtocolError> {
    let icp_ledger = read_state(|s| s.icp_collateral_type());
    redeem_collateral(icp_ledger, icusd_amount).await
}

/// Generic collateral redemption: burn icUSD and receive collateral tokens.
/// Currently the redemption logic (vault sorting, pending transfers) is ICP-centric,
/// but the API surface supports any collateral type. The internal logic will be
/// generalized per-collateral when a second collateral type is actually added.
pub async fn redeem_collateral(
    collateral_type: Principal,
    _icusd_amount: u64,
) -> Result<SuccessWithFee, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let _guard_principal = GuardPrincipal::new(caller, "redeem_collateral")?;

    // RED-101 / RED-003: gate redemption on protocol mode at the shared internal
    // entry point, not just at the Candid endpoints. ReadOnly auto-latches on
    // insolvency (total collateral ratio < 100%, or the deficit account over its
    // threshold); redeeming then extracts collateral at oracle face value from an
    // already-insolvent protocol, deepening the bad-debt position. Placed after
    // the guard and before any icUSD is pulled so every redemption surface
    // (redeem_icp, redeem_collateral) is covered by construction. The Wave-9
    // fix lived only in main.rs::validate_mode and the redeem_icp endpoint
    // bypassed it. Same error as that gate via the shared constructor.
    if read_state(|s| s.mode) == Mode::ReadOnly {
        return Err(ProtocolError::read_only_mode());
    }

    let icusd_amount: ICUSD = _icusd_amount.into();

    if icusd_amount < read_state(|s| s.min_icusd_amount) {
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: read_state(|s| s.min_icusd_amount).to_u64(),
        });
    }

    // Input sanity: the caller-supplied collateral type must exist. The type
    // actually seized is the redemption-priority winner resolved below; the
    // caller's argument cannot target a specific collateral (priority order
    // is a protocol-level peg defense).
    if read_state(|s| s.get_collateral_status(&collateral_type)).is_none() {
        return Err(ProtocolError::GenericError(format!(
            "Collateral type {} not found.",
            collateral_type
        )));
    }

    // RED-002 (audit 2026-06-09): resolve the redemption-priority winner
    // BEFORE pulling icUSD, and key every check on it. Previously freshness,
    // fee pricing, and the base-rate bump used the caller-supplied type while
    // the water-fill seized the priority winner, so a redeemer could pass a
    // deep-debt type to floor the dynamic fee while draining a thin type
    // against a price with no staleness gate.
    let selected_run = read_state(|s| s.redemption_runs().into_iter().next());
    let Some(selected_run) = selected_run else {
        return Err(ProtocolError::TemporarilyUnavailable(
            "No eligible collateral vaults are available for redemption.".to_string(),
        ));
    };
    let redeem_ct = selected_run.collateral_type;

    let redeem_status = read_state(|s| s.get_collateral_status(&redeem_ct));
    if let Some(status) = redeem_status {
        if !status.allows_redemption() {
            return Err(ProtocolError::GenericError(format!(
                "Redemption is not allowed for collateral type {}.",
                redeem_ct
            )));
        }
    } else {
        return Err(ProtocolError::GenericError(format!(
            "Collateral type {} not found.",
            redeem_ct
        )));
    }

    // Fail closed on a stale price for the collateral actually being seized
    // (VER-001 ceiling applies inside ensure_fresh_price_for).
    refresh_redemption_candidate_prices().await?;
    let pre_pull_run = read_state(|s| legacy_redemption_run_for_request(s, collateral_type))?;
    let pre_pull_snapshot = RedemptionRunSnapshot::capture(&pre_pull_run);
    let redeem_ct = pre_pull_run.collateral_type;
    let collateral_price = Decimal::from_f64_retain(pre_pull_run.price_usd).ok_or(
        ProtocolError::TemporarilyUnavailable("No price available for collateral".to_string()),
    )?;
    let current_collateral_price = UsdIcp::from(collateral_price);

    // RED-001 (audit 2026-06-09): reject claims that exceed what the
    // water-fill can consume. Without this, the full claim was burned and the
    // payout was computed from the claim rather than the consumed amount,
    // draining co-collateral vaults' shared backing for debt that was never
    // redeemed. The estimate uses the pre-pull fee/RMR; any residual gap
    // (state moving during the icUSD pull) is covered by the unconsumed
    // refund below.
    let (estimated_effective, run_debt, max_input, payout_representable) = read_state(|s| {
        let base_fee = s.get_redemption_fee_for(&redeem_ct, icusd_amount);
        let fee_est = icusd_amount * base_fee;
        let rmr = s.get_redemption_margin_ratio();
        let run = s
            .redemption_runs()
            .into_iter()
            .next()
            .filter(|run| run.collateral_type == redeem_ct);
        let effective = (icusd_amount - fee_est) * rmr;
        let payout_representable = run
            .as_ref()
            .and_then(|run| {
                let price = Decimal::from_f64_retain(run.price_usd)?;
                let simulated = s.simulate_redemption_for_vault_ids(
                    effective,
                    UsdIcp::from(price),
                    &run.collateral_type,
                    &run.vault_ids,
                )?;
                simulated_collateral_total_raw(&simulated)
            })
            .is_some();
        (
            effective,
            run.as_ref().map(|run| run.eligible_debt_e8s).unwrap_or(0),
            run.as_ref()
                .map(|run| max_input_for_run(s, run))
                .unwrap_or(0),
            payout_representable,
        )
    });
    if _icusd_amount > max_input || estimated_effective.to_u64() > run_debt {
        return Err(ProtocolError::GenericError(format!(
            "The requested amount exceeds the current first collateral run capacity ({} icUSD e8s). Refresh and review the redemption order.",
            max_input
        )));
    }
    if !payout_representable {
        return Err(ProtocolError::TemporarilyUnavailable(
            "The selected collateral payout exceeds the supported raw-token range.".to_string(),
        ));
    }

    match transfer_icusd_from(icusd_amount, caller).await {
        Ok(block_index) => {
            // The pull is an await boundary. If global rank or eligible capacity
            // changed while it was in flight, refund the full input before any
            // fee/base-rate mutation or vault seizure.
            if let Err(error) = refresh_redemption_candidate_prices().await {
                return Err(refund_rejected_quoted_redemption(
                    caller,
                    icusd_amount.to_u64(),
                    block_index,
                    error,
                )
                .await);
            }
            let post_pull_run = read_state(|state| state.redemption_runs().into_iter().next());
            let Some(post_pull_run) = post_pull_run else {
                return Err(refund_rejected_quoted_redemption(
                    caller,
                    icusd_amount.to_u64(),
                    block_index,
                    ProtocolError::TemporarilyUnavailable(
                        "No eligible collateral run remains after the icUSD pull.".to_string(),
                    ),
                )
                .await);
            };
            if let Some(error) = redemption_run_snapshot_error(&pre_pull_snapshot, &post_pull_run) {
                return Err(refund_rejected_quoted_redemption(
                    caller,
                    icusd_amount.to_u64(),
                    block_index,
                    legacy_redemption_error(error),
                )
                .await);
            }
            let post_pull = match get_redemption_quote(icusd_amount.to_u64()) {
                Ok(quote) => quote,
                Err(error) => {
                    return Err(refund_rejected_quoted_redemption(
                        caller,
                        icusd_amount.to_u64(),
                        block_index,
                        legacy_redemption_error(error),
                    )
                    .await)
                }
            };
            if post_pull.collateral_type != redeem_ct {
                return Err(refund_rejected_quoted_redemption(
                    caller,
                    icusd_amount.to_u64(),
                    block_index,
                    ProtocolError::GenericError(format!(
                        "The redemption priority changed from {} to {}. Refresh and review the redemption order.",
                        redeem_ct, post_pull.collateral_type
                    )),
                )
                .await);
            }
            let run_vault_ids = read_state(|state| {
                state
                    .redemption_runs()
                    .into_iter()
                    .next()
                    .filter(|run| run.collateral_type == redeem_ct)
                    .map(|run| run.vault_ids)
            });
            let Some(run_vault_ids) = run_vault_ids else {
                return Err(refund_rejected_quoted_redemption(
                    caller,
                    icusd_amount.to_u64(),
                    block_index,
                    ProtocolError::TemporarilyUnavailable(
                        "The selected collateral run changed before execution.".to_string(),
                    ),
                )
                .await);
            };
            let mutation_result = mutate_state(|s| {
                // Wave-14b CDP-03: price the fee against the per-collateral
                // base rate, and write the post-redemption rate back to the
                // per-collateral config (NOT the legacy global fields). A
                // redemption against one collateral no longer corrupts the
                // base rate used to price redemptions against any other.
                // RED-002: keyed on the seized collateral, not the caller's.
                let base_fee = s.get_redemption_fee_for(&redeem_ct, icusd_amount);
                let fee_amount = icusd_amount * base_fee;

                // Apply dynamic Redemption Margin Ratio: redeemers get RMR × face value
                let rmr = s.get_redemption_margin_ratio();
                let effective_icusd = (icusd_amount - fee_amount) * rmr;

                let outcome = crate::event::record_redemption_on_vault_run(
                    s,
                    caller,
                    effective_icusd,
                    fee_amount,
                    current_collateral_price,
                    block_index,
                    redeem_ct,
                    &run_vault_ids,
                    None,
                )
                .map_err(|error| {
                    legacy_redemption_error(redemption_record_error_to_protocol(error))
                })?;

                crate::record_per_collateral_redemption_fee(
                    s,
                    &redeem_ct,
                    base_fee,
                    ic_cdk::api::time(),
                );

                // RED-001: refund the unconsumed remainder of the claim in raw
                // icUSD (un-scale by RMR; the fee stays with the protocol as
                // priced). Floor division favors the protocol; capped at the
                // post-fee pull so a refund can never exceed what was taken.
                let refund_e8s = redemption_raw_refund(
                    (icusd_amount - fee_amount).to_u64(),
                    outcome.consumed.to_u64(),
                    rmr,
                    (icusd_amount - fee_amount).to_u64(),
                );

                // Wave-8e LIQ-005: route a configurable fraction of the
                // redemption fee toward deficit repayment. The redeemer's
                // icUSD has already been burned via `transfer_icusd_from`
                // (the protocol's main account is the icUSD minting
                // account), so the supply side is already correct — this
                // is a pure state mutation that decrements the deficit.
                let _routing = crate::treasury::plan_fee_routing(
                    s,
                    fee_amount,
                    crate::event::FeeSource::RedemptionFee,
                );

                Ok((fee_amount, outcome, refund_e8s))
            });
            let (fee_amount, outcome, refund_e8s) = match mutation_result {
                Ok(result) => result,
                Err(error) => {
                    return Err(refund_rejected_quoted_redemption(
                        caller,
                        icusd_amount.to_u64(),
                        block_index,
                        error,
                    )
                    .await)
                }
            };

            // RED-001: pay back the unconsumed icUSD. Same saga as
            // redeem_reserves (Wave-4 ICC-007): inline refund first, durable
            // `pending_refunds` entry (keyed by the unique burn block index,
            // nonce reused across retries) if the inline transfer fails.
            if refund_e8s > 0 {
                let refund_nonce = mutate_state(|s| s.next_op_nonce());
                match management::transfer_icusd_with_nonce(
                    ICUSD::from(refund_e8s),
                    caller,
                    refund_nonce,
                )
                .await
                {
                    Ok(refund_block) => {
                        log!(
                            INFO,
                            "[redeem_collateral] Refunded {} unconsumed icUSD to {} (block {})",
                            refund_e8s,
                            caller,
                            refund_block
                        );
                    }
                    Err(refund_err) => {
                        log!(INFO,
                            "[redeem_collateral] Unconsumed-claim refund of {} icUSD to {} failed: {:?}. Enqueueing durable refund (block {}).",
                            refund_e8s, caller, refund_err, block_index
                        );
                        mutate_state(|s| {
                            s.pending_refunds.insert(
                                block_index,
                                crate::state::PendingRefund {
                                    user: caller,
                                    amount_e8s: refund_e8s,
                                    retry_count: 0,
                                    op_nonce: refund_nonce,
                                },
                            );
                        });
                    }
                }
            }

            ic_cdk_timers::set_timer(std::time::Duration::from_secs(0), || {
                ic_cdk::spawn(crate::process_pending_transfer())
            });
            Ok(SuccessWithFee {
                block_index,
                fee_amount_paid: fee_amount.to_u64(),
                collateral_amount_received: Some(outcome.margin.to_u64()),
                debt_liquidated_e8s: None, // SP-101
                stable_pulled_e6s: None,   // SP-110
                xrp_claim_id: None,
            })
        }
        Err(transfer_from_error) => Err(ProtocolError::TransferFromError(
            transfer_from_error,
            icusd_amount.to_u64(),
        )),
    }
}

/// Execute a vault-only redemption against exactly the first globally ranked
/// same-collateral run. The submitted token and net payout floor are checked
/// again after the icUSD pull and before any vault mutation.
pub async fn redeem_quoted(
    request: RedeemQuotedRequest,
) -> Result<RedemptionResult, RedemptionError> {
    let caller = ic_cdk::api::caller();
    let _guard = GuardPrincipal::new(caller, "redeem_quoted")?;
    if read_state(|state| state.mode) == Mode::ReadOnly {
        return Err(ProtocolError::read_only_mode().into());
    }
    if request.amount_e8s < read_state(|state| state.min_icusd_amount.to_u64()) {
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: read_state(|state| state.min_icusd_amount.to_u64()),
        }
        .into());
    }

    // Refresh only the quoted collateral. After the await, rebuild the global
    // queue so stale rank changes fail closed instead of paying another asset.
    refresh_redemption_candidate_prices().await?;
    let pre_quote = get_redemption_quote(request.amount_e8s)?;
    if pre_quote.collateral_type != request.expected_collateral_type {
        return Err(RedemptionError::RedemptionPriorityChanged {
            expected: request.expected_collateral_type,
            actual: pre_quote.collateral_type,
        });
    }
    if pre_quote.net_collateral_raw < request.min_net_collateral_raw {
        return Err(RedemptionError::RedemptionMinimumNotMet {
            minimum_net_raw: request.min_net_collateral_raw,
            actual_net_raw: pre_quote.net_collateral_raw,
        });
    }

    match transfer_icusd_from(ICUSD::from(request.amount_e8s), caller).await {
        Err(error) => Err(ProtocolError::TransferFromError(error, request.amount_e8s).into()),
        Ok(block_index) => {
            // The pull awaited. A concurrent redemption or a refreshed price can
            // change the global first run. Validate a fresh snapshot before any
            // fee update, event, debt mutation, or collateral seizure.
            if let Err(error) = refresh_redemption_candidate_prices().await {
                return Err(refund_rejected_quoted_redemption(
                    caller,
                    request.amount_e8s,
                    block_index,
                    RedemptionError::from(error),
                )
                .await);
            }
            let post_quote = match get_redemption_quote(request.amount_e8s) {
                Ok(quote) => quote,
                Err(error) => {
                    return Err(refund_rejected_quoted_redemption(
                        caller,
                        request.amount_e8s,
                        block_index,
                        error,
                    )
                    .await)
                }
            };
            if post_quote.collateral_type != request.expected_collateral_type {
                let error = RedemptionError::RedemptionPriorityChanged {
                    expected: request.expected_collateral_type,
                    actual: post_quote.collateral_type,
                };
                return Err(refund_rejected_quoted_redemption(
                    caller,
                    request.amount_e8s,
                    block_index,
                    error,
                )
                .await);
            }
            if post_quote.net_collateral_raw < request.min_net_collateral_raw {
                let error = RedemptionError::RedemptionMinimumNotMet {
                    minimum_net_raw: request.min_net_collateral_raw,
                    actual_net_raw: post_quote.net_collateral_raw,
                };
                return Err(refund_rejected_quoted_redemption(
                    caller,
                    request.amount_e8s,
                    block_index,
                    error,
                )
                .await);
            }

            let mutation_result: Result<
                (ICUSD, crate::event::RedemptionOutcome, u64, String, u8),
                RedemptionError,
            > = mutate_state(|state| {
                // No await separates the post-pull check from this mutation.
                let run = state.redemption_runs().into_iter().next().ok_or_else(|| {
                    RedemptionError::RedemptionQuoteUnavailable(
                        "Eligible collateral run disappeared.".to_string(),
                    )
                })?;
                if run.collateral_type != request.expected_collateral_type {
                    return Err(RedemptionError::RedemptionPriorityChanged {
                        expected: request.expected_collateral_type,
                        actual: run.collateral_type,
                    });
                }
                let max_input = max_input_for_run(state, &run);
                if request.amount_e8s > max_input {
                    return Err(RedemptionError::RedemptionCapacityExceeded {
                        max_input_icusd_e8s: max_input,
                    });
                }
                let amount = ICUSD::from(request.amount_e8s);
                let fee_ratio = state.get_redemption_fee_for(&run.collateral_type, amount);
                let fee = amount * fee_ratio;
                let rmr = state.get_redemption_margin_ratio();
                let effective = (amount - fee) * rmr;
                let price =
                    UsdIcp::from(Decimal::from_f64_retain(run.price_usd).ok_or_else(|| {
                        RedemptionError::RedemptionQuoteUnavailable(
                            "Collateral price is unavailable.".to_string(),
                        )
                    })?);
                let simulated = state
                    .simulate_redemption_for_vault_ids(
                        effective,
                        price,
                        &run.collateral_type,
                        &run.vault_ids,
                    )
                    .ok_or_else(|| {
                        RedemptionError::RedemptionQuoteUnavailable(
                            "The selected collateral payout exceeds the supported raw-token range."
                                .to_string(),
                        )
                    })?;
                let gross = simulated_collateral_total_raw(&simulated).ok_or_else(|| {
                    RedemptionError::RedemptionQuoteUnavailable(
                        "The selected collateral payout exceeds the supported raw-token range."
                            .to_string(),
                    )
                })?;
                let config = state
                    .get_collateral_config(&run.collateral_type)
                    .ok_or_else(|| {
                        RedemptionError::RedemptionQuoteUnavailable(
                            "Collateral configuration disappeared.".to_string(),
                        )
                    })?;
                let net = gross.saturating_sub(config.ledger_fee);
                if net < request.min_net_collateral_raw {
                    return Err(RedemptionError::RedemptionMinimumNotMet {
                        minimum_net_raw: request.min_net_collateral_raw,
                        actual_net_raw: net,
                    });
                }

                let ct = run.collateral_type;
                let symbol = run.symbol;
                let decimals = run.decimals;
                let outcome = crate::event::record_redemption_on_vault_run(
                    state,
                    caller,
                    effective,
                    fee,
                    price,
                    block_index,
                    ct,
                    &run.vault_ids,
                    Some(request.min_net_collateral_raw),
                )
                .map_err(redemption_record_error_to_protocol)?;
                crate::record_per_collateral_redemption_fee(
                    state,
                    &ct,
                    fee_ratio,
                    ic_cdk::api::time(),
                );
                let refund_e8s = redemption_raw_refund(
                    (amount - fee).to_u64(),
                    outcome.consumed.to_u64(),
                    rmr,
                    (amount - fee).to_u64(),
                );
                if refund_e8s > 0 {
                    let refund_nonce = state.next_op_nonce();
                    state.pending_refunds.insert(
                        block_index,
                        crate::state::PendingRefund {
                            user: caller,
                            amount_e8s: refund_e8s,
                            retry_count: 0,
                            op_nonce: refund_nonce,
                        },
                    );
                }
                let _ = crate::treasury::plan_fee_routing(
                    state,
                    fee,
                    crate::event::FeeSource::RedemptionFee,
                );
                Ok((fee, outcome, net, symbol, decimals))
            });

            let (fee, outcome, net, symbol, decimals) = match mutation_result {
                Ok(values) => values,
                Err(error) => {
                    return Err(refund_rejected_quoted_redemption(
                        caller,
                        request.amount_e8s,
                        block_index,
                        error,
                    )
                    .await)
                }
            };

            ic_cdk_timers::set_timer(std::time::Duration::from_secs(0), || {
                ic_cdk::spawn(crate::process_pending_transfer())
            });
            Ok(RedemptionResult {
                icusd_block_index: block_index,
                fee_paid_e8s: fee.to_u64(),
                collateral_type: post_quote.collateral_type,
                symbol,
                decimals,
                net_collateral_raw: net,
                payout_status: RedemptionPayoutStatus::Queued,
            })
        }
    }
}

async fn refund_rejected_quoted_redemption<E>(
    caller: Principal,
    amount_e8s: u64,
    original_block: u64,
    reason: E,
) -> E {
    let refund_nonce = mutate_state(|state| state.next_op_nonce());
    match management::transfer_icusd_with_nonce(ICUSD::from(amount_e8s), caller, refund_nonce).await
    {
        Ok(_) => reason,
        Err(refund_error) => {
            mutate_state(|state| {
                persist_rejected_redemption_refund(
                    state,
                    caller,
                    original_block,
                    amount_e8s,
                    refund_nonce,
                );
            });
            log!(INFO,
                "[redeem_quoted] Full icUSD refund for rejected redemption {} is queued after transfer failure: {:?}",
                original_block, refund_error
            );
            reason
        }
    }
}

pub async fn open_vault(
    collateral_amount_raw: u64,
    collateral_type_opt: Option<Principal>,
) -> Result<OpenVaultSuccess, ProtocolError> {
    let caller = ic_cdk::api::caller();
    // Pass operation name to guard for better tracking
    let guard_principal = match GuardPrincipal::new(caller, "open_vault") {
        Ok(guard) => guard,
        Err(GuardError::AlreadyProcessing) => {
            log!(
                INFO,
                "[open_vault] Principal {:?} already has an ongoing operation",
                caller
            );
            return Err(ProtocolError::AlreadyProcessing);
        }
        Err(GuardError::StaleOperation) => {
            log!(
                INFO,
                "[open_vault] Principal {:?} has a stale operation that's being cleaned up",
                caller
            );
            return Err(ProtocolError::TemporarilyUnavailable(
                "Previous operation is being cleaned up. Please try again in a few seconds."
                    .to_string(),
            ));
        }
        Err(err) => return Err(err.into()),
    };

    // Resolve collateral type: default to ICP if not specified
    let collateral_type =
        collateral_type_opt.unwrap_or_else(|| read_state(|s| s.icp_collateral_type()));

    // Look up CollateralConfig; check status is Active
    let (config_ledger, config_status, min_deposit, is_native_xrp) =
        read_state(|s| match s.get_collateral_config(&collateral_type) {
            Some(config) => Ok((
                config.ledger_canister_id,
                config.status,
                config.min_collateral_deposit,
                config.is_native_xrp(),
            )),
            None => Err(ProtocolError::GenericError(
                "Collateral type not supported.".to_string(),
            )),
        })?;

    // P2: native-XRP collateral is custodied on the XRP Ledger (chains::xrp), not
    // pulled via an ICRC `transfer_from`. Its deposit flow (open-then-verify) is
    // wired in P3; until then reject opens through this ICRC path so XRP collateral
    // can never be silently mishandled as an ICRC token.
    if is_native_xrp {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "Native-XRP collateral uses the XRP deposit flow (not yet enabled).".to_string(),
        ));
    }

    if !config_status.allows_open() {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "Collateral type is not accepting new vaults.".to_string(),
        ));
    }

    let icp_margin_amount: ICP = collateral_amount_raw.into();

    if min_deposit > 0 && icp_margin_amount < ICP::new(min_deposit) {
        guard_principal.fail();
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: min_deposit,
        });
    }

    match transfer_collateral_from(collateral_amount_raw, caller, config_ledger).await {
        Ok(block_index) => {
            // Wrap state mutation in catch_unwind so that if vault record
            // creation panics (e.g. OOM), we can refund the collateral
            // instead of silently losing it.
            let vault_result = catch_unwind(AssertUnwindSafe(|| {
                mutate_state(|s| {
                    let vault_id = s.increment_vault_id();
                    record_open_vault(
                        s,
                        Vault {
                            owner: caller,
                            borrowed_icusd_amount: 0.into(),
                            collateral_amount: collateral_amount_raw,
                            vault_id,
                            collateral_type,
                            last_accrual_time: ic_cdk::api::time(),
                            accrued_interest: ICUSD::new(0),
                            bot_processing: false,
                        },
                        block_index,
                    );
                    vault_id
                })
            }));

            match vault_result {
                Ok(vault_id) => {
                    log!(INFO, "[open_vault] opened vault with id: {vault_id}");
                    guard_principal.complete();
                    Ok(OpenVaultSuccess {
                        vault_id,
                        block_index,
                    })
                }
                Err(panic_info) => {
                    // State mutation failed -- refund collateral to caller
                    log!(INFO,
                        "[open_vault] CRITICAL: vault record creation panicked after collateral transfer \
                         (block {}). Attempting refund of {} to {}. Panic: {:?}",
                        block_index, collateral_amount_raw, caller, panic_info
                    );

                    // Best-effort refund: transfer collateral back minus ledger fee
                    let ledger_fee = read_state(|s| {
                        s.get_collateral_config(&collateral_type)
                            .map(|c| c.ledger_fee)
                            .unwrap_or(10_000)
                    });
                    if collateral_amount_raw > ledger_fee {
                        match management::transfer_collateral_with_nonce_and_fee_status(
                            collateral_amount_raw - ledger_fee, Some(ledger_fee),
                            caller,
                            config_ledger, mutate_state(|s| s.next_op_nonce()),
                        )
                        .await
                        {
                            Ok(refund_block) => {
                                log!(
                                    INFO,
                                    "[open_vault] Refunded {} collateral to {} (block {})",
                                    collateral_amount_raw - ledger_fee,
                                    caller,
                                    refund_block
                                );
                            }
                            Err(refund_err) => {
                                log!(INFO,
                                    "[open_vault] CRITICAL: collateral refund ALSO failed for {}! \
                                     Amount: {}, ledger: {}. Error: {:?}. Manual intervention required.",
                                    caller, collateral_amount_raw, config_ledger, refund_err
                                );
                            }
                        }
                    }
                    guard_principal.fail();
                    Err(ProtocolError::GenericError(
                        "Vault creation failed after collateral transfer. Your collateral has been refunded.".to_string()
                    ))
                }
            }
        }
        Err(transfer_from_error) => {
            // Explicitly mark as failed when an error occurs
            guard_principal.fail();

            if let TransferFromError::BadFee { expected_fee } = transfer_from_error.clone() {
                mutate_state(|s| {
                    if let Ok(fee) = u64::try_from(expected_fee.0) {
                        if let Some(config) = s.get_collateral_config_mut(&collateral_type) {
                            config.ledger_fee = fee;
                        }
                    }
                });
            };
            Err(ProtocolError::TransferFromError(
                transfer_from_error,
                icp_margin_amount.to_u64(),
            ))
        }
    }
}

async fn prepare_or_resume_vault_operation(
    owner: Principal,
    operation_id: u64,
    request: VaultCollateralPullRequest,
    requested_ledger: Principal,
) -> Result<VaultCollateralPullJournal, ProtocolError> {
    let existing = read_state(|s| s.vault_collateral_pull_journals.get(&owner).cloned());
    let ledger = if let Some(journal) = &existing {
        if journal.operation_id != operation_id || journal.request != request {
            return Err(ProtocolError::TemporarilyUnavailable(
                "another operation is active or this ID is bound to a different request; replay or ACK it first".into(),
            ));
        }
        if !matches!(journal.phase, VaultCollateralPullPhase::Prepared | VaultCollateralPullPhase::SafeNoEffect { .. }) {
            return Ok(journal.clone());
        }
        requested_ledger
    } else {
        let status = read_state(|s| s.vault_operation_status(owner));
        if operation_id <= status.acknowledged_through {
            return Err(ProtocolError::GenericError("stale vault operation ID".into()));
        }
        if operation_id != status.acknowledged_through.saturating_add(1) {
            return Err(ProtocolError::GenericError(format!(
                "expected vault operation ID {}", status.acknowledged_through.saturating_add(1)
            )));
        }
        requested_ledger
    };
    let amount_e8s = match &request {
        VaultCollateralPullRequest::OpenVault { amount_e8s, .. }
        | VaultCollateralPullRequest::OpenVaultAndBorrow { amount_e8s, .. }
        | VaultCollateralPullRequest::AddMargin { amount_e8s, .. } => *amount_e8s,
    };
    let fee_e8s = management::preflight_vault_collateral_pull(owner, ledger, ic_cdk::id(), amount_e8s)
        .await
        .map_err(ProtocolError::TemporarilyUnavailable)?;
    mutate_state(|s| s.prepare_vault_collateral_pull(
        owner, operation_id, request, ledger, ic_cdk::id(), fee_e8s, ic_cdk::api::time(),
    )).map_err(ProtocolError::TemporarilyUnavailable)
}

async fn dispatch_vault_collateral_operation(
    owner: Principal,
    journal: VaultCollateralPullJournal,
) -> Result<VaultCollateralPullJournal, ProtocolError> {
    if matches!(journal.phase, VaultCollateralPullPhase::PullConfirmed { .. }
        | VaultCollateralPullPhase::VaultCredited { .. }
        | VaultCollateralPullPhase::Completed { .. }) {
        return Ok(journal);
    }
    if let Some(block_index) = &journal.confirmed_wide_block_index {
        return Err(ProtocolError::TemporarilyUnavailable(format!(
            "collateral pull was confirmed at ledger block {block_index}, which exceeds the current vault receipt range; operation {} is held for reconciliation and must not be retried",
            journal.operation_id,
        )));
    }
    let dispatch = mutate_state(|s| s.mark_vault_collateral_pull_dispatched(&owner, &journal))
        .map_err(ProtocolError::TemporarilyUnavailable)?;
    match management::transfer_collateral_from_journal(&dispatch).await {
        Ok(block_index) => mutate_state(|s| s.record_vault_pull_confirmed(&owner, &dispatch, block_index))
            .map_err(ProtocolError::TemporarilyUnavailable),
        Err(error) => {
            if let management::VaultCollateralPullDispatchError::ConfirmedBlockOutOfRange { block_index } = &error {
                mutate_state(|s| s.hold_vault_pull_confirmed_wide(&owner, &dispatch, block_index.clone()))
                    .map_err(ProtocolError::TemporarilyUnavailable)?;
                return Err(ProtocolError::TemporarilyUnavailable(format!(
                    "collateral pull was confirmed at ledger block {block_index}, which exceeds the current vault receipt range; operation {} is held for reconciliation and must not be retried",
                    dispatch.operation_id,
                )));
            }
            if error.is_typed_no_effect() && dispatch.dispatch_attempts == 1 {
                let message = match &error {
                    management::VaultCollateralPullDispatchError::Ledger(error) => error.to_string(),
                    _ => "typed ledger no-effect".into(),
                };
                mutate_state(|s| s.record_vault_collateral_pull_no_effect(&owner, &dispatch, message));
                if let management::VaultCollateralPullDispatchError::Ledger(error) = error {
                    return Err(ProtocolError::TransferFromError(error, dispatch.amount_e8s));
                }
            }
            let detail = match error {
                management::VaultCollateralPullDispatchError::Ledger(TransferFromError::TooOld) =>
                    "ledger returned TooOld without positive proof of the original transfer",
                management::VaultCollateralPullDispatchError::Ledger(TransferFromError::GenericError { .. }) =>
                    "ledger returned GenericError; transfer outcome is unknown",
                management::VaultCollateralPullDispatchError::Ledger(_) =>
                    "a prior ambiguous dispatch remains unresolved",
                management::VaultCollateralPullDispatchError::Rejected { .. } =>
                    "inter-canister call rejection leaves transfer outcome unknown",
                management::VaultCollateralPullDispatchError::ConfirmedBlockOutOfRange { .. } =>
                    unreachable!("confirmed wide receipts are held above"),
            };
            Err(ProtocolError::TemporarilyUnavailable(format!(
                "{detail}; retry operation ID {} with identical arguments",
                dispatch.operation_id
            )))
        }
    }
}

/// Recover a collateral pull whose transfer_from callback was lost or whose
/// exact retry aged out. The candidate index is only a hint: the authenticated
/// caller's current journal is re-read after the ledger await and must remain
/// byte-for-byte identical before accepting the direct exact receipt.
pub async fn reconcile_vault_collateral_pull_from_block(
    operation_id: u64,
    candidate_block_index: u64,
) -> Result<(), ProtocolError> {
    let owner = ic_cdk::api::caller();
    let journal = read_state(|s| s.vault_collateral_pull_journals.get(&owner).cloned())
        .ok_or_else(|| ProtocolError::GenericError("no active vault operation to reconcile".into()))?;
    if journal.operation_id != operation_id
        || journal.dispatch_attempts == 0
        || journal.phase != VaultCollateralPullPhase::Submitted
    {
        return Err(ProtocolError::GenericError(
            "operation is not awaiting collateral pull receipt recovery".into(),
        ));
    }
    let guard_name = match journal.request {
        VaultCollateralPullRequest::OpenVault { .. } => "open_vault_v2".to_string(),
        VaultCollateralPullRequest::OpenVaultAndBorrow { .. } => "open_vault_and_borrow_v2".to_string(),
        VaultCollateralPullRequest::AddMargin { vault_id, .. } => format!("add_margin_vault_v2_{vault_id}"),
    };
    let guard = GuardPrincipal::new(owner, &guard_name)?;
    let generation = mutate_state(|s| s.reserve_vault_pull_receipt_recovery(
        owner,
        operation_id,
        ic_cdk::api::time(),
    )).map_err(ProtocolError::TemporarilyUnavailable)?;
    let receipt_result = if crate::native_icp_proof::is_native_icp_ledger(journal.ledger) {
        if journal.from.subaccount.is_some() || journal.to.subaccount.is_some() {
            Err("native ICP receipt verifier only accepts the pinned default-account tuple".into())
        } else {
        crate::native_icp_proof::query_direct_block(journal.ledger, candidate_block_index)
            .await
            .and_then(|block| crate::native_icp_proof::verify_transfer_from_block(
                &block,
                journal.owner,
                ic_cdk::id(),
                journal.to.owner,
                journal.amount_e8s,
                journal.fee_e8s,
                &journal.memo,
                journal.created_at_time_ns,
            ))
        }
    } else {
        crate::icrc3_proof::verify_vault_collateral_pull_block(
            &journal,
            candidate_block_index,
            ic_cdk::id(),
        ).await
    };
    if let Err(error) = receipt_result {
        let _ = mutate_state(|s| s.finish_vault_pull_receipt_recovery(
            &owner,
            &journal,
            generation,
            ic_cdk::api::time(),
            None,
            true,
        ));
        guard.fail();
        return Err(ProtocolError::TemporarilyUnavailable(format!(
            "candidate block does not prove the exact collateral pull; operation remains held: {error}"
        )));
    }
    if let Err(error) = mutate_state(|s| s.finish_vault_pull_receipt_recovery(
        &owner,
        &journal,
        generation,
        ic_cdk::api::time(),
        Some(candidate_block_index),
        false,
    )) {
        guard.fail();
        return Err(ProtocolError::TemporarilyUnavailable(format!(
            "collateral pull journal changed during receipt verification; operation remains held: {error}"
        )));
    }
    guard.complete();
    Ok(())
}

pub async fn open_vault_v2(args: OpenVaultV2Args) -> Result<OpenVaultSuccess, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard = GuardPrincipal::new(caller, "open_vault_v2")?;
    let active = read_state(|s| s.vault_collateral_pull_journals.get(&caller).cloned());
    let replay_type = active.as_ref().and_then(|journal| {
        if journal.operation_id != args.operation_id { return None; }
        match journal.request {
            VaultCollateralPullRequest::OpenVault { collateral_type, amount_e8s }
                if amount_e8s == args.collateral_amount
                    && args.collateral_type.is_none_or(|requested| requested == collateral_type) => Some(collateral_type),
            _ => None,
        }
    });
    let collateral_type = args.collateral_type.or(replay_type).unwrap_or_else(|| read_state(|s| s.icp_collateral_type()));
    let request = VaultCollateralPullRequest::OpenVault {
        collateral_type,
        amount_e8s: args.collateral_amount,
    };
    let resuming = active.as_ref().is_some_and(|journal| journal.operation_id == args.operation_id && journal.request == request);
    if let Some(journal) = active.as_ref().filter(|journal| resuming) {
        if let VaultCollateralPullPhase::Completed { result: VaultOperationResult::OpenVault { vault_id, block_index } } = &journal.phase {
            guard.complete();
            return Ok(OpenVaultSuccess { vault_id: *vault_id, block_index: *block_index });
        }
    }
    let (ledger, status, min_deposit, native_xrp) = read_state(|s| {
        s.get_collateral_config(&collateral_type).map(|config| (
            config.ledger_canister_id, config.status, config.min_collateral_deposit, config.is_native_xrp(),
        ))
    }).ok_or_else(|| ProtocolError::GenericError("Collateral type not supported.".into()))?;
    if !resuming && (native_xrp || !status.allows_open()) {
        guard.fail();
        return Err(ProtocolError::GenericError("Collateral type is not accepting ICRC-2 vault opens.".into()));
    }
    if !resuming && min_deposit > 0 && args.collateral_amount < min_deposit {
        guard.fail();
        return Err(ProtocolError::AmountTooLow { minimum_amount: min_deposit });
    }
    let journal = match prepare_or_resume_vault_operation(caller, args.operation_id, request, ledger).await {
        Ok(journal) => journal,
        Err(error) => { guard.fail(); return Err(error); }
    };
    if let VaultCollateralPullPhase::Completed { result: VaultOperationResult::OpenVault { vault_id, block_index } } = journal.phase {
        guard.complete();
        return Ok(OpenVaultSuccess { vault_id, block_index });
    }
    let journal = match dispatch_vault_collateral_operation(caller, journal).await {
        Ok(journal) => journal,
        Err(error) => { guard.fail(); return Err(error); }
    };
    let block_index = match journal.phase {
        VaultCollateralPullPhase::PullConfirmed { block_index } => block_index,
        _ => { guard.fail(); return Err(ProtocolError::TemporarilyUnavailable("vault pull is not confirmed".into())); }
    };
    let vault_id = journal.vault_id;
    mutate_state(|s| {
        record_open_vault(s, Vault {
            owner: caller,
            borrowed_icusd_amount: 0.into(),
            collateral_amount: args.collateral_amount,
            vault_id,
            collateral_type,
            last_accrual_time: ic_cdk::api::time(),
            accrued_interest: ICUSD::new(0),
            bot_processing: false,
        }, block_index);
        s.complete_vault_operation(&caller, args.operation_id,
            VaultOperationResult::OpenVault { vault_id, block_index })
            .expect("operation journal is retained through vault credit");
    });
    guard.complete();
    Ok(OpenVaultSuccess { vault_id, block_index })
}

pub async fn add_margin_to_vault_v2(args: AddMarginV2Args) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard = GuardPrincipal::new(caller, &format!("add_margin_vault_v2_{}", args.vault_id))?;
    let request = VaultCollateralPullRequest::AddMargin { vault_id: args.vault_id, amount_e8s: args.amount };
    if args.amount == 0 { guard.fail(); return Err(ProtocolError::GenericError("collateral amount must be positive".into())); }
    let saved = read_state(|s| s.vault_collateral_pull_journals.get(&caller).cloned());
    if let Some(journal) = &saved {
        if journal.operation_id != args.operation_id || journal.request != request {
            guard.fail();
            return Err(ProtocolError::TemporarilyUnavailable("another operation is active or this ID is bound to a different request".into()));
        }
        if let Some(recovery) = journal.recovery {
            guard.complete();
            return Err(add_margin_recovery_error(recovery));
        }
        if let VaultCollateralPullPhase::Completed { result } = &journal.phase {
            let response = add_margin_operation_response(result);
            guard.complete();
            return response;
        }
    }
    let resuming = saved.as_ref().is_some_and(|journal| !matches!(journal.phase,
        VaultCollateralPullPhase::Prepared | VaultCollateralPullPhase::SafeNoEffect { .. }));
    // Serialize a surviving ordinary vault against liquidation and withdrawal,
    // including exact retries. A vanished or protocol-controlled target can
    // only produce a separate recovery liability and needs no vault mutation.
    let recovery_only = resuming && read_state(|s| {
        s.vault_id_to_vaults.get(&args.vault_id).is_none_or(|vault| vault.bot_processing)
            || s.bot_claims.contains_key(&args.vault_id) || s.has_pending_nicp_claim(args.vault_id)
    });
    let _vault_guard = if recovery_only { None } else {
        match VaultLiquidationGuard::new(args.vault_id) {
            Ok(g) => Some(g), Err(e) => { guard.fail(); return Err(e); }
        }
    };
    let ledger = if resuming { saved.as_ref().expect("resuming journal").ledger } else {
        let vault = read_state(|s| s.vault_id_to_vaults.get(&args.vault_id).cloned())
            .ok_or_else(|| ProtocolError::GenericError("Vault not found".into()))?;
        if vault.owner != caller { guard.fail(); return Err(ProtocolError::CallerNotOwner); }
        require_vault_not_processing(&vault)?;
        reject_active_xrp_sp_absorb_preflight(args.vault_id, ic_cdk::api::time())?;
        read_state(|s| s.get_collateral_config(&vault.collateral_type).map(|c| c.ledger_canister_id))
            .ok_or_else(|| ProtocolError::GenericError("Collateral type not configured".into()))?
    };
    let journal = match prepare_or_resume_vault_operation(caller, args.operation_id, request, ledger).await {
        Ok(journal) => journal, Err(e) => { guard.fail(); return Err(e); }
    };
    let journal = match dispatch_vault_collateral_operation(caller, journal).await {
        Ok(journal) => journal, Err(e) => { guard.fail(); return Err(e); }
    };
    let block_index = match &journal.phase {
        VaultCollateralPullPhase::PullConfirmed { block_index } => *block_index,
        _ => { guard.fail(); return Err(ProtocolError::TemporarilyUnavailable("collateral pull is not confirmed".into())); }
    };
    let result = mutate_state(|s| {
        let collateral_type = journal.collateral_type.ok_or("confirmed pull lacks pinned collateral identity")?;
        let eligible = !recovery_only && !s.bot_claims.contains_key(&args.vault_id)
            && s.vault_id_to_vaults.get(&args.vault_id).is_some_and(|vault|
            vault.owner == caller && vault.collateral_type == collateral_type && !vault.bot_processing
                && !s.has_pending_nicp_claim(args.vault_id)
                && s.get_collateral_config(&collateral_type).is_some_and(|c| c.ledger_canister_id == journal.ledger)
                && State::checked_margin_total(vault.collateral_amount, ICP::new(args.amount)).is_ok());
        let recovery = if eligible { None } else {
            let mut nonce = s.next_op_nonce();
            while s.pending_payout_index.contains_key(&nonce)
                || s.three_usd_reserve_payout_operation_keys.contains_key(&nonce) { nonce = s.next_op_nonce(); }
            Some(PendingMarginTransfer {
                vault_id: args.vault_id, operation_id: nonce, payout_kind: crate::state::PendingPayoutKind::Margin,
                owner: caller, margin: ICP::new(args.amount), collateral_type, retry_count: 0, op_nonce: nonce,
                ledger: Some(journal.ledger), transfer_amount_raw: None, held_for_manual_retry: true,
                reconciliation_required: true, in_flight: false, too_old_confirmed: false,
                history_start_index: None, bind_gross_fee: false, rearm_schema_version: 0, history_scan: None,
                history_candidate_seen: false, no_effect_proof: None, history_log_length: None,
                history_cursor: 0, min_net_collateral_raw: None,
            })
        };
        crate::event::record_vault_add_margin_settlement(s, journal, recovery)
    }).map_err(ProtocolError::TemporarilyUnavailable);
    match result {
        Ok(Some(recovery)) => { guard.complete(); Err(add_margin_recovery_error(recovery)) }
        Ok(None) => { guard.complete(); Ok(block_index) }
        Err(e) => { guard.fail(); Err(e) }
    }
}

fn add_margin_recovery_error(recovery: crate::state::AddMarginRecovery) -> ProtocolError {
    ProtocolError::TemporarilyUnavailable(format!(
        "collateral pull confirmed but not added to the vault; recovery liability {} is held for reconciliation", recovery.payout_operation_id))
}

fn add_margin_operation_response(result: &VaultOperationResult) -> Result<u64, ProtocolError> {
    match result {
        VaultOperationResult::AddMargin { block_index, .. } => Ok(*block_index),
        _ => Err(ProtocolError::GenericError("operation receipt does not match add-margin".into())),
    }
}

/// Compound open-vault-and-borrow in a single canister call.
///
/// Uses ICRC-2 `transfer_from` (like `open_vault`) to pull collateral, creates
/// the vault, then immediately borrows `borrow_amount_raw` icUSD — all under a
/// single guard.  This allows Oisy / ICRC-112 signer wallets to batch
/// `icrc2_approve` + `open_vault_and_borrow` into **one** popup instead of the
/// three sequential popups that separate `open_vault` + `borrow_from_vault`
/// would require.
/// P3 return value for `open_xrp_vault`: the reserved vault id and the XRPL custody
/// address the user funds.
#[derive(candid::CandidType, Clone, Debug, serde::Deserialize, serde::Serialize)]
pub struct XrpVaultOpenInfo {
    pub vault_id: u64,
    pub custody_address: String,
    pub reserve_base_drops: u64,
}

const MAX_XRP_PENDING_GLOBAL: usize = 256;
const XRP_OPEN_RESERVATION_TTL_NS: u64 = 5 * 60 * 1_000_000_000;

fn prune_stale_xrp_open_reservations(s: &mut crate::state::State, now_ns: u64) {
    let expired: Vec<u64> = s
        .xrp_pending_open_reservations
        .iter()
        .filter_map(|(id, reservation)| {
            (now_ns.saturating_sub(reservation.reserved_at_ns) > XRP_OPEN_RESERVATION_TTL_NS)
                .then_some(*id)
        })
        .collect();
    for id in expired {
        if let Some(reservation) = s.xrp_pending_open_reservations.remove(&id) {
            if reservation.permit_consumed {
                s.xrp_open_permits.insert(reservation.owner);
            }
        }
    }
}

fn reserve_xrp_open_slot(
    s: &mut crate::state::State,
    caller: Principal,
    now_ns: u64,
) -> Result<u64, ProtocolError> {
    prune_stale_xrp_open_reservations(s, now_ns);
    let caller_has_open = s
        .xrp_pending_deposits
        .values()
        .any(|pending| pending.owner == caller && pending.cancelled_at_ns.is_none())
        || s.xrp_pending_open_reservations
            .values()
            .any(|reservation| reservation.owner == caller);
    if caller_has_open {
        return Err(ProtocolError::GenericError(
            "An XRP deposit is already pending; confirm or recover that address before opening another."
                .to_string(),
        ));
    }
    let active_pending = s
        .xrp_pending_deposits
        .values()
        .filter(|pending| pending.cancelled_at_ns.is_none())
        .count();
    if active_pending + s.xrp_pending_open_reservations.len() >= MAX_XRP_PENDING_GLOBAL
    {
        return Err(ProtocolError::GenericError(
            "XRP deposit staging is full; please retry after pending deposits clear.".to_string(),
        ));
    }
    if !s.xrp_open_permits.remove(&caller) {
        return Err(ProtocolError::GenericError(
            "Native-XRP opens are operator-admitted only; request a one-time permit."
                .to_string(),
        ));
    }
    let vault_id = s.increment_vault_id();
    s.xrp_pending_open_reservations.insert(
        vault_id,
        crate::state::XrpPendingOpenReservation {
            owner: caller,
            reserved_at_ns: now_ns,
            permit_consumed: true,
        },
    );
    Ok(vault_id)
}

fn release_xrp_open_slot(
    s: &mut crate::state::State,
    vault_id: u64,
    owner: Principal,
    restore_permit: bool,
) -> bool {
    match s.xrp_pending_open_reservations.get(&vault_id) {
        Some(reservation) if reservation.owner == owner => {
            let permit_consumed = reservation.permit_consumed;
            s.xrp_pending_open_reservations.remove(&vault_id);
            if restore_permit && permit_consumed {
                s.xrp_open_permits.insert(owner);
            }
            true
        }
        _ => false,
    }
}

fn reopen_xrp_pending_open(
    s: &mut crate::state::State,
    caller: Principal,
    now_ns: u64,
) -> Result<Option<XrpVaultOpenInfo>, ProtocolError> {
    prune_stale_xrp_open_reservations(s, now_ns);

    let active_id = s
        .xrp_pending_deposits
        .iter()
        .find_map(|(id, pending)| {
            (pending.owner == caller && pending.cancelled_at_ns.is_none()).then_some(*id)
        });
    if let Some(id) = active_id {
        let pending = s.xrp_pending_deposits.get(&id).expect("selected pending row");
        return Ok(Some(XrpVaultOpenInfo {
            vault_id: id,
            custody_address: pending.custody_address.clone(),
            reserve_base_drops: pending.reserve_base_drops,
        }));
    }

    // BTreeMap order makes reopening deterministic: choose the oldest retained
    // tombstone for this owner, and only reactivate it if capacity is available.
    let tombstone_id = s.xrp_pending_deposits.iter().find_map(|(id, pending)| {
        (pending.owner == caller && pending.cancelled_at_ns.is_some()).then_some(*id)
    });
    let Some(id) = tombstone_id else {
        return Ok(None);
    };
    let active_pending = s
        .xrp_pending_deposits
        .values()
        .filter(|pending| pending.cancelled_at_ns.is_none())
        .count();
    if active_pending + s.xrp_pending_open_reservations.len() >= MAX_XRP_PENDING_GLOBAL {
        return Err(ProtocolError::GenericError(
            "XRP deposit staging is full; the existing custody address remains recoverable."
                .to_string(),
        ));
    }
    let pending = s.xrp_pending_deposits.get_mut(&id).expect("selected tombstone");
    pending.cancelled_at_ns = None;
    Ok(Some(XrpVaultOpenInfo {
        vault_id: id,
        custody_address: pending.custody_address.clone(),
        reserve_base_drops: pending.reserve_base_drops,
    }))
}

fn xrp_open_permit_authorized(s: &crate::state::State, caller: Principal) -> bool {
    s.developer_principal == caller && caller != Principal::anonymous()
}

pub fn grant_xrp_open_permit(principal: Principal) -> Result<bool, ProtocolError> {
    let caller = ic_cdk::api::caller();
    mutate_state(|s| {
        if !xrp_open_permit_authorized(s, caller) {
            return Err(ProtocolError::GenericError(
                "Only the developer can grant XRP open permits.".to_string(),
            ));
        }
        grant_xrp_open_permit_in_state(s, principal)
    })
}

fn grant_xrp_open_permit_in_state(
    s: &mut crate::state::State,
    principal: Principal,
) -> Result<bool, ProtocolError> {
    if principal == Principal::anonymous() {
        return Err(ProtocolError::GenericError(
            "Anonymous principals cannot receive XRP open permits.".to_string(),
        ));
    }
    Ok(s.xrp_open_permits.insert(principal))
}

pub fn revoke_xrp_open_permit(principal: Principal) -> Result<bool, ProtocolError> {
    let caller = ic_cdk::api::caller();
    mutate_state(|s| {
        if !xrp_open_permit_authorized(s, caller) {
            return Err(ProtocolError::GenericError(
                "Only the developer can revoke XRP open permits.".to_string(),
            ));
        }
        Ok(revoke_xrp_open_permit_in_state(s, principal))
    })
}

fn revoke_xrp_open_permit_in_state(s: &mut crate::state::State, principal: Principal) -> bool {
    let mut changed = s.xrp_open_permits.remove(&principal);
    let reservations: Vec<u64> = s
        .xrp_pending_open_reservations
        .iter()
        .filter_map(|(id, reservation)| (reservation.owner == principal).then_some(*id))
        .collect();
    for id in reservations {
        s.xrp_pending_open_reservations.remove(&id);
        changed = true;
    }
    changed
}

pub fn get_xrp_open_permits() -> Result<Vec<Principal>, ProtocolError> {
    let caller = ic_cdk::api::caller();
    read_state(|s| {
        if !xrp_open_permit_authorized(s, caller) {
            return Err(ProtocolError::GenericError(
                "Only the developer can read XRP open permits.".to_string(),
            ));
        }
        Ok(s.xrp_open_permits.iter().copied().collect())
    })
}

pub fn get_my_xrp_open_permit() -> bool {
    let caller = ic_cdk::api::caller();
    read_state(|s| s.xrp_open_permits.contains(&caller))
}

fn require_xrp_production_key() -> Result<(), ProtocolError> {
    let configured_key = crate::chains::xrp::config::xrp_schnorr_key_name();
    // Fixture-only branch: the default-off `xrpl-testnet-fixture` artifact accepts
    // `test_key_1` (and only that) so public-testnet collateral can be exercised.
    // In every normal build this is the original production-key check, unchanged.
    #[cfg(feature = "xrpl-testnet-fixture")]
    {
        return crate::chains::xrp::network::require_collateral_key(&configured_key)
            .map_err(ProtocolError::GenericError);
    }
    #[cfg(not(feature = "xrpl-testnet-fixture"))]
    {
        if crate::chains::xrp::config::is_xrp_production_key_name(&configured_key) {
            return Ok(());
        }
        Err(ProtocolError::GenericError(format!(
            "native-XRP operations require production Schnorr key key_1 (configured: {configured_key})"
        )))
    }
}

/// P3 (native-XRP collateral): open a vault in the open-then-verify staging area.
/// Derives the per-vault XRPL custody address (threshold Ed25519), records an
/// `XrpPendingDeposit` under a freshly reserved vault_id, and returns the address
/// for the user to fund. NO collateral is credited and NO icUSD is minted until
/// `confirm_xrp_deposit` verifies the deposit. Fresh addresses require a
/// developer-issued one-time permit; permissionless public opens are disabled.
/// Existing pending addresses are returned idempotently for recovery.
pub async fn open_xrp_vault() -> Result<XrpVaultOpenInfo, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal = GuardPrincipal::new(caller, "open_xrp_vault")?;
    if let Err(e) = require_xrp_production_key() {
        guard_principal.fail();
        return Err(e);
    }

    // Repeated opens, including recovery after cancellation, return the original
    // owner/address/derivation binding without consuming a new permit or deriving
    // a second custody address.
    match mutate_state(|s| reopen_xrp_pending_open(s, caller, ic_cdk::api::time())) {
        Ok(Some(info)) => {
            guard_principal.complete();
            return Ok(info);
        }
        Ok(None) => {}
        Err(error) => {
            guard_principal.fail();
            return Err(error);
        }
    }

    let xrp_ct = crate::state::xrp_collateral_principal();
    let cfg = read_state(|s| {
        s.get_collateral_config(&xrp_ct)
            .map(|c| (c.status, c.is_native_xrp()))
    });
    match cfg {
        Some((status, true)) => {
            if !status.allows_open() {
                guard_principal.fail();
                return Err(ProtocolError::GenericError(
                    "XRP collateral is not accepting new vaults.".to_string(),
                ));
            }
        }
        Some((_, false)) => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(
                "XRP collateral is misconfigured (custody is not native-XRP).".to_string(),
            ));
        }
        None => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(
                "XRP collateral is not registered.".to_string(),
            ));
        }
    }

    // Reserve capacity atomically before the first await. The global cap and
    // one-open-per-owner rule apply to both durable deposits and in-flight opens,
    // so concurrent Sybil callers cannot race past the state bound.
    let vault_id = match mutate_state(|s| reserve_xrp_open_slot(s, caller, ic_cdk::api::time())) {
        Ok(id) => id,
        Err(error) => {
            guard_principal.fail();
            return Err(error);
        }
    };

    // This quorum-validated cache only informs the open UI. Confirmation reads
    // the current reserve again before crediting, so cache staleness cannot overcredit.
    let reserve_base_drops = match crate::chains::xrp::xrp_rpc::fetch_reserve_base_cached().await {
        Ok(r) => match u64::try_from(r) {
            Ok(drops) => drops,
            Err(_) => {
                mutate_state(|s| release_xrp_open_slot(s, vault_id, caller, true));
                guard_principal.fail();
                return Err(ProtocolError::GenericError(
                    "xrp reserve base exceeds u64 drops".to_string(),
                ));
            }
        },
        Err(e) => {
            mutate_state(|s| release_xrp_open_slot(s, vault_id, caller, true));
            guard_principal.fail();
            return Err(ProtocolError::GenericError(format!(
                "xrp server_state failed: {e}"
            )));
        }
    };

    let path = crate::chains::xrp::ted25519::custody_derivation_path(
        crate::chains::xrp::XRP_CHAIN_ID,
        caller,
        vault_id,
    );
    let custody_address = match crate::chains::xrp::ted25519::derive_xrp_address(path).await {
        Ok((_pubkey, addr)) => addr,
        Err(e) => {
            mutate_state(|s| release_xrp_open_slot(s, vault_id, caller, true));
            guard_principal.fail();
            return Err(ProtocolError::GenericError(format!(
                "xrp custody derive failed: {e}"
            )));
        }
    };

    let opened_at_ns = ic_cdk::api::time();
    let reservation_consumed = mutate_state(|s| {
        if !release_xrp_open_slot(s, vault_id, caller, false) {
            return false;
        }
        s.xrp_pending_deposits.insert(
            vault_id,
            crate::state::XrpPendingDeposit {
                owner: caller,
                custody_address: custody_address.clone(),
                derivation_nonce: vault_id,
                opened_at_ns,
                reserve_base_drops,
                cancelled_at_ns: None,
            },
        );
        true
    });
    if !reservation_consumed {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "XRP open admission reservation expired; retry the open.".to_string(),
        ));
    }

    guard_principal.complete();
    Ok(XrpVaultOpenInfo {
        vault_id,
        custody_address,
        reserve_base_drops,
    })
}

/// Pure: collateral drops to credit from a verified XRP custody balance, net of the
/// base reserve the user funds. Errors if nothing is creditable (balance ≤ reserve),
/// the net exceeds u64 drops, or the net is below the per-collateral minimum.
pub(crate) fn xrp_credit_amount(
    balance_drops: u128,
    reserve_base: u128,
    min_deposit: u64,
) -> Result<u64, ProtocolError> {
    let net = balance_drops.saturating_sub(reserve_base);
    let credited = u64::try_from(net)
        .map_err(|_| ProtocolError::GenericError("XRP balance exceeds u64 drops".to_string()))?;
    if credited == 0 || credited < min_deposit {
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: min_deposit.max(1),
        });
    }
    Ok(credited)
}

fn commit_confirmed_xrp_pending_deposit(
    s: &mut crate::state::State,
    vault_id: u64,
    caller: Principal,
    expected: &crate::state::XrpPendingDeposit,
    collateral_type: Principal,
    credited: u64,
    ledger_index: u64,
    now_ns: u64,
    record_open: impl FnOnce(&mut crate::state::State, Vault, u64),
) -> bool {
    let Some(current) = s.xrp_pending_deposits.get(&vault_id) else {
        return false;
    };
    // Cancellation is deliberately not part of this binding comparison: an
    // XRPL payment can arrive after the unfunded snapshot and tombstone.
    if expected.owner != caller
        || current.owner != expected.owner
        || current.custody_address != expected.custody_address
        || current.derivation_nonce != expected.derivation_nonce
        || current.opened_at_ns != expected.opened_at_ns
    {
        return false;
    }
    record_open(
        s,
        Vault {
            owner: caller,
            borrowed_icusd_amount: 0.into(),
            collateral_amount: credited,
            vault_id,
            collateral_type,
            last_accrual_time: now_ns,
            accrued_interest: ICUSD::new(0),
            bot_processing: false,
        },
        ledger_index,
    );
    s.xrp_pending_deposits.remove(&vault_id);
    true
}

/// P3 (native-XRP collateral): verify the user's XRP deposit to the vault's custody
/// address and credit it as collateral, creating a real `Vault` with zero debt. The
/// user then borrows icUSD via the normal `borrow_from_vault` (the borrow→mint path
/// is collateral-generic and mints on the IC). Owner-only and idempotent: the
/// pending entry is removed on success, so a second call errors. Credits
/// `balance - reserve_base` drops — the user funds the XRPL base reserve returned
/// by server_state, which stays locked at the custody account. Returns the credited
/// drops.
pub async fn confirm_xrp_deposit(vault_id: u64) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal =
        GuardPrincipal::new(caller, &format!("confirm_xrp_deposit_{}", vault_id))?;
    if let Err(e) = require_xrp_production_key() {
        guard_principal.fail();
        return Err(e);
    }

    let pending = match read_state(|s| s.xrp_pending_deposits.get(&vault_id).cloned()) {
        Some(p) => p,
        None => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(
                "No pending XRP deposit for this vault (already confirmed or unknown).".to_string(),
            ));
        }
    };
    if pending.owner != caller {
        guard_principal.fail();
        return Err(ProtocolError::CallerNotOwner);
    }

    let xrp_ct = crate::state::xrp_collateral_principal();
    let min_deposit = read_state(|s| {
        s.get_collateral_config(&xrp_ct)
            .map(|c| c.min_collateral_deposit)
            .unwrap_or(0)
    });

    // Verify on the XRP Ledger (consensus-retry-wrapped reads).
    let acct = match crate::chains::xrp::xrp_rpc::fetch_account_info(&pending.custody_address).await
    {
        Ok(a) => a,
        Err(e) => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(format!(
                "xrp account_info failed: {e}"
            )));
        }
    };
    if !acct.exists {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "XRP custody account is unfunded; deposit not yet received.".to_string(),
        ));
    }
    let reserve = match crate::chains::xrp::xrp_rpc::fetch_reserve_base().await {
        Ok(r) => r,
        Err(e) => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(format!(
                "xrp server_state failed: {e}"
            )));
        }
    };

    // Always net against the live quorum-validated reserve. The value stored at
    // open is informational only and may be stale by the time funds arrive.
    let credited = match xrp_credit_amount(acct.balance_drops, reserve, min_deposit) {
        Ok(c) => c,
        Err(e) => {
            guard_principal.fail();
            return Err(e);
        }
    };

    // Atomically: re-check the pending entry still exists (no concurrent confirm
    // slipped in during the awaits), create the vault, and clear the pending entry.
    let created = mutate_state(|s| {
        commit_confirmed_xrp_pending_deposit(
            s,
            vault_id,
            caller,
            &pending,
            xrp_ct,
            credited,
            acct.ledger_index as u64,
            ic_cdk::api::time(),
            crate::event::record_open_vault,
        )
    });

    if !created {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "XRP deposit was already confirmed concurrently.".to_string(),
        ));
    }

    guard_principal.complete();
    Ok(credited)
}

/// P4: record an unsettled XRP collateral claim and return its id. The OUT-paths
/// (withdraw / liquidation / redemption) call this instead of an ICRC transfer when
/// the collateral is native-XRP. `custody_owner`+`custody_nonce` (the source vault's
/// owner + id) locate the XRPL custody address the protocol later pays the claimant
/// from via `settle_xrp_claim`.
pub(crate) fn record_xrp_claim(
    s: &mut crate::state::State,
    claimant: Principal,
    custody_owner: Principal,
    custody_nonce: u64,
    drops: u64,
    now_ns: u64,
) -> u64 {
    let claim_id = s.next_xrp_claim_id;
    s.next_xrp_claim_id = s.next_xrp_claim_id.wrapping_add(1);
    s.xrp_claims.insert(
        claim_id,
        crate::state::XrpClaim {
            claimant,
            drops,
            custody_owner,
            custody_nonce,
            created_at_ns: now_ns,
            settlement: None,
            quarantine_reason: None,
        },
    );
    claim_id
}

/// P4: queue a collateral payout to `recipient`. ICRC collateral -> a
/// PendingMarginTransfer (the ICRC transfer machinery pays it). Native-XRP -> an
/// XrpClaim instead (settled later via settle_xrp_claim from the vault's custody
/// address); native-XRP therefore never enters the ICRC pending-transfer flow.
/// `custody_owner` is the SOURCE vault's owner (its threshold key controls the
/// custody address), captured while the vault is in hand — safe even when
/// cleanup_if_drained removes the vault immediately after.
fn queue_collateral_payout(
    s: &mut crate::state::State,
    vault_id: u64,
    custody_owner: Principal,
    recipient: Principal,
    margin: ICP,
    collateral_type: Principal,
    op_nonce: u128,
    now_ns: u64,
) -> Option<u64> {
    queue_collateral_payout_linked_with_receipt(
        s, vault_id, custody_owner, recipient, margin, collateral_type, op_nonce, now_ns, None,
    ).0
}

fn queue_collateral_payout_linked(
    s: &mut crate::state::State,
    vault_id: u64,
    custody_owner: Principal,
    recipient: Principal,
    margin: ICP,
    collateral_type: Principal,
    op_nonce: u128,
    now_ns: u64,
    reserve_ingress_key: Option<crate::state::ThreeUsdReserveIngressKey>,
) -> Option<u64> {
    queue_collateral_payout_linked_with_receipt(
        s, vault_id, custody_owner, recipient, margin, collateral_type, op_nonce, now_ns,
        reserve_ingress_key,
    ).0
}

/// Queue a payout and return both a native-XRP claim ID and, for ICRC
/// collateral, the stable operation ID inserted into `pending_payout_index`.
/// The latter lets the SP journal link its debt commit to one exact payout
/// receipt without changing the legacy payout API.
pub(crate) fn queue_collateral_payout_linked_with_receipt(
    s: &mut crate::state::State,
    vault_id: u64,
    custody_owner: Principal,
    recipient: Principal,
    margin: ICP,
    collateral_type: Principal,
    op_nonce: u128,
    now_ns: u64,
    reserve_ingress_key: Option<crate::state::ThreeUsdReserveIngressKey>,
) -> (Option<u64>, Option<u128>) {
    queue_collateral_payout_linked_with_receipt_and_fee(
        s,
        vault_id,
        custody_owner,
        recipient,
        margin,
        collateral_type,
        op_nonce,
        now_ns,
        reserve_ingress_key,
        None,
    )
}

/// Queue a payout with an optional caller-pinned ledger fee. Existing routes
/// use the configured collateral fee; the durable SP rail supplies the fee it
/// fetched during prepare so a later configuration/cache change cannot alter
/// its committed payout tuple.
pub(crate) fn queue_collateral_payout_linked_with_receipt_and_fee(
    s: &mut crate::state::State,
    vault_id: u64,
    custody_owner: Principal,
    recipient: Principal,
    margin: ICP,
    collateral_type: Principal,
    op_nonce: u128,
    now_ns: u64,
    reserve_ingress_key: Option<crate::state::ThreeUsdReserveIngressKey>,
    fee_override: Option<u64>,
) -> (Option<u64>, Option<u128>) {
    let is_xrp = s
        .get_collateral_config(&collateral_type)
        .map(|c| c.is_native_xrp())
        .unwrap_or(false);
    if is_xrp {
        (Some(record_xrp_claim(
            s,
            recipient,
            custody_owner,
            vault_id,
            margin.to_u64(),
            now_ns,
        )), None)
    } else {
        let (ledger, configured_fee) = s
            .get_collateral_config(&collateral_type)
            .map(|config| (config.ledger_canister_id, config.ledger_fee))
            .unwrap_or((s.icp_ledger_principal, s.icp_ledger_fee.to_u64()));
        let fee = fee_override.unwrap_or(configured_fee);
        let transfer_amount_raw = margin.to_u64().checked_sub(fee);
        let mut operation_id = op_nonce;
        while operation_id == 0
            || s.pending_payout_index.contains_key(&operation_id)
            || s.three_usd_reserve_payout_operation_keys.contains_key(&operation_id)
        {
            operation_id = s.next_op_nonce();
        }
        let reserve_payout_journaled = match (reserve_ingress_key, transfer_amount_raw) {
            (Some(key), Some(net_e8s)) => {
                let payout = crate::state::ThreeUsdReserveCollateralPayout {
                operation_id,
                op_nonce: operation_id,
                collateral_type,
                ledger,
                source: icrc_ledger_types::icrc1::account::Account { owner: ic_cdk::id(), subaccount: None },
                destination: icrc_ledger_types::icrc1::account::Account { owner: recipient, subaccount: None },
                gross_e8s: margin.to_u64(),
                net_e8s,
                expected_fee_e8s: fee,
                memo: crate::management::nonce_to_memo(operation_id).0.as_slice()
                    .try_into().expect("nonce memo is exactly 16 bytes"),
                created_at_time_ns: crate::management::nonce_to_created_at_time(operation_id),
                fee_arg_e8s: Some(fee),
                candidate_block_index: None,
                observed_fee_e8s: None,
                rearmed_attempts: Vec::new(),
                };
                crate::event::record_three_usd_reserve_payout_prepared(s, key, payout)
            }
            (None, _) => true,
            _ => false,
        };
        crate::event::record_pending_payout(
            s,
            PendingMarginTransfer {
                vault_id,
                operation_id,
                payout_kind: crate::state::PendingPayoutKind::Margin,
                owner: recipient,
                margin,
                collateral_type,
                retry_count: 0,
                op_nonce: operation_id,
                ledger: Some(ledger),
                transfer_amount_raw,
                held_for_manual_retry: !reserve_payout_journaled
                    || transfer_amount_raw.map_or(true, |amount| amount == 0),
                reconciliation_required: !reserve_payout_journaled
                    || transfer_amount_raw.map_or(true, |amount| amount == 0),
                in_flight: false,
                too_old_confirmed: false,
                history_start_index: None,
                bind_gross_fee: false, rearm_schema_version: 0,
                history_scan: None,
                history_candidate_seen: false,
                no_effect_proof: None,
                history_log_length: None,
                history_cursor: 0,
                min_net_collateral_raw: None,
            },
        );
        (None, Some(operation_id))
    }
}

/// Build the same liquidatability/cap/dust/bonus quote used by the ordinary
/// partial liquidation paths. The caller supplies the already fetched payment
/// fee so this function remains pure and can be persisted before any pull.
pub(crate) fn quote_sp_liquidation(
    state: &crate::state::State,
    vault_id: u64,
    requested: ICUSD,
) -> Result<crate::sp_liquidation::SpLiquidationQuote, String> {
    if requested == ICUSD::new(0) {
        return Err("Cannot liquidate zero amount".into());
    }
    let vault = state
        .vault_id_to_vaults
        .get(&vault_id)
        .ok_or_else(|| format!("Vault #{vault_id} not found"))?;
    if state.has_pending_nicp_claim(vault_id) || vault.bot_processing {
        return Err(format!("Vault #{vault_id} is locked — bot liquidation in progress"));
    }
    let config = state
        .get_collateral_config(&vault.collateral_type)
        .ok_or_else(|| "Collateral configuration is missing".to_string())?;
    if config.is_native_xrp() {
        return Err("Native-XRP collateral uses the claim-based SP rail".into());
    }
    if !config.status.allows_liquidation() {
        return Err("Liquidation is not allowed for this collateral type".into());
    }
    let price = state
        .get_collateral_price_decimal(&vault.collateral_type)
        .ok_or_else(|| "No price available for collateral".to_string())?;
    let collateral_price_usd = UsdIcp::from(price);
    let ratio = compute_collateral_ratio(vault, collateral_price_usd, state);
    let min_ratio = state.get_min_liquidation_ratio_for(&vault.collateral_type);
    if ratio >= min_ratio {
        return Err(format!(
            "Vault #{vault_id} is not liquidatable. Current ratio: {}, minimum: {}",
            ratio.to_f64(),
            min_ratio.to_f64()
        ));
    }
    let debt = state.effective_liquidation_amount(vault, collateral_price_usd, Some(requested));
    if debt == ICUSD::new(0) {
        return Err("No liquidatable debt available".into());
    }
    let liq_bonus = state.get_liquidation_bonus_for(&vault.collateral_type);
    let collateral_raw = crate::numeric::icusd_to_collateral_amount(
        debt,
        price,
        config.decimals,
    );
    let collateral_gross = crate::numeric::collateral_with_bonus_capped(
        collateral_raw,
        liq_bonus,
        vault.collateral_amount,
    );
    let bonus_portion = collateral_gross.saturating_sub(collateral_raw);
    let protocol_cut = (Decimal::from(bonus_portion) * state.get_liquidation_protocol_share().0)
        .to_u64()
        .unwrap_or(0)
        .min(collateral_gross);
    let collateral_net = collateral_gross.saturating_sub(protocol_cut);
    if collateral_net <= config.ledger_fee {
        return Err("Liquidation collateral cannot cover the configured payout fee".into());
    }
    let interest_share = if vault.accrued_interest.0 > 0 && vault.borrowed_icusd_amount.0 > 0 {
        let share = crate::numeric::checked_proportional_amount(
            debt.0,
            vault.borrowed_icusd_amount.0,
            vault.accrued_interest.0,
        )
        .unwrap_or(0);
        share.min(vault.accrued_interest.0)
    } else {
        0
    };
    if debt.to_u64() < state.min_icusd_amount.to_u64()
        && debt != vault.borrowed_icusd_amount
    {
        return Err(format!(
            "Liquidation amount is below the minimum of {}",
            state.min_icusd_amount.to_u64()
        ));
    }
    Ok(crate::sp_liquidation::SpLiquidationQuote {
        vault_id,
        collateral_type: vault.collateral_type,
        collateral_ledger: config.ledger_canister_id,
        collateral_decimals: config.decimals,
        collateral_price: price,
        collateral_price_e8s: UsdIcp::from(price).to_e8s(),
        collateral_price_usd,
        collateral_ledger_fee_raw: config.ledger_fee,
        debt_e8s: debt.to_u64(),
        collateral_gross_raw: collateral_gross,
        collateral_net_raw: collateral_net,
        protocol_cut_raw: protocol_cut,
        interest_share_e8s: interest_share,
    })
}

/// Apply the economic state transition for a prepared SP payment. This is the
/// shared accounting seam used by the durable rail; all external awaits happen
/// before or after this function, while the debt result and payout operation ID
/// are committed together.
pub(crate) fn apply_sp_liquidation_in_state(
    state: &mut crate::state::State,
    quote: &crate::sp_liquidation::SpLiquidationQuote,
    caller: Principal,
    payment_block_index: u64,
) -> Result<crate::sp_liquidation::SpLiquidationApplied, String> {
    let vault_snapshot = state
        .vault_id_to_vaults
        .get(&quote.vault_id)
        .cloned()
        .ok_or_else(|| format!("Vault #{} disappeared before debt commit", quote.vault_id))?;
    if vault_snapshot.collateral_type != quote.collateral_type
        || vault_snapshot.borrowed_icusd_amount.to_u64() < quote.debt_e8s
        || vault_snapshot.collateral_amount < quote.collateral_gross_raw
    {
        return Err("Prepared liquidation quote no longer matches the reserved vault".into());
    }
    let debt = ICUSD::new(quote.debt_e8s);
    let collateral = quote.collateral_gross_raw;
    // The prepare quote's interest preview can be stale after a harvest. Use
    // the current vault snapshot at the synchronous debt commit and persist
    // this applied share with the journal; post-accounting distributes only
    // this value, so a reply loss cannot mint the frozen preview twice.
    let interest_share_e8s = interest_share_for_debt_reduction(
        quote.debt_e8s,
        vault_snapshot.borrowed_icusd_amount.0,
        vault_snapshot.accrued_interest.0,
    );
    let interest = ICUSD::new(interest_share_e8s);
    if let Some(vault) = state.vault_id_to_vaults.get_mut(&quote.vault_id) {
        vault.borrowed_icusd_amount = vault.borrowed_icusd_amount.saturating_sub(debt);
        vault.collateral_amount = vault.collateral_amount.saturating_sub(collateral);
        vault.accrued_interest = vault.accrued_interest.saturating_sub(interest);
    }
    crate::event::record_liquidation_for_breaker(state, quote.debt_e8s);
    let seized_usd = crate::numeric::collateral_usd_value(
        collateral,
        quote.collateral_price,
        quote.collateral_decimals,
    );
    if seized_usd < debt {
        let shortfall = debt - seized_usd;
        crate::event::record_deficit_accrued(
            state,
            crate::event::DeficitSource::Liquidation { vault_id: quote.vault_id },
            shortfall,
            ic_cdk::api::time(),
        );
        let _ = state.check_deficit_readonly_latch();
    }
    crate::storage::record_event(&crate::event::Event::PartialLiquidateVault {
        vault_id: quote.vault_id,
        liquidator_payment: debt,
        icp_to_liquidator: ICP::new(quote.collateral_net_raw),
        liquidator: Some(caller),
        icp_rate: Some(quote.collateral_price_usd),
        protocol_fee_collateral: (quote.protocol_cut_raw > 0).then_some(quote.protocol_cut_raw),
        ledger_fee_collateral: None,
        timestamp: Some(ic_cdk::api::time()),
        three_usd_reserves_e8s: None,
    });
    let payout_nonce = state.next_op_nonce();
    let (xrp_claim_id, payout_operation_id) = queue_collateral_payout_linked_with_receipt_and_fee(
        state,
        quote.vault_id,
        vault_snapshot.owner,
        caller,
        ICP::new(quote.collateral_net_raw),
        quote.collateral_type,
        payout_nonce,
        ic_cdk::api::time(),
        None,
        Some(quote.collateral_ledger_fee_raw),
    );
    let drained = state.cleanup_if_drained(quote.vault_id);
    let payout = payout_operation_id.and_then(|operation_id| {
        state.get_pending_payout(operation_id).map(|(_, row)| {
            (
                operation_id,
                row.ledger.unwrap_or(Principal::anonymous()),
                row.margin.to_u64(),
                row.transfer_amount_raw.unwrap_or(0),
                row.margin.to_u64().saturating_sub(row.transfer_amount_raw.unwrap_or(0)),
                row.op_nonce,
            )
        })
    });
    Ok(crate::sp_liquidation::SpLiquidationApplied {
        debt_e8s: quote.debt_e8s,
        interest_share_e8s: interest_share_e8s,
        collateral_gross_raw: quote.collateral_gross_raw,
        collateral_net_raw: quote.collateral_net_raw,
        protocol_cut_raw: quote.protocol_cut_raw,
        payout,
        xrp_claim_id,
        drained,
        payment_block_index,
    })
}

/// Compute the interest share removed when debt is reduced. Callers must use
/// the current vault snapshot at commit time because accrued interest may
/// change after a preview is prepared.
/// Compute the share of accrued interest removed when debt is reduced. The
/// debt and interest pool must shrink proportionally to preserve
/// `accrued_interest <= borrowed_icusd_amount` across partial liquidations.
pub fn interest_share_for_debt_reduction(
    debt_e8s: u64,
    borrowed_e8s: u64,
    accrued_interest_e8s: u64,
) -> u64 {
    if accrued_interest_e8s == 0 || borrowed_e8s == 0 {
        return 0;
    }
    crate::numeric::checked_proportional_amount(
        debt_e8s,
        borrowed_e8s,
        accrued_interest_e8s,
    )
    .unwrap_or(0)
    .min(accrued_interest_e8s)
}

#[cfg(test)]
mod interest_share_for_debt_reduction_tests {
    use super::interest_share_for_debt_reduction;

    #[test]
    fn harvest_snapshot_is_not_reminted_and_new_accrual_is_proportional() {
        // The prepared quote saw 100 e8s, then harvest moved it to the
        // pending pool and zeroed the vault. A commit against that snapshot
        // must not distribute the old preview again.
        assert_eq!(interest_share_for_debt_reduction(1_000, 1_000, 0), 0);
        // New interest accrued after the harvest is the only amount eligible
        // for this liquidation's treasury leg.
        assert_eq!(interest_share_for_debt_reduction(500, 1_000, 100), 50);
        assert_eq!(interest_share_for_debt_reduction(2_000, 1_000, 100), 100);
    }

    #[test]
    fn bot_claim_interest_reduction_is_proportional_for_partial_and_full_debt() {
        let borrowed = 10_000;
        let accrued_interest = 800;

        let partial_debt_reduction = 2_500;
        let partial_interest_reduction = interest_share_for_debt_reduction(
            partial_debt_reduction,
            borrowed,
            accrued_interest,
        );
        let partial_borrowed_after = borrowed - partial_debt_reduction;
        let partial_interest_after = accrued_interest - partial_interest_reduction;
        assert_eq!(partial_interest_reduction, 200);
        assert_eq!(partial_interest_after, 600);
        assert!(partial_interest_after <= partial_borrowed_after);

        let full_debt_reduction = borrowed;
        let full_interest_reduction = interest_share_for_debt_reduction(
            full_debt_reduction,
            borrowed,
            accrued_interest,
        );
        assert_eq!(full_interest_reduction, accrued_interest);
        assert_eq!(borrowed - full_debt_reduction, 0);
        assert_eq!(accrued_interest - full_interest_reduction, 0);
    }
}

pub const XRP_SP_ABSORB_PREFLIGHT_TTL_NS: u64 = 15 * 60 * 1_000_000_000;

#[derive(Clone, Debug, PartialEq, Eq)]
struct XrpSpAbsorbSizing {
    preflight: crate::XrpSpAbsorbPreflight,
    total_to_seize_drops: u64,
}

fn ensure_registered_sp(
    state: &crate::state::State,
    caller: Principal,
) -> Result<(), ProtocolError> {
    if state.stability_pool_canister != Some(caller) {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered stability pool canister".to_string(),
        ));
    }
    Ok(())
}

pub fn stability_pool_xrp_claim_outstanding_in_state(
    state: &crate::state::State,
    caller: Principal,
    claim_id: u64,
    claimant: Principal,
) -> Result<bool, ProtocolError> {
    ensure_registered_sp(state, caller)?;
    match state.xrp_claims.get(&claim_id) {
        Some(claim) if claim.claimant == claimant => Ok(true),
        Some(_) => Err(ProtocolError::GenericError(format!(
            "XRP claim #{claim_id} belongs to a different claimant"
        ))),
        None => Ok(false),
    }
}

/// Pure validation for `stability_pool_settle_xrp_claim` (the SP-driven
/// auto-settlement sweep): the caller must be the registered stability pool,
/// the claim must exist and belong to the claimant the SP is settling for, and
/// quarantined claims are refused (F-03 — possibly already paid under a
/// divergent hash; only admin_resolve_xrp_claim may touch them).
///
/// The "No such XRP claim" wording matches the claimant path so the SP sweep's
/// outstanding-check semantics stay consistent: missing == settled-or-unknown.
pub fn validate_sp_settle_xrp_claim_in_state(
    state: &crate::state::State,
    caller: Principal,
    claim_id: u64,
    claimant: Principal,
) -> Result<(), ProtocolError> {
    ensure_registered_sp(state, caller)?;
    let claim = state.xrp_claims.get(&claim_id).ok_or_else(|| {
        ProtocolError::GenericError("No such XRP claim (already settled or unknown).".to_string())
    })?;
    if claim.claimant != claimant {
        return Err(ProtocolError::GenericError(format!(
            "XRP claim #{claim_id} belongs to a different claimant"
        )));
    }
    if let Some(reason) = &claim.quarantine_reason {
        return Err(ProtocolError::GenericError(format!(
            "XRP claim #{claim_id} is quarantined ({reason}); awaiting admin reconciliation."
        )));
    }
    Ok(())
}

fn xrp_sp_absorb_sizing(
    state: &crate::state::State,
    vault_id: u64,
    expected_icusd_burn_e8s: u64,
) -> Result<XrpSpAbsorbSizing, ProtocolError> {
    if expected_icusd_burn_e8s == 0 {
        return Err(ProtocolError::GenericError(
            "XRP SP absorb burn amount must be non-zero".to_string(),
        ));
    }
    let vault = state
        .vault_id_to_vaults
        .get(&vault_id)
        .ok_or_else(|| ProtocolError::GenericError(format!("Vault #{vault_id} not found")))?;
    let cfg = state
        .get_collateral_config(&vault.collateral_type)
        .ok_or_else(|| {
            ProtocolError::GenericError(format!("No collateral config for vault #{vault_id}"))
        })?;
    if !cfg.is_native_xrp() {
        return Err(ProtocolError::GenericError(
            "XRP SP absorb requires a native-XRP vault".to_string(),
        ));
    }
    if !cfg.status.allows_liquidation() {
        return Err(ProtocolError::GenericError(
            "Liquidation is not allowed for this collateral type.".to_string(),
        ));
    }
    let recovery_cap = state.native_xrp_recovery_repay_amount(vault);
    if expected_icusd_burn_e8s > recovery_cap.to_u64() {
        return Err(ProtocolError::GenericError(format!(
            "XRP SP absorb burn {} exceeds native-XRP recovery cap {} for vault {}",
            expected_icusd_burn_e8s,
            recovery_cap.to_u64(),
            vault_id
        )));
    }
    let price = state
        .get_collateral_price_decimal(&vault.collateral_type)
        .ok_or_else(|| {
            ProtocolError::GenericError(
                "No price available for collateral. Price feed may be down.".to_string(),
            )
        })?;
    let price_usd = UsdIcp::from(price);
    let cr = compute_collateral_ratio(vault, price_usd, state);
    let min_liq = state.get_min_liquidation_ratio_for(&vault.collateral_type);
    if cr >= min_liq {
        return Err(ProtocolError::GenericError(format!(
            "native-XRP vault {vault_id} is no longer liquidatable"
        )));
    }

    let liquidation_amount = ICUSD::new(expected_icusd_burn_e8s);
    // This is preflight sizing for the full-debt Stability Pool burn. Saturate
    // an unrepresentable collateral requirement and apply the bonus through
    // the checked physical-collateral cap so the reservation matches what the
    // proof-backed settlement can safely consume.
    let collateral_raw = crate::numeric::icusd_to_collateral_amount_for_burned_debt(
        liquidation_amount,
        price,
        cfg.decimals,
    );
    let total_to_seize = ICP::from(crate::numeric::collateral_with_bonus_capped(
        collateral_raw,
        state.get_liquidation_bonus_for(&vault.collateral_type),
        vault.collateral_amount,
    ));
    let total_to_seize_drops = total_to_seize.to_u64();
    let bonus_portion = total_to_seize_drops.saturating_sub(collateral_raw);
    let protocol_cut = (Decimal::from(bonus_portion) * state.get_liquidation_protocol_share().0)
        .to_u64()
        .unwrap_or(0)
        .min(total_to_seize_drops);
    let collateral_received_drops = total_to_seize_drops.saturating_sub(protocol_cut);
    if collateral_received_drops == 0 {
        return Err(ProtocolError::GenericError(
            "XRP SP absorb would receive zero collateral".to_string(),
        ));
    }

    Ok(XrpSpAbsorbSizing {
        preflight: crate::XrpSpAbsorbPreflight {
            vault_id,
            icusd_burn_e8s: expected_icusd_burn_e8s,
            collateral_received_drops,
            collateral_price_e8s: price_usd.to_e8s(),
            expires_at_ns: 0,
        },
        total_to_seize_drops,
    })
}

pub fn stability_pool_preflight_xrp_absorb_in_state(
    state: &mut crate::state::State,
    caller: Principal,
    vault_id: u64,
    expected_icusd_burn_e8s: u64,
    now_ns: u64,
) -> Result<crate::XrpSpAbsorbPreflight, ProtocolError> {
    ensure_registered_sp(state, caller)?;
    if state.frozen {
        return Err(ProtocolError::TemporarilyUnavailable(
            "Protocol is frozen. All operations are suspended pending admin review.".to_string(),
        ));
    }
    if state.liquidation_frozen {
        return Err(ProtocolError::TemporarilyUnavailable(
            "Liquidations are currently frozen by admin.".to_string(),
        ));
    }
    if state.sp_writedown_disabled {
        return Err(ProtocolError::TemporarilyUnavailable(
            "SP writedown path is disabled by admin".to_string(),
        ));
    }
    if state.has_unresolved_sp_liquidation_for_vault(vault_id)
        || crate::guard::is_vault_liquidating(vault_id)
    {
        return Err(ProtocolError::TemporarilyUnavailable(format!(
            "Vault #{vault_id} has another operation in flight; retry shortly"
        )));
    }
    if state.has_unresolved_push_sweep_for_vault(vault_id) {
        return Err(ProtocolError::TemporarilyUnavailable(format!(
            "Vault #{vault_id} has an unresolved push-deposit sweep"
        )));
    }
    // Refused BEFORE the SP burns anything: an unresolved XRPL icUSD borrow mint or
    // repayment burn holds this vault.
    if crate::xrpl_icusd::xrpl_vault_excluded(state, vault_id) {
        return Err(ProtocolError::TemporarilyUnavailable(format!(
            "Vault #{vault_id} is locked by an unresolved XRPL icUSD operation"
        )));
    }

    let existing = state.sp_xrp_absorb_preflights.get(&vault_id).cloned();
    if let Some(row) = existing.as_ref() {
        if row.caller != caller || row.icusd_burn_e8s != expected_icusd_burn_e8s {
            return Err(ProtocolError::TemporarilyUnavailable(format!(
                "Vault #{vault_id} already has a different native-XRP absorb reservation"
            )));
        }
    }
    if state
        .vault_id_to_vaults
        .get(&vault_id)
        .and_then(|vault| state.get_collateral_config(&vault.collateral_type))
        .is_some_and(|config| config.status == crate::state::CollateralStatus::Sunset) {
        return Err(ProtocolError::GenericError(
            "Sunset collateral requires manual liquidation".into(),
        ));
    }
    // Any preflight call is a new admission/readmission decision, even when a
    // matching row already exists. Revalidate the current cap and liquidation
    // guards before returning the old immutable tuple; proof-backed settlement
    // of an already-burned legacy reservation bypasses this function.
    let sizing = xrp_sp_absorb_sizing(state, vault_id, expected_icusd_burn_e8s)?;
    if let Some(row) = existing.as_ref() {
        // An expired quote cannot authorize a new burn at its old price. Keep
        // its exact tuple for proof-backed settlement of an already-burned
        // amount; only the registered SP may release an unburned reservation.
        if row.expires_at_ns <= now_ns {
            return Err(ProtocolError::TemporarilyUnavailable(format!(
                "Vault #{vault_id} has an expired native-XRP absorb reservation; reconcile or release it before new admission"
            )));
        }
        if row.caller == caller && row.icusd_burn_e8s == expected_icusd_burn_e8s {
            return Ok(crate::XrpSpAbsorbPreflight {
                vault_id,
                icusd_burn_e8s: row.icusd_burn_e8s,
                collateral_received_drops: row.collateral_received_drops,
                collateral_price_e8s: row.collateral_price_e8s,
                expires_at_ns: row.expires_at_ns,
            });
        }
    }
    let mut preflight = sizing.preflight;
    preflight.expires_at_ns = now_ns.saturating_add(XRP_SP_ABSORB_PREFLIGHT_TTL_NS);
    state.sp_xrp_absorb_preflights.insert(
        vault_id,
        crate::state::StoredXrpSpAbsorbPreflight {
            caller,
            vault_id,
            icusd_burn_e8s: expected_icusd_burn_e8s,
            total_to_seize_drops: sizing.total_to_seize_drops,
            collateral_received_drops: preflight.collateral_received_drops,
            collateral_price_e8s: preflight.collateral_price_e8s,
            expires_at_ns: preflight.expires_at_ns,
        },
    );
    Ok(preflight)
}

/// Hand back an unburned native-XRP absorb reservation.
///
/// A reservation blocks every vault-mutating entry point for `vault_id`
/// (including the manual liquidation paths) until it is consumed by a
/// successful absorb or expires after `XRP_SP_ABSORB_PREFLIGHT_TTL_NS`. When
/// the SP reserves and then gives up BEFORE burning any icUSD -- e.g. the
/// payout allocation build finds no opted-in depositor holding icUSD, or the
/// fan-out exceeds the allocation cap -- that window would otherwise leave an
/// underwater vault unliquidatable by any path for a full 15 minutes.
///
/// Only the registered SP may release, and only under the exact
/// `icusd_burn_e8s` it reserved: the reservation is the sizing snapshot a
/// post-burn submit resolves against, so dropping the wrong one would strand
/// an in-flight burn. A successful absorb removes the reservation itself, so
/// releasing a completed absorb is a no-op rather than an error.
///
/// Returns whether a reservation was actually cleared, so a retried cleanup
/// after a lost reply is idempotent rather than a failure.
pub fn stability_pool_release_xrp_absorb_preflight_in_state(
    state: &mut crate::state::State,
    caller: Principal,
    vault_id: u64,
    icusd_burn_e8s: u64,
) -> Result<bool, ProtocolError> {
    ensure_registered_sp(state, caller)?;
    let Some(preflight) = state.sp_xrp_absorb_preflights.get(&vault_id) else {
        return Ok(false);
    };
    if preflight.caller != caller {
        return Err(ProtocolError::GenericError(format!(
            "Vault #{vault_id} reservation belongs to another caller"
        )));
    }
    if preflight.icusd_burn_e8s != icusd_burn_e8s {
        return Err(ProtocolError::GenericError(format!(
            "XRP SP absorb release {} does not match the reserved burn {} for vault {}",
            icusd_burn_e8s, preflight.icusd_burn_e8s, vault_id
        )));
    }
    state.sp_xrp_absorb_preflights.remove(&vault_id);
    Ok(true)
}

/// Resolve the persisted preflight reservation for a POST-BURN submit.
///
/// Deliberately does NOT require the reservation to be unexpired. The SP burns
/// icUSD before this submit, so the reservation is the sizing snapshot the SP
/// already committed to by burning. Requiring an unexpired reservation here meant a
/// backend outage longer than the preflight TTL after the burn would permanently
/// strand the burned icUSD with no recovery (review blocker B-2). Honoring an
/// expired-but-present reservation is safe: the reservation persists in state until
/// the submit consumes it, the burn proof is independently verified and single-use
/// (`consumed_writedown_proofs`), the caller must be the registered SP, and the
/// submit guards that the vault still holds at least the reserved gross seizure
/// before minting any claim. Unexpired reservations block new vault mutations
/// via `ensure_no_active_xrp_sp_absorb_preflight`. A new preflight never
/// overwrites a retained tuple, and expired rows cannot admit another burn;
/// the registered SP can release a reservation known to be unburned.
fn matching_xrp_absorb_preflight(
    state: &crate::state::State,
    vault_id: u64,
    icusd_burned_e8s: u64,
    caller: Principal,
) -> Option<crate::state::StoredXrpSpAbsorbPreflight> {
    let preflight = state.sp_xrp_absorb_preflights.get(&vault_id)?;
    if preflight.caller == caller && preflight.icusd_burn_e8s == icusd_burned_e8s {
        Some(preflight.clone())
    } else {
        None
    }
}

fn ensure_no_active_xrp_sp_absorb_preflight(
    state: &crate::state::State,
    vault_id: u64,
    now_ns: u64,
) -> Result<(), ProtocolError> {
    if crate::xrpl_icusd::xrpl_vault_excluded(state, vault_id) {
        return Err(ProtocolError::TemporarilyUnavailable(format!(
            "Vault #{vault_id} is locked by an unresolved XRPL icUSD operation; retry after it settles"
        )));
    }
    if let Some(preflight) = state.sp_xrp_absorb_preflights.get(&vault_id) {
        if preflight.expires_at_ns >= now_ns {
            return Err(ProtocolError::TemporarilyUnavailable(format!(
                "Vault #{vault_id} has a pending native-XRP stability-pool liquidation reservation; retry after it expires or completes"
            )));
        }
    }
    Ok(())
}

pub(crate) fn reject_active_xrp_sp_absorb_preflight(vault_id: u64, now_ns: u64) -> Result<(), ProtocolError> {
    read_state(|s| ensure_no_active_xrp_sp_absorb_preflight(s, vault_id, now_ns))
}

fn ensure_xrp_sp_absorb_preflight_vault(
    state: &crate::state::State,
    vault_id: u64,
) -> Result<&Vault, ProtocolError> {
    let vault = state
        .vault_id_to_vaults
        .get(&vault_id)
        .ok_or_else(|| ProtocolError::GenericError(format!("Vault #{vault_id} not found")))?;
    let cfg = state
        .get_collateral_config(&vault.collateral_type)
        .ok_or_else(|| {
            ProtocolError::GenericError(format!("No collateral config for vault #{vault_id}"))
        })?;
    if !cfg.is_native_xrp() {
        return Err(ProtocolError::GenericError(
            "XRP SP absorb requires a native-XRP vault".to_string(),
        ));
    }
    Ok(vault)
}

fn canonical_xrp_allocations(
    allocations: &[crate::XrpSpPayoutAllocation],
) -> Vec<crate::XrpSpPayoutAllocation> {
    let mut sorted = allocations.to_vec();
    sorted.sort_by(|a, b| {
        a.claimant
            .as_slice()
            .cmp(b.claimant.as_slice())
            .then_with(|| a.payout_address.cmp(&b.payout_address))
            .then_with(|| a.destination_tag.cmp(&b.destination_tag))
            .then_with(|| a.drops.cmp(&b.drops))
    });
    sorted
}

fn validate_xrp_sp_allocations(
    allocations: &[crate::XrpSpPayoutAllocation],
    expected_drops: u64,
) -> Result<Vec<crate::XrpSpPayoutAllocation>, ProtocolError> {
    if allocations.is_empty() {
        return Err(ProtocolError::GenericError(
            "XRP SP absorb requires at least one payout allocation".to_string(),
        ));
    }
    if allocations.len() > crate::MAX_XRP_SP_PAYOUT_ALLOCATIONS {
        return Err(ProtocolError::GenericError(format!(
            "XRP SP absorb supports at most {} payout allocations",
            crate::MAX_XRP_SP_PAYOUT_ALLOCATIONS
        )));
    }
    let mut sum: u128 = 0;
    for allocation in allocations {
        if allocation.payout_address.trim().is_empty() {
            return Err(ProtocolError::GenericError(
                "XRP SP absorb payout address is required".to_string(),
            ));
        }
        if allocation.drops == 0 {
            return Err(ProtocolError::GenericError(
                "XRP SP absorb payout allocation drops must be non-zero".to_string(),
            ));
        }
        sum = sum.saturating_add(u128::from(allocation.drops));
    }
    if sum != u128::from(expected_drops) {
        return Err(ProtocolError::GenericError(format!(
            "XRP SP absorb allocation sum {} does not match collateral received {}",
            sum, expected_drops
        )));
    }
    Ok(canonical_xrp_allocations(allocations))
}

fn hash_len_prefixed(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

fn xrp_sp_allocation_fingerprint(
    caller: Principal,
    request: &crate::XrpSpAbsorbRequest,
    allocations: &[crate::XrpSpPayoutAllocation],
) -> Vec<u8> {
    let mut hasher = Sha256::new();
    hash_len_prefixed(&mut hasher, caller.as_slice());
    hasher.update(request.vault_id.to_be_bytes());
    hasher.update(request.icusd_burned_e8s.to_be_bytes());
    let proof_kind = match request.proof.ledger_kind {
        crate::icrc3_proof::SpProofLedger::IcusdBurn => 0u8,
        crate::icrc3_proof::SpProofLedger::ThreePoolTransfer => 1u8,
        crate::icrc3_proof::SpProofLedger::ThreePoolTransferDefault => 2u8,
    };
    hasher.update([proof_kind]);
    hasher.update(request.proof.block_index.to_be_bytes());
    hasher.update(request.proof.vault_id_memo.to_be_bytes());
    hasher.update((allocations.len() as u64).to_be_bytes());
    for allocation in allocations {
        hash_len_prefixed(&mut hasher, allocation.claimant.as_slice());
        hash_len_prefixed(&mut hasher, allocation.payout_address.as_bytes());
        match allocation.destination_tag {
            Some(tag) => {
                hasher.update([1u8]);
                hasher.update(tag.to_be_bytes());
            }
            None => hasher.update([0u8]),
        }
        hasher.update(allocation.drops.to_be_bytes());
    }
    hasher.finalize().to_vec()
}

fn stored_xrp_sp_absorb_matches_retry(
    stored: &crate::state::StoredXrpSpAbsorbResult,
    caller: Principal,
    request: &crate::XrpSpAbsorbRequest,
    allocation_fingerprint: &[u8],
) -> bool {
    stored.caller == caller
        && stored.vault_id == request.vault_id
        && stored.icusd_burned_e8s == request.icusd_burned_e8s
        && stored.proof_ledger == request.proof.ledger_kind
        && stored.proof_block_index == request.proof.block_index
        && stored.allocation_fingerprint == allocation_fingerprint
}

pub fn record_sp_xrp_absorb_result_bounded(
    state: &mut crate::state::State,
    proof_key: (crate::icrc3_proof::SpProofLedger, u64),
    stored: crate::state::StoredXrpSpAbsorbResult,
) {
    state
        .sp_xrp_absorb_results_by_proof
        .insert(proof_key, stored);
    while state.sp_xrp_absorb_results_by_proof.len()
        > crate::state::MAX_SP_XRP_ABSORB_RESULTS_BY_PROOF
    {
        let Some(oldest_key) = state
            .sp_xrp_absorb_results_by_proof
            .keys()
            .copied()
            .find(|key| *key != proof_key)
        else {
            break;
        };
        state.sp_xrp_absorb_results_by_proof.remove(&oldest_key);
    }
}

pub fn xrp_sp_absorb_cached_replay_result(
    state: &crate::state::State,
    caller: Principal,
    request: &crate::XrpSpAbsorbRequest,
) -> Option<Result<crate::XrpSpAbsorbResult, ProtocolError>> {
    let proof_key = (request.proof.ledger_kind, request.proof.block_index);
    let stored = state.sp_xrp_absorb_results_by_proof.get(&proof_key)?;
    Some(
        validate_xrp_sp_allocations(&request.allocations, stored.result.collateral_received_drops)
            .and_then(|allocations| {
                let fingerprint = xrp_sp_allocation_fingerprint(caller, request, &allocations);
                if stored_xrp_sp_absorb_matches_retry(stored, caller, request, &fingerprint) {
                    Ok(stored.result.clone())
                } else {
                    Err(ProtocolError::GenericError(format!(
                        "SP XRP absorb proof replay rejected: ({:?}, block {}) already consumed for a different request",
                        request.proof.ledger_kind, request.proof.block_index
                    )))
                }
            }),
    )
}

/// Resolve the exact persisted outcome of a native-XRP absorb without
/// repeating proof validation or mutating vault state.
pub fn xrp_sp_absorb_status_in_state(
    state: &crate::state::State,
    caller: Principal,
    request: &crate::XrpSpAbsorbRequest,
) -> Result<crate::XrpSpAbsorbStatus, ProtocolError> {
    ensure_registered_sp(state, caller)?;
    let proof_key = (request.proof.ledger_kind, request.proof.block_index);
    let refund = state.sp_burn_refunds_by_proof.get(&proof_key);
    let absorb = state.sp_xrp_absorb_results_by_proof.get(&proof_key);
    if refund.is_some() && absorb.is_some() {
        return Ok(crate::XrpSpAbsorbStatus::ConsumedWithoutResult);
    }
    let consumed = state.consumed_writedown_proofs.contains(&proof_key);
    if let Some(refund) = refund {
        let exact = consumed
            && request.proof.ledger_kind == crate::icrc3_proof::SpProofLedger::IcusdBurn
            && request.proof.vault_id_memo == request.vault_id
            && refund.caller == caller
            && refund.vault_id == request.vault_id
            && refund.amount_e8s == request.icusd_burned_e8s
            && refund.ledger == state.icusd_ledger_principal
            && refund.burn_block_index == request.proof.block_index;
        return Ok(if exact {
            crate::XrpSpAbsorbStatus::RefundJournaled
        } else {
            crate::XrpSpAbsorbStatus::ConsumedWithoutResult
        });
    }
    let Some(stored) = absorb else {
        return Ok(if consumed {
            crate::XrpSpAbsorbStatus::ConsumedWithoutResult
        } else {
            crate::XrpSpAbsorbStatus::Unseen
        });
    };
    if !consumed
        || stored.proof_ledger != request.proof.ledger_kind
        || stored.proof_block_index != request.proof.block_index
        || !stored.result.success
        || stored.result.vault_id != request.vault_id
        || stored.result.block_index != request.proof.block_index
        || stored.result.liquidated_debt_e8s != request.icusd_burned_e8s
    {
        return Ok(crate::XrpSpAbsorbStatus::ConsumedWithoutResult);
    }
    let matches = validate_xrp_sp_allocations(
        &request.allocations,
        stored.result.collateral_received_drops,
    )
    .map(|allocations| {
        let fingerprint = xrp_sp_allocation_fingerprint(caller, request, &allocations);
        request.proof.vault_id_memo == request.vault_id
            && stored_xrp_sp_absorb_matches_retry(stored, caller, request, &fingerprint)
    })
    .unwrap_or(false);
    Ok(if matches {
        crate::XrpSpAbsorbStatus::Accepted(stored.result.clone())
    } else {
        crate::XrpSpAbsorbStatus::ConsumedWithoutResult
    })
}

pub fn stability_pool_liquidate_xrp_vault_in_state(
    state: &mut crate::state::State,
    caller: Principal,
    request: crate::XrpSpAbsorbRequest,
    now_ns: u64,
) -> Result<crate::XrpSpAbsorbResult, ProtocolError> {
    ensure_registered_sp(state, caller)?;
    let proof_key = (request.proof.ledger_kind, request.proof.block_index);

    if state.sp_burn_refunds_by_proof.contains_key(&proof_key) {
        return Err(ProtocolError::GenericError(
            "SP burn proof already has a terminal refund obligation".into(),
        ));
    }

    if let Some(stored) = state.sp_xrp_absorb_results_by_proof.get(&proof_key) {
        let allocations = validate_xrp_sp_allocations(
            &request.allocations,
            stored.result.collateral_received_drops,
        )?;
        let fingerprint = xrp_sp_allocation_fingerprint(caller, &request, &allocations);
        if stored_xrp_sp_absorb_matches_retry(stored, caller, &request, &fingerprint) {
            return Ok(stored.result.clone());
        }
        return Err(ProtocolError::GenericError(format!(
            "SP XRP absorb proof replay rejected: ({:?}, block {}) already consumed for a different request",
            request.proof.ledger_kind, request.proof.block_index
        )));
    }

    if request.proof.ledger_kind != crate::icrc3_proof::SpProofLedger::IcusdBurn {
        return Err(ProtocolError::GenericError(
            "XRP SP absorb requires an icUSD burn proof".to_string(),
        ));
    }
    if request.proof.vault_id_memo != request.vault_id {
        return Err(ProtocolError::GenericError(format!(
            "SP writedown proof vault_id_memo {} does not match call vault_id {}",
            request.proof.vault_id_memo, request.vault_id
        )));
    }
    if state.consumed_writedown_proofs.contains(&proof_key) {
        return Err(ProtocolError::GenericError(format!(
            "SP writedown proof replay rejected: ({:?}, block {}) already consumed",
            request.proof.ledger_kind, request.proof.block_index
        )));
    }

    // The XRPL lane refuses to open a borrow reservation while ANY SP preflight
    // exists for the vault, so an exclusion here means a repayment burn is
    // unresolved. Nothing is mutated; the persisted reservation stays so the
    // post-burn submit can complete once the exclusion lifts.
    if crate::xrpl_icusd::xrpl_vault_excluded(state, request.vault_id) {
        return Err(ProtocolError::TemporarilyUnavailable(format!(
            "Vault #{} is locked by an unresolved XRPL icUSD operation; the reserved absorb stays pending",
            request.vault_id
        )));
    }
    let preflight =
        matching_xrp_absorb_preflight(state, request.vault_id, request.icusd_burned_e8s, caller)
            .ok_or_else(|| {
                ProtocolError::GenericError(
                    "XRP SP absorb requires a matching preflight reservation".to_string(),
                )
            })?;

    let allocations =
        validate_xrp_sp_allocations(&request.allocations, preflight.collateral_received_drops)?;
    let fingerprint = xrp_sp_allocation_fingerprint(caller, &request, &allocations);
    let (custody_owner, vault_collateral, vault_borrowed) = {
        let vault = ensure_xrp_sp_absorb_preflight_vault(state, request.vault_id)?;
        (
            vault.owner,
            vault.collateral_amount,
            vault.borrowed_icusd_amount,
        )
    };
    // Conservation guard (collateral side): the depositor allocations plus the developer
    // protocol-fee claim below sum to the gross `total_to_seize_drops`, which is what we
    // debit from the vault. Now that an expired reservation is honored on submit (B-2),
    // the active-preflight lock can lapse and another path (e.g. a manual partial
    // liquidation) could seize this vault in between. If the vault's collateral fell
    // below the reserved gross seizure, abort BEFORE any mutation rather than minting
    // claims that exceed the seized XRP.
    if vault_collateral < preflight.total_to_seize_drops {
        return Err(ProtocolError::GenericError(format!(
            "XRP SP absorb vault {} collateral {} fell below the reserved seizure {} since preflight; aborting before mutation",
            request.vault_id, vault_collateral, preflight.total_to_seize_drops
        )));
    }
    // Conservation guard (debt side): the SP irrevocably burned `icusd_burned_e8s`
    // before this submit. If a manual liquidation reduced the vault's debt below that
    // burn during the same window, the silent `.min(borrowed)` cap at the writedown
    // would clear less debt than was burned, over-burning icUSD with no offsetting debt
    // (a direct loss to SP depositors). Abort before any mutation. The check is
    // directional: a pool-limited PARTIAL absorb has `borrowed > burn` and is allowed,
    // and price recovery does not change `borrowed`, so this does not regress B-2's
    // intended post-burn finalization.
    if vault_borrowed < ICUSD::new(request.icusd_burned_e8s) {
        return Err(ProtocolError::GenericError(format!(
            "XRP SP absorb vault {} live debt {:?} fell below the reserved burn {} since preflight; aborting before mutation",
            request.vault_id, vault_borrowed, request.icusd_burned_e8s
        )));
    }

    let mut payout_claims = Vec::with_capacity(allocations.len());
    for allocation in &allocations {
        let claim_id = record_xrp_claim(
            state,
            allocation.claimant,
            custody_owner,
            request.vault_id,
            allocation.drops,
            now_ns,
        );
        payout_claims.push(crate::XrpSpPayoutClaim {
            claimant: allocation.claimant,
            claim_id,
            payout_address: allocation.payout_address.clone(),
            destination_tag: allocation.destination_tag,
            drops: allocation.drops,
        });
    }

    // B-1: route the protocol's liquidation-fee cut to a developer-settleable
    // XrpClaim, mirroring the manual native-XRP liquidation paths (see
    // `liquidate_vault_partial`). The vault is debited the GROSS `total_to_seize_drops`
    // below, but the depositor allocations only sum to the NET
    // `collateral_received_drops`. Without this claim the protocol cut would be removed
    // from the vault yet have no claim referencing it — stranded in custody and
    // breaking `sum(claims) == collateral seized`.
    let protocol_cut = preflight
        .total_to_seize_drops
        .saturating_sub(preflight.collateral_received_drops);
    if protocol_cut > 0 {
        let developer = state.developer_principal;
        record_xrp_claim(
            state,
            developer,
            custody_owner,
            request.vault_id,
            protocol_cut,
            now_ns,
        );
    }

    let mut interest_share = ICUSD::new(0);
    if let Some(vault) = state.vault_id_to_vaults.get_mut(&request.vault_id) {
        if vault.accrued_interest.0 > 0 && vault.borrowed_icusd_amount.0 > 0 {
            let share = crate::numeric::checked_proportional_amount(
                request.icusd_burned_e8s,
                vault.borrowed_icusd_amount.0,
                vault.accrued_interest.0,
            )
            .unwrap_or(0);
            interest_share = ICUSD::new(share.min(vault.accrued_interest.0));
        }
        let debt_applied = ICUSD::new(request.icusd_burned_e8s).min(vault.borrowed_icusd_amount);
        let collateral_applied = preflight.total_to_seize_drops.min(vault.collateral_amount);
        vault.borrowed_icusd_amount = vault.borrowed_icusd_amount.saturating_sub(debt_applied);
        vault.collateral_amount = vault.collateral_amount.saturating_sub(collateral_applied);
        vault.accrued_interest = vault.accrued_interest.saturating_sub(interest_share);
    }
    crate::state::record_recent_liquidation(state, request.icusd_burned_e8s, now_ns);
    state.cleanup_if_drained(request.vault_id);
    state.consumed_writedown_proofs.insert(proof_key);
    state.sp_xrp_absorb_preflights.remove(&request.vault_id);

    let result = crate::XrpSpAbsorbResult {
        success: true,
        vault_id: request.vault_id,
        liquidated_debt_e8s: request.icusd_burned_e8s,
        collateral_received_drops: preflight.collateral_received_drops,
        payout_claims,
        block_index: request.proof.block_index,
        collateral_price_e8s: preflight.collateral_price_e8s,
    };
    let stored = crate::state::StoredXrpSpAbsorbResult {
        caller,
        vault_id: request.vault_id,
        icusd_burned_e8s: request.icusd_burned_e8s,
        proof_ledger: request.proof.ledger_kind,
        proof_block_index: request.proof.block_index,
        allocation_fingerprint: fingerprint,
        result: result.clone(),
        accepted_at_ns: now_ns,
    };
    record_sp_xrp_absorb_result_bounded(state, proof_key, stored);
    Ok(result)
}

/// True iff `vault_id` is a native-XRP-collateral vault (custody on the XRP
/// Ledger). Such vaults are settled through claim-based paths only: the
/// stability pool absorbs them via the dedicated native-XRP absorb flow
/// (`stability_pool_preflight_xrp_absorb` + `stability_pool_liquidate_xrp_vault`,
/// which mint `XrpClaim`s for opted-in depositors), and external liquidators use
/// `liquidate_vault_partial` / `partial_liquidate_vault`. This predicate guards
/// the entry points that CANNOT settle an XrpClaim — the bot, and the generic
/// ICRC/3USD stability-pool write-down paths.
pub fn vault_is_native_xrp(vault_id: u64) -> bool {
    read_state(|s| {
        s.vault_id_to_vaults
            .get(&vault_id)
            .and_then(|v| s.get_collateral_config(&v.collateral_type))
            .map(|c| c.is_native_xrp())
            .unwrap_or(false)
    })
}

/// Pure: drops to actually send when settling a claim — the claimant bears the XRPL
/// network fee (sends `drops - fee`). Errors if the claim cannot cover the fee.
pub(crate) fn xrp_claim_send_amount(drops: u64, fee: u64) -> Result<u64, ProtocolError> {
    match drops.checked_sub(fee) {
        Some(n) if n > 0 => Ok(n),
        _ => Err(ProtocolError::AmountTooLow {
            minimum_amount: fee.saturating_add(1),
        }),
    }
}

pub(crate) fn xrp_unresolved_claim_drops_for_custody(
    s: &crate::state::State,
    custody_owner: Principal,
    custody_nonce: u64,
) -> Result<u128, ProtocolError> {
    s.xrp_claims
        .values()
        .filter(|claim| {
            claim.custody_owner == custody_owner && claim.custody_nonce == custody_nonce
        })
        .try_fold(0u128, |total, claim| {
            total.checked_add(u128::from(claim.drops)).ok_or_else(|| {
                ProtocolError::GenericError(
                    "Aggregate XRP claims exceed supported drops range".to_string(),
                )
            })
        })
}

pub(crate) fn xrp_inflight_claims_for_custody(
    s: &crate::state::State,
    current_claim_id: u64,
    custody_owner: Principal,
    custody_nonce: u64,
) -> Vec<(u64, crate::state::XrpSettlement)> {
    s.xrp_claims
        .iter()
        .filter_map(|(claim_id, claim)| {
            if *claim_id != current_claim_id
                && claim.custody_owner == custody_owner
                && claim.custody_nonce == custody_nonce
            {
                claim
                    .settlement
                    .as_ref()
                    .map(|settlement| (*claim_id, settlement.clone()))
            } else {
                None
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum XrpSettlementReconciliation {
    Paid,
    FailedFeeCharged,
    ExpiredNotFound,
}

pub(crate) fn reconcile_xrp_settlement_snapshot(
    s: &mut crate::state::State,
    claim_id: u64,
    tx_hash: &str,
    outcome: XrpSettlementReconciliation,
) -> bool {
    let hash_matches = s
        .xrp_claims
        .get(&claim_id)
        .and_then(|claim| claim.settlement.as_ref())
        .map(|settlement| settlement.tx_hash == tx_hash)
        .unwrap_or(false);
    if !hash_matches {
        return false;
    }

    match outcome {
        XrpSettlementReconciliation::Paid => {
            s.xrp_claims.remove(&claim_id);
        }
        XrpSettlementReconciliation::FailedFeeCharged => {
            if let Some(claim) = s.xrp_claims.get_mut(&claim_id) {
                claim.drops = claim
                    .drops
                    .saturating_sub(crate::chains::xrp::adapter::XRP_FEE_DROPS);
                claim.settlement = None;
            }
        }
        XrpSettlementReconciliation::ExpiredNotFound => {
            if let Some(claim) = s.xrp_claims.get_mut(&claim_id) {
                claim.settlement = None;
            }
        }
    }
    true
}

/// F-03: durably flag a claim as quarantined because a settlement divergence is
/// suspected (its custody Sequence advanced past the recorded `source_sequence` while
/// the recorded tx_hash is NotFound on-ledger). Idempotent: keeps the first reason set,
/// so repeated detection does not overwrite the most precise diagnostic. While a claim
/// is quarantined `settle_xrp_claim` refuses to sign; an admin clears it via
/// `admin_resolve_xrp_claim`. Returns true if the claim exists.
pub(crate) fn quarantine_xrp_claim_snapshot(
    s: &mut crate::state::State,
    claim_id: u64,
    reason: &str,
) -> bool {
    if let Some(claim) = s.xrp_claims.get_mut(&claim_id) {
        if claim.quarantine_reason.is_none() {
            claim.quarantine_reason = Some(reason.to_string());
        }
        true
    } else {
        false
    }
}

/// F-03: apply an admin resolution to a quarantined claim after off-ledger
/// reconciliation. `confirm_paid = true` means the admin verified the divergent Payment
/// DID deliver -> remove the claim (no re-pay). `false` means it did NOT deliver -> clear
/// the quarantine + settlement so the claimant can retry settle and be paid exactly once.
/// Errors WITHOUT mutating if the claim is absent or not quarantined, so a resolve can
/// never silently drop a healthy, still-settle-able claim. `pub` for the main.rs endpoint.
pub fn resolve_quarantined_xrp_claim_snapshot(
    s: &mut crate::state::State,
    claim_id: u64,
    confirm_paid: bool,
) -> Result<(), ProtocolError> {
    match s.xrp_claims.get(&claim_id) {
        Some(c) if c.quarantine_reason.is_some() => {}
        Some(_) => {
            return Err(ProtocolError::GenericError(format!(
                "XRP claim #{claim_id} is not quarantined; refusing to resolve a healthy claim"
            )))
        }
        None => {
            return Err(ProtocolError::GenericError(format!(
                "No such XRP claim #{claim_id}"
            )))
        }
    }
    if confirm_paid {
        s.xrp_claims.remove(&claim_id);
    } else if let Some(c) = s.xrp_claims.get_mut(&claim_id) {
        c.quarantine_reason = None;
        c.settlement = None;
    }
    Ok(())
}

async fn reconcile_xrp_other_inflight_claims(
    origin: XrpSettlementOrigin,
    current_claim_id: u64,
    custody_owner: Principal,
    custody_nonce: u64,
    acct: &crate::chains::xrp::xrp_rpc::XrpAccountInfo,
) -> Result<Option<u64>, ProtocolError> {
    let in_flight = read_state(|s| {
        xrp_inflight_claims_for_custody(s, current_claim_id, custody_owner, custody_nonce)
    });
    for (other_claim_id, settlement) in in_flight {
        let status = crate::chains::xrp::xrp_rpc::fetch_tx_status(&settlement.tx_hash)
            .await
            .map_err(|e| {
                ProtocolError::GenericError(format!(
                    "xrp tx status for claim #{other_claim_id} failed: {e}"
                ))
            })?;
        match xrp_sibling_reconcile_decision_for_origin(origin, &status, &settlement, acct) {
            XrpSiblingReconcileDecision::Paid => {
                mutate_state(|s| {
                    reconcile_xrp_settlement_snapshot(
                        s,
                        other_claim_id,
                        &settlement.tx_hash,
                        XrpSettlementReconciliation::Paid,
                    );
                });
            }
            XrpSiblingReconcileDecision::FailedFeeCharged => {
                mutate_state(|s| {
                    reconcile_xrp_settlement_snapshot(
                        s,
                        other_claim_id,
                        &settlement.tx_hash,
                        XrpSettlementReconciliation::FailedFeeCharged,
                    );
                });
            }
            XrpSiblingReconcileDecision::StillInFlight => {
                return Ok(Some(other_claim_id));
            }
            XrpSiblingReconcileDecision::ExpiredSafeToClear => {
                mutate_state(|s| {
                    reconcile_xrp_settlement_snapshot(
                        s,
                        other_claim_id,
                        &settlement.tx_hash,
                        XrpSettlementReconciliation::ExpiredNotFound,
                    );
                });
            }
            // F-03: the sibling's Payment consumed its source Sequence under a hash that
            // differs from the one we recorded, so it may already have paid out. Durably
            // quarantine the sibling (so future settles refuse it too), refuse to clear the
            // blocker (which would let it be re-signed and double-paid), and fail the
            // current settle closed; an admin resolves the sibling via admin_resolve_xrp_claim.
            XrpSiblingReconcileDecision::QuarantineDiverged => {
                let reason = format!(
                    "settlement diverged: custody account sequence advanced past source \
                     sequence while tx_hash {} is NotFound on-ledger; Payment may already \
                     have settled under a different hash",
                    settlement.tx_hash
                );
                mutate_state(|s| {
                    quarantine_xrp_claim_snapshot(s, other_claim_id, &reason);
                });
                return Err(ProtocolError::GenericError(format!(
                    "xrp sibling claim #{other_claim_id} quarantined ({reason}). Refusing to \
                     clear the blocker to avoid a double-pay; manual reconciliation required."
                )));
            }
        }
    }
    Ok(None)
}

pub(crate) fn ensure_xrp_claim_aggregate_solvency(
    acct: &crate::chains::xrp::xrp_rpc::XrpAccountInfo,
    reserve_drops: u128,
    unresolved_claim_drops: u128,
) -> Result<(), ProtocolError> {
    if !acct.exists {
        return Err(ProtocolError::GenericError(
            "XRP custody account is unfunded; cannot settle claim.".to_string(),
        ));
    }
    let required = reserve_drops
        .checked_add(unresolved_claim_drops)
        .ok_or_else(|| {
            ProtocolError::GenericError(
                "Aggregate XRP claims plus reserve exceed supported drops range".to_string(),
            )
        })?;
    if acct.balance_drops < required {
        return Err(ProtocolError::GenericError(format!(
            "insufficient XRP for unresolved claims: balance {} drops < aggregate claims {} + reserve {}",
            acct.balance_drops, unresolved_claim_drops, reserve_drops
        )));
    }
    Ok(())
}

pub(crate) fn ensure_xrp_replacement_sequence_safe(
    prev: &crate::state::XrpSettlement,
    acct: &crate::chains::xrp::xrp_rpc::XrpAccountInfo,
) -> Result<(), ProtocolError> {
    let Some(source_sequence) = prev.source_sequence else {
        return Err(ProtocolError::GenericError(
            "Cannot replace XRP settlement from legacy state without source sequence.".to_string(),
        ));
    };
    if acct.sequence > source_sequence {
        return Err(ProtocolError::GenericError(format!(
            "Cannot replace XRP settlement: source sequence advanced from {} to {}.",
            source_sequence, acct.sequence
        )));
    }
    if acct.sequence < source_sequence {
        return Err(ProtocolError::GenericError(format!(
            "Cannot replace XRP settlement: live source sequence {} is behind stored sequence {}.",
            acct.sequence, source_sequence
        )));
    }
    Ok(())
}

/// Automatic pool ticks may reconcile prior work, but a failed/expired payment
/// requires a fresh claimant action before another paid signature. Otherwise an
/// unfunded destination can burn signing cycles every ten minutes indefinitely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum XrpSettlementOrigin {
    Claimant,
    AutomaticPool,
}

fn hold_automatic_xrp_replacement(
    origin: XrpSettlementOrigin,
    status: &crate::chains::xrp::xrp_rpc::XrpTxStatus,
) -> bool {
    origin == XrpSettlementOrigin::AutomaticPool
        && !matches!(status, crate::chains::xrp::xrp_rpc::XrpTxStatus::Validated { .. })
}

// Keep the bound at the paid-signature boundary as well as the observation path.
// The supplied claim is re-read under the custody lock immediately before this
// call; a retained attempt can never be mistaken for an unsigned first payment.
async fn dispatch_xrp_claim_signature_with<T, F, Fut>(
    origin: XrpSettlementOrigin,
    claim: &crate::state::XrpClaim,
    sign: F,
) -> Result<T, ProtocolError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<T, ProtocolError>>,
{
    if origin == XrpSettlementOrigin::AutomaticPool && claim.settlement.is_some() {
        return Err(ProtocolError::GenericError(
            "Automatic XRP settlement retains a prior attempt; claimant recovery is required before another signature.".to_string(),
        ));
    }
    sign().await
}

/// How to reconcile an OTHER in-flight sibling settlement (one sharing a custody
/// address with the claim currently being settled), given the sibling's on-ledger tx
/// status and the live custody account. Split out of `reconcile_xrp_other_inflight_claims`
/// so the F-03 sibling-divergence guard is unit-testable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum XrpSiblingReconcileDecision {
    /// Sibling Payment validated on-ledger -> finalize (remove the sibling claim).
    Paid,
    /// Sibling Payment validated but failed (`tec*`) -> charge the fee once, clear blocker.
    FailedFeeCharged,
    /// Sibling Payment may still land (its LastLedgerSequence has not passed) -> back off
    /// until it confirms or expires.
    StillInFlight,
    /// Sibling Payment expired AND the live custody Sequence still equals its
    /// `source_sequence`, proving nothing consumed that Sequence (the Payment never
    /// applied under ANY hash) -> safe to clear the blocker.
    ExpiredSafeToClear,
    /// Sibling Payment is NotFound by our local hash and expired, but the live custody
    /// Sequence has ADVANCED past its `source_sequence`. On the XRPL a sequence is
    /// consumed strictly in order and only by a transaction from that account, so the
    /// sibling's own Payment provably consumed it — under a hash that differs from the one
    /// we recorded (the F-03 codec/canonicalization divergence). It may already have paid
    /// the claimant, so the blocker must NOT be cleared (clearing would let the sibling be
    /// re-signed and double-paid). Quarantine for manual reconciliation.
    QuarantineDiverged,
}

/// Pure F-03 guard. The NotFound branch is gated on `ensure_xrp_replacement_sequence_safe`
/// exactly like the primary settle path (`settle_xrp_claim_with_tag`); previously the
/// sibling-reconcile path cleared the blocker on expiry WITHOUT a Sequence check, which
/// let a diverged-hash sibling be reset to `settlement = None` and re-paid a second time.
pub(crate) fn xrp_sibling_reconcile_decision(
    status: &crate::chains::xrp::xrp_rpc::XrpTxStatus,
    settlement: &crate::state::XrpSettlement,
    acct: &crate::chains::xrp::xrp_rpc::XrpAccountInfo,
) -> XrpSiblingReconcileDecision {
    use crate::chains::xrp::xrp_rpc::XrpTxStatus;
    match status {
        XrpTxStatus::Validated { .. } => XrpSiblingReconcileDecision::Paid,
        XrpTxStatus::Failed => XrpSiblingReconcileDecision::FailedFeeCharged,
        XrpTxStatus::NotFound => {
            if acct.ledger_index <= settlement.last_ledger_sequence {
                XrpSiblingReconcileDecision::StillInFlight
            } else if ensure_xrp_replacement_sequence_safe(settlement, acct).is_ok() {
                XrpSiblingReconcileDecision::ExpiredSafeToClear
            } else {
                XrpSiblingReconcileDecision::QuarantineDiverged
            }
        }
    }
}

// A second automatic payout must not clear a failed/expired sibling's tuple:
// that would make the next tick mistake the sibling for an unsigned first attempt.
fn xrp_sibling_reconcile_decision_for_origin(
    origin: XrpSettlementOrigin,
    status: &crate::chains::xrp::xrp_rpc::XrpTxStatus,
    settlement: &crate::state::XrpSettlement,
    acct: &crate::chains::xrp::xrp_rpc::XrpAccountInfo,
) -> XrpSiblingReconcileDecision {
    let decision = xrp_sibling_reconcile_decision(status, settlement, acct);
    if origin == XrpSettlementOrigin::AutomaticPool
        && matches!(decision, XrpSiblingReconcileDecision::FailedFeeCharged
            | XrpSiblingReconcileDecision::ExpiredSafeToClear)
    {
        XrpSiblingReconcileDecision::StillInFlight
    } else {
        decision
    }
}

pub(crate) fn tombstone_xrp_pending_deposit_if_unfunded_snapshot(
    s: &mut crate::state::State,
    vault_id: u64,
    expected: &crate::state::XrpPendingDeposit,
    acct: &crate::chains::xrp::xrp_rpc::XrpAccountInfo,
    now_ns: u64,
) -> Result<bool, ProtocolError> {
    if acct.exists {
        return Err(ProtocolError::GenericError(
            "XRP custody account is funded; confirm the deposit instead of cancelling.".to_string(),
        ));
    }
    match s.xrp_pending_deposits.get_mut(&vault_id) {
        Some(current) if current == expected => {
            current.cancelled_at_ns = Some(now_ns);
            Ok(true)
        }
        Some(_) | None => Ok(false),
    }
}

const XRP_PENDING_CLEANUP_MIN_AGE_NS: u64 = 10 * 60 * 1_000_000_000;

pub(crate) fn ensure_xrp_pending_cleanup_age(
    pending: &crate::state::XrpPendingDeposit,
    now_ns: u64,
) -> Result<(), ProtocolError> {
    let age_ns = now_ns.saturating_sub(pending.opened_at_ns);
    if age_ns < XRP_PENDING_CLEANUP_MIN_AGE_NS {
        return Err(ProtocolError::GenericError(
            "XRP pending deposit is too new to cancel; wait for the XRPL funding window to pass."
                .to_string(),
        ));
    }
    Ok(())
}

/// XRP-006: owner cancellation tombstones an unfunded open. The stable custody
/// binding remains so a late XRPL payment can still be confirmed or reopened.
pub async fn cancel_xrp_pending_open(vault_id: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal =
        GuardPrincipal::new(caller, &format!("cancel_xrp_pending_open_{}", vault_id))?;

    let pending = match read_state(|s| s.xrp_pending_deposits.get(&vault_id).cloned()) {
        Some(p) => p,
        None => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(
                "No pending XRP deposit for this vault.".to_string(),
            ));
        }
    };
    if pending.owner != caller {
        guard_principal.fail();
        return Err(ProtocolError::CallerNotOwner);
    }
    if let Err(e) = ensure_xrp_pending_cleanup_age(&pending, ic_cdk::api::time()) {
        guard_principal.fail();
        return Err(e);
    }

    let acct = match crate::chains::xrp::xrp_rpc::fetch_account_info(&pending.custody_address).await
    {
        Ok(a) => a,
        Err(e) => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(format!(
                "xrp account_info failed: {e}"
            )));
        }
    };

    let tombstoned = mutate_state(|s| {
        ensure_xrp_pending_cleanup_age(&pending, ic_cdk::api::time())?;
        tombstone_xrp_pending_deposit_if_unfunded_snapshot(
            s,
            vault_id,
            &pending,
            &acct,
            ic_cdk::api::time(),
        )
    })?;
    if !tombstoned {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "XRP pending deposit changed concurrently; refresh and retry.".to_string(),
        ));
    }

    guard_principal.complete();
    Ok(())
}

/// XRP-006: developer cleanup tombstones abandoned opens. The custody binding is
/// retained so a late or previously unseen deposit remains recoverable.
pub async fn sweep_xrp_pending_open(vault_id: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    if !read_state(|s| s.developer_principal == caller) {
        return Err(ProtocolError::GenericError(
            "Only the developer can sweep XRP pending opens.".to_string(),
        ));
    }
    let guard_principal =
        GuardPrincipal::new(caller, &format!("sweep_xrp_pending_open_{}", vault_id))?;

    let pending = match read_state(|s| s.xrp_pending_deposits.get(&vault_id).cloned()) {
        Some(p) => p,
        None => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(
                "No pending XRP deposit for this vault.".to_string(),
            ));
        }
    };
    if let Err(e) = ensure_xrp_pending_cleanup_age(&pending, ic_cdk::api::time()) {
        guard_principal.fail();
        return Err(e);
    }

    let acct = match crate::chains::xrp::xrp_rpc::fetch_account_info(&pending.custody_address).await
    {
        Ok(a) => a,
        Err(e) => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(format!(
                "xrp account_info failed: {e}"
            )));
        }
    };

    let tombstoned = mutate_state(|s| {
        ensure_xrp_pending_cleanup_age(&pending, ic_cdk::api::time())?;
        tombstone_xrp_pending_deposit_if_unfunded_snapshot(
            s,
            vault_id,
            &pending,
            &acct,
            ic_cdk::api::time(),
        )
    })?;
    if !tombstoned {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "XRP pending deposit changed concurrently; refresh and retry.".to_string(),
        ));
    }

    guard_principal.complete();
    Ok(())
}

/// P4: settle an XRP claim — sign + submit a `Payment` from the source vault's
/// custody address (re-derived from the claim) to `destination`, for
/// `claim.drops - fee` (the claimant bears the fee). Claimant-only. One in-flight
/// Payment per custody address (sequence serialization, keyed on the source vault
/// id). On success the claim is removed; returns the locally computed tx hash.
pub async fn settle_xrp_claim(claim_id: u64, destination: String) -> Result<String, ProtocolError> {
    settle_xrp_claim_with_tag(claim_id, destination, None).await
}

pub async fn settle_xrp_claim_with_tag(
    claim_id: u64,
    destination: String,
    destination_tag: Option<u32>,
) -> Result<String, ProtocolError> {
    settle_xrp_claim_as(
        ic_cdk::api::caller(),
        claim_id,
        destination,
        destination_tag,
    )
    .await
}

/// Settlement body with an explicit acting claimant. The claimant entry points
/// pass `ic_cdk::caller()`. The SP entry point uses the separate automatic
/// wrapper after validating the registered pool and acting claimant.
/// The per-claim guard is keyed by the acting claimant either way, so an SP
/// sweep and the depositor clicking settle serialize on the same custody lock
/// and the confirm-before-sign idempotency check below.
pub async fn settle_xrp_claim_as(
    caller: Principal,
    claim_id: u64,
    destination: String,
    destination_tag: Option<u32>,
) -> Result<String, ProtocolError> {
    settle_xrp_claim_with_origin(
        XrpSettlementOrigin::Claimant, caller, claim_id, destination, destination_tag,
    ).await
}

/// Registered-SP-only entry point validates its caller in main.rs, then passes
/// the acting claimant here. It can send once and confirm; it cannot re-sign.
pub async fn settle_xrp_claim_automatically_as(
    caller: Principal,
    claim_id: u64,
    destination: String,
    destination_tag: Option<u32>,
) -> Result<String, ProtocolError> {
    settle_xrp_claim_with_origin(
        XrpSettlementOrigin::AutomaticPool, caller, claim_id, destination, destination_tag,
    ).await
}

async fn settle_xrp_claim_with_origin(
    origin: XrpSettlementOrigin,
    caller: Principal,
    claim_id: u64,
    destination: String,
    destination_tag: Option<u32>,
) -> Result<String, ProtocolError> {
    require_xrp_production_key()?;
    let mut claim = match read_state(|s| s.xrp_claims.get(&claim_id).cloned()) {
        Some(c) => c,
        None => {
            return Err(ProtocolError::GenericError(
                "No such XRP claim (already settled or unknown).".to_string(),
            ))
        }
    };
    let mut replacement_destination = destination;
    let mut replacement_destination_tag = destination_tag;
    if claim.claimant != caller {
        return Err(ProtocolError::CallerNotOwner);
    }

    // F-03: a quarantined claim may already have been paid under a divergent hash.
    // Refuse to sign anything until an admin resolves it (admin_resolve_xrp_claim).
    if let Some(reason) = claim.quarantine_reason.clone() {
        return Err(ProtocolError::GenericError(format!(
            "XRP claim #{claim_id} is quarantined ({reason}); awaiting admin reconciliation."
        )));
    }

    let guard_principal = GuardPrincipal::new(caller, &format!("settle_xrp_claim_{}", claim_id))?;
    // Per-custody-address sequence serialization: custody_nonce == the source vault
    // id, so this per-vault lock prevents two concurrent Payments from one custody
    // address colliding on the XRPL Sequence.
    let _seq_guard = match VaultLiquidationGuard::new_for_claim_settlement(claim.custody_nonce) {
        Ok(g) => g,
        Err(e) => {
            guard_principal.fail();
            return Err(e);
        }
    };

    let path = crate::chains::xrp::ted25519::custody_derivation_path(
        crate::chains::xrp::XRP_CHAIN_ID,
        claim.custody_owner,
        claim.custody_nonce,
    );

    // Idempotency (anti double-pay): if a settlement Payment was already
    // signed+submitted for this claim, CONFIRM it before signing a new one. A submit
    // outcall can error AFTER rippled already broadcast the tx; without this check a
    // retry would read the bumped account Sequence and send a second distinct
    // Payment, paying the claimant twice out of the custody address.
    if let Some(prev) = claim.settlement.clone() {
        match crate::chains::xrp::xrp_rpc::fetch_tx_status(&prev.tx_hash).await {
            Ok(status) if hold_automatic_xrp_replacement(origin, &status) => {
                // Keep the claim, fee accounting and original hash/sequence intact.
                // A claimant can explicitly retry through the existing manual route.
                guard_principal.fail();
                return Err(ProtocolError::GenericError(format!(
                    "Automatic XRP settlement for claim #{claim_id} is held after a prior attempt; claimant recovery is required before another signature."
                )));
            }
            Ok(crate::chains::xrp::xrp_rpc::XrpTxStatus::Validated { .. }) => {
                // Already paid on-chain — finalize by removing the claim.
                mutate_state(|s| {
                    s.xrp_claims.remove(&claim_id);
                });
                guard_principal.complete();
                return Ok(prev.tx_hash);
            }
            Ok(crate::chains::xrp::xrp_rpc::XrpTxStatus::NotFound) => {
                // Not validated yet. Only sign a fresh tx if the prior one can NEVER
                // apply anymore (its LastLedgerSequence has passed); otherwise it may
                // still land, so refuse to sign a second one.
                let addr =
                    match crate::chains::xrp::ted25519::derive_xrp_address(path.clone()).await {
                        Ok((_pk, addr)) => addr,
                        Err(e) => {
                            guard_principal.fail();
                            return Err(ProtocolError::GenericError(format!(
                                "xrp derive failed: {e}"
                            )));
                        }
                    };
                let acct = match crate::chains::xrp::xrp_rpc::fetch_account_info(&addr).await {
                    Ok(a) => a,
                    Err(e) => {
                        guard_principal.fail();
                        return Err(ProtocolError::GenericError(format!(
                            "xrp account_info failed: {e}"
                        )));
                    }
                };
                if acct.ledger_index <= prev.last_ledger_sequence {
                    guard_principal.fail();
                    return Err(ProtocolError::GenericError(
                        "XRP settlement already in flight; retry once it confirms or expires."
                            .to_string(),
                    ));
                }
                if let Err(e) = ensure_xrp_replacement_sequence_safe(&prev, &acct) {
                    // F-03: the prior Payment's source Sequence was consumed (under some
                    // hash) yet our recorded tx_hash is NotFound on-ledger — a divergence.
                    // Durably quarantine so future settles short-circuit, then fail closed.
                    let reason = format!(
                        "settlement diverged: {:?} (tx_hash {} NotFound on-ledger)",
                        e, prev.tx_hash
                    );
                    mutate_state(|s| {
                        quarantine_xrp_claim_snapshot(s, claim_id, &reason);
                    });
                    guard_principal.fail();
                    return Err(e);
                }
                if replacement_destination.trim().is_empty() {
                    replacement_destination = match prev.destination.clone() {
                        Some(dest) => dest,
                        None => {
                            guard_principal.fail();
                            return Err(ProtocolError::GenericError(
                                "XRP settlement replacement requires a destination address."
                                    .to_string(),
                            ));
                        }
                    };
                }
                if replacement_destination_tag.is_none() {
                    replacement_destination_tag = prev.destination_tag;
                }
                // Expired and never applied -> safe to sign a fresh settlement.
            }
            Ok(crate::chains::xrp::xrp_rpc::XrpTxStatus::Failed) => {
                // Validated but failed -> funds did not move, but XRPL still
                // consumed the source-account fee. Charge it to this claim once,
                // clear the failed settlement, and allow a replacement.
                let fee = crate::chains::xrp::adapter::XRP_FEE_DROPS;
                claim.drops = claim.drops.saturating_sub(fee);
                mutate_state(|s| {
                    if let Some(c) = s.xrp_claims.get_mut(&claim_id) {
                        if c.settlement
                            .as_ref()
                            .map(|settlement| settlement.tx_hash == prev.tx_hash)
                            .unwrap_or(false)
                        {
                            c.drops = claim.drops;
                            c.settlement = None;
                        }
                    }
                });
                if replacement_destination.trim().is_empty() {
                    replacement_destination = prev.destination.clone().unwrap_or_default();
                }
                if replacement_destination_tag.is_none() {
                    replacement_destination_tag = prev.destination_tag;
                }
            }
            Err(e) => {
                guard_principal.fail();
                return Err(ProtocolError::GenericError(format!(
                    "xrp tx status failed: {e}"
                )));
            }
        }
    }

    // Sign a fresh settlement Payment (claimant bears the XRPL fee).
    let send_drops =
        match xrp_claim_send_amount(claim.drops, crate::chains::xrp::adapter::XRP_FEE_DROPS) {
            Ok(n) => n,
            Err(e) => {
                guard_principal.fail();
                return Err(e);
            }
        };

    let (source_address, acct) =
        match crate::chains::xrp::ted25519::derive_xrp_address(path.clone()).await {
            Ok((_pk, addr)) => match crate::chains::xrp::xrp_rpc::fetch_account_info(&addr).await {
                Ok(a) => (addr, a),
                Err(e) => {
                    guard_principal.fail();
                    return Err(ProtocolError::GenericError(format!(
                        "xrp account_info failed: {e}"
                    )));
                }
            },
            Err(e) => {
                guard_principal.fail();
                return Err(ProtocolError::GenericError(format!(
                    "xrp derive failed: {e}"
                )));
            }
        };
    let reserve = match crate::chains::xrp::xrp_rpc::fetch_reserve_base().await {
        Ok(r) => r,
        Err(e) => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(format!(
                "xrp server_state failed: {e}"
            )));
        }
    };
    let blocking_other_claim = match reconcile_xrp_other_inflight_claims(
        origin,
        claim_id,
        claim.custody_owner,
        claim.custody_nonce,
        &acct,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => {
            guard_principal.fail();
            return Err(e);
        }
    };
    if let Some(other_claim_id) = blocking_other_claim {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(format!(
            "XRP settlement for claim #{other_claim_id} is already in flight for this custody address; confirm it before settling another claim."
        )));
    }
    let unresolved_claim_drops = match read_state(|s| {
        xrp_unresolved_claim_drops_for_custody(s, claim.custody_owner, claim.custody_nonce)
    }) {
        Ok(drops) => drops,
        Err(e) => {
            guard_principal.fail();
            return Err(e);
        }
    };
    if let Err(e) = ensure_xrp_claim_aggregate_solvency(&acct, reserve, unresolved_claim_drops) {
        log!(
            INFO,
            "[settle_xrp_claim] aggregate solvency rejected claim #{} from {}: {:?}",
            claim_id,
            source_address,
            e
        );
        guard_principal.fail();
        return Err(e);
    }

    let adapter = crate::chains::xrp::adapter::XrpAdapter::new(crate::chains::xrp::XRP_CHAIN_ID);
    let live_claim = read_state(|s| s.xrp_claims.get(&claim_id).cloned())
        .ok_or_else(|| ProtocolError::GenericError("XRP claim disappeared before signing".to_string()))?;
    let payment = match dispatch_xrp_claim_signature_with(origin, &live_claim, || async {
        adapter.sign_xrp_payment_from(
            path,
            &replacement_destination,
            send_drops as u128,
            replacement_destination_tag,
        )
        .await
        .map_err(|e| ProtocolError::GenericError(format!("xrp claim sign failed: {e:?}")))
    }).await {
        Ok(v) => v,
        Err(e) => {
            guard_principal.fail();
            return Err(e);
        }
    };
    let signed = payment.signed;

    // Record the in-flight settlement BEFORE submitting, so a submit whose outcall
    // errors after rippled broadcast is reconciled on the next settle (confirm) call
    // rather than double-paid.
    mutate_state(|s| {
        if let Some(c) = s.xrp_claims.get_mut(&claim_id) {
            c.settlement = Some(crate::state::XrpSettlement {
                tx_hash: signed.tx_hash.clone(),
                last_ledger_sequence: payment.last_ledger_sequence,
                source_sequence: Some(payment.source_sequence),
                destination: Some(replacement_destination.clone()),
                destination_tag: replacement_destination_tag,
            });
        }
    });

    if let Err(e) =
        crate::chains::xrp::xrp_rpc::submit_blob(&hex::encode_upper(&signed.raw_tx)).await
    {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(format!(
            "xrp claim submit failed (call settle again to confirm or retry): {e}"
        )));
    }

    // Submitted. The claim is removed only once the tx is confirmed Validated on a
    // later settle call; until then it keeps `settlement` set so a retry confirms
    // instead of re-paying. Return the locally computed hash.
    guard_principal.complete();
    Ok(signed.tx_hash)
}

#[cfg(test)]
mod xrp_p4_tests {
    use super::*;

    fn claim(
        claimant: Principal,
        custody_owner: Principal,
        custody_nonce: u64,
        drops: u64,
    ) -> crate::state::XrpClaim {
        crate::state::XrpClaim {
            claimant,
            drops,
            custody_owner,
            custody_nonce,
            created_at_ns: 0,
            settlement: None,
            quarantine_reason: None,
        }
    }

    fn settlement(tx_hash: &str) -> crate::state::XrpSettlement {
        crate::state::XrpSettlement {
            tx_hash: tx_hash.to_string(),
            last_ledger_sequence: 9_000_000,
            source_sequence: Some(41),
            destination: Some("rHb9CJAWyB4rj91VRWn96DkukG4bwdtyTh".to_string()),
            destination_tag: None,
        }
    }

    #[test]
    fn automatic_xrp_repeated_failed_or_missing_observations_never_rearm_signing() {
        use crate::chains::xrp::xrp_rpc::XrpTxStatus;
        use std::cell::Cell;
        let claimant = Principal::from_slice(&[0x11; 16]);
        let owner = Principal::from_slice(&[0xaa; 16]);
        for status in [XrpTxStatus::Failed, XrpTxStatus::NotFound] {
            let signatures = Cell::new(0);
            let mut state = crate::state::State::default();
            state.xrp_claims.insert(7, claim(claimant, owner, 191, 94_300));
            // The same production dispatch boundary admits an unsigned first
            // payment. The result stands in for a paid signer's saved tuple.
            let signed = futures::executor::block_on(dispatch_xrp_claim_signature_with(
                XrpSettlementOrigin::AutomaticPool, state.xrp_claims.get(&7).unwrap(), || async {
                    signatures.set(signatures.get() + 1);
                    Ok(settlement("FIRST"))
                },
            )).unwrap();
            state.xrp_claims.get_mut(&7).unwrap().settlement = Some(signed);
            let before = state.xrp_claims.clone();

            // Use the production upgrade codec: an upgrade/restart must not
            // erase the attempt and purchase a new signature on the next tick.
            let mut bytes = Vec::new();
            ciborium::ser::into_writer(&state, &mut bytes).unwrap();
            state = crate::storage::decode_state_body(&bytes).unwrap();
            for _ in 0..144 { // a full day of ten-minute ticks over one retained attempt
                assert!(hold_automatic_xrp_replacement(XrpSettlementOrigin::AutomaticPool, &status));
                // Even an accidental fall-through to the signer is bounded.
                let result = futures::executor::block_on(dispatch_xrp_claim_signature_with(
                    XrpSettlementOrigin::AutomaticPool, state.xrp_claims.get(&7).unwrap(), || async {
                        signatures.set(signatures.get() + 1);
                        Ok(settlement("UNEXPECTED"))
                    },
                ));
                assert!(result.is_err());
            }
            assert_eq!(signatures.get(), 1);
            assert_eq!(state.xrp_claims, before);
            assert_eq!(xrp_unresolved_claim_drops_for_custody(&state, owner, 191).unwrap(), 94_300);
            assert!(!hold_automatic_xrp_replacement(XrpSettlementOrigin::Claimant, &status));

            // Explicit manual recovery keeps existing fee treatment: only a
            // validated failed payment charges its fee, once for this tuple.
            if matches!(status, XrpTxStatus::Failed) {
                assert!(reconcile_xrp_settlement_snapshot(&mut state, 7, "FIRST", XrpSettlementReconciliation::FailedFeeCharged));
                assert!(!reconcile_xrp_settlement_snapshot(&mut state, 7, "FIRST", XrpSettlementReconciliation::FailedFeeCharged));
                assert_eq!(state.xrp_claims[&7].drops, 94_280);
            }
            futures::executor::block_on(dispatch_xrp_claim_signature_with(
                XrpSettlementOrigin::Claimant, state.xrp_claims.get(&7).unwrap(), || async {
                    signatures.set(signatures.get() + 1);
                    Ok(())
                },
            )).unwrap();
            assert_eq!(signatures.get(), 2);
        }
    }

    #[test]
    fn automatic_xrp_success_still_reconciles_without_replacement_signing() {
        let status = crate::chains::xrp::xrp_rpc::XrpTxStatus::Validated {
            ledger_index: 9_000_010, delivered_drops: 999_980,
        };
        assert!(!hold_automatic_xrp_replacement(XrpSettlementOrigin::AutomaticPool, &status));
        let acct = crate::chains::xrp::xrp_rpc::XrpAccountInfo {
            exists: true, sequence: 42, balance_drops: 10_000_000, ledger_index: 9_000_100,
        };
        assert_eq!(xrp_sibling_reconcile_decision_for_origin(
            XrpSettlementOrigin::AutomaticPool, &status, &settlement("PAID"), &acct,
        ), XrpSiblingReconcileDecision::Paid);
    }

    #[test]
    fn automatic_xrp_sibling_reconciliation_cannot_rearm_a_failed_or_expired_claim() {
        use crate::chains::xrp::xrp_rpc::XrpTxStatus;
        let saved = settlement("SIBLING");
        let acct = crate::chains::xrp::xrp_rpc::XrpAccountInfo {
            exists: true, sequence: 41, balance_drops: 10_000_000, ledger_index: 9_000_100,
        };
        for status in [XrpTxStatus::Failed, XrpTxStatus::NotFound] {
            assert_eq!(xrp_sibling_reconcile_decision_for_origin(
                XrpSettlementOrigin::AutomaticPool, &status, &saved, &acct,
            ), XrpSiblingReconcileDecision::StillInFlight);
        }
        assert_eq!(xrp_sibling_reconcile_decision_for_origin(
            XrpSettlementOrigin::Claimant, &XrpTxStatus::Failed, &saved, &acct,
        ), XrpSiblingReconcileDecision::FailedFeeCharged);
        assert_eq!(xrp_sibling_reconcile_decision_for_origin(
            XrpSettlementOrigin::Claimant, &XrpTxStatus::NotFound, &saved, &acct,
        ), XrpSiblingReconcileDecision::ExpiredSafeToClear);
        let advanced = crate::chains::xrp::xrp_rpc::XrpAccountInfo { sequence: 42, ..acct };
        assert_eq!(xrp_sibling_reconcile_decision_for_origin(
            XrpSettlementOrigin::AutomaticPool, &XrpTxStatus::NotFound, &saved, &advanced,
        ), XrpSiblingReconcileDecision::QuarantineDiverged);
    }

    #[test]
    fn claim_send_amount_subtracts_fee() {
        assert_eq!(xrp_claim_send_amount(1_000_000, 20).unwrap(), 999_980);
    }

    #[test]
    fn claim_send_amount_rejects_at_or_below_fee() {
        assert!(matches!(
            xrp_claim_send_amount(20, 20),
            Err(ProtocolError::AmountTooLow { .. })
        ));
        assert!(matches!(
            xrp_claim_send_amount(5, 20),
            Err(ProtocolError::AmountTooLow { .. })
        ));
    }

    #[test]
    fn record_xrp_claim_allocates_incrementing_ids() {
        let mut s = crate::state::State::default();
        let owner = Principal::from_slice(&[0xaa; 16]);
        let liq = Principal::from_slice(&[0xbb; 16]);
        let id0 = record_xrp_claim(&mut s, liq, owner, 7, 4_000_000, 100);
        let id1 = record_xrp_claim(&mut s, owner, owner, 8, 1_000_000, 200);
        assert_eq!(id0, 0);
        assert_eq!(id1, 1);
        assert_eq!(s.next_xrp_claim_id, 2);
        let c0 = s.xrp_claims.get(&id0).unwrap();
        assert_eq!(c0.claimant, liq);
        assert_eq!(c0.custody_owner, owner);
        assert_eq!(c0.custody_nonce, 7);
        assert_eq!(c0.drops, 4_000_000);
    }

    #[test]
    fn sp_xrp_claim_status_requires_registered_pool() {
        let mut s = crate::state::State::default();
        let sp = Principal::from_slice(&[0x5a; 16]);
        let claimant = Principal::from_slice(&[0x11; 16]);
        let owner = Principal::from_slice(&[0xaa; 16]);
        s.stability_pool_canister = Some(sp);
        s.xrp_claims.insert(7, claim(claimant, owner, 1, 2_000_000));

        let err = stability_pool_xrp_claim_outstanding_in_state(
            &s,
            Principal::from_slice(&[0xee; 16]),
            7,
            claimant,
        )
        .unwrap_err();
        assert!(matches!(err, ProtocolError::GenericError(_)));
    }

    #[test]
    fn sp_xrp_claim_status_reports_matching_claim_only() {
        let mut s = crate::state::State::default();
        let sp = Principal::from_slice(&[0x5a; 16]);
        let claimant = Principal::from_slice(&[0x11; 16]);
        let other_claimant = Principal::from_slice(&[0x22; 16]);
        let owner = Principal::from_slice(&[0xaa; 16]);
        s.stability_pool_canister = Some(sp);
        s.xrp_claims.insert(7, claim(claimant, owner, 1, 2_000_000));

        assert_eq!(
            stability_pool_xrp_claim_outstanding_in_state(&s, sp, 7, claimant).unwrap(),
            true
        );
        assert_eq!(
            stability_pool_xrp_claim_outstanding_in_state(&s, sp, 8, claimant).unwrap(),
            false
        );
        assert!(stability_pool_xrp_claim_outstanding_in_state(&s, sp, 7, other_claimant).is_err());
    }

    #[test]
    fn native_xrp_withdraw_and_close_policy_preserves_custody_vault() {
        assert_eq!(
            withdraw_close_completion_policy(true),
            WithdrawCloseCompletionPolicy::KeepNativeXrpVaultOpen
        );
        assert_eq!(
            withdraw_close_completion_policy(false),
            WithdrawCloseCompletionPolicy::CloseVault
        );
    }

    #[test]
    fn unresolved_claim_drops_aggregates_only_same_custody_address() {
        let mut s = crate::state::State::default();
        let claimant = Principal::from_slice(&[0x11; 16]);
        let owner = Principal::from_slice(&[0xaa; 16]);
        let other_owner = Principal::from_slice(&[0xbb; 16]);
        s.xrp_claims.insert(0, claim(claimant, owner, 7, 2_000_000));
        s.xrp_claims.insert(1, claim(claimant, owner, 7, 3_000_000));
        s.xrp_claims.insert(2, claim(claimant, owner, 8, 5_000_000));
        s.xrp_claims
            .insert(3, claim(claimant, other_owner, 7, 7_000_000));

        assert_eq!(
            xrp_unresolved_claim_drops_for_custody(&s, owner, 7).unwrap(),
            5_000_000
        );
    }

    #[test]
    fn inflight_claims_for_custody_detects_same_custody_only() {
        let mut s = crate::state::State::default();
        let claimant = Principal::from_slice(&[0x11; 16]);
        let owner = Principal::from_slice(&[0xaa; 16]);
        let other_owner = Principal::from_slice(&[0xbb; 16]);
        s.xrp_claims.insert(0, claim(claimant, owner, 7, 2_000_000));
        s.xrp_claims.insert(1, {
            let mut c = claim(claimant, owner, 7, 3_000_000);
            c.settlement = Some(settlement("ABC"));
            c
        });
        s.xrp_claims.insert(2, {
            let mut c = claim(claimant, other_owner, 7, 5_000_000);
            c.settlement = Some(crate::state::XrpSettlement {
                tx_hash: "DEF".to_string(),
                last_ledger_sequence: 9_000_000,
                source_sequence: Some(12),
                destination: Some("rLUEXYuLiQptky37CqLcm9USQpPiz5rkpD".to_string()),
                destination_tag: Some(99),
            });
            c
        });

        assert_eq!(
            xrp_inflight_claims_for_custody(&s, 0, owner, 7)
                .into_iter()
                .map(|(id, _)| id)
                .collect::<Vec<_>>(),
            vec![1]
        );
        assert!(xrp_inflight_claims_for_custody(&s, 1, owner, 7).is_empty());
        assert!(xrp_inflight_claims_for_custody(&s, 0, owner, 8).is_empty());
    }

    #[test]
    fn inflight_claims_for_custody_returns_settlement_snapshots() {
        let mut s = crate::state::State::default();
        let claimant = Principal::from_slice(&[0x11; 16]);
        let owner = Principal::from_slice(&[0xaa; 16]);
        s.xrp_claims.insert(0, claim(claimant, owner, 7, 2_000_000));
        s.xrp_claims.insert(1, {
            let mut c = claim(claimant, owner, 7, 3_000_000);
            c.settlement = Some(settlement("ABC"));
            c
        });

        let in_flight = xrp_inflight_claims_for_custody(&s, 0, owner, 7);

        assert_eq!(in_flight.len(), 1);
        assert_eq!(in_flight[0].0, 1);
        assert_eq!(in_flight[0].1.tx_hash, "ABC");
    }

    #[test]
    fn reconcile_paid_settlement_removes_claim_only_for_matching_hash() {
        let mut s = crate::state::State::default();
        let claimant = Principal::from_slice(&[0x11; 16]);
        let owner = Principal::from_slice(&[0xaa; 16]);
        let mut c = claim(claimant, owner, 7, 3_000_000);
        c.settlement = Some(settlement("ABC"));
        s.xrp_claims.insert(1, c);

        assert!(!reconcile_xrp_settlement_snapshot(
            &mut s,
            1,
            "DEF",
            XrpSettlementReconciliation::Paid,
        ));
        assert!(s.xrp_claims.contains_key(&1));
        assert!(reconcile_xrp_settlement_snapshot(
            &mut s,
            1,
            "ABC",
            XrpSettlementReconciliation::Paid,
        ));
        assert!(!s.xrp_claims.contains_key(&1));
    }

    #[test]
    fn reconcile_failed_settlement_charges_fee_once_and_clears_blocker() {
        let mut s = crate::state::State::default();
        let claimant = Principal::from_slice(&[0x11; 16]);
        let owner = Principal::from_slice(&[0xaa; 16]);
        let mut c = claim(claimant, owner, 7, 3_000_000);
        c.settlement = Some(settlement("ABC"));
        s.xrp_claims.insert(1, c);

        assert!(reconcile_xrp_settlement_snapshot(
            &mut s,
            1,
            "ABC",
            XrpSettlementReconciliation::FailedFeeCharged,
        ));
        let claim = s.xrp_claims.get(&1).unwrap();
        assert_eq!(
            claim.drops,
            3_000_000 - crate::chains::xrp::adapter::XRP_FEE_DROPS
        );
        assert!(claim.settlement.is_none());
    }

    #[test]
    fn reconcile_expired_not_found_clears_blocker_without_charging_fee() {
        let mut s = crate::state::State::default();
        let claimant = Principal::from_slice(&[0x11; 16]);
        let owner = Principal::from_slice(&[0xaa; 16]);
        let mut c = claim(claimant, owner, 7, 3_000_000);
        c.settlement = Some(settlement("ABC"));
        s.xrp_claims.insert(1, c);

        assert!(reconcile_xrp_settlement_snapshot(
            &mut s,
            1,
            "ABC",
            XrpSettlementReconciliation::ExpiredNotFound,
        ));
        let claim = s.xrp_claims.get(&1).unwrap();
        assert_eq!(claim.drops, 3_000_000);
        assert!(claim.settlement.is_none());
    }

    #[test]
    fn aggregate_solvency_rejects_balance_that_only_covers_current_claim() {
        let acct = crate::chains::xrp::xrp_rpc::XrpAccountInfo {
            exists: true,
            sequence: 41,
            balance_drops: 4_000_020,
            ledger_index: 9_000_000,
        };

        assert!(matches!(
            ensure_xrp_claim_aggregate_solvency(&acct, 1_000_000, 5_000_000),
            Err(ProtocolError::GenericError(_))
        ));
    }

    #[test]
    fn aggregate_solvency_accepts_exact_balance_for_all_unresolved_claims() {
        let acct = crate::chains::xrp::xrp_rpc::XrpAccountInfo {
            exists: true,
            sequence: 41,
            balance_drops: 6_000_000,
            ledger_index: 9_000_000,
        };

        assert!(ensure_xrp_claim_aggregate_solvency(&acct, 1_000_000, 5_000_000).is_ok());
    }

    #[test]
    fn replacement_rejects_missing_prior_source_sequence() {
        let prev = crate::state::XrpSettlement {
            tx_hash: "ABC".to_string(),
            last_ledger_sequence: 9_000_000,
            source_sequence: None,
            destination: Some("rHb9CJAWyB4rj91VRWn96DkukG4bwdtyTh".to_string()),
            destination_tag: None,
        };
        let acct = crate::chains::xrp::xrp_rpc::XrpAccountInfo {
            exists: true,
            sequence: 41,
            balance_drops: 10_000_000,
            ledger_index: 9_000_100,
        };

        assert!(matches!(
            ensure_xrp_replacement_sequence_safe(&prev, &acct),
            Err(ProtocolError::GenericError(_))
        ));
    }

    #[test]
    fn replacement_rejects_when_live_sequence_advanced_past_prior_source_sequence() {
        let prev = crate::state::XrpSettlement {
            tx_hash: "ABC".to_string(),
            last_ledger_sequence: 9_000_000,
            source_sequence: Some(41),
            destination: Some("rHb9CJAWyB4rj91VRWn96DkukG4bwdtyTh".to_string()),
            destination_tag: None,
        };
        let acct = crate::chains::xrp::xrp_rpc::XrpAccountInfo {
            exists: true,
            sequence: 42,
            balance_drops: 10_000_000,
            ledger_index: 9_000_100,
        };

        assert!(matches!(
            ensure_xrp_replacement_sequence_safe(&prev, &acct),
            Err(ProtocolError::GenericError(_))
        ));
    }

    #[test]
    fn replacement_allows_same_live_sequence_after_expiry() {
        let prev = crate::state::XrpSettlement {
            tx_hash: "ABC".to_string(),
            last_ledger_sequence: 9_000_000,
            source_sequence: Some(41),
            destination: Some("rHb9CJAWyB4rj91VRWn96DkukG4bwdtyTh".to_string()),
            destination_tag: None,
        };
        let acct = crate::chains::xrp::xrp_rpc::XrpAccountInfo {
            exists: true,
            sequence: 41,
            balance_drops: 10_000_000,
            ledger_index: 9_000_100,
        };

        assert!(ensure_xrp_replacement_sequence_safe(&prev, &acct).is_ok());
    }

    #[test]
    fn settle_xrp_claim_with_tag_is_exposed_at_vault_level() {
        let _ = settle_xrp_claim_with_tag;
    }

    // ── F-03 sibling-reconcile divergence guard ──────────────────────────────
    //
    // `reconcile_xrp_other_inflight_claims` clears an expired, NotFound-by-local-hash
    // SIBLING settlement to `None` so the current claim can proceed. Before the guard,
    // that clear ran unconditionally on expiry (see `reconcile_expired_not_found_clears_
    // blocker_without_charging_fee`, which still encodes the pure snapshot behavior). The
    // primary settle path already refuses to re-sign once the custody Sequence advances
    // (`replacement_rejects_when_live_sequence_advanced_past_prior_source_sequence`); the
    // sibling path did not. These tests pin the now-symmetric decision.

    fn sibling_acct(
        sequence: u32,
        ledger_index: u32,
    ) -> crate::chains::xrp::xrp_rpc::XrpAccountInfo {
        crate::chains::xrp::xrp_rpc::XrpAccountInfo {
            exists: true,
            sequence,
            balance_drops: 100_000_000,
            ledger_index,
        }
    }

    #[test]
    fn sibling_reconcile_validated_is_paid() {
        let st = settlement("SIB"); // last_ledger_sequence = 9_000_000
        let acct = sibling_acct(41, 9_000_100);
        let status = crate::chains::xrp::xrp_rpc::XrpTxStatus::Validated {
            ledger_index: 9_000_050,
            delivered_drops: 1_000_000,
        };
        assert_eq!(
            xrp_sibling_reconcile_decision(&status, &st, &acct),
            XrpSiblingReconcileDecision::Paid
        );
    }

    #[test]
    fn sibling_reconcile_failed_charges_fee() {
        let st = settlement("SIB");
        let acct = sibling_acct(41, 9_000_100);
        let status = crate::chains::xrp::xrp_rpc::XrpTxStatus::Failed;
        assert_eq!(
            xrp_sibling_reconcile_decision(&status, &st, &acct),
            XrpSiblingReconcileDecision::FailedFeeCharged
        );
    }

    #[test]
    fn sibling_reconcile_notfound_unexpired_is_still_in_flight() {
        let st = settlement("SIB"); // last_ledger_sequence = 9_000_000
        let acct = sibling_acct(41, 9_000_000); // ledger_index == LLS -> not yet expired
        let status = crate::chains::xrp::xrp_rpc::XrpTxStatus::NotFound;
        assert_eq!(
            xrp_sibling_reconcile_decision(&status, &st, &acct),
            XrpSiblingReconcileDecision::StillInFlight
        );
    }

    #[test]
    fn sibling_reconcile_expired_sequence_unchanged_is_safe_to_clear() {
        let st = settlement("SIB"); // source_sequence = Some(41)
        let acct = sibling_acct(41, 9_000_100); // expired, sequence UNCHANGED -> never applied
        let status = crate::chains::xrp::xrp_rpc::XrpTxStatus::NotFound;
        assert_eq!(
            xrp_sibling_reconcile_decision(&status, &st, &acct),
            XrpSiblingReconcileDecision::ExpiredSafeToClear
        );
    }

    /// THE F-03 sibling double-pay guard. A sibling whose tx is NotFound by our local
    /// hash but whose custody Sequence ADVANCED (its Payment consumed the sequence under a
    /// diverged hash) must be QUARANTINED, not cleared. Pre-fix this case cleared the
    /// blocker, after which the sibling was treated as fresh, re-signed, and double-paid.
    #[test]
    fn sibling_reconcile_expired_sequence_advanced_quarantines_diverged() {
        let st = settlement("SIB"); // source_sequence = Some(41)
        let acct = sibling_acct(42, 9_000_100); // expired, sequence ADVANCED past source
        let status = crate::chains::xrp::xrp_rpc::XrpTxStatus::NotFound;
        assert_eq!(
            xrp_sibling_reconcile_decision(&status, &st, &acct),
            XrpSiblingReconcileDecision::QuarantineDiverged
        );
    }

    #[test]
    fn sibling_reconcile_legacy_no_source_sequence_quarantines() {
        let mut st = settlement("SIB");
        st.source_sequence = None; // legacy settlement cannot prove its sequence -> never clear
        let acct = sibling_acct(41, 9_000_100);
        let status = crate::chains::xrp::xrp_rpc::XrpTxStatus::NotFound;
        assert_eq!(
            xrp_sibling_reconcile_decision(&status, &st, &acct),
            XrpSiblingReconcileDecision::QuarantineDiverged
        );
    }

    // ── F-03 quarantine set + admin resolve ──────────────────────────────────

    #[test]
    fn quarantine_snapshot_sets_reason_idempotently() {
        let mut s = crate::state::State::default();
        let claimant = Principal::from_slice(&[0x11; 16]);
        let owner = Principal::from_slice(&[0xaa; 16]);
        s.xrp_claims.insert(7, claim(claimant, owner, 7, 2_000_000));

        assert!(quarantine_xrp_claim_snapshot(&mut s, 7, "first reason"));
        assert_eq!(
            s.xrp_claims.get(&7).unwrap().quarantine_reason.as_deref(),
            Some("first reason")
        );
        // Idempotent: a second detection keeps the first (most precise) reason.
        assert!(quarantine_xrp_claim_snapshot(&mut s, 7, "second reason"));
        assert_eq!(
            s.xrp_claims.get(&7).unwrap().quarantine_reason.as_deref(),
            Some("first reason")
        );
    }

    #[test]
    fn quarantine_snapshot_missing_claim_is_noop_false() {
        let mut s = crate::state::State::default();
        assert!(!quarantine_xrp_claim_snapshot(&mut s, 999, "x"));
    }

    #[test]
    fn resolve_confirm_paid_removes_quarantined_claim() {
        let mut s = crate::state::State::default();
        let claimant = Principal::from_slice(&[0x11; 16]);
        let owner = Principal::from_slice(&[0xaa; 16]);
        let mut c = claim(claimant, owner, 7, 2_000_000);
        c.settlement = Some(settlement("ABC"));
        c.quarantine_reason = Some("diverged".to_string());
        s.xrp_claims.insert(7, c);

        assert!(resolve_quarantined_xrp_claim_snapshot(&mut s, 7, true).is_ok());
        assert!(!s.xrp_claims.contains_key(&7));
    }

    #[test]
    fn resolve_release_for_retry_clears_quarantine_and_settlement() {
        let mut s = crate::state::State::default();
        let claimant = Principal::from_slice(&[0x11; 16]);
        let owner = Principal::from_slice(&[0xaa; 16]);
        let mut c = claim(claimant, owner, 7, 2_000_000);
        c.settlement = Some(settlement("ABC"));
        c.quarantine_reason = Some("diverged".to_string());
        s.xrp_claims.insert(7, c);

        assert!(resolve_quarantined_xrp_claim_snapshot(&mut s, 7, false).is_ok());
        let c = s.xrp_claims.get(&7).unwrap();
        assert!(c.quarantine_reason.is_none());
        assert!(c.settlement.is_none());
        assert_eq!(c.drops, 2_000_000); // claim preserved for a clean retry
    }

    #[test]
    fn resolve_refuses_healthy_claim() {
        let mut s = crate::state::State::default();
        let claimant = Principal::from_slice(&[0x11; 16]);
        let owner = Principal::from_slice(&[0xaa; 16]);
        s.xrp_claims.insert(7, claim(claimant, owner, 7, 2_000_000)); // not quarantined

        assert!(matches!(
            resolve_quarantined_xrp_claim_snapshot(&mut s, 7, true),
            Err(ProtocolError::GenericError(_))
        ));
        // The healthy claim is untouched (not dropped).
        assert!(s.xrp_claims.contains_key(&7));
    }

    #[test]
    fn resolve_missing_claim_errors() {
        let mut s = crate::state::State::default();
        assert!(matches!(
            resolve_quarantined_xrp_claim_snapshot(&mut s, 404, true),
            Err(ProtocolError::GenericError(_))
        ));
    }
}

#[cfg(test)]
mod xrp_p3_tests {
    use super::*;

    fn pending(owner: Principal, custody_address: &str) -> crate::state::XrpPendingDeposit {
        crate::state::XrpPendingDeposit {
            owner,
            custody_address: custody_address.to_string(),
            derivation_nonce: 7,
            opened_at_ns: 123,
            reserve_base_drops: 1_000_000,
            cancelled_at_ns: None,
        }
    }

    #[test]
    fn credit_nets_the_base_reserve() {
        // 5 XRP balance, 1 XRP reserve -> 4 XRP (drops) credited.
        assert_eq!(
            xrp_credit_amount(5_000_000, 1_000_000, 0).unwrap(),
            4_000_000
        );
    }

    #[test]
    fn credit_rejects_balance_at_or_below_reserve() {
        assert!(matches!(
            xrp_credit_amount(900_000, 1_000_000, 0),
            Err(ProtocolError::AmountTooLow { .. })
        ));
        assert!(matches!(
            xrp_credit_amount(1_000_000, 1_000_000, 0),
            Err(ProtocolError::AmountTooLow { .. })
        ));
    }

    #[test]
    fn pending_open_admission_reserves_global_capacity_before_await() {
        let first = Principal::from_slice(&[0x41; 16]);
        let second = Principal::from_slice(&[0x42; 16]);
        let mut s = crate::state::State::default();

        assert!(reserve_xrp_open_slot(&mut s, first, 100).is_err());
        s.xrp_open_permits.insert(first);
        let id = reserve_xrp_open_slot(&mut s, first, 100).unwrap();
        assert!(s.xrp_pending_open_reservations.contains_key(&id));
        assert!(reserve_xrp_open_slot(&mut s, first, 101).is_err());

        // Reservations count against the same bounded capacity as funded and
        // unfunded pending deposits, even before threshold derivation returns.
        for i in 0..(MAX_XRP_PENDING_GLOBAL - 1) {
            let owner = Principal::from_slice(&(i as u32).to_be_bytes());
            s.xrp_open_permits.insert(owner);
            reserve_xrp_open_slot(&mut s, owner, 100).expect("available global slot");
        }
        assert_eq!(
            s.xrp_pending_open_reservations.len(),
            MAX_XRP_PENDING_GLOBAL
        );
        assert!(reserve_xrp_open_slot(&mut s, second, 100).is_err());
    }

    #[test]
    fn pending_open_admission_expires_only_unpublished_reservations() {
        let owner = Principal::from_slice(&[0x43; 16]);
        let mut s = crate::state::State::default();
        s.xrp_open_permits.insert(owner);
        let id = reserve_xrp_open_slot(&mut s, owner, 10).unwrap();
        let next = reserve_xrp_open_slot(&mut s, owner, 10 + XRP_OPEN_RESERVATION_TTL_NS + 1)
            .expect("stale unpublished slot can be released");
        assert!(!s.xrp_pending_open_reservations.contains_key(&id));
        assert!(s.xrp_pending_open_reservations.contains_key(&next));
    }

    #[test]
    fn failed_pre_address_open_restores_its_one_time_permit() {
        let owner = Principal::from_slice(&[0x45; 16]);
        let mut s = crate::state::State::default();
        s.xrp_open_permits.insert(owner);
        let id = reserve_xrp_open_slot(&mut s, owner, 10).unwrap();
        assert!(!s.xrp_open_permits.contains(&owner));
        assert!(release_xrp_open_slot(&mut s, id, owner, true));
        assert!(s.xrp_open_permits.contains(&owner));
        assert!(s.xrp_pending_open_reservations.is_empty());
    }

    #[test]
    fn only_configured_non_anonymous_developer_can_manage_open_permits() {
        let developer = Principal::from_slice(&[0x4a; 16]);
        let other = Principal::from_slice(&[0x4b; 16]);
        let mut s = crate::state::State::default();
        s.developer_principal = developer;
        assert!(xrp_open_permit_authorized(&s, developer));
        assert!(!xrp_open_permit_authorized(&s, other));
        assert!(!xrp_open_permit_authorized(&s, Principal::anonymous()));
    }

    #[test]
    fn permit_grant_is_idempotent_and_rejects_anonymous_principal() {
        let principal = Principal::from_slice(&[0x4c; 16]);
        let mut s = crate::state::State::default();
        assert!(grant_xrp_open_permit_in_state(&mut s, principal).unwrap());
        assert!(!grant_xrp_open_permit_in_state(&mut s, principal).unwrap());
        assert!(matches!(
            grant_xrp_open_permit_in_state(&mut s, Principal::anonymous()),
            Err(ProtocolError::GenericError(_))
        ));
        assert!(s.xrp_open_permits.contains(&principal));
    }

    #[test]
    fn successful_open_consumes_its_one_time_permit() {
        let owner = Principal::from_slice(&[0x46; 16]);
        let mut s = crate::state::State::default();
        s.xrp_open_permits.insert(owner);
        let id = reserve_xrp_open_slot(&mut s, owner, 10).unwrap();
        assert!(release_xrp_open_slot(&mut s, id, owner, false));
        assert!(!s.xrp_open_permits.contains(&owner));
    }

    #[test]
    fn revoked_permit_cancels_reservation_without_restoring_admission() {
        let owner = Principal::from_slice(&[0x47; 16]);
        let mut s = crate::state::State::default();
        s.xrp_open_permits.insert(owner);
        let id = reserve_xrp_open_slot(&mut s, owner, 10).unwrap();
        assert!(s.xrp_pending_open_reservations.contains_key(&id));
        assert!(revoke_xrp_open_permit_in_state(&mut s, owner));
        assert!(!s.xrp_pending_open_reservations.contains_key(&id));
        assert!(s.xrp_open_permits.is_empty());
        assert!(reserve_xrp_open_slot(&mut s, owner, 11).is_err());
    }

    #[test]
    fn tombstones_do_not_consume_active_open_capacity() {
        let caller = Principal::from_slice(&[0x48; 16]);
        let mut s = crate::state::State::default();
        for i in 0..MAX_XRP_PENDING_GLOBAL {
            let owner = Principal::from_slice(&(i as u32).to_be_bytes());
            let mut dep = pending(owner, "rLUEXYuLiQptky37CqLcm9USQpPiz5rkpD");
            dep.cancelled_at_ns = Some(123);
            s.xrp_pending_deposits.insert(i as u64, dep);
        }
        s.xrp_open_permits.insert(caller);
        assert!(reserve_xrp_open_slot(&mut s, caller, 200).is_ok());
    }

    #[test]
    fn pending_cancel_tombstones_unfunded_address_for_late_recovery() {
        let owner = Principal::from_slice(&[0x44; 16]);
        let dep = pending(owner, "rLUEXYuLiQptky37CqLcm9USQpPiz5rkpD");
        let mut s = crate::state::State::default();
        s.xrp_pending_deposits.insert(7, dep.clone());
        let acct = crate::chains::xrp::xrp_rpc::XrpAccountInfo {
            exists: false,
            sequence: 0,
            balance_drops: 0,
            ledger_index: 9_000_000,
        };

        assert_eq!(
            tombstone_xrp_pending_deposit_if_unfunded_snapshot(
                &mut s,
                7,
                &dep,
                &acct,
                456,
            )
            .unwrap(),
            true
        );
        let tombstone = s.xrp_pending_deposits.get(&7).unwrap();
        assert_eq!(tombstone.owner, owner);
        assert_eq!(tombstone.custody_address, dep.custody_address);
        assert_eq!(tombstone.derivation_nonce, dep.derivation_nonce);
        assert_eq!(tombstone.cancelled_at_ns, Some(456));

        // A deposit arriving after the cancellation snapshot remains attached to
        // the same custody record and can be confirmed by the unchanged path.
        let late_funded = crate::chains::xrp::xrp_rpc::XrpAccountInfo {
            exists: true,
            sequence: 1,
            balance_drops: 5_000_000,
            ledger_index: 9_000_001,
        };
        assert!(late_funded.exists);
        let reopened = reopen_xrp_pending_open(&mut s, owner, 500).unwrap().unwrap();
        assert_eq!(reopened.vault_id, 7);
        assert_eq!(reopened.custody_address, dep.custody_address);
        assert_eq!(s.xrp_pending_deposits.get(&7).unwrap().cancelled_at_ns, None);
    }

    #[test]
    fn reopen_returns_existing_active_row_before_lower_id_tombstone() {
        let owner = Principal::from_slice(&[0x51; 16]);
        let mut s = crate::state::State::default();
        let mut tombstone = pending(owner, "rTombstone");
        tombstone.cancelled_at_ns = Some(10);
        let active = pending(owner, "rActive");
        s.xrp_pending_deposits.insert(1, tombstone.clone());
        s.xrp_pending_deposits.insert(2, active.clone());

        let reopened = reopen_xrp_pending_open(&mut s, owner, 20)
            .unwrap()
            .expect("active row is returned idempotently");
        assert_eq!(reopened.vault_id, 2);
        assert_eq!(reopened.custody_address, active.custody_address);
        assert_eq!(s.xrp_pending_deposits.get(&1), Some(&tombstone));
        assert_eq!(s.xrp_pending_deposits.get(&2), Some(&active));
    }

    #[test]
    fn reopen_at_global_capacity_preserves_tombstone() {
        let owner = Principal::from_slice(&[0x52; 16]);
        let mut s = crate::state::State::default();
        let mut tombstone = pending(owner, "rTombstone");
        tombstone.cancelled_at_ns = Some(10);
        s.xrp_pending_deposits.insert(10_000, tombstone.clone());
        for i in 0..MAX_XRP_PENDING_GLOBAL {
            let active_owner = Principal::from_slice(&(i as u32).to_be_bytes());
            s.xrp_pending_deposits
                .insert(i as u64, pending(active_owner, "rActive"));
        }

        assert!(reopen_xrp_pending_open(&mut s, owner, 20).is_err());
        assert_eq!(s.xrp_pending_deposits.get(&10_000), Some(&tombstone));
        assert_eq!(
            s.xrp_pending_deposits
                .values()
                .filter(|p| p.cancelled_at_ns.is_none())
                .count(),
            MAX_XRP_PENDING_GLOBAL
        );
    }

    #[test]
    fn reopen_capacity_counts_concurrent_reservation_atomically() {
        let owner = Principal::from_slice(&[0x53; 16]);
        let mut s = crate::state::State::default();
        let mut tombstone = pending(owner, "rTombstone");
        tombstone.cancelled_at_ns = Some(10);
        s.xrp_pending_deposits.insert(10_000, tombstone.clone());
        for i in 0..(MAX_XRP_PENDING_GLOBAL - 1) {
            let active_owner = Principal::from_slice(&(i as u32).to_be_bytes());
            s.xrp_pending_deposits
                .insert(i as u64, pending(active_owner, "rActive"));
        }
        let reservation_owner = Principal::from_slice(&[0x54; 16]);
        s.xrp_pending_open_reservations.insert(
            20_000,
            crate::state::XrpPendingOpenReservation {
                owner: reservation_owner,
                reserved_at_ns: 20,
                permit_consumed: true,
            },
        );

        assert!(reopen_xrp_pending_open(&mut s, owner, 21).is_err());
        assert_eq!(s.xrp_pending_deposits.get(&10_000), Some(&tombstone));
        assert_eq!(s.xrp_pending_open_reservations.len(), 1);
    }

    #[test]
    fn late_funded_tombstone_can_be_confirmed_without_reopening() {
        let owner = Principal::from_slice(&[0x55; 16]);
        let mut dep = pending(owner, "rLateFunded");
        dep.cancelled_at_ns = Some(456);
        let mut s = crate::state::State::default();
        s.xrp_pending_deposits.insert(7, dep.clone());

        let confirmed = commit_confirmed_xrp_pending_deposit(
            &mut s,
            7,
            owner,
            &dep,
            crate::state::xrp_collateral_principal(),
            4_000_000,
            9_000_001,
            500,
            |state, vault, _| state.open_vault(vault),
        );
        assert!(confirmed);
        assert!(!s.xrp_pending_deposits.contains_key(&7));
        assert_eq!(
            s.vault_id_to_vaults
                .get(&7)
                .map(|vault| vault.collateral_amount),
            Some(4_000_000)
        );
    }

    #[test]
    fn developer_sweep_tombstone_retains_address_after_late_funding() {
        let owner = Principal::from_slice(&[0x49; 16]);
        let dep = pending(owner, "rLUEXYuLiQptky37CqLcm9USQpPiz5rkpD");
        let mut s = crate::state::State::default();
        s.xrp_pending_deposits.insert(9, dep.clone());
        let unfunded_snapshot = crate::chains::xrp::xrp_rpc::XrpAccountInfo {
            exists: false,
            sequence: 0,
            balance_drops: 0,
            ledger_index: 9_000_000,
        };

        assert!(tombstone_xrp_pending_deposit_if_unfunded_snapshot(
            &mut s,
            9,
            &dep,
            &unfunded_snapshot,
            789,
        )
        .unwrap());
        let late_funding = crate::chains::xrp::xrp_rpc::XrpAccountInfo {
            exists: true,
            sequence: 1,
            balance_drops: 5_000_000,
            ledger_index: 9_000_001,
        };
        assert!(late_funding.exists);
        let retained = s.xrp_pending_deposits.get(&9).unwrap();
        assert_eq!(retained.owner, owner);
        assert_eq!(retained.custody_address, dep.custody_address);
        assert_eq!(retained.derivation_nonce, dep.derivation_nonce);
        assert_eq!(
            xrp_credit_amount(late_funding.balance_drops, 1_000_000, 0).unwrap(),
            4_000_000
        );
    }

    #[test]
    fn pending_cleanup_refuses_funded_account() {
        let owner = Principal::from_slice(&[0x44; 16]);
        let dep = pending(owner, "rLUEXYuLiQptky37CqLcm9USQpPiz5rkpD");
        let mut s = crate::state::State::default();
        s.xrp_pending_deposits.insert(7, dep.clone());
        let acct = crate::chains::xrp::xrp_rpc::XrpAccountInfo {
            exists: true,
            sequence: 1,
            balance_drops: 1_000_000,
            ledger_index: 9_000_000,
        };

        assert!(matches!(
            tombstone_xrp_pending_deposit_if_unfunded_snapshot(&mut s, 7, &dep, &acct, 456),
            Err(ProtocolError::GenericError(_))
        ));
        assert!(s.xrp_pending_deposits.contains_key(&7));
    }

    #[test]
    fn pending_cleanup_rechecks_snapshot_after_await_before_removing() {
        let owner = Principal::from_slice(&[0x44; 16]);
        let dep = pending(owner, "rLUEXYuLiQptky37CqLcm9USQpPiz5rkpD");
        let changed = pending(owner, "rHb9CJAWyB4rj91VRWn96DkukG4bwdtyTh");
        let mut s = crate::state::State::default();
        s.xrp_pending_deposits.insert(7, changed);
        let acct = crate::chains::xrp::xrp_rpc::XrpAccountInfo {
            exists: false,
            sequence: 0,
            balance_drops: 0,
            ledger_index: 9_000_000,
        };

        assert_eq!(
            tombstone_xrp_pending_deposit_if_unfunded_snapshot(&mut s, 7, &dep, &acct, 456).unwrap(),
            false
        );
        assert!(s.xrp_pending_deposits.contains_key(&7));
    }

    #[test]
    fn pending_cleanup_age_rejects_recent_entries() {
        let owner = Principal::from_slice(&[0x44; 16]);
        let dep = pending(owner, "rLUEXYuLiQptky37CqLcm9USQpPiz5rkpD");
        assert!(matches!(
            ensure_xrp_pending_cleanup_age(&dep, dep.opened_at_ns + 1),
            Err(ProtocolError::GenericError(_))
        ));
    }

    #[test]
    fn pending_cleanup_age_accepts_old_entries() {
        let owner = Principal::from_slice(&[0x44; 16]);
        let dep = pending(owner, "rLUEXYuLiQptky37CqLcm9USQpPiz5rkpD");
        assert!(ensure_xrp_pending_cleanup_age(
            &dep,
            dep.opened_at_ns + XRP_PENDING_CLEANUP_MIN_AGE_NS
        )
        .is_ok());
    }

    #[test]
    fn credit_rejects_net_below_min_deposit() {
        // net 500k but min 1M -> too low
        assert!(matches!(
            xrp_credit_amount(1_500_000, 1_000_000, 1_000_000),
            Err(ProtocolError::AmountTooLow { .. })
        ));
    }

    #[test]
    fn credit_ok_exactly_at_min_deposit() {
        assert_eq!(
            xrp_credit_amount(2_000_000, 1_000_000, 1_000_000).unwrap(),
            1_000_000
        );
    }

    #[test]
    fn credit_rejects_u64_overflow() {
        assert!(matches!(
            xrp_credit_amount(u128::MAX, 0, 0),
            Err(ProtocolError::GenericError(_))
        ));
    }
}

pub async fn open_vault_and_borrow(
    collateral_amount_raw: u64,
    borrow_amount_raw: u64,
    collateral_type_opt: Option<Principal>,
) -> Result<OpenVaultSuccess, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal = match GuardPrincipal::new(caller, "open_vault_and_borrow") {
        Ok(guard) => guard,
        Err(GuardError::AlreadyProcessing) => {
            log!(
                INFO,
                "[open_vault_and_borrow] Principal {:?} already has an ongoing operation",
                caller
            );
            return Err(ProtocolError::AlreadyProcessing);
        }
        Err(GuardError::StaleOperation) => {
            log!(
                INFO,
                "[open_vault_and_borrow] Principal {:?} has a stale operation being cleaned up",
                caller
            );
            return Err(ProtocolError::TemporarilyUnavailable(
                "Previous operation is being cleaned up. Please try again in a few seconds."
                    .to_string(),
            ));
        }
        Err(err) => return Err(err.into()),
    };

    // Resolve collateral type: default to ICP if not specified
    let collateral_type =
        collateral_type_opt.unwrap_or_else(|| read_state(|s| s.icp_collateral_type()));

    // Look up CollateralConfig; check status is Active
    let (config_ledger, config_status, min_deposit, is_native_xrp) =
        read_state(|s| match s.get_collateral_config(&collateral_type) {
            Some(config) => Ok((
                config.ledger_canister_id,
                config.status,
                config.min_collateral_deposit,
                config.is_native_xrp(),
            )),
            None => Err(ProtocolError::GenericError(
                "Collateral type not supported.".to_string(),
            )),
        })?;

    // P2: native-XRP collateral is custodied on the XRP Ledger (chains::xrp), not
    // pulled via an ICRC `transfer_from`. Its deposit flow (open-then-verify) is
    // wired in P3; until then reject opens through this ICRC path so XRP collateral
    // can never be silently mishandled as an ICRC token.
    if is_native_xrp {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "Native-XRP collateral uses the XRP deposit flow (not yet enabled).".to_string(),
        ));
    }

    if !config_status.allows_open() {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "Collateral type is not accepting new vaults.".to_string(),
        ));
    }

    let icp_margin_amount: ICP = collateral_amount_raw.into();

    if min_deposit > 0 && icp_margin_amount < ICP::new(min_deposit) {
        guard_principal.fail();
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: min_deposit,
        });
    }

    // Pull collateral via ICRC-2 transfer_from (caller must have approved first)
    let block_index =
        match transfer_collateral_from(collateral_amount_raw, caller, config_ledger).await {
            Ok(bi) => bi,
            Err(transfer_from_error) => {
                guard_principal.fail();
                if let TransferFromError::BadFee { expected_fee } = transfer_from_error.clone() {
                    mutate_state(|s| {
                        if let Ok(fee) = u64::try_from(expected_fee.0) {
                            if let Some(config) = s.get_collateral_config_mut(&collateral_type) {
                                config.ledger_fee = fee;
                            }
                        }
                    });
                };
                return Err(ProtocolError::TransferFromError(
                    transfer_from_error,
                    icp_margin_amount.to_u64(),
                ));
            }
        };

    // Create the vault
    let vault_id = mutate_state(|s| {
        let vault_id = s.increment_vault_id();
        record_open_vault(
            s,
            Vault {
                owner: caller,
                borrowed_icusd_amount: 0.into(),
                collateral_amount: collateral_amount_raw,
                vault_id,
                collateral_type,
                last_accrual_time: ic_cdk::api::time(),
                accrued_interest: ICUSD::new(0),
                bot_processing: false,
            },
            block_index,
        );
        vault_id
    });

    log!(
        INFO,
        "[open_vault_and_borrow] opened vault {vault_id}, now borrowing {borrow_amount_raw}"
    );

    // Borrow icUSD — reuse internal fn to avoid guard conflict
    if borrow_amount_raw > 0 {
        // AR-B-003: per-vault op lock across the borrow's mint await.
        let _vault_op_guard = match VaultLiquidationGuard::new(vault_id) {
            Ok(g) => g,
            Err(e) => {
                guard_principal.fail();
                return Err(ProtocolError::GenericError(format!(
                    "Vault created (id={}) but borrow of {} failed: {:?}. You can borrow separately.",
                    vault_id, borrow_amount_raw, e
                )));
            }
        };
        match borrow_from_vault_internal(
            caller,
            VaultArg {
                vault_id,
                amount: borrow_amount_raw,
            },
        )
        .await
        {
            Ok(borrow_result) => {
                log!(
                    INFO,
                    "[open_vault_and_borrow] vault {} borrow of {} succeeded (fee: {})",
                    vault_id,
                    borrow_amount_raw,
                    borrow_result.fee_amount_paid
                );
            }
            Err(e) => {
                guard_principal.fail();
                return Err(ProtocolError::GenericError(format!(
                    "Vault created (id={}) but borrow of {} failed: {:?}. You can borrow separately.",
                    vault_id, borrow_amount_raw, e
                )));
            }
        }
    }

    guard_principal.complete();
    Ok(OpenVaultSuccess {
        vault_id,
        block_index,
    })
}

pub async fn open_vault_and_borrow_v2(
    args: OpenVaultAndBorrowV2Args,
) -> Result<OpenVaultSuccess, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard = GuardPrincipal::new(caller, "open_vault_and_borrow_v2")?;
    let active = read_state(|s| s.vault_collateral_pull_journals.get(&caller).cloned());
    let replay_type = active.as_ref().and_then(|journal| {
        if journal.operation_id != args.operation_id { return None; }
        match journal.request {
            VaultCollateralPullRequest::OpenVaultAndBorrow { collateral_type, amount_e8s, borrow_amount_e8s }
                if amount_e8s == args.collateral_amount
                    && borrow_amount_e8s == args.borrow_amount
                    && args.collateral_type.is_none_or(|requested| requested == collateral_type) => Some(collateral_type),
            _ => None,
        }
    });
    let collateral_type = args.collateral_type.or(replay_type).unwrap_or_else(|| read_state(|s| s.icp_collateral_type()));
    let request = VaultCollateralPullRequest::OpenVaultAndBorrow {
        collateral_type,
        amount_e8s: args.collateral_amount,
        borrow_amount_e8s: args.borrow_amount,
    };
    let resuming = active.as_ref().is_some_and(|journal| journal.operation_id == args.operation_id && journal.request == request);
    if let Some(journal) = active.as_ref().filter(|journal| resuming) {
        if let Some(result) = completed_compound_operation_response(journal, args.operation_id, &request) {
            guard.complete();
            return result;
        }
    }
    let (ledger, status, min_deposit, native_xrp) = read_state(|s| {
        s.get_collateral_config(&collateral_type).map(|config| (
            config.ledger_canister_id, config.status, config.min_collateral_deposit, config.is_native_xrp(),
        ))
    }).ok_or_else(|| ProtocolError::GenericError("Collateral type not supported.".into()))?;
    if !resuming && (native_xrp || !status.allows_open()) {
        guard.fail();
        return Err(ProtocolError::GenericError("Collateral type is not accepting ICRC-2 vault opens.".into()));
    }
    if !resuming && min_deposit > 0 && args.collateral_amount < min_deposit {
        guard.fail();
        return Err(ProtocolError::AmountTooLow { minimum_amount: min_deposit });
    }
    let journal = match prepare_or_resume_vault_operation(caller, args.operation_id, request, ledger).await {
        Ok(journal) => journal,
        Err(error) => { guard.fail(); return Err(error); }
    };
    if let VaultCollateralPullPhase::Completed { result: VaultOperationResult::OpenVaultAndBorrow { vault_id, block_index, borrowed, failure } } = journal.phase {
        guard.complete();
        return if borrowed {
            Ok(OpenVaultSuccess { vault_id, block_index })
        } else {
            Err(ProtocolError::GenericError(failure.unwrap_or_else(|| format!("Vault created (id={vault_id}) but borrow did not complete."))))
        };
    }
    let journal = match dispatch_vault_collateral_operation(caller, journal).await {
        Ok(journal) => journal,
        Err(error) => { guard.fail(); return Err(error); }
    };
    let block_index = match journal.phase {
        VaultCollateralPullPhase::PullConfirmed { block_index } => {
            let vault_id = journal.vault_id;
            mutate_state(|s| {
                record_open_vault(s, Vault {
                    owner: caller,
                    borrowed_icusd_amount: 0.into(),
                    collateral_amount: args.collateral_amount,
                    vault_id,
                    collateral_type,
                    last_accrual_time: ic_cdk::api::time(),
                    accrued_interest: ICUSD::new(0),
                    bot_processing: false,
                }, block_index);
                s.mark_vault_operation_credited(&caller, args.operation_id, block_index)
                    .expect("compound operation journal is retained through vault credit");
            });
            block_index
        }
        VaultCollateralPullPhase::VaultCredited { block_index } => block_index,
        _ => { guard.fail(); return Err(ProtocolError::TemporarilyUnavailable("vault pull is not confirmed".into())); }
    };
    let vault_id = journal.vault_id;
    if args.borrow_amount > 0 {
        let _vault_op_guard = match compound_borrow_retry_guard(caller, args.operation_id, &journal) {
            Ok(g) => g,
            Err(error) => { guard.fail(); return Err(error); }
        };
        match borrow_from_vault_internal_for_compound(caller, VaultArg { vault_id, amount: args.borrow_amount }, args.operation_id).await {
            Ok(_) => {},
            Err(error) => {
                let pending = read_state(|s| s.pending_borrow_mints.contains_key(&vault_id));
                if pending {
                    guard.fail();
                    return Err(ProtocolError::TemporarilyUnavailable(format!(
                        "vault {vault_id} is credited; retry operation ID {} to resume its pinned borrow mint: {error:?}", args.operation_id
                    )));
                }
                let failure = format!("Vault created (id={vault_id}) but borrow of {} failed: {error:?}. You can borrow separately.", args.borrow_amount);
                mutate_state(|s| s.complete_vault_operation(&caller, args.operation_id,
                    VaultOperationResult::OpenVaultAndBorrow { vault_id, block_index, borrowed: false, failure: Some(failure.clone()) })
                    .expect("compound operation journal survives a terminal borrow failure"));
                guard.complete();
                return Err(ProtocolError::GenericError(failure));
            }
        }
    }
    mutate_state(|s| s.complete_vault_operation(&caller, args.operation_id,
        VaultOperationResult::OpenVaultAndBorrow { vault_id, block_index, borrowed: true, failure: None })
        .expect("compound operation journal is retained through borrow completion"));
    guard.complete();
    Ok(OpenVaultSuccess { vault_id, block_index })
}

/// Internal borrow logic without guard management.
/// Called by both `borrow_from_vault` (which acquires its own guard) and
/// `open_vault_with_deposit` (which already holds a guard for the same principal).
async fn borrow_from_vault_internal(
    caller: Principal,
    arg: VaultArg,
) -> Result<SuccessWithFee, ProtocolError> {
    borrow_from_vault_internal_with_operation(caller, arg, None).await
}

async fn borrow_from_vault_internal_for_compound(
    caller: Principal,
    arg: VaultArg,
    operation_id: u64,
) -> Result<SuccessWithFee, ProtocolError> {
    borrow_from_vault_internal_with_operation(caller, arg, Some(operation_id)).await
}

async fn borrow_from_vault_internal_with_operation(
    caller: Principal,
    arg: VaultArg,
    compound_operation_id: Option<u64>,
) -> Result<SuccessWithFee, ProtocolError> {
    borrow_from_vault_internal_with(
        caller,
        arg,
        |tuple| async move { management::mint_icusd_with_borrow_tuple(&tuple).await },
        ic_cdk::api::time,
        |ledger| async move { crate::icrc3_proof::icrc3_history_floor(ledger).await },
        compound_operation_id,
    )
    .await
}

/// Recover the operation binding for a borrow mint that belongs to a compound
/// open-and-borrow. The caller cannot supply this ID: it is derived only from
/// the owner's durable collateral journal and must match the exact vault,
/// collateral type, and gross borrow amount pinned in the borrow journal.
fn compound_operation_id_for_borrow_recovery(
    borrow: &crate::state::BorrowMintJournal,
) -> Option<u64> {
    read_state(|state| {
        let collateral = state.vault_collateral_pull_journals.get(&borrow.owner)?;
        if collateral.owner != borrow.owner
            || collateral.vault_id != borrow.vault_id
            || !matches!(
                collateral.phase,
                crate::state::VaultCollateralPullPhase::VaultCredited { .. }
            )
        {
            return None;
        }
        match collateral.request {
            crate::state::VaultCollateralPullRequest::OpenVaultAndBorrow {
                collateral_type,
                borrow_amount_e8s,
                ..
            } if collateral_type == borrow.collateral_type
                && borrow_amount_e8s == borrow.borrowed_amount_e8s =>
            {
                Some(collateral.operation_id)
            }
            _ => None,
        }
    })
}

/// Permit the pending-borrow exception to the vault operation lock only when
/// the pending mint is exactly the borrow pinned by this credited compound
/// operation. All other callers and requests take the ordinary lock path,
/// which rejects any unresolved borrow journal.
fn compound_borrow_retry_guard(
    owner: Principal,
    operation_id: u64,
    expected: &VaultCollateralPullJournal,
) -> Result<VaultLiquidationGuard, ProtocolError> {
    let exact_pending_borrow = read_state(|state| {
        let Some(collateral) = state.vault_collateral_pull_journals.get(&owner) else {
            return false;
        };
        if expected.owner != owner
            || expected.operation_id != operation_id
            || collateral.owner != owner
            || collateral.operation_id != operation_id
            || collateral.vault_id != expected.vault_id
            || collateral.request != expected.request
            || !matches!(
                collateral.phase,
                VaultCollateralPullPhase::VaultCredited { .. }
            )
        {
            return false;
        }
        let VaultCollateralPullRequest::OpenVaultAndBorrow {
            collateral_type,
            borrow_amount_e8s,
            ..
        } = collateral.request else {
            return false;
        };
        state.pending_borrow_mints.get(&expected.vault_id).is_some_and(|borrow| {
            borrow.vault_id == expected.vault_id
                && borrow.owner == owner
                && borrow.collateral_type == collateral_type
                && borrow.borrowed_amount_e8s == borrow_amount_e8s
        })
    });
    if exact_pending_borrow {
        VaultLiquidationGuard::new_for_borrow_retry(expected.vault_id)
    } else {
        VaultLiquidationGuard::new(expected.vault_id)
    }
}

/// How [`admit_borrow`] accounts the new borrow's headroom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BorrowReserve {
    /// Legacy path: take a transient heap reservation, returned to the caller.
    Transient,
    /// XRPL lane: check headroom only; the caller inserts its durable reservation
    /// in the same synchronous block.
    CheckOnly,
}

/// The frozen terms of an admitted borrow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BorrowQuote {
    pub owner: Principal,
    pub vault_id: u64,
    pub gross_e8s: u64,
    pub fee_e8s: u64,
    pub net_e8s: u64,
    pub collateral_type: Principal,
    /// Fingerprint of the price/mode/status/cap inputs the quote was computed
    /// from; a commit-time revalidator re-runs [`admit_borrow`] and compares.
    pub state_version: u64,
}

/// Factored admission for a new borrow: owner check, vault/price/config lookup,
/// processing locks (bot, pending mint, XRPL exclusion), collateral status, XRP key,
/// per-collateral ceiling and global cap (committed + legacy pending journals +
/// legacy heap reservations + durable XRPL reservations), CR after the borrow
/// (recovery-mode aware), and the borrowing fee at the projected CR.
///
/// This is SYNCHRONOUS once called (no await), so the quote and the reservation
/// decision are consistent. The legacy `borrow_from_vault` and the XRPL lane share it.
pub fn admit_borrow(
    caller: Principal,
    vault_id: u64,
    amount: ICUSD,
    now_ns: u64,
    reserve: BorrowReserve,
) -> Result<(BorrowQuote, Option<crate::guard::BorrowReservationGuard>), ProtocolError> {
    if amount < read_state(|s| s.min_icusd_amount) {
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: read_state(|s| s.min_icusd_amount).to_u64(),
        });
    }
    if !read_state(|s| s.vault_id_to_vaults.get(&vault_id).is_some_and(|vault| vault.owner == caller)) {
        return Err(ProtocolError::CallerNotOwner);
    }

    // Accrue interest on this vault before borrowing so CR check uses up-to-date debt.
    reject_active_xrp_sp_absorb_preflight(vault_id, now_ns)?;
    let accrual_ready = mutate_state(|s| {
        crate::event::record_borrow_interest_accrual(s, vault_id, now_ns)
    });
    if !accrual_ready {
        return Err(ProtocolError::TemporarilyUnavailable(
            "vault interest could not be advanced safely; retry after the unresolved accrual hold is cleared"
                .into(),
        ));
    }

    let (vault, collateral_price, config_decimals, is_native_xrp) =
        read_state(|s| match s.vault_id_to_vaults.get(&vault_id) {
            Some(vault) => {
                let price = s
                    .get_collateral_price_decimal(&vault.collateral_type)
                    .ok_or("No price available for collateral. Price feed may be down.")?;
                let config = s
                    .get_collateral_config(&vault.collateral_type)
                    .ok_or("Collateral type not configured.")?;
                Ok((
                    vault.clone(),
                    price,
                    config.decimals,
                    config.is_native_xrp(),
                ))
            }
            None => Err("Vault not found. Please check the vault ID."),
        })
        .map_err(|msg: &str| ProtocolError::GenericError(msg.to_string()))?;

    require_vault_not_processing(&vault)?;

    // Check collateral status allows borrowing
    let collateral_status = read_state(|s| s.get_collateral_status(&vault.collateral_type));
    if let Some(status) = collateral_status {
        if !status.allows_borrow() {
            return Err(ProtocolError::GenericError(
                "Borrowing is not allowed for this collateral type.".to_string(),
            ));
        }
    }
    if is_native_xrp {
        require_xrp_production_key()?;
    }

    if caller != vault.owner {
        return Err(ProtocolError::CallerNotOwner);
    }

    // Check debt ceiling + global mint cap AND reserve the headroom atomically.
    //
    // BK-003 (audit 2026-06-05): these caps are checked here but the debt is not
    // recorded until the ledger confirms. Two borrows from
    // DIFFERENT owners both pass this check against the same committed aggregate,
    // both mint, and jointly exceed the cap (the per-caller GuardPrincipal does
    // not serialize distinct owners against the aggregate). The reservation guard
    // Durable pending journals count across await and upgrades; the transient
    // reservation protects admission until the journal is inserted, then drops.
    // The durable XRPL-lane reservations count too (read inside the guard, or
    // explicitly for the check-only mode), so a legacy and an XRPL borrow can
    // never jointly exceed a cap.
    let (
        current_debt,
        total_borrowed,
        pending_collateral_debt,
        pending_global_debt,
        durable_coll,
        durable_total,
    ) = read_state(|s| {
            let mut pending_collateral = 0u64;
            let mut pending_global = 0u64;
            for journal in s.pending_borrow_mints.values() {
                pending_global = pending_global
                    .checked_add(journal.borrowed_amount_e8s)
                    .ok_or_else(|| {
                        "Pending borrow debt exceeds the representable icUSD range".to_string()
                    })?;
                if journal.collateral_type == vault.collateral_type {
                    pending_collateral = pending_collateral
                        .checked_add(journal.borrowed_amount_e8s)
                        .ok_or_else(|| {
                            "Pending collateral debt exceeds the representable icUSD range"
                                .to_string()
                        })?;
                }
            }
            let current_debt = s
                .checked_total_debt_for_collateral(&vault.collateral_type)
                .ok_or_else(|| {
                    "Collateral debt aggregate exceeds the representable icUSD range".to_string()
                })?;
            let total_borrowed = s.checked_total_borrowed_icusd_amount().ok_or_else(|| {
                "Global debt aggregate exceeds the representable icUSD range".to_string()
            })?;
            Ok::<_, String>((
                current_debt,
                total_borrowed,
                pending_collateral,
                pending_global,
                s.xrpl_icusd.durable_reserved_for(vault.collateral_type),
                s.xrpl_icusd.durable_reserved_total(),
            ))
        })
        .map_err(ProtocolError::GenericError)?;
    let debt_ceiling = read_state(|s| {
        s.get_collateral_config(&vault.collateral_type)
            .map(|c| c.debt_ceiling)
            .unwrap_or(u64::MAX)
    });
    let global_cap = read_state(|s| s.global_icusd_mint_cap);
    let committed_collateral = current_debt
        .to_u64()
        .checked_add(pending_collateral_debt)
        .ok_or_else(|| {
            ProtocolError::GenericError(
                "Committed collateral debt exceeds the representable icUSD range".to_string(),
            )
        })?;
    let committed_global = total_borrowed
        .to_u64()
        .checked_add(pending_global_debt)
        .ok_or_else(|| {
            ProtocolError::GenericError(
                "Committed global debt exceeds the representable icUSD range".to_string(),
            )
        })?;
    let reservation = match reserve {
        BorrowReserve::Transient => Some(
            crate::guard::BorrowReservationGuard::try_reserve_with_durable(
                vault.collateral_type,
                amount.to_u64(),
                committed_collateral,
                debt_ceiling,
                committed_global,
                global_cap,
                durable_coll,
                durable_total,
            )
            .map_err(ProtocolError::GenericError)?,
        ),
        BorrowReserve::CheckOnly => {
            crate::guard::check_borrow_headroom(
                vault.collateral_type,
                amount.to_u64(),
                committed_collateral,
                debt_ceiling,
                committed_global,
                global_cap,
                durable_coll,
                durable_total,
            )
            .map_err(ProtocolError::GenericError)?;
            None
        }
    };

    let collateral_value = crate::numeric::collateral_usd_value(
        vault.collateral_amount,
        collateral_price,
        config_decimals,
    );
    let min_ratio = read_state(|s| {
        let base = s.get_min_collateral_ratio_for(&vault.collateral_type);
        if s.mode == Mode::Recovery {
            let recovery_cr = s.get_recovery_cr_for(&vault.collateral_type);
            if recovery_cr > base {
                recovery_cr
            } else {
                base
            }
        } else {
            base
        }
    });
    let max_borrowable_amount: ICUSD = collateral_value / min_ratio;

    // Reject debt overflow before the external icUSD mint. The state update
    // after mint repeats this addition while the per-vault borrow guard is held.
    let new_total_debt = crate::numeric::checked_icusd_add(vault.borrowed_icusd_amount, amount)
        .ok_or_else(|| {
            ProtocolError::GenericError(
                "Borrow would exceed the representable icUSD debt range.".to_string(),
            )
        })?;
    if new_total_debt > max_borrowable_amount {
        return Err(ProtocolError::GenericError(format!(
            "failed to borrow from vault, max borrowable: {max_borrowable_amount}, borrowed: {}, requested: {amount}",
            vault.borrowed_icusd_amount
        )));
    }

    // Compute projected vault CR after this borrow (for dynamic fee multiplier)
    let projected_cr = if new_total_debt.to_u64() == 0 {
        Ratio::new(dec!(999))
    } else {
        Ratio::from(
            Decimal::from_u64(collateral_value.to_u64()).unwrap_or(Decimal::ZERO)
                / Decimal::from_u64(new_total_debt.to_u64()).unwrap_or(Decimal::ONE),
        )
    };

    let fee: ICUSD = read_state(|s| {
        let base_fee = s.get_borrowing_fee_for(&vault.collateral_type);
        let multiplier = s.get_borrowing_fee_multiplier(projected_cr);
        let raw_fee: ICUSD = amount * base_fee * multiplier;
        // INT-003: clamp so `amount - fee >= 1 e8s`. Defense in depth: the
        // curve validator caps the multiplier, but a legacy or migrated curve
        // (or any future code path that writes the fee state outside
        // `set_borrowing_fee_curve`) cannot panic the borrow path.
        clamp_borrow_fee(amount, raw_fee)
    });

    let state_version = read_state(|s| {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        collateral_price.to_string().hash(&mut h);
        format!("{:?}", s.mode).hash(&mut h);
        format!("{:?}", collateral_status).hash(&mut h);
        debt_ceiling.hash(&mut h);
        global_cap.hash(&mut h);
        h.finish()
    });
    let quote = BorrowQuote {
        owner: caller,
        vault_id,
        gross_e8s: amount.to_u64(),
        fee_e8s: fee.to_u64(),
        net_e8s: (amount - fee).to_u64(),
        collateral_type: vault.collateral_type,
        state_version,
    };
    Ok((quote, reservation))
}

async fn borrow_from_vault_internal_with<F, Fut, N, H, HFut>(
    caller: Principal,
    arg: VaultArg,
    dispatch: F,
    now: N,
    history_floor: H,
    compound_operation_id: Option<u64>,
) -> Result<SuccessWithFee, ProtocolError>
where
    F: FnOnce(crate::state::BorrowMintTuple) -> Fut,
    Fut: std::future::Future<
        Output = Result<u64, icrc_ledger_types::icrc1::transfer::TransferError>,
    >,
    N: Fn() -> u64 + Copy,
    H: FnOnce(Principal) -> HFut,
    HFut: std::future::Future<Output = Result<u64, String>>,
{
    let amount: ICUSD = arg.amount.into();

    let compound_binding_valid = read_state(|s| match compound_operation_id {
        Some(operation_id) => s.vault_collateral_pull_journals.get(&caller).is_some_and(|journal| {
            journal.operation_id == operation_id
                && journal.vault_id == arg.vault_id
                && matches!(journal.request,
                    crate::state::VaultCollateralPullRequest::OpenVaultAndBorrow { borrow_amount_e8s, .. }
                        if borrow_amount_e8s == arg.amount)
                && matches!(journal.phase, crate::state::VaultCollateralPullPhase::VaultCredited { .. })
        }),
        None => !s.vault_collateral_pull_journals.values().any(|journal| {
            journal.vault_id == arg.vault_id
                && matches!(journal.phase, crate::state::VaultCollateralPullPhase::VaultCredited { .. })
        }),
    });
    if !compound_binding_valid {
        return Err(ProtocolError::TemporarilyUnavailable(
            "vault has a compound borrow bound to a different operation ID".into(),
        ));
    }

    // A pending row is the authorization for replay: accept only its original
    // owner and gross amount, then submit its persisted ledger tuple verbatim.
    if let Some(journal) = read_state(|s| s.pending_borrow_mints.get(&arg.vault_id).cloned()) {
        if caller != journal.owner {
            return Err(ProtocolError::CallerNotOwner);
        }
        if amount.to_u64() != journal.borrowed_amount_e8s {
            return Err(ProtocolError::GenericError(format!(
                "Vault #{} has an unresolved borrow of {} e8s; retry that exact amount to reconcile the existing mint",
                arg.vault_id, journal.borrowed_amount_e8s
            )));
        }
        let vault_matches = read_state(|s| {
            s.vault_id_to_vaults.get(&arg.vault_id).is_some_and(|v| {
                v.owner == journal.owner && v.collateral_type == journal.collateral_type
            })
        });
        if !vault_matches {
            return Err(ProtocolError::GenericError(format!(
                "Vault #{} has an unresolved borrow journal and cannot be changed until it is reconciled",
                arg.vault_id
            )));
        }
        if journal.phase == crate::state::BorrowMintPhase::ReceiptRecoveryRequired {
            let reason = if journal.typed_too_old {
                "icUSD ledger returned TooOld; the original mint outcome remains unknown"
            } else {
                "an earlier mint dispatch remains ambiguous after a later rejection"
            };
            return Err(ProtocolError::GenericError(format!(
                "{reason} for vault #{}; no mint will be retried. Submit an exact ICRC-3 candidate block to reconcile_pending_borrow_mint_from_block",
                arg.vault_id,
            )));
        }
        return dispatch_borrow_mint_with(journal, dispatch, now, compound_operation_id).await;
    }

    if amount < read_state(|s| s.min_icusd_amount) {
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: read_state(|s| s.min_icusd_amount).to_u64(),
        });
    }
    if !read_state(|s| s.vault_id_to_vaults.get(&arg.vault_id).is_some_and(|vault| vault.owner == caller)) {
        return Err(ProtocolError::CallerNotOwner);
    }

    // Capture before price, accrual, fee and CR snapshots. No admission
    // decision may span this await and then be used with stale inputs.
    let history_ledger = read_state(|s| s.icusd_ledger_principal);
    let history_floor = history_floor(history_ledger)
        .await
        .map_err(|error| ProtocolError::TemporarilyUnavailable(format!(
            "could not pin icUSD history before borrow admission: {error}"
        )))?;
    if read_state(|s| s.icusd_ledger_principal) != history_ledger {
        return Err(ProtocolError::TemporarilyUnavailable(
            "icUSD ledger changed while pinning pre-dispatch history; retry borrow admission".into(),
        ));
    }
    let now_ns = now();

    // Shared admission (owner, status, CR with the projected fee multiplier, caps
    // incl. durable XRPL reservations, fee). The transient reservation is held
    // until the durable journal below carries this headroom.
    let (quote, _borrow_reservation) = admit_borrow(
        caller,
        arg.vault_id,
        amount,
        now_ns,
        BorrowReserve::Transient,
    )?;
    let fee: ICUSD = ICUSD::new(quote.fee_e8s);

    let op_nonce = mutate_state(|s| s.next_op_nonce_at(now_ns));
    let tuple = crate::state::BorrowMintTuple {
        ledger: history_ledger,
        destination: caller,
        amount_e8s: (amount - fee).to_u64(),
        memo: op_nonce.to_be_bytes(),
        created_at_time_ns: crate::management::nonce_to_created_at_time(op_nonce),
        op_nonce,
    };
    let journal = crate::state::BorrowMintJournal {
        vault_id: arg.vault_id,
        owner: caller,
        collateral_type: quote.collateral_type,
        borrowed_amount_e8s: amount.to_u64(),
        fee_amount_e8s: fee.to_u64(),
        tuple,
        phase: crate::state::BorrowMintPhase::SubmittedOrUnknown,
        history_floor: Some(history_floor),
        absence_scan: None,
        dispatch_attempt_count: Some(0),
        typed_too_old: false,
    };
    let inserted = mutate_state(|s| {
        if s.pending_borrow_mints.contains_key(&arg.vault_id) {
            return false;
        }
        s.pending_borrow_mints.insert(arg.vault_id, journal.clone());
        true
    });
    if !inserted {
        return Err(ProtocolError::TemporarilyUnavailable(format!(
            "Vault #{} acquired a pending borrow mint during admission; retry the exact request",
            arg.vault_id
        )));
    }
    // The durable row now carries this headroom across awaits and upgrades.
    // Release the transient reservation before dispatch so later admissions
    // count each outstanding borrow exactly once.
    drop(_borrow_reservation);
    dispatch_borrow_mint_with(journal, dispatch, now, compound_operation_id).await
}

async fn dispatch_borrow_mint_with<F, Fut>(
    mut journal: crate::state::BorrowMintJournal,
    dispatch: F,
    now: impl FnOnce() -> u64,
    compound_operation_id: Option<u64>,
) -> Result<SuccessWithFee, ProtocolError>
where
    F: FnOnce(crate::state::BorrowMintTuple) -> Fut,
    Fut: std::future::Future<
        Output = Result<u64, icrc_ledger_types::icrc1::transfer::TransferError>,
    >,
{
    dispatch_borrow_mint_with_post_commit(
        journal,
        dispatch,
        now,
        compound_operation_id,
        |_, fee_op_nonce| async move {
            if let Some(fee_op_nonce) = fee_op_nonce {
                if let Err(error) = drive_pending_borrow_fee_mint(fee_op_nonce).await {
                    log!(INFO, "[borrow_fee] durable outbox remains pending: borrow_op_nonce={} error={:?}", fee_op_nonce, error);
                }
            }
        },
    ).await
}

/// Advance a durable borrowing-fee outbox row. Every external mint uses the
/// exact tuple stored with the row; an ambiguous TooOld result is held for
/// positive receipt proof and is never resubmitted.
async fn drive_pending_borrow_fee_mint(
    borrow_op_nonce: u128,
) -> Result<(), ProtocolError> {
    drive_pending_borrow_fee_mint_for_recovery(borrow_op_nonce, None).await
}

async fn drive_pending_borrow_fee_mint_for_recovery(
    borrow_op_nonce: u128,
    developer_guard: Option<Principal>,
) -> Result<(), ProtocolError> {
    drive_pending_borrow_fee_mint_with_developer_guard(
        borrow_op_nonce,
        |tuple| async move { management::mint_icusd_with_borrow_tuple(&tuple).await },
        |treasury, amount, block_index| async move {
            crate::treasury::notify_treasury_borrowing_fee_once(
                treasury, amount, block_index,
            ).await
        },
        developer_guard,
    ).await
}

async fn drive_pending_borrow_fee_mint_with<F, Fut, N, NFut>(
    borrow_op_nonce: u128,
    dispatch: F,
    notify: N,
) -> Result<(), ProtocolError>
where
    F: FnOnce(crate::state::BorrowMintTuple) -> Fut,
    Fut: std::future::Future<Output = Result<u64, icrc_ledger_types::icrc1::transfer::TransferError>>,
    N: FnOnce(Principal, u64, u64) -> NFut,
    NFut: std::future::Future<Output = Result<u64, String>>,
{
    drive_pending_borrow_fee_mint_with_developer_guard(
        borrow_op_nonce,
        dispatch,
        notify,
        None,
    ).await
}

/// A Some guard means a manually recovering developer must still be the
/// configured developer after each external await before this call advances
/// durable state or begins another external call. Owner and automatic
/// post-borrow execution use None because their authority is not revocable by
/// changing developer_principal.
async fn drive_pending_borrow_fee_mint_with_developer_guard<F, Fut, N, NFut>(
    borrow_op_nonce: u128,
    dispatch: F,
    notify: N,
    developer_guard: Option<Principal>,
) -> Result<(), ProtocolError>
where
    F: FnOnce(crate::state::BorrowMintTuple) -> Fut,
    Fut: std::future::Future<Output = Result<u64, icrc_ledger_types::icrc1::transfer::TransferError>>,
    N: FnOnce(Principal, u64, u64) -> NFut,
    NFut: std::future::Future<Output = Result<u64, String>>,
{
    let Some(mut journal) = read_state(|s| {
        s.pending_borrow_fee_mints.get(&borrow_op_nonce).cloned()
    }) else {
        return Err(ProtocolError::GenericError("no pending borrowing-fee mint".into()));
    };
    validate_borrow_fee_outbox_row(borrow_op_nonce, &journal)
        .map_err(ProtocolError::GenericError)?;
    match journal.phase {
        crate::state::BorrowFeeMintPhase::TreasuryMissing
        => return Err(ProtocolError::GenericError("treasury destination was missing at debt commit; developer binding is required".into())),
        crate::state::BorrowFeeMintPhase::ReceiptRecoveryRequired => return Err(ProtocolError::GenericError(
            "borrowing-fee mint is ambiguous after TooOld; submit an exact positive ICRC-3 receipt".into()
        )),
        crate::state::BorrowFeeMintPhase::NotificationPending { mint_block_index } => {
            return notify_pending_borrow_fee_mint_with(
                borrow_op_nonce, journal, mint_block_index, notify, developer_guard,
            ).await;
        }
        crate::state::BorrowFeeMintPhase::SubmittedOrUnknown => {}
    }
    let Some(tuple) = journal.tuple.clone() else {
        return Err(ProtocolError::GenericError("borrowing-fee row has no exact mint tuple".into()));
    };
    let Some(next_count) = journal.dispatch_attempt_count.and_then(|count| count.checked_add(1)) else {
        return Err(ProtocolError::GenericError("borrowing-fee dispatch attempt counter unavailable".into()));
    };
    let reserved = mutate_state(|s| {
        let Some(current) = s.pending_borrow_fee_mints.get_mut(&borrow_op_nonce) else { return false; };
        if current != &journal || current.phase != crate::state::BorrowFeeMintPhase::SubmittedOrUnknown {
            return false;
        }
        current.dispatch_attempt_count = Some(next_count);
        true
    });
    if !reserved {
        return Err(ProtocolError::TemporarilyUnavailable("borrowing-fee row changed before dispatch".into()));
    }
    journal.dispatch_attempt_count = Some(next_count);
    match dispatch(tuple).await {
        Ok(block_index) => {
            ensure_borrow_fee_developer_authority(developer_guard)?;
            let advanced = mutate_state(|s| {
                let Some(current) = s.pending_borrow_fee_mints.get_mut(&borrow_op_nonce) else { return false; };
                if current != &journal { return false; }
                current.phase = crate::state::BorrowFeeMintPhase::NotificationPending { mint_block_index: block_index };
                true
            });
            if advanced {
                journal.phase = crate::state::BorrowFeeMintPhase::NotificationPending { mint_block_index: block_index };
                notify_pending_borrow_fee_mint_with(
                    borrow_op_nonce, journal, block_index, notify, developer_guard,
                ).await
            } else {
                Err(ProtocolError::TemporarilyUnavailable("confirmed borrowing-fee mint receipt could not advance its row".into()))
            }
        }
        Err(icrc_ledger_types::icrc1::transfer::TransferError::TooOld) => {
            ensure_borrow_fee_developer_authority(developer_guard)?;
            let held = mutate_state(|s| {
                if let Some(current) = s.pending_borrow_fee_mints.get_mut(&borrow_op_nonce) {
                    if current == &journal {
                        current.phase = crate::state::BorrowFeeMintPhase::ReceiptRecoveryRequired;
                        return true;
                    }
                }
                false
            });
            Err(ProtocolError::GenericError(if held {
                "borrowing-fee mint returned TooOld; row is held for exact positive ICRC-3 receipt recovery".into()
            } else {
                "borrowing-fee mint returned TooOld but its row changed; no new mint was sent".into()
            }))
        }
        Err(error) => {
            // Transport failures may have committed. Keep the exact tuple and
            // allow only deduplicated replay while the ledger accepts it.
            log!(INFO, "[borrow_fee] mint unresolved; exact tuple retained: borrow_op_nonce={} error={:?}", borrow_op_nonce, error);
            Err(ProtocolError::TemporarilyUnavailable(format!("borrowing-fee mint outcome unresolved; retry uses the exact retained tuple: {error:?}")))
        }
    }
}

async fn notify_pending_borrow_fee_mint_with<N, NFut>(
    borrow_op_nonce: u128,
    journal: crate::state::BorrowFeeMintJournal,
    mint_block_index: u64,
    notify: N,
    developer_guard: Option<Principal>,
) -> Result<(), ProtocolError>
where
    N: FnOnce(Principal, u64, u64) -> NFut,
    NFut: std::future::Future<Output = Result<u64, String>>,
{
    validate_borrow_fee_outbox_row(borrow_op_nonce, &journal)
        .map_err(ProtocolError::GenericError)?;
    if journal.phase
        != (crate::state::BorrowFeeMintPhase::NotificationPending { mint_block_index })
    {
        return Err(ProtocolError::GenericError(
            "borrowing-fee notification block does not match the confirmed journal phase".into(),
        ));
    }
    let Some(treasury) = journal.treasury else {
        return Err(ProtocolError::GenericError("treasury destination is missing".into()));
    };
    ensure_borrow_fee_developer_authority(developer_guard)?;
    let result = notify(treasury, journal.to_treasury_e8s, mint_block_index).await;
    if result.is_ok() {
        ensure_borrow_fee_developer_authority(developer_guard)?;
        let removed = mutate_state(|s| {
            if s.pending_borrow_fee_mints.get(&borrow_op_nonce).is_some_and(|current| {
                current == &journal
                    && current.phase == crate::state::BorrowFeeMintPhase::NotificationPending { mint_block_index }
            }) {
                s.pending_borrow_fee_mints.remove(&borrow_op_nonce);
                return true;
            }
            false
        });
        if removed { return Ok(()); }
        return Err(ProtocolError::TemporarilyUnavailable("treasury recorded the fee but the outbox row changed before completion".into()));
    }
    Err(ProtocolError::TemporarilyUnavailable(format!("treasury fee notification remains pending: {}", result.unwrap_err())))
}

fn ensure_borrow_fee_developer_authority(
    developer_guard: Option<Principal>,
) -> Result<(), ProtocolError> {
    if developer_guard.is_some_and(|expected| read_state(|s| s.developer_principal) != expected) {
        return Err(ProtocolError::CallerNotOwner);
    }
    Ok(())
}

fn validate_borrow_fee_outbox_row(
    key_borrow_op_nonce: u128,
    journal: &crate::state::BorrowFeeMintJournal,
) -> Result<(), String> {
    if journal.borrow_op_nonce != key_borrow_op_nonce {
        return Err("borrowing-fee outbox key does not match its source borrow nonce".into());
    }
    if journal.to_treasury_e8s == 0
        || journal.to_repay_e8s.checked_add(journal.to_treasury_e8s)
            != Some(journal.fee_amount_e8s)
    {
        return Err("inconsistent borrowing-fee split; row remains held".into());
    }
    match (journal.treasury, journal.tuple.as_ref()) {
        (Some(treasury), Some(tuple))
            if tuple.destination == treasury
                && tuple.amount_e8s == journal.to_treasury_e8s => Ok(()),
        (None, None)
            if journal.phase == crate::state::BorrowFeeMintPhase::TreasuryMissing => Ok(()),
        _ => Err("inconsistent borrowing-fee treasury destination or mint tuple; row remains held".into()),
    }
}

async fn dispatch_borrow_mint_with_post_commit<F, Fut, N, Post, PostFut>(
    mut journal: crate::state::BorrowMintJournal,
    dispatch: F,
    now: N,
    compound_operation_id: Option<u64>,
    post_commit: Post,
) -> Result<SuccessWithFee, ProtocolError>
where
    F: FnOnce(crate::state::BorrowMintTuple) -> Fut,
    Fut: std::future::Future<
        Output = Result<u64, icrc_ledger_types::icrc1::transfer::TransferError>,
    >,
    N: FnOnce() -> u64,
    Post: FnOnce(ICUSD, Option<u128>) -> PostFut,
    PostFut: std::future::Future<Output = ()>,
{
    if journal.phase == crate::state::BorrowMintPhase::SubmittedOrUnknown {
        let previous_count = journal.dispatch_attempt_count;
        let next_count = previous_count.and_then(|count| count.checked_add(1));
        let recorded = mutate_state(|s| {
            let Some(current) = s.pending_borrow_mints.get_mut(&journal.vault_id) else { return false; };
            if current != &journal { return false; }
            current.dispatch_attempt_count = next_count;
            true
        });
        if !recorded {
            return Err(ProtocolError::TemporarilyUnavailable(
                "borrow journal changed before dispatch reservation".into(),
            ));
        }
        journal.dispatch_attempt_count = next_count;
    }
    let (block_index, confirmed_journal) = match journal.phase.clone() {
        crate::state::BorrowMintPhase::MintConfirmedHeld { block_index } => {
            (block_index, journal.clone())
        }
        crate::state::BorrowMintPhase::ReceiptRecoveryRequired => {
            return Err(ProtocolError::GenericError(format!(
                "borrow mint for vault #{} requires an exact positive ICRC-3 receipt; resubmission is disabled{}",
                journal.vault_id,
                if journal.typed_too_old { " after TooOld" } else { " after an ambiguous retry rejection" }
            )));
        }
        crate::state::BorrowMintPhase::SubmittedOrUnknown => {
            match dispatch(journal.tuple.clone()).await {
                Ok(block_index) => {
                    let mut confirmed = journal.clone();
                    confirmed.phase = crate::state::BorrowMintPhase::MintConfirmedHeld {
                        block_index,
                    };
                    let recorded = mutate_state(|s| {
                        if s.pending_borrow_mints.get(&journal.vault_id) != Some(&journal) {
                            return false;
                        }
                        s.pending_borrow_mints.insert(journal.vault_id, confirmed.clone());
                        true
                    });
                    if !recorded {
                        return Err(ProtocolError::GenericError(format!(
                            "icUSD mint for vault #{} was confirmed at block {}, but its matching journal could not be advanced; operator reconciliation is required",
                            journal.vault_id, block_index
                        )));
                    }
                    (block_index, confirmed)
                }
                Err(mint_error) => {
                    if matches!(
                        &mint_error,
                        icrc_ledger_types::icrc1::transfer::TransferError::TooOld
                    ) {
                        // This ordered read occurs only after the exact typed
                        // TooOld response. If it fails, retain positive-only
                        // recovery rather than inventing an absence boundary.
                        let absence_scan = match journal.history_floor {
                            Some(floor) => crate::icrc3_proof::icrc3_history_floor(journal.tuple.ledger)
                                .await.ok().filter(|tip| *tip >= floor)
                                .map(|tip| crate::state::BorrowMintAbsenceScan {
                                    next_block_index: floor,
                                    fixed_tip: Some(tip), candidate_block_index: None,
                                }),
                            None => None,
                        };
                        let advanced = mutate_state(|s| {
                            let Some(current) = s.pending_borrow_mints.get_mut(&journal.vault_id)
                            else {
                                return false;
                            };
                            if current != &journal
                                || current.phase
                                    != crate::state::BorrowMintPhase::SubmittedOrUnknown
                            {
                                return false;
                            }
                            current.phase = crate::state::BorrowMintPhase::ReceiptRecoveryRequired;
                            current.typed_too_old = true;
                            current.absence_scan = absence_scan.clone();
                            true
                        });
                        return Err(ProtocolError::GenericError(if advanced {
                            format!(
                                "icUSD ledger returned TooOld for vault #{}; the original mint outcome remains unknown. No further mint will be sent. Find the matching ICRC-3 mint block and submit its index with reconcile_pending_borrow_mint_from_block",
                                journal.vault_id
                            )
                        } else {
                            format!(
                                "icUSD ledger returned TooOld for vault #{} but the journal changed; no further mint will be sent",
                                journal.vault_id
                            )
                        }));
                    }
                    // These ledger replies are defined to reject without applying a
                    // transfer. TooOld is intentionally excluded: after the dedup
                    // window it cannot establish whether an earlier attempt minted.
                    let definite_no_effect = matches!(
                        mint_error,
                        icrc_ledger_types::icrc1::transfer::TransferError::BadFee { .. }
                            | icrc_ledger_types::icrc1::transfer::TransferError::BadBurn { .. }
                            | icrc_ledger_types::icrc1::transfer::TransferError::InsufficientFunds { .. }
                            | icrc_ledger_types::icrc1::transfer::TransferError::CreatedInFuture { .. }
                    );
                    if definite_no_effect && journal.dispatch_attempt_count == Some(1) {
                        mutate_state(|s| {
                            if s.pending_borrow_mints.get(&journal.vault_id) == Some(&journal) {
                                s.pending_borrow_mints.remove(&journal.vault_id);
                            }
                        });
                        return Err(ProtocolError::TransferError(mint_error));
                    }
                    if definite_no_effect {
                        mutate_state(|s| {
                            if let Some(current) = s.pending_borrow_mints.get_mut(&journal.vault_id) {
                                if current == &journal {
                                    current.phase = crate::state::BorrowMintPhase::ReceiptRecoveryRequired;
                                    current.absence_scan = None;
                                }
                            }
                        });
                        return Err(ProtocolError::GenericError(format!(
                            "retry of borrow mint for vault #{} was rejected, but an earlier attempt may have committed; journal remains held for positive receipt recovery: {:?}",
                            journal.vault_id, mint_error
                        )));
                    }
                    return Err(ProtocolError::GenericError(format!(
                        "icUSD mint outcome for vault #{} is unresolved. Retry borrow_from_vault with the exact amount {} e8s to resubmit the pinned ledger tuple; do not open a second vault. Ledger response: {:?}",
                        journal.vault_id, journal.borrowed_amount_e8s, mint_error
                    )));
                }
            }
        }
    };

            // Once the ledger mint is proven, establish only that the held
            // journal still names the same vault here.  Do not check debt
            // representability until after the exact pre-commit checkpoint
            // is journaled below: a predecessor canister may have accrued
            // interest at admission without persisting that accrual for
            // fallback replay.  Even when the final debt addition must stay
            // held, the checkpoint is required to preserve that legitimate
            // predecessor state.
            let debt_target_matches = read_state(|s| {
                s.pending_borrow_mints.get(&confirmed_journal.vault_id) == Some(&confirmed_journal)
                    && s.vault_id_to_vaults.get(&journal.vault_id).is_some_and(|vault| {
                        vault.owner == journal.owner
                            && vault.collateral_type == journal.collateral_type
                    })
            });
            if !debt_target_matches {
                return Err(ProtocolError::GenericError(format!(
                    "icUSD mint for vault #{} was confirmed at block {}, but the held debt target no longer matches; the journal remains held for reconciliation",
                    journal.vault_id, block_index
                )));
            }
            let fee_amount = ICUSD::new(journal.fee_amount_e8s);
            let committed = mutate_state(|s| {
                if s.pending_borrow_mints.get(&confirmed_journal.vault_id)
                    != Some(&confirmed_journal)
                {
                    return false;
                }
                let vault_matches = s.vault_id_to_vaults.get(&journal.vault_id).is_some_and(|vault| {
                    vault.owner == journal.owner
                        && vault.collateral_type == journal.collateral_type
                });
                if !vault_matches {
                    return false;
                }
                if !crate::event::record_borrow_interest_checkpoint(
                    s,
                    crate::event::BorrowInterestCheckpointKey::Legacy {
                        vault_id: journal.vault_id,
                        op_nonce: journal.tuple.op_nonce,
                    },
                    journal.vault_id,
                ) {
                    return false;
                }
                // If the existing debt cannot hold the proven principal even
                // before commit-time interest, no later retry can repair that
                // by accruing more debt. Hold without appending an accrual on
                // every retry; retain the post-accrual check below because the
                // first accrual can consume otherwise available headroom.
                if !s.vault_id_to_vaults.get(&journal.vault_id).is_some_and(|vault| {
                    crate::numeric::checked_icusd_add(
                        vault.borrowed_icusd_amount,
                        ICUSD::new(journal.borrowed_amount_e8s),
                    )
                    .is_some()
                }) {
                    return false;
                }
                if s.pending_borrow_fee_mints.contains_key(&journal.tuple.op_nonce) {
                    return false;
                }
                let collateral_completion = if let Some(operation_id) = compound_operation_id {
                    let Some(collateral_journal) = s.vault_collateral_pull_journals.get(&journal.owner) else {
                        return false;
                    };
                    if collateral_journal.operation_id != operation_id
                        || collateral_journal.vault_id != journal.vault_id
                        || !matches!(
                            collateral_journal.request,
                            crate::state::VaultCollateralPullRequest::OpenVaultAndBorrow { borrow_amount_e8s, .. }
                                if borrow_amount_e8s == journal.borrowed_amount_e8s
                        )
                    {
                        return false;
                    }
                    match collateral_journal.phase {
                        crate::state::VaultCollateralPullPhase::VaultCredited { block_index } => Some((operation_id, block_index)),
                        _ => return false,
                    }
                } else {
                    None
                };
                let timestamp_ns = now();
                // The mint is proven. Persist and apply the commit-time accrual
                // before checking the final debt addition so runtime and replay
                // share the same rounding boundary. If the addition is no longer
                // representable, retain the mint journal for reconciliation
                // rather than trapping after an irreversible mint.
                if !crate::event::record_borrow_interest_accrual(
                    s,
                    journal.vault_id,
                    timestamp_ns,
                ) {
                    return false;
                }
                let debt_is_representable = s
                    .vault_id_to_vaults
                    .get(&journal.vault_id)
                    .is_some_and(|vault| {
                        crate::numeric::checked_icusd_add(
                            vault.borrowed_icusd_amount,
                            ICUSD::new(journal.borrowed_amount_e8s),
                        )
                        .is_some()
                    });
                if !debt_is_representable {
                    return false;
                }
                crate::event::record_borrow_from_vault_at(
                    s,
                    journal.vault_id,
                    ICUSD::new(journal.borrowed_amount_e8s),
                    fee_amount,
                    block_index,
                    journal.owner,
                    timestamp_ns,
                );
                let routing = crate::treasury::plan_fee_routing_at(
                    s,
                    fee_amount,
                    crate::event::FeeSource::BorrowingFee,
                    timestamp_ns,
                );
                if routing.to_remainder.0 > 0 {
                    let treasury = s.treasury_principal;
                    let tuple = treasury.map(|destination| {
                        let op_nonce = s.next_op_nonce_at(timestamp_ns);
                        crate::state::BorrowMintTuple {
                            ledger: s.icusd_ledger_principal,
                            destination,
                            amount_e8s: routing.to_remainder.to_u64(),
                            memo: op_nonce.to_be_bytes(),
                            created_at_time_ns: crate::management::nonce_to_created_at_time(op_nonce),
                            op_nonce,
                        }
                    });
                    let phase = if treasury.is_some() {
                        crate::state::BorrowFeeMintPhase::SubmittedOrUnknown
                    } else {
                        crate::state::BorrowFeeMintPhase::TreasuryMissing
                    };
                    s.pending_borrow_fee_mints.insert(
                        journal.tuple.op_nonce,
                        crate::state::BorrowFeeMintJournal {
                            vault_id: journal.vault_id,
                            owner: journal.owner,
                            borrow_block_index: block_index,
                            borrow_op_nonce: journal.tuple.op_nonce,
                            fee_amount_e8s: fee_amount.to_u64(),
                            to_repay_e8s: routing.to_repay.to_u64(),
                            to_treasury_e8s: routing.to_remainder.to_u64(),
                            treasury,
                            tuple,
                            phase,
                            dispatch_attempt_count: Some(0),
                        },
                    );
                }
                s.pending_borrow_mints.remove(&journal.vault_id);
                if let Some((operation_id, collateral_block_index)) = collateral_completion {
                    s.complete_vault_operation(
                        &journal.owner,
                        operation_id,
                        crate::state::VaultOperationResult::OpenVaultAndBorrow {
                            vault_id: journal.vault_id,
                            block_index: collateral_block_index,
                            borrowed: true,
                            failure: None,
                        },
                    ).expect("validated compound journal completes with confirmed borrow debt");
                }
                crate::event::complete_borrow_interest_checkpoint(
                    s,
                    crate::event::BorrowInterestCheckpointKey::Legacy {
                        vault_id: journal.vault_id,
                        op_nonce: journal.tuple.op_nonce,
                    },
                );
                true
            });
            if !committed {
                return Err(ProtocolError::GenericError(format!(
                    "icUSD mint for vault #{} was confirmed at block {}, but its matching borrow journal was unavailable; operator reconciliation is required",
                    journal.vault_id, block_index
                )));
            }

            let fee = fee_amount;
            let fee_op_nonce = read_state(|s| {
                s.pending_borrow_fee_mints
                    .contains_key(&journal.tuple.op_nonce)
                    .then_some(journal.tuple.op_nonce)
            });
            post_commit(fee, fee_op_nonce).await;
            Ok(SuccessWithFee {
                block_index,
                fee_amount_paid: fee.to_u64(),
                collateral_amount_received: None,
                debt_liquidated_e8s: None, // SP-101
                stable_pulled_e6s: None,   // SP-110
                xrp_claim_id: None,
            })
}

#[cfg(test)]
mod borrow_mint_journal_tests {
    use super::*;
    use crate::state::{replace_state, BorrowMintJournal, BorrowMintPhase, BorrowMintTuple, State};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    #[test]
    fn sec19_recovery_receipt_is_not_reported_as_a_vault_credit() {
        let recovery = crate::state::AddMarginRecovery { vault_id: 99, block_index: 42, amount: 100,
            ledger: Principal::from_slice(&[42]), payout_operation_id: 123 };
        assert!(matches!(add_margin_recovery_error(recovery), ProtocolError::TemporarilyUnavailable(message)
            if message.contains("not added") && message.contains("123")));
        assert_eq!(add_margin_operation_response(&VaultOperationResult::AddMargin { vault_id: 99, block_index: 42 }).unwrap(), 42);
    }

    #[test]
    fn compound_lost_reply_after_debt_commit_replays_before_a_second_mint() {
        let owner = Principal::from_slice(&[0x41]);
        let ledger = Principal::from_slice(&[0x42]);
        let protocol = Principal::from_slice(&[0x43]);
        let request = crate::state::VaultCollateralPullRequest::OpenVaultAndBorrow {
            collateral_type: ledger,
            amount_e8s: 1_000,
            borrow_amount_e8s: 500,
        };
        let mut state = State::default();
        let mut collateral = crate::state::xrp_collateral_config(
            Ratio::new(rust_decimal_macros::dec!(0.005)),
            Ratio::new(rust_decimal_macros::dec!(0.01)),
            Ratio::new(rust_decimal_macros::dec!(1.0)),
        );
        collateral.ledger_canister_id = ledger;
        collateral.custody_kind = None;
        collateral.min_collateral_deposit = 0;
        state.collateral_configs.insert(ledger, collateral);
        let pull = state.prepare_vault_collateral_pull(owner, 1, request.clone(), ledger, protocol, 10, 88).unwrap();
        let submitted = state.mark_vault_collateral_pull_dispatched(&owner, &pull).unwrap();
        state.record_vault_pull_confirmed(&owner, &submitted, 33).unwrap();
        state.vault_id_to_vaults.insert(pull.vault_id, Vault {
            owner,
            borrowed_icusd_amount: ICUSD::new(0),
            collateral_amount: 1_000,
            vault_id: pull.vault_id,
            collateral_type: ledger,
            last_accrual_time: 88,
            accrued_interest: ICUSD::new(0),
            bot_processing: false,
        });
        state.mark_vault_operation_credited(&owner, 1, 33).unwrap();
        let borrow_journal = BorrowMintJournal {
            vault_id: pull.vault_id,
            owner,
            collateral_type: ledger,
            borrowed_amount_e8s: 500,
            fee_amount_e8s: 10,
            tuple: BorrowMintTuple {
                ledger: Principal::from_slice(&[0x44]),
                destination: owner,
                amount_e8s: 490,
                memo: [0x45; 16],
                created_at_time_ns: 99,
                op_nonce: 99,
            },
            phase: BorrowMintPhase::MintConfirmedHeld { block_index: 77 },
            history_floor: Some(20),
            absence_scan: None,
            dispatch_attempt_count: Some(1),
            typed_too_old: false,
        };
        state.pending_borrow_mints.insert(pull.vault_id, borrow_journal.clone());
        replace_state(state);

        // The confirmed ledger mint is already represented by block 77. The
        // post-commit hook stands in for the treasury await; it verifies that
        // debt and the terminal operation receipt are atomic before reply.
        let dispatch_count = Rc::new(Cell::new(1));
        let second_dispatch_count = dispatch_count.clone();
        let treasury_count = Rc::new(Cell::new(0));
        let treasury_seen = treasury_count.clone();
        let first_result = futures::executor::block_on(dispatch_borrow_mint_with_post_commit(
            borrow_journal,
            move |_| async move {
                second_dispatch_count.set(second_dispatch_count.get() + 1);
                panic!("confirmed mint must not dispatch a second time")
            },
            || 100,
            Some(1),
            move |fee, fee_op_nonce| async move {
                assert_eq!(fee, ICUSD::new(10));
                assert_eq!(fee_op_nonce, Some(99));
                crate::state::read_state(|s| {
                    assert_eq!(s.vault_id_to_vaults[&1].borrowed_icusd_amount, ICUSD::new(500));
                    assert!(!s.pending_borrow_mints.contains_key(&1));
                    let fee_row = &s.pending_borrow_fee_mints[&99];
                    assert_eq!(fee_row.borrow_block_index, 77);
                    assert_eq!(fee_row.to_repay_e8s + fee_row.to_treasury_e8s, 10);
                    assert_eq!(fee_row.phase, crate::state::BorrowFeeMintPhase::TreasuryMissing);
                    assert!(matches!(
                        s.vault_collateral_pull_journals[&owner].phase,
                        crate::state::VaultCollateralPullPhase::Completed {
                            result: crate::state::VaultOperationResult::OpenVaultAndBorrow { borrowed: true, .. }
                        }
                    ));
                });
                treasury_seen.set(treasury_seen.get() + 1);
            },
        ));
        assert!(first_result.is_ok());
        // Drop the successful callee result to model a lost top-level reply.
        drop(first_result);

        let completed_journal = crate::state::read_state(|s| s.vault_collateral_pull_journals[&owner].clone());
        let replay = completed_compound_operation_response(&completed_journal, 1, &request)
            .expect("same operation ID must return its saved result");
        assert!(matches!(replay, Ok(OpenVaultSuccess { vault_id: 1, block_index: 33 })));
        assert_eq!(dispatch_count.get(), 1, "same operation ID cannot mint twice");
        assert_eq!(treasury_count.get(), 1, "terminal replay does not reenter post-commit work");
        crate::state::read_state(|s| assert_eq!(s.vault_id_to_vaults[&1].borrowed_icusd_amount, ICUSD::new(500)));
    }

    #[test]
    fn compound_receipt_recovery_uses_only_the_matching_collateral_operation() {
        let owner = Principal::from_slice(&[0x51]);
        let collateral_type = Principal::from_slice(&[0x52]);
        let protocol = Principal::from_slice(&[0x53]);
        let request = crate::state::VaultCollateralPullRequest::OpenVaultAndBorrow {
            collateral_type,
            amount_e8s: 1_000,
            borrow_amount_e8s: 500,
        };
        let mut state = State::default();
        let mut config = crate::state::xrp_collateral_config(
            Ratio::new(rust_decimal_macros::dec!(0.005)),
            Ratio::new(rust_decimal_macros::dec!(0.01)),
            Ratio::new(rust_decimal_macros::dec!(1.0)),
        );
        config.ledger_canister_id = collateral_type;
        config.custody_kind = None;
        config.min_collateral_deposit = 0;
        state.collateral_configs.insert(collateral_type, config);
        let pull = state
            .prepare_vault_collateral_pull(owner, 1, request, collateral_type, protocol, 10, 88)
            .unwrap();
        let submitted = state.mark_vault_collateral_pull_dispatched(&owner, &pull).unwrap();
        state.record_vault_pull_confirmed(&owner, &submitted, 33).unwrap();
        state.vault_id_to_vaults.insert(
            pull.vault_id,
            Vault {
                owner,
                borrowed_icusd_amount: ICUSD::new(0),
                collateral_amount: 1_000,
                vault_id: pull.vault_id,
                collateral_type,
                last_accrual_time: 88,
                accrued_interest: ICUSD::new(0),
                bot_processing: false,
            },
        );
        state.mark_vault_operation_credited(&owner, 1, 33).unwrap();
        let borrow = BorrowMintJournal {
            vault_id: pull.vault_id,
            owner,
            collateral_type,
            borrowed_amount_e8s: 500,
            fee_amount_e8s: 0,
            tuple: BorrowMintTuple {
                ledger: Principal::from_slice(&[0x54]),
                destination: owner,
                amount_e8s: 500,
                memo: [0x55; 16],
                created_at_time_ns: 99,
                op_nonce: 99,
            },
            phase: BorrowMintPhase::MintConfirmedHeld { block_index: 77 },
            history_floor: Some(20),
            absence_scan: None,
            dispatch_attempt_count: Some(1),
            typed_too_old: false,
        };
        state.pending_borrow_mints.insert(pull.vault_id, borrow.clone());
        replace_state(state);

        assert!(compound_borrow_retry_guard(owner, 2, &pull).is_err());
        crate::state::mutate_state(|s| {
            s.pending_borrow_mints
                .get_mut(&pull.vault_id)
                .unwrap()
                .borrowed_amount_e8s += 1;
        });
        assert!(compound_borrow_retry_guard(owner, 1, &pull).is_err());
        crate::state::mutate_state(|s| {
            s.pending_borrow_mints.insert(pull.vault_id, borrow.clone());
        });
        assert!(VaultLiquidationGuard::new(pull.vault_id).is_err());
        let retry_guard = compound_borrow_retry_guard(owner, 1, &pull)
            .expect("only the exact pending compound borrow may retry through the vault lock");
        drop(retry_guard);

        // The former unbound recovery path must stay blocked and leave the
        // confirmed mint held until the matching operation ID is supplied.
        let unbound = futures::executor::block_on(borrow_from_vault_internal_with(
            owner,
            VaultArg {
                vault_id: pull.vault_id,
                amount: 500,
            },
            |_| async { panic!("confirmed mint must not dispatch") },
            || 100,
            |_| async { panic!("held mint needs no history read") },
            None,
        ));
        assert!(matches!(
            unbound,
            Err(ProtocolError::TemporarilyUnavailable(_))
        ));
        crate::state::read_state(|s| {
            assert_eq!(
                s.vault_id_to_vaults[&pull.vault_id].borrowed_icusd_amount,
                ICUSD::new(0)
            );
            assert_eq!(s.pending_borrow_mints.get(&pull.vault_id), Some(&borrow));
        });

        let operation_id = compound_operation_id_for_borrow_recovery(&borrow);
        assert_eq!(operation_id, Some(1));
        let mut wrong_amount = borrow.clone();
        wrong_amount.borrowed_amount_e8s += 1;
        assert_eq!(
            compound_operation_id_for_borrow_recovery(&wrong_amount),
            None
        );
        let mut wrong_collateral = borrow.clone();
        wrong_collateral.collateral_type = Principal::from_slice(&[0x56]);
        assert_eq!(
            compound_operation_id_for_borrow_recovery(&wrong_collateral),
            None
        );

        let recovered = futures::executor::block_on(borrow_from_vault_internal_with(
            owner,
            VaultArg {
                vault_id: pull.vault_id,
                amount: 500,
            },
            |_| async { panic!("confirmed mint must not dispatch") },
            || 100,
            |_| async { panic!("held mint needs no history read") },
            operation_id,
        ));
        assert!(recovered.is_ok());
        crate::state::read_state(|s| {
            assert_eq!(
                s.vault_id_to_vaults[&pull.vault_id].borrowed_icusd_amount,
                ICUSD::new(500)
            );
            assert!(!s.pending_borrow_mints.contains_key(&pull.vault_id));
            assert!(matches!(
                s.vault_collateral_pull_journals[&owner].phase,
                crate::state::VaultCollateralPullPhase::Completed {
                    result: crate::state::VaultOperationResult::OpenVaultAndBorrow {
                        vault_id: 1,
                        block_index: 33,
                        borrowed: true,
                        failure: None,
                    }
                }
            ));
        });
    }

    #[test]
    fn receipt_recovery_authorizes_only_owner_or_configured_developer_and_keeps_owner_attribution()
    {
        let owner = Principal::from_slice(&[0x61]);
        let developer = Principal::from_slice(&[0x62]);
        let stranger = Principal::from_slice(&[0x63]);
        let journal = BorrowMintJournal {
            vault_id: 7,
            owner,
            collateral_type: Principal::from_slice(&[0x64]),
            borrowed_amount_e8s: 500,
            fee_amount_e8s: 0,
            tuple: BorrowMintTuple {
                ledger: Principal::from_slice(&[0x65]),
                destination: owner,
                amount_e8s: 500,
                memo: [0x66; 16],
                created_at_time_ns: 123,
                op_nonce: 88,
            },
            phase: BorrowMintPhase::ReceiptRecoveryRequired,
            history_floor: None,
            absence_scan: None,
                dispatch_attempt_count: None,
                typed_too_old: false,
        };

        assert!(
            matches!(borrow_mint_recovery_owner(owner, &journal, developer), Ok(p) if p == owner)
        );
        assert!(
            matches!(borrow_mint_recovery_owner(developer, &journal, developer), Ok(p) if p == owner)
        );
        assert!(matches!(
            borrow_mint_recovery_owner(stranger, &journal, developer),
            Err(ProtocolError::CallerNotOwner)
        ));
        assert!(matches!(
            borrow_mint_recovery_owner(Principal::anonymous(), &journal, Principal::anonymous()),
            Err(ProtocolError::CallerNotOwner)
        ));
        assert!(matches!(
            borrow_mint_recovery_owner(developer, &journal, stranger),
            Err(ProtocolError::CallerNotOwner)
        ));
        // Re-reading a changed developer principal after an await denies the
        // formerly configured developer before any journal commit.
        assert!(matches!(
            borrow_mint_recovery_owner(developer, &journal, Principal::from_slice(&[0x67])),
            Err(ProtocolError::CallerNotOwner)
        ));
        assert!(validate_borrow_mint_recovery_journal(&journal).is_ok());
        let mut wrong_recipient = journal.clone();
        wrong_recipient.tuple.destination = developer;
        assert!(validate_borrow_mint_recovery_journal(&wrong_recipient).is_err());
        let mut wrong_net = journal.clone();
        wrong_net.tuple.amount_e8s += 1;
        assert!(validate_borrow_mint_recovery_journal(&wrong_net).is_err());
    }

    #[test]
    fn receipt_recovery_phase_selection_resumes_only_the_exact_confirmed_block() {
        assert!(matches!(
            borrow_mint_receipt_recovery_action(
                &BorrowMintPhase::ReceiptRecoveryRequired,
                77,
            ),
            Ok(BorrowMintReceiptRecoveryAction::VerifyCandidate)
        ));
        assert!(matches!(
            borrow_mint_receipt_recovery_action(
                &BorrowMintPhase::MintConfirmedHeld { block_index: 77 },
                77,
            ),
            Ok(BorrowMintReceiptRecoveryAction::ResumeHeldCommit)
        ));
        assert!(borrow_mint_receipt_recovery_action(
            &BorrowMintPhase::MintConfirmedHeld { block_index: 77 },
            78,
        )
        .is_err());
        assert!(matches!(
            borrow_mint_receipt_recovery_action(&BorrowMintPhase::SubmittedOrUnknown, 77),
            Ok(BorrowMintReceiptRecoveryAction::VerifyCandidate)
        ));
    }

    #[test]
    fn commit_then_error_retries_exact_tuple_and_records_debt_once() {
        let owner = Principal::from_slice(&[0x41]);
        let ledger = Principal::from_slice(&[0x42]);
        let mut state = State::from(crate::InitArg {
            xrc_principal: Principal::anonymous(),
            icusd_ledger_principal: ledger,
            icp_ledger_principal: Principal::anonymous(),
            fee_e8s: 0,
            developer_principal: Principal::anonymous(),
            treasury_principal: None,
            stability_pool_principal: None,
            ckusdt_ledger_principal: None,
            ckusdc_ledger_principal: None,
        });
        state.min_icusd_amount = ICUSD::new(0);
        let collateral_type = state.icp_collateral_type();
        if let Some(config) = state.collateral_configs.get_mut(&collateral_type) {
            config.last_price = Some(100.0);
        }
        state.open_vault(Vault {
            owner,
            borrowed_icusd_amount: ICUSD::new(0),
            collateral_amount: 10_000_000_000,
            vault_id: 9001,
            collateral_type,
            last_accrual_time: 0,
            accrued_interest: ICUSD::new(0),
            bot_processing: false,
        });

        replace_state(state);

        // Simulate the ledger committing block 77 but losing the reply. The
        // call exercises the borrow validation, durable reservation, dispatch,
        // and callback commit path; the retry is normalized from Duplicate to
        // Ok(77), just as the production management adapter does.
        let ledger_commit: Rc<RefCell<Option<(BorrowMintTuple, u64)>>> =
            Rc::new(RefCell::new(None));
        let first_commit = ledger_commit.clone();
        let first_guard = VaultLiquidationGuard::new(9001).expect("first borrow acquires vault");
        let first = futures::executor::block_on(borrow_from_vault_internal_with(
            owner,
            VaultArg {
                vault_id: 9001,
                amount: 1_000,
            },
            move |submitted| async move {
                *first_commit.borrow_mut() = Some((submitted, 77));
                Err(icrc_ledger_types::icrc1::transfer::TransferError::TemporarilyUnavailable)
            },
            || 10_000_000_000,
            |_| async { Ok(0) },
            None,
        ));
        drop(first_guard);
        assert!(matches!(first, Err(ProtocolError::GenericError(_))));
        let committed_tuple = ledger_commit
            .borrow()
            .as_ref()
            .expect("first ledger call committed before its reply was lost")
            .0
            .clone();
        crate::state::read_state(|s| {
            assert_eq!(
                s.vault_id_to_vaults[&9001].borrowed_icusd_amount,
                ICUSD::new(0)
            );
            assert_eq!(
                s.pending_borrow_mints[&9001].tuple,
                committed_tuple,
                "the exact tuple must persist before retry"
            );
        });
        let discovered = crate::state::pending_borrow_mint_statuses(owner);
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0].vault_id, 9001);
        assert_eq!(discovered[0].borrowed_amount_e8s, 1_000);
        assert_eq!(
            discovered[0].phase,
            crate::state::BorrowMintPhase::SubmittedOrUnknown
        );

        let second_commit = ledger_commit.clone();
        let retry_guard = VaultLiquidationGuard::new_for_borrow_retry(9001)
            .expect("borrow retry can reacquire its unresolved vault");
        let second = futures::executor::block_on(borrow_from_vault_internal_with(
            owner,
            VaultArg {
                vault_id: 9001,
                amount: 1_000,
            },
            move |submitted| async move {
                let committed = second_commit
                    .borrow()
                    .clone()
                    .expect("first send committed");
                assert_eq!(
                    submitted, committed.0,
                    "retry must preserve the exact ledger tuple"
                );
                // The ledger reports Duplicate, proving the original mint
                // committed. Simulate an intervening admin edit that makes
                // immediate debt attribution unsafe; this must remain held.
                mutate_state(|s| {
                    s.vault_id_to_vaults.get_mut(&9001).unwrap().collateral_type =
                        Principal::from_slice(&[0x99]);
                });
                Ok(committed.1)
            },
            || 20_000_000_000,
            |_| async { Ok(0) },
            None,
        ));
        drop(retry_guard);
        assert!(matches!(second, Err(ProtocolError::GenericError(_))));
        let held = crate::state::pending_borrow_mint_statuses(owner);
        assert_eq!(held.len(), 1);
        assert_eq!(
            held[0].phase,
            crate::state::BorrowMintPhase::MintConfirmedHeld { block_index: 77 }
        );
        mutate_state(|s| {
            s.vault_id_to_vaults.get_mut(&9001).unwrap().collateral_type = collateral_type;
        });

        let retry_guard = VaultLiquidationGuard::new_for_borrow_retry(9001)
            .expect("confirmed mint journal remains retryable");
        let third = futures::executor::block_on(borrow_from_vault_internal_with(
            owner,
            VaultArg {
                vault_id: 9001,
                amount: 1_000,
            },
            |_| async {
                panic!("a confirmed-held mint must not be submitted to the ledger again")
            },
            || 30_000_000_000,
            |_| async { Ok(0) },
            None,
        ));
        drop(retry_guard);
        assert_eq!(third.expect("confirmed mint applies debt").block_index, 77);
        crate::state::read_state(|s| {
            assert_eq!(
                s.vault_id_to_vaults[&9001].borrowed_icusd_amount,
                ICUSD::new(1_000)
            );
            assert!(!s.pending_borrow_mints.contains_key(&9001));
        });
    }

    #[test]
    fn too_old_requires_positive_receipt_and_never_resubmits_the_mint() {
        let owner = Principal::from_slice(&[0x51]);
        let journal = BorrowMintJournal {
            vault_id: 99,
            owner,
            collateral_type: Principal::from_slice(&[0x52]),
            borrowed_amount_e8s: 500,
            fee_amount_e8s: 0,
            tuple: BorrowMintTuple {
                ledger: Principal::from_slice(&[0x53]),
                destination: owner,
                amount_e8s: 500,
                memo: [0x54; 16],
                created_at_time_ns: 123,
                op_nonce: 88,
            },
            phase: BorrowMintPhase::SubmittedOrUnknown,
            history_floor: None,
            absence_scan: None,
                dispatch_attempt_count: None,
                typed_too_old: false,
        };
        let mut state = State::default();
        state.pending_borrow_mints.insert(99, journal.clone());
        replace_state(state);

        let sends = Rc::new(Cell::new(0));
        let first_sends = sends.clone();
        let first = futures::executor::block_on(dispatch_borrow_mint_with(
            journal,
            move |_| async move {
                first_sends.set(first_sends.get() + 1);
                Err(icrc_ledger_types::icrc1::transfer::TransferError::TooOld)
            },
            || 1,
            None,
        ));
        assert!(matches!(first, Err(ProtocolError::GenericError(_))));
        assert_eq!(sends.get(), 1);
        let held = crate::state::read_state(|s| s.pending_borrow_mints[&99].clone());
        assert_eq!(held.phase, BorrowMintPhase::ReceiptRecoveryRequired);

        let retry_sends = sends.clone();
        let retry = futures::executor::block_on(dispatch_borrow_mint_with(
            held,
            move |_| async move {
                retry_sends.set(retry_sends.get() + 1);
                Err(icrc_ledger_types::icrc1::transfer::TransferError::TemporarilyUnavailable)
            },
            || 2,
            None,
        ));
        assert!(matches!(retry, Err(ProtocolError::GenericError(_))));
        assert_eq!(sends.get(), 1, "TooOld must permanently disable mint resubmission");
        assert_eq!(
            crate::state::pending_borrow_mint_statuses(owner)[0].phase,
            BorrowMintPhase::ReceiptRecoveryRequired
        );
    }

    #[test]
    fn retry_no_effect_error_cannot_clear_a_journal_after_an_ambiguous_attempt() {
        let owner = Principal::from_slice(&[0x71]);
        let journal = BorrowMintJournal {
            vault_id: 101, owner, collateral_type: Principal::from_slice(&[0x72]),
            borrowed_amount_e8s: 500, fee_amount_e8s: 0,
            tuple: BorrowMintTuple { ledger: Principal::from_slice(&[0x73]), destination: owner,
                amount_e8s: 500, memo: [8; 16], created_at_time_ns: 123, op_nonce: 8 },
            phase: BorrowMintPhase::SubmittedOrUnknown, history_floor: Some(20),
            absence_scan: None, dispatch_attempt_count: Some(1), typed_too_old: false,
        };
        let mut state = State::default();
        state.pending_borrow_mints.insert(101, journal.clone());
        replace_state(state);
        let result = futures::executor::block_on(dispatch_borrow_mint_with(
            journal, |_| async { Err(icrc_ledger_types::icrc1::transfer::TransferError::BadFee { expected_fee: candid::Nat::from(1u64) }) }, || 1, None,
        ));
        assert!(matches!(result, Err(ProtocolError::GenericError(_))));
        crate::state::read_state(|s| {
            let held = &s.pending_borrow_mints[&101];
            assert_eq!(held.phase, BorrowMintPhase::ReceiptRecoveryRequired);
            assert_eq!(held.dispatch_attempt_count, Some(2));
            assert!(!held.typed_too_old);
            assert!(held.absence_scan.is_none());
        });
    }

    #[test]
    fn fee_outbox_retries_exact_tuple_then_retries_notification_without_remint() {
        use crate::state::{BorrowFeeMintJournal, BorrowFeeMintPhase};
        let owner = Principal::from_slice(&[0x81]);
        let treasury = Principal::from_slice(&[0x82]);
        let tuple = BorrowMintTuple {
            ledger: Principal::from_slice(&[0x83]), destination: treasury,
            amount_e8s: 90, memo: [0x84; 16], created_at_time_ns: 123, op_nonce: 200,
        };
        let journal = BorrowFeeMintJournal {
            vault_id: 7, owner, borrow_block_index: 44, borrow_op_nonce: 99,
            fee_amount_e8s: 100, to_repay_e8s: 10, to_treasury_e8s: 90,
            treasury: Some(treasury), tuple: Some(tuple.clone()),
            phase: BorrowFeeMintPhase::SubmittedOrUnknown, dispatch_attempt_count: Some(0),
        };
        let mut state = State::default();
        state.pending_borrow_fee_mints.insert(99, journal);
        replace_state(state);

        let sent = Rc::new(Cell::new(0));
        let first_sent = sent.clone();
        let first_tuple = tuple.clone();
        let first = futures::executor::block_on(drive_pending_borrow_fee_mint_with(
            99,
            move |submitted| async move {
                assert_eq!(submitted, first_tuple);
                first_sent.set(first_sent.get() + 1);
                Err(icrc_ledger_types::icrc1::transfer::TransferError::TemporarilyUnavailable)
            },
            |_, _, _| async { panic!("ambiguous mint cannot notify before a receipt") },
        ));
        assert!(matches!(first, Err(ProtocolError::TemporarilyUnavailable(_))));

        let retry_sent = sent.clone();
        let retry_tuple = tuple.clone();
        let first_notification = Rc::new(Cell::new(0));
        let notification_count = first_notification.clone();
        let retry = futures::executor::block_on(drive_pending_borrow_fee_mint_with(
            99,
            move |submitted| async move {
                assert_eq!(submitted, retry_tuple);
                retry_sent.set(retry_sent.get() + 1);
                Ok(88)
            },
            move |recipient, amount, block| async move {
                assert_eq!(recipient, treasury); assert_eq!(amount, 90); assert_eq!(block, 88);
                notification_count.set(notification_count.get() + 1);
                Err("reply lost after treasury recording".into())
            },
        ));
        assert!(matches!(retry, Err(ProtocolError::TemporarilyUnavailable(_))));
        crate::state::read_state(|s| assert_eq!(s.pending_borrow_fee_mints[&99].phase,
            BorrowFeeMintPhase::NotificationPending { mint_block_index: 88 }));

        let retry_notification_count = first_notification.clone();
        let finished = futures::executor::block_on(drive_pending_borrow_fee_mint_with(
            99,
            |_| async { panic!("notification retry must not remint") },
            move |recipient, amount, block| async move {
                assert_eq!(recipient, treasury); assert_eq!(amount, 90); assert_eq!(block, 88);
                retry_notification_count.set(retry_notification_count.get() + 1);
                Ok(5)
            },
        ));
        assert!(finished.is_ok());
        assert_eq!(sent.get(), 2, "both attempts must use the exact same operation tuple");
        assert_eq!(first_notification.get(), 2);
        crate::state::read_state(|s| assert!(!s.pending_borrow_fee_mints.contains_key(&99)));
    }

    #[test]
    fn fee_outbox_too_old_stays_held_and_never_dispatches_again() {
        use crate::state::{BorrowFeeMintJournal, BorrowFeeMintPhase};
        let owner = Principal::from_slice(&[0x91]);
        let treasury = Principal::from_slice(&[0x92]);
        let tuple = BorrowMintTuple { ledger: Principal::from_slice(&[0x93]), destination: treasury,
            amount_e8s: 9, memo: [0x94; 16], created_at_time_ns: 123, op_nonce: 201 };
        let journal = BorrowFeeMintJournal {
            vault_id: 8, owner, borrow_block_index: 45, borrow_op_nonce: 100,
            fee_amount_e8s: 10, to_repay_e8s: 1, to_treasury_e8s: 9, treasury: Some(treasury),
            tuple: Some(tuple), phase: BorrowFeeMintPhase::SubmittedOrUnknown,
            dispatch_attempt_count: Some(0),
        };
        let mut state = State::default(); state.pending_borrow_fee_mints.insert(100, journal); replace_state(state);
        let sends = Rc::new(Cell::new(0)); let sent = sends.clone();
        let first = futures::executor::block_on(drive_pending_borrow_fee_mint_with(
            100,
            move |_| async move { sent.set(sent.get() + 1); Err(icrc_ledger_types::icrc1::transfer::TransferError::TooOld) },
            |_, _, _| async { panic!("TooOld is not a receipt") },
        ));
        assert!(matches!(first, Err(ProtocolError::GenericError(_))));
        let retry = futures::executor::block_on(drive_pending_borrow_fee_mint_with(
            100,
            |_| async { panic!("TooOld permanently disables resubmission") },
            |_, _, _| async { panic!("receipt is required before notification") },
        ));
        assert!(matches!(retry, Err(ProtocolError::GenericError(_))));
        assert_eq!(sends.get(), 1);
        crate::state::read_state(|s| assert_eq!(s.pending_borrow_fee_mints[&100].phase,
            BorrowFeeMintPhase::ReceiptRecoveryRequired));
    }

    #[test]
    fn fee_outbox_rejects_overflowing_split_before_dispatch() {
        use crate::state::{BorrowFeeMintJournal, BorrowFeeMintPhase};
        let owner = Principal::from_slice(&[0x95]);
        let treasury = Principal::from_slice(&[0x96]);
        let journal = BorrowFeeMintJournal {
            vault_id: 9,
            owner,
            borrow_block_index: 46,
            borrow_op_nonce: 101,
            fee_amount_e8s: u64::MAX,
            to_repay_e8s: u64::MAX,
            to_treasury_e8s: 1,
            treasury: Some(treasury),
            tuple: Some(BorrowMintTuple {
                ledger: Principal::from_slice(&[0x97]),
                destination: treasury,
                amount_e8s: 1,
                memo: [0x98; 16],
                created_at_time_ns: 124,
                op_nonce: 202,
            }),
            phase: BorrowFeeMintPhase::SubmittedOrUnknown,
            dispatch_attempt_count: Some(0),
        };
        let mut state = State::default();
        state.pending_borrow_fee_mints.insert(101, journal);
        replace_state(state);
        let result = futures::executor::block_on(drive_pending_borrow_fee_mint_with(
            101,
            |_| async { panic!("invalid fee split must be rejected before mint dispatch") },
            |_, _, _| async { panic!("invalid fee split must not notify treasury") },
        ));
        assert!(matches!(result, Err(ProtocolError::GenericError(message)) if message.contains("inconsistent")));
    }

    #[test]
    fn fee_outbox_key_mismatch_blocks_both_dispatch_and_notification() {
        use crate::state::{BorrowFeeMintJournal, BorrowFeeMintPhase};
        let owner = Principal::from_slice(&[0x99]);
        let treasury = Principal::from_slice(&[0x9a]);
        let mut journal = BorrowFeeMintJournal {
            vault_id: 10,
            owner,
            borrow_block_index: 47,
            borrow_op_nonce: 111,
            fee_amount_e8s: 10,
            to_repay_e8s: 2,
            to_treasury_e8s: 8,
            treasury: Some(treasury),
            tuple: Some(BorrowMintTuple {
                ledger: Principal::from_slice(&[0x9b]),
                destination: treasury,
                amount_e8s: 8,
                memo: [0x9c; 16],
                created_at_time_ns: 125,
                op_nonce: 203,
            }),
            phase: BorrowFeeMintPhase::SubmittedOrUnknown,
            dispatch_attempt_count: Some(0),
        };

        let mut state = State::default();
        state.pending_borrow_fee_mints.insert(110, journal.clone());
        replace_state(state);
        let dispatch_result = futures::executor::block_on(drive_pending_borrow_fee_mint_with(
            110,
            |_| async { panic!("row key mismatch must block mint dispatch") },
            |_, _, _| async { panic!("row key mismatch must block treasury notification") },
        ));
        assert!(matches!(dispatch_result, Err(ProtocolError::GenericError(message)) if message.contains("key")));

        journal.phase = BorrowFeeMintPhase::NotificationPending { mint_block_index: 88 };
        let mut state = State::default();
        state.pending_borrow_fee_mints.insert(110, journal);
        replace_state(state);
        let notification_result = futures::executor::block_on(drive_pending_borrow_fee_mint_with(
            110,
            |_| async { panic!("notification retry must not mint") },
            |_, _, _| async { panic!("row key mismatch must block treasury notification") },
        ));
        assert!(matches!(notification_result, Err(ProtocolError::GenericError(message)) if message.contains("key")));
    }

    #[test]
    fn revoked_developer_cannot_advance_confirmed_mint_or_notify_treasury() {
        use crate::state::{BorrowFeeMintJournal, BorrowFeeMintPhase};
        let owner = Principal::from_slice(&[0xa4]);
        let developer = Principal::from_slice(&[0xa5]);
        let replacement_developer = Principal::from_slice(&[0xa6]);
        let treasury = Principal::from_slice(&[0xa7]);
        let journal = BorrowFeeMintJournal {
            vault_id: 11,
            owner,
            borrow_block_index: 48,
            borrow_op_nonce: 112,
            fee_amount_e8s: 10,
            to_repay_e8s: 2,
            to_treasury_e8s: 8,
            treasury: Some(treasury),
            tuple: Some(BorrowMintTuple {
                ledger: Principal::from_slice(&[0xa8]),
                destination: treasury,
                amount_e8s: 8,
                memo: [0xa9; 16],
                created_at_time_ns: 126,
                op_nonce: 204,
            }),
            phase: BorrowFeeMintPhase::SubmittedOrUnknown,
            dispatch_attempt_count: Some(0),
        };
        let mut state = State::default();
        state.developer_principal = developer;
        state.pending_borrow_fee_mints.insert(112, journal);
        replace_state(state);

        let result = futures::executor::block_on(drive_pending_borrow_fee_mint_with_developer_guard(
            112,
            move |_| async move {
                crate::state::mutate_state(|state| {
                    state.developer_principal = replacement_developer;
                });
                Ok(89)
            },
            |_, _, _| async { panic!("revoked developer must not notify Treasury") },
            Some(developer),
        ));

        assert!(matches!(result, Err(ProtocolError::CallerNotOwner)));
        crate::state::read_state(|state| {
            let row = &state.pending_borrow_fee_mints[&112];
            assert_eq!(row.phase, BorrowFeeMintPhase::SubmittedOrUnknown);
            assert_eq!(row.dispatch_attempt_count, Some(1));
            assert_eq!(state.developer_principal, replacement_developer);
        });
    }

    #[test]
    fn fee_recovery_authority_is_owner_or_non_anonymous_developer_only() {
        use crate::state::{BorrowFeeMintJournal, BorrowFeeMintPhase};
        let owner = Principal::from_slice(&[0xa1]); let developer = Principal::from_slice(&[0xa2]);
        let journal = BorrowFeeMintJournal { vault_id: 1, owner, borrow_block_index: 2, borrow_op_nonce: 3,
            fee_amount_e8s: 1, to_repay_e8s: 0, to_treasury_e8s: 1, treasury: None, tuple: None,
            phase: BorrowFeeMintPhase::TreasuryMissing, dispatch_attempt_count: Some(0) };
        assert!(borrow_fee_recovery_authorized(owner, &journal, developer).is_ok());
        assert!(borrow_fee_recovery_authorized(developer, &journal, developer).is_ok());
        assert!(borrow_fee_recovery_authorized(Principal::anonymous(), &journal, Principal::anonymous()).is_err());
        assert!(borrow_fee_recovery_authorized(Principal::from_slice(&[0xa3]), &journal, developer).is_err());
    }
}

fn borrow_fee_recovery_authorized(
    caller: Principal,
    journal: &crate::state::BorrowFeeMintJournal,
    developer: Principal,
) -> Result<(), ProtocolError> {
    if caller == journal.owner || (caller != Principal::anonymous() && caller == developer) {
        Ok(())
    } else {
        Err(ProtocolError::CallerNotOwner)
    }
}

/// Retry the exact persisted borrowing-fee mint tuple, or its idempotent
/// treasury notification. The source borrow nonce identifies the outbox row.
pub async fn bind_and_retry_missing_borrow_fee_treasury(
    borrow_op_nonce: u128,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard = GuardPrincipal::new(caller, &format!("borrow_fee_{borrow_op_nonce}"))?;
    let developer = read_state(|s| s.developer_principal);
    if caller == Principal::anonymous() || caller != developer {
        guard.fail();
        return Err(ProtocolError::CallerNotOwner);
    }
    let timestamp_ns = ic_cdk::api::time();
    if let Err(error) = mutate_state(|s| {
        let Some(treasury) = s.treasury_principal else {
            return Err(ProtocolError::GenericError("treasury principal is not configured".into()));
        };
        let Some(current) = s.pending_borrow_fee_mints.get(&borrow_op_nonce).cloned() else {
            return Err(ProtocolError::GenericError("no pending borrowing-fee mint".into()));
        };
        if current.phase != crate::state::BorrowFeeMintPhase::TreasuryMissing
            || current.treasury.is_some()
            || current.tuple.is_some()
            || current.to_treasury_e8s == 0
        {
            return Err(ProtocolError::GenericError("fee row is not awaiting an explicit treasury binding".into()));
        }
        let op_nonce = s.next_op_nonce_at(timestamp_ns);
        let tuple = crate::state::BorrowMintTuple {
            ledger: s.icusd_ledger_principal,
            destination: treasury,
            amount_e8s: current.to_treasury_e8s,
            memo: op_nonce.to_be_bytes(),
            created_at_time_ns: crate::management::nonce_to_created_at_time(op_nonce),
            op_nonce,
        };
        let Some(row) = s.pending_borrow_fee_mints.get_mut(&borrow_op_nonce) else {
            return Err(ProtocolError::TemporarilyUnavailable("fee row changed during treasury binding".into()));
        };
        if *row != current {
            return Err(ProtocolError::TemporarilyUnavailable("fee row changed during treasury binding".into()));
        }
        row.treasury = Some(treasury);
        row.tuple = Some(tuple);
        row.phase = crate::state::BorrowFeeMintPhase::SubmittedOrUnknown;
        row.dispatch_attempt_count = Some(0);
        Ok(())
    }) {
        guard.fail();
        return Err(error);
    }
    match drive_pending_borrow_fee_mint_for_recovery(borrow_op_nonce, Some(caller)).await {
        Ok(()) => { guard.complete(); Ok(()) }
        Err(error) => { guard.fail(); Err(error) }
    }
}

pub async fn retry_pending_borrow_fee_mint(
    borrow_op_nonce: u128,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard = GuardPrincipal::new(caller, &format!("borrow_fee_{borrow_op_nonce}"))?;
    let Some(journal) = read_state(|s| s.pending_borrow_fee_mints.get(&borrow_op_nonce).cloned()) else {
        guard.fail();
        return Err(ProtocolError::GenericError("no pending borrowing-fee mint".into()));
    };
    let developer = read_state(|s| s.developer_principal);
    if let Err(error) = borrow_fee_recovery_authorized(caller, &journal, developer) {
        guard.fail();
        return Err(error);
    }
    let developer_guard = (caller != journal.owner).then_some(caller);
    match drive_pending_borrow_fee_mint_for_recovery(borrow_op_nonce, developer_guard).await {
        Ok(()) => { guard.complete(); Ok(()) }
        Err(error) => { guard.fail(); Err(error) }
    }
}

/// Reconcile an ambiguous borrowing-fee mint only from an exact direct
/// ICRC-3 receipt. A candidate index is untrusted input and never authorizes a
/// fresh mint tuple or destination change.
pub async fn reconcile_pending_borrow_fee_mint_from_block(
    borrow_op_nonce: u128,
    candidate_block_index: u64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard = GuardPrincipal::new(caller, &format!("borrow_fee_{borrow_op_nonce}"))?;
    let Some(journal) = read_state(|s| s.pending_borrow_fee_mints.get(&borrow_op_nonce).cloned()) else {
        guard.fail();
        return Err(ProtocolError::GenericError("no pending borrowing-fee mint".into()));
    };
    let developer = read_state(|s| s.developer_principal);
    if let Err(error) = borrow_fee_recovery_authorized(caller, &journal, developer) {
        guard.fail();
        return Err(error);
    }
    if let Err(error) = validate_borrow_fee_outbox_row(borrow_op_nonce, &journal) {
        guard.fail();
        return Err(ProtocolError::GenericError(error));
    }
    let Some(tuple) = journal.tuple.as_ref() else {
        guard.fail();
        return Err(ProtocolError::GenericError("borrowing-fee row has no frozen mint tuple".into()));
    };
    let already_confirmed = match journal.phase {
        crate::state::BorrowFeeMintPhase::NotificationPending { mint_block_index } => {
            if candidate_block_index != mint_block_index {
                guard.fail();
                return Err(ProtocolError::GenericError("candidate differs from the confirmed fee mint block".into()));
            }
            true
        }
        crate::state::BorrowFeeMintPhase::SubmittedOrUnknown
        | crate::state::BorrowFeeMintPhase::ReceiptRecoveryRequired => false,
        crate::state::BorrowFeeMintPhase::TreasuryMissing => {
            guard.fail();
            return Err(ProtocolError::GenericError("treasury destination was missing at debt commit".into()));
        }
    };
    if !already_confirmed {
        if let Err(error) = crate::icrc3_proof::verify_icrc3_borrow_mint_block(
            tuple.ledger,
            candidate_block_index,
            tuple,
        ).await {
            guard.fail();
            return Err(ProtocolError::GenericError(format!(
                "candidate ICRC-3 block does not prove the exact borrowing-fee mint; row remains held: {error}"
            )));
        }
    }
    // Developer authorization may change while the ledger proof call is
    // outstanding. Recheck the current configured authority after that await
    // and before advancing the durable row or contacting treasury.
    let current_developer = read_state(|s| s.developer_principal);
    if let Err(error) = borrow_fee_recovery_authorized(caller, &journal, current_developer) {
        guard.fail();
        return Err(error);
    }
    let confirmed = mutate_state(|s| {
        let Some(current) = s.pending_borrow_fee_mints.get_mut(&borrow_op_nonce) else { return false; };
        if current != &journal { return false; }
        current.phase = crate::state::BorrowFeeMintPhase::NotificationPending {
            mint_block_index: candidate_block_index,
        };
        true
    });
    if !confirmed {
        guard.fail();
        return Err(ProtocolError::TemporarilyUnavailable("borrowing-fee row changed during receipt proof".into()));
    }
    let developer_guard = (caller != journal.owner).then_some(caller);
    match drive_pending_borrow_fee_mint_for_recovery(borrow_op_nonce, developer_guard).await {
        Ok(()) => { guard.complete(); Ok(()) }
        Err(error) => { guard.fail(); Err(error) }
    }
}

fn borrow_mint_recovery_owner(
    caller: Principal,
    journal: &crate::state::BorrowMintJournal,
    developer: Principal,
) -> Result<Principal, ProtocolError> {
    if caller == journal.owner || (caller != Principal::anonymous() && caller == developer) {
        Ok(journal.owner)
    } else {
        Err(ProtocolError::CallerNotOwner)
    }
}

fn validate_borrow_mint_recovery_journal(
    journal: &crate::state::BorrowMintJournal,
) -> Result<(), ProtocolError> {
    let expected_net = journal
        .borrowed_amount_e8s
        .checked_sub(journal.fee_amount_e8s);
    if journal.tuple.destination != journal.owner
        || expected_net != Some(journal.tuple.amount_e8s)
    {
        return Err(ProtocolError::GenericError(
            "borrow mint journal recipient or net amount is inconsistent; recovery remains held"
                .into(),
        ));
    }
    Ok(())
}

/// Operator-visible trace for a proof-based recovery. Keep the invoking caller
/// separate from the journal owner, who alone receives the financial entry.
fn log_borrow_mint_receipt_recovery(
    outcome: &'static str,
    caller: Principal,
    journal: &crate::state::BorrowMintJournal,
    block_index: u64,
) {
    log!(
        INFO,
        "event=borrow_mint_receipt_recovery outcome={} caller={} journal_owner={} vault_id={} block_index={}",
        outcome,
        caller,
        journal.owner,
        journal.vault_id,
        block_index
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BorrowMintReceiptRecoveryAction {
    VerifyCandidate,
    ResumeHeldCommit,
}

fn borrow_mint_receipt_recovery_action(
    phase: &crate::state::BorrowMintPhase,
    candidate_block_index: u64,
) -> Result<BorrowMintReceiptRecoveryAction, ProtocolError> {
    match phase {
        crate::state::BorrowMintPhase::ReceiptRecoveryRequired => {
            Ok(BorrowMintReceiptRecoveryAction::VerifyCandidate)
        }
        crate::state::BorrowMintPhase::MintConfirmedHeld { block_index }
            if *block_index == candidate_block_index =>
        {
            Ok(BorrowMintReceiptRecoveryAction::ResumeHeldCommit)
        }
        crate::state::BorrowMintPhase::SubmittedOrUnknown => {
            Ok(BorrowMintReceiptRecoveryAction::VerifyCandidate)
        }
        crate::state::BorrowMintPhase::MintConfirmedHeld { .. } => {
            Err(ProtocolError::GenericError(
                "candidate block does not match the already confirmed borrow mint block".into(),
            ))
        }
    }
}

/// Reconcile a borrow journal with an exact positive ICRC-3 receipt. For
/// `SubmittedOrUnknown` or `ReceiptRecoveryRequired`, the caller-supplied block
/// is only a candidate until an exact ICRC-3 read validates the persisted mint
/// tuple. For `MintConfirmedHeld`, only the stored block index resumes the
/// once-only debt commit. Archived responses remain held because their chain
/// membership is not established by the direct-block verifier. This path
/// never dispatches a mint.
pub async fn reconcile_pending_borrow_mint_from_block(
    vault_id: u64,
    candidate_block_index: u64,
) -> Result<SuccessWithFee, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal = match GuardPrincipal::new(caller, &format!("borrow_vault_{vault_id}")) {
        Ok(guard) => guard,
        Err(err) => return Err(err.into()),
    };
    let _vault_op_guard = match VaultLiquidationGuard::new_for_borrow_retry(vault_id) {
        Ok(guard) => guard,
        Err(error) => {
            guard_principal.fail();
            return Err(error);
        }
    };

    let journal = match read_state(|s| s.pending_borrow_mints.get(&vault_id).cloned()) {
        Some(journal) => journal,
        None => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(format!(
                "Vault #{vault_id} has no pending borrow mint to reconcile"
            )));
        }
    };
    let developer = read_state(|s| s.developer_principal);
    let borrower = match borrow_mint_recovery_owner(caller, &journal, developer) {
        Ok(owner) => owner,
        Err(error) => {
            guard_principal.fail();
            return Err(error);
        }
    };
    if let Err(error) = validate_borrow_mint_recovery_journal(&journal) {
        guard_principal.fail();
        return Err(error);
    }
    let recovery_action = match borrow_mint_receipt_recovery_action(
        &journal.phase,
        candidate_block_index,
    ) {
        Ok(action) => action,
        Err(error) => {
            if matches!(journal.phase, crate::state::BorrowMintPhase::MintConfirmedHeld { .. }) {
                log_borrow_mint_receipt_recovery(
                    "confirmed_block_mismatch",
                    caller,
                    &journal,
                    candidate_block_index,
                );
            }
            guard_principal.fail();
            return Err(error);
        }
    };

    if recovery_action == BorrowMintReceiptRecoveryAction::VerifyCandidate {
        log_borrow_mint_receipt_recovery("started", caller, &journal, candidate_block_index);

        if let Err(error) = crate::icrc3_proof::verify_icrc3_borrow_mint_block(
            journal.tuple.ledger,
            candidate_block_index,
            &journal.tuple,
        )
        .await
        {
            log_borrow_mint_receipt_recovery(
                "receipt_rejected",
                caller,
                &journal,
                candidate_block_index,
            );
            guard_principal.fail();
            return Err(ProtocolError::GenericError(format!(
                "candidate ICRC-3 block does not prove the exact borrow mint; journal remains held: {error}"
            )));
        }

        // A developer may be revoked while the ledger proof call is outstanding.
        // Recheck current authority before the once-only state transition.
        if borrow_mint_recovery_owner(caller, &journal, read_state(|s| s.developer_principal))
            .is_err()
        {
            log_borrow_mint_receipt_recovery(
                "authority_revoked",
                caller,
                &journal,
                candidate_block_index,
            );
            guard_principal.fail();
            return Err(ProtocolError::CallerNotOwner);
        }

        let confirmed = mutate_state(|s| {
            let Some(current) = s.pending_borrow_mints.get_mut(&vault_id) else {
                return false;
            };
            if current != &journal
                || !matches!(
                    &current.phase,
                    crate::state::BorrowMintPhase::SubmittedOrUnknown
                        | crate::state::BorrowMintPhase::ReceiptRecoveryRequired
                )
            {
                return false;
            }
            current.phase = crate::state::BorrowMintPhase::MintConfirmedHeld {
                block_index: candidate_block_index,
            };
            true
        });
        if !confirmed {
            log_borrow_mint_receipt_recovery(
                "journal_changed",
                caller,
                &journal,
                candidate_block_index,
            );
            guard_principal.fail();
            return Err(ProtocolError::TemporarilyUnavailable(
                "borrow journal changed while committing the verified mint receipt; journal remains held".into(),
            ));
        }
    } else {
        // The stored confirmation is already proof state. Retrying with its
        // exact index resumes only the once-only debt commit; no ledger read
        // or mint dispatch is performed here.
        log_borrow_mint_receipt_recovery(
            "held_debt_commit_resumed",
            caller,
            &journal,
            candidate_block_index,
        );
    }

    // The held phase bypasses the ledger closure and runs the same checked,
    // once-only debt/event commit used by a direct successful ledger reply.
    let compound_operation_id = compound_operation_id_for_borrow_recovery(&journal);
    match borrow_from_vault_internal_with_operation(
        borrower,
        VaultArg {
            vault_id,
            amount: journal.borrowed_amount_e8s,
        },
        compound_operation_id,
    )
    .await
    {
        Ok(result) => {
            log_borrow_mint_receipt_recovery(
                if recovery_action == BorrowMintReceiptRecoveryAction::ResumeHeldCommit {
                    "held_debt_commit_resumed_and_committed"
                } else {
                    "receipt_verified_debt_committed"
                },
                caller,
                &journal,
                candidate_block_index,
            );
            guard_principal.complete();
            Ok(result)
        }
        Err(error) => {
            log_borrow_mint_receipt_recovery(
                if recovery_action == BorrowMintReceiptRecoveryAction::ResumeHeldCommit {
                    "held_debt_commit_still_pending"
                } else {
                    "receipt_verified_debt_commit_pending"
                },
                caller,
                &journal,
                candidate_block_index,
            );
            guard_principal.fail();
            Err(error)
        }
    }
}

/// Establish expiry from a domain-separated zero-value probe when needed, then
/// advance one bounded page of a complete history scan. A new-row floor and a
/// fixed tip captured after a typed TooOld are both mandatory.
pub async fn advance_pending_borrow_mint_recovery(vault_id: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal = GuardPrincipal::new(caller, &format!("borrow_vault_{vault_id}"))?;
    let _vault_op_guard = match VaultLiquidationGuard::new_for_borrow_retry(vault_id) {
        Ok(guard) => guard,
        Err(error) => {
            guard_principal.fail();
            return Err(error);
        }
    };
    let mut journal = match read_state(|s| s.pending_borrow_mints.get(&vault_id).cloned()) {
        Some(journal) => journal,
        None => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(format!(
                "Vault #{vault_id} has no pending borrow mint"
            )));
        }
    };
    let developer = read_state(|s| s.developer_principal);
    let borrower = match borrow_mint_recovery_owner(caller, &journal, developer) {
        Ok(borrower) => borrower,
        Err(error) => {
            guard_principal.fail();
            return Err(error);
        }
    };
    if let Err(error) = validate_borrow_mint_recovery_journal(&journal) {
        guard_principal.fail();
        return Err(error);
    }
    let Some(floor) = journal.history_floor else {
        guard_principal.fail();
        return Err(ProtocolError::GenericError("legacy borrow journal has no durable history floor; positive receipt recovery only".into()));
    };

    // A developer or the journal owner may independently establish the
    // expiry fence for an unresolved first dispatch. The probe changes both
    // the operation memo and recipient, so its zero-value history entry can
    // never look like a plausible receipt for the owner's positive mint.
    if journal.phase == crate::state::BorrowMintPhase::SubmittedOrUnknown {
        if journal.typed_too_old || journal.absence_scan.is_some() {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(
                "borrow journal has inconsistent pre-expiry probe state; recovery remains held".into(),
            ));
        }
        let Some(sink) = borrow_mint_expiry_probe_sink(&journal) else {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(
                "could not derive a borrow expiry probe sink distinct from the journal owner".into(),
            ));
        };
        if let Err(error) = management::probe_borrow_mint_expiry(&journal.tuple, vault_id, sink).await {
            guard_principal.fail();
            return Err(ProtocolError::TemporarilyUnavailable(format!(
                "borrow expiry probe was inconclusive; journal remains held: {error}"
            )));
        }
        // Only a typed inner TooOld reaches this point. Recheck revocable
        // developer authority after the probe await before reading the tip.
        if borrow_mint_recovery_owner(caller, &journal, read_state(|s| s.developer_principal)).is_err() {
            guard_principal.fail();
            return Err(ProtocolError::CallerNotOwner);
        }
        let tip = match crate::icrc3_proof::icrc3_history_floor(journal.tuple.ledger).await {
            Ok(tip) => tip,
            Err(error) => {
                guard_principal.fail();
                return Err(ProtocolError::TemporarilyUnavailable(format!(
                    "typed TooOld was observed but the post-expiry ledger tip could not be captured: {error}"
                )));
            }
        };
        if borrow_mint_recovery_owner(caller, &journal, read_state(|s| s.developer_principal)).is_err() {
            guard_principal.fail();
            return Err(ProtocolError::CallerNotOwner);
        }
        if tip < floor {
            guard_principal.fail();
            return Err(ProtocolError::TemporarilyUnavailable(
                "post-expiry ledger tip precedes the durable history floor".into(),
            ));
        }
        let mut armed = journal.clone();
        armed.phase = crate::state::BorrowMintPhase::ReceiptRecoveryRequired;
        armed.typed_too_old = true;
        armed.absence_scan = Some(crate::state::BorrowMintAbsenceScan {
            next_block_index: floor,
            fixed_tip: Some(tip),
            candidate_block_index: None,
        });
        let recorded = mutate_state(|s| {
            if s.pending_borrow_mints.get(&vault_id) != Some(&journal) {
                return false;
            }
            s.pending_borrow_mints.insert(vault_id, armed.clone());
            true
        });
        if !recorded {
            guard_principal.fail();
            return Err(ProtocolError::TemporarilyUnavailable(
                "borrow journal changed while recording typed expiry and fixed tip".into(),
            ));
        }
        journal = armed;
    }

    if journal.phase != crate::state::BorrowMintPhase::ReceiptRecoveryRequired
        || !journal.typed_too_old
    {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "absence scan is authorized only by a typed ledger TooOld outcome".into(),
        ));
    }
    let journal = if journal.absence_scan.is_none() {
        let tip = match crate::icrc3_proof::icrc3_history_floor(journal.tuple.ledger).await {
            Ok(tip) => tip,
            Err(error) => {
                guard_principal.fail();
                return Err(ProtocolError::TemporarilyUnavailable(format!(
                    "could not capture fixed post-TooOld tip: {error}"
                )));
            }
        };
        if borrow_mint_recovery_owner(caller, &journal, read_state(|s| s.developer_principal)).is_err() {
            guard_principal.fail(); return Err(ProtocolError::CallerNotOwner);
        }
        let Some(floor) = journal.history_floor else {
            guard_principal.fail(); return Err(ProtocolError::GenericError("legacy borrow journal has no durable history floor".into()));
        };
        if tip < floor {
            guard_principal.fail(); return Err(ProtocolError::TemporarilyUnavailable("post-TooOld ledger tip precedes the durable history floor".into()));
        }
        let mut pinned = journal.clone();
        pinned.absence_scan = Some(crate::state::BorrowMintAbsenceScan {
            next_block_index: floor,
            fixed_tip: Some(tip),
            candidate_block_index: None,
        });
        let recorded = mutate_state(|s| {
            if s.pending_borrow_mints.get(&vault_id) != Some(&journal) { return false; }
            s.pending_borrow_mints.insert(vault_id, pinned.clone()); true
        });
        if !recorded { guard_principal.fail(); return Err(ProtocolError::TemporarilyUnavailable("borrow journal changed while recording fixed tip".into())); }
        pinned
    } else { journal };
    let Some(mut scan) = journal.absence_scan.clone() else { unreachable!() };
    let Some(tip) = scan.fixed_tip else {
        guard_principal.fail();
        return Err(ProtocolError::TemporarilyUnavailable("borrow absence scan has no fixed ledger tip".into()));
    };
    if scan.next_block_index < floor || scan.next_block_index > tip {
        guard_principal.fail();
        return Err(ProtocolError::GenericError("persisted borrow scan cursor is outside its pinned range".into()));
    }
    let mut cas_journal = journal.clone();
    let found = if scan.next_block_index == tip {
        None
    } else {
        let start = scan.next_block_index;
        let end = tip.min(start.saturating_add(64));
        let request = vec![icrc_ledger_types::icrc3::blocks::GetBlocksRequest {
            start: candid::Nat::from(start), length: candid::Nat::from(end - start),
        }];
        let (response,): (icrc_ledger_types::icrc3::blocks::GetBlocksResult,) =
            match ic_cdk::call(journal.tuple.ledger, "icrc3_get_blocks", (request,)).await {
                Ok(response) => response,
                Err((code, message)) => {
                    guard_principal.fail();
                    return Err(ProtocolError::TemporarilyUnavailable(format!(
                        "icUSD history page [{start}, {end}) failed ({code:?}): {message}"
                    )));
                }
            };
        // Developer authorization may have been revoked during the ledger await.
        if borrow_mint_recovery_owner(caller, &journal, read_state(|s| s.developer_principal)).is_err() {
            guard_principal.fail(); return Err(ProtocolError::CallerNotOwner);
        }
        let found = match crate::icrc3_proof::validate_borrow_mint_scan_page(
            start, end, tip, &response, &journal.tuple,
        ) {
            Ok(found) => found,
            Err(error) => {
                guard_principal.fail();
                return Err(ProtocolError::TemporarilyUnavailable(format!(
                    "icUSD history page is not complete proof: {error}"
                )));
            }
        };
        found
    };
    if scan.next_block_index < tip {
        let start = scan.next_block_index;
        let end = tip.min(start.saturating_add(64));
        if let Err(error) = crate::state::record_borrow_mint_scan_page(&mut scan, start, end, found) {
            guard_principal.fail();
            return Err(ProtocolError::TemporarilyUnavailable(error));
        }
        let advanced = mutate_state(|s| {
            let Some(current) = s.pending_borrow_mints.get_mut(&vault_id) else { return false; };
            if !crate::state::borrow_mint_scan_cas_matches(current, &journal) { return false; }
            current.absence_scan = Some(scan.clone()); true
        });
        if !advanced { guard_principal.fail(); return Err(ProtocolError::TemporarilyUnavailable(
            "borrow journal changed before scan cursor CAS".into())); }
        cas_journal.absence_scan = Some(scan.clone());
        if scan.next_block_index < tip { guard_principal.complete(); return Ok(()); }
    }
    // Recheck both authority and full journal identity immediately before CAS.
    if borrow_mint_recovery_owner(caller, &journal, read_state(|s| s.developer_principal)).is_err() {
        guard_principal.fail(); return Err(ProtocolError::CallerNotOwner);
    }
    if let Some(block_index) = scan.candidate_block_index {
        let committed = mutate_state(|s| {
            let Some(current) = s.pending_borrow_mints.get_mut(&vault_id) else { return false; };
            if !crate::state::borrow_mint_scan_cas_matches(current, &cas_journal) { return false; }
            current.phase = crate::state::BorrowMintPhase::MintConfirmedHeld { block_index };
            current.absence_scan = None;
            true
        });
        if !committed { guard_principal.fail(); return Err(ProtocolError::TemporarilyUnavailable("borrow journal changed before receipt CAS".into())); }
        let compound_operation_id = compound_operation_id_for_borrow_recovery(&journal);
        match borrow_from_vault_internal_with_operation(
            borrower,
            VaultArg {
                vault_id,
                amount: journal.borrowed_amount_e8s,
            },
            compound_operation_id,
        )
        .await
        {
            Ok(_) => { log_borrow_mint_receipt_recovery("scan_receipt_debt_committed", caller, &journal, block_index); guard_principal.complete(); Ok(()) }
            Err(error) => { guard_principal.fail(); Err(error) }
        }
    } else if scan.next_block_index == tip {
        let removed = mutate_state(|s| {
            if !s.pending_borrow_mints.get(&vault_id).is_some_and(|current| crate::state::borrow_mint_scan_cas_matches(current, &cas_journal)) { return false; }
            s.pending_borrow_mints.remove(&vault_id);
            true
        });
        if !removed { guard_principal.fail(); return Err(ProtocolError::TemporarilyUnavailable("borrow journal changed before absence CAS".into())); }
        log!(INFO, "event=borrow_mint_absence_recovery outcome=complete_absence caller={} journal_owner={} vault_id={} history_floor={} fixed_tip={}", caller, journal.owner, vault_id, floor, tip);
        guard_principal.complete(); Ok(())
    } else { guard_principal.fail(); Err(ProtocolError::GenericError("scan did not reach its fixed tip".into())) }
}

/// Derive a stable, per-journal probe recipient and reject the (cryptographic
/// collision) case where it equals the borrower. Trying domain counters keeps
/// the recipient deterministic while making the distinct-account invariant
/// explicit at the call site.
fn borrow_mint_expiry_probe_sink(journal: &crate::state::BorrowMintJournal) -> Option<Principal> {
    for counter in 0u8..4 {
        let mut seed = b"RUMI-BORROW-EXPIRY-PROBE-SINK-V1".to_vec();
        seed.extend_from_slice(journal.owner.as_slice());
        seed.extend_from_slice(&journal.vault_id.to_be_bytes());
        seed.extend_from_slice(&journal.tuple.op_nonce.to_be_bytes());
        seed.push(counter);
        let sink = Principal::self_authenticating(&seed);
        if sink != journal.owner {
            return Some(sink);
        }
    }
    None
}

pub async fn borrow_from_vault(arg: VaultArg) -> Result<SuccessWithFee, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal =
        match GuardPrincipal::new(caller, &format!("borrow_vault_{}", arg.vault_id)) {
            Ok(guard) => guard,
            Err(GuardError::AlreadyProcessing) => {
                log!(
                    INFO,
                    "[borrow_from_vault] Principal {:?} already has an ongoing operation",
                    caller
                );
                return Err(ProtocolError::AlreadyProcessing);
            }
            Err(err) => return Err(err.into()),
        };

    // AR-B-003 (audit 2026-06-09): per-vault op lock. The per-caller guard
    // above does not exclude a concurrent liquidation/redemption of this
    // vault; this lock does (and the redemption water-fill skips locked
    // vaults). See guard.rs::VaultLiquidationGuard.
    let _vault_op_guard = match VaultLiquidationGuard::new_for_borrow_retry(arg.vault_id) {
        Ok(g) => g,
        Err(e) => {
            guard_principal.fail();
            return Err(e);
        }
    };

    match borrow_from_vault_internal(caller, arg).await {
        Ok(result) => {
            guard_principal.complete();
            Ok(result)
        }
        Err(e) => {
            guard_principal.fail();
            Err(e)
        }
    }
}

/// Internal repay logic without guard management.
///
/// Called by both `repay_to_vault` (which acquires its own `repay_vault_{id}`
/// guard) and `repay_and_close_vault` (which holds a single
/// `repay_and_close_{id}` guard spanning repay + withdraw + close).
///
/// Performs interest accrual, validates caller/state, pulls icUSD via
/// `icrc2_transfer_from`, records the repayment, and distributes the interest
/// share to treasury.
///
/// `is_full_close` signals that the caller is the `repay_and_close_vault`
/// compound endpoint and intends to zero the vault's debt in this call. When
/// true, the `MIN_ICUSD_AMOUNT` floor is bypassed so vaults stuck in the
/// `(DUST_DEBT_THRESHOLD, MIN_ICUSD_AMOUNT)` zone can be cleared. The floor
/// stays in force for the regular `repay_to_vault` path as an anti-spam
/// guarantee — an explicit flag (rather than `amount == debt` equality) avoids
/// brittleness from interest accruing between the caller's debt fetch and
/// this helper's read.
fn cap_claim_repay(amount: ICUSD, debt: ICUSD) -> ICUSD {
    std::cmp::min(amount, debt)
}

fn claim_repay_near_full(amount: u64, debt: u64) -> bool {
    amount > 0 && debt > 0 && amount >= debt
}

#[cfg(test)]
mod claim_repay_admission_tests {
    #[test]
    fn near_full_allows_accrual_but_not_zero_or_substantial_partial() {
        assert!(!super::claim_repay_near_full(2_000_000, 2_000_001));
        assert!(super::claim_repay_near_full(2_000_001, 2_000_001));
        assert!(super::claim_repay_near_full(2_000_002, 2_000_001));
        assert!(!super::claim_repay_near_full(100_000, 5_000_000));
        assert!(!super::claim_repay_near_full(0, 500_000));
        let offered = crate::numeric::ICUSD::new(2_000_000);
        let accrued_debt = crate::numeric::ICUSD::new(2_000_001);
        assert_eq!(super::cap_claim_repay(offered, accrued_debt), offered);
        assert_eq!(super::cap_claim_repay(accrued_debt, offered), offered);
    }
}

async fn repay_to_vault_internal(
    caller: Principal,
    arg: VaultArg,
    is_full_close: bool,
) -> Result<u64, ProtocolError> {
    let amount: ICUSD = arg.amount.into();

    // Accrue interest before repayment so the correct debt balance is used.
    let now = ic_cdk::api::time();
    reject_active_xrp_sp_absorb_preflight(arg.vault_id, now)?;
    mutate_state(|s| s.accrue_single_vault(arg.vault_id, now));

    let vault = read_state(|s| s.vault_id_to_vaults.get(&arg.vault_id).cloned())
        .ok_or_else(|| ProtocolError::GenericError("Vault not found".to_string()))?;

    require_vault_repayment_allowed(&vault)?;

    // Check collateral status allows repayment
    let collateral_status = read_state(|s| s.get_collateral_status(&vault.collateral_type));
    if let Some(status) = collateral_status {
        if !status.allows_repay() {
            return Err(ProtocolError::GenericError(
                "Repayment is not allowed for this collateral type.".to_string(),
            ));
        }
    }

    if caller != vault.owner {
        return Err(ProtocolError::CallerNotOwner);
    }

    let is_claim_repayment = read_state(|s| s.has_pending_nicp_claim(arg.vault_id));
    let claim_full_repayment = is_claim_repayment
        && claim_repay_near_full(amount.to_u64(), vault.borrowed_icusd_amount.to_u64());
    if !is_full_close && !claim_full_repayment && amount < ICUSD::new(REPAY_RESIDUAL_THRESHOLD_E8S) {
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: ICUSD::new(REPAY_RESIDUAL_THRESHOLD_E8S).to_u64(),
        });
    }

    // Never pull more than the authorized amount or current debt.
    let debt = vault.borrowed_icusd_amount;
    let amount = cap_claim_repay(amount, debt);

    match transfer_icusd_from(amount, caller).await {
        Ok(block_index) => {
            let interest_share =
                mutate_state(|s| record_repayed_to_vault(s, arg.vault_id, amount, block_index));
            // IC-B-002 (audit 2026-06-09): re-queue any unminted interest share so the
            // next flush retries it instead of silently dropping treasury revenue.
            let unminted_interest =
                crate::treasury::distribute_interest(interest_share, vault.collateral_type).await;
            if unminted_interest.to_u64() > 0 {
                mutate_state(|s| {
                    s.restore_pending_interest_for_pool(
                        vault.collateral_type,
                        unminted_interest.to_u64(),
                    )
                });
            }
            Ok(block_index)
        }
        Err(transfer_from_error) => Err(ProtocolError::TransferFromError(
            transfer_from_error,
            amount.to_u64(),
        )),
    }
}

pub async fn repay_to_vault(arg: VaultArg) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal = GuardPrincipal::new(caller, &format!("repay_vault_{}", arg.vault_id))?;
    // AR-B-003: per-vault op lock; see guard.rs::VaultLiquidationGuard.
    let _vault_op_guard = match VaultLiquidationGuard::new_for_nicp_repayment(arg.vault_id) {
        Ok(g) => g,
        Err(e) => {
            guard_principal.fail();
            return Err(e);
        }
    };

    match repay_to_vault_internal(caller, arg, false).await {
        Ok(block_index) => {
            guard_principal.complete();
            Ok(block_index)
        }
        Err(e) => {
            guard_principal.fail();
            Err(e)
        }
    }
}

/// Repay vault debt using ckUSDT or ckUSDC (1:1 with icUSD, plus configurable fee)
pub async fn repay_to_vault_with_stable(arg: VaultArgWithToken) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal =
        GuardPrincipal::new(caller, &format!("repay_vault_stable_{}", arg.vault_id))?;
    // AR-B-003: per-vault op lock; see guard.rs::VaultLiquidationGuard.
    let _vault_op_guard = match VaultLiquidationGuard::new_for_nicp_repayment(arg.vault_id) {
        Ok(g) => g,
        Err(e) => {
            guard_principal.fail();
            return Err(e);
        }
    };

    // Check if the selected stable token is enabled
    let is_enabled = read_state(|s| match arg.token_type {
        StableTokenType::CKUSDT => s.ckusdt_enabled,
        StableTokenType::CKUSDC => s.ckusdc_enabled,
    });
    if !is_enabled {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(format!(
            "{:?} repayments are currently disabled",
            arg.token_type
        )));
    }

    let now = ic_cdk::api::time();
    if let Err(e) = reject_active_xrp_sp_absorb_preflight(arg.vault_id, now) {
        guard_principal.fail();
        return Err(e);
    }

    // Depeg protection: fetch fresh stablecoin price and reject if outside $0.95–$1.05
    if let Err(e) = crate::xrc::ensure_stable_not_depegged(&arg.token_type).await {
        guard_principal.fail();
        return Err(e);
    }

    // Truncate to nearest 100 e8s for clean 8→6 decimal conversion
    let raw_amount_e8s = arg.amount - (arg.amount % 100);
    let amount: ICUSD = raw_amount_e8s.into();

    // Accrue interest before repayment so the correct debt balance is used.
    mutate_state(|s| s.accrue_single_vault(arg.vault_id, now));

    let vault = match read_state(|s| s.vault_id_to_vaults.get(&arg.vault_id).cloned()) {
        Some(v) => v,
        None => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError("Vault not found".to_string()));
        }
    };

    if let Err(e) = require_vault_repayment_allowed(&vault) {
        guard_principal.fail();
        return Err(e);
    }

    // Check collateral status allows repayment
    let collateral_status = read_state(|s| s.get_collateral_status(&vault.collateral_type));
    if let Some(status) = collateral_status {
        if !status.allows_repay() {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(
                "Repayment is not allowed for this collateral type.".to_string(),
            ));
        }
    }

    if caller != vault.owner {
        guard_principal.fail();
        return Err(ProtocolError::CallerNotOwner);
    }

    let is_claim_repayment = read_state(|s| s.has_pending_nicp_claim(arg.vault_id));
    let claim_full_repayment = is_claim_repayment
        && claim_repay_near_full(amount.to_u64(), vault.borrowed_icusd_amount.to_u64());
    if !claim_full_repayment && amount < ICUSD::new(REPAY_RESIDUAL_THRESHOLD_E8S) {
        guard_principal.fail();
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: ICUSD::new(REPAY_RESIDUAL_THRESHOLD_E8S).to_u64(),
        });
    }

    // Never pull more than the authorized amount or current debt.
    let debt = vault.borrowed_icusd_amount;
    let amount = cap_claim_repay(amount, debt);

    // Ceiling the conversion prevents retiring more icUSD debt than the
    // stable principal can cover; the surcharge remains separately calculated.
    let fee_rate = read_state(|s| s.ckstable_repay_fee);
    let (_base_stable_e6s, fee_e6s, total_pull_e6s) = match stable_repay_pull_e6s(amount, fee_rate)
    {
        Ok(pull) => pull,
        Err(error) => {
            guard_principal.fail();
            return Err(error);
        }
    };

    // Pin the exact ledger used by the incoming pull before the await.
    let stable_ledger = read_state(|s| match arg.token_type {
        StableTokenType::CKUSDT => s.ckusdt_ledger_principal,
        StableTokenType::CKUSDC => s.ckusdc_ledger_principal,
    });
    // Transfer the stable token from user (in 6-decimal units)
    match transfer_stable_from(arg.token_type.clone(), total_pull_e6s, caller).await {
        Ok(block_index) => {
            let interest_share = mutate_state(|s| {
                let share = record_repayed_to_vault(s, arg.vault_id, amount, block_index);
                if let Some(ledger) = stable_ledger {
                    let (asset, kind) = match arg.token_type {
                        StableTokenType::CKUSDT => (crate::treasury::AssetType::CKUSDT, crate::treasury::DepositType::InterestRevenue),
                        StableTokenType::CKUSDC => (crate::treasury::AssetType::CKUSDC, crate::treasury::DepositType::InterestRevenue),
                    };
                    let frozen_treasury = s.treasury_principal;
                    crate::treasury::admit_treasury_stable_transfer_in_state(
                        s,
                        crate::state::TreasuryStableTransferSource { ledger, block_index, lane: "stable_repay_surcharge".into(), slot: 0 },
                        ledger, frozen_treasury, fee_e6s, asset, kind,
                    );
                }
                share
            });

            // Route interest via N-way split (stablecoin-denominated)
            if interest_share.to_u64() > 0 {
                crate::treasury::distribute_stablecoin_interest(
                    interest_share.to_u64(),
                    vault.collateral_type,
                    arg.token_type.clone(),
                    block_index,
                    stable_ledger.expect("successful stable pull must have a ledger"),
                )
                .await;
            }


            guard_principal.complete();
            Ok(block_index)
        }
        Err(transfer_from_error) => {
            guard_principal.fail();
            Err(ProtocolError::TransferFromError(
                transfer_from_error,
                total_pull_e6s,
            ))
        }
    }
}

pub async fn add_margin_to_vault(arg: VaultArg) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal =
        GuardPrincipal::new(caller, &format!("add_margin_vault_{}", arg.vault_id))?;
    // AR-B-003: per-vault op lock; see guard.rs::VaultLiquidationGuard.
    let _vault_op_guard = match VaultLiquidationGuard::new(arg.vault_id) {
        Ok(g) => g,
        Err(e) => {
            guard_principal.fail();
            return Err(e);
        }
    };
    let amount: ICP = arg.amount.into();

    let now = ic_cdk::api::time();
    if let Err(e) = reject_active_xrp_sp_absorb_preflight(arg.vault_id, now) {
        guard_principal.fail();
        return Err(e);
    }

    let (vault, config_ledger, min_deposit, is_native_xrp) =
        match read_state(|s| match s.vault_id_to_vaults.get(&arg.vault_id) {
            Some(v) => {
                let config = s
                    .get_collateral_config(&v.collateral_type)
                    .ok_or("Collateral type not configured")?;
                Ok((
                    v.clone(),
                    config.ledger_canister_id,
                    config.min_collateral_deposit,
                    config.is_native_xrp(),
                ))
            }
            None => Err("Vault not found"),
        }) {
            Ok(result) => result,
            Err(msg) => {
                guard_principal.fail();
                return Err(ProtocolError::GenericError(msg.to_string()));
            }
        };

    // P2: native-XRP collateral is not custodied via ICRC; its add-collateral flow
    // is wired with the XRP deposit path (P3). Reject so XRP collateral can never be
    // pulled as an ICRC token. (Latent until P5 enables XRP registration.)
    if is_native_xrp {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "Native-XRP collateral uses the XRP deposit flow (not yet enabled).".to_string(),
        ));
    }

    if let Err(e) = require_vault_not_processing(&vault) {
        guard_principal.fail();
        return Err(e);
    }

    if min_deposit > 0 && amount < ICP::new(min_deposit) {
        guard_principal.fail();
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: min_deposit,
        });
    }

    // Check collateral status allows adding collateral
    let collateral_status = read_state(|s| s.get_collateral_status(&vault.collateral_type));
    if let Some(status) = collateral_status {
        if !status.allows_add_collateral() {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(
                "Adding collateral is not allowed for this collateral type.".to_string(),
            ));
        }
    }

    if caller != vault.owner {
        guard_principal.fail();
        return Err(ProtocolError::CallerNotOwner);
    }

    // Reject an unrepresentable collateral total before the irreversible
    // ICRC-2 pull. The per-vault guard remains held across the await, and the
    // callback repeats this check against live state before recording anything.
    let transfer_result = match pull_add_margin_after_preflight(
        vault.collateral_amount,
        amount,
        || transfer_collateral_from(arg.amount, caller, config_ledger),
    )
    .await
    {
        Ok(result) => result,
        Err(error) => {
            guard_principal.fail();
            return Err(error);
        }
    };

    match transfer_result {
        Ok(block_index) => {
            if let Err(error) = mutate_state(|s| {
                record_add_margin_to_vault(s, arg.vault_id, amount, block_index)
            }) {
                // The checked transition is expected to succeed because the
                // vault guard excludes collateral mutations across the pull.
                // Preserve a normal error response if persisted state violates
                // that invariant; never trap in the post-transfer callback.
                guard_principal.fail();
                return Err(error);
            }
            guard_principal.complete();
            Ok(block_index)
        }
        Err(error) => {
            if let TransferFromError::BadFee { expected_fee } = error.clone() {
                mutate_state(|s| {
                    if let Ok(fee) = u64::try_from(expected_fee.0) {
                        if let Some(config) = s.get_collateral_config_mut(&vault.collateral_type) {
                            config.ledger_fee = fee;
                        }
                    }
                });
            };
            guard_principal.fail();
            Err(ProtocolError::TransferFromError(error, amount.to_u64()))
        }
    }
}

/// Keep the checked capacity decision adjacent to the pull boundary. The
/// closure is intentionally lazy so an overflow rejection cannot dispatch a
/// ledger request.
async fn pull_add_margin_after_preflight<F, Fut>(
    current_collateral: u64,
    amount: ICP,
    pull: F,
) -> Result<Result<u64, TransferFromError>, ProtocolError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<u64, TransferFromError>>,
{
    State::checked_margin_total(current_collateral, amount)?;
    Ok(pull().await)
}

// ─── Push-deposit vault operations (Oisy wallet integration) ───
//
// These mirror open_vault / add_margin_to_vault but instead of pulling funds
// via ICRC-2 transfer_from, they sweep funds that the user already pushed to
// a deterministic deposit subaccount. This avoids sequential signer popups
// that Oisy's ICRC-21/25 consent flow may trigger (whether ICRC-2 approve
// actually works through Oisy is unconfirmed).

pub async fn open_vault_with_deposit(
    borrow_amount_raw: u64,
    collateral_type_opt: Option<Principal>,
    allow_initial_borrow: bool,
) -> Result<OpenVaultSuccess, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal = match GuardPrincipal::new(caller, "open_vault_with_deposit") {
        Ok(guard) => guard,
        Err(GuardError::AlreadyProcessing) => {
            log!(
                INFO,
                "[open_vault_with_deposit] Principal {:?} already has an ongoing operation",
                caller
            );
            return Err(ProtocolError::AlreadyProcessing);
        }
        Err(err) => return Err(err.into()),
    };

    // Resolve collateral type: default to ICP if not specified
    let collateral_type = collateral_type_opt.unwrap_or_else(|| {
        read_state(|s| {
            s.push_sweep_journals
                .get(&caller)
                .and_then(|journal| match &journal.request {
                    crate::state::PushSweepRequest::OpenVault {
                        collateral_type,
                        borrow_amount_raw: saved_borrow,
                    } if *saved_borrow == borrow_amount_raw => Some(*collateral_type),
                    _ => None,
                })
                .unwrap_or_else(|| s.icp_collateral_type())
        })
    });
    let sweep_request = crate::state::PushSweepRequest::OpenVault { collateral_type, borrow_amount_raw };
    // Resolve a saved intent before consulting mutable collateral policy. A
    // config removal or min/fee change must not strand an already-dispatched
    // exact tuple.
    let pinned_journal = read_state(|s| {
        s.push_sweep_journals.get(&caller)
            .filter(|j| j.request == sweep_request)
            .cloned()
    });

    let (config_ledger, config_status, config_fee, min_deposit, is_native_xrp) =
        if let Some(journal) = &pinned_journal {
            (journal.ledger, None, journal.fee_e8s, 0, false)
        } else {
            match read_state(|s| s.get_collateral_config(&collateral_type).cloned()) {
                Some(config) => (
                    config.ledger_canister_id,
                    Some(config.status),
                    config.ledger_fee,
                    config.min_collateral_deposit,
                    config.is_native_xrp(),
                ),
                None => {
                    guard_principal.fail();
                    return Err(ProtocolError::GenericError(
                        "Collateral type not supported.".to_string(),
                    ));
                }
            }
        };

    // P2: native-XRP collateral is custodied on the XRP Ledger (chains::xrp), not
    // swept from an ICRC deposit subaccount. Reject until the XRP deposit flow (P3).
    if is_native_xrp {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "Native-XRP collateral uses the XRP deposit flow (not yet enabled).".to_string(),
        ));
    }

    if config_status.is_some_and(|status| !status.allows_open()) {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "Collateral type is not accepting new vaults.".to_string(),
        ));
    }

    let sweep = match management::sweep_deposit_for_request(
        &caller,
        config_ledger,
        config_fee,
        min_deposit,
        u64::MAX,
        sweep_request,
    )
    .await
    {
        Ok(receipt) => receipt,
        Err(e) => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(
                format!("Push-deposit sweep failed: {}. Did you transfer collateral to your deposit account first?", e),
            ));
        }
    };

    let collateral_amount = sweep.amount_e8s;
    let sweep_block_index = sweep.block_index;
    let vault_id = sweep.journal.vault_id;

    let settled = mutate_state(|s| {
        if s.push_sweep_journals.get(&caller) != Some(&sweep.journal) {
            return Err(ProtocolError::GenericError("Push-deposit sweep journal changed before credit.".into()));
        }
        record_open_vault(
            s,
            Vault {
                owner: caller,
                borrowed_icusd_amount: 0.into(),
                collateral_amount,
                vault_id,
                collateral_type,
                last_accrual_time: ic_cdk::api::time(),
                accrued_interest: ICUSD::new(0),
                bot_processing: false,
            },
            sweep_block_index,
        );
        s.push_sweep_journals.remove(&caller);
        Ok(())
    });
    if let Err(error) = settled {
        guard_principal.fail();
        return Err(error);
    }

    log!(INFO, "[open_vault_with_deposit] opened vault {} for {} with {} collateral via push-deposit (sweep block {})",
        vault_id, caller, collateral_amount, sweep_block_index);

    // If the caller also requested an initial borrow, do it now.
    // Use borrow_from_vault_internal to avoid GuardPrincipal conflict —
    // this function already holds the guard for `caller`.
    if borrow_amount_raw > 0 && !allow_initial_borrow {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(format!(
            "Vault created (id={vault_id}) and the exact push-deposit sweep was credited, but the initial borrow was deferred because borrow admission checks are currently unavailable. Borrow separately after the protocol and price checks recover."
        )));
    }
    if borrow_amount_raw > 0 {
        // AR-B-003: per-vault op lock across the borrow's mint await.
        let _vault_op_guard = VaultLiquidationGuard::new(vault_id)?;
        match borrow_from_vault_internal(
            caller,
            VaultArg {
                vault_id,
                amount: borrow_amount_raw,
            },
        )
        .await
        {
            Ok(borrow_result) => {
                log!(
                    INFO,
                    "[open_vault_with_deposit] vault {} initial borrow of {} succeeded (fee: {})",
                    vault_id,
                    borrow_amount_raw,
                    borrow_result.fee_amount_paid
                );
            }
            Err(e) => {
                guard_principal.fail();
                return Err(ProtocolError::GenericError(format!(
                    "Vault created (id={}) but initial borrow of {} failed: {:?}. You can borrow in a separate call.",
                    vault_id, borrow_amount_raw, e
                )));
            }
        }
    }

    guard_principal.complete();
    Ok(OpenVaultSuccess {
        vault_id,
        block_index: sweep_block_index,
    })
}

pub async fn add_margin_with_deposit(vault_id: u64) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal = GuardPrincipal::new(caller, &format!("add_margin_deposit_{}", vault_id))?;
    // AR-B-003: per-vault op lock; see guard.rs::VaultLiquidationGuard.
    let _vault_op_guard = match VaultLiquidationGuard::new_for_push_sweep_retry(vault_id, caller) {
        Ok(g) => g,
        Err(e) => {
            guard_principal.fail();
            return Err(e);
        }
    };

    let now = ic_cdk::api::time();
    if let Err(e) = reject_active_xrp_sp_absorb_preflight(vault_id, now) {
        guard_principal.fail();
        return Err(e);
    }

    let (vault, config_ledger, config_fee, min_deposit, is_native_xrp) =
        match read_state(|s| match s.vault_id_to_vaults.get(&vault_id) {
            Some(v) => {
                if let Some(journal) = s.push_sweep_journals.get(&caller).filter(|j| {
                    j.request == (crate::state::PushSweepRequest::AddMargin { vault_id })
                }) {
                    Ok((v.clone(), journal.ledger, journal.fee_e8s, 0, false))
                } else {
                    let config = s
                        .get_collateral_config(&v.collateral_type)
                        .ok_or("Collateral type not configured")?;
                    Ok((
                        v.clone(),
                        config.ledger_canister_id,
                        config.ledger_fee,
                        config.min_collateral_deposit,
                        config.is_native_xrp(),
                    ))
                }
            }
            None => Err("Vault not found"),
        }) {
            Ok(result) => result,
            Err(msg) => {
                guard_principal.fail();
                return Err(ProtocolError::GenericError(msg.to_string()));
            }
        };

    // P2: native-XRP collateral is not custodied via ICRC; its add-collateral flow
    // is wired with the XRP deposit path (P3). Reject so XRP collateral can never be
    // swept as an ICRC token. (Latent until P5 enables XRP registration.)
    if is_native_xrp {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "Native-XRP collateral uses the XRP deposit flow (not yet enabled).".to_string(),
        ));
    }

    if let Err(e) = require_vault_not_processing(&vault) {
        guard_principal.fail();
        return Err(e);
    }

    // Check collateral status
    let collateral_status = read_state(|s| s.get_collateral_status(&vault.collateral_type));
    let (retrying_exact_sweep, sweep_ledger) = read_state(|s| {
        s.push_sweep_journals.get(&caller)
            .filter(|j| j.request == (crate::state::PushSweepRequest::AddMargin { vault_id }))
            .map(|j| (true, j.ledger))
            .unwrap_or((false, config_ledger))
    });
    if let Some(status) = collateral_status {
        if !status.allows_add_collateral() && !retrying_exact_sweep {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(
                "Adding collateral is not allowed for this collateral type.".to_string(),
            ));
        }
    }

    if caller != vault.owner {
        guard_principal.fail();
        return Err(ProtocolError::CallerNotOwner);
    }

    // Sweep only when the exact net amount satisfies the minimum deposit and
    // fits the vault's remaining u64 collateral capacity. Both checks happen
    // after reading the balance and before transferring it.
    let remaining_collateral_capacity = u64::MAX - vault.collateral_amount;
    let sweep = match management::sweep_deposit_for_request(
        &caller,
        sweep_ledger,
        config_fee,
        min_deposit,
        remaining_collateral_capacity,
        crate::state::PushSweepRequest::AddMargin { vault_id },
    )
    .await
    {
        Ok(receipt) => receipt,
        Err(error) => {
            guard_principal.fail();
            return Err(map_push_deposit_sweep_error(error));
        }
    };
    let collateral_amount = sweep.amount_e8s;
    let sweep_block_index = sweep.block_index;

    let margin_added: ICP = collateral_amount.into();

    if let Err(error) = mutate_state(|s| {
        if s.push_sweep_journals.get(&caller) != Some(&sweep.journal) {
            return Err(ProtocolError::GenericError("Push-deposit sweep journal changed before credit.".into()));
        }
        record_add_margin_to_vault(s, vault_id, margin_added, sweep_block_index)?;
        s.push_sweep_journals.remove(&caller);
        Ok(())
    }) {
        guard_principal.fail();
        return Err(error);
    }

    log!(INFO, "[add_margin_with_deposit] added {} collateral to vault {} via push-deposit (sweep block {})",
        collateral_amount, vault_id, sweep_block_index);

    guard_principal.complete();
    Ok(sweep_block_index)
}

fn map_push_deposit_sweep_error(error: management::SweepDepositError) -> ProtocolError {
    match error {
        management::SweepDepositError::AmountTooLow { minimum_amount } => {
            ProtocolError::AmountTooLow { minimum_amount }
        }
        management::SweepDepositError::Ledger(error) => ProtocolError::TransferError(error),
        management::SweepDepositError::ExceedsCapacity { amount, maximum_amount } => {
            ProtocolError::GenericError(format!(
                "Push-deposit amount ({amount}) exceeds remaining collateral capacity ({maximum_amount})."
            ))
        }
        management::SweepDepositError::AmbiguousCall { code, message } => {
            ProtocolError::GenericError(format!(
                "Push-deposit sweep outcome is ambiguous after ledger call reject ({code}): {message}. Reconcile the deposit before retrying."
            ))
        }
        management::SweepDepositError::AmbiguousResponse(message) => {
            ProtocolError::GenericError(format!(
                "Push-deposit sweep response is ambiguous: {message}. Reconcile the deposit before retrying."
            ))
        }
        management::SweepDepositError::PendingUnknown => ProtocolError::GenericError("Push-deposit sweep remains unresolved after an earlier possibly committed ledger call. Retry only the same operation; no new sweep was started.".into()),
        management::SweepDepositError::Transfer(message) => ProtocolError::GenericError(
            format!("Push-deposit sweep failed: {message}. Did you transfer collateral to your deposit account first?"),
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WithdrawCloseCompletionPolicy {
    CloseVault,
    KeepNativeXrpVaultOpen,
}

fn withdraw_close_completion_policy(is_native_xrp: bool) -> WithdrawCloseCompletionPolicy {
    if is_native_xrp {
        WithdrawCloseCompletionPolicy::KeepNativeXrpVaultOpen
    } else {
        WithdrawCloseCompletionPolicy::CloseVault
    }
}

fn native_xrp_reserve_locked_message() -> String {
    "Native-XRP vaults stay open because the XRP account reserve remains locked on XRPL."
        .to_string()
}

/// Releases the global close-vault concurrency slot on every non-trapping
/// return path. The slot is acquired immediately before this guard is created,
/// and `close_vault` performs no awaits afterward.
struct CloseVaultRequestGuard;

impl CloseVaultRequestGuard {
    fn new() -> Self {
        Self
    }
}

impl Drop for CloseVaultRequestGuard {
    fn drop(&mut self) {
        mutate_state(|state| state.complete_close_vault_request());
    }
}

pub async fn close_vault(vault_id: u64) -> Result<Option<u64>, ProtocolError> {
    let caller = ic_cdk::caller();
    let _guard_principal = GuardPrincipal::new(caller, &format!("close_vault_{}", vault_id))?;
    // AR-B-003: per-vault op lock; see guard.rs::VaultLiquidationGuard.
    let _vault_op_guard = VaultLiquidationGuard::new(vault_id)?;
    reject_active_xrp_sp_absorb_preflight(vault_id, ic_cdk::api::time())?;

    // Check rate limits first
    mutate_state(|s| s.check_close_vault_rate_limit(caller))?;

    // Record the close request for rate limiting
    mutate_state(|s| s.record_close_vault_request(caller));
    // P01-F09: every return after the global concurrency increment must release
    // the slot. A prior direct `?` on `require_vault_not_processing` leaked one
    // slot per rejected bot-owned vault and could exhaust all 200 slots.
    let _close_request_guard = CloseVaultRequestGuard::new();

    // Accrue interest before closing so the full repayment amount is accurate.
    let now = ic_cdk::api::time();
    mutate_state(|s| s.accrue_single_vault(vault_id, now));

    // Check if the vault exists first
    let vault_exists = read_state(|s| s.vault_id_to_vaults.contains_key(&vault_id));

    if !vault_exists {
        log!(
            INFO,
            "[close_vault] Vault #{} not found for principal {}",
            vault_id,
            caller
        );
        return Err(ProtocolError::GenericError(format!(
            "Vault #{} not found",
            vault_id
        )));
    }

    // Get the vault
    let vault = read_state(|s| {
        s.vault_id_to_vaults
            .get(&vault_id)
            .cloned()
            .ok_or(ProtocolError::GenericError("Vault not found".to_string()))
    })?;

    require_vault_not_processing(&vault)?;

    // Check collateral status allows closing
    let collateral_status = read_state(|s| s.get_collateral_status(&vault.collateral_type));
    if let Some(status) = collateral_status {
        if !status.allows_close() {
            return Err(ProtocolError::GenericError(
                "Closing vaults is not allowed for this collateral type.".to_string(),
            ));
        }
    }

    // Verify caller is the owner
    if caller != vault.owner {
        log!(
            INFO,
            "[close_vault] Principal {} is not the owner of vault #{}",
            caller,
            vault_id
        );
        return Err(ProtocolError::CallerNotOwner);
    }

    // Handle dust amounts - if debt is very small, forgive it
    if vault.borrowed_icusd_amount <= DUST_THRESHOLD {
        log!(
            INFO,
            "[close_vault] Forgiving dust debt of {} icUSD for vault #{}",
            vault.borrowed_icusd_amount,
            vault_id
        );

        // Record dust forgiveness (no real payment, no treasury routing)
        mutate_state(|s| {
            s.dust_forgiven_total += vault.borrowed_icusd_amount;
            let _ = s.repay_to_vault(vault_id, vault.borrowed_icusd_amount);
        });

        // Record dust forgiveness event
        crate::storage::record_event(&crate::event::Event::DustForgiven {
            vault_id,
            amount: vault.borrowed_icusd_amount,
            timestamp: Some(ic_cdk::api::time()),
        });
    } else if vault.borrowed_icusd_amount > ICUSD::new(0) {
        log!(
            INFO,
            "[close_vault] Cannot close vault #{} with outstanding debt: {}",
            vault_id,
            vault.borrowed_icusd_amount
        );
        return Err(ProtocolError::GenericError(
            "Cannot close vault with outstanding debt. Repay all debt first.".to_string(),
        ));
    }

    // Verify there's no remaining collateral
    if vault.collateral_amount > 0 {
        log!(
            INFO,
            "[close_vault] Cannot close vault #{} with remaining collateral: {}",
            vault_id,
            vault.collateral_amount
        );
        return Err(ProtocolError::GenericError(
            "Cannot close vault with remaining collateral. Withdraw collateral first.".to_string(),
        ));
    }

    let is_native_xrp = read_state(|s| {
        s.get_collateral_config(&vault.collateral_type)
            .map(|config| config.is_native_xrp())
            .unwrap_or(false)
    });
    if withdraw_close_completion_policy(is_native_xrp)
        == WithdrawCloseCompletionPolicy::KeepNativeXrpVaultOpen
    {
        log!(
            INFO,
            "[close_vault] Keeping native-XRP vault #{} open because the XRPL reserve remains locked",
            vault_id
        );
        return Err(ProtocolError::GenericError(
            native_xrp_reserve_locked_message(),
        ));
    }

    // Simply close the vault - no transfers needed
    mutate_state(|s| {
        // Make sure vault exists before attempting to remove
        if s.vault_id_to_vaults.contains_key(&vault_id) {
            // The vault must still exist when record_close_vault runs:
            // state::close_vault inside it performs the removal (primary map
            // + every secondary index) and traps on an unknown vault. An
            // earlier version removed the vault inline here first, so the
            // recorder's close always hit that trap and rolled the whole
            // call back — the endpoint could never succeed.
            crate::event::record_close_vault(s, vault_id, None);

            log!(
                INFO,
                "[close_vault] Successfully closed vault #{} for principal {}",
                vault_id,
                caller
            );
        } else {
            // Log that we tried to close a vault that was already gone
            log!(
                INFO,
                "[close_vault] Attempted to close vault #{} that was already removed",
                vault_id
            );
        }
    });

    // Return success with no block index (since no transfer was made)
    Ok(None)
}

#[cfg(test)]
mod close_vault_request_guard_tests {
    use super::*;
    use crate::state::{replace_state, State};

    #[test]
    fn close_vault_wires_cleanup_guard_immediately_after_slot_acquisition() {
        // Host-side unit tests cannot call the public endpoint because
        // `ic_cdk::caller()` and `ic_cdk::api::time()` require a canister
        // runtime. Pin the endpoint wiring structurally, alongside the
        // behavioral Drop test below, as other audit PoCs in this crate do.
        let source = include_str!("vault.rs");
        let close_start = source
            .find("pub async fn close_vault(vault_id: u64)")
            .expect("close_vault endpoint must exist");
        let close_end = source[close_start..]
            .find("pub async fn withdraw_collateral(vault_id: u64)")
            .map(|offset| close_start + offset)
            .expect("withdraw_collateral must follow close_vault");
        let close_body = &source[close_start..close_end];

        let acquire = close_body
            .find("mutate_state(|s| s.record_close_vault_request(caller));")
            .expect("close_vault must acquire the global close slot");
        let guard = close_body
            .find("let _close_request_guard = CloseVaultRequestGuard::new();")
            .expect("close_vault must install the cleanup guard");

        assert!(guard > acquire, "cleanup guard must follow slot acquisition");
        assert!(
            !close_body[acquire..guard]
                .lines()
                .any(|line| line.trim_start().starts_with("return")),
            "no return may occur between slot acquisition and guard installation"
        );
    }

    #[test]
    fn bot_processing_rejection_releases_close_concurrency_slot() {
        let mut state = State::default();
        // Simulate the slot acquired by `record_close_vault_request` without
        // depending on canister time in this host-side regression.
        state.concurrent_close_operations = 1;
        replace_state(state);

        let vault = Vault {
            owner: Principal::from_slice(&[1]),
            vault_id: 77,
            collateral_type: Principal::from_slice(&[2]),
            collateral_amount: 0,
            borrowed_icusd_amount: ICUSD::new(0),
            accrued_interest: ICUSD::new(0),
            last_accrual_time: 0,
            bot_processing: true,
        };

        let rejection = {
            let _guard = CloseVaultRequestGuard::new();
            require_vault_not_processing(&vault)
        };
        assert!(matches!(
            rejection,
            Err(ProtocolError::GenericError(message))
                if message == "Vault #77 is locked — bot liquidation in progress"
        ));
        assert_eq!(
            read_state(|state| state.concurrent_close_operations),
            0,
            "a rejected bot-processing vault must not retain a global close slot"
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OwnerExit { Full, Partial, Close }

/// Amounts use the ledger's native integer precision, including 18-decimal tokens.
/// The nonce determines the exact memo and created_at_time. Both accounts are default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerWithdrawal {
    pub vault_id: u64,
    pub nonce: u128,
    pub owner: Principal,
    pub ledger: Principal,
    pub gross: u64,
    pub fee: u64,
    pub net: u64,
    pub exit: OwnerExit,
}

#[cfg(test)]
mod owner_withdrawal_tests {
    use super::*;
    use management::DurableTransferError::*;
    use icrc_ledger_types::icrc1::transfer::TransferError;

    #[test]
    fn owner_withdrawal_native_units_and_fee_changes() {
        for (gross, fee) in [(1_000_000, 10), (100_000_000, 1_000_000),
            (1_000_000_000, 5_000), (1_000_000_000_000_000_000, 2_000_000_000_000)] {
            assert_eq!(withdrawal_net(gross, fee).unwrap() + fee, gross);
            assert_eq!(withdrawal_net(gross, fee / 2).unwrap() + fee / 2, gross);
            assert!(withdrawal_net(fee, fee).is_err());
            assert!(withdrawal_net(fee - 1, fee).is_err());
        }
    }

    #[test]
    fn owner_withdrawal_failed_ambiguous_and_success() {
        let mut state = State::default();
        let row = OwnerWithdrawal { vault_id: 203, owner: Principal::from_slice(&[1]),
            ledger: Principal::from_slice(&[2]), gross: 100_000_000, net: 99_000_000,
            fee: 1_000_000, nonce: 1u128 << 100, exit: OwnerExit::Close };
        for err in [TransferError::BadFee { expected_fee: 2_000_000u64.into() },
            TransferError::InsufficientFunds { balance: 99_000_000u64.into() }] {
            state.owner_withdrawals.insert(203, row.clone());
            assert!(finish_owner_withdrawal(&mut state, &row, Err(LedgerNoEffect(err))).is_err());
            assert!(!state.has_unresolved_sp_liquidation_for_vault(203));
        }
        state.owner_withdrawals.insert(203, row.clone());
        for err in [AmbiguousCall { code: 5, message: "lost callback".into() },
            AmbiguousResponse("unrepresentable block".into())] {
            assert!(finish_owner_withdrawal(&mut state, &row, Err(err)).is_err());
            assert_eq!(state.owner_withdrawals[&203], row);
            assert!(state.has_unresolved_sp_liquidation_for_vault(203));
        }
        assert_eq!(finish_owner_withdrawal(&mut state, &row, Ok(186)).unwrap(), 186);
        assert!(finish_owner_withdrawal(&mut state, &row, Ok(186)).is_err());
    }
}

fn withdrawal_net(gross: u64, fee: u64) -> Result<u64, ProtocolError> {
    gross.checked_sub(fee).filter(|n| *n > 0).ok_or_else(||
        ProtocolError::GenericError("Withdrawal must exceed the ledger fee".into()))
}

fn finish_owner_withdrawal(
    state: &mut State,
    row: &OwnerWithdrawal,
    result: Result<u64, management::DurableTransferError>,
) -> Result<u64, ProtocolError> {
    use management::DurableTransferError;
    let id = row.vault_id;
    if state.owner_withdrawals.get(&id) != Some(row) {
        return Err(ProtocolError::TemporarilyUnavailable("Withdrawal journal changed".into()));
    }
    let settled = match result {
        Ok(block) => Ok(block),
        // No redispatch is allowed. Only a typed failure of this first attempt
        // can release the reservation without a settlement block.
        Err(DurableTransferError::LedgerNoEffect(error)) => Err(ProtocolError::TransferError(error)),
        Err(_) => return Err(ProtocolError::TemporarilyUnavailable(format!(
            "Withdrawal {} has an unknown outcome. Do not retry until reconciled.", row.nonce))),
    };
    crate::event::journal_owner_withdrawal(state, crate::event::PendingPayoutEvent::OwnerWithdrawalFinished {
        vault_id: id, nonce: row.nonce, block: settled.as_ref().ok().copied(),
    });
    settled
}

async fn dispatch_owner_withdrawal(
    vault_id: u64, owner: Principal, ledger: Principal, configured_fee: u64,
    gross: u64, exit: OwnerExit,
) -> Result<u64, ProtocolError> {
    // BadFee refreshes the cache in the durable transfer helper. Never silently
    // increase the fee beyond the configured budget or retry from this callback.
    let fee = management::cached_fee_for(ledger).unwrap_or(configured_fee).min(configured_fee);
    let net = withdrawal_net(gross, fee)?;
    let row = mutate_state(|s| {
        let row = OwnerWithdrawal { vault_id, nonce: s.next_op_nonce(), owner, ledger, gross, fee, net, exit };
        crate::event::journal_owner_withdrawal(s, crate::event::PendingPayoutEvent::OwnerWithdrawalStarted {
            withdrawal: row.clone(),
        });
        row
    });
    let result = management::transfer_collateral_with_nonce_and_fee_status(
        net, Some(fee), owner, ledger, row.nonce,
    ).await;
    // Synchronous with the enclosing close event. A callback trap rolls back
    // this whole commit, leaving the pre-dispatch durable lock intact.
    mutate_state(|s| commit_owner_withdrawal(s, &row, result))
}

fn commit_owner_withdrawal(
    s: &mut State,
    row: &OwnerWithdrawal,
    result: Result<u64, management::DurableTransferError>,
) -> Result<u64, ProtocolError> {
    let vault_id = row.vault_id;
    if !s.vault_id_to_vaults.get(&vault_id).is_some_and(|v| {
        v.owner == row.owner && v.collateral_amount >= row.gross
            && (row.exit == OwnerExit::Partial || (v.collateral_amount == row.gross && v.borrowed_icusd_amount.0 == 0))
    }) {
        return Err(ProtocolError::TemporarilyUnavailable("Withdrawal vault changed".into()));
    }
    let block = finish_owner_withdrawal(s, row, result)?;
    let amount = ICP::new(row.gross);
    match row.exit {
        OwnerExit::Partial => crate::event::record_partial_collateral_withdrawn(s, vault_id, amount, block),
        OwnerExit::Full | OwnerExit::Close => {
            s.remove_margin_from_vault(vault_id, amount);
            crate::event::record_collateral_withdrawn(s, vault_id, amount, block);
        }
    }
    Ok(block)
}

/// Receipt-only recovery. Never dispatch a second payout. The durable row
/// excludes conflicting operations while the original caller supplies proof.
pub async fn reconcile_owner_withdrawal(vault_id: u64, block: u64) -> Result<u64, ProtocolError> {
    use crate::{icrc3_proof, native_icp_proof};
    use icrc_ledger_types::icrc1::account::Account;
    let owner = ic_cdk::caller();
    let _guard = GuardPrincipal::new(owner, "reconcile_owner_withdrawal")?;
    let row = read_state(|s| s.owner_withdrawals.get(&vault_id).cloned())
        .filter(|r| r.owner == owner && r.vault_id == vault_id)
        .ok_or(ProtocolError::CallerNotOwner)?;
    if crate::guard::is_vault_liquidating(vault_id) {
        return Err(ProtocolError::TemporarilyUnavailable("Withdrawal in progress".into()));
    }
    let memo = row.nonce.to_be_bytes();
    let time = management::nonce_to_created_at_time(row.nonce);
    let source = ic_cdk::id();
    let fee = if native_icp_proof::is_native_icp_ledger(row.ledger) {
        let proof = native_icp_proof::query_block(row.ledger, block).await.map_err(ProtocolError::GenericError)?;
        native_icp_proof::verify_transfer_block(&proof, source, owner, row.net, &memo, time)
            .map_err(ProtocolError::GenericError)?
    } else {
        let proof = icrc3_proof::fetch_icrc3_block(row.ledger, block).await.map_err(ProtocolError::GenericError)?;
        icrc3_proof::validate_icrc3_transfer_block(&proof, Some(Account::from(source)),
            Account::from(owner), row.net, Some(&memo), Some(time)).map_err(ProtocolError::GenericError)?;
        proof.fee.ok_or_else(|| ProtocolError::GenericError("Missing withdrawal fee".into()))?
    };
    if fee != row.fee || row.net.checked_add(fee) != Some(row.gross) {
        return Err(ProtocolError::GenericError("Withdrawal fee does not match".into()));
    }
    mutate_state(|s| {
        let confirmed = commit_owner_withdrawal(s, &row, Ok(block))?;
        if row.exit == OwnerExit::Close {
            crate::event::record_withdraw_and_close_vault(s, vault_id, ICP::new(row.gross), Some(confirmed));
        }
        Ok(confirmed)
    })
}

pub async fn withdraw_collateral(vault_id: u64) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::caller();
    let _guard_principal =
        GuardPrincipal::new(caller, &format!("withdraw_collateral_{}", vault_id))?;
    // AR-B-003: per-vault op lock; see guard.rs::VaultLiquidationGuard.
    let _vault_op_guard = VaultLiquidationGuard::new(vault_id)?;
    reject_active_xrp_sp_absorb_preflight(vault_id, ic_cdk::api::time())?;

    log!(
        INFO,
        "[withdraw_collateral] Request to withdraw collateral from vault #{} by principal {}",
        vault_id,
        caller
    );

    // Check vault exists and caller is owner
    let vault = read_state(|state| {
        state
            .vault_id_to_vaults
            .get(&vault_id)
            .cloned()
            .ok_or(ProtocolError::GenericError("Vault not found".to_string()))
    })?;

    require_vault_not_processing(&vault)?;

    // Check collateral status allows withdrawal
    let collateral_status = read_state(|s| s.get_collateral_status(&vault.collateral_type));
    if let Some(status) = collateral_status {
        if !status.allows_withdraw() {
            return Err(ProtocolError::GenericError(
                "Withdrawal is not allowed for this collateral type.".to_string(),
            ));
        }
    }

    if caller != vault.owner {
        log!(
            INFO,
            "[withdraw_collateral] Caller {} is not the owner of vault #{}",
            caller,
            vault_id
        );
        return Err(ProtocolError::CallerNotOwner);
    }

    // Check there's no debt
    if vault.borrowed_icusd_amount > ICUSD::new(0) {
        log!(
            INFO,
            "[withdraw_collateral] Vault #{} has outstanding debt of {} icUSD",
            vault_id,
            vault.borrowed_icusd_amount
        );
        return Err(ProtocolError::GenericError(format!(
            "Vault has {} icUSD debt. You must repay all debt before withdrawing collateral.",
            vault.borrowed_icusd_amount
        )));
    }

    // Check there's collateral to withdraw
    if vault.collateral_amount == 0 {
        log!(
            INFO,
            "[withdraw_collateral] Vault #{} has no collateral to withdraw",
            vault_id
        );
        return Err(ProtocolError::GenericError(
            "No collateral to withdraw".to_string(),
        ));
    }

    // Look up per-collateral config (incl. custody kind for P4 native-XRP routing).
    let (ledger_canister_id, ledger_fee, is_native_xrp) =
        read_state(|s| {
            let config = s.get_collateral_config(&vault.collateral_type).ok_or(
                ProtocolError::GenericError("Collateral type not configured".to_string()),
            )?;
            Ok::<_, ProtocolError>((
                config.ledger_canister_id,
                config.ledger_fee,
                config.is_native_xrp(),
            ))
        })?;

    // Get the amount to transfer
    let amount_to_transfer = ICP::from(vault.collateral_amount);
    log!(
        INFO,
        "[withdraw_collateral] Withdrawing {} from vault #{}",
        amount_to_transfer,
        vault_id
    );

    // P4: native-XRP collateral leaves the vault into an XrpClaim (settled later via
    // settle_xrp_claim, signed from the vault's custody address) instead of an ICRC
    // transfer. Collateral is debited with the claim; the XRPL fee is taken at settle
    // time (claimant-bears-fee), so the full amount becomes the claim.
    if is_native_xrp {
        let now_ns = ic_cdk::api::time();
        let claim_id = mutate_state(|s| {
            s.remove_margin_from_vault(vault_id, amount_to_transfer);
            crate::event::record_collateral_withdrawn(s, vault_id, amount_to_transfer, 0);
            record_xrp_claim(
                s,
                caller,
                caller,
                vault_id,
                amount_to_transfer.to_u64(),
                now_ns,
            )
        });
        log!(
            INFO,
            "[withdraw_collateral] vault #{} native-XRP collateral -> XRP claim #{}",
            vault_id,
            claim_id
        );
        return Ok(claim_id);
    }

    dispatch_owner_withdrawal(vault_id, caller, ledger_canister_id, ledger_fee,
        vault.collateral_amount, OwnerExit::Full).await
}

/// Only an owned, exact-zero-debt native-XRP vault can skip oracle validation.
pub fn native_xrp_withdrawal_without_oracle(
    state: &State,
    caller: Principal,
    vault_id: u64,
) -> bool {
    state
        .vault_id_to_vaults
        .get(&vault_id)
        .is_some_and(|vault| {
            vault.owner == caller
                && vault.borrowed_icusd_amount.0 == 0
                && state
                    .get_collateral_config(&vault.collateral_type)
                    .is_some_and(|c| c.is_native_xrp())
        })
}

/// Current-state admission used in the same synchronous block as the XRP claim.
/// Deposit activation minimums do not apply to withdrawals; settlement still charges fees.
fn native_xrp_partial_withdrawal_admission(
    state: &State,
    caller: Principal,
    vault_id: u64,
    amount: u64,
    now_ns: u64,
) -> Result<(), ProtocolError> {
    if caller == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    if state.frozen {
        return Err(ProtocolError::TemporarilyUnavailable(
            "Protocol is frozen".into(),
        ));
    }
    let vault = state
        .vault_id_to_vaults
        .get(&vault_id)
        .ok_or_else(|| ProtocolError::GenericError("Vault not found".into()))?;
    if vault.owner != caller {
        return Err(ProtocolError::CallerNotOwner);
    }
    let config = state
        .get_collateral_config(&vault.collateral_type)
        .ok_or_else(|| ProtocolError::GenericError("Collateral type not configured".into()))?;
    if !config.is_native_xrp() || !config.status.allows_withdraw() {
        return Err(ProtocolError::GenericError(
            "Native-XRP withdrawal is not allowed".into(),
        ));
    }
    if vault.bot_processing
        || state.bot_claims.contains_key(&vault_id)
        || state.has_pending_nicp_claim(vault_id)
        || state.pending_borrow_mints.contains_key(&vault_id)
        || state.has_unresolved_push_sweep_for_vault(vault_id)
        || state.has_unresolved_sp_liquidation_for_vault(vault_id)
    {
        return Err(ProtocolError::TemporarilyUnavailable(
            "Vault has an unresolved operation".into(),
        ));
    }
    ensure_no_active_xrp_sp_absorb_preflight(state, vault_id, now_ns)?;
    if amount == 0 {
        return Err(ProtocolError::AmountTooLow { minimum_amount: 1 });
    }
    if amount > vault.collateral_amount {
        return Err(ProtocolError::GenericError(
            "Withdrawal exceeds available collateral".into(),
        ));
    }
    if vault.borrowed_icusd_amount.0 > 0 {
        // Even one e8s of debt needs a real, fresh price and CR headroom. Never forgive
        // native-XRP debt here just to make an oracle-free withdrawal admissible.
        let fresh = config
            .last_price_timestamp
            .is_some_and(|ts| ts <= now_ns && now_ns - ts <= 600_000_000_000);
        let price = state
            .get_collateral_price_decimal(&vault.collateral_type)
            .filter(|p| *p > rust_decimal::Decimal::ZERO)
            .filter(|_| fresh)
            .ok_or_else(|| {
                ProtocolError::TemporarilyUnavailable("No fresh native-XRP price available".into())
            })?;
        let base = state.get_min_collateral_ratio_for(&vault.collateral_type);
        let recovery = state.get_recovery_cr_for(&vault.collateral_type);
        let min_ratio = if state.mode == Mode::Recovery && recovery > base {
            recovery
        } else {
            base
        };
        let required = crate::numeric::icusd_to_collateral_amount(
            vault.borrowed_icusd_amount * min_ratio,
            price,
            config.decimals,
        )
        .max(1);
        if vault.collateral_amount.saturating_sub(amount) < required {
            return Err(ProtocolError::GenericError(
                "Withdrawal would violate the minimum collateral ratio".into(),
            ));
        }
    }
    Ok(())
}

pub async fn withdraw_partial_collateral(vault_id: u64, amount: u64) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::caller();
    let _guard_principal = GuardPrincipal::new(caller, &format!("withdraw_partial_{}", vault_id))?;
    // AR-B-003: per-vault op lock. The post-await commit debits the vault by
    // the pre-await withdraw amount; without this lock a concurrent
    // liquidation/redemption could shrink the vault first, leaving phantom
    // collateral on the books after the transfer already paid the owner.
    let _vault_op_guard = VaultLiquidationGuard::new(vault_id)?;

    let withdraw_amount: ICP = ICP::new(amount);

    // INT-004: accrue interest on this vault before any CR-relevant read so
    // the withdrawal headroom is computed against fresh debt. Mirrors the
    // pattern already used in `borrow_from_vault_internal` and both
    // `repay_to_vault` entry points. `accrue_single_vault` is a no-op when
    // the vault has no debt or when the elapsed window is zero.
    let now = ic_cdk::api::time();
    reject_active_xrp_sp_absorb_preflight(vault_id, now)?;
    mutate_state(|s| s.accrue_single_vault(vault_id, now));

    let native_xrp = read_state(|s| s.vault_id_to_vaults.get(&vault_id)
        .and_then(|v| s.get_collateral_config(&v.collateral_type)).is_some_and(|c| c.is_native_xrp()));
    if native_xrp {
        return mutate_state(|s| {
            native_xrp_partial_withdrawal_admission(s, caller, vault_id, amount, now)?;
            crate::event::record_partial_collateral_withdrawn(s, vault_id, withdraw_amount, 0);
            Ok(record_xrp_claim(s, caller, caller, vault_id, amount, now))
        });
    }

    // Read vault, per-collateral price + config from state
    let (
        vault,
        collateral_price,
        config_decimals,
        ledger_canister_id,
        ledger_fee,
        min_deposit,
        is_native_xrp,
    ) = match read_state(|s| match s.vault_id_to_vaults.get(&vault_id) {
        Some(vault) => {
            let price = s
                .get_collateral_price_decimal(&vault.collateral_type)
                .ok_or("No price available for collateral. Price feed may be down.")?;
            let config = s
                .get_collateral_config(&vault.collateral_type)
                .ok_or("Collateral type not configured.")?;
            Ok((
                vault.clone(),
                price,
                config.decimals,
                config.ledger_canister_id,
                config.ledger_fee,
                config.min_collateral_deposit,
                config.is_native_xrp(),
            ))
        }
        None => Err("Vault not found. Please check the vault ID."),
    }) {
        Ok(result) => result,
        Err(msg) => return Err(ProtocolError::GenericError(msg.to_string())),
    };

    require_vault_not_processing(&vault)?;

    if min_deposit > 0 && withdraw_amount < ICP::new(min_deposit) {
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: min_deposit,
        });
    }

    log!(
        INFO,
        "[withdraw_partial_collateral] Request to withdraw {} from vault #{} by principal {}",
        withdraw_amount,
        vault_id,
        caller
    );

    // Check collateral status allows withdrawal
    let collateral_status = read_state(|s| s.get_collateral_status(&vault.collateral_type));
    if let Some(status) = collateral_status {
        if !status.allows_withdraw() {
            return Err(ProtocolError::GenericError(
                "Withdrawal is not allowed for this collateral type.".to_string(),
            ));
        }
    }

    if caller != vault.owner {
        return Err(ProtocolError::CallerNotOwner);
    }

    let vault_collateral = ICP::from(vault.collateral_amount);

    if vault_collateral == ICP::new(0) {
        return Err(ProtocolError::GenericError(
            "No collateral to withdraw".to_string(),
        ));
    }

    // Forgive dust debt: if remaining debt is below threshold, zero it out
    let has_dust = vault.borrowed_icusd_amount.0 > 0
        && vault.borrowed_icusd_amount.0 <= crate::state::DUST_DEBT_THRESHOLD;
    if has_dust {
        log!(
            INFO,
            "[withdraw_partial_collateral] Forgiving dust debt of {} on vault #{}",
            vault.borrowed_icusd_amount,
            vault_id
        );
        mutate_state(|s| {
            if let Some(v) = s.vault_id_to_vaults.get_mut(&vault_id) {
                v.borrowed_icusd_amount = ICUSD::new(0);
                v.accrued_interest = ICUSD::new(0);
            }
            // Wave-8b LIQ-002: dust forgiveness changes debt → re-key.
            s.reindex_vault_cr(vault_id);
        });
    }

    // Calculate max withdrawable amount that keeps CR >= minimum
    let max_withdrawable = if vault.borrowed_icusd_amount == ICUSD::new(0) || has_dust {
        // No debt (or dust forgiven) — can withdraw everything
        vault_collateral
    } else {
        // min_collateral_value = debt * min_ratio
        // min_collateral_amount = icusd_to_collateral_amount(min_collateral_value, price, decimals)
        // max_withdrawable = current_collateral - min_collateral_amount
        let min_ratio = read_state(|s| {
            let base = s.get_min_collateral_ratio_for(&vault.collateral_type);
            if s.mode == Mode::Recovery {
                let recovery_cr = s.get_recovery_cr_for(&vault.collateral_type);
                if recovery_cr > base {
                    recovery_cr
                } else {
                    base
                }
            } else {
                base
            }
        });
        let min_collateral_value: ICUSD = vault.borrowed_icusd_amount * min_ratio;
        let min_collateral_raw = crate::numeric::icusd_to_collateral_amount(
            min_collateral_value,
            collateral_price,
            config_decimals,
        );
        let min_collateral = ICP::from(min_collateral_raw);

        if vault_collateral <= min_collateral {
            return Err(ProtocolError::GenericError(
                "No excess collateral to withdraw. Your vault is already at or below the minimum collateral ratio.".to_string()
            ));
        }

        vault_collateral - min_collateral
    };

    if withdraw_amount > max_withdrawable {
        return Err(ProtocolError::GenericError(format!(
            "Withdrawal amount exceeds maximum. Max withdrawable: {} (keeps CR above minimum).",
            max_withdrawable
        )));
    }

    log!(
        INFO,
        "[withdraw_partial_collateral] Max withdrawable: {}, requested: {} from vault #{}",
        max_withdrawable,
        withdraw_amount,
        vault_id
    );

    // Note: margin is reduced in record_partial_collateral_withdrawn (via remove_margin_from_vault)
    // after the transfer succeeds. Do NOT also subtract here — that would double-deduct.

    // P4: native-XRP collateral leaves into an XrpClaim instead of an ICRC transfer.
    // Reduce the vault collateral (same as the ICRC success path) and record the
    // claim; the full withdraw_amount becomes the claim (XRPL fee taken at settle).
    if is_native_xrp {
        let now_ns = ic_cdk::api::time();
        let claim_id = mutate_state(|s| {
            crate::event::record_partial_collateral_withdrawn(s, vault_id, withdraw_amount, 0);
            record_xrp_claim(
                s,
                caller,
                caller,
                vault_id,
                withdraw_amount.to_u64(),
                now_ns,
            )
        });
        log!(
            INFO,
            "[withdraw_partial_collateral] vault #{} native-XRP collateral -> XRP claim #{}",
            vault_id,
            claim_id
        );
        return Ok(claim_id);
    }

    dispatch_owner_withdrawal(vault_id, caller, ledger_canister_id, ledger_fee,
        amount, OwnerExit::Partial).await
}

/// Internal withdraw-collateral-and-close logic without guard management.
///
/// Called by both `withdraw_and_close_vault` (which acquires its own
/// `withdraw_and_close_{id}` guard) and `repay_and_close_vault` (which holds
/// a single `repay_and_close_{id}` guard spanning repay + withdraw + close).
///
/// Forgives dust debt, validates collateral status, reserves the
/// exact ICRC transfer until the ledger confirms its outcome. ICRC collateral closes the vault
/// after transfer; native-XRP collateral creates a claim and leaves the vault
/// open because the XRPL account reserve stays locked.
async fn withdraw_and_close_vault_internal(
    caller: Principal,
    vault_id: u64,
) -> Result<Option<u64>, ProtocolError> {
    log!(
        INFO,
        "[withdraw_and_close] Request for vault #{} by principal {}",
        vault_id,
        caller
    );
    reject_active_xrp_sp_absorb_preflight(vault_id, ic_cdk::api::time())?;

    // Check if the vault exists first
    let vault = read_state(|s| {
        s.vault_id_to_vaults
            .get(&vault_id)
            .cloned()
            .ok_or(ProtocolError::GenericError(format!(
                "Vault #{} not found",
                vault_id
            )))
    })?;

    require_vault_not_processing(&vault)?;

    // Check collateral status allows withdraw + close
    let collateral_status = read_state(|s| s.get_collateral_status(&vault.collateral_type));
    if let Some(status) = collateral_status {
        if !status.allows_withdraw() || !status.allows_close() {
            return Err(ProtocolError::GenericError(
                "Withdraw-and-close is not allowed for this collateral type.".to_string(),
            ));
        }
    }

    // Verify caller is the owner
    if caller != vault.owner {
        log!(
            INFO,
            "[withdraw_and_close] Principal {} is not the owner of vault #{}",
            caller,
            vault_id
        );
        return Err(ProtocolError::CallerNotOwner);
    }

    // SEC-10: only exactly zero native-XRP debt may release all collateral.
    // Preserve the legacy dust policy for other collateral types.
    if vault.borrowed_icusd_amount.0 > 0 && read_state(|s| s.get_collateral_config(&vault.collateral_type).is_some_and(|c| c.is_native_xrp())) {
        return Err(ProtocolError::GenericError("Repay all native-XRP vault debt before withdrawing all collateral".into()));
    }

    // Forgive dust debt before checking
    if vault.borrowed_icusd_amount.0 > 0
        && vault.borrowed_icusd_amount.0 <= crate::state::DUST_DEBT_THRESHOLD
    {
        log!(
            INFO,
            "[withdraw_and_close] Forgiving dust debt of {} on vault #{}",
            vault.borrowed_icusd_amount,
            vault_id
        );
        mutate_state(|s| {
            if let Some(v) = s.vault_id_to_vaults.get_mut(&vault_id) {
                v.borrowed_icusd_amount = ICUSD::new(0);
                v.accrued_interest = ICUSD::new(0);
            }
            // Wave-8b LIQ-002: dust forgiveness changes debt → re-key.
            s.reindex_vault_cr(vault_id);
        });
    } else if vault.borrowed_icusd_amount > ICUSD::new(0) {
        log!(
            INFO,
            "[withdraw_and_close] Vault #{} has outstanding debt of {} icUSD",
            vault_id,
            vault.borrowed_icusd_amount
        );
        return Err(ProtocolError::GenericError(format!(
            "Cannot close vault while it has outstanding debt of {} icUSD. Please repay all debt first.",
            vault.borrowed_icusd_amount
        )));
    }

    // Look up per-collateral config
    let (ledger_canister_id, ledger_fee, is_native_xrp) =
        read_state(|s| {
            let config = s.get_collateral_config(&vault.collateral_type).ok_or(
                ProtocolError::GenericError("Collateral type not configured".to_string()),
            )?;
            Ok::<_, ProtocolError>((
                config.ledger_canister_id,
                config.ledger_fee,
                config.is_native_xrp(),
            ))
        })?;

    // If there's collateral, withdraw it first
    let mut block_index: Option<u64> = None;
    let amount_to_transfer = ICP::from(vault.collateral_amount);

    if amount_to_transfer > ICP::new(0) {
        log!(
            INFO,
            "[withdraw_and_close] Withdrawing {} from vault #{}",
            amount_to_transfer,
            vault_id
        );

        // P4: native-XRP collateral leaves into an XrpClaim, not an ICRC transfer.
        if is_native_xrp {
            let now_ns = ic_cdk::api::time();
            let claim_id = mutate_state(|s| {
                s.remove_margin_from_vault(vault_id, amount_to_transfer);
                crate::event::record_collateral_withdrawn(s, vault_id, amount_to_transfer, 0);
                record_xrp_claim(
                    s,
                    caller,
                    caller,
                    vault_id,
                    amount_to_transfer.to_u64(),
                    now_ns,
                )
            });
            log!(
                INFO,
                "[withdraw_and_close] vault #{} native-XRP collateral -> XRP claim #{}",
                vault_id,
                claim_id
            );
            block_index = Some(claim_id);
        } else {
            block_index = Some(dispatch_owner_withdrawal(
                vault_id, caller, ledger_canister_id, ledger_fee,
                vault.collateral_amount, OwnerExit::Close,
            ).await?);
        } // end native-XRP `else` (the ICRC transfer path)
    } else {
        log!(
            INFO,
            "[withdraw_and_close] Vault #{} has no collateral to withdraw",
            vault_id
        );
    };

    if withdraw_close_completion_policy(is_native_xrp)
        == WithdrawCloseCompletionPolicy::KeepNativeXrpVaultOpen
    {
        log!(
            INFO,
            "[withdraw_and_close] Keeping native-XRP vault #{} open because the XRPL reserve remains locked",
            vault_id
        );
        return Ok(block_index);
    }

    // Now close the vault - only if we've successfully transferred any funds
    // or if there were no funds to transfer
    mutate_state(|s| {
        // Make sure vault exists before attempting to remove
        if s.vault_id_to_vaults.contains_key(&vault_id) {
            // Record the combined withdraw and close event
            crate::event::record_withdraw_and_close_vault(
                s,
                vault_id,
                amount_to_transfer,
                block_index,
            );

            log!(
                INFO,
                "[withdraw_and_close] Successfully closed vault #{} for principal {}",
                vault_id,
                caller
            );
        } else {
            // Log that we tried to close a vault that was already gone
            log!(
                INFO,
                "[withdraw_and_close] Attempted to close vault #{} that was already removed",
                vault_id
            );
        }
    });

    // Return the block index if we did a transfer, otherwise None
    Ok(block_index)
}

pub async fn withdraw_and_close_vault(vault_id: u64) -> Result<Option<u64>, ProtocolError> {
    let caller = ic_cdk::caller();
    // Use a specific name for better tracking
    let _guard_principal =
        GuardPrincipal::new(caller, &format!("withdraw_and_close_{}", vault_id))?;
    // AR-B-003: per-vault op lock; see guard.rs::VaultLiquidationGuard.
    let _vault_op_guard = VaultLiquidationGuard::new(vault_id)?;

    withdraw_and_close_vault_internal(caller, vault_id).await
}

/// Compound repay + withdraw + close in a single canister call.
///
/// Pulls icUSD via `icrc2_transfer_from` to zero the vault's debt, then
/// withdraws all collateral and deletes the vault — all under a single
/// `repay_and_close_{vault_id}` guard. This lets Oisy / ICRC-49 signer
/// wallets close a borrowed vault with 2 consent screens (approve + this
/// call) instead of 4 (approve + repay + approve + withdraw_and_close)
/// when calling the separate methods sequentially.
///
/// `arg.amount` is the icUSD amount to repay. Per `repay_to_vault_internal`,
/// the amount is capped to actual debt; after a successful payment a positive
/// residual below 0.1 icUSD is forgiven. If debt remains, the existing close
/// rules apply and a failed close leaves the repayment in place.
///
/// Returns the icUSD repay block index and the optional collateral-return
/// block index (None if the vault had no collateral, e.g. due to liquidation).
#[derive(candid::CandidType, candid::Deserialize, Clone, Debug)]
pub struct RepayAndCloseSuccess {
    pub repay_block_index: u64,
    pub collateral_return_block_index: Option<u64>,
}

pub async fn repay_and_close_vault(arg: VaultArg) -> Result<RepayAndCloseSuccess, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let vault_id = arg.vault_id;
    let guard_principal = GuardPrincipal::new(caller, &format!("repay_and_close_{}", vault_id))?;
    // AR-B-003: per-vault op lock spanning repay + withdraw + close.
    let _vault_op_guard = match VaultLiquidationGuard::new(vault_id) {
        Ok(g) => g,
        Err(e) => {
            guard_principal.fail();
            return Err(e);
        }
    };

    // Phase 1: repay. On failure the guard fails and we propagate the error —
    // no collateral movement attempted. `is_full_close=true` lets vaults stuck
    // in the (DUST_DEBT_THRESHOLD, MIN_ICUSD_AMOUNT) zone clear their debt
    // here, since the close phase below will zero the vault entirely.
    let repay_block_index = match repay_to_vault_internal(caller, arg, true).await {
        Ok(idx) => idx,
        Err(e) => {
            guard_principal.fail();
            return Err(e);
        }
    };

    // Phase 2: withdraw + close. If this fails (e.g. collateral transfer
    // bounces), the repay is already on-chain — the vault stays open with
    // debt=0 and full collateral, recoverable via the existing
    // `withdraw_and_close_vault` endpoint. Surface a descriptive error.
    match withdraw_and_close_vault_internal(caller, vault_id).await {
        Ok(collateral_return_block_index) => {
            guard_principal.complete();
            Ok(RepayAndCloseSuccess {
                repay_block_index,
                collateral_return_block_index,
            })
        }
        Err(e) => {
            guard_principal.fail();
            log!(
                INFO,
                "[repay_and_close_vault] Repay succeeded (block {}) but withdraw/close failed for vault #{}: {:?}. Vault is recoverable via withdraw_and_close_vault.",
                repay_block_index,
                vault_id,
                e
            );
            Err(e)
        }
    }
}

pub async fn liquidate_vault_partial(
    vault_id: u64,
    icusd_amount: u64,
) -> Result<SuccessWithFee, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let operation_name = format!("liquidate_vault_partial_{}", vault_id);
    let is_configured_stability_pool =
        read_state(|state| state.stability_pool_canister == Some(caller));
    let guard_principal = if is_configured_stability_pool {
        GuardPrincipal::new_system(caller, &operation_name)?
    } else {
        GuardPrincipal::new(caller, &operation_name)?
    };
    reject_if_bot_processing(vault_id)?; // LIQ-101: don't double-seize a bot-claimed vault
                                         // BK-001/002: per-vault lock so two different callers can't race this vault
                                         // and both be paid the full pre-state collateral from the shared pool.
    let _vault_liq_guard = VaultLiquidationGuard::new(vault_id)?;
    if let Err(e) = reject_active_xrp_sp_absorb_preflight(vault_id, ic_cdk::api::time()) {
        guard_principal.fail();
        return Err(e);
    }

    // Wave-8b LIQ-002 band gate deactivated 2026-05-18. The per-vault CR
    // check below remains the authoritative liquidatability test. See
    // `tests/audit_pocs_liq_002_sorted_troves_index.rs` ("Layer 2.5 —
    // band gate DEACTIVATION fence") for background. The helper
    // `state::is_within_liquidation_band` is preserved as dead code for
    // future MEV-resistance re-introduction (per-collateral index +
    // liquidatable-filtered floor).

    let liquidation_amount: ICUSD = icusd_amount.into();

    // LIQ-0XX: a requested amount of exactly zero is always rejected,
    // regardless of the dust rule below (which can still close a vault
    // whose FULL debt is small, but never accepts a caller-requested 0).
    if liquidation_amount == ICUSD::new(0) {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "Cannot liquidate zero amount".to_string(),
        ));
    }

    // Step 1: Validate vault is liquidatable and get partial liquidation amounts
    let (
        vault,
        collateral_price,
        config_decimals,
        collateral_price_usd,
        _mode,
        max_liquidatable_debt,
        collateral_to_liquidator,
        total_to_seize,
        protocol_cut,
    ) = match read_state(|s| {
        match s.vault_id_to_vaults.get(&vault_id) {
            Some(vault) => {
                // Check collateral status allows liquidation
                if let Some(status) = s.get_collateral_status(&vault.collateral_type) {
                    if !status.allows_liquidation() {
                        return Err(
                            "Liquidation is not allowed for this collateral type.".to_string()
                        );
                    }
                }

                let price = s
                    .get_collateral_price_decimal(&vault.collateral_type)
                    .ok_or_else(|| {
                        "No price available for collateral. Price feed may be down.".to_string()
                    })?;
                let decimals = s
                    .get_collateral_config(&vault.collateral_type)
                    .map(|c| c.decimals)
                    .unwrap_or(8);
                let collateral_price_usd = UsdIcp::from(price);
                let ratio = compute_collateral_ratio(vault, collateral_price_usd, s);
                let min_liq_ratio = s.get_min_liquidation_ratio_for(&vault.collateral_type);

                if ratio >= min_liq_ratio {
                    Err(format!(
                        "Vault #{} is not liquidatable. Current ratio: {}, minimum: {}",
                        vault_id,
                        ratio.to_f64(),
                        min_liq_ratio.to_f64()
                    ))
                } else {
                    // LIQ-0XX: single shared decision point for the amount —
                    // dust-vault full-close, cap (recovery/partial), requested
                    // amount, min floor, and the LIQ-003 residual round-up.
                    let actual_liquidation_amount = s.effective_liquidation_amount(
                        vault,
                        collateral_price_usd,
                        Some(liquidation_amount),
                    );

                    if actual_liquidation_amount == ICUSD::new(0) {
                        return Err("Cannot liquidate zero amount".to_string());
                    }

                    // Calculate collateral to transfer (debt + liquidation bonus)
                    let liq_bonus = s.get_liquidation_bonus_for(&vault.collateral_type);
                    let protocol_share = s.get_liquidation_protocol_share();
                    let collateral_raw = crate::numeric::icusd_to_collateral_amount(
                        actual_liquidation_amount,
                        price,
                        decimals,
                    );
                    let total_to_seize = ICP::from(crate::numeric::collateral_with_bonus_capped(
                        collateral_raw,
                        liq_bonus,
                        vault.collateral_amount,
                    ));

                    // Split: protocol gets a share of the bonus portion (liquidator's profit)
                    let bonus_portion = total_to_seize.to_u64().saturating_sub(collateral_raw);
                    let protocol_cut = (rust_decimal::Decimal::from(bonus_portion)
                        * protocol_share.0)
                        .to_u64()
                        .unwrap_or(0);
                    let collateral_to_liquidator =
                        ICP::from(total_to_seize.to_u64() - protocol_cut);

                    Ok((
                        vault.clone(),
                        price,
                        decimals,
                        collateral_price_usd,
                        s.mode,
                        actual_liquidation_amount,
                        collateral_to_liquidator,
                        total_to_seize,
                        protocol_cut,
                    ))
                }
            }
            None => Err(format!("Vault #{} not found", vault_id)),
        }
    }) {
        Ok(result) => result,
        Err(msg) => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(msg));
        }
    };

    // LIQ-0XX: min_icusd_amount applies to the FINAL (post-cap, post-dust-
    // round-up) amount, and is skipped when that amount closes the vault
    // fully — a dust vault must be closable even if the liquidator's
    // requested amount, or the computed cap, is below the floor. `vault`
    // here is the pre-liquidation snapshot, so `vault.borrowed_icusd_amount`
    // is the full debt being compared against.
    if max_liquidatable_debt < read_state(|s| s.min_icusd_amount)
        && max_liquidatable_debt != vault.borrowed_icusd_amount
    {
        guard_principal.fail();
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: read_state(|s| s.min_icusd_amount).to_u64(),
        });
    }

    log!(INFO,
        "[liquidate_vault_partial] Vault #{}: liquidating {} icUSD (max: {}), getting {} ICP collateral (protocol fee: {} ICP)",
        vault_id,
        max_liquidatable_debt.to_u64(),
        vault.borrowed_icusd_amount.to_u64(),
        collateral_to_liquidator.to_u64(),
        protocol_cut
    );

    // Step 2: Take icUSD from liquidator
    let icusd_block_index = match transfer_icusd_from(max_liquidatable_debt, caller).await {
        Ok(block_index) => {
            log!(
                INFO,
                "[liquidate_vault_partial] Received {} icUSD from liquidator",
                max_liquidatable_debt.to_u64()
            );
            block_index
        }
        Err(transfer_from_error) => {
            guard_principal.fail();
            return Err(ProtocolError::TransferFromError(
                transfer_from_error,
                max_liquidatable_debt.to_u64(),
            ));
        }
    };

    // Step 3: Update protocol state (partial liquidation)
    let (interest_share, xrp_claim_id, applied_protocol_cut, liquidation_operation_id) = mutate_state(|s| {
        // Compute proportional interest share before reducing debt
        let interest_share = if let Some(vault) = s.vault_id_to_vaults.get(&vault_id) {
            if vault.accrued_interest.0 > 0 && vault.borrowed_icusd_amount.0 > 0 {
                let share = crate::numeric::checked_proportional_amount(
                    max_liquidatable_debt.0,
                    vault.borrowed_icusd_amount.0,
                    vault.accrued_interest.0,
                )
                .unwrap_or(0);
                ICUSD::new(share.min(vault.accrued_interest.0))
            } else {
                ICUSD::new(0)
            }
        } else {
            ICUSD::new(0)
        };

        // Reduce vault debt and collateral directly
        // Vault loses total_to_seize (liquidator + protocol cut)
        //
        // AR-B-001/BK-001 (audit 2026-06-09): the applied amounts captured
        // here also drive the PAYOUT below. Pre-fix, the payout used the
        // stale pre-await `collateral_to_liquidator`, so any concurrent
        // reduction of this vault paid the liquidator collateral the vault
        // no longer had, draining the shared pool. The per-vault op lock
        // makes such a reduction unreachable; the re-capped payout keeps any
        // residual drift solvency-safe.
        let mut debt_applied = max_liquidatable_debt;
        let mut collateral_applied = total_to_seize.to_u64();
        if let Some(vault) = s.vault_id_to_vaults.get_mut(&vault_id) {
            // ASYNC-001: cap each reduction to the CURRENT vault state and
            // saturating_sub. A concurrent partial liquidation may have reduced
            // this vault between our pre-await read and now; without the cap the
            // ICUSD Token::sub would underflow-PANIC and the raw u64 collateral
            // sub would WRAP, both after the liquidator's icUSD was already pulled.
            debt_applied = max_liquidatable_debt.min(vault.borrowed_icusd_amount);
            collateral_applied = total_to_seize.to_u64().min(vault.collateral_amount);
            let interest_applied = interest_share.min(vault.accrued_interest);
            vault.borrowed_icusd_amount = vault.borrowed_icusd_amount.saturating_sub(debt_applied);
            vault.collateral_amount = vault.collateral_amount.saturating_sub(collateral_applied);
            vault.accrued_interest = vault.accrued_interest.saturating_sub(interest_applied);
        }
        let (payout_to_liquidator, applied_protocol_cut) =
            liquidation_collateral_split(protocol_cut, collateral_applied);
        let payout_to_liquidator = ICP::from(payout_to_liquidator);

        // Wave-10 LIQ-008: append the gross debt cleared to the rolling-
        // window log. Records all liquidations (healthy and underwater) so
        // the circuit breaker can pause auto-publishing during cascades.
        crate::event::record_liquidation_for_breaker(s, max_liquidatable_debt.to_u64());

        // Wave-8e LIQ-005: per-call deficit accrual against the APPLIED
        // amounts. Predicate: seized USD < debt cleared.
        let seized_usd = crate::numeric::collateral_usd_value(
            collateral_applied,
            collateral_price,
            config_decimals,
        );
        let shortfall = if seized_usd < debt_applied {
            debt_applied - seized_usd
        } else {
            ICUSD::new(0)
        };
        if shortfall.0 > 0 {
            crate::event::record_deficit_accrued(
                s,
                crate::event::DeficitSource::Liquidation { vault_id },
                shortfall,
                ic_cdk::api::time(),
            );
            if s.check_deficit_readonly_latch() {
                log!(INFO,
                    "[LIQ-005] deficit threshold {} crossed by partial vault #{} shortfall {}; auto-latched ReadOnly",
                    s.deficit_readonly_threshold_e8s, vault_id, shortfall.to_u64()
                );
            }
        }

        // Record the partial liquidation event (applied payout, so replay's
        // per-event deduction mirrors live state exactly)
        let event = crate::event::Event::PartialLiquidateVault {
            vault_id,
            liquidator_payment: max_liquidatable_debt,
            icp_to_liquidator: payout_to_liquidator,
            liquidator: Some(caller),
            icp_rate: Some(collateral_price_usd),
            protocol_fee_collateral: if protocol_cut > 0 {
                Some(applied_protocol_cut)
            } else {
                None
            },
            ledger_fee_collateral: None,
            timestamp: Some(ic_cdk::api::time()),
            three_usd_reserves_e8s: None,
        };
        crate::storage::record_event(&event);

        // Liquidator-reward payout: PendingMarginTransfer for ICRC, XrpClaim for
        // native-XRP. Capture vault.owner (custody key) BEFORE cleanup_if_drained.
        let nonce = s.next_op_nonce();
        let xrp_claim_id = queue_collateral_payout(
            s,
            vault_id,
            vault.owner,
            caller,
            payout_to_liquidator,
            vault.collateral_type,
            nonce,
            ic_cdk::api::time(),
        );

        // Shared drain rule (see state::cleanup_if_drained): remove the vault
        // if this liquidation emptied it, else re-key its CR index entry.
        if s.cleanup_if_drained(vault_id) {
            log!(
                INFO,
                "[liquidate_vault_partial] Vault #{} fully liquidated — removed",
                vault_id
            );
        }

        log!(
            INFO,
            "[liquidate_vault_partial] Partial liquidation completed, {} pending transfers created",
            1
        );
        (interest_share, xrp_claim_id, applied_protocol_cut, nonce)
    });

    // Journal unsupported collateral synchronously before any post-commit
    // await so the protocol fee obligation cannot disappear on interruption.
    let unsupported_treasury_fee_held = applied_protocol_cut > 0
        && vault.collateral_type != crate::state::xrp_collateral_principal()
        && crate::treasury::hold_unsupported_liquidation_fee_if_needed(
            applied_protocol_cut,
            vault.collateral_type,
        );
    let treasury_fee_source = if applied_protocol_cut > 0 && !unsupported_treasury_fee_held {
        crate::treasury::admit_liquidation_fee_to_treasury(
            applied_protocol_cut, vault.collateral_type, liquidation_operation_id,
        )
    } else { None };

    // Route interest share via N-way split
    // IC-B-002 (audit 2026-06-09): re-queue any unminted interest share so the
    // next flush retries it instead of silently dropping treasury revenue.
    let unminted_interest =
        crate::treasury::distribute_interest(interest_share, vault.collateral_type).await;
    if unminted_interest.to_u64() > 0 {
        mutate_state(|s| {
            s.restore_pending_interest_for_pool(vault.collateral_type, unminted_interest.to_u64())
        });
    }

    // Send protocol's liquidation fee cut to treasury (fire-and-forget)
    if applied_protocol_cut > 0 {
        if vault.collateral_type == crate::state::xrp_collateral_principal() {
            // P5: native-XRP protocol fee -> a developer-settleable XrpClaim (the
            // ICRC treasury transfer cannot target the synthetic XRP ledger). Keyed
            // by collateral_type (not a vault lookup, since the vault may already be
            // drained/removed by cleanup_if_drained above).
            let dev = read_state(|s| s.developer_principal);
            let now_ns = ic_cdk::api::time();
            mutate_state(|s| {
                record_xrp_claim(
                    s,
                    dev,
                    vault.owner,
                    vault.vault_id,
                    applied_protocol_cut,
                    now_ns,
                );
            });
        } else if let Some(source) = treasury_fee_source {
            crate::treasury::process_treasury_stable_transfer(source).await;
        }
    }

    // Step 4: Process transfer (same as complete liquidation)
    match try_process_pending_transfers_immediate(vault_id).await {
        Ok(processed_count) => {
            log!(
                INFO,
                "[liquidate_vault_partial] Successfully processed {} transfers immediately",
                processed_count
            );
        }
        Err(e) => {
            log!(INFO, "[liquidate_vault_partial] Immediate processing failed: {}. Transfers will be retried via timer", e);
            schedule_transfer_retry(vault_id, 0);
        }
    }

    ic_cdk_timers::set_timer(std::time::Duration::from_secs(2), move || {
        ic_cdk::spawn(async move {
            log!(
                INFO,
                "[liquidate_vault_partial] Backup timer processing transfers for vault #{}",
                vault_id
            );
            let _ = crate::process_pending_transfer().await;
        })
    });

    guard_principal.complete();

    // Calculate fee (liquidator bonus)
    let liquidator_value_received = crate::numeric::collateral_usd_value(
        collateral_to_liquidator.to_u64(),
        collateral_price,
        config_decimals,
    );
    let fee_amount = if liquidator_value_received > max_liquidatable_debt {
        liquidator_value_received - max_liquidatable_debt
    } else {
        ICUSD::new(0)
    };

    log!(INFO, "[liquidate_vault_partial] Partial liquidation completed. Block index: {}, Fee: {}, Collateral: {}",
         icusd_block_index, fee_amount.to_u64(), collateral_to_liquidator.to_u64());

    Ok(SuccessWithFee {
        block_index: icusd_block_index,
        fee_amount_paid: fee_amount.to_u64(),
        collateral_amount_received: Some(collateral_to_liquidator.to_u64()),
        debt_liquidated_e8s: Some(max_liquidatable_debt.to_u64()), // SP-101
        stable_pulled_e6s: None, // SP-110 (icUSD path: no stable surcharge)
        xrp_claim_id,
    })
}

/// Liquidate a vault using ckUSDT or ckUSDC (1:1 with icUSD, plus configurable fee)
pub async fn liquidate_vault_partial_with_stable(
    vault_id: u64,
    stable_amount: u64,
    token_type: StableTokenType,
) -> Result<SuccessWithFee, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal =
        GuardPrincipal::new(caller, &format!("liquidate_vault_stable_{}", vault_id))?;
    reject_if_bot_processing(vault_id)?; // LIQ-101: don't double-seize a bot-claimed vault
    let _vault_liq_guard = VaultLiquidationGuard::new(vault_id)?; // BK-001/002 per-vault lock
    if let Err(e) = reject_active_xrp_sp_absorb_preflight(vault_id, ic_cdk::api::time()) {
        guard_principal.fail();
        return Err(e);
    }

    // Wave-8b LIQ-002 band gate deactivated 2026-05-18 (see
    // `liquidate_vault_partial` above for rationale).

    // Check if the selected stable token is enabled
    let is_enabled = read_state(|s| match token_type {
        StableTokenType::CKUSDT => s.ckusdt_enabled,
        StableTokenType::CKUSDC => s.ckusdc_enabled,
    });
    if !is_enabled {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(format!(
            "{:?} liquidations are currently disabled",
            token_type
        )));
    }

    // Depeg protection: fetch fresh stablecoin price and reject if outside $0.95–$1.05
    if let Err(e) = crate::xrc::ensure_stable_not_depegged(&token_type).await {
        guard_principal.fail();
        return Err(e);
    }

    // Truncate to nearest 100 e8s for clean 8→6 decimal conversion
    let raw_amount_e8s = stable_amount - (stable_amount % 100);
    let liquidation_amount: ICUSD = raw_amount_e8s.into();

    // LIQ-0XX: a requested amount of exactly zero is always rejected,
    // regardless of the dust rule below (which can still close a vault
    // whose FULL debt is small, but never accepts a caller-requested 0).
    if liquidation_amount == ICUSD::new(0) {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "Cannot liquidate zero amount".to_string(),
        ));
    }

    // Step 1: Validate vault is liquidatable and get partial liquidation amounts
    let (
        vault,
        collateral_price,
        config_decimals,
        collateral_price_usd,
        _mode,
        max_liquidatable_debt,
        collateral_to_liquidator,
        total_to_seize,
        protocol_cut,
    ) = match read_state(|s| {
        match s.vault_id_to_vaults.get(&vault_id) {
            Some(vault) => {
                // Check collateral status allows liquidation
                if let Some(status) = s.get_collateral_status(&vault.collateral_type) {
                    if !status.allows_liquidation() {
                        return Err(
                            "Liquidation is not allowed for this collateral type.".to_string()
                        );
                    }
                }

                let price = s
                    .get_collateral_price_decimal(&vault.collateral_type)
                    .ok_or_else(|| {
                        "No price available for collateral. Price feed may be down.".to_string()
                    })?;
                let decimals = s
                    .get_collateral_config(&vault.collateral_type)
                    .map(|c| c.decimals)
                    .unwrap_or(8);
                let collateral_price_usd = UsdIcp::from(price);
                let ratio = compute_collateral_ratio(vault, collateral_price_usd, s);
                let min_liq_ratio = s.get_min_liquidation_ratio_for(&vault.collateral_type);

                if ratio >= min_liq_ratio {
                    Err(format!(
                        "Vault #{} is not liquidatable. Current ratio: {}, minimum: {}",
                        vault_id,
                        ratio.to_f64(),
                        min_liq_ratio.to_f64()
                    ))
                } else {
                    // LIQ-0XX: single shared decision point for the amount —
                    // dust-vault full-close, cap (recovery/partial), requested
                    // amount, min floor, and the LIQ-003 residual round-up.
                    let actual_liquidation_amount = s.effective_liquidation_amount(
                        vault,
                        collateral_price_usd,
                        Some(liquidation_amount),
                    );

                    if actual_liquidation_amount == ICUSD::new(0) {
                        return Err("Cannot liquidate zero amount".to_string());
                    }

                    let liq_bonus = s.get_liquidation_bonus_for(&vault.collateral_type);
                    let protocol_share = s.get_liquidation_protocol_share();
                    let collateral_raw = crate::numeric::icusd_to_collateral_amount(
                        actual_liquidation_amount,
                        price,
                        decimals,
                    );
                    let total_to_seize = ICP::from(crate::numeric::collateral_with_bonus_capped(
                        collateral_raw,
                        liq_bonus,
                        vault.collateral_amount,
                    ));

                    // Split: protocol gets a share of the bonus portion
                    let bonus_portion = total_to_seize.to_u64().saturating_sub(collateral_raw);
                    let protocol_cut = (rust_decimal::Decimal::from(bonus_portion)
                        * protocol_share.0)
                        .to_u64()
                        .unwrap_or(0);
                    let collateral_to_liquidator =
                        ICP::from(total_to_seize.to_u64() - protocol_cut);

                    Ok((
                        vault.clone(),
                        price,
                        decimals,
                        collateral_price_usd,
                        s.mode,
                        actual_liquidation_amount,
                        collateral_to_liquidator,
                        total_to_seize,
                        protocol_cut,
                    ))
                }
            }
            None => Err(format!("Vault #{} not found", vault_id)),
        }
    }) {
        Ok(result) => result,
        Err(msg) => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(msg));
        }
    };

    // LIQ-0XX: min_icusd_amount applies to the FINAL (post-cap, post-dust-
    // round-up) amount, and is skipped when that amount closes the vault
    // fully. `vault` here is the pre-liquidation snapshot.
    if max_liquidatable_debt < read_state(|s| s.min_icusd_amount)
        && max_liquidatable_debt != vault.borrowed_icusd_amount
    {
        guard_principal.fail();
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: read_state(|s| s.min_icusd_amount).to_u64(),
        });
    }

    log!(INFO,
        "[liquidate_vault_stable] Vault #{}: liquidating {} {:?} (max: {}), getting {} ICP collateral (protocol fee: {} ICP)",
        vault_id,
        max_liquidatable_debt.to_u64(),
        token_type,
        vault.borrowed_icusd_amount.to_u64(),
        collateral_to_liquidator.to_u64(),
        protocol_cut
    );

    // Step 2: Pull enough stable principal to cover the finalized liquidation
    // debt, which may be rounded up to the full debt to prevent a dust remainder.
    let fee_rate = read_state(|s| s.ckstable_repay_fee);
    let (_base_stable_e6s, fee_e6s, total_pull_e6s) =
        match stable_repay_pull_e6s(max_liquidatable_debt, fee_rate) {
            Ok(pull) => pull,
            Err(error) => {
                guard_principal.fail();
                return Err(error);
            }
        };

    // Pin the exact ledger used by the incoming stablecoin pull before await.
    let stable_transfer_ledger = read_state(|s| match token_type {
        StableTokenType::CKUSDT => s.ckusdt_ledger_principal,
        StableTokenType::CKUSDC => s.ckusdc_ledger_principal,
    });
    let stable_block_index =
        match transfer_stable_from(token_type.clone(), total_pull_e6s, caller).await {
            Ok(block_index) => {
                log!(
                    INFO,
                    "[liquidate_vault_stable] Received {} e6s {:?} from liquidator (fee: {} e6s)",
                    total_pull_e6s,
                    token_type,
                    fee_e6s
                );
                block_index
            }
            Err(transfer_from_error) => {
                guard_principal.fail();
                return Err(ProtocolError::TransferFromError(
                    transfer_from_error,
                    total_pull_e6s,
                ));
            }
        };

    // Step 3: Update protocol state (partial liquidation)
    let (interest_share, xrp_claim_id, applied_stable_protocol_cut, liquidation_operation_id) = mutate_state(|s| {
        // Compute proportional interest share before reducing debt
        let interest_share = if let Some(vault) = s.vault_id_to_vaults.get(&vault_id) {
            if vault.accrued_interest.0 > 0 && vault.borrowed_icusd_amount.0 > 0 {
                let share = crate::numeric::checked_proportional_amount(
                    max_liquidatable_debt.0,
                    vault.borrowed_icusd_amount.0,
                    vault.accrued_interest.0,
                )
                .unwrap_or(0);
                ICUSD::new(share.min(vault.accrued_interest.0))
            } else {
                ICUSD::new(0)
            }
        } else {
            ICUSD::new(0)
        };

        // Reduce vault debt and collateral directly
        // Vault loses total_to_seize (liquidator + protocol cut)
        // AR-B-001/BK-001 (audit 2026-06-09): capture applied amounts and
        // re-cap the payout, mirroring `liquidate_vault_partial`.
        let mut debt_applied = max_liquidatable_debt;
        let mut collateral_applied = total_to_seize.to_u64();
        if let Some(vault) = s.vault_id_to_vaults.get_mut(&vault_id) {
            // ASYNC-001: cap each reduction to the CURRENT vault state and
            // saturating_sub. A concurrent partial liquidation may have reduced
            // this vault between our pre-await read and now; without the cap the
            // ICUSD Token::sub would underflow-PANIC and the raw u64 collateral
            // sub would WRAP, both after the liquidator's icUSD was already pulled.
            debt_applied = max_liquidatable_debt.min(vault.borrowed_icusd_amount);
            collateral_applied = total_to_seize.to_u64().min(vault.collateral_amount);
            let interest_applied = interest_share.min(vault.accrued_interest);
            vault.borrowed_icusd_amount = vault.borrowed_icusd_amount.saturating_sub(debt_applied);
            vault.collateral_amount = vault.collateral_amount.saturating_sub(collateral_applied);
            vault.accrued_interest = vault.accrued_interest.saturating_sub(interest_applied);
        }
        let (payout_to_liquidator, applied_protocol_cut) =
            liquidation_collateral_split(protocol_cut, collateral_applied);
        let payout_to_liquidator = ICP::from(payout_to_liquidator);

        // Wave-10 LIQ-008: append the gross debt cleared to the rolling-
        // window log for the mass-liquidation circuit breaker.
        crate::event::record_liquidation_for_breaker(s, max_liquidatable_debt.to_u64());

        // Wave-8e LIQ-005: per-call deficit accrual against the APPLIED
        // amounts. The stablecoin path pulls ckUSDT/ckUSDC from the
        // liquidator (1:1 with icUSD plus a surcharge). Predicate measured
        // in icUSD-equivalent collateral USD value.
        let seized_usd = crate::numeric::collateral_usd_value(
            collateral_applied,
            collateral_price,
            config_decimals,
        );
        let shortfall = if seized_usd < debt_applied {
            debt_applied - seized_usd
        } else {
            ICUSD::new(0)
        };
        if shortfall.0 > 0 {
            crate::event::record_deficit_accrued(
                s,
                crate::event::DeficitSource::Liquidation { vault_id },
                shortfall,
                ic_cdk::api::time(),
            );
            if s.check_deficit_readonly_latch() {
                log!(INFO,
                    "[LIQ-005] deficit threshold {} crossed by stable-partial vault #{} shortfall {}; auto-latched ReadOnly",
                    s.deficit_readonly_threshold_e8s, vault_id, shortfall.to_u64()
                );
            }
        }

        // Record the partial liquidation event (applied payout, replay-exact)
        let event = crate::event::Event::PartialLiquidateVault {
            vault_id,
            liquidator_payment: max_liquidatable_debt,
            icp_to_liquidator: payout_to_liquidator,
            liquidator: Some(caller),
            icp_rate: Some(collateral_price_usd),
            protocol_fee_collateral: if protocol_cut > 0 {
                Some(applied_protocol_cut)
            } else {
                None
            },
            ledger_fee_collateral: None,
            timestamp: Some(ic_cdk::api::time()),
            three_usd_reserves_e8s: None,
        };
        crate::storage::record_event(&event);

        if let Some(ledger) = stable_transfer_ledger {
            let asset = match token_type {
                StableTokenType::CKUSDT => crate::treasury::AssetType::CKUSDT,
                StableTokenType::CKUSDC => crate::treasury::AssetType::CKUSDC,
            };
            let frozen_treasury = s.treasury_principal;
            crate::treasury::admit_treasury_stable_transfer_in_state(
                s,
                crate::state::TreasuryStableTransferSource {
                    ledger, block_index: stable_block_index, lane: "stable_liquidation_surcharge".into(), slot: 0,
                },
                ledger, frozen_treasury, fee_e6s, asset, crate::treasury::DepositType::LiquidationFee,
            );
        }

        // Create pending transfer for liquidator reward
        let nonce = s.next_op_nonce();
        let xrp_claim_id = queue_collateral_payout(
            s,
            vault_id,
            vault.owner,
            caller,
            payout_to_liquidator,
            vault.collateral_type,
            nonce,
            ic_cdk::api::time(),
        );

        // Shared drain rule (see state::cleanup_if_drained): remove the vault
        // if this liquidation emptied it, else re-key its CR index entry.
        if s.cleanup_if_drained(vault_id) {
            log!(
                INFO,
                "[liquidate_vault_stable] Vault #{} fully liquidated — removed",
                vault_id
            );
        }

        log!(
            INFO,
            "[liquidate_vault_stable] Partial liquidation completed, pending transfer created"
        );
        (interest_share, xrp_claim_id, applied_protocol_cut, nonce)
    });

    // Journal unsupported collateral synchronously before any post-commit
    // await so the protocol fee obligation cannot disappear on interruption.
    let unsupported_treasury_fee_held = applied_stable_protocol_cut > 0
        && vault.collateral_type != crate::state::xrp_collateral_principal()
        && crate::treasury::hold_unsupported_liquidation_fee_if_needed(
            applied_stable_protocol_cut,
            vault.collateral_type,
        );
    let treasury_fee_source = if applied_stable_protocol_cut > 0 && !unsupported_treasury_fee_held {
        crate::treasury::admit_liquidation_fee_to_treasury(
            applied_stable_protocol_cut, vault.collateral_type, liquidation_operation_id,
        )
    } else { None };

    // Route interest via N-way split (stablecoin-denominated)
    if interest_share.to_u64() > 0 {
        crate::treasury::distribute_stablecoin_interest(
            interest_share.to_u64(),
            vault.collateral_type,
            token_type.clone(),
            stable_block_index,
            stable_transfer_ledger.expect("successful stable pull must have a ledger"),
        )
        .await;
    }


    // Send protocol's liquidation fee cut to treasury (fire-and-forget)
    if applied_stable_protocol_cut > 0 {
        if vault.collateral_type == crate::state::xrp_collateral_principal() {
            // P5: native-XRP protocol fee -> a developer-settleable XrpClaim (the
            // ICRC treasury transfer cannot target the synthetic XRP ledger). Keyed
            // by collateral_type (not a vault lookup, since the vault may already be
            // drained/removed by cleanup_if_drained above).
            let dev = read_state(|s| s.developer_principal);
            let now_ns = ic_cdk::api::time();
            mutate_state(|s| {
                record_xrp_claim(
                    s,
                    dev,
                    vault.owner,
                    vault.vault_id,
                    applied_stable_protocol_cut,
                    now_ns,
                );
            });
        } else if let Some(source) = treasury_fee_source {
            crate::treasury::process_treasury_stable_transfer(source).await;
        }
    }

    // Step 4: Process transfer
    match try_process_pending_transfers_immediate(vault_id).await {
        Ok(processed_count) => {
            log!(
                INFO,
                "[liquidate_vault_stable] Successfully processed {} transfers immediately",
                processed_count
            );
        }
        Err(e) => {
            log!(INFO, "[liquidate_vault_stable] Immediate processing failed: {}. Transfers will be retried via timer", e);
            schedule_transfer_retry(vault_id, 0);
        }
    }

    ic_cdk_timers::set_timer(std::time::Duration::from_secs(2), move || {
        ic_cdk::spawn(async move {
            log!(
                INFO,
                "[liquidate_vault_stable] Backup timer processing transfers for vault #{}",
                vault_id
            );
            let _ = crate::process_pending_transfer().await;
        })
    });

    guard_principal.complete();

    // Calculate fee (liquidator bonus)
    let liquidator_value_received = crate::numeric::collateral_usd_value(
        collateral_to_liquidator.to_u64(),
        collateral_price,
        config_decimals,
    );
    let fee_amount = if liquidator_value_received > max_liquidatable_debt {
        liquidator_value_received - max_liquidatable_debt
    } else {
        ICUSD::new(0)
    };

    log!(
        INFO,
        "[liquidate_vault_stable] Liquidation completed. Block index: {}, Fee: {}, Collateral: {}",
        stable_block_index,
        fee_amount.to_u64(),
        collateral_to_liquidator.to_u64()
    );

    Ok(SuccessWithFee {
        block_index: stable_block_index,
        fee_amount_paid: fee_amount.to_u64(),
        collateral_amount_received: Some(collateral_to_liquidator.to_u64()),
        debt_liquidated_e8s: Some(max_liquidatable_debt.to_u64()), // SP-101
        stable_pulled_e6s: Some(total_pull_e6s), // SP-110: base + repay-fee surcharge
        xrp_claim_id,
    })
}

fn replay_three_usd_reserve_absorb_result(
    state: &crate::state::State,
    caller: Principal,
    key: &crate::state::ThreeUsdReserveIngressKey,
    debt_covered_e8s: u64,
    amount_e8s: u64,
    ledger: Principal,
    proof: &crate::icrc3_proof::SpWritedownProof,
) -> Result<Option<StabilityPoolLiquidationResult>, ProtocolError> {
    let Some(stored) = state.sp_three_usd_reserve_absorb_results_by_proof
        .get(&(proof.ledger_kind, proof.block_index)) else {
        return Ok(None);
    };
    if stored.caller == caller
        && caller == key.stability_pool
        && stored.vault_id == key.vault_id
        && stored.absorb_id == key.absorb_id
        && stored.icusd_debt_covered_e8s == debt_covered_e8s
        && stored.three_usd_amount_e8s == amount_e8s
        && stored.ledger == ledger
        && stored.proof == *proof
    {
        Ok(Some(stored.result.clone()))
    } else {
        Err(ProtocolError::GenericError(
            "V2 reserve proof replay does not match its committed ingress result".into(),
        ))
    }
}

fn sp_liquidation_result_block_index(
    ingress_key: Option<&crate::state::ThreeUsdReserveIngressKey>,
    proof: &crate::icrc3_proof::SpWritedownProof,
) -> u64 {
    if ingress_key.is_some()
        && proof.ledger_kind == crate::icrc3_proof::SpProofLedger::ThreePoolTransferDefault
    {
        proof.block_index
    } else {
        0
    }
}

#[cfg(test)]
mod three_usd_reserve_absorb_replay_tests {
    use super::replay_three_usd_reserve_absorb_result;
    use crate::icrc3_proof::{SpProofLedger, SpWritedownProof};
    use crate::state::{State, StoredThreeUsdReserveAbsorbResult, ThreeUsdReserveIngressKey};
    use candid::Principal;

    #[test]
    fn lost_reply_retry_returns_the_committed_result_only_for_the_exact_identity() {
        let pool = Principal::from_slice(&[1]);
        let ledger = Principal::from_slice(&[2]);
        let key = ThreeUsdReserveIngressKey { stability_pool: pool, vault_id: 7, absorb_id: 9 };
        let proof = SpWritedownProof {
            block_index: 11,
            ledger_kind: SpProofLedger::ThreePoolTransferDefault,
            vault_id_memo: 7,
        };
        assert_eq!(super::sp_liquidation_result_block_index(Some(&key), &proof), 11);
        assert_eq!(super::sp_liquidation_result_block_index(None, &proof), 0);
        let result = crate::StabilityPoolLiquidationResult {
            success: true,
            vault_id: 7,
            liquidated_debt: 100,
            collateral_received: 88,
            collateral_type: "ICP".into(),
            block_index: 0,
            fee: 0,
            collateral_price_e8s: 100,
        };
        let mut state = State::default();
        state.sp_three_usd_reserve_absorb_results_by_proof.insert(
            (proof.ledger_kind, proof.block_index),
            StoredThreeUsdReserveAbsorbResult {
                caller: pool,
                vault_id: 7,
                absorb_id: 9,
                icusd_debt_covered_e8s: 100,
                three_usd_amount_e8s: 110,
                ledger,
                proof: proof.clone(),
                result: result.clone(),
            },
        );
        assert!(matches!(
            replay_three_usd_reserve_absorb_result(&state, pool, &key, 100, 110, ledger, &proof),
            Ok(Some(replayed)) if replayed == result,
        ));
        let other_key = ThreeUsdReserveIngressKey { absorb_id: 10, ..key };
        assert!(replay_three_usd_reserve_absorb_result(
            &state, pool, &other_key, 100, 110, ledger, &proof,
        ).is_err());
    }
}

/// Liquidate a vault when the debt has already been covered externally.
///
/// Two modes:
/// - `three_usd_received_e8s: None` — legacy burn path: icUSD was destroyed via 3pool.
/// - `three_usd_received_e8s: Some(amount)` — reserves path: 3USD was transferred to
///   the backend's protocol reserves subaccount. No icUSD was burned; the 3USD in
///   reserves serves as backing for the written-off debt.
///
/// Called by the stability pool canister.
///
/// Wave-8d LIQ-004 Phase 2: `proof` is required. Every writedown must
/// reference an on-chain ICRC-3 block (a real icUSD burn for the legacy
/// path, or a real 3USD transfer to the protocol's reserves subaccount for
/// the reserves path). The Wave-8c migration window where `None` was
/// accepted with a per-call WARN log has been retired.
pub async fn liquidate_vault_debt_already_burned(
    vault_id: u64,
    icusd_burned_e8s: u64,
    caller: Principal,
    three_usd_received_e8s: Option<u64>,
    three_usd_ledger: Option<Principal>,
    proof: crate::icrc3_proof::SpWritedownProof,
) -> Result<StabilityPoolLiquidationResult, ProtocolError> {
    liquidate_vault_debt_already_burned_inner(
        vault_id, icusd_burned_e8s, caller, three_usd_received_e8s, three_usd_ledger, proof, None,
    ).await
}

pub async fn liquidate_vault_debt_already_burned_v2(
    vault_id: u64,
    icusd_burned_e8s: u64,
    caller: Principal,
    three_usd_received_e8s: u64,
    three_usd_ledger: Principal,
    proof: crate::icrc3_proof::SpWritedownProof,
    ingress_key: crate::state::ThreeUsdReserveIngressKey,
) -> Result<StabilityPoolLiquidationResult, ProtocolError> {
    liquidate_vault_debt_already_burned_inner(
        vault_id,
        icusd_burned_e8s,
        caller,
        Some(three_usd_received_e8s),
        Some(three_usd_ledger),
        proof,
        Some(ingress_key),
    ).await
}

/// Clamp a quoted protocol cut to collateral actually committed by the
/// liquidation state transition. Every Treasury/XRP fee side effect must use
/// this applied amount rather than the pre-await quote.
fn liquidation_collateral_split(requested_cut: u64, collateral_applied: u64) -> (u64, u64) {
    let cut = requested_cut.min(collateral_applied);
    (collateral_applied - cut, cut)
}

/// An owner excess payout is valid only when the state transition actually
/// removed the vault. A liquidation can be planned as full before its ledger
/// await, then interest can accrue before commit and leave residual debt. In
/// that case the collateral not seized must stay backing the still-open vault.
fn liquidation_excess_payout_at_commit(
    full_liquidation_applied: bool,
    requested_excess: u64,
    live_collateral: u64,
    applied_protocol_cut: u64,
    liquidator_payout: u64,
) -> u64 {
    if !full_liquidation_applied {
        return 0;
    }
    requested_excess.min(
        live_collateral
            .saturating_sub(applied_protocol_cut)
            .saturating_sub(liquidator_payout),
    )
}

#[cfg(test)]
mod liquidation_reprice_regression_tests {
    use super::liquidation_excess_payout_at_commit;

    #[test]
    fn planned_full_liquidation_that_is_partial_at_commit_pays_no_owner_excess() {
        // The user paid the pre-await debt and the state transition leaves new
        // interest outstanding. That collateral remains the backing for the
        // open vault, even though the original quote had an excess amount.
        assert_eq!(
            liquidation_excess_payout_at_commit(false, 500, 1_000, 50, 200),
            0
        );
    }

    #[test]
    fn owner_excess_is_limited_to_collateral_after_realized_fees_and_reward() {
        assert_eq!(
            liquidation_excess_payout_at_commit(true, 100, 1_000, 50, 200),
            100,
            "the planned owner amount is payable when the full close actually commits"
        );
        assert_eq!(
            liquidation_excess_payout_at_commit(true, 900, 1_000, 300, 400),
            300,
            "fee, reward, and owner payout together must never exceed live collateral"
        );
    }
}

async fn liquidate_vault_debt_already_burned_inner(
    vault_id: u64,
    icusd_burned_e8s: u64,
    caller: Principal,
    three_usd_received_e8s: Option<u64>,
    three_usd_ledger: Option<Principal>,
    proof: crate::icrc3_proof::SpWritedownProof,
    ingress_key: Option<crate::state::ThreeUsdReserveIngressKey>,
) -> Result<StabilityPoolLiquidationResult, ProtocolError> {
    if proof.ledger_kind == crate::icrc3_proof::SpProofLedger::ThreePoolTransferDefault {
        let Some(key) = ingress_key.as_ref() else {
            return Err(ProtocolError::GenericError("V2 reserve proof requires an ingress identity".into()));
        };
        if key.stability_pool != caller || key.vault_id != vault_id {
            return Err(ProtocolError::GenericError("V2 reserve proof identity does not match caller and vault".into()));
        }
        if let Some(result) = read_state(|s| replay_three_usd_reserve_absorb_result(
            s, caller, key, icusd_burned_e8s, three_usd_received_e8s.unwrap_or(0),
            three_usd_ledger.unwrap_or(Principal::anonymous()), &proof,
        ))? {
            return Ok(result);
        }
    }
    // Wave-8b LIQ-002 band gate is deactivated globally as of 2026-05-18.
    // This path was never gated to begin with: it is the stability-pool-
    // triggered writedown, with the caller gated on
    // `caller == stability_pool_canister` by the entry point in `main.rs`
    // (`stability_pool_liquidate_*`), and the SP has already committed
    // icUSD via the 3pool burn. The CR index is still kept fresh by the
    // post-mutation `reindex_vault_cr` call at the end of this function so
    // any future re-introduction of the band check sees a current CR.

    // Wave-8c LIQ-004 (kill switch): admin-toggleable disable of this path.
    // Independent of `frozen` and `liquidation_frozen`. Use during a
    // confirmed SP compromise / drift event.
    if read_state(|s| s.sp_writedown_disabled) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "SP writedown path is disabled by admin".to_string(),
        ));
    }

    // Defense-in-depth: native-XRP collateral can NEVER be liquidated via the SP
    // write-down path. This path proof-verifies + settles against the icUSD/3pool
    // ledger, but the seized collateral here is XRP held on XRPL. The SP cannot
    // settle that, so a write-down would strand the seized XRP (it never becomes
    // an `XrpClaim`) and burn SP depositors. Native-XRP is liquidated only via the
    // manual paths (`liquidate_vault` / `liquidate_vault_partial` /
    // `partial_liquidate_vault` / `liquidate_vault_partial_with_stable`), which
    // route collateral into an `XrpClaim`. The two `main.rs` entry points are the
    // first line of defense; this in-function reject is the backstop so any future
    // third caller (or a refactor that drops the caller-side check) cannot reach
    // the write-down. Placed before `GuardPrincipal::new` so it returns without
    // touching any guard/state (and before any `ic_cdk::api::time()` call).
    if vault_is_native_xrp(vault_id) {
        return Err(ProtocolError::GenericError(
            "Native-XRP collateral cannot be liquidated via the SP write-down path".to_string(),
        ));
    }

    let operation_name = format!("liquidate_vault_debt_burned_{}", vault_id);
    let is_configured_stability_pool =
        read_state(|state| state.stability_pool_canister == Some(caller));
    let guard_principal = if is_configured_stability_pool {
        GuardPrincipal::new_system(caller, &operation_name)?
    } else {
        GuardPrincipal::new(caller, &operation_name)?
    };
    reject_if_bot_processing(vault_id)?; // LIQ-101: don't double-seize a bot-claimed vault (SP path)
    let _vault_liq_guard = VaultLiquidationGuard::new(vault_id)?; // BK-001/002 per-vault lock

    let liquidation_amount: ICUSD = icusd_burned_e8s.into();

    // LIQ-0XX: the `min_icusd_amount` check moves below, to run on the FINAL
    // amount (`liquidation_amount.min(vault.borrowed_icusd_amount)`) and skip
    // when that amount closes the vault fully. This path honors icUSD the SP
    // has ALREADY burned atomically in the 3pool — rejecting a write-down
    // for a dust vault (full debt below the floor) here would strand that
    // burn with no vault relief, which is worse than the small-position
    // stuck-vault bug this fix targets.

    // Wave-8d LIQ-004 Phase 2 (replay defense + ICRC-3 verification). Verify
    // the proof BEFORE touching any state. If the proof's
    // (ledger_kind, block_index) was already consumed, refuse — pre-
    // mutation — so the caller gets a clean error instead of a stale partial
    // success. Then validate the on-chain block matches expected accounts,
    // amount, and (for IcusdBurn) memo.
    //
    // The Wave-8c migration WARN-on-None branch has been retired in Phase 2.
    if read_state(|s| {
        s.consumed_writedown_proofs
            .contains(&(proof.ledger_kind, proof.block_index))
    }) {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(format!(
            "SP writedown proof replay rejected: ({:?}, block {}) already consumed",
            proof.ledger_kind, proof.block_index
        )));
    }

    let (ledger_principal, reserves_account) = read_state(|s| {
        let ledger = match proof.ledger_kind {
            crate::icrc3_proof::SpProofLedger::IcusdBurn => s.icusd_ledger_principal,
            crate::icrc3_proof::SpProofLedger::ThreePoolTransfer => {
                s.three_pool_canister.unwrap_or(Principal::anonymous())
            }
            crate::icrc3_proof::SpProofLedger::ThreePoolTransferDefault => {
                s.three_pool_canister.unwrap_or(Principal::anonymous())
            }
        };
        let reserves = icrc_ledger_types::icrc1::account::Account {
            owner: ic_cdk::id(),
            subaccount: if proof.ledger_kind == crate::icrc3_proof::SpProofLedger::ThreePoolTransferDefault {
                None
            } else {
                Some(crate::management::protocol_3usd_reserves_subaccount())
            },
        };
        (ledger, reserves)
    });

    if ledger_principal == Principal::anonymous() {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "SP writedown proof references a ledger that is not configured".to_string(),
        ));
    }

    let expected_amount_e8s = match proof.ledger_kind {
        crate::icrc3_proof::SpProofLedger::IcusdBurn => icusd_burned_e8s,
        crate::icrc3_proof::SpProofLedger::ThreePoolTransfer => three_usd_received_e8s.unwrap_or(0),
        crate::icrc3_proof::SpProofLedger::ThreePoolTransferDefault => three_usd_received_e8s.unwrap_or(0),
    };

    let expectations = crate::icrc3_proof::ProofExpectations {
        ledger_kind: proof.ledger_kind,
        expected_amount_e8s,
        sp_principal: caller,
        reserves_account,
        vault_id_memo: vault_id,
    };

    let proof_result = if proof.ledger_kind == crate::icrc3_proof::SpProofLedger::ThreePoolTransferDefault {
        let tuple = read_state(|s| {
            ingress_key.as_ref().and_then(|key| s.three_usd_reserve_ingress_journals.get(key))
                .and_then(|journal| match &journal.phase {
                    crate::state::ThreeUsdReserveIngressPhase::TransferConfirmed { tuple, block_index }
                        if *block_index == proof.block_index => Some(tuple.clone()),
                    crate::state::ThreeUsdReserveIngressPhase::Absorbed { tuple, block_index, .. }
                        if *block_index == proof.block_index => Some(tuple.clone()),
                    _ => None,
                })
        });
        match tuple {
            Some(tuple) => crate::icrc3_proof::verify_three_usd_reserve_ingress_block(
                ledger_principal, proof.block_index, &tuple,
            ).await.map(|_| ()),
            None => Err("V2 reserve proof has no matching confirmed ingress tuple".into()),
        }
    } else {
            crate::icrc3_proof::fetch_and_validate_block(ledger_principal, proof.block_index, &expectations)
                .await
                .map(|_| ())
    };
    if let Err(err) = proof_result
    {
        guard_principal.fail();
        log!(
            INFO,
            "[liquidate_vault_debt_burned] [LIQ-004] proof verification FAILED for vault #{} \
             ({:?} block {}): {}",
            vault_id,
            proof.ledger_kind,
            proof.block_index,
            err
        );
        return Err(ProtocolError::GenericError(format!(
            "SP writedown proof verification failed: {}",
            err
        )));
    }

    if vault_id != proof.vault_id_memo {
        // For IcusdBurn `validate_block` already enforces this against the
        // memo. For legacy ThreePoolTransfer this assertion is the single
        // binding point against the call's vault_id; P08 V2 validates its
        // exact ICRC-2 transfer memo/CAT independently. Any internal
        // misconstruction surfaces with a tight error before mutation.
        guard_principal.fail();
        return Err(ProtocolError::GenericError(format!(
            "SP writedown proof vault_id_memo {} does not match call vault_id {}",
            proof.vault_id_memo, vault_id
        )));
    }

    // Re-read the configured pool after proof verification. The reserves
    // transfer and proof checks are separate awaits, so value coverage must
    // use the latest pool virtual price immediately before state commit.
    if proof.ledger_kind == crate::icrc3_proof::SpProofLedger::ThreePoolTransfer
        || proof.ledger_kind == crate::icrc3_proof::SpProofLedger::ThreePoolTransferDefault
    {
        let configured_pool = read_state(|s| s.three_pool_canister);
        let pool = match three_usd_ledger
            .ok_or_else(|| "3USD ledger argument is missing".to_string())
            .and_then(|ledger| {
                crate::management::validate_three_usd_ledger(configured_pool, ledger)
            })
        {
            Ok(pool) => pool,
            Err(error) => {
                guard_principal.fail();
                return Err(ProtocolError::GenericError(error));
            }
        };
        let current_virtual_price = match crate::management::three_pool_virtual_price(pool)
            .await
        {
            Ok(value) => value,
            Err(error) => {
                guard_principal.fail();
                return Err(ProtocolError::GenericError(format!(
                    "Failed to re-read configured 3pool virtual price after transfer: {error}"
                )));
            }
        };
        if let Err(error) = crate::management::validate_three_usd_value(
            three_usd_received_e8s.unwrap_or(0),
            current_virtual_price,
            icusd_burned_e8s,
        ) {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(format!(
                "3USD value no longer covers debt after transfer: {error}"
            )));
        }
    }

    // Step 1: Validate vault is liquidatable and compute collateral to release
    let (
        vault,
        collateral_price,
        config_decimals,
        collateral_price_usd,
        max_liquidatable_debt,
        collateral_to_liquidator,
        total_to_seize,
        protocol_cut,
    ) = match read_state(|s| {
        match s.vault_id_to_vaults.get(&vault_id) {
            Some(vault) => {
                if (proof.ledger_kind == crate::icrc3_proof::SpProofLedger::ThreePoolTransfer
                    || proof.ledger_kind == crate::icrc3_proof::SpProofLedger::ThreePoolTransferDefault)
                    && (s.three_pool_canister.is_none()
                        || s.three_pool_canister != three_usd_ledger)
                {
                    return Err(
                        "3USD ledger no longer matches the configured 3pool canister".to_string(),
                    );
                }
                if let Some(status) = s.get_collateral_status(&vault.collateral_type) {
                    if !status.allows_liquidation() {
                        return Err(
                            "Liquidation is not allowed for this collateral type.".to_string()
                        );
                    }
                }

                let price = s
                    .get_collateral_price_decimal(&vault.collateral_type)
                    .ok_or_else(|| {
                        "No price available for collateral. Price feed may be down.".to_string()
                    })?;
                if let Some(error) = post_await_sp_liquidation_health_error(
                    s,
                    vault,
                    UsdIcp::from(price),
                    proof.ledger_kind,
                ) {
                    return Err(error);
                }
                let decimals = s
                    .get_collateral_config(&vault.collateral_type)
                    .map(|c| c.decimals)
                    .unwrap_or(8);
                let collateral_price_usd = UsdIcp::from(price);

                // IcusdBurn was already burned by the 3pool and must be honored
                // regardless of health. ThreePoolTransfer takes the reserves
                // path and was checked above after all proof/ledger awaits.
                {
                    let actual_liquidation_amount =
                        liquidation_amount.min(vault.borrowed_icusd_amount);

                    if actual_liquidation_amount == ICUSD::new(0) {
                        return Err("Cannot liquidate zero amount".to_string());
                    }

                    let liq_bonus = s.get_liquidation_bonus_for(&vault.collateral_type);
                    let protocol_share = s.get_liquidation_protocol_share();
                    // The external burn is already final. If its mathematically
                    // required collateral exceeds the u64 ledger range, saturate
                    // before the existing min(vault collateral) bound so the
                    // proven debt write-down consumes at most this vault's actual
                    // collateral and cannot orphan the burn.
                    let collateral_raw = crate::numeric::icusd_to_collateral_amount_for_burned_debt(
                        actual_liquidation_amount,
                        price,
                        decimals,
                    );
                    let total_to_seize = ICP::from(crate::numeric::collateral_with_bonus_capped(
                        collateral_raw,
                        liq_bonus,
                        vault.collateral_amount,
                    ));

                    let bonus_portion = total_to_seize.to_u64().saturating_sub(collateral_raw);
                    let protocol_cut = (rust_decimal::Decimal::from(bonus_portion)
                        * protocol_share.0)
                        .to_u64()
                        .unwrap_or(0);
                    let collateral_to_liquidator =
                        ICP::from(total_to_seize.to_u64() - protocol_cut);

                    Ok((
                        vault.clone(),
                        price,
                        decimals,
                        collateral_price_usd,
                        actual_liquidation_amount,
                        collateral_to_liquidator,
                        total_to_seize,
                        protocol_cut,
                    ))
                }
            }
            None => Err(format!("Vault #{} not found", vault_id)),
        }
    }) {
        Ok(result) => result,
        Err(msg) => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(msg));
        }
    };

    // Reserve balances may have changed while the 3USD pull and proof were
    // awaiting replies. Track only the principal that remains after the
    // proportional refund; the ICRC-3 proof above still validates gross ingress.
    let protocol_3usd_reserve_credit_e8s = if let Some(amount) = three_usd_received_e8s {
        let Some(realized) = crate::management::realized_three_usd_reserve_credit_e8s(
            amount,
            icusd_burned_e8s,
            max_liquidatable_debt.to_u64(),
        ) else {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(
                "3USD realized reserve amount could not be calculated".into(),
            ));
        };
        Some(realized)
    } else {
        None
    };
    let protocol_3usd_reserves_after = if let Some(amount) = protocol_3usd_reserve_credit_e8s {
        match read_state(|s| {
            crate::management::checked_three_usd_reserves_total(
                s.protocol_3usd_reserves,
                amount,
            )
        }) {
            Ok(total) => Some(total),
            Err(_) => {
                guard_principal.fail();
                return Err(ProtocolError::GenericError(
                    "3USD reserves accounting capacity exhausted after transfer".to_string(),
                ));
            }
        }
    } else {
        None
    };

    // LIQ-0XX: min_icusd_amount applies to the FINAL amount and is skipped
    // when that amount closes the vault fully (see comment above — the icUSD
    // was already burned, so rejecting a genuine dust vault here would
    // strand it rather than protect anything).
    if max_liquidatable_debt < read_state(|s| s.min_icusd_amount)
        && max_liquidatable_debt != vault.borrowed_icusd_amount
    {
        guard_principal.fail();
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: read_state(|s| s.min_icusd_amount).to_u64(),
        });
    }

    log!(INFO,
        "[liquidate_vault_debt_burned] Vault #{}: writing down {} icUSD (burned via 3pool), releasing {} collateral (protocol fee: {})",
        vault_id, max_liquidatable_debt.to_u64(), collateral_to_liquidator.to_u64(), protocol_cut
    );

    // Wave-8c LIQ-004 (sanity log on healthy vaults): report a healthy-vault
    // write-down for operator investigation. The ThreePoolTransfer reserves
    // path was already rejected above if the fresh post-await CR is healthy;
    // IcusdBurn preserves the legacy already-burned settlement behavior.
    let pre_call_cr = read_state(|s| compute_collateral_ratio(&vault, collateral_price_usd, s));
    let min_liq = read_state(|s| s.get_min_liquidation_ratio_for(&vault.collateral_type));
    if pre_call_cr >= min_liq {
        log!(INFO,
            "[liquidate_vault_debt_burned] [LIQ-004] WARN: SP writedown applied to vault #{} \
             whose pre-call CR ({}) is above min_liq_ratio ({}). Caller={} proof={:?}. Investigate.",
            vault_id, pre_call_cr.to_f64(), min_liq.to_f64(), caller, proof
        );
    }

    // Step 2: SKIPPED — icUSD was already burned atomically in the 3pool.
    // The icUSD supply has already been reduced by `icusd_burned_e8s`.

    // Step 3: Update protocol state (partial liquidation)
    let interest_share = mutate_state(|s| {
        // Wave-8c LIQ-004: record the proof as consumed atomically with the
        // writedown so a partial failure cannot leave the proof unconsumed
        // (replay risk) or consumed without an effect (orphan risk).
        s.consumed_writedown_proofs
            .insert((proof.ledger_kind, proof.block_index));

        let interest_share = if let Some(vault) = s.vault_id_to_vaults.get(&vault_id) {
            if vault.accrued_interest.0 > 0 && vault.borrowed_icusd_amount.0 > 0 {
                let share = crate::numeric::checked_proportional_amount(
                    max_liquidatable_debt.0,
                    vault.borrowed_icusd_amount.0,
                    vault.accrued_interest.0,
                )
                .unwrap_or(0);
                ICUSD::new(share.min(vault.accrued_interest.0))
            } else {
                ICUSD::new(0)
            }
        } else {
            ICUSD::new(0)
        };

        // AR-B-001/BK-001 (audit 2026-06-09): capture applied amounts and
        // re-cap the payout, mirroring `liquidate_vault_partial`.
        let mut debt_applied = max_liquidatable_debt;
        let mut collateral_applied = total_to_seize.to_u64();
        if let Some(vault) = s.vault_id_to_vaults.get_mut(&vault_id) {
            // ASYNC-001: cap each reduction to the CURRENT vault state and
            // saturating_sub. A concurrent partial liquidation may have reduced
            // this vault between our pre-await read and now; without the cap the
            // ICUSD Token::sub would underflow-PANIC and the raw u64 collateral
            // sub would WRAP, both after the liquidator's icUSD was already pulled.
            debt_applied = max_liquidatable_debt.min(vault.borrowed_icusd_amount);
            collateral_applied = total_to_seize.to_u64().min(vault.collateral_amount);
            let interest_applied = interest_share.min(vault.accrued_interest);
            vault.borrowed_icusd_amount = vault.borrowed_icusd_amount.saturating_sub(debt_applied);
            vault.collateral_amount = vault.collateral_amount.saturating_sub(collateral_applied);
            vault.accrued_interest = vault.accrued_interest.saturating_sub(interest_applied);
        }
        let (payout_to_liquidator, applied_protocol_cut) =
            liquidation_collateral_split(protocol_cut, collateral_applied);
        let payout_to_liquidator = ICP::from(payout_to_liquidator);

        // Wave-10 LIQ-008: append the gross debt cleared to the rolling-
        // window log. SP writedowns count toward the breaker — a flood of
        // SP-absorbed liquidations is still a stress signal worth pausing
        // bot/SP auto-publishing on.
        crate::event::record_liquidation_for_breaker(s, max_liquidatable_debt.to_u64());

        // Wave-8e LIQ-005: per-call deficit accrual on the SP writedown
        // path, against the APPLIED amounts. Even though icUSD was burned
        // externally (legacy 3pool burn) or 3USD reserves were credited
        // (reserves path), the protocol's solvency invariant is still:
        // seized collateral USD value vs. debt cleared. If the SP absorbed
        // an underwater vault, the protocol records the shortfall here so
        // future fee revenue burns it down — this is what the audit
        // (LIQ-005) prescribes instead of socializing onto SP depositors.
        let seized_usd = crate::numeric::collateral_usd_value(
            collateral_applied,
            collateral_price,
            config_decimals,
        );
        let shortfall = if seized_usd < debt_applied {
            debt_applied - seized_usd
        } else {
            ICUSD::new(0)
        };
        if shortfall.0 > 0 {
            crate::event::record_deficit_accrued(
                s,
                crate::event::DeficitSource::Liquidation { vault_id },
                shortfall,
                ic_cdk::api::time(),
            );
            if s.check_deficit_readonly_latch() {
                log!(INFO,
                    "[LIQ-005] deficit threshold {} crossed by SP writedown vault #{} shortfall {}; auto-latched ReadOnly",
                    s.deficit_readonly_threshold_e8s, vault_id, shortfall.to_u64()
                );
            }
        }

        // AR-B-001/BK-001 (audit 2026-06-09): applied payout, replay-exact.
        let event = crate::event::Event::PartialLiquidateVault {
            vault_id,
            liquidator_payment: max_liquidatable_debt,
            icp_to_liquidator: payout_to_liquidator,
            liquidator: Some(caller),
            icp_rate: Some(collateral_price_usd),
            protocol_fee_collateral: if applied_protocol_cut > 0 {
                Some(applied_protocol_cut)
            } else {
                None
            },
            ledger_fee_collateral: None,
            timestamp: Some(ic_cdk::api::time()),
            three_usd_reserves_e8s: protocol_3usd_reserve_credit_e8s,
        };
        crate::storage::record_event(&event);

        // Track 3USD reserves at runtime (also persisted via event replay)
        if let Some(reserves_total) = protocol_3usd_reserves_after {
            s.protocol_3usd_reserves = reserves_total;
        }

        let nonce = s.next_op_nonce();
        queue_collateral_payout_linked(
            s,
            vault_id,
            vault.owner,
            caller,
            payout_to_liquidator,
            vault.collateral_type,
            nonce,
            ic_cdk::api::time(),
            ingress_key.clone(),
        );

        // Shared drain rule (see state::cleanup_if_drained): remove the vault
        // if this liquidation emptied it, else re-key its CR index entry.
        // The band gate that originally consumed the CR index was deactivated
        // 2026-05-18, but `check_vaults`' at-risk-band sharding (Wave-9c
        // DOS-005) still relies on accurate CR keys.
        if s.cleanup_if_drained(vault_id) {
            log!(
                INFO,
                "[liquidate_vault_debt_burned] Vault #{} fully liquidated — removed",
                vault_id
            );
        }

        if let (Some(key), Some(amount), Some(ledger)) = (
            ingress_key.as_ref(),
            three_usd_received_e8s,
            three_usd_ledger,
        ) {
            let liquidator_value = crate::numeric::collateral_usd_value(
                collateral_to_liquidator.to_u64(), collateral_price, config_decimals,
            );
            let fee = if liquidator_value > max_liquidatable_debt {
                liquidator_value - max_liquidatable_debt
            } else {
                ICUSD::new(0)
            };
            let result = crate::StabilityPoolLiquidationResult {
                success: true,
                vault_id,
                liquidated_debt: max_liquidatable_debt.to_u64(),
                collateral_received: collateral_to_liquidator.to_u64(),
                collateral_type: vault.collateral_type.to_string(),
                block_index: sp_liquidation_result_block_index(ingress_key.as_ref(), &proof),
                fee: fee.to_u64(),
                collateral_price_e8s: collateral_price_usd.to_e8s(),
            };
            s.sp_three_usd_reserve_absorb_results_by_proof.insert(
                (proof.ledger_kind, proof.block_index),
                crate::state::StoredThreeUsdReserveAbsorbResult {
                    caller,
                    vault_id,
                    absorb_id: key.absorb_id,
                    icusd_debt_covered_e8s: icusd_burned_e8s,
                    three_usd_amount_e8s: amount,
                    ledger,
                    proof: proof.clone(),
                    result,
                },
            );
        }

        (interest_share, applied_protocol_cut, nonce)
    });

    let (interest_share, applied_protocol_cut, liquidation_operation_id) = interest_share;

    // Journal unsupported collateral synchronously before any post-commit
    // await so the protocol fee obligation cannot disappear on interruption.
    let unsupported_treasury_fee_held = applied_protocol_cut > 0
        && vault.collateral_type != crate::state::xrp_collateral_principal()
        && crate::treasury::hold_unsupported_liquidation_fee_if_needed(
            applied_protocol_cut,
            vault.collateral_type,
        );
    let treasury_fee_source = if applied_protocol_cut > 0 && !unsupported_treasury_fee_held {
        crate::treasury::admit_liquidation_fee_to_treasury(
            applied_protocol_cut.to_u64().unwrap_or(0), vault.collateral_type, liquidation_operation_id,
        )
    } else { None };

    // Route interest share via N-way split
    // IC-B-002 (audit 2026-06-09): re-queue any unminted interest share so the
    // next flush retries it instead of silently dropping treasury revenue.
    let unminted_interest =
        crate::treasury::distribute_interest(interest_share, vault.collateral_type).await;
    if unminted_interest.to_u64() > 0 {
        mutate_state(|s| {
            s.restore_pending_interest_for_pool(vault.collateral_type, unminted_interest.to_u64())
        });
    }

    // Send protocol's liquidation fee cut to treasury
    if applied_protocol_cut > 0 {
        if vault.collateral_type == crate::state::xrp_collateral_principal() {
            // P5: native-XRP protocol fee -> a developer-settleable XrpClaim (the
            // ICRC treasury transfer cannot target the synthetic XRP ledger). Keyed
            // by collateral_type (not a vault lookup, since the vault may already be
            // drained/removed by cleanup_if_drained above).
            let dev = read_state(|s| s.developer_principal);
            let now_ns = ic_cdk::api::time();
            mutate_state(|s| {
                record_xrp_claim(
                    s,
                    dev,
                    vault.owner,
                    vault.vault_id,
                    applied_protocol_cut.to_u64().unwrap_or(0),
                    now_ns,
                );
            });
        } else if let Some(source) = treasury_fee_source {
            crate::treasury::process_treasury_stable_transfer(source).await;
        }
    }

    // Step 4: Process collateral transfer to stability pool
    match try_process_pending_transfers_immediate(vault_id).await {
        Ok(processed_count) => {
            log!(
                INFO,
                "[liquidate_vault_debt_burned] Processed {} transfers immediately",
                processed_count
            );
        }
        Err(e) => {
            log!(
                INFO,
                "[liquidate_vault_debt_burned] Immediate processing failed: {}. Retrying via timer",
                e
            );
            schedule_transfer_retry(vault_id, 0);
        }
    }

    ic_cdk_timers::set_timer(std::time::Duration::from_secs(2), move || {
        ic_cdk::spawn(async move {
            log!(
                INFO,
                "[liquidate_vault_debt_burned] Backup timer for vault #{}",
                vault_id
            );
            let _ = crate::process_pending_transfer().await;
        })
    });

    guard_principal.complete();

    let liquidator_value_received = crate::numeric::collateral_usd_value(
        collateral_to_liquidator.to_u64(),
        collateral_price,
        config_decimals,
    );
    let fee_amount = if liquidator_value_received > max_liquidatable_debt {
        liquidator_value_received - max_liquidatable_debt
    } else {
        ICUSD::new(0)
    };

    log!(
        INFO,
        "[liquidate_vault_debt_burned] Completed. Fee: {}, Collateral: {}",
        fee_amount.to_u64(),
        collateral_to_liquidator.to_u64()
    );

    Ok(StabilityPoolLiquidationResult {
        success: true,
        vault_id,
        liquidated_debt: max_liquidatable_debt.to_u64(),
        collateral_received: collateral_to_liquidator.to_u64(),
        collateral_type: vault.collateral_type.to_string(),
        block_index: sp_liquidation_result_block_index(ingress_key.as_ref(), &proof),
        fee: fee_amount.to_u64(),
        collateral_price_e8s: collateral_price_usd.to_e8s(),
    })
}

pub async fn liquidate_vault(vault_id: u64) -> Result<SuccessWithFee, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal = GuardPrincipal::new(caller, &format!("liquidate_vault_{}", vault_id))?;
    reject_if_bot_processing(vault_id)?; // LIQ-101: don't double-seize a bot-claimed vault
    let _vault_liq_guard = VaultLiquidationGuard::new(vault_id)?; // BK-001/002 per-vault lock
    if let Err(e) = reject_active_xrp_sp_absorb_preflight(vault_id, ic_cdk::api::time()) {
        guard_principal.fail();
        return Err(e);
    }

    // Wave-8b LIQ-002 band gate deactivated 2026-05-18 (see
    // `liquidate_vault_partial` above for rationale).

    // Step 1: Validate vault is liquidatable
    let (vault, collateral_price, config_decimals, collateral_price_usd, mode) =
        match read_state(|s| {
            match s.vault_id_to_vaults.get(&vault_id) {
                Some(vault) => {
                    // Check collateral status allows liquidation
                    if let Some(status) = s.get_collateral_status(&vault.collateral_type) {
                        if !status.allows_liquidation() {
                            return Err(
                                "Liquidation is not allowed for this collateral type.".to_string()
                            );
                        }
                    }

                    let price = s
                        .get_collateral_price_decimal(&vault.collateral_type)
                        .ok_or_else(|| {
                            "No price available for collateral. Price feed may be down.".to_string()
                        })?;
                    let decimals = s
                        .get_collateral_config(&vault.collateral_type)
                        .map(|c| c.decimals)
                        .unwrap_or(8);
                    let collateral_price_usd = UsdIcp::from(price);
                    let ratio = compute_collateral_ratio(vault, collateral_price_usd, s);
                    let min_liq_ratio = s.get_min_liquidation_ratio_for(&vault.collateral_type);

                    if ratio >= min_liq_ratio {
                        Err(format!(
                            "Vault #{} is not liquidatable. Current ratio: {}, minimum: {}",
                            vault_id,
                            ratio.to_f64(),
                            min_liq_ratio.to_f64()
                        ))
                    } else {
                        Ok((vault.clone(), price, decimals, collateral_price_usd, s.mode))
                    }
                }
                None => Err(format!("Vault #{} not found", vault_id)),
            }
        }) {
            Ok(result) => result,
            Err(msg) => {
                guard_principal.fail();
                return Err(ProtocolError::GenericError(msg));
            }
        };

    // Step 2: Calculate liquidation amounts.
    // LIQ-0XX: `debt_amount` is decided by `effective_liquidation_amount`,
    // the single shared cap/dust decision point — applied in ALL modes, not
    // just Recovery (this is the approved backend enforcement of the
    // partial-liquidation cap; see the helper's doc comment). Previously
    // this branched only on `compute_recovery_repay_cap` (Recovery mode) and
    // otherwise ALWAYS took the full debt uncapped in GeneralAvailability —
    // that asymmetry is what let a small vault's cap fall below
    // `min_icusd_amount` with no partial-liquidation endpoint able to accept
    // it. `is_partial_liquidation` (was `is_recovery_partial`) now means
    // "the helper returned less than the full debt", covering both the
    // recovery-target-CR case and the (new) GA-mode partial-cap case.
    let vault_collateral = ICP::from(vault.collateral_amount);
    let (
        debt_amount,
        collateral_to_liquidator,
        total_to_seize,
        protocol_cut,
        excess_collateral,
        is_partial_liquidation,
    ) = read_state(|s| {
        let liq_bonus = s.get_liquidation_bonus_for(&vault.collateral_type);
        let protocol_share = s.get_liquidation_protocol_share();
        let debt = s.effective_liquidation_amount(&vault, collateral_price_usd, None);
        let is_partial = debt < vault.borrowed_icusd_amount;
        let collateral_raw =
            crate::numeric::try_icusd_to_collateral_amount(debt, collateral_price, config_decimals)
                .unwrap_or(u64::MAX);
        let total_to_seize = crate::numeric::try_icusd_to_collateral_amount_with_bonus(
            debt,
            collateral_price,
            config_decimals,
            liq_bonus,
        )
        .unwrap_or(u64::MAX)
        .min(vault.collateral_amount);
        let total_to_seize = ICP::from(total_to_seize);
        // Split: protocol gets a share of the bonus portion (liquidator's profit)
        let bonus_portion = total_to_seize.to_u64().saturating_sub(collateral_raw);
        let protocol_cut = (rust_decimal::Decimal::from(bonus_portion) * protocol_share.0)
            .to_u64()
            .unwrap_or(0);
        let collateral_to_liquidator = ICP::from(total_to_seize.to_u64() - protocol_cut);
        // Excess collateral only returns to the owner on a full liquidation —
        // a partial liquidation leaves the vault open with its remaining
        // collateral backing its remaining debt.
        let excess = if is_partial {
            ICP::new(0)
        } else {
            vault_collateral.saturating_sub(total_to_seize)
        };
        (
            debt,
            collateral_to_liquidator,
            total_to_seize,
            protocol_cut,
            excess,
            is_partial,
        )
    });

    log!(INFO,
        "[liquidate_vault] Vault #{}: debt_to_repay={} icUSD, liquidator gets {} ICP (protocol fee: {} ICP), excess={} ICP, partial={}",
        vault_id,
        debt_amount.to_u64(),
        collateral_to_liquidator.to_u64(),
        protocol_cut,
        excess_collateral.to_u64(),
        is_partial_liquidation
    );

    // Step 3: Take icUSD from liquidator (this must succeed for liquidation to proceed)
    let icusd_block_index = match transfer_icusd_from(debt_amount, caller).await {
        Ok(block_index) => {
            log!(
                INFO,
                "[liquidate_vault] Received {} icUSD from liquidator",
                debt_amount.to_u64()
            );
            block_index
        }
        Err(transfer_from_error) => {
            guard_principal.fail();
            return Err(ProtocolError::TransferFromError(
                transfer_from_error,
                debt_amount.to_u64(),
            ));
        }
    };

    // Step 4: Update protocol state ATOMICALLY (this is the critical section).
    // ASYNC-002: a concurrent full liquidation may have removed this vault between
    // our pre-await read and the icUSD pull above. Detect it BEFORE any
    // irreversible state work and refund the liquidator (None branch below)
    // instead of trapping inside s.liquidate_vault()'s vault lookup.
    let (interest_share, xrp_claim_id, applied_protocol_cut, liquidation_operation_id) = match mutate_state(|s| {
        if !s.vault_id_to_vaults.contains_key(&vault_id) {
            return None;
        }
        // AR-B-001/BK-001 (audit 2026-06-09): re-cap every collateral payout
        // to the vault's LIVE collateral at commit time. The split below was
        // computed from the pre-await snapshot; the per-vault op lock makes a
        // concurrent reduction unreachable, and this clamp keeps any residual
        // drift solvency-safe (protocol cut first, then liquidator, then the
        // owner's excess — never more than the vault actually holds).
        let live_collateral = s
            .vault_id_to_vaults
            .get(&vault_id)
            .map(|v| v.collateral_amount)
            .unwrap_or(0);
        let (liquidator_budget, cut_applied) =
            liquidation_collateral_split(protocol_cut, live_collateral);
        let liquidator_pay = ICP::from(
            collateral_to_liquidator
                .to_u64()
                .min(liquidator_budget),
        );
        // Execute the liquidation in state first (this must happen).
        // LIQ-0XX (review finding 1): pass the PINNED `debt_amount` decided
        // pre-await (Step 2 above, before `transfer_icusd_from(...).await`)
        // so the amount applied here always equals the amount pulled from
        // the liquidator, even if an admin setter (e.g.
        // `set_dust_liquidation_threshold`) landed during the await.
        // liquidate_vault returns the interest share of the debt reduction.
        let interest_share =
            s.liquidate_vault(vault_id, mode, collateral_price_usd, Some(debt_amount));
        // The pre-await quote can describe a full liquidation while a timer
        // accrues additional debt during the ledger pull. `liquidate_vault`
        // correctly leaves that residual debt in an open vault; do not pay
        // the precomputed owner excess unless the state transition really
        // removed the vault.
        let full_liquidation_applied = !s.vault_id_to_vaults.contains_key(&vault_id);
        let excess_pay = ICP::from(liquidation_excess_payout_at_commit(
            full_liquidation_applied,
            excess_collateral.to_u64(),
            live_collateral,
            cut_applied,
            liquidator_pay.to_u64(),
        ));

        // Wave-10 LIQ-008: append the gross debt cleared to the rolling-
        // window log for the mass-liquidation circuit breaker.
        crate::event::record_liquidation_for_breaker(s, debt_amount.to_u64());

        // Wave-8e LIQ-005: if seized USD < debt cleared, the protocol
        // absorbed bad debt. Track the shortfall in `protocol_deficit_icusd`
        // and check the ReadOnly latch. The liquidator's icUSD payment was
        // already burned via `transfer_icusd_from` (the protocol IS the
        // icUSD minting account), so the supply side is consistent — the
        // liquidator effectively paid `debt_amount` icUSD for collateral
        // worth less, and the protocol now records the outstanding loss.
        let seized_usd = crate::numeric::collateral_usd_value(
            total_to_seize.to_u64().min(live_collateral),
            collateral_price,
            config_decimals,
        );
        let shortfall = if seized_usd < debt_amount {
            debt_amount - seized_usd
        } else {
            ICUSD::new(0)
        };
        if shortfall.0 > 0 {
            crate::event::record_deficit_accrued(
                s,
                crate::event::DeficitSource::Liquidation { vault_id },
                shortfall,
                ic_cdk::api::time(),
            );
            if s.check_deficit_readonly_latch() {
                log!(INFO,
                    "[LIQ-005] deficit threshold {} crossed by vault #{} shortfall {}; auto-latched ReadOnly",
                    s.deficit_readonly_threshold_e8s, vault_id, shortfall.to_u64()
                );
            }
        }

        // Record the liquidation event. LIQ-0XX (review finding 2): record
        // the realized `debt_amount` so replay applies exactly this amount
        // instead of recomputing (and potentially diverging) on upgrade.
        let event = crate::event::Event::LiquidateVault {
            vault_id,
            mode,
            icp_rate: collateral_price_usd,
            liquidator: Some(caller),
            timestamp: Some(ic_cdk::api::time()),
            repay_amount: Some(debt_amount),
        };
        crate::storage::record_event(&event);

        // Create pending transfer for liquidator reward (minus protocol cut)
        let liquidator_nonce = s.next_op_nonce();
        let xrp_claim_id = queue_collateral_payout(
            s,
            vault_id,
            vault.owner,
            caller,
            liquidator_pay,
            vault.collateral_type,
            liquidator_nonce,
            ic_cdk::api::time(),
        );

        // Create pending transfer for excess collateral to vault owner (if any)
        // (only for full liquidations, not partial)
        if full_liquidation_applied && excess_pay > ICP::new(0) {
            log!(
                INFO,
                "[liquidate_vault] Scheduling excess collateral return to vault owner"
            );
            // Native-XRP excess returns to the owner as an XrpClaim; ICRC excess
            // goes through the pending-excess transfer machinery.
            if s.get_collateral_config(&vault.collateral_type)
                .map(|c| c.is_native_xrp())
                .unwrap_or(false)
            {
                record_xrp_claim(
                    s,
                    vault.owner,
                    vault.owner,
                    vault_id,
                    excess_pay.to_u64(),
                    ic_cdk::api::time(),
                );
            } else {
                let mut excess_nonce = s.next_op_nonce();
                while s.pending_payout_index.contains_key(&excess_nonce) {
                    excess_nonce = s.next_op_nonce();
                }
                let (ledger, fee) = s
                    .get_collateral_config(&vault.collateral_type)
                    .map(|config| (config.ledger_canister_id, config.ledger_fee))
                    .unwrap_or((s.icp_ledger_principal, s.icp_ledger_fee.to_u64()));
                let transfer_amount_raw = excess_pay.to_u64().checked_sub(fee);
                crate::event::record_pending_payout(
                    s,
                    PendingMarginTransfer {
                        vault_id,
                        operation_id: excess_nonce,
                        payout_kind: crate::state::PendingPayoutKind::Excess,
                        owner: vault.owner,
                        margin: excess_pay,
                        collateral_type: vault.collateral_type,
                        retry_count: 0,
                        op_nonce: excess_nonce,
                        ledger: Some(ledger),
                        transfer_amount_raw,
                        held_for_manual_retry: transfer_amount_raw
                            .map_or(true, |amount| amount == 0),
                        reconciliation_required: transfer_amount_raw
                            .map_or(true, |amount| amount == 0),
                        in_flight: false,
                        too_old_confirmed: false,
                history_start_index: None,
                bind_gross_fee: false, rearm_schema_version: 0,
                history_scan: None,
                history_candidate_seen: false,
                no_effect_proof: None,
                        history_log_length: None,
                        history_cursor: 0,
                        min_net_collateral_raw: None,
                    },
                );
            }
        }

        log!(
            INFO,
            "[liquidate_vault] Protocol state updated, {} pending transfers created",
            if full_liquidation_applied && excess_pay > ICP::new(0) {
                2
            } else {
                1
            }
        );
        Some((interest_share, xrp_claim_id, cut_applied, liquidator_nonce))
    }) {
        Some(result) => result,
        None => {
            // ASYNC-002: the vault was liquidated by a concurrent op while our
            // icUSD pull was in flight. Refund the liquidator (mirrors the
            // redeem_reserves durable-refund saga) and return a clean error
            // instead of trapping with the liquidator's icUSD stuck.
            guard_principal.fail();
            log!(INFO,
                "[liquidate_vault] Vault #{} already liquidated by a concurrent op; refunding {} icUSD to {}",
                vault_id, debt_amount.to_u64(), caller);
            let refund_nonce = mutate_state(|s| s.next_op_nonce());
            match management::transfer_icusd_with_nonce(debt_amount, caller, refund_nonce).await {
                Ok(refund_block) => {
                    log!(
                        INFO,
                        "[liquidate_vault] Refunded {} icUSD to {} (block {})",
                        debt_amount.to_u64(),
                        caller,
                        refund_block
                    );
                }
                Err(refund_err) => {
                    log!(INFO,
                        "[liquidate_vault] Vault gone AND inline icUSD refund failed for {}: {:?}. \
                         Enqueueing durable refund (block {}).",
                        caller, refund_err, icusd_block_index);
                    mutate_state(|s| {
                        s.pending_refunds.insert(
                            icusd_block_index,
                            crate::state::PendingRefund {
                                user: caller,
                                amount_e8s: debt_amount.to_u64(),
                                retry_count: 0,
                                op_nonce: refund_nonce,
                            },
                        );
                    });
                    ic_cdk_timers::set_timer(std::time::Duration::from_secs(2), || {
                        ic_cdk::spawn(crate::process_pending_transfer())
                    });
                }
            }
            return Err(ProtocolError::GenericError(format!(
                "Vault #{} was already liquidated by a concurrent operation; your {} icUSD has been refunded",
                vault_id, debt_amount.to_u64()
            )));
        }
    };

    // Journal unsupported collateral synchronously before any post-commit
    // await so the protocol fee obligation cannot disappear on interruption.
    let unsupported_treasury_fee_held = applied_protocol_cut > 0
        && vault.collateral_type != crate::state::xrp_collateral_principal()
        && crate::treasury::hold_unsupported_liquidation_fee_if_needed(
            applied_protocol_cut,
            vault.collateral_type,
        );
    let treasury_fee_source = if applied_protocol_cut > 0 && !unsupported_treasury_fee_held {
        crate::treasury::admit_liquidation_fee_to_treasury(
            applied_protocol_cut.to_u64().unwrap_or(0), vault.collateral_type, liquidation_operation_id,
        )
    } else { None };

    // Route interest share via N-way split
    // IC-B-002 (audit 2026-06-09): re-queue any unminted interest share so the
    // next flush retries it instead of silently dropping treasury revenue.
    let unminted_interest =
        crate::treasury::distribute_interest(interest_share, vault.collateral_type).await;
    if unminted_interest.to_u64() > 0 {
        mutate_state(|s| {
            s.restore_pending_interest_for_pool(vault.collateral_type, unminted_interest.to_u64())
        });
    }

    // Send protocol's liquidation fee cut to treasury (fire-and-forget)
    if applied_protocol_cut > 0 {
        if vault.collateral_type == crate::state::xrp_collateral_principal() {
            // P5: native-XRP protocol fee -> a developer-settleable XrpClaim (the
            // ICRC treasury transfer cannot target the synthetic XRP ledger). Keyed
            // by collateral_type (not a vault lookup, since the vault may already be
            // drained/removed by cleanup_if_drained above).
            let dev = read_state(|s| s.developer_principal);
            let now_ns = ic_cdk::api::time();
            mutate_state(|s| {
                record_xrp_claim(
                    s,
                    dev,
                    vault.owner,
                    vault.vault_id,
                    applied_protocol_cut.to_u64().unwrap_or(0),
                    now_ns,
                );
            });
        } else if let Some(source) = treasury_fee_source {
            crate::treasury::process_treasury_stable_transfer(source).await;
        }
    }

    // Step 5: Attempt immediate transfer processing (best effort)
    log!(
        INFO,
        "[liquidate_vault] Attempting immediate transfer processing..."
    );

    // Try to process transfers immediately
    match try_process_pending_transfers_immediate(vault_id).await {
        Ok(processed_count) => {
            log!(
                INFO,
                "[liquidate_vault] Successfully processed {} transfers immediately",
                processed_count
            );
        }
        Err(e) => {
            log!(INFO, "[liquidate_vault] Immediate processing failed: {}. Transfers will be retried via timer", e);

            // Schedule retry with exponential backoff
            schedule_transfer_retry(vault_id, 0);
        }
    }

    // Step 6: Always schedule a backup timer (in case immediate processing failed)
    ic_cdk_timers::set_timer(std::time::Duration::from_secs(2), move || {
        ic_cdk::spawn(async move {
            log!(
                INFO,
                "[liquidate_vault] Backup timer processing transfers for vault #{}",
                vault_id
            );
            let _ = crate::process_pending_transfer().await;
        })
    });

    // Step 7: Liquidation is successful (protocol state is consistent)
    guard_principal.complete();

    // Calculate fee
    let liquidator_value_received = crate::numeric::collateral_usd_value(
        collateral_to_liquidator.to_u64(),
        collateral_price,
        config_decimals,
    );
    let fee_amount = if liquidator_value_received > debt_amount {
        liquidator_value_received - debt_amount
    } else {
        ICUSD::new(0)
    };

    log!(INFO, "[liquidate_vault] Liquidation completed successfully. Block index: {}, Fee: {}, Collateral: {}",
         icusd_block_index, fee_amount.to_u64(), collateral_to_liquidator.to_u64());

    Ok(SuccessWithFee {
        block_index: icusd_block_index,
        fee_amount_paid: fee_amount.to_u64(),
        collateral_amount_received: Some(collateral_to_liquidator.to_u64()),
        // Review finding 4: expose the authoritative realized amount so the
        // frontend success message doesn't have to trust its own local
        // prediction. `debt_amount` is the SAME pinned amount applied to the
        // vault (see the `Some(debt_amount)` passed to `s.liquidate_vault`
        // above), so this is exact, not an estimate.
        debt_liquidated_e8s: Some(debt_amount.to_u64()),
        stable_pulled_e6s: None, // SP-110 (icUSD path: no stable surcharge)
        xrp_claim_id,
    })
}

// Helper function to attempt immediate transfer processing
async fn try_process_pending_transfers_immediate(_vault_id: u64) -> Result<u32, String> {
    // Use the same operation-keyed, in-flight guarded processor as the timer.
    // A second ad-hoc send path can race the timer and overwrite receipt state.
    crate::process_pending_transfer().await;
    Ok(0)
}

// Helper function to schedule transfer retries with exponential backoff
fn schedule_transfer_retry(vault_id: u64, retry_count: u32) {
    let max_retries = 5;
    if retry_count >= max_retries {
        log!(
            INFO,
            "[retry_scheduler] Max retries reached for vault #{}",
            vault_id
        );
        return;
    }

    // Exponential backoff: 1s, 2s, 4s, 8s, 16s
    let delay_seconds = 1u64 << retry_count;

    log!(
        INFO,
        "[retry_scheduler] Scheduling retry #{} for vault #{} in {}s",
        retry_count + 1,
        vault_id,
        delay_seconds
    );

    ic_cdk_timers::set_timer(std::time::Duration::from_secs(delay_seconds), move || {
        ic_cdk::spawn(async move {
            log!(
                INFO,
                "[retry_scheduler] Retry #{} executing for vault #{}",
                retry_count + 1,
                vault_id
            );

            match try_process_pending_transfers_immediate(vault_id).await {
                Ok(processed) => {
                    log!(
                        INFO,
                        "[retry_scheduler] Retry #{} successful, processed {} transfers",
                        retry_count + 1,
                        processed
                    );
                }
                Err(_) => {
                    log!(
                        INFO,
                        "[retry_scheduler] Retry #{} failed, scheduling next retry",
                        retry_count + 1
                    );
                    schedule_transfer_retry(vault_id, retry_count + 1);
                }
            }
        })
    });
}

pub async fn partial_repay_to_vault(arg: VaultArg) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal =
        GuardPrincipal::new(caller, &format!("partial_repay_vault_{}", arg.vault_id))?;
    // AR-B-003: per-vault op lock; see guard.rs::VaultLiquidationGuard. This
    // endpoint pulls icUSD across an await then commits via repay_to_vault, so
    // it needs the same serialization vs liquidation/redemption as its siblings.
    let _vault_op_guard = match VaultLiquidationGuard::new(arg.vault_id) {
        Ok(g) => g,
        Err(e) => {
            guard_principal.fail();
            return Err(e);
        }
    };
    let amount: ICUSD = arg.amount.into();

    // Accrue interest before repayment so the correct debt balance is used.
    let now = ic_cdk::api::time();
    if let Err(e) = reject_active_xrp_sp_absorb_preflight(arg.vault_id, now) {
        guard_principal.fail();
        return Err(e);
    }
    mutate_state(|s| s.accrue_single_vault(arg.vault_id, now));

    let vault = match read_state(|s| s.vault_id_to_vaults.get(&arg.vault_id).cloned()) {
        Some(v) => v,
        None => {
            guard_principal.fail();
            return Err(ProtocolError::GenericError(format!(
                "Vault #{} not found",
                arg.vault_id
            )));
        }
    };

    // Check collateral status allows repayment
    let collateral_status = read_state(|s| s.get_collateral_status(&vault.collateral_type));
    if let Some(status) = collateral_status {
        if !status.allows_repay() {
            guard_principal.fail();
            return Err(ProtocolError::TemporarilyUnavailable(format!(
                "Collateral is {:?}, repayment not allowed",
                status
            )));
        }
    }

    if caller != vault.owner {
        guard_principal.fail();
        return Err(ProtocolError::CallerNotOwner);
    }

    if amount < ICUSD::new(REPAY_RESIDUAL_THRESHOLD_E8S) {
        guard_principal.fail();
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: ICUSD::new(REPAY_RESIDUAL_THRESHOLD_E8S).to_u64(),
        });
    }

    // Never pull more than the authorized amount or current debt.
    let debt = vault.borrowed_icusd_amount;
    let amount = amount.min(debt);

    match transfer_icusd_from(amount, caller).await {
        Ok(block_index) => {
            let interest_share =
                mutate_state(|s| record_repayed_to_vault(s, arg.vault_id, amount, block_index));
            // IC-B-002 (audit 2026-06-09): re-queue any unminted interest share so the
            // next flush retries it instead of silently dropping treasury revenue.
            let unminted_interest =
                crate::treasury::distribute_interest(interest_share, vault.collateral_type).await;
            if unminted_interest.to_u64() > 0 {
                mutate_state(|s| {
                    s.restore_pending_interest_for_pool(
                        vault.collateral_type,
                        unminted_interest.to_u64(),
                    )
                });
            }
            guard_principal.complete(); // Mark as completed
            Ok(block_index)
        }
        Err(transfer_from_error) => {
            guard_principal.fail(); // Mark as failed
            Err(ProtocolError::TransferFromError(
                transfer_from_error,
                amount.to_u64(),
            ))
        }
    }
}

pub async fn partial_liquidate_vault(arg: VaultArg) -> Result<SuccessWithFee, ProtocolError> {
    let caller = ic_cdk::api::caller();
    let guard_principal =
        GuardPrincipal::new(caller, &format!("partial_liquidate_vault_{}", arg.vault_id))?;
    reject_if_bot_processing(arg.vault_id)?; // LIQ-101: don't double-seize a bot-claimed vault
    let _vault_liq_guard = VaultLiquidationGuard::new(arg.vault_id)?; // BK-001/002 per-vault lock
    if let Err(e) = reject_active_xrp_sp_absorb_preflight(arg.vault_id, ic_cdk::api::time()) {
        guard_principal.fail();
        return Err(e);
    }

    // Wave-8b LIQ-002 band gate deactivated 2026-05-18 (see
    // `liquidate_vault_partial` above for rationale).

    let liquidator_payment: ICUSD = arg.amount.into();

    // LIQ-0XX: a requested amount of exactly zero is always rejected,
    // regardless of the dust rule below (which can still close a vault
    // whose FULL debt is small, but never accepts a caller-requested 0).
    if liquidator_payment == ICUSD::new(0) {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "Cannot liquidate zero amount".to_string(),
        ));
    }

    // Accrue interest before liquidation so CR check uses up-to-date debt.
    let now = ic_cdk::api::time();
    mutate_state(|s| s.accrue_single_vault(arg.vault_id, now));

    // Step 1: Validate vault is liquidatable
    let (vault, collateral_price, config_decimals, collateral_price_usd, _mode) =
        match read_state(|s| {
            match s.vault_id_to_vaults.get(&arg.vault_id) {
                Some(vault) => {
                    // Check collateral status allows liquidation
                    if let Some(status) = s.get_collateral_status(&vault.collateral_type) {
                        if !status.allows_liquidation() {
                            return Err(
                                "Liquidation is not allowed for this collateral type.".to_string()
                            );
                        }
                    }

                    let price = s
                        .get_collateral_price_decimal(&vault.collateral_type)
                        .ok_or_else(|| {
                            "No price available for collateral. Price feed may be down.".to_string()
                        })?;
                    let decimals = s
                        .get_collateral_config(&vault.collateral_type)
                        .map(|c| c.decimals)
                        .unwrap_or(8);
                    let collateral_price_usd = UsdIcp::from(price);
                    let ratio = compute_collateral_ratio(vault, collateral_price_usd, s);
                    let min_liq_ratio = s.get_min_liquidation_ratio_for(&vault.collateral_type);

                    if ratio >= min_liq_ratio {
                        Err(format!(
                            "Vault #{} is not liquidatable. Current ratio: {}, minimum: {}",
                            arg.vault_id,
                            ratio.to_f64(),
                            min_liq_ratio.to_f64()
                        ))
                    } else {
                        Ok((vault.clone(), price, decimals, collateral_price_usd, s.mode))
                    }
                }
                None => Err(format!("Vault #{} not found", arg.vault_id)),
            }
        }) {
            Ok(result) => result,
            Err(msg) => {
                guard_principal.fail();
                return Err(ProtocolError::GenericError(msg));
            }
        };

    // Step 2: LIQ-0XX single shared decision point for the amount — dust-
    // vault full-close, cap (recovery/partial), requested amount, min floor,
    // and the LIQ-003 residual round-up.
    let liquidator_payment = read_state(|s| {
        s.effective_liquidation_amount(&vault, collateral_price_usd, Some(liquidator_payment))
    });

    if liquidator_payment == ICUSD::new(0) {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(
            "Cannot liquidate zero amount".to_string(),
        ));
    }

    // min_icusd_amount applies to the FINAL amount, and is skipped when the
    // final amount closes the vault fully (a dust vault must be closable
    // even if the liquidator requested less than the floor).
    if liquidator_payment < read_state(|s| s.min_icusd_amount)
        && liquidator_payment != vault.borrowed_icusd_amount
    {
        guard_principal.fail();
        return Err(ProtocolError::AmountTooLow {
            minimum_amount: read_state(|s| s.min_icusd_amount).to_u64(),
        });
    }

    if liquidator_payment > vault.borrowed_icusd_amount {
        guard_principal.fail();
        return Err(ProtocolError::GenericError(format!(
            "cannot liquidate more than borrowed: {} ICUSD, liquidate: {} ICUSD",
            vault.borrowed_icusd_amount, liquidator_payment
        )));
    }

    // Step 3: Calculate liquidation amounts with liquidation bonus and protocol fee
    let (liq_bonus, protocol_share) = read_state(|s| {
        (
            s.get_liquidation_bonus_for(&vault.collateral_type),
            s.get_liquidation_protocol_share(),
        )
    });
    let collateral_raw = crate::numeric::icusd_to_collateral_amount(
        liquidator_payment,
        collateral_price,
        config_decimals,
    );
    let total_to_seize = ICP::from(crate::numeric::collateral_with_bonus_capped(
        collateral_raw,
        liq_bonus,
        vault.collateral_amount,
    ));

    // Split: protocol gets a share of the bonus portion (liquidator's profit)
    let bonus_portion = total_to_seize.to_u64().saturating_sub(collateral_raw);
    let protocol_cut = (rust_decimal::Decimal::from(bonus_portion) * protocol_share.0)
        .to_u64()
        .unwrap_or(0);
    let collateral_to_liquidator = ICP::from(total_to_seize.to_u64() - protocol_cut);

    log!(INFO,
        "[partial_liquidate_vault] Vault #{}: liquidator pays {} icUSD, gets {} ICP (protocol fee: {} ICP, bonus: {})",
        arg.vault_id,
        liquidator_payment.to_u64(),
        collateral_to_liquidator.to_u64(),
        protocol_cut,
        liq_bonus.to_f64()
    );

    // Step 4: Take icUSD from liquidator
    let icusd_block_index = match transfer_icusd_from(liquidator_payment, caller).await {
        Ok(block_index) => {
            log!(
                INFO,
                "[partial_liquidate_vault] Received {} icUSD from liquidator",
                liquidator_payment.to_u64()
            );
            block_index
        }
        Err(transfer_from_error) => {
            guard_principal.fail();
            return Err(ProtocolError::TransferFromError(
                transfer_from_error,
                liquidator_payment.to_u64(),
            ));
        }
    };

    // Step 5: Update protocol state ATOMICALLY
    let (interest_share, xrp_claim_id, applied_protocol_cut, liquidation_operation_id) = mutate_state(|s| {
        // Compute proportional interest share before reducing debt
        let interest_share = if let Some(vault) = s.vault_id_to_vaults.get(&arg.vault_id) {
            if vault.accrued_interest.0 > 0 && vault.borrowed_icusd_amount.0 > 0 {
                let share = crate::numeric::checked_proportional_amount(
                    liquidator_payment.0,
                    vault.borrowed_icusd_amount.0,
                    vault.accrued_interest.0,
                )
                .unwrap_or(0);
                ICUSD::new(share.min(vault.accrued_interest.0))
            } else {
                ICUSD::new(0)
            }
        } else {
            ICUSD::new(0)
        };

        // Reduce the vault's debt by the liquidator payment amount
        // Vault loses total_to_seize (liquidator + protocol cut)
        //
        // AR-B-001/BK-001 (audit 2026-06-09): capture applied amounts and
        // re-cap the payout, mirroring `liquidate_vault_partial`.
        let mut debt_applied = liquidator_payment;
        let mut collateral_applied = total_to_seize.to_u64();
        if let Some(vault) = s.vault_id_to_vaults.get_mut(&arg.vault_id) {
            // ASYNC-001: cap each reduction to the CURRENT vault state and
            // saturating_sub (same race as the other partial-liq paths).
            debt_applied = liquidator_payment.min(vault.borrowed_icusd_amount);
            collateral_applied = total_to_seize.to_u64().min(vault.collateral_amount);
            let interest_applied = interest_share.min(vault.accrued_interest);
            vault.borrowed_icusd_amount = vault.borrowed_icusd_amount.saturating_sub(debt_applied);
            vault.collateral_amount = vault.collateral_amount.saturating_sub(collateral_applied);
            vault.accrued_interest = vault.accrued_interest.saturating_sub(interest_applied);
        }
        let (payout_to_liquidator, applied_protocol_cut) =
            liquidation_collateral_split(protocol_cut, collateral_applied);
        let payout_to_liquidator = ICP::from(payout_to_liquidator);

        // Wave-10 LIQ-008: append the gross debt cleared to the rolling-
        // window log for the mass-liquidation circuit breaker.
        crate::event::record_liquidation_for_breaker(s, liquidator_payment.to_u64());

        // Wave-8e LIQ-005: per-call deficit accrual against the APPLIED amounts.
        let seized_usd = crate::numeric::collateral_usd_value(
            collateral_applied,
            collateral_price,
            config_decimals,
        );
        let shortfall = if seized_usd < debt_applied {
            debt_applied - seized_usd
        } else {
            ICUSD::new(0)
        };
        if shortfall.0 > 0 {
            crate::event::record_deficit_accrued(
                s,
                crate::event::DeficitSource::Liquidation {
                    vault_id: arg.vault_id,
                },
                shortfall,
                ic_cdk::api::time(),
            );
            if s.check_deficit_readonly_latch() {
                log!(INFO,
                    "[LIQ-005] deficit threshold {} crossed by partial_liquidate_vault #{} shortfall {}; auto-latched ReadOnly",
                    s.deficit_readonly_threshold_e8s, arg.vault_id, shortfall.to_u64()
                );
            }
        }

        // Record the partial liquidation event (applied payout, replay-exact)
        let event = crate::event::Event::PartialLiquidateVault {
            vault_id: arg.vault_id,
            liquidator_payment,
            icp_to_liquidator: payout_to_liquidator,
            liquidator: Some(caller),
            icp_rate: Some(collateral_price_usd),
            protocol_fee_collateral: if applied_protocol_cut > 0 {
                Some(applied_protocol_cut)
            } else {
                None
            },
            ledger_fee_collateral: None,
            timestamp: Some(ic_cdk::api::time()),
            three_usd_reserves_e8s: None,
        };
        crate::storage::record_event(&event);

        // Create pending transfer for liquidator reward (minus protocol cut)
        let nonce = s.next_op_nonce();
        let xrp_claim_id = queue_collateral_payout(
            s,
            arg.vault_id,
            vault.owner,
            caller,
            payout_to_liquidator,
            vault.collateral_type,
            nonce,
            ic_cdk::api::time(),
        );

        // Shared drain rule (see state::cleanup_if_drained): remove the vault
        // if this liquidation emptied it, else re-key its CR index entry.
        if s.cleanup_if_drained(arg.vault_id) {
            log!(
                INFO,
                "[partial_liquidate_vault] Vault #{} fully liquidated — removed",
                arg.vault_id
            );
        }

        log!(
            INFO,
            "[partial_liquidate_vault] Protocol state updated, pending transfer created"
        );
        (interest_share, xrp_claim_id, applied_protocol_cut, nonce)
    });

    // Journal unsupported collateral synchronously before any post-commit
    // await so the protocol fee obligation cannot disappear on interruption.
    let unsupported_treasury_fee_held = applied_protocol_cut > 0
        && vault.collateral_type != crate::state::xrp_collateral_principal()
        && crate::treasury::hold_unsupported_liquidation_fee_if_needed(
            applied_protocol_cut,
            vault.collateral_type,
        );
    let treasury_fee_source = if applied_protocol_cut > 0 && !unsupported_treasury_fee_held {
        crate::treasury::admit_liquidation_fee_to_treasury(
            applied_protocol_cut.to_u64().unwrap_or(0), vault.collateral_type, liquidation_operation_id,
        )
    } else { None };

    // Route interest share via N-way split
    // IC-B-002 (audit 2026-06-09): re-queue any unminted interest share so the
    // next flush retries it instead of silently dropping treasury revenue.
    let unminted_interest =
        crate::treasury::distribute_interest(interest_share, vault.collateral_type).await;
    if unminted_interest.to_u64() > 0 {
        mutate_state(|s| {
            s.restore_pending_interest_for_pool(vault.collateral_type, unminted_interest.to_u64())
        });
    }

    // Send protocol's liquidation fee cut to treasury (fire-and-forget)
    if applied_protocol_cut > 0 {
        if vault.collateral_type == crate::state::xrp_collateral_principal() {
            // P5: native-XRP protocol fee -> a developer-settleable XrpClaim (the
            // ICRC treasury transfer cannot target the synthetic XRP ledger). Keyed
            // by collateral_type (not a vault lookup, since the vault may already be
            // drained/removed by cleanup_if_drained above).
            let dev = read_state(|s| s.developer_principal);
            let now_ns = ic_cdk::api::time();
            mutate_state(|s| {
                record_xrp_claim(
                    s,
                    dev,
                    vault.owner,
                    vault.vault_id,
                    applied_protocol_cut.to_u64().unwrap_or(0),
                    now_ns,
                );
            });
        } else if let Some(source) = treasury_fee_source {
            crate::treasury::process_treasury_stable_transfer(source).await;
        }
    }

    // Step 6: Attempt immediate transfer processing
    log!(
        INFO,
        "[partial_liquidate_vault] Attempting immediate transfer processing..."
    );

    match try_process_pending_transfers_immediate(arg.vault_id).await {
        Ok(processed_count) => {
            log!(
                INFO,
                "[partial_liquidate_vault] Successfully processed {} transfers immediately",
                processed_count
            );
        }
        Err(e) => {
            log!(INFO, "[partial_liquidate_vault] Immediate processing failed: {}. Transfers will be retried via timer", e);
            schedule_transfer_retry(arg.vault_id, 0);
        }
    }

    // Step 7: Schedule backup timer
    ic_cdk_timers::set_timer(std::time::Duration::from_secs(2), move || {
        ic_cdk::spawn(async move {
            log!(
                INFO,
                "[partial_liquidate_vault] Backup timer processing transfers for vault #{}",
                arg.vault_id
            );
            let _ = crate::process_pending_transfer().await;
        })
    });

    // Step 8: Liquidation is successful
    guard_principal.complete();

    // Calculate fee (the 10% discount is the fee)
    let liquidator_value_received = crate::numeric::collateral_usd_value(
        collateral_to_liquidator.to_u64(),
        collateral_price,
        config_decimals,
    );
    let fee_amount = if liquidator_value_received > liquidator_payment {
        liquidator_value_received - liquidator_payment
    } else {
        ICUSD::new(0)
    };

    log!(INFO, "[partial_liquidate_vault] Partial liquidation completed successfully. Block index: {}, Fee: {}, Collateral: {}",
         icusd_block_index, fee_amount.to_u64(), collateral_to_liquidator.to_u64());

    Ok(SuccessWithFee {
        block_index: icusd_block_index,
        fee_amount_paid: fee_amount.to_u64(),
        collateral_amount_received: Some(collateral_to_liquidator.to_u64()),
        debt_liquidated_e8s: None, // SP-101
        stable_pulled_e6s: None,   // SP-110
        xrp_claim_id,
    })
}

#[cfg(test)]
mod sp_writedown_native_xrp_guard_tests {
    use super::*;
    use crate::icrc3_proof::{SpProofLedger, SpWritedownProof};
    use crate::state::{replace_state, xrp_collateral_principal, CustodyKind, State};

    /// Install a thread-local state holding two vaults: an ICRC (ICP) vault at
    /// `icp_vault_id` and a native-XRP vault at `xrp_vault_id`. The native-XRP
    /// collateral config is the ICP config cloned with `custody_kind = NativeXrp`,
    /// mirroring the P4/P5 registration shape.
    fn install_two_collateral_state(xrp_vault_id: u64, icp_vault_id: u64) {
        let mut s = State::from(crate::InitArg {
            xrc_principal: Principal::anonymous(),
            icusd_ledger_principal: Principal::anonymous(),
            icp_ledger_principal: Principal::anonymous(),
            fee_e8s: 0,
            developer_principal: Principal::anonymous(),
            treasury_principal: None,
            stability_pool_principal: None,
            ckusdt_ledger_principal: None,
            ckusdc_ledger_principal: None,
        });
        // Deterministic: never trip the min-amount gate before reaching the guard.
        s.min_icusd_amount = ICUSD::new(0);

        let icp = s.icp_collateral_type();
        if let Some(c) = s.collateral_configs.get_mut(&icp) {
            c.last_price = Some(5.0);
        }
        s.open_vault(Vault {
            owner: Principal::anonymous(),
            vault_id: icp_vault_id,
            borrowed_icusd_amount: ICUSD::new(1_000_000_000),
            collateral_amount: 1_000_000_000,
            collateral_type: icp,
            accrued_interest: ICUSD::new(0),
            last_accrual_time: 0,
            bot_processing: false,
        });

        let xrp = xrp_collateral_principal();
        let mut xrp_cfg = s.collateral_configs.get(&icp).unwrap().clone();
        xrp_cfg.ledger_canister_id = xrp;
        xrp_cfg.custody_kind = Some(CustodyKind::NativeXrp);
        xrp_cfg.last_price = Some(0.5);
        s.collateral_configs.insert(xrp, xrp_cfg);
        s.open_vault(Vault {
            owner: Principal::anonymous(),
            vault_id: xrp_vault_id,
            borrowed_icusd_amount: ICUSD::new(1_000_000_000),
            collateral_amount: 5_000_000,
            collateral_type: xrp,
            accrued_interest: ICUSD::new(0),
            last_accrual_time: 0,
            bot_processing: false,
        });

        replace_state(s);
    }

    fn dummy_proof(vault_id_memo: u64) -> SpWritedownProof {
        SpWritedownProof {
            block_index: 0,
            ledger_kind: SpProofLedger::IcusdBurn,
            vault_id_memo,
        }
    }

    /// Defense-in-depth: the SP write-down core must reject a native-XRP vault
    /// before doing anything else, regardless of caller. The SP settles against
    /// the icUSD/3pool ledger but the seized XRP lives on XRPL as an XrpClaim the
    /// SP cannot settle, so a write-down here would strand the XRP and burn SP
    /// depositors. Native-XRP is liquidated only via the manual paths.
    #[test]
    fn sp_writedown_rejects_native_xrp_vault() {
        install_two_collateral_state(2, 1);
        let caller = Principal::from_slice(&[0xcc; 16]);
        let result = futures::executor::block_on(liquidate_vault_debt_already_burned(
            2,
            1_000_000_000,
            caller,
            None,
            None,
            dummy_proof(2),
        ));
        match result {
            Err(ProtocolError::GenericError(msg)) => assert!(
                msg.contains(
                    "Native-XRP collateral cannot be liquidated via the SP write-down path"
                ),
                "expected the native-XRP reject, got: {msg}"
            ),
            other => panic!("expected a native-XRP GenericError reject, got {other:?}"),
        }
    }

    /// The predicate is scoped to native-XRP custody: ICRC collateral and a
    /// missing vault must both read false, so the guard never short-circuits the
    /// legitimate ICRC write-down flow nor masks the normal not-found error.
    #[test]
    fn vault_is_native_xrp_is_scoped_to_xrp_custody() {
        install_two_collateral_state(2, 1);
        assert!(vault_is_native_xrp(2), "native-XRP vault must be flagged");
        assert!(
            !vault_is_native_xrp(1),
            "ICRC (ICP) vault must not be flagged"
        );
        assert!(
            !vault_is_native_xrp(999),
            "missing vault must not be flagged"
        );
    }

    #[test]
    fn sp_writedown_treasury_cut_is_capped_to_committed_collateral() {
        let applied_collateral = 10;
        let quoted_cut = 15;
        let (_, applied_cut) = liquidation_collateral_split(quoted_cut, applied_collateral);
        let liquidator_payout = applied_collateral - applied_cut;
        assert_eq!(applied_cut, 10);
        assert_eq!(liquidator_payout, 0);
        assert_eq!(applied_cut + liquidator_payout, applied_collateral);
        assert_eq!(liquidation_collateral_split(4, 10).1, 4);
        assert_eq!(liquidation_collateral_split(4, 0).1, 0);
    }

    #[test]
    fn full_liquidation_treasury_cut_is_capped_to_live_collateral() {
        let live_collateral = 10;
        let quoted_cut = 15;
        let sent_fee = liquidation_collateral_split(quoted_cut, live_collateral).1;
        assert_eq!(sent_fee, 10);
        assert!(sent_fee <= live_collateral);
    }

    #[test]
    fn partial_liquidation_event_payout_and_fee_share_applied_collateral() {
        let applied_collateral = 10;
        let quoted_cut = 15;
        let applied_cut = liquidation_collateral_split(quoted_cut, applied_collateral).1;
        let liquidator_payout = applied_collateral - applied_cut;
        assert_eq!(applied_cut, 10);
        assert_eq!(liquidator_payout, 0);
        assert_eq!(liquidator_payout + applied_cut, applied_collateral);
    }

    #[test]
    fn all_five_liquidation_fee_admission_routes_conserve_the_applied_gross_cut() {
        // These five route shapes use `liquidation_collateral_split` at their
        // commit boundary before calling the shared Treasury outbox admission:
        // partial, stablecoin partial, SP writedown, full, and explicit partial.
        for (route, seized, requested_cut) in [
            ("partial", 1_000, 31),
            ("stable partial", 750, 24),
            ("SP writedown", 500, 17),
            ("full", 2_000, 62),
            ("explicit partial", 350, 9),
        ] {
            let (liquidator_payout, gross_treasury_cut) =
                liquidation_collateral_split(requested_cut, seized);
            assert_eq!(liquidator_payout + gross_treasury_cut, seized, "{route}");
            assert_eq!(gross_treasury_cut, requested_cut, "{route}");
        }
        let (payout, cut) = liquidation_collateral_split(15, 10);
        assert_eq!((payout, cut), (0, 10), "cut is capped to applied collateral");
        assert_eq!(payout + cut, 10);
    }
}

#[cfg(test)]
mod xrp_sp_absorb_contract_tests {
    use super::*;
    use crate::icrc3_proof::{SpProofLedger, SpWritedownProof};
    use crate::state::{
        xrp_collateral_principal, CollateralStatus, CustodyKind, State, StoredXrpSpAbsorbResult,
        MAX_SP_XRP_ABSORB_RESULTS_BY_PROOF,
    };
    use crate::{XrpSpAbsorbRequest, XrpSpPayoutAllocation, MAX_XRP_SP_PAYOUT_ALLOCATIONS};

    const E8: u64 = 100_000_000;
    const VAULT_ID: u64 = 7;

    fn principal(byte: u8) -> Principal {
        Principal::from_slice(&[byte; 29])
    }

    fn sp() -> Principal {
        principal(0x53)
    }

    fn depositor_a() -> Principal {
        principal(0xa1)
    }

    fn depositor_b() -> Principal {
        principal(0xb2)
    }

    fn test_state_with_xrp_vault() -> State {
        let mut state = State::from(crate::InitArg {
            xrc_principal: Principal::anonymous(),
            icusd_ledger_principal: principal(0x10),
            icp_ledger_principal: principal(0x11),
            fee_e8s: 0,
            developer_principal: principal(0xdd),
            treasury_principal: None,
            stability_pool_principal: Some(sp()),
            ckusdt_ledger_principal: None,
            ckusdc_ledger_principal: None,
        });
        state.min_icusd_amount = ICUSD::new(0);
        state.liquidation_protocol_share = Ratio::from(Decimal::ZERO);

        let icp = state.icp_collateral_type();
        if let Some(cfg) = state.collateral_configs.get_mut(&icp) {
            cfg.last_price = Some(10.0);
        }
        state.open_vault(Vault {
            owner: principal(0x99),
            vault_id: 1,
            borrowed_icusd_amount: ICUSD::new(100 * E8),
            collateral_amount: 2_000_000_000,
            collateral_type: icp,
            last_accrual_time: 0,
            accrued_interest: ICUSD::new(0),
            bot_processing: false,
        });

        let xrp = xrp_collateral_principal();
        let mut xrp_cfg = crate::state::xrp_collateral_config(
            Ratio::from(Decimal::ZERO),
            Ratio::from(Decimal::ZERO),
            Ratio::new(dec!(1.033333333333333333)),
        );
        xrp_cfg.last_price = Some(0.5);
        xrp_cfg.status = CollateralStatus::Active;
        xrp_cfg.custody_kind = Some(CustodyKind::NativeXrp);
        state.collateral_configs.insert(xrp, xrp_cfg);
        state.open_vault(Vault {
            owner: principal(0x42),
            vault_id: VAULT_ID,
            borrowed_icusd_amount: ICUSD::new(100 * E8),
            collateral_amount: 100_000_000,
            collateral_type: xrp,
            last_accrual_time: 0,
            accrued_interest: ICUSD::new(0),
            bot_processing: false,
        });
        state
    }

    fn proof(block_index: u64) -> SpWritedownProof {
        SpWritedownProof {
            block_index,
            ledger_kind: SpProofLedger::IcusdBurn,
            vault_id_memo: VAULT_ID,
        }
    }

    fn valid_request(block_index: u64) -> XrpSpAbsorbRequest {
        XrpSpAbsorbRequest {
            vault_id: VAULT_ID,
            icusd_burned_e8s: 100 * E8,
            proof: proof(block_index),
            allocations: vec![
                XrpSpPayoutAllocation {
                    claimant: depositor_a(),
                    payout_address: "rA".to_string(),
                    destination_tag: Some(7),
                    drops: 60_000_000,
                },
                XrpSpPayoutAllocation {
                    claimant: depositor_b(),
                    payout_address: "rB".to_string(),
                    destination_tag: None,
                    drops: 40_000_000,
                },
            ],
        }
    }

    fn preflight(state: &mut State, now_ns: u64) {
        stability_pool_preflight_xrp_absorb_in_state(state, sp(), VAULT_ID, 100 * E8, now_ns)
            .expect("preflight reservation");
    }

    fn assert_no_xrp_absorb_mutation(state: &State) {
        assert!(state.xrp_claims.is_empty());
        assert_eq!(state.next_xrp_claim_id, 0);
        assert!(state.sp_xrp_absorb_results_by_proof.is_empty());
        let vault = state.vault_id_to_vaults.get(&VAULT_ID).expect("vault");
        assert_eq!(vault.borrowed_icusd_amount, ICUSD::new(100 * E8));
        assert_eq!(vault.collateral_amount, 100_000_000);
    }

    #[test]
    fn releasing_unburned_preflight_unblocks_vault_operations() {
        // A preflight reservation blocks every vault-mutating entry point,
        // including the manual liquidation paths. If the SP gives up AFTER
        // reserving but BEFORE burning (e.g. no opted-in depositor holds
        // icUSD), it must be able to hand the reservation back instead of
        // leaving the vault unliquidatable by any path until the 15-minute
        // TTL expires.
        let mut state = test_state_with_xrp_vault();
        stability_pool_preflight_xrp_absorb_in_state(&mut state, sp(), VAULT_ID, 100 * E8, 10)
            .expect("preflight reservation");
        assert!(
            ensure_no_active_xrp_sp_absorb_preflight(&state, VAULT_ID, 20).is_err(),
            "an active reservation must block vault operations"
        );

        let released = stability_pool_release_xrp_absorb_preflight_in_state(
            &mut state,
            sp(),
            VAULT_ID,
            100 * E8,
        )
        .expect("registered SP may release its own unburned reservation");
        assert!(
            released,
            "release must report that a reservation was cleared"
        );
        assert!(state.sp_xrp_absorb_preflights.is_empty());
        assert!(
            ensure_no_active_xrp_sp_absorb_preflight(&state, VAULT_ID, 20).is_ok(),
            "releasing the reservation must unblock vault operations immediately"
        );

        // Idempotent: a retried release after the reservation is gone is not an
        // error (the SP may retry its cleanup after a lost reply).
        let again = stability_pool_release_xrp_absorb_preflight_in_state(
            &mut state,
            sp(),
            VAULT_ID,
            100 * E8,
        )
        .expect("release is idempotent");
        assert!(!again, "second release must report nothing was cleared");
    }

    #[test]
    fn preflight_release_rejects_non_sp_and_mismatched_reservations() {
        // The reservation is the SP's sizing snapshot for a burn it is about to
        // perform. Releasing someone else's reservation, or releasing under a
        // different burn amount than was reserved, would let a stale or hostile
        // caller drop a reservation the SP still intends to consume -- which
        // would strand an in-flight burn. Both are refused, and the
        // reservation survives.
        let mut state = test_state_with_xrp_vault();
        stability_pool_preflight_xrp_absorb_in_state(&mut state, sp(), VAULT_ID, 100 * E8, 10)
            .expect("preflight reservation");

        let not_sp = principal(0x77);
        stability_pool_release_xrp_absorb_preflight_in_state(
            &mut state,
            not_sp,
            VAULT_ID,
            100 * E8,
        )
        .expect_err("only the registered stability pool may release a reservation");
        assert!(
            state.sp_xrp_absorb_preflights.contains_key(&VAULT_ID),
            "a rejected release must not clear the reservation"
        );

        stability_pool_release_xrp_absorb_preflight_in_state(&mut state, sp(), VAULT_ID, 50 * E8)
            .expect_err("release must match the reserved burn amount");
        assert!(
            state.sp_xrp_absorb_preflights.contains_key(&VAULT_ID),
            "an amount-mismatched release must not clear the reservation"
        );
    }

    #[test]
    fn sp_settle_on_behalf_validation_gates() {
        // `stability_pool_settle_xrp_claim` lets the SP settle a depositor's
        // payout claim to the address the depositor registered. The pure
        // validation must enforce: caller is the registered SP, the claim
        // exists, the claimant matches the SP's record, and quarantined claims
        // are never auto-settled (F-03: they may already be paid under a
        // divergent hash and need admin reconciliation).
        let mut state = test_state_with_xrp_vault();
        let depositor = principal(0x77);
        state.xrp_claims.insert(
            9,
            crate::state::XrpClaim {
                claimant: depositor,
                drops: 11_529,
                custody_owner: principal(0x99),
                custody_nonce: VAULT_ID,
                created_at_ns: 1,
                settlement: None,
                quarantine_reason: None,
            },
        );

        assert!(
            validate_sp_settle_xrp_claim_in_state(&state, sp(), 9, depositor).is_ok(),
            "registered SP with matching claimant must pass"
        );
        assert!(
            validate_sp_settle_xrp_claim_in_state(&state, principal(0x66), 9, depositor).is_err(),
            "non-SP caller must be rejected"
        );
        assert!(
            validate_sp_settle_xrp_claim_in_state(&state, sp(), 9, principal(0x66)).is_err(),
            "claimant mismatch must be rejected"
        );
        let missing = validate_sp_settle_xrp_claim_in_state(&state, sp(), 10, depositor);
        assert!(
            format!("{missing:?}").contains("No such XRP claim"),
            "missing claim must use the settled-or-unknown wording the sweep keys off: {missing:?}"
        );

        state.xrp_claims.get_mut(&9).unwrap().quarantine_reason = Some("diverged".to_string());
        let quarantined = validate_sp_settle_xrp_claim_in_state(&state, sp(), 9, depositor);
        assert!(
            format!("{quarantined:?}").contains("quarantined"),
            "quarantined claim must be refused: {quarantined:?}"
        );
    }

    #[test]
    fn automated_dispatch_amount_is_accepted_by_xrp_preflight() {
        // End-to-end pin across the two halves of automated XRP absorption:
        // the amount `check_vaults` puts in `recommended_liquidation_amount`
        // must be an amount `stability_pool_preflight_xrp_absorb_in_state`
        // accepts. A fresh over-cap full-debt quote is rejected; the native
        // recovery-target amount is admitted.
        //
        // The vault is at an ORDINARY breach (CR 130%: under the 133%
        // liquidation floor and has enough collateral for a partial recovery.
        let mut state = test_state_with_xrp_vault();
        let xrp = xrp_collateral_principal();
        if let Some(cfg) = state.collateral_configs.get_mut(&xrp) {
            cfg.last_price = Some(1.30);
        }
        let vault = state
            .vault_id_to_vaults
            .get(&VAULT_ID)
            .expect("vault")
            .clone();
        let dummy = UsdIcp::from(Decimal::ZERO);

        // Generic borrow-threshold sizing is smaller than the XRP recovery CR.
        let generic_cap = state.compute_partial_liquidation_cap(&vault, dummy);
        assert!(
            generic_cap > ICUSD::new(0) && generic_cap < vault.borrowed_icusd_amount,
            "premise: ordinary breach must yield a partial generic cap, got {generic_cap:?}"
        );
        let recovery_cap = state.recommended_liquidation_amount_for(&vault, dummy);
        assert!(recovery_cap > generic_cap && recovery_cap < vault.borrowed_icusd_amount);
        let err = stability_pool_preflight_xrp_absorb_in_state(
            &mut state,
            sp(),
            VAULT_ID,
            vault.borrowed_icusd_amount.to_u64(),
            10,
        )
        .expect_err("fresh full-debt burn above the recovery cap must be rejected");
        assert!(
            format!("{err:?}").contains("exceeds native-XRP recovery cap"),
            "unexpected error: {err:?}"
        );
        assert!(
            state.sp_xrp_absorb_preflights.is_empty(),
            "a rejected preflight must not leave a reservation behind"
        );

        // What the dispatch sends is accepted and pinned unchanged.
        let preflight = stability_pool_preflight_xrp_absorb_in_state(
            &mut state,
            sp(),
            VAULT_ID,
            recovery_cap.to_u64(),
            20,
        )
        .expect("automated dispatch amount must be accepted by the preflight");
        assert_eq!(preflight.icusd_burn_e8s, recovery_cap.to_u64());
        assert!(preflight.icusd_burn_e8s < vault.borrowed_icusd_amount.to_u64());

        // A matching legacy full-debt reservation is not a new-admission
        // bypass. Reject the over-cap preflight retry without mutating its
        // immutable tuple; a proof-backed submit still settles that exact old
        // tuple through the separate commit path.
        let mut legacy = test_state_with_xrp_vault();
        legacy.collateral_configs.get_mut(&xrp).unwrap().last_price = Some(1.30);
        let old = crate::state::StoredXrpSpAbsorbPreflight {
            caller: sp(),
            vault_id: VAULT_ID,
            icusd_burn_e8s: 100 * E8,
            total_to_seize_drops: 100_000_000,
            collateral_received_drops: 97_000_000,
            collateral_price_e8s: 50_000_000,
            expires_at_ns: 9,
        };
        legacy.sp_xrp_absorb_preflights.insert(VAULT_ID, old.clone());
        let err = stability_pool_preflight_xrp_absorb_in_state(
            &mut legacy,
            sp(),
            VAULT_ID,
            100 * E8,
            20,
        )
        .expect_err("over-cap legacy tuple cannot be newly admitted");
        assert!(format!("{err:?}").contains("exceeds native-XRP recovery cap"));
        assert_eq!(legacy.sp_xrp_absorb_preflights.get(&VAULT_ID), Some(&old));

        let mut already_burned_request = valid_request(44);
        already_burned_request.allocations[0].drops = 57_000_000;
        already_burned_request.allocations[1].drops = 40_000_000;
        let settled = stability_pool_liquidate_xrp_vault_in_state(
            &mut legacy,
            sp(),
            already_burned_request,
            30,
        )
        .expect("proof-backed legacy burn settles from its exact reserved tuple");
        assert_eq!(settled.liquidated_debt_e8s, old.icusd_burn_e8s);
        assert_eq!(settled.collateral_received_drops, old.collateral_received_drops);
        assert_eq!(
            settled
                .payout_claims
                .iter()
                .map(|claim| claim.drops)
                .sum::<u64>(),
            97_000_000
        );
        assert_eq!(
            legacy.xrp_claims.len(),
            3,
            "two payouts plus the legacy protocol cut"
        );
        assert!(legacy.vault_id_to_vaults.get(&VAULT_ID).is_none());
        assert!(legacy.sp_xrp_absorb_preflights.get(&VAULT_ID).is_none());
    }

    #[test]
    fn xrp_expired_preflight_cannot_admit_new_burn_but_retains_post_burn_settlement() {
        let mut state = test_state_with_xrp_vault();
        let xrp = xrp_collateral_principal();
        state.collateral_configs.get_mut(&xrp).unwrap().last_price = Some(1.20);
        let burn = 10 * E8;
        let quote = stability_pool_preflight_xrp_absorb_in_state(
            &mut state, sp(), VAULT_ID, burn, 10,
        ).expect("initial unexpired quote is admitted");
        let old = state.sp_xrp_absorb_preflights[&VAULT_ID].clone();
        state.collateral_configs.get_mut(&xrp).unwrap().last_price = Some(1.30);
        let current = xrp_sp_absorb_sizing(&state, VAULT_ID, burn)
            .expect("same burn remains below the current recovery cap");
        assert!(old.total_to_seize_drops > current.total_to_seize_drops);
        let after_expiry = quote.expires_at_ns + 1;
        let error = stability_pool_preflight_xrp_absorb_in_state(
            &mut state, sp(), VAULT_ID, burn, after_expiry,
        ).expect_err("expired tuple cannot admit a new burn at its old price");
        assert!(format!("{error:?}").contains("expired native-XRP absorb reservation"));
        assert_eq!(state.sp_xrp_absorb_preflights.get(&VAULT_ID), Some(&old));
        assert_no_xrp_absorb_mutation(&state);

        // A burn already committed against the old tuple remains recoverable.
        let mut request = valid_request(46);
        request.icusd_burned_e8s = burn;
        request.allocations = vec![XrpSpPayoutAllocation {
            claimant: depositor_a(),
            payout_address: "rA".into(),
            destination_tag: Some(7),
            drops: old.collateral_received_drops,
        }];
        let result = stability_pool_liquidate_xrp_vault_in_state(
            &mut state, sp(), request, after_expiry,
        ).expect("proof-backed expired tuple still settles exactly");
        assert_eq!(result.liquidated_debt_e8s, burn);
        assert_eq!(result.collateral_received_drops, old.collateral_received_drops);
        assert_eq!(state.vault_id_to_vaults[&VAULT_ID].borrowed_icusd_amount, ICUSD::new(90 * E8));
        assert_eq!(state.vault_id_to_vaults[&VAULT_ID].collateral_amount, 100_000_000 - old.total_to_seize_drops);
        assert!(state.sp_xrp_absorb_preflights.get(&VAULT_ID).is_none());
    }

    #[test]
    fn sunset_xrp_rejects_preflight_retry_and_preserves_existing_row() {
        let mut fresh = test_state_with_xrp_vault();
        fresh.collateral_configs.get_mut(&xrp_collateral_principal()).unwrap().status = CollateralStatus::Sunset;
        let err = stability_pool_preflight_xrp_absorb_in_state(&mut fresh, sp(), VAULT_ID, 100 * E8, 10).unwrap_err();
        assert!(format!("{err:?}").contains("manual liquidation"));
        assert!(fresh.sp_xrp_absorb_preflights.is_empty());

        let mut reserved = test_state_with_xrp_vault();
        stability_pool_preflight_xrp_absorb_in_state(&mut reserved, sp(), VAULT_ID, 100 * E8, 10).unwrap();
        reserved.collateral_configs.get_mut(&xrp_collateral_principal()).unwrap().status = CollateralStatus::Sunset;
        let old = reserved.sp_xrp_absorb_preflights.get(&VAULT_ID).unwrap().clone();
        assert!(
            stability_pool_preflight_xrp_absorb_in_state(
                &mut reserved,
                sp(),
                VAULT_ID,
                100 * E8,
                11
            )
            .is_err()
        );
        assert_eq!(reserved.sp_xrp_absorb_preflights.get(&VAULT_ID), Some(&old));
    }

    #[test]
    fn xrp_sp_preflight_rejects_non_xrp_and_stores_reservation() {
        let mut state = test_state_with_xrp_vault();
        let err = stability_pool_preflight_xrp_absorb_in_state(&mut state, sp(), 1, 100 * E8, 1)
            .unwrap_err();
        assert!(
            format!("{err:?}").contains("native-XRP"),
            "unexpected error: {err:?}"
        );
        assert!(state.sp_xrp_absorb_preflights.is_empty());

        let result =
            stability_pool_preflight_xrp_absorb_in_state(&mut state, sp(), VAULT_ID, 100 * E8, 10)
                .expect("xrp preflight accepted");
        assert_eq!(result.vault_id, VAULT_ID);
        assert_eq!(result.icusd_burn_e8s, 100 * E8);
        assert_eq!(result.collateral_received_drops, 100_000_000);
        assert_eq!(result.collateral_price_e8s, 50_000_000);
        assert!(result.expires_at_ns > 10);

        let stored = state.sp_xrp_absorb_preflights.get(&VAULT_ID).unwrap();
        assert_eq!(stored.caller, sp());
        assert_eq!(stored.vault_id, VAULT_ID);
        assert_eq!(stored.icusd_burn_e8s, 100 * E8);
        assert_eq!(stored.collateral_received_drops, 100_000_000);
        assert_eq!(stored.collateral_price_e8s, 50_000_000);
        assert_eq!(stored.expires_at_ns, result.expires_at_ns);
    }

    #[test]
    fn xrp_sp_preflight_rejects_frozen_and_disabled_before_mutation() {
        let mut frozen = test_state_with_xrp_vault();
        frozen.frozen = true;
        assert!(stability_pool_preflight_xrp_absorb_in_state(
            &mut frozen,
            sp(),
            VAULT_ID,
            100 * E8,
            10,
        )
        .is_err());
        assert!(frozen.sp_xrp_absorb_preflights.is_empty());

        let mut disabled = test_state_with_xrp_vault();
        disabled.sp_writedown_disabled = true;
        assert!(stability_pool_preflight_xrp_absorb_in_state(
            &mut disabled,
            sp(),
            VAULT_ID,
            100 * E8,
            10,
        )
        .is_err());
        assert!(disabled.sp_xrp_absorb_preflights.is_empty());
    }

    #[test]
    fn xrp_sp_preflight_rejects_when_vault_operation_in_flight() {
        let mut state = test_state_with_xrp_vault();
        crate::state::replace_state(crate::state::State::default());
        let guard = crate::guard::VaultLiquidationGuard::new(VAULT_ID).expect("lock vault");
        let err =
            stability_pool_preflight_xrp_absorb_in_state(&mut state, sp(), VAULT_ID, 100 * E8, 10)
                .unwrap_err();

        assert!(
            matches!(err, ProtocolError::TemporarilyUnavailable(_)),
            "unexpected error: {err:?}"
        );
        assert!(state.sp_xrp_absorb_preflights.is_empty());
        drop(guard);
    }

    #[test]
    fn xrp_sp_active_preflight_blocks_vault_mutations_until_expiry() {
        let mut state = test_state_with_xrp_vault();
        let pf =
            stability_pool_preflight_xrp_absorb_in_state(&mut state, sp(), VAULT_ID, 100 * E8, 10)
                .expect("preflight accepted");

        assert!(ensure_no_active_xrp_sp_absorb_preflight(&state, VAULT_ID, 20).is_err());
        assert!(
            ensure_no_active_xrp_sp_absorb_preflight(&state, VAULT_ID, pf.expires_at_ns + 1)
                .is_ok()
        );
    }

    #[test]
    fn xrp_sp_absorb_requires_registered_sp_and_matching_preflight() {
        let mut no_preflight = test_state_with_xrp_vault();
        assert!(stability_pool_liquidate_xrp_vault_in_state(
            &mut no_preflight,
            sp(),
            valid_request(44),
            20,
        )
        .is_err());
        assert_no_xrp_absorb_mutation(&no_preflight);

        let mut wrong_caller = test_state_with_xrp_vault();
        preflight(&mut wrong_caller, 10);
        assert!(stability_pool_liquidate_xrp_vault_in_state(
            &mut wrong_caller,
            principal(0xee),
            valid_request(44),
            20,
        )
        .is_err());
        assert_no_xrp_absorb_mutation(&wrong_caller);

        // NOTE: an expired-but-present reservation is intentionally HONORED on the
        // post-burn submit (see xrp_sp_absorb_submit_honors_expired_preflight_after_burn);
        // only a wholly absent / wrong-caller / mismatched-burn reservation rejects.

        let mut mismatched = test_state_with_xrp_vault();
        preflight(&mut mismatched, 10);
        let mut req = valid_request(44);
        req.icusd_burned_e8s -= 1;
        assert!(
            stability_pool_liquidate_xrp_vault_in_state(&mut mismatched, sp(), req, 20).is_err()
        );
        assert_no_xrp_absorb_mutation(&mismatched);
    }

    #[test]
    fn xrp_sp_absorb_rejects_non_xrp_before_mutation() {
        let mut non_xrp = test_state_with_xrp_vault();
        non_xrp.sp_xrp_absorb_preflights.insert(
            1,
            crate::state::StoredXrpSpAbsorbPreflight {
                caller: sp(),
                vault_id: 1,
                icusd_burn_e8s: 100 * E8,
                total_to_seize_drops: 100_000_000,
                collateral_received_drops: 100_000_000,
                collateral_price_e8s: 1_000_000_000,
                expires_at_ns: 100,
            },
        );
        let mut non_xrp_req = valid_request(44);
        non_xrp_req.vault_id = 1;
        non_xrp_req.proof.vault_id_memo = 1;
        assert!(
            stability_pool_liquidate_xrp_vault_in_state(&mut non_xrp, sp(), non_xrp_req, 20)
                .is_err()
        );
        assert!(non_xrp.xrp_claims.is_empty());
    }

    #[test]
    fn xrp_sp_preflight_rejects_healthy_vault_before_burn() {
        let mut healthy = test_state_with_xrp_vault();
        healthy
            .vault_id_to_vaults
            .get_mut(&VAULT_ID)
            .unwrap()
            .collateral_amount = 1_000_000_000_000;
        assert!(stability_pool_preflight_xrp_absorb_in_state(
            &mut healthy,
            sp(),
            VAULT_ID,
            100 * E8,
            10
        )
        .is_err());
        assert!(healthy.xrp_claims.is_empty());
        assert!(healthy.sp_xrp_absorb_preflights.is_empty());
    }

    #[test]
    fn xrp_sp_absorb_validates_allocations_before_mutation() {
        let invalid_cases: Vec<XrpSpAbsorbRequest> = {
            let mut sum_mismatch = valid_request(44);
            sum_mismatch.allocations[0].drops -= 1;

            let mut empty_address = valid_request(44);
            empty_address.allocations[0].payout_address = "  ".to_string();

            let mut zero_drops = valid_request(44);
            zero_drops.allocations[0].drops = 0;
            zero_drops.allocations[1].drops = 100_000_000;

            let mut too_many = valid_request(44);
            too_many.allocations = (0..=MAX_XRP_SP_PAYOUT_ALLOCATIONS)
                .map(|i| XrpSpPayoutAllocation {
                    claimant: principal((i % 200) as u8),
                    payout_address: format!("r{i}"),
                    destination_tag: None,
                    drops: 1,
                })
                .collect();

            vec![
                XrpSpAbsorbRequest {
                    allocations: vec![],
                    ..valid_request(44)
                },
                sum_mismatch,
                empty_address,
                zero_drops,
                too_many,
            ]
        };

        for request in invalid_cases {
            let mut state = test_state_with_xrp_vault();
            preflight(&mut state, 10);
            assert!(
                stability_pool_liquidate_xrp_vault_in_state(&mut state, sp(), request, 20).is_err()
            );
            assert_no_xrp_absorb_mutation(&state);
        }
    }

    #[test]
    fn xrp_sp_absorb_uses_reserved_preflight_amount_for_write_down() {
        let mut state = test_state_with_xrp_vault();
        state.sp_xrp_absorb_preflights.insert(
            VAULT_ID,
            crate::state::StoredXrpSpAbsorbPreflight {
                caller: sp(),
                vault_id: VAULT_ID,
                icusd_burn_e8s: 100 * E8,
                total_to_seize_drops: 80_000_000,
                collateral_received_drops: 80_000_000,
                collateral_price_e8s: 50_000_000,
                expires_at_ns: 100,
            },
        );
        let mut request = valid_request(44);
        request.allocations[0].drops = 48_000_000;
        request.allocations[1].drops = 32_000_000;

        let result = stability_pool_liquidate_xrp_vault_in_state(&mut state, sp(), request, 20)
            .expect("absorb accepted");

        assert_eq!(result.collateral_received_drops, 80_000_000);
        let vault = state
            .vault_id_to_vaults
            .get(&VAULT_ID)
            .expect("non-drained vault remains for excess collateral");
        assert_eq!(vault.borrowed_icusd_amount, ICUSD::new(0));
        assert_eq!(vault.collateral_amount, 20_000_000);
        assert_eq!(state.xrp_claims.get(&0).unwrap().drops, 48_000_000);
        assert_eq!(state.xrp_claims.get(&1).unwrap().drops, 32_000_000);
    }

    #[test]
    fn xrp_sp_partial_absorb_conserves_gross_claims_and_residual_recovery_cr() {
        let mut state = test_state_with_xrp_vault();
        let xrp = xrp_collateral_principal();
        state.collateral_configs.get_mut(&xrp).unwrap().last_price = Some(1.30);
        state.liquidation_protocol_share = Ratio::new(dec!(0.03));
        state
            .vault_id_to_vaults
            .get_mut(&VAULT_ID)
            .unwrap()
            .accrued_interest = ICUSD::new(10 * E8);
        let before = state.vault_id_to_vaults[&VAULT_ID].clone();
        let repay = state.native_xrp_recovery_repay_amount(&before);
        assert!(repay > ICUSD::new(0) && repay < before.borrowed_icusd_amount);
        let quote = stability_pool_preflight_xrp_absorb_in_state(
            &mut state,
            sp(),
            VAULT_ID,
            repay.to_u64(),
            10,
        )
        .expect("partial recovery quote is admitted");
        let depositor_drops = quote.collateral_received_drops;
        let gross_seized = state.sp_xrp_absorb_preflights[&VAULT_ID].total_to_seize_drops;
        let mut request = valid_request(45);
        request.icusd_burned_e8s = repay.to_u64();
        request.allocations = vec![XrpSpPayoutAllocation {
            claimant: depositor_a(),
            payout_address: "rA".into(),
            destination_tag: Some(7),
            drops: depositor_drops,
        }];

        let result = stability_pool_liquidate_xrp_vault_in_state(&mut state, sp(), request, 20)
            .expect("partial burn settles against the pinned quote");
        let after = &state.vault_id_to_vaults[&VAULT_ID];
        assert_eq!(after.borrowed_icusd_amount, before.borrowed_icusd_amount - repay);
        assert!(after.borrowed_icusd_amount > ICUSD::new(0));
        let interest_applied = crate::numeric::checked_proportional_amount(
            repay.to_u64(),
            before.borrowed_icusd_amount.to_u64(),
            before.accrued_interest.to_u64(),
        )
        .expect("proportional interest is representable");
        assert_eq!(
            after.accrued_interest,
            ICUSD::new(before.accrued_interest.to_u64() - interest_applied)
        );
        assert_eq!(after.collateral_amount + gross_seized, before.collateral_amount);
        let all_claims = state
            .xrp_claims
            .values()
            .filter(|claim| {
                claim.custody_owner == before.owner && claim.custody_nonce == VAULT_ID
            })
            .map(|claim| claim.drops)
            .sum::<u64>();
        assert_eq!(all_claims, gross_seized);
        assert_eq!(result.collateral_received_drops, quote.collateral_received_drops);
        assert!(compute_collateral_ratio(after, UsdIcp::from(Decimal::from_f64(1.30).unwrap()), &state)
            >= state.get_recovery_cr_for(&xrp));
    }

    #[test]
    fn xrp_sp_absorb_routes_protocol_cut_to_developer_claim() {
        // total_to_seize (gross) > collateral_received (net) => a 3M-drop protocol cut.
        let mut state = test_state_with_xrp_vault();
        state.sp_xrp_absorb_preflights.insert(
            VAULT_ID,
            crate::state::StoredXrpSpAbsorbPreflight {
                caller: sp(),
                vault_id: VAULT_ID,
                icusd_burn_e8s: 100 * E8,
                total_to_seize_drops: 100_000_000,
                collateral_received_drops: 97_000_000,
                collateral_price_e8s: 50_000_000,
                expires_at_ns: 100,
            },
        );
        let mut request = valid_request(44);
        request.allocations[0].drops = 57_000_000;
        request.allocations[1].drops = 40_000_000; // depositor sum = 97_000_000 (net)

        let result = stability_pool_liquidate_xrp_vault_in_state(&mut state, sp(), request, 20)
            .expect("absorb accepted");

        // Depositor payout claims cover only the NET amount.
        assert_eq!(result.collateral_received_drops, 97_000_000);
        assert_eq!(result.payout_claims.len(), 2);
        let depositor_total: u64 = result.payout_claims.iter().map(|c| c.drops).sum();
        assert_eq!(depositor_total, 97_000_000);

        // The 3M-drop protocol cut is routed to a developer-settleable claim.
        let developer = principal(0xdd);
        let dev_total: u64 = state
            .xrp_claims
            .values()
            .filter(|c| c.claimant == developer)
            .map(|c| c.drops)
            .sum();
        assert_eq!(
            dev_total, 3_000_000,
            "protocol cut must route to a developer claim"
        );

        // Conservation: every drop debited from the vault is covered by a claim.
        let claimed_total: u64 = state.xrp_claims.values().map(|c| c.drops).sum();
        assert_eq!(
            claimed_total, 100_000_000,
            "sum of all XrpClaims must equal the gross collateral seized"
        );
        assert!(state.vault_id_to_vaults.get(&VAULT_ID).is_none());
    }

    #[test]
    fn xrp_sp_absorb_submit_honors_expired_preflight_after_burn() {
        // The SP burns icUSD before submitting. If the backend is unreachable past the
        // preflight TTL, the persisted reservation must still finalize the absorb
        // rather than stranding the burned icUSD forever (review blocker B-2).
        let mut state = test_state_with_xrp_vault();
        let pf =
            stability_pool_preflight_xrp_absorb_in_state(&mut state, sp(), VAULT_ID, 100 * E8, 10)
                .expect("preflight reservation");

        let result = stability_pool_liquidate_xrp_vault_in_state(
            &mut state,
            sp(),
            valid_request(44),
            pf.expires_at_ns + 1,
        )
        .expect("expired-but-present reservation is honored post-burn");

        assert_eq!(result.collateral_received_drops, 100_000_000);
        assert_eq!(state.xrp_claims.get(&0).unwrap().drops, 60_000_000);
        assert_eq!(state.xrp_claims.get(&1).unwrap().drops, 40_000_000);
        assert!(state.sp_xrp_absorb_preflights.get(&VAULT_ID).is_none());
    }

    #[test]
    fn xrp_sp_absorb_rejects_when_vault_collateral_below_reserved_seizure() {
        // If the vault's collateral fell below the reserved gross seizure since the
        // preflight (now possible because an expired reservation is honored), the
        // submit must abort BEFORE minting any claim, to preserve conservation.
        let mut state = test_state_with_xrp_vault();
        state.sp_xrp_absorb_preflights.insert(
            VAULT_ID,
            crate::state::StoredXrpSpAbsorbPreflight {
                caller: sp(),
                vault_id: VAULT_ID,
                icusd_burn_e8s: 100 * E8,
                total_to_seize_drops: 100_000_000,
                collateral_received_drops: 100_000_000,
                collateral_price_e8s: 50_000_000,
                expires_at_ns: 100,
            },
        );
        // Vault shrank below the reserved seizure since the preflight.
        state
            .vault_id_to_vaults
            .get_mut(&VAULT_ID)
            .unwrap()
            .collateral_amount = 60_000_000;

        assert!(stability_pool_liquidate_xrp_vault_in_state(
            &mut state,
            sp(),
            valid_request(44),
            20
        )
        .is_err());
        assert!(state.xrp_claims.is_empty());
        assert_eq!(state.next_xrp_claim_id, 0);
        assert!(state.sp_xrp_absorb_results_by_proof.is_empty());
        let vault = state.vault_id_to_vaults.get(&VAULT_ID).unwrap();
        assert_eq!(vault.collateral_amount, 60_000_000);
        assert_eq!(vault.borrowed_icusd_amount, ICUSD::new(100 * E8));
    }

    #[test]
    fn xrp_sp_absorb_rejects_when_vault_debt_below_reserved_burn() {
        // Now that an expired reservation is honored on submit, a manual partial
        // liquidation can reduce the vault's debt below the reserved burn during the
        // window. The submit must abort BEFORE mutation rather than over-burning icUSD
        // (the silent `.min(borrowed)` would otherwise clear less debt than was burned).
        let mut state = test_state_with_xrp_vault();
        state.sp_xrp_absorb_preflights.insert(
            VAULT_ID,
            crate::state::StoredXrpSpAbsorbPreflight {
                caller: sp(),
                vault_id: VAULT_ID,
                icusd_burn_e8s: 100 * E8,
                total_to_seize_drops: 100_000_000,
                collateral_received_drops: 100_000_000,
                collateral_price_e8s: 50_000_000,
                expires_at_ns: 100,
            },
        );
        // Debt shrank below the reserved burn (collateral still ample for the seizure).
        state
            .vault_id_to_vaults
            .get_mut(&VAULT_ID)
            .unwrap()
            .borrowed_icusd_amount = ICUSD::new(50 * E8);

        assert!(stability_pool_liquidate_xrp_vault_in_state(
            &mut state,
            sp(),
            valid_request(44),
            20
        )
        .is_err());
        assert!(state.xrp_claims.is_empty());
        assert_eq!(state.next_xrp_claim_id, 0);
        assert!(state.sp_xrp_absorb_results_by_proof.is_empty());
        let vault = state.vault_id_to_vaults.get(&VAULT_ID).unwrap();
        assert_eq!(vault.borrowed_icusd_amount, ICUSD::new(50 * E8));
        assert_eq!(vault.collateral_amount, 100_000_000);
    }

    #[test]
    fn xrp_sp_absorb_partial_burn_below_debt_is_allowed() {
        // A pool-limited PARTIAL absorb (burn < live debt) must still succeed: the
        // debt guard is directional (abort only when debt fell BELOW the burn), so it
        // does not reject legitimate partial liquidations.
        let mut state = test_state_with_xrp_vault();
        state
            .vault_id_to_vaults
            .get_mut(&VAULT_ID)
            .unwrap()
            .collateral_amount = 1_000_000_000_000;
        state.sp_xrp_absorb_preflights.insert(
            VAULT_ID,
            crate::state::StoredXrpSpAbsorbPreflight {
                caller: sp(),
                vault_id: VAULT_ID,
                icusd_burn_e8s: 40 * E8, // burning less than the 100-icUSD debt
                total_to_seize_drops: 80_000_000,
                collateral_received_drops: 80_000_000,
                collateral_price_e8s: 50_000_000,
                expires_at_ns: 100,
            },
        );
        let mut request = valid_request(44);
        request.icusd_burned_e8s = 40 * E8;
        request.allocations[0].drops = 50_000_000;
        request.allocations[1].drops = 30_000_000; // sum = 80_000_000

        let result = stability_pool_liquidate_xrp_vault_in_state(&mut state, sp(), request, 20)
            .expect("partial absorb (burn < debt) accepted");
        assert_eq!(result.liquidated_debt_e8s, 40 * E8);
        let vault = state.vault_id_to_vaults.get(&VAULT_ID).unwrap();
        assert_eq!(vault.borrowed_icusd_amount, ICUSD::new(60 * E8)); // 100 - 40
    }

    #[test]
    fn xrp_sp_absorb_replay_does_not_remint_developer_claim() {
        // Replaying an accepted absorb that minted a developer protocol-cut claim must
        // return the cached result and re-mint nothing (idempotency on the dev claim).
        let mut state = test_state_with_xrp_vault();
        state.sp_xrp_absorb_preflights.insert(
            VAULT_ID,
            crate::state::StoredXrpSpAbsorbPreflight {
                caller: sp(),
                vault_id: VAULT_ID,
                icusd_burn_e8s: 100 * E8,
                total_to_seize_drops: 100_000_000,
                collateral_received_drops: 97_000_000,
                collateral_price_e8s: 50_000_000,
                expires_at_ns: 100,
            },
        );
        let mut req1 = valid_request(44);
        req1.allocations[0].drops = 57_000_000;
        req1.allocations[1].drops = 40_000_000;
        let mut req2 = valid_request(44);
        req2.allocations[0].drops = 57_000_000;
        req2.allocations[1].drops = 40_000_000;

        let first = stability_pool_liquidate_xrp_vault_in_state(&mut state, sp(), req1, 20)
            .expect("absorb accepted");
        // 2 depositor claims + 1 developer claim.
        assert_eq!(state.xrp_claims.len(), 3);
        assert_eq!(state.next_xrp_claim_id, 3);
        let claims_after_first = state.xrp_claims.clone();

        let replay = stability_pool_liquidate_xrp_vault_in_state(&mut state, sp(), req2, 999)
            .expect("exact replay returns cached result");
        assert_eq!(replay, first);
        assert_eq!(state.xrp_claims, claims_after_first);
        assert_eq!(
            state.xrp_claims.len(),
            3,
            "replay must not re-mint the dev claim"
        );
        assert_eq!(state.next_xrp_claim_id, 3);
    }

    #[test]
    fn xrp_sp_absorb_submit_honors_reserved_preflight_after_vault_recovers() {
        let mut state = test_state_with_xrp_vault();
        preflight(&mut state, 10);
        state
            .vault_id_to_vaults
            .get_mut(&VAULT_ID)
            .unwrap()
            .collateral_amount = 1_000_000_000_000;

        let result =
            stability_pool_liquidate_xrp_vault_in_state(&mut state, sp(), valid_request(44), 20)
                .expect("post-burn submit consumes reservation");

        assert_eq!(result.collateral_received_drops, 100_000_000);
        let vault = state
            .vault_id_to_vaults
            .get(&VAULT_ID)
            .expect("recovered vault remains with excess collateral");
        assert_eq!(vault.borrowed_icusd_amount, ICUSD::new(0));
        assert_eq!(vault.collateral_amount, 999_900_000_000);
        assert_eq!(state.xrp_claims.get(&0).unwrap().drops, 60_000_000);
        assert_eq!(state.xrp_claims.get(&1).unwrap().drops, 40_000_000);
        assert!(state.sp_xrp_absorb_preflights.get(&VAULT_ID).is_none());
    }

    #[test]
    fn xrp_sp_absorb_writes_down_claims_and_exact_replay_returns_same_claim_ids() {
        let mut state = test_state_with_xrp_vault();
        preflight(&mut state, 10);

        let result =
            stability_pool_liquidate_xrp_vault_in_state(&mut state, sp(), valid_request(44), 20)
                .expect("absorb accepted");
        assert!(result.success);
        assert_eq!(result.vault_id, VAULT_ID);
        assert_eq!(result.liquidated_debt_e8s, 100 * E8);
        assert_eq!(result.collateral_received_drops, 100_000_000);
        assert_eq!(result.payout_claims.len(), 2);
        assert_eq!(result.payout_claims[0].claimant, depositor_a());
        assert_eq!(result.payout_claims[0].claim_id, 0);
        assert_eq!(result.payout_claims[1].claimant, depositor_b());
        assert_eq!(result.payout_claims[1].claim_id, 1);
        assert_eq!(state.next_xrp_claim_id, 2);
        assert!(state.vault_id_to_vaults.get(&VAULT_ID).is_none());
        assert!(state.sp_xrp_absorb_preflights.get(&VAULT_ID).is_none());
        assert!(state
            .sp_xrp_absorb_results_by_proof
            .contains_key(&(SpProofLedger::IcusdBurn, 44,)));
        assert_eq!(state.xrp_claims.get(&0).unwrap().claimant, depositor_a());
        assert_eq!(state.xrp_claims.get(&1).unwrap().claimant, depositor_b());

        let replay =
            stability_pool_liquidate_xrp_vault_in_state(&mut state, sp(), valid_request(44), 999)
                .expect("exact replay returns cached result");
        assert_eq!(replay, result);
        assert_eq!(state.next_xrp_claim_id, 2);
        assert_eq!(state.xrp_claims.len(), 2);
    }

    #[test]
    fn xrp_sp_absorb_conflicting_replay_rejects_without_mutation() {
        let mut state = test_state_with_xrp_vault();
        preflight(&mut state, 10);
        let result =
            stability_pool_liquidate_xrp_vault_in_state(&mut state, sp(), valid_request(44), 20)
                .unwrap();
        let claims_before = state.xrp_claims.clone();
        let next_before = state.next_xrp_claim_id;
        let results_before = state.sp_xrp_absorb_results_by_proof.clone();

        let mut conflicting = valid_request(44);
        conflicting.allocations[0].payout_address = "rDifferent".to_string();
        assert!(
            stability_pool_liquidate_xrp_vault_in_state(&mut state, sp(), conflicting, 30).is_err()
        );
        assert_eq!(state.xrp_claims, claims_before);
        assert_eq!(state.next_xrp_claim_id, next_before);
        assert_eq!(state.sp_xrp_absorb_results_by_proof, results_before);
        assert_eq!(
            state
                .sp_xrp_absorb_results_by_proof
                .get(&(SpProofLedger::IcusdBurn, 44))
                .unwrap()
                .result,
            result,
        );
    }

    fn stored_result_for(block_index: u64) -> StoredXrpSpAbsorbResult {
        StoredXrpSpAbsorbResult {
            caller: sp(),
            vault_id: block_index,
            icusd_burned_e8s: 100 * E8,
            proof_ledger: SpProofLedger::IcusdBurn,
            proof_block_index: block_index,
            allocation_fingerprint: vec![block_index as u8; 32],
            result: crate::XrpSpAbsorbResult {
                success: true,
                vault_id: block_index,
                liquidated_debt_e8s: 100 * E8,
                collateral_received_drops: 100_000_000,
                payout_claims: vec![],
                block_index,
                collateral_price_e8s: 50_000_000,
            },
            accepted_at_ns: block_index,
        }
    }

    #[test]
    fn xrp_sp_absorb_result_cache_keeps_just_accepted_proof() {
        let mut state = State::default();
        for block_index in 1..=(MAX_SP_XRP_ABSORB_RESULTS_BY_PROOF as u64) {
            record_sp_xrp_absorb_result_bounded(
                &mut state,
                (SpProofLedger::IcusdBurn, block_index),
                stored_result_for(block_index),
            );
        }

        record_sp_xrp_absorb_result_bounded(
            &mut state,
            (SpProofLedger::IcusdBurn, 0),
            stored_result_for(0),
        );

        assert_eq!(
            state.sp_xrp_absorb_results_by_proof.len(),
            MAX_SP_XRP_ABSORB_RESULTS_BY_PROOF,
        );
        assert!(
            state
                .sp_xrp_absorb_results_by_proof
                .contains_key(&(SpProofLedger::IcusdBurn, 0)),
            "the just-accepted proof must remain replayable",
        );
        assert!(!state
            .sp_xrp_absorb_results_by_proof
            .contains_key(&(SpProofLedger::IcusdBurn, 1)));
    }
}

#[cfg(test)]
mod redemption_ranking_completeness_tests {
    use super::{
        max_input_matching, redemption_price_timestamp_is_fresh, redemption_ranking_is_complete,
        simulated_collateral_total_raw, REDEMPTION_PRICE_MAX_AGE_NS,
    };
    use candid::Principal;

    #[test]
    fn missing_competitor_price_cannot_look_like_a_complete_rank() {
        let icp = Principal::from_slice(&[1]);
        let xaut = Principal::from_slice(&[2]);

        assert!(!redemption_ranking_is_complete(
            &[icp, xaut],
            &[icp],
            false,
            64,
        ));
        assert!(redemption_ranking_is_complete(
            &[icp, xaut],
            &[icp, xaut],
            true,
            64,
        ));
    }

    #[test]
    fn redemption_candidate_limit_accepts_64_and_rejects_65() {
        let candidates: Vec<_> = (0..65).map(|i| Principal::from_slice(&[i])).collect();
        let first_64: Vec<_> = candidates.iter().take(64).copied().collect();
        assert!(redemption_ranking_is_complete(
            &first_64, &first_64, true, 64,
        ));
        assert!(!redemption_ranking_is_complete(
            &candidates,
            &candidates,
            true,
            64,
        ));
    }

    #[test]
    fn redemption_capacity_search_covers_low_rmr_and_checks_next_unit() {
        // 50% redemption fee and 1% RMR yield 0.5% effective debt reduction.
        // A 100-unit debt therefore supports 20,000 input units, far beyond
        // the old arbitrary 100x search ceiling.
        let capacity = max_input_matching(u64::MAX, |input| {
            input / 200 + u64::from(input % 200 != 0) <= 100
        });
        assert_eq!(capacity, 20_000);
        assert!(capacity / 200 <= 100);
        assert!((capacity + 1) / 200 + u64::from((capacity + 1) % 200 != 0) > 100);
    }

    #[test]
    fn redemption_payout_rejects_native_sum_above_u64() {
        let large = 10_000_000_000_000_000_000u64;
        let simulated = vec![
            crate::event::VaultRedemption {
                vault_id: 1,
                icusd_redeemed_e8s: 1,
                collateral_seized: large,
            },
            crate::event::VaultRedemption {
                vault_id: 2,
                icusd_redeemed_e8s: 1,
                collateral_seized: large,
            },
        ];
        assert!(simulated_collateral_total_raw(&simulated).is_none());

        let representable = vec![crate::event::VaultRedemption {
            vault_id: 1,
            icusd_redeemed_e8s: 1,
            collateral_seized: u64::MAX,
        }];
        assert_eq!(
            simulated_collateral_total_raw(&representable),
            Some(u64::MAX)
        );
    }

    #[test]
    fn redemption_price_freshness_rejects_future_timestamps() {
        let now = 1_000_000_000_000;
        assert!(redemption_price_timestamp_is_fresh(
            now - REDEMPTION_PRICE_MAX_AGE_NS,
            now
        ));
        assert!(!redemption_price_timestamp_is_fresh(now + 1, now));
        assert!(!redemption_price_timestamp_is_fresh(
            now - REDEMPTION_PRICE_MAX_AGE_NS - 1,
            now
        ));
    }
}

#[cfg(test)]
mod redemption_await_boundary_tests {
    use super::{
        build_redemption_queue_and_quote, cached_redemption_offer_is_fresh,
        current_fresh_legacy_reserve_run_for_snapshot, current_legacy_reserve_run_for_snapshot,
        legacy_redemption_run_for_request, legacy_reserve_spillover_run,
        persist_rejected_redemption_refund, prepared_offer_from_current_state,
        redemption_offer_price_refresh_snapshot, redemption_ranking_is_fresh,
        redemption_raw_refund, redemption_run_snapshot_error, redemption_tail_raw_refund,
        refresh_stale_redemption_candidates_for_offer_with, reserve_post_settlement_raw_refund,
        reserve_spillover_raw_refund_budget, reserve_spillover_snapshot_mismatch_refund,
        stale_redemption_candidate_types, RedemptionOfferRefreshGateState, RedemptionRunSnapshot,
        Vault, REDEMPTION_OFFER_REFRESH_COOLDOWN_NS, REDEMPTION_OFFER_REFRESH_LEASE_NS,
        REDEMPTION_PRICE_MAX_AGE_NS,
    };
    use crate::numeric::{Ratio, ICUSD};
    use crate::state::State;
    use candid::Principal;
    use rust_decimal::prelude::ToPrimitive;
    use rust_decimal::Decimal;
    use rust_decimal_macros::dec;

    const E8: u64 = 100_000_000;

    fn principal(byte: u8) -> Principal {
        Principal::from_slice(&[byte; 29])
    }

    fn redemption_state(xaut_collateral_raw: u64) -> (State, Principal, Principal) {
        let icp = principal(0x11);
        let xaut = principal(0x22);
        let mut state = State::from(crate::InitArg {
            xrc_principal: Principal::anonymous(),
            icusd_ledger_principal: principal(0x33),
            icp_ledger_principal: icp,
            fee_e8s: 0,
            developer_principal: principal(0x44),
            treasury_principal: None,
            stability_pool_principal: None,
            ckusdt_ledger_principal: None,
            ckusdc_ledger_principal: None,
        });
        state.min_icusd_amount = ICUSD::new(0);

        let mut icp_config = state.collateral_configs.get(&icp).unwrap().clone();
        icp_config.last_price = Some(1.0);
        icp_config.last_price_timestamp = Some(1);
        icp_config.borrow_threshold_ratio = Ratio::from(dec!(1.50));
        icp_config.liquidation_ratio = Ratio::from(dec!(1.33));
        icp_config.symbol = Some("ICP".to_string());
        state.collateral_configs.insert(icp, icp_config.clone());

        let mut xaut_config = icp_config;
        xaut_config.ledger_canister_id = xaut;
        xaut_config.borrow_threshold_ratio = Ratio::from(dec!(1.18));
        xaut_config.liquidation_ratio = Ratio::from(dec!(1.12));
        xaut_config.symbol = Some("ckXAUT".to_string());
        state.collateral_configs.insert(xaut, xaut_config);

        state.open_vault(Vault {
            owner: principal(0x55),
            vault_id: 1,
            borrowed_icusd_amount: ICUSD::new(E8),
            collateral_amount: 150_000_000,
            collateral_type: icp,
            last_accrual_time: 0,
            accrued_interest: ICUSD::new(0),
            bot_processing: false,
        });
        state.open_vault(Vault {
            owner: principal(0x66),
            vault_id: 2,
            borrowed_icusd_amount: ICUSD::new(E8),
            collateral_amount: xaut_collateral_raw,
            collateral_type: xaut,
            last_accrual_time: 0,
            accrued_interest: ICUSD::new(0),
            bot_processing: false,
        });
        (state, icp, xaut)
    }

    fn stale_lst_only_redemption_state() -> (State, Principal, Principal) {
        let (mut state, icp, lst) = redemption_state(120_000_000);
        state
            .vault_id_to_vaults
            .get_mut(&1)
            .unwrap()
            .borrowed_icusd_amount = ICUSD::new(0);
        state.set_icp_rate(crate::numeric::UsdIcp::from(dec!(1)), Some(1));
        let mut config = state.collateral_configs.get(&lst).unwrap().clone();
        config.price_source = crate::state::PriceSource::LstWrapped {
            base_asset: "ICP".to_string(),
            base_asset_class: crate::state::XrcAssetClass::Cryptocurrency,
            quote_asset: "USD".to_string(),
            quote_asset_class: crate::state::XrcAssetClass::FiatCurrency,
            rate_canister_id: principal(0x77),
            rate_method: "get_info".to_string(),
            haircut: 0.0,
        };
        config.last_price_timestamp = Some(1);
        state.collateral_configs.insert(lst, config);
        (state, icp, lst)
    }

    fn vault_balances(state: &State) -> Vec<(u64, u64, u64)> {
        state
            .vault_id_to_vaults
            .values()
            .map(|vault| {
                (
                    vault.vault_id,
                    vault.borrowed_icusd_amount.to_u64(),
                    vault.collateral_amount,
                )
            })
            .collect()
    }

    #[test]
    fn legacy_icp_request_rejects_non_icp_first_run_before_any_accounting_change() {
        let (state, icp, xaut) = redemption_state(120_000_000);
        let first = state.redemption_runs().into_iter().next().unwrap();
        assert_eq!(first.collateral_type, xaut);
        let before_balances = vault_balances(&state);
        let before_pending_refunds = state.pending_refunds.len();
        let before_pending_payouts = state.pending_redemption_transfer.len();
        let before_base_rate = state.collateral_configs[&xaut].current_base_rate;

        let error = legacy_redemption_run_for_request(&state, icp).unwrap_err();
        let crate::ProtocolError::GenericError(message) = error else {
            panic!("expected a pre-pull requested-asset rejection");
        };
        assert!(message.contains("ckXAUT") && message.contains("ICP"));
        assert!(message.contains("review a new quote"));
        assert_eq!(vault_balances(&state), before_balances);
        assert_eq!(state.pending_refunds.len(), before_pending_refunds);
        assert_eq!(
            state.pending_redemption_transfer.len(),
            before_pending_payouts
        );
        assert_eq!(
            state.collateral_configs[&xaut].current_base_rate,
            before_base_rate
        );

        assert_eq!(
            legacy_redemption_run_for_request(&state, xaut)
                .unwrap()
                .collateral_type,
            xaut,
            "matching the global first asset remains allowed"
        );
    }

    #[test]
    fn direct_post_pull_guard_rejects_same_asset_price_and_order_changes() {
        let (mut state, icp, xaut) = redemption_state(0);
        state
            .vault_id_to_vaults
            .get_mut(&2)
            .unwrap()
            .borrowed_icusd_amount = ICUSD::new(0);
        let first = state.redemption_runs().into_iter().next().unwrap();
        assert_eq!(first.collateral_type, icp);
        let expected = RedemptionRunSnapshot::capture(&first);
        let before = vault_balances(&state);

        state.collateral_configs.get_mut(&icp).unwrap().last_price = Some(1.01);
        let changed_price = state.redemption_runs().into_iter().next().unwrap();
        assert_eq!(changed_price.collateral_type, icp);
        assert!(redemption_run_snapshot_error(&expected, &changed_price).is_some());
        assert_eq!(vault_balances(&state), before);

        // Restore the price, add a second same-asset vault, and change its
        // health so the ordered IDs reverse while the selected token stays ICP.
        state.collateral_configs.get_mut(&icp).unwrap().last_price = Some(1.0);
        state.open_vault(Vault {
            owner: principal(0x77),
            vault_id: 3,
            borrowed_icusd_amount: ICUSD::new(E8),
            collateral_amount: 148_000_000,
            collateral_type: icp,
            last_accrual_time: 0,
            accrued_interest: ICUSD::new(0),
            bot_processing: false,
        });
        let before_order = state.redemption_runs().into_iter().next().unwrap();
        let order_snapshot = RedemptionRunSnapshot::capture(&before_order);
        state
            .vault_id_to_vaults
            .get_mut(&1)
            .unwrap()
            .collateral_amount = 147_000_000;
        state
            .vault_id_to_vaults
            .get_mut(&3)
            .unwrap()
            .collateral_amount = 151_000_000;
        let reordered = state.redemption_runs().into_iter().next().unwrap();
        assert_eq!(reordered.collateral_type, icp);
        assert_ne!(reordered.vault_ids, before_order.vault_ids);
        assert!(redemption_run_snapshot_error(&order_snapshot, &reordered).is_some());
    }

    #[test]
    fn reserve_spillover_is_icp_only_but_stable_only_remains_available() {
        let (state, icp, xaut) = redemption_state(120_000_000);
        assert_eq!(state.redemption_runs()[0].collateral_type, xaut);
        assert_eq!(legacy_reserve_spillover_run(&state, 0).unwrap(), None);
        assert!(legacy_reserve_spillover_run(&state, 1).is_err());

        let (mut state, icp, xaut) = redemption_state(145_000_000);
        let icp_run = legacy_reserve_spillover_run(&state, 1).unwrap().unwrap();
        assert_eq!(icp_run.collateral_type, icp);
        let snapshot = RedemptionRunSnapshot::capture(&icp_run);
        let before = vault_balances(&state);

        // Simulate a post-stable-settlement oracle update that moves ICP behind
        // ckXAUT. The synchronous final gate must decline the native event and
        // return the entire unconsumed spillover tail for refund.
        state.collateral_configs.get_mut(&icp).unwrap().last_price = Some(2.0);
        let new_first = state.redemption_runs().into_iter().next().unwrap();
        assert_eq!(new_first.collateral_type, xaut);
        assert!(current_legacy_reserve_run_for_snapshot(&state, &snapshot).is_none());
        let rmr = Ratio::from(dec!(0.9));
        assert_eq!(
            reserve_spillover_snapshot_mismatch_refund(700, rmr, 777),
            777
        );
        assert_eq!(vault_balances(&state), before);
        assert!(state.pending_redemption_transfer.is_empty());
    }

    #[test]
    fn reserve_final_gate_rejects_unchanged_but_stale_global_price_snapshot() {
        let (mut state, icp, xaut) = redemption_state(145_000_000);
        let first = state.redemption_runs().into_iter().next().unwrap();
        assert_eq!(first.collateral_type, icp);
        let snapshot = RedemptionRunSnapshot::capture(&first);
        let boundary_now = 1 + REDEMPTION_PRICE_MAX_AGE_NS;
        assert!(redemption_ranking_is_fresh(
            &state,
            &state.redemption_runs(),
            boundary_now
        ));
        assert!(
            current_fresh_legacy_reserve_run_for_snapshot(&state, &snapshot, boundary_now)
                .is_some()
        );

        // Both prices and the selected IDs remain identical, but the stable
        // transfer crossed the ten-minute cache-age limit before seizure.
        let stale_now = boundary_now + 1;
        let unchanged_first = state.redemption_runs().into_iter().next().unwrap();
        assert!(snapshot.matches(&unchanged_first));
        assert!(current_legacy_reserve_run_for_snapshot(&state, &snapshot).is_some());
        assert!(!redemption_ranking_is_fresh(
            &state,
            &state.redemption_runs(),
            stale_now
        ));
        assert!(
            current_fresh_legacy_reserve_run_for_snapshot(&state, &snapshot, stale_now).is_none()
        );

        // A future competitor timestamp also makes the complete ordering
        // unavailable, even though the selected ICP quote itself is unchanged.
        state
            .collateral_configs
            .get_mut(&xaut)
            .unwrap()
            .last_price_timestamp = Some(stale_now + 1);
        assert!(!redemption_ranking_is_fresh(
            &state,
            &state.redemption_runs(),
            stale_now
        ));
    }

    #[test]
    fn reserve_partial_spillover_refund_conserves_raw_input_through_rmr_and_fees() {
        let (mut state, icp, _xaut) = redemption_state(0);
        state
            .vault_id_to_vaults
            .get_mut(&2)
            .unwrap()
            .borrowed_icusd_amount = ICUSD::new(0);
        state
            .vault_id_to_vaults
            .get_mut(&1)
            .unwrap()
            .borrowed_icusd_amount = ICUSD::new(40_095_000);
        state.rmr_floor = Ratio::from(dec!(0.9));
        state.total_collateral_ratio = state.rmr_floor_cr;
        state.reserve_redemption_fee = Ratio::from(dec!(0.1));
        let mut config = state.collateral_configs.get(&icp).unwrap().clone();
        config.redemption_fee_floor = Ratio::from(dec!(0.01));
        config.redemption_fee_ceiling = Ratio::from(dec!(0.01));
        state.collateral_configs.insert(icp, config);

        let input_e8s = 100_000_000u64;
        let rmr = state.get_redemption_margin_ratio();
        assert_eq!(rmr, Ratio::from(dec!(0.9)));
        let reserve_fee = ICUSD::from(input_e8s) * state.reserve_redemption_fee;
        assert_eq!(reserve_fee.to_u64(), 10_000_000);
        let net_after_reserve_fee = ICUSD::from(input_e8s) - reserve_fee;
        let total_effective = net_after_reserve_fee * rmr;
        let available_for_user = 405_000;
        let stable_effective_e8s = available_for_user * 100;
        let spillover_e8s = total_effective.to_u64() - stable_effective_e8s;
        assert_eq!(spillover_e8s, 40_500_000);
        let raw_budget = reserve_spillover_raw_refund_budget(
            net_after_reserve_fee.to_u64(),
            available_for_user,
            rmr,
        );
        assert_eq!(raw_budget, 45_000_000);

        // The fixture config pins both fee bounds to 1%, avoiding the dynamic
        // fee helper's canister-clock read in this host-side unit test.
        let base_fee = Ratio::from(dec!(0.01));
        assert_eq!(base_fee, Ratio::from(dec!(0.01)));
        let vault_fee = ICUSD::from(spillover_e8s) * base_fee;
        assert_eq!(vault_fee.to_u64(), 405_000);
        let effective_spillover = ICUSD::from(spillover_e8s) - vault_fee;
        let run = state.redemption_runs().into_iter().next().unwrap();
        assert_eq!(run.collateral_type, icp);
        let mut persisted_events = Vec::new();
        let outcome = crate::event::record_redemption_on_vault_run_at(
            &mut state,
            principal(0x99),
            effective_spillover,
            vault_fee,
            crate::numeric::UsdIcp::from(dec!(1)),
            700,
            icp,
            &run.vault_ids,
            None,
            1_000_000_000_000,
            &mut persisted_events,
        )
        .unwrap();
        assert_eq!(outcome.consumed.to_u64(), 40_095_000);
        assert_eq!(outcome.margin.to_u64(), 40_095_000);
        assert_eq!(
            state.vault_id_to_vaults[&1].borrowed_icusd_amount.to_u64(),
            0,
            "the selected-run execution really retires the fixture vault debt"
        );
        let consumed = outcome.consumed;
        let [crate::event::Event::RedemptionOnVaults {
            vault_redemptions: Some(redemptions),
            payout_collateral_raw: Some(payout_raw),
            ..
        }] = persisted_events.as_slice()
        else {
            panic!("the checked recorder should persist one pinned redemption event");
        };
        assert_eq!(*payout_raw, 40_095_000);
        assert_eq!(
            redemptions
                .iter()
                .map(|redemption| redemption.icusd_redeemed_e8s)
                .sum::<u64>(),
            consumed.to_u64()
        );
        let pending = state.pending_redemption_transfer.get(&700).unwrap();
        assert_eq!(pending.margin.to_u64(), *payout_raw);
        assert_eq!(pending.collateral_type, icp);

        let refund_raw = reserve_post_settlement_raw_refund(
            net_after_reserve_fee.to_u64(),
            available_for_user,
            vault_fee.to_u64(),
            consumed.to_u64(),
            rmr,
        );
        assert_eq!(refund_raw, 0);
        // Independent oracle: stable payout plus committed native fee/debt is
        // 81,000,000 effective e8s; / .9 consumes the full 90,000,000 raw
        // post-reserve-fee budget exactly once.
        let raw_native_leg = (rust_decimal::Decimal::from(vault_fee.to_u64() + consumed.to_u64())
            / rmr.0)
            .to_u64()
            .unwrap();
        assert_eq!(raw_native_leg, 45_000_000);
        let stable_raw_leg = (Decimal::from(available_for_user * 100) / rmr.0)
            .ceil()
            .to_u64()
            .unwrap();
        assert_eq!(stable_raw_leg, 45_000_000);
        assert_eq!(
            reserve_fee.to_u64() + refund_raw + raw_native_leg + stable_raw_leg,
            input_e8s,
            "reserve fee, settled stable leg, successful native fee/debt reduction, and raw refund conserve pulled icUSD"
        );

        // The cap also excludes the raw equivalent of the stable payout.
        let stable_raw_budget = reserve_spillover_raw_refund_budget(90_000_000, 405_000, rmr);
        assert_eq!(stable_raw_budget, 45_000_000);
        assert_eq!(
            redemption_tail_raw_refund(Decimal::from(40_500_000), rmr, stable_raw_budget),
            45_000_000
        );
    }

    #[test]
    fn reserve_partial_native_consumption_refunds_actual_recorder_tail() {
        let (mut state, icp, _xaut) = redemption_state(0);
        state
            .vault_id_to_vaults
            .get_mut(&2)
            .unwrap()
            .borrowed_icusd_amount = ICUSD::new(0);
        state
            .vault_id_to_vaults
            .get_mut(&1)
            .unwrap()
            .borrowed_icusd_amount = ICUSD::new(40_095_000);
        state.rmr_floor = Ratio::from(dec!(0.9));
        state.total_collateral_ratio = state.rmr_floor_cr;
        state.reserve_redemption_fee = Ratio::from(dec!(0.1));
        let mut config = state.collateral_configs.get(&icp).unwrap().clone();
        config.redemption_fee_floor = Ratio::from(dec!(0.01));
        config.redemption_fee_ceiling = Ratio::from(dec!(0.01));
        state.collateral_configs.insert(icp, config);

        let input_e8s = 100_000_000u64;
        let rmr = state.get_redemption_margin_ratio();
        let reserve_fee = ICUSD::from(input_e8s) * state.reserve_redemption_fee;
        let net_after_reserve_fee = ICUSD::from(input_e8s) - reserve_fee;
        let spillover_e8s = (net_after_reserve_fee * rmr).to_u64();
        assert_eq!(spillover_e8s, 81_000_000);
        let raw_budget = net_after_reserve_fee.to_u64();
        let raw_budget_after_stable = reserve_spillover_raw_refund_budget(raw_budget, 0, rmr);
        assert_eq!(raw_budget_after_stable, 90_000_000);

        // Pin both fee bounds to 1% so the actual recorder is independent of
        // canister time in this host-side test.
        let vault_fee = ICUSD::from(spillover_e8s) * Ratio::from(dec!(0.01));
        assert_eq!(vault_fee.to_u64(), 810_000);
        let effective_spillover = ICUSD::from(spillover_e8s) - vault_fee;
        let run = state.redemption_runs().into_iter().next().unwrap();
        assert_eq!(run.collateral_type, icp);
        let mut persisted_events = Vec::new();
        let outcome = crate::event::record_redemption_on_vault_run_at(
            &mut state,
            principal(0x99),
            effective_spillover,
            vault_fee,
            crate::numeric::UsdIcp::from(dec!(1)),
            702,
            icp,
            &run.vault_ids,
            None,
            1_000_000_000_000,
            &mut persisted_events,
        )
        .unwrap();
        assert_eq!(outcome.consumed.to_u64(), 40_095_000);
        assert_eq!(
            state.vault_id_to_vaults[&1].borrowed_icusd_amount.to_u64(),
            0
        );
        let [crate::event::Event::RedemptionOnVaults {
            payout_collateral_raw: Some(payout_raw),
            ..
        }] = persisted_events.as_slice()
        else {
            panic!("the checked recorder should persist its actual native payout");
        };
        assert_eq!(*payout_raw, 40_095_000);

        let refund_raw = reserve_post_settlement_raw_refund(
            raw_budget,
            0,
            vault_fee.to_u64(),
            outcome.consumed.to_u64(),
            rmr,
        );
        // Independent oracle: V + C = 40,905,000 effective e8s;
        // ceil(40,905,000 / .9) = 45,450,000 raw, leaving 44,550,000.
        assert_eq!(refund_raw, 44_550_000);
        let native_raw_spent = (Decimal::from(vault_fee.to_u64() + outcome.consumed.to_u64())
            / rmr.0)
            .ceil()
            .to_u64()
            .unwrap();
        assert_eq!(native_raw_spent, 45_450_000);
        assert_eq!(
            reserve_fee.to_u64() + refund_raw + native_raw_spent,
            input_e8s,
            "reserve fee, committed native leg, and actual-recorder tail refund conserve input"
        );
    }

    #[test]
    fn fractional_effective_tail_is_divided_by_rmr_before_flooring() {
        let rmr_09 = Ratio::from(dec!(0.9));
        let input = Decimal::from(100_000_001u64);
        let effective = input * rmr_09.0;
        let unconsumed_after_one = effective - Decimal::ONE;
        // Independent oracle: (90,000,000.9 - 1) / .9 floors to
        // 99,999,999. Flooring the effective tail first under-refunds one.
        assert_eq!(
            redemption_tail_raw_refund(unconsumed_after_one, rmr_09, 100_000_001),
            99_999_999
        );
        assert_eq!(
            redemption_raw_refund(100_000_001, 1, rmr_09, 100_000_001),
            99_999_999,
            "the production direct/quoted calculation reconstructs unrounded E before subtracting actual consumption"
        );

        let fully_consumed_native = effective - Decimal::from(90_000_000u64);
        assert_eq!(fully_consumed_native, Decimal::new(9, 1));
        // This sub-unit tail still represents one raw icUSD unit after
        // unscaling; an early `to_u64() == 0` guard would incorrectly drop it.
        assert_eq!(
            redemption_tail_raw_refund(fully_consumed_native, rmr_09, 100_000_001),
            1
        );
        assert_eq!(
            redemption_raw_refund(100_000_001, 90_000_000, rmr_09, 100_000_001),
            1,
            "the actual integer Token execution still refunds the unrounded 0.9 remainder"
        );

        let rmr_half = Ratio::from(dec!(0.5));
        assert_eq!(
            redemption_tail_raw_refund(Decimal::new(99, 2), rmr_half, 100),
            1,
            "a 0.99 effective tail at 50% RMR floors to one raw input unit"
        );
        assert_eq!(
            redemption_tail_raw_refund(Decimal::from(100u64), rmr_half, 17),
            17,
            "the result remains capped by its original raw-input budget"
        );
        let above_u64 = Decimal::from(u64::MAX) + Decimal::ONE;
        assert_eq!(
            redemption_tail_raw_refund(above_u64, rmr_half, u64::MAX),
            u64::MAX,
            "cap the Decimal result before converting to u64"
        );
    }

    #[test]
    fn reserve_recorder_error_refunds_spillover_without_charging_uncommitted_vault_fee() {
        let (mut state, icp, _xaut) = redemption_state(0);
        state
            .vault_id_to_vaults
            .get_mut(&2)
            .unwrap()
            .borrowed_icusd_amount = ICUSD::new(0);
        state
            .vault_id_to_vaults
            .get_mut(&1)
            .unwrap()
            .borrowed_icusd_amount = ICUSD::new(100_000_000);
        state.rmr_floor = Ratio::from(dec!(0.9));
        state.total_collateral_ratio = state.rmr_floor_cr;
        state.reserve_redemption_fee = Ratio::from(dec!(0.1));
        let mut config = state.collateral_configs.get(&icp).unwrap().clone();
        config.redemption_fee_floor = Ratio::from(dec!(0.01));
        config.redemption_fee_ceiling = Ratio::from(dec!(0.01));
        state.collateral_configs.insert(icp, config);

        let input_e8s = 100_000_000;
        let rmr = state.get_redemption_margin_ratio();
        let reserve_fee = ICUSD::from(input_e8s) * state.reserve_redemption_fee;
        let net_after_reserve_fee = ICUSD::from(input_e8s) - reserve_fee;
        let spillover_e8s = (net_after_reserve_fee * rmr).to_u64();
        let raw_budget =
            reserve_spillover_raw_refund_budget(net_after_reserve_fee.to_u64(), 0, rmr);
        let planned_vault_fee = ICUSD::from(spillover_e8s) * Ratio::from(dec!(0.01));
        assert_eq!(planned_vault_fee.to_u64(), 810_000);
        let effective_spillover = ICUSD::from(spillover_e8s) - planned_vault_fee;
        let run = state.redemption_runs().into_iter().next().unwrap();
        assert_eq!(run.collateral_type, icp);
        let before = vault_balances(&state);
        let before_pending = state.pending_redemption_transfer.len();
        let before_base_rate = state.collateral_configs[&icp].current_base_rate;
        let mut persisted_events = Vec::new();
        let result = crate::event::record_redemption_on_vault_run_at(
            &mut state,
            principal(0x99),
            effective_spillover,
            planned_vault_fee,
            crate::numeric::UsdIcp::from(dec!(1)),
            701,
            icp,
            &run.vault_ids,
            Some(u64::MAX),
            1_000_000_000_000,
            &mut persisted_events,
        );
        assert!(matches!(
            result,
            Err(crate::event::RedemptionRecordError::MinimumNotMet { .. })
        ));
        assert_eq!(vault_balances(&state), before);
        assert_eq!(state.pending_redemption_transfer.len(), before_pending);
        assert_eq!(
            state.collateral_configs[&icp].current_base_rate,
            before_base_rate
        );
        assert!(persisted_events.is_empty());

        // The recorder failed before committing the native fee. Preserve the
        // settled reserve fee, refund the entire effective spillover tail, and
        // do not subtract the locally calculated but uncommitted 1% fee.
        assert_eq!(
            reserve_post_settlement_raw_refund(net_after_reserve_fee.to_u64(), 0, 0, 0, rmr,),
            90_000_000
        );
        assert_eq!(
            reserve_spillover_snapshot_mismatch_refund(spillover_e8s, rmr, raw_budget),
            90_000_000,
            "a recorder error commits neither its planned vault fee nor debt consumption"
        );
        assert_eq!(input_e8s - 90_000_000, reserve_fee.to_u64());
    }

    #[test]
    fn reserve_full_stable_leg_returns_sub_e6_raw_dust() {
        let rmr = Ratio::from(dec!(0.9));
        let raw_after_fee = 100_000_111u64;
        let effective_e8s = (ICUSD::from(raw_after_fee) * rmr).to_u64();
        let net_e6s = effective_e8s / 100;
        let stable_paid_e6s = effective_e8s / 100;
        let spillover_e8s = net_e6s * 100 - stable_paid_e6s * 100;
        assert_eq!(effective_e8s, 90_000_099);
        assert_eq!(stable_paid_e6s, 900_000);
        assert_eq!(spillover_e8s, 0);
        assert_eq!(effective_e8s - stable_paid_e6s * 100, 99);

        let raw_budget = reserve_spillover_raw_refund_budget(raw_after_fee, stable_paid_e6s, rmr);
        assert_eq!(raw_budget, 111);
        assert_eq!(
            reserve_post_settlement_raw_refund(raw_after_fee, stable_paid_e6s, 0, 0, rmr),
            111,
            "stable e6 quantization must not retain the remaining raw icUSD budget"
        );
    }

    #[test]
    fn rejected_redemption_refund_failure_persists_the_original_claim_and_nonce() {
        let (mut state, _, _) = redemption_state(0);
        let owner = principal(0x88);
        let before = vault_balances(&state);
        let block = 123;
        let nonce = 456;
        persist_rejected_redemption_refund(&mut state, owner, block, 987_654, nonce);
        let claim = state.pending_refunds.get(&block).unwrap();
        assert_eq!(claim.user, owner);
        assert_eq!(claim.amount_e8s, 987_654);
        assert_eq!(claim.retry_count, 0);
        assert_eq!(claim.op_nonce, nonce);
        assert_eq!(vault_balances(&state), before);
        assert!(state.pending_redemption_transfer.is_empty());
    }

    #[test]
    fn advisory_preview_can_quote_old_complete_prices_but_never_marks_them_fresh() {
        let (state, _icp, _xaut) = redemption_state(120_000_000);
        let now = 1 + REDEMPTION_PRICE_MAX_AGE_NS + 1;
        let before_vaults = vault_balances(&state);
        let before_refunds = state.pending_refunds.len();
        let before_payouts = state.pending_redemption_transfer.len();
        let (queue, estimate) = build_redemption_queue_and_quote(&state, now, E8, true);

        assert!(!queue.ranking_fresh);
        assert!(queue.entries.len() == 2);
        assert!(queue.entries.iter().all(|entry| !entry.price_fresh));
        let quote = estimate.expect("complete stale cached prices remain advisory-quotable");
        assert!(!quote.ranking_fresh);
        assert!(!quote.price_fresh);
        assert!(quote.net_collateral_raw > 0);
        assert_eq!(vault_balances(&state), before_vaults);
        assert_eq!(state.pending_refunds.len(), before_refunds);
        assert_eq!(state.pending_redemption_transfer.len(), before_payouts);

        let (_, executable_quote) = build_redemption_queue_and_quote(&state, now, E8, false);
        assert!(matches!(
            executable_quote,
            Err(crate::RedemptionError::RedemptionQuoteUnavailable(_))
        ));
    }

    #[test]
    fn incomplete_cached_ranking_does_not_invent_an_advisory_quote() {
        let (mut state, _icp, xaut) = redemption_state(120_000_000);
        state.collateral_configs.get_mut(&xaut).unwrap().last_price = None;
        let (queue, estimate) = build_redemption_queue_and_quote(&state, 10, E8, true);
        assert!(!queue.ranking_fresh);
        assert_eq!(queue.entries.len(), 1);
        assert!(matches!(
            estimate,
            Err(crate::RedemptionError::RedemptionQuoteUnavailable(_))
        ));
    }

    #[test]
    fn refreshed_snapshot_reranks_every_candidate_and_preserves_fresh_queue_on_capacity_error() {
        let (mut state, icp, xaut) = redemption_state(120_000_000);
        let now = 10_000_000_000_000;
        for ct in [icp, xaut] {
            state
                .collateral_configs
                .get_mut(&ct)
                .unwrap()
                .last_price_timestamp = Some(now);
        }
        let (initial, initial_quote) = build_redemption_queue_and_quote(&state, now, E8, false);
        assert!(initial.ranking_fresh);
        assert_eq!(initial.entries[0].collateral_type, xaut);
        assert_eq!(initial_quote.unwrap().collateral_type, xaut);

        // A new price for the competing asset changes the global health order;
        // the offer builder must recalculate the whole ranking before quoting.
        state.collateral_configs.get_mut(&xaut).unwrap().last_price = Some(2.0);
        let (reranked, quote) = build_redemption_queue_and_quote(&state, now, E8, false);
        assert!(reranked.ranking_fresh);
        assert_eq!(reranked.entries[0].collateral_type, icp);
        assert_eq!(quote.unwrap().collateral_type, icp);

        let (fresh_queue, too_large) =
            build_redemption_queue_and_quote(&state, now, u64::MAX, false);
        assert!(fresh_queue.ranking_fresh);
        assert!(matches!(
            too_large,
            Err(crate::RedemptionError::RedemptionCapacityExceeded { .. })
        ));
        assert_eq!(fresh_queue.entries[0].collateral_type, icp);
    }

    #[test]
    fn fresh_offer_snapshot_is_cache_only_and_leaves_redemption_state_unchanged() {
        let (mut state, icp, xaut) = redemption_state(120_000_000);
        let now = 10_000_000_000_000;
        for ct in [icp, xaut] {
            state
                .collateral_configs
                .get_mut(&ct)
                .unwrap()
                .last_price_timestamp = Some(now);
        }
        let mut xaut_config = state.collateral_configs.get(&xaut).unwrap().clone();
        xaut_config.redemption_fee_floor = Ratio::from(dec!(0.01));
        xaut_config.redemption_fee_ceiling = Ratio::from(dec!(0.01));
        state.collateral_configs.insert(xaut, xaut_config);
        assert!(cached_redemption_offer_is_fresh(&state, now));
        assert!(stale_redemption_candidate_types(
            &state,
            &super::redemption_candidate_types(&state),
            now
        )
        .is_empty());

        let before_vaults = vault_balances(&state);
        let before_pending_refunds = state.pending_refunds.len();
        let before_pending_payouts = state.pending_redemption_transfer.len();
        let before_debt = state.total_borrowed_icusd_amount();
        let offer = prepared_offer_from_current_state(&state, now, E8, 0).unwrap();
        let quote = offer.quote.unwrap();
        assert!(offer.queue.ranking_fresh);
        assert!(quote.ranking_fresh && quote.price_fresh);
        assert_eq!(quote.quoted_at_ns, now);
        assert_eq!(
            quote
                .quoted_at_ns
                .checked_add(quote.quote_validity_window_ns),
            Some(now + 60 * 1_000_000_000)
        );
        assert_eq!(quote.fee_e8s, E8 / 100, "configured 1% fee is included");
        assert!(quote.ledger_fee_raw > 0);
        assert!(quote.net_collateral_raw > 0);
        assert_eq!(vault_balances(&state), before_vaults);
        assert_eq!(state.pending_refunds.len(), before_pending_refunds);
        assert_eq!(
            state.pending_redemption_transfer.len(),
            before_pending_payouts
        );
        assert_eq!(state.total_borrowed_icusd_amount(), before_debt);

        let refresh_calls = std::cell::Cell::new(0usize);
        let refresh_result =
            futures::executor::block_on(refresh_stale_redemption_candidates_for_offer_with(
                || now,
                |at| redemption_offer_price_refresh_snapshot(&state, at),
                |_| {
                    refresh_calls.set(refresh_calls.get() + 1);
                    std::future::ready(Ok::<(), crate::RedemptionOfferRefreshError>(()))
                },
            ));
        assert!(refresh_result.is_ok());
        assert_eq!(
            refresh_calls.get(),
            0,
            "all-fresh cache bypasses oracle work"
        );
    }

    #[test]
    fn stale_candidate_refresh_selection_skips_fresh_competitors() {
        let (mut state, icp, xaut) = redemption_state(120_000_000);
        let now = 1 + REDEMPTION_PRICE_MAX_AGE_NS + 1;
        state
            .collateral_configs
            .get_mut(&icp)
            .unwrap()
            .last_price_timestamp = Some(now);
        let candidates = super::redemption_candidate_types(&state);
        assert_eq!(candidates.len(), 2);
        assert_eq!(
            stale_redemption_candidate_types(&state, &candidates, now),
            vec![xaut],
            "the fresh ICP competitor must not cause an unnecessary oracle call"
        );
        assert_eq!(
            super::MAX_REDEMPTION_OFFER_REFRESH_PASSES * super::MAX_REDEMPTION_PRICE_CANDIDATES,
            128,
            "the offer refresh loop has two passes over at most 64 candidates"
        );
        assert_eq!(
            super::MAX_REDEMPTION_OFFER_REFRESH_TARGETS_PER_PASS,
            65,
            "at most 64 eligible assets plus the one deduplicated ICP dependency"
        );
        assert_eq!(
            super::MAX_REDEMPTION_OFFER_EXTERNAL_CALLS,
            518,
            "bound includes the optional ICP dependency and two possible coupled LST waves"
        );
    }

    #[test]
    fn nicp_only_offer_refreshes_stale_icp_dependency_before_quoting() {
        use std::cell::RefCell;
        use std::rc::Rc;

        let (initial_state, icp, nicp) = stale_lst_only_redemption_state();

        let now = 1_000_000_000_000;
        let initial_snapshot = redemption_offer_price_refresh_snapshot(&initial_state, now);
        assert_eq!(initial_snapshot.candidates, vec![nicp]);
        assert_eq!(
            initial_snapshot.refresh_targets,
            vec![icp, nicp],
            "the missing ICP source must be requested first even without ICP debt"
        );
        assert!(!initial_snapshot.ranking_fresh);

        // Inject only the price-source await. This runs the same offer refresh
        // orchestration and revalidation used by the public endpoint; accepting
        // ICP also simulates the existing LST coupling publication.
        let state = Rc::new(RefCell::new(initial_state));
        let requested = Rc::new(RefCell::new(Vec::new()));
        let result =
            futures::executor::block_on(refresh_stale_redemption_candidates_for_offer_with(
                || now,
                {
                    let state = Rc::clone(&state);
                    move |at| redemption_offer_price_refresh_snapshot(&state.borrow(), at)
                },
                {
                    let state = Rc::clone(&state);
                    let requested = Rc::clone(&requested);
                    move |collateral_type| {
                        let state = Rc::clone(&state);
                        let requested = Rc::clone(&requested);
                        async move {
                            requested.borrow_mut().push(collateral_type);
                            if collateral_type == icp {
                                let mut state = state.borrow_mut();
                                state.set_icp_rate(
                                    crate::numeric::UsdIcp::from(dec!(1.05)),
                                    Some(now),
                                );
                                let lst_price = crate::management::compute_lst_wrapped_price(
                                    dec!(1.05),
                                    E8,
                                    0.0,
                                )
                                .unwrap()
                                .to_f64()
                                .unwrap();
                                state.on_collateral_price_change(&nicp, lst_price);
                                state
                                    .collateral_configs
                                    .get_mut(&nicp)
                                    .unwrap()
                                    .last_price_timestamp = Some(now);
                            }
                            Ok(())
                        }
                    }
                },
            ));
        assert!(
            result.is_ok(),
            "a fresh accepted dependency permits the offer"
        );
        assert_eq!(*requested.borrow(), vec![icp, nicp]);

        let state = state.borrow();
        assert_eq!(state.last_icp_timestamp, Some(now));
        assert_eq!(
            state.collateral_configs[&nicp].last_price_timestamp,
            Some(now)
        );
        let (queue, quote) = build_redemption_queue_and_quote(&state, now, E8, false);
        assert!(queue.ranking_fresh);
        assert_eq!(queue.entries.len(), 1);
        assert_eq!(queue.entries[0].collateral_type, nicp);
        assert_eq!(quote.unwrap().collateral_type, nicp);
    }

    #[test]
    fn stale_icp_candidate_and_lst_dependency_are_deduplicated() {
        let (mut state, icp, lst) = redemption_state(120_000_000);
        state.set_icp_rate(crate::numeric::UsdIcp::from(dec!(1)), Some(1));
        let mut config = state.collateral_configs.get(&lst).unwrap().clone();
        config.price_source = crate::state::PriceSource::LstWrapped {
            base_asset: "ICP".to_string(),
            base_asset_class: crate::state::XrcAssetClass::Cryptocurrency,
            quote_asset: "USD".to_string(),
            quote_asset_class: crate::state::XrcAssetClass::FiatCurrency,
            rate_canister_id: principal(0x77),
            rate_method: "get_info".to_string(),
            haircut: 0.0,
        };
        config.last_price_timestamp = Some(1);
        state.collateral_configs.insert(lst, config);

        let snapshot = redemption_offer_price_refresh_snapshot(&state, 1_000_000_000_000);
        assert_eq!(snapshot.candidates, vec![icp, lst]);
        assert_eq!(snapshot.refresh_targets, vec![icp, lst]);
        assert_eq!(
            snapshot
                .refresh_targets
                .iter()
                .filter(|candidate| **candidate == icp)
                .count(),
            1,
            "the ICP source is fetched once even when it is both candidate and dependency"
        );
    }

    #[test]
    fn failed_icp_dependency_refresh_returns_no_stale_offer() {
        let (state, icp, _nicp) = stale_lst_only_redemption_state();
        let now = 1_000_000_000_000;
        let result =
            futures::executor::block_on(refresh_stale_redemption_candidates_for_offer_with(
                || now,
                |at| redemption_offer_price_refresh_snapshot(&state, at),
                move |collateral_type| {
                    assert_eq!(collateral_type, icp, "dependency is refreshed before nICP");
                    std::future::ready(Err(
                        crate::RedemptionOfferRefreshError::RefreshUnavailable {
                            message: "XRC returned no acceptable ICP sample".to_string(),
                            retry_after_ns: 300_000_000_000,
                        },
                    ))
                },
            ));
        assert!(matches!(
            result,
            Err(crate::RedemptionOfferRefreshError::RefreshUnavailable {
                message,
                retry_after_ns: 300_000_000_000,
            }) if message.contains("no acceptable ICP sample")
        ));
        let (queue, quote) = build_redemption_queue_and_quote(&state, now, E8, false);
        assert!(!queue.ranking_fresh);
        assert!(matches!(
            quote,
            Err(crate::RedemptionError::RedemptionQuoteUnavailable(_))
        ));
    }

    #[test]
    fn offer_refresh_gate_has_bounded_retry_and_owner_safe_lease_recovery() {
        let start = 1_000_000_000_000;
        let mut gate = RedemptionOfferRefreshGateState::default();
        let old_owner = gate.try_acquire(start).unwrap();
        assert!(matches!(
            gate.try_acquire(start + 1),
            Err(crate::RedemptionOfferRefreshError::RefreshInProgress {
                retry_after_ns
            }) if retry_after_ns == REDEMPTION_OFFER_REFRESH_LEASE_NS - 1
        ));

        let new_start = start + REDEMPTION_OFFER_REFRESH_LEASE_NS + 1;
        let new_owner = gate.try_acquire(new_start).unwrap();
        gate.release(old_owner);
        assert_eq!(gate.in_flight, Some((new_owner, new_start)));
        gate.release(new_owner);
        assert!(matches!(
            gate.try_acquire(new_start + 1),
            Err(crate::RedemptionOfferRefreshError::RefreshCooldown {
                retry_after_ns
            }) if retry_after_ns == REDEMPTION_OFFER_REFRESH_COOLDOWN_NS - 1
        ));
        assert!(gate
            .try_acquire(new_start + REDEMPTION_OFFER_REFRESH_COOLDOWN_NS)
            .is_ok());
    }
}

#[cfg(test)]
mod add_margin_overflow_tests {
    use super::*;
    use candid::Nat;
    use icrc_ledger_types::icrc1::transfer::TransferError;
    use std::cell::Cell;

    #[test]
    fn overflow_preflight_does_not_construct_a_ledger_pull() {
        let pull_started = Cell::new(false);
        let result = futures::executor::block_on(pull_add_margin_after_preflight(
            u64::MAX,
            ICP::new(1),
            || {
                pull_started.set(true);
                async { Ok(17) }
            },
        ));

        assert!(matches!(result, Err(ProtocolError::GenericError(_))));
        assert!(!pull_started.get());
    }

    #[test]
    fn exact_u64_boundary_reaches_the_pull() {
        let pull_started = Cell::new(false);
        let result = futures::executor::block_on(pull_add_margin_after_preflight(
            u64::MAX - 7,
            ICP::new(7),
            || {
                pull_started.set(true);
                async { Ok(17) }
            },
        ));

        assert_eq!(result.unwrap().unwrap(), 17);
        assert!(pull_started.get());
    }

    #[test]
    fn push_sweep_preserves_typed_ledger_no_effect_and_marks_reject_ambiguous() {
        let mapped_ledger_error = map_push_deposit_sweep_error(
            management::SweepDepositError::Ledger(TransferError::BadFee {
                expected_fee: Nat::from(10u64),
            }),
        );
        assert!(matches!(
            mapped_ledger_error,
            ProtocolError::TransferError(TransferError::BadFee { .. })
        ));

        let mapped_ambiguous = map_push_deposit_sweep_error(
            management::SweepDepositError::AmbiguousCall {
                code: 5,
                message: "ledger call rejected".into(),
            },
        );
        assert!(matches!(mapped_ambiguous, ProtocolError::GenericError(message) if message.contains("ambiguous")));
    }

    #[test]
    fn unresolved_redemption_upgrade_and_refund_phase_receipt_lifecycle() {
        use crate::state::{ReserveRedemptionJournal, ReserveRedemptionPhase, State};
        use icrc_ledger_types::icrc1::account::Account;

        let caller = Principal::from_slice(&[201]);
        let ledger = Principal::from_slice(&[202]);
        let protocol = Principal::from_slice(&[203]);
        let mut state = State::default();
        assert!(!reserve_redemption_admission_blocked(&state));
        let row = ReserveRedemptionJournal {
            operation_id: 9,
            caller,
            icusd_amount_e8s: 500,
            fee_icusd_e8s: 0,
            fee_stable_e6s: 0,
            raw_dust_refund_e8s: 0,
            pull_ledger: ledger,
            pull_from: Account { owner: caller, subaccount: None },
            pull_to: Account { owner: protocol, subaccount: None },
            pull_amount_e8s: 500,
            pull_fee_e8s: None,
            pull_memo: 9u128.to_be_bytes().to_vec(),
            pull_created_at_time_ns: management::nonce_to_created_at_time(9),
            pull_op_nonce: 9,
            payout_ledger: ledger,
            payout_from_subaccount: None,
            payout_to: Account { owner: caller, subaccount: None },
            payout_amount_e6s: 5,
            payout_fee_e6s: None,
            payout_memo: 10u128.to_be_bytes().to_vec(),
            payout_created_at_time_ns: management::nonce_to_created_at_time(10),
            payout_op_nonce: 10,
            treasury_ledger: None,
            treasury_to: None,
            treasury_amount_e6s: None,
            treasury_memo: None,
            treasury_created_at_time_ns: None,
            treasury_op_nonce: None,
            treasury_fee_required: false,
            treasury_block_index: None,
            payout_no_effect_tuples: Vec::new(),
            refund_ledger: None,
            refund_amount_e8s: None,
            refund_memo: None,
            refund_created_at_time_ns: None,
            refund_op_nonce: None,
            refund_history: Vec::new(),
            refund_history_pruned_count: 0,
            refund_retry_count: 0,
            refund_retry_is_same_tuple: false,
            refund_block_index: None,
            pull_block_index: Some(11),
            payout_block_index: None,
            phase: ReserveRedemptionPhase::PayoutAmbiguous,
        };
        assert!(super::reserve_redemption_journal_by_id(&state, 9).is_none());
        state.reserve_redemption_journals.insert(row.operation_id, row.clone());
        assert!(super::reserve_redemption_journal_by_id(&state, 10).is_none(),
            "admin recovery must reject every operation ID except the exact journal key");
        assert_eq!(super::reserve_redemption_journal_by_id(&state, 9), Some(row.clone()));
        assert!(!super::reserve_redemption_retry_without_candidate_allowed(&row),
            "candidate-less recovery cannot retry an ambiguous payout");
        let mut refund_no_effect = row.clone();
        refund_no_effect.phase = ReserveRedemptionPhase::RefundNoEffect;
        assert!(super::reserve_redemption_retry_without_candidate_allowed(&refund_no_effect));
        let mut payout_no_effect = row.clone();
        payout_no_effect.phase = ReserveRedemptionPhase::PayoutNoEffect;
        payout_no_effect.payout_no_effect_tuples.push((
            payout_no_effect.payout_op_nonce,
            payout_no_effect.payout_memo.clone(),
            payout_no_effect.payout_created_at_time_ns,
        ));
        assert!(super::reserve_redemption_retry_without_candidate_allowed(&payout_no_effect),
            "a persisted payout no-effect must be able to resume its full-refund saga after a trap or upgrade");
        for phase in [
            ReserveRedemptionPhase::PullSettled,
            ReserveRedemptionPhase::PayoutSettled,
            ReserveRedemptionPhase::TreasuryFeeSettled,
            ReserveRedemptionPhase::TreasuryFeeNoEffect,
            ReserveRedemptionPhase::RefundSettled,
        ] {
            let mut confirmed = row.clone();
            confirmed.phase = phase;
            match phase {
                ReserveRedemptionPhase::PayoutSettled => confirmed.payout_block_index = Some(12),
                ReserveRedemptionPhase::TreasuryFeeSettled => confirmed.treasury_block_index = Some(13),
                ReserveRedemptionPhase::RefundSettled => confirmed.refund_block_index = Some(14),
                _ => {}
            }
            assert!(super::reserve_redemption_retry_without_candidate_allowed(&confirmed),
                "a retained confirmed phase must be resumable without inventing a new receipt");
        }
        for phase in [
            ReserveRedemptionPhase::PullSubmitted,
            ReserveRedemptionPhase::PayoutSubmitted,
            ReserveRedemptionPhase::PayoutAmbiguous,
            ReserveRedemptionPhase::TreasuryFeeSubmitted,
            ReserveRedemptionPhase::TreasuryFeeAmbiguous,
            ReserveRedemptionPhase::RefundSubmitted,
            ReserveRedemptionPhase::RefundRetrySubmitted,
        ] {
            let mut unresolved = row.clone();
            unresolved.phase = phase;
            assert!(!super::reserve_redemption_retry_without_candidate_allowed(&unresolved),
                "an unresolved transfer needs an exact positive receipt before continuation");
        }
        assert_eq!(super::reserve_redemption_treasury_dispatch_required(&row), Ok(false));
        let mut missing_required_treasury = row.clone();
        missing_required_treasury.treasury_fee_required = true;
        missing_required_treasury.fee_stable_e6s = 1;
        assert!(super::reserve_redemption_treasury_dispatch_required(&missing_required_treasury).is_err(),
            "a missing exact treasury tuple must hold accounting when admission required the fee transfer");
        let mut dust_without_treasury = row.clone();
        dust_without_treasury.raw_dust_refund_e8s = 1;
        assert!(!super::reserve_redemption_treasury_dispatch_required(&dust_without_treasury).unwrap());
        assert!(super::reserve_redemption_dust_refund_due(&dust_without_treasury),
            "a reserve-funded dust tail remains due when no treasury transfer was configured");
        assert!(reserve_redemption_admission_blocked(&state),
            "a duplicate call with no operation ID must fail closed while the prior payout is unresolved");

        let mut encoded = Vec::new();
        ciborium::ser::into_writer(&state, &mut encoded).unwrap();
        let restored: State = ciborium::de::from_reader(encoded.as_slice()).unwrap();
        assert_eq!(
            restored.reserve_redemption_journals,
            state.reserve_redemption_journals,
            "the exact operation tuples and ambiguous phase survive an upgrade snapshot"
        );
        let mut cbor: ciborium::value::Value = ciborium::de::from_reader(encoded.as_slice()).unwrap();
        let ciborium::value::Value::Map(fields) = &mut cbor else { panic!("State must encode as a map") };
        fields.retain(|(key, _)| !matches!(key, ciborium::value::Value::Text(name) if name == "reserve_redemption_journals"));
        let mut legacy_bytes = Vec::new();
        ciborium::ser::into_writer(&cbor, &mut legacy_bytes).unwrap();
        let legacy: State = ciborium::de::from_reader(legacy_bytes.as_slice()).unwrap();
        assert!(legacy.reserve_redemption_journals.is_empty(),
            "old snapshots decode with an empty journal map");

        // A dust refund may settle before redemption event/fee accounting.
        // Persist its receipt and retain the row across that boundary.
        let mut dust_state = State::default();
        let mut dust_row = row.clone();
        dust_row.phase = ReserveRedemptionPhase::RefundSubmitted;
        dust_row.payout_block_index = Some(12);
        dust_row.refund_ledger = Some(ledger);
        dust_row.refund_amount_e8s = Some(1);
        dust_row.refund_memo = Some(11u128.to_be_bytes().to_vec());
        dust_row.refund_created_at_time_ns = Some(management::nonce_to_created_at_time(11));
        dust_row.refund_op_nonce = Some(11);
        dust_state.reserve_redemption_journals.insert(9, dust_row.clone());
        assert!(dust_state.mark_reserve_redemption_refund_settled(9, &dust_row, 77));
        let settled_dust = dust_state.reserve_redemption_journals.get(&9).unwrap();
        assert_eq!(settled_dust.phase, ReserveRedemptionPhase::RefundSettled);
        assert_eq!(settled_dust.refund_block_index, Some(77));
        assert!(reserve_redemption_admission_blocked(&dust_state));
        assert!(dust_state.check_invariants().is_ok());
        assert!(!dust_state.clear_reserve_redemption_after_full_refund(9));
        assert!(dust_state.clear_accounted_reserve_redemption(9));
        assert!(!reserve_redemption_admission_blocked(&dust_state));

        // A full refund after an exact no-effect payout may release the row as
        // soon as its refund receipt is known; no redemption accounting is due.
        let mut full_refund_state = State::default();
        let mut full_refund = row.clone();
        full_refund.phase = ReserveRedemptionPhase::RefundSubmitted;
        full_refund.refund_ledger = Some(ledger);
        full_refund.refund_amount_e8s = Some(full_refund.icusd_amount_e8s);
        full_refund.refund_memo = Some(12u128.to_be_bytes().to_vec());
        full_refund.refund_created_at_time_ns = Some(management::nonce_to_created_at_time(12));
        full_refund.refund_op_nonce = Some(12);
        full_refund_state.reserve_redemption_journals.insert(9, full_refund.clone());
        assert!(full_refund_state.mark_reserve_redemption_refund_no_effect(9, &full_refund));
        let no_effect_retry = full_refund_state.reserve_redemption_journals.get(&9).unwrap().clone();
        assert_eq!(no_effect_retry.phase, ReserveRedemptionPhase::RefundNoEffect);
        assert_eq!(no_effect_retry.refund_op_nonce, Some(12));
        let retry_submitted = full_refund_state
            .begin_reserve_redemption_refund_retry_at(9, &no_effect_retry, 1_700_000_000_000_000_000)
            .expect("only a persisted typed no-effect refund can start an exact retry");
        assert_eq!(retry_submitted.phase, ReserveRedemptionPhase::RefundRetrySubmitted);
        assert_eq!(retry_submitted.refund_op_nonce, no_effect_retry.refund_op_nonce);
        assert_eq!(retry_submitted.refund_memo, no_effect_retry.refund_memo);
        assert_eq!(retry_submitted.refund_created_at_time_ns, no_effect_retry.refund_created_at_time_ns);
        assert_eq!(retry_submitted.refund_amount_e8s, no_effect_retry.refund_amount_e8s);
        assert!(retry_submitted.refund_retry_is_same_tuple);
        assert!(full_refund_state.mark_reserve_redemption_refund_no_effect(9, &retry_submitted));
        let second_too_old = full_refund_state.reserve_redemption_journals.get(&9).unwrap().clone();
        assert_eq!(second_too_old.phase, ReserveRedemptionPhase::RefundNoEffect);
        assert_eq!(second_too_old.refund_op_nonce, Some(12));
        assert!(full_refund_state.check_invariants().is_ok());
        let mut renewal_state = State::default();
        renewal_state
            .reserve_redemption_journals
            .insert(9, second_too_old.clone());
        let renewed = renewal_state
            .begin_reserve_redemption_refund_retry_at(9, &second_too_old, 1_700_000_000_000_000_001)
            .expect("a second persisted no-effect result permits a fresh tuple");
        assert_ne!(renewed.refund_op_nonce, Some(12));
        assert!(!renewed.refund_retry_is_same_tuple,
            "TooOld on a newly issued tuple remains an ambiguous first attempt");
        assert_eq!(renewed.refund_amount_e8s, Some(renewed.icusd_amount_e8s));
        assert_eq!(renewed.refund_ledger, Some(ledger));
        assert_eq!(renewed.refund_history, vec![(12, 12u128.to_be_bytes().to_vec(), management::nonce_to_created_at_time(12))]);
        assert!(!renewal_state.record_reserve_redemption_receipt(
            9, &second_too_old, 80, crate::state::ReserveRedemptionReceiptLeg::Refund,
        ), "a stale callback cannot settle the superseded tuple");
        assert!(renewal_state.check_invariants().is_ok());
        let mut bounded_history_state = State::default();
        bounded_history_state
            .reserve_redemption_journals
            .insert(9, second_too_old.clone());
        for attempt in 0..(crate::state::MAX_RESERVE_REFUND_TUPLE_HISTORY + 3) {
            let current = bounded_history_state.reserve_redemption_journals.get(&9).unwrap().clone();
            let submitted = bounded_history_state
                .begin_reserve_redemption_refund_retry_at(9, &current, 1_700_000_000_000_000_100 + attempt as u64)
                .expect("bounded audit pruning must never block a proven-no-effect retry");
            if !submitted.refund_retry_is_same_tuple {
                assert!(bounded_history_state.mark_reserve_redemption_refund_no_effect(9, &submitted));
                let exact_retry = bounded_history_state.reserve_redemption_journals.get(&9).unwrap().clone();
                let exact_retry = bounded_history_state
                    .begin_reserve_redemption_refund_retry_at(9, &exact_retry, 1_700_000_000_000_000_200 + attempt as u64)
                    .expect("typed no-effect permits one unchanged retry");
                assert!(exact_retry.refund_retry_is_same_tuple);
                assert!(bounded_history_state.mark_reserve_redemption_refund_no_effect(9, &exact_retry));
            } else {
                assert!(bounded_history_state.mark_reserve_redemption_refund_no_effect(9, &submitted));
            }
        }
        let rolling = bounded_history_state.reserve_redemption_journals.get(&9).unwrap().clone();
        assert_eq!(rolling.refund_history.len(), crate::state::MAX_RESERVE_REFUND_TUPLE_HISTORY);
        assert_eq!(rolling.refund_history_pruned_count, 3,
            "each evicted tuple was already proven no-effect and is counted");
        let before_pruned_retry = rolling.clone();
        let still_retryable = bounded_history_state
            .begin_reserve_redemption_refund_retry_at(9, &rolling, 1_700_000_000_000_000_300)
            .expect("reaching the ring limit cannot permanently lock the reserve");
        assert!(!still_retryable.refund_retry_is_same_tuple,
            "after each proven no-effect tuple, retry continues with a fresh idempotency tuple");
        assert!(!bounded_history_state.record_reserve_redemption_receipt(
            9, &before_pruned_retry, 81, crate::state::ReserveRedemptionReceiptLeg::Refund,
        ), "callback for a superseded/pruned tuple cannot create a positive receipt");
        assert!(bounded_history_state.check_invariants().is_ok());
        assert!(full_refund_state.record_reserve_redemption_receipt(
            9,
            &second_too_old,
            79,
            crate::state::ReserveRedemptionReceiptLeg::Refund,
        ));
        assert_eq!(
            full_refund_state.reserve_redemption_journals.get(&9).unwrap().refund_op_nonce,
            Some(12),
            "a proven no-effect refund retry preserves the exact original nonce/memo tuple"
        );
        assert!(full_refund_state.clear_reserve_redemption_after_full_refund(9));
        assert!(full_refund_state.reserve_redemption_journals.is_empty());

        let mut payout_state = State::default();
        let mut payout_submitted = row;
        payout_submitted.phase = ReserveRedemptionPhase::PayoutSubmitted;
        payout_state.reserve_redemption_journals.insert(9, payout_submitted.clone());
        assert!(payout_state.mark_reserve_redemption_payout_no_effect(9, &payout_submitted));
        let payout_no_effect = payout_state.reserve_redemption_journals.get(&9).unwrap();
        assert_eq!(payout_no_effect.phase, ReserveRedemptionPhase::PayoutNoEffect);
        assert_eq!(payout_no_effect.payout_no_effect_tuples.len(), 1);
        assert!(!payout_state.cas_reserve_redemption_phase(9, &payout_submitted, ReserveRedemptionPhase::PayoutAmbiguous).is_some(),
            "the original callback cannot overwrite a reconciler's newer state");
        assert!(payout_state.check_invariants().is_ok());
    }
}

#[cfg(test)]
mod sec10_native_xrp_withdrawal_tests {
    use super::*;
    const NOW: u64 = 700_000_000_000;
    fn fixture() -> (State, Principal) {
        let owner = Principal::from_slice(&[71]);
        let mut s = State::from(crate::InitArg {
            xrc_principal: Principal::anonymous(),
            icusd_ledger_principal: Principal::anonymous(),
            icp_ledger_principal: Principal::anonymous(),
            fee_e8s: 0,
            developer_principal: owner,
            treasury_principal: None,
            stability_pool_principal: None,
            ckusdt_ledger_principal: None,
            ckusdc_ledger_principal: None,
        });
        let mut cfg = s
            .get_collateral_config(&s.icp_collateral_type())
            .unwrap()
            .clone();
        let xrp = crate::state::xrp_collateral_principal();
        cfg.ledger_canister_id = xrp;
        cfg.custody_kind = Some(crate::state::CustodyKind::NativeXrp);
        cfg.decimals = 6;
        cfg.min_collateral_deposit = 1_000_000;
        cfg.last_price = None;
        cfg.last_price_timestamp = None;
        s.collateral_configs.insert(xrp, cfg);
        s.open_vault(Vault {
            owner,
            vault_id: 71,
            collateral_type: xrp,
            collateral_amount: 2_000_000,
            borrowed_icusd_amount: ICUSD::new(0),
            accrued_interest: ICUSD::new(0),
            last_accrual_time: NOW,
            bot_processing: false,
        });
        (s, owner)
    }
    #[test]
    fn sec10_zero_debt_native_xrp_withdraws_without_price_or_deposit_minimum() {
        let (s, owner) = fixture();
        assert!(native_xrp_withdrawal_without_oracle(&s, owner, 71));
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 10_000, NOW).is_ok()); // 0.01 XRP
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 2_000_000, NOW).is_ok());
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 0, NOW).is_err());
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 2_000_001, NOW).is_err());
    }
    #[test]
    fn sec10_positive_dust_retains_oracle_freshness_and_cr() {
        let (mut s, owner) = fixture();
        s.vault_id_to_vaults
            .get_mut(&71)
            .unwrap()
            .borrowed_icusd_amount = ICUSD::new(1);
        assert!(!native_xrp_withdrawal_without_oracle(&s, owner, 71));
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 10_000, NOW).is_err());
        let cfg = s
            .collateral_configs
            .get_mut(&crate::state::xrp_collateral_principal())
            .unwrap();
        cfg.last_price = Some(1.0);
        cfg.last_price_timestamp = Some(NOW - 600_000_000_001);
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 10_000, NOW).is_err());
        s.collateral_configs
            .get_mut(&crate::state::xrp_collateral_principal())
            .unwrap()
            .last_price_timestamp = Some(NOW);
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 10_000, NOW).is_ok());
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 2_000_000, NOW).is_err());
    }
    #[test]
    fn sec10_normal_debt_cr_boundary_and_future_timestamp() {
        let (mut s, owner) = fixture();
        let xrp = crate::state::xrp_collateral_principal();
        s.vault_id_to_vaults.get_mut(&71).unwrap().borrowed_icusd_amount = ICUSD::new(100_000_000);
        let cfg = s.collateral_configs.get_mut(&xrp).unwrap();
        cfg.borrow_threshold_ratio = Ratio::from(dec!(1.5));
        cfg.last_price = Some(1.0);
        cfg.last_price_timestamp = Some(NOW);
        // 2 XRP at $1, debt $1, minimum CR 150%: exactly 0.5 XRP headroom.
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 500_000, NOW).is_ok());
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 500_001, NOW).is_err());
        s.collateral_configs.get_mut(&xrp).unwrap().last_price_timestamp = Some(NOW + 1);
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 1, NOW).is_err());
        s.collateral_configs.get_mut(&xrp).unwrap().last_price_timestamp = Some(NOW);
        s.mode = Mode::Recovery;
        s.recovery_cr_multiplier = Ratio::from(dec!(1.2)); // 180% => 0.2 XRP headroom.
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 200_000, NOW).is_ok());
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 200_001, NOW).is_err());
    }

    #[test]
    fn sec10_current_owner_freeze_status_and_locks_are_not_bypassed() {
        let (mut s, owner) = fixture();
        assert!(native_xrp_partial_withdrawal_admission(
            &s,
            Principal::anonymous(),
            71,
            10_000,
            NOW
        )
        .is_err());
        assert!(native_xrp_partial_withdrawal_admission(
            &s,
            Principal::from_slice(&[72]),
            71,
            10_000,
            NOW
        )
        .is_err());
        s.frozen = true;
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 10_000, NOW).is_err());
        s.frozen = false;
        s.vault_id_to_vaults.get_mut(&71).unwrap().bot_processing = true;
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 10_000, NOW).is_err());
        s.vault_id_to_vaults.get_mut(&71).unwrap().bot_processing = false;
        s.xrpl_icusd.vault_exclusions.insert(71);
        assert!(native_xrp_partial_withdrawal_admission(&s, owner, 71, 10_000, NOW).is_err());
    }
    #[test]
    fn sec10_non_native_zero_debt_does_not_skip_oracle() {
        let (mut s, owner) = fixture();
        s.collateral_configs
            .get_mut(&crate::state::xrp_collateral_principal())
            .unwrap()
            .custody_kind = None;
        assert!(!native_xrp_withdrawal_without_oracle(&s, owner, 71));
    }
}
