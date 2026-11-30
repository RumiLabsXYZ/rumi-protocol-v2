use crate::numeric::{ICUSD, ICP};
use crate::state::{mutate_state, read_state, PushSweepJournal, PushSweepRequest};
use crate::StableTokenType;
use candid::{Nat, Principal};
use ic_xrc_types::{Asset, AssetClass, GetExchangeRateRequest, GetExchangeRateResult};
use icrc_ledger_types::icrc1::account::Account;
use icrc_ledger_types::icrc1::transfer::{Memo, TransferArg, TransferError};
use icrc_ledger_types::icrc2::approve::{ApproveArgs, ApproveError};
use icrc_ledger_types::icrc2::transfer_from::{TransferFromArgs, TransferFromError};
use icrc_ledger_client_cdk::{CdkRuntime, ICRC1Client};
use num_traits::ToPrimitive;
use sha2::{Sha256, Digest};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};

thread_local! {
    /// Avoid duplicate WaterNeuron rate-canister calls when the per-asset timer,
    /// an on-demand refresh, and the ICP-coupled refresh overlap. Transient by
    /// design; a trap/upgrade drops the in-flight task and resets this set.
    static LST_PRICE_FETCH_IN_FLIGHT: RefCell<HashSet<Principal>> =
        RefCell::new(HashSet::new());
}

struct LstPriceFetchGuard(Principal);

impl LstPriceFetchGuard {
    fn try_acquire(collateral_type: Principal) -> Option<Self> {
        LST_PRICE_FETCH_IN_FLIGHT.with(|in_flight| {
            let mut in_flight = in_flight.borrow_mut();
            if !in_flight.insert(collateral_type) {
                return None;
            }
            Some(Self(collateral_type))
        })
    }
}

impl Drop for LstPriceFetchGuard {
    fn drop(&mut self) {
        LST_PRICE_FETCH_IN_FLIGHT.with(|in_flight| {
            in_flight.borrow_mut().remove(&self.0);
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LstPriceRefreshOutcome {
    Published,
    AlreadyCurrent,
    InFlight,
    NoIcpPrice,
    IcpTimestampChanged,
    NotLstWrapped,
    UnsupportedUnderlying,
    RateCallFailed,
    InvalidRate,
    SanityRejected,
    ConfigurationChanged,
}

async fn refresh_lst_with_one_catch_up<F, Fut, L>(
    collateral_type: Principal,
    expected_icp_timestamp_ns: u64,
    mut attempt: F,
    latest_timestamp: L,
) -> LstPriceRefreshOutcome
where
    F: FnMut(Principal, u64) -> Fut,
    Fut: std::future::Future<Output = LstPriceRefreshOutcome>,
    L: Fn() -> Option<u64>,
{
    let outcome = attempt(collateral_type, expected_icp_timestamp_ns).await;
    if outcome != LstPriceRefreshOutcome::IcpTimestampChanged {
        return outcome;
    }
    let Some(latest_timestamp_ns) = latest_timestamp()
        .filter(|latest| *latest > expected_icp_timestamp_ns)
    else {
        return outcome;
    };
    // At most one catch-up attempt: repeated source churn or a concurrent
    // fetch remains fail-closed until the next accepted sample/timer tick.
    attempt(collateral_type, latest_timestamp_ns).await
}

fn lst_refresh_preflight(
    current_icp_timestamp_ns: Option<u64>,
    expected_icp_timestamp_ns: u64,
    has_icp_price: bool,
    last_lst_timestamp_ns: Option<u64>,
) -> Result<(), LstPriceRefreshOutcome> {
    if current_icp_timestamp_ns != Some(expected_icp_timestamp_ns) {
        return Err(LstPriceRefreshOutcome::IcpTimestampChanged);
    }
    if !has_icp_price {
        return Err(LstPriceRefreshOutcome::NoIcpPrice);
    }
    if last_lst_timestamp_ns.is_some_and(|timestamp| timestamp >= expected_icp_timestamp_ns) {
        return Err(LstPriceRefreshOutcome::AlreadyCurrent);
    }
    Ok(())
}

fn lst_publication_preflight(
    current_icp_timestamp_ns: Option<u64>,
    expected_icp_timestamp_ns: u64,
    source_matches: bool,
    last_lst_timestamp_ns: Option<u64>,
) -> Result<(), LstPriceRefreshOutcome> {
    if current_icp_timestamp_ns != Some(expected_icp_timestamp_ns) {
        return Err(LstPriceRefreshOutcome::IcpTimestampChanged);
    }
    if !source_matches {
        return Err(LstPriceRefreshOutcome::ConfigurationChanged);
    }
    if last_lst_timestamp_ns.is_some_and(|timestamp| timestamp >= expected_icp_timestamp_ns) {
        return Err(LstPriceRefreshOutcome::AlreadyCurrent);
    }
    Ok(())
}

fn commit_lst_wrapped_price(
    state: &mut crate::state::State,
    collateral_type: &Principal,
    expected_icp_timestamp_ns: u64,
    source: &crate::state::PriceSource,
    final_rate: f64,
) -> LstPriceRefreshOutcome {
    let Some(config) = state.get_collateral_config(collateral_type) else {
        return LstPriceRefreshOutcome::NotLstWrapped;
    };
    if !matches!(source, crate::state::PriceSource::LstWrapped { .. }) {
        return LstPriceRefreshOutcome::NotLstWrapped;
    }
    if let Err(outcome) = lst_publication_preflight(
        state.last_icp_timestamp,
        expected_icp_timestamp_ns,
        config.price_source == *source,
        config.last_price_timestamp,
    ) {
        return outcome;
    }
    if !crate::xrc::check_price_sanity_band_at_source(
        state,
        collateral_type,
        Some(source),
        expected_icp_timestamp_ns,
        final_rate,
    ) {
        return LstPriceRefreshOutcome::SanityRejected;
    }
    state.on_collateral_price_change(collateral_type, final_rate);
    if let Some(config) = state.collateral_configs.get_mut(collateral_type) {
        config.last_price_timestamp = Some(expected_icp_timestamp_ns);
    }
    LstPriceRefreshOutcome::Published
}

#[cfg(test)]
mod lst_refresh_guard_tests {
    use super::{
        commit_lst_wrapped_price, lst_publication_preflight, lst_refresh_preflight,
        refresh_lst_with_one_catch_up, LstPriceFetchGuard, LstPriceRefreshOutcome,
    };
    use candid::Principal;
    use crate::state::{PriceSource, State, XrcAssetClass};
    use crate::{InitArg, UsdIcp};
    use rust_decimal::Decimal;

    fn configured_state() -> State {
        State::from(InitArg {
            xrc_principal: Principal::anonymous(),
            icusd_ledger_principal: Principal::anonymous(),
            icp_ledger_principal: Principal::anonymous(),
            fee_e8s: 0,
            developer_principal: Principal::anonymous(),
            treasury_principal: None,
            stability_pool_principal: None,
            ckusdt_ledger_principal: None,
            ckusdc_ledger_principal: None,
        })
    }

    fn add_lst_config(state: &mut State, collateral: Principal) -> PriceSource {
        let icp = state.icp_collateral_type();
        let mut config = state.get_collateral_config(&icp).unwrap().clone();
        let source = PriceSource::LstWrapped {
            base_asset: "ICP".to_string(),
            base_asset_class: XrcAssetClass::Cryptocurrency,
            quote_asset: "USD".to_string(),
            quote_asset_class: XrcAssetClass::FiatCurrency,
            rate_canister_id: Principal::from_slice(&[42]),
            rate_method: "get_info".to_string(),
            haircut: 0.05,
        };
        config.ledger_canister_id = collateral;
        config.price_source = source.clone();
        config.last_price = Some(1.0);
        config.last_price_timestamp = Some(90);
        state.collateral_configs.insert(collateral, config);
        state.set_icp_rate(UsdIcp::from(Decimal::ONE), Some(100));
        source
    }

    #[test]
    fn lst_inflight_guard_rejects_duplicate_and_releases_after_completion() {
        let collateral = Principal::from_slice(&[249, 1]);
        let first = LstPriceFetchGuard::try_acquire(collateral)
            .expect("first refresh acquires the per-collateral guard");
        assert!(LstPriceFetchGuard::try_acquire(collateral).is_none());
        drop(first);
        assert!(LstPriceFetchGuard::try_acquire(collateral).is_some());
    }

    #[test]
    fn lst_refresh_skips_unchanged_source_and_rejects_old_icp_samples() {
        assert_eq!(
            lst_refresh_preflight(Some(10), 10, true, Some(10)),
            Err(LstPriceRefreshOutcome::AlreadyCurrent)
        );
        assert_eq!(
            lst_refresh_preflight(Some(11), 10, true, Some(9)),
            Err(LstPriceRefreshOutcome::IcpTimestampChanged)
        );
        assert_eq!(
            lst_refresh_preflight(Some(10), 10, false, Some(9)),
            Err(LstPriceRefreshOutcome::NoIcpPrice)
        );
        assert_eq!(lst_refresh_preflight(Some(10), 10, true, Some(9)), Ok(()));
    }

    #[test]
    fn delayed_lst_callback_cannot_publish_over_newer_sample_or_config() {
        assert_eq!(
            lst_publication_preflight(Some(11), 10, true, Some(9)),
            Err(LstPriceRefreshOutcome::IcpTimestampChanged)
        );
        assert_eq!(
            lst_publication_preflight(Some(10), 10, false, Some(9)),
            Err(LstPriceRefreshOutcome::ConfigurationChanged)
        );
        assert_eq!(
            lst_publication_preflight(Some(10), 10, true, Some(10)),
            Err(LstPriceRefreshOutcome::AlreadyCurrent)
        );
        assert_eq!(lst_publication_preflight(Some(10), 10, true, Some(9)), Ok(()));
    }

    #[test]
    fn stale_timer_refresh_catches_up_once_after_new_sample_hit_inflight_guard() {
        use std::cell::RefCell;
        use std::collections::VecDeque;

        let collateral = Principal::from_slice(&[249, 3]);
        // Represents the t0 timer/submit callback while its rate-canister call
        // is still pending. The t1 ICP-coupled request must not overlap it.
        let old_refresh = LstPriceFetchGuard::try_acquire(collateral).unwrap();
        let t1_result = futures::executor::block_on(refresh_lst_with_one_catch_up(
            collateral,
            11,
            |ct, _| async move {
                if LstPriceFetchGuard::try_acquire(ct).is_some() {
                    LstPriceRefreshOutcome::Published
                } else {
                    LstPriceRefreshOutcome::InFlight
                }
            },
            || Some(11),
        ));
        assert_eq!(t1_result, LstPriceRefreshOutcome::InFlight);

        // The old response completes after t1 was accepted. Its result is
        // discarded, releasing the guard; the common wrapper retries once
        // using t1 and publishes, regardless of whether the original caller
        // was Timer A, the per-asset timer, or an on-demand refresh.
        drop(old_refresh);
        let results = RefCell::new(VecDeque::from([
            LstPriceRefreshOutcome::IcpTimestampChanged,
            LstPriceRefreshOutcome::Published,
        ]));
        let attempted_timestamps = RefCell::new(Vec::new());
        let result = futures::executor::block_on(refresh_lst_with_one_catch_up(
            collateral,
            10,
            |_, timestamp| {
                attempted_timestamps.borrow_mut().push(timestamp);
                let result = results.borrow_mut().pop_front().unwrap();
                async move { result }
            },
            || Some(11),
        ));
        assert_eq!(result, LstPriceRefreshOutcome::Published);
        assert_eq!(*attempted_timestamps.borrow(), vec![10, 11]);
        assert!(results.borrow().is_empty());
    }

    #[test]
    fn accepted_icp_timestamp_is_published_to_lst_and_stale_callback_preserves_price() {
        let mut state = configured_state();
        let collateral = Principal::from_slice(&[249, 2]);
        let source = add_lst_config(&mut state, collateral);
        assert_eq!(
            commit_lst_wrapped_price(&mut state, &collateral, 100, &source, f64::NAN),
            LstPriceRefreshOutcome::SanityRejected
        );
        let config = state.get_collateral_config(&collateral).unwrap();
        assert_eq!(config.last_price_timestamp, Some(90));
        assert_eq!(config.last_price, Some(1.0));

        assert_eq!(
            commit_lst_wrapped_price(&mut state, &collateral, 100, &source, 1.25),
            LstPriceRefreshOutcome::Published
        );
        let config = state.get_collateral_config(&collateral).unwrap();
        assert_eq!(config.last_price_timestamp, Some(100));
        assert_eq!(config.last_price, Some(1.25));

        state.set_icp_rate(UsdIcp::from(Decimal::from(2)), Some(101));
        assert_eq!(
            commit_lst_wrapped_price(&mut state, &collateral, 100, &source, 1.5),
            LstPriceRefreshOutcome::IcpTimestampChanged
        );
        let config = state.get_collateral_config(&collateral).unwrap();
        assert_eq!(config.last_price_timestamp, Some(100));
        assert_eq!(config.last_price, Some(1.25));
    }
}
use std::fmt;
use crate::log;
use crate::DEBUG;

// ─── Wave-3 ICRC transfer hygiene helpers ───
//
// Audit-driven (`audit-reports/2026-04-22-28e9896` ICRC-001..005). Two pieces:
//
//   1. `transfer_idempotent` / `transfer_from_idempotent` set a deterministic
//      `created_at_time` (derived from `op_nonce`) so the ledger can
//      deduplicate retries, treat `Duplicate { duplicate_of }` as success
//      (the previous attempt landed at that block index — not a failure),
//      and refresh the fee cache on `BadFee`.
//
//   2. `cached_fee_for` / `refresh_fee_cache` give callers a fast read of
//      the most recent ledger fee with a 10-minute TTL. The cache updates
//      automatically when an idempotent transfer comes back BadFee.

const FEE_CACHE_TTL_NS: u64 = 600_000_000_000; // 10 minutes

thread_local! {
    /// `ledger -> (fee, last_refresh_ns)`. Populated by `refresh_fee_cache`,
    /// invalidated on `BadFee`, and queried by callers that need to size a
    /// transfer (e.g., subtract the fee from the gross amount before sending).
    static LEDGER_FEE_CACHE: RefCell<BTreeMap<Principal, (u64, u64)>> =
        RefCell::new(BTreeMap::new());
}

/// Extract the `created_at_time` (nanoseconds since UNIX epoch) embedded in a
/// nonce produced by `crate::state::next_op_nonce`. The upper 64 bits hold
/// the timestamp captured at first issuance; the lower 64 bits hold a
/// monotonic counter for collision resistance.
pub fn nonce_to_created_at_time(op_nonce: u128) -> u64 {
    (op_nonce >> 64) as u64
}

/// Encode an `op_nonce` as a 16-byte big-endian memo. Useful for explorer
/// correlation and as a tie-breaker in the dedup tuple.
pub fn nonce_to_memo(op_nonce: u128) -> Memo {
    Memo::from(op_nonce.to_be_bytes().to_vec())
}

/// Read the cached fee for a ledger if it is fresh; otherwise return None.
pub fn cached_fee_for(ledger: Principal) -> Option<u64> {
    let now = ic_cdk::api::time();
    LEDGER_FEE_CACHE.with(|c| {
        let cache = c.borrow();
        cache.get(&ledger).and_then(|(fee, ts)| {
            if now.saturating_sub(*ts) < FEE_CACHE_TTL_NS {
                Some(*fee)
            } else {
                None
            }
        })
    })
}

/// Force-set the cache for a ledger (used internally on BadFee and by tests).
pub fn set_cached_fee(ledger: Principal, fee: u64) {
    LEDGER_FEE_CACHE.with(|c| {
        c.borrow_mut().insert(ledger, (fee, ic_cdk::api::time()));
    });
}

fn generic_icrc_dispatch_is_held() -> bool {
    crate::state::read_state(|state| !state.unsupported_icrc_receipts.is_empty())
}

fn record_unsupported_icrc_receipt(
    mut receipt: crate::state::UnsupportedIcrcReceipt,
    block_index: Nat,
) {
    receipt.block_index = block_index;
    crate::state::mutate_state(|state| {
        state
            .unsupported_icrc_receipts
            .entry(receipt.operation_id)
            .or_insert(receipt);
    });
}

fn unsupported_icrc_receipt_message(operation: &str) -> String {
    format!(
        "ledger confirmed {operation} at a block index outside the supported u64 range; the exact receipt was quarantined and generic ICRC dispatch is held for operator reconciliation"
    )
}

/// Query `icrc1_fee()` and update the cache. Returns the freshly-fetched fee.
pub async fn refresh_fee_cache(ledger: Principal) -> Result<u64, String> {
    let fee = get_ledger_fee(ledger).await?;
    set_cached_fee(ledger, fee);
    Ok(fee)
}

/// Convenience: return the cached fee if fresh, else fetch and cache it.
pub async fn get_or_refresh_fee(ledger: Principal) -> Result<u64, String> {
    if let Some(fee) = cached_fee_for(ledger) {
        return Ok(fee);
    }
    refresh_fee_cache(ledger).await
}

/// Ledger balance floor for the V2 3USD default account. Only proof-keyed
/// absorbed backing and durable refund reservations count as obligations.
pub fn three_usd_default_account_required_balance(ledger: Principal) -> Option<u128> {
    crate::state::read_state(|s| {
        // Every V2 refund row must still be backed by its parent ingress
        // journal. A missing or mismatched journal makes the balance floor
        // unprovable; never interpret that orphan as free liquidity.
        let refunds_consistent = s.pending_3usd_refunds.values()
            .filter(|refund| refund.ledger == ledger
                && refund.source == crate::state::ThreeUsdRefundSource::DefaultAccount
                && refund.parent_absorb_id.is_some())
            .all(|refund| {
                let key = crate::state::ThreeUsdReserveIngressKey {
                    stability_pool: refund.stability_pool,
                    vault_id: refund.vault_id,
                    absorb_id: refund.parent_absorb_id.unwrap_or_default(),
                };
                s.three_usd_reserve_ingress_journals.get(&key).is_some_and(|journal| {
                    journal.request.ledger == ledger
                        && journal.protocol_refund_fee_reserve_e8s == refund.amount_e8s
                        && journal.refund.as_ref().is_some_and(|child| {
                            child.op_nonce == refund.op_nonce
                                && child.required_net_credit_e8s == refund.amount_e8s
                        })
                })
            });
        if !refunds_consistent {
            return None;
        }
        let borrower_backing = crate::three_usd_repayment::default_account_obligation(s, ledger)?;
        let backing = s.sp_three_usd_reserve_absorb_results_by_proof.values()
            .filter(|stored| stored.ledger == ledger
                && stored.proof.ledger_kind == crate::icrc3_proof::SpProofLedger::ThreePoolTransferDefault)
            .try_fold(0u128, |sum, stored| {
                let amount = realized_three_usd_reserve_credit_e8s(
                    stored.three_usd_amount_e8s,
                    stored.icusd_debt_covered_e8s,
                    stored.result.liquidated_debt,
                )?;
                sum.checked_add(u128::from(amount))
            })?;
        let reservations = s.three_usd_reserve_ingress_journals.values()
            .filter(|journal| journal.request.ledger == ledger)
            .try_fold(0u128, |sum, journal| {
                sum.checked_add(u128::from(journal.protocol_refund_fee_reserve_e8s))
            })?;
        backing.checked_add(reservations)?.checked_add(borrower_backing)
    })
}

/// Idempotent ICRC-1 transfer.
///
/// `op_nonce` MUST be stable across retries of the same logical operation
/// (mint via `crate::state::next_op_nonce` once, persist alongside the
/// pending record, reuse on every retry). The `created_at_time` is derived
/// from `op_nonce` so the ledger's dedup tuple matches across retries.
///
/// Behaviour:
///   * `Ok(block)` — transfer landed at `block`.
///   * `Err(TransferError::Duplicate { duplicate_of })` is converted to
///     `Ok(duplicate_of)` — the previous attempt already landed at that
///     block, the operation succeeded (audit ICRC-003).
///   * `Err(TransferError::BadFee { expected_fee })` updates the fee cache
///     for `ledger` and propagates the error so the caller can retry with
///     the fresh fee (audit ICRC-005).
pub async fn transfer_idempotent(
    ledger: Principal,
    from_subaccount: Option<[u8; 32]>,
    to: Account,
    amount: u128,
    op_nonce: u128,
    memo: Option<Memo>,
) -> Result<u64, TransferError> {
    if generic_icrc_dispatch_is_held() {
        return Err(TransferError::GenericError {
            error_code: Nat::from(0u8),
            message: "generic ICRC dispatch is held by an unrepresentable confirmed receipt"
                .into(),
        });
    }
    let _default_account_guard = try_acquire_three_usd_default_account_guard(ledger, from_subaccount)?;
    let created_at_time = nonce_to_created_at_time(op_nonce);
    let memo = memo.unwrap_or_else(|| nonce_to_memo(op_nonce));
    let receipt = crate::state::UnsupportedIcrcReceipt {
        operation_id: op_nonce,
        operation: crate::state::UnsupportedIcrcOperation::Transfer,
        ledger,
        source: Some(Account {
            owner: ic_cdk::id(),
            subaccount: from_subaccount,
        }),
        destination: to.clone(),
        amount: Nat::from(amount),
        fee: None,
        created_at_time,
        memo: memo.0.as_slice().to_vec(),
        block_index: Nat::from(0u8),
    };

    let client = ICRC1Client {
        runtime: CdkRuntime,
        ledger_canister_id: ledger,
    };
    let outer = client
        .transfer(TransferArg {
            from_subaccount,
            to,
            fee: None,
            created_at_time: Some(created_at_time),
            memo: Some(memo),
            amount: Nat::from(amount),
        })
        .await;

    handle_transfer_outcome(ledger, outer, Some(receipt))
}

/// Idempotent transfer with an explicit, durable fee pin. Use for protocol
/// refunds whose fee is covered by a bounded capital reservation; BadFee is a
/// no-effect response and the caller must hold/reconcile before changing it.
pub async fn transfer_idempotent_pinned_fee(
    ledger: Principal,
    from_subaccount: Option<[u8; 32]>,
    to: Account,
    amount: u128,
    op_nonce: u128,
    fee_e8s: u64,
) -> Result<u64, TransferError> {
    if generic_icrc_dispatch_is_held() {
        return Err(TransferError::GenericError {
            error_code: Nat::from(0u8),
            message: "generic ICRC dispatch is held by an unrepresentable confirmed receipt"
                .into(),
        });
    }
    let created_at_time = nonce_to_created_at_time(op_nonce);
    let memo = nonce_to_memo(op_nonce);
    let receipt = crate::state::UnsupportedIcrcReceipt {
        operation_id: op_nonce,
        operation: crate::state::UnsupportedIcrcOperation::Transfer,
        ledger,
        source: Some(Account {
            owner: ic_cdk::id(),
            subaccount: from_subaccount,
        }),
        destination: to.clone(),
        amount: Nat::from(amount),
        fee: Some(Nat::from(fee_e8s)),
        created_at_time,
        memo: memo.0.as_slice().to_vec(),
        block_index: Nat::from(0u8),
    };
    let client = ICRC1Client { runtime: CdkRuntime, ledger_canister_id: ledger };
    let outer = client.transfer(TransferArg {
        from_subaccount,
        to,
        fee: Some(Nat::from(fee_e8s)),
        created_at_time: Some(created_at_time),
        memo: Some(memo),
        amount: Nat::from(amount),
    }).await;
    handle_transfer_outcome(ledger, outer, Some(receipt))
}

/// Idempotent ICRC-2 transfer_from. Same semantics as `transfer_idempotent`
/// but for pull-based transfers (pre-approved spend).
pub async fn transfer_from_idempotent(
    ledger: Principal,
    from: Account,
    to: Account,
    amount: u128,
    op_nonce: u128,
    memo: Option<Memo>,
) -> Result<u64, TransferFromError> {
    if generic_icrc_dispatch_is_held() {
        return Err(TransferFromError::GenericError {
            error_code: Nat::from(0u8),
            message: "generic ICRC dispatch is held by an unrepresentable confirmed receipt"
                .into(),
        });
    }
    let created_at_time = nonce_to_created_at_time(op_nonce);
    let memo = memo.unwrap_or_else(|| nonce_to_memo(op_nonce));
    let receipt = crate::state::UnsupportedIcrcReceipt {
        operation_id: op_nonce,
        operation: crate::state::UnsupportedIcrcOperation::TransferFrom,
        ledger,
        source: Some(from.clone()),
        destination: to.clone(),
        amount: Nat::from(amount),
        fee: None,
        created_at_time,
        memo: memo.0.as_slice().to_vec(),
        block_index: Nat::from(0u8),
    };

    let client = ICRC1Client {
        runtime: CdkRuntime,
        ledger_canister_id: ledger,
    };
    let outer = client
        .transfer_from(TransferFromArgs {
            spender_subaccount: None,
            from,
            to,
            amount: Nat::from(amount),
            fee: None,
            created_at_time: Some(created_at_time),
            memo: Some(memo),
        })
        .await;

    handle_transfer_from_outcome(ledger, outer, Some(receipt))
}

/// Submit the exact ICRC-2 arguments durably recorded by a V2 reserve ingress.
/// Callers must persist this tuple before invoking the helper and pass the same
/// value on every retry.
pub async fn transfer_from_three_usd_ingress_tuple(
    ledger: Principal,
    tuple: &crate::state::ThreeUsdReserveIngressTuple,
) -> Result<Nat, TransferFromError> {
    use icrc_ledger_types::icrc2::transfer_from::TransferFromArgs;
    let client = ICRC1Client {
        runtime: CdkRuntime,
        ledger_canister_id: ledger,
    };
    let outer = client
        .transfer_from(TransferFromArgs {
            spender_subaccount: tuple.spender_subaccount,
            from: tuple.source.clone(),
            to: tuple.destination.clone(),
            amount: Nat::from(tuple.amount_e8s),
            fee: tuple.fee_e8s.map(Nat::from),
            created_at_time: Some(tuple.created_at_time_ns),
            memo: Some(Memo(tuple.memo.to_vec().into())),
        })
        .await;
    handle_transfer_from_outcome_full_nat(ledger, outer)
}

/// A confirmed ICRC-2 transfer returns a Candid Nat, including for Duplicate.
/// The V2 reserve ingress must retain that exact index until its coordinator
/// can decide whether the u64-bound proof API can represent it. Narrowing to
/// zero here would turn a successful pull into a false proof candidate.
fn handle_transfer_from_outcome_full_nat(
    ledger: Principal,
    outer: Result<Result<Nat, TransferFromError>, (i32, String)>,
) -> Result<Nat, TransferFromError> {
    match outer {
        Ok(Ok(block)) => Ok(block),
        Ok(Err(TransferFromError::Duplicate { duplicate_of })) => {
            log!(DEBUG,
                "[transfer_from_three_usd_ingress_tuple] ledger {} reported Duplicate; preserving block {}",
                ledger, duplicate_of
            );
            Ok(duplicate_of)
        }
        Ok(Err(TransferFromError::BadFee { expected_fee })) => {
            if let Some(fee) = expected_fee.0.to_u64() {
                set_cached_fee(ledger, fee);
            }
            Err(TransferFromError::BadFee { expected_fee })
        }
        Ok(Err(other)) => Err(other),
        Err((code, msg)) => Err(TransferFromError::GenericError {
            error_code: Nat::from(code.max(0) as u64),
            message: msg,
        }),
    }
}

#[cfg(test)]
mod three_usd_ingress_nat_receipt_tests {
    use super::handle_transfer_from_outcome_full_nat;
    use candid::{Nat, Principal};
    use icrc_ledger_types::icrc2::transfer_from::TransferFromError;

    #[test]
    fn successful_and_duplicate_wide_indexes_keep_the_full_confirmed_nat() {
        let ledger = Principal::from_slice(&[77]);
        let wide = Nat::from(u64::MAX as u128 + 1);
        assert_eq!(
            handle_transfer_from_outcome_full_nat(ledger, Ok(Ok(wide.clone()))),
            Ok(wide.clone()),
        );
        assert_eq!(
            handle_transfer_from_outcome_full_nat(
                ledger,
                Ok(Err(TransferFromError::Duplicate { duplicate_of: wide.clone() })),
            ),
            Ok(wide),
        );
    }
}

pub fn three_usd_reserve_ingress_journal(
    key: &crate::state::ThreeUsdReserveIngressKey,
) -> Option<crate::state::ThreeUsdReserveIngressJournal> {
    crate::state::read_state(|state| state.three_usd_reserve_ingress_journals.get(key).cloned())
}

/// Validate the cutover before the V2 toggle is enabled. A legacy refund must
/// either settle through the existing exact transfer tuple or remain a hard
/// blocker; it must never be treated as backing for V2's default account.
pub fn validate_three_usd_reserve_v2_activation(
    state: &crate::state::State,
) -> Result<(), &'static str> {
    let ledger = state
        .three_pool_canister
        .filter(|principal| *principal != Principal::anonymous())
        .ok_or("configured 3pool ledger is required before V2 activation")?;
    if !state.three_usd_reserve_v2_client_ready {
        return Err("registered Stability Pool has not acknowledged the V2 client interface");
    }
    if matches!(
        &state.three_usd_reserve_v1_cutover,
        crate::state::ThreeUsdReserveV1Cutover::Quarantined
    ) {
        return Err("legacy V1 upgrade window is quarantined pending external reconciliation");
    }
    if state.pending_3usd_refunds.values().any(|refund| {
        refund.ledger == ledger
            && refund.resolution.is_none()
            && (refund.source == crate::state::ThreeUsdRefundSource::LegacyHashedReserve
                || (refund.source == crate::state::ThreeUsdRefundSource::DefaultAccount
                    && refund.parent_absorb_id.is_none()))
    }) {
        return Err("unresolved legacy 3USD refund must be reconciled before V2 activation");
    }
    Ok(())
}

pub fn commit_three_usd_reserve_v2_activation(
    state: &mut crate::state::State,
) -> Result<(), &'static str> {
    validate_three_usd_reserve_v2_activation(state)?;
    state.three_usd_reserve_v1_cutover = crate::state::ThreeUsdReserveV1Cutover::Retired;
    state.three_usd_reserve_ingress_enabled = true;
    Ok(())
}

/// Clear a pre-dispatch quarantine only after the non-journaled V1 operation
/// returned success and no durable legacy refund remains unresolved.
pub fn finish_three_usd_reserve_v1_success(
    state: &mut crate::state::State,
    prior_cutover: &crate::state::ThreeUsdReserveV1Cutover,
) -> bool {
    let no_open_legacy_refunds = state.three_pool_canister.is_none_or(|ledger| {
        !state.pending_3usd_refunds.values().any(|refund| {
            refund.ledger == ledger
                && refund.source == crate::state::ThreeUsdRefundSource::LegacyHashedReserve
                && refund.resolution.is_none()
        })
    });
    let prior_was_admissible = matches!(
        prior_cutover,
        crate::state::ThreeUsdReserveV1Cutover::NoLegacyExposure
            | crate::state::ThreeUsdReserveV1Cutover::Reconciled { .. }
    );
    if no_open_legacy_refunds
        && prior_was_admissible
        && matches!(
            &state.three_usd_reserve_v1_cutover,
            crate::state::ThreeUsdReserveV1Cutover::Quarantined
        )
    {
        state.three_usd_reserve_v1_cutover = prior_cutover.clone();
        true
    } else {
        false
    }
}

/// Store an operator attestation reference after external reconciliation of a
/// legacy upgrade window. The digest is an audit pointer, not a ledger proof.
pub fn record_three_usd_reserve_v1_cutover_reconciliation(
    state: &mut crate::state::State,
    caller: Principal,
    evidence_sha256: &[u8],
    resolved_at_ns: u64,
) -> Result<(), &'static str> {
    if caller == Principal::anonymous() || caller != state.developer_principal {
        return Err("only the authenticated developer may attest V1 cutover reconciliation");
    }
    if evidence_sha256.len() != 32 || evidence_sha256.iter().all(|byte| *byte == 0) {
        return Err("a nonempty 32-byte evidence SHA-256 is required");
    }
    if state.three_usd_reserve_ingress_enabled
        || matches!(
            &state.three_usd_reserve_v1_cutover,
            crate::state::ThreeUsdReserveV1Cutover::Retired
        )
    {
        return Err("V1 cutover reconciliation must occur before V2 activation");
    }
    if !matches!(
        &state.three_usd_reserve_v1_cutover,
        crate::state::ThreeUsdReserveV1Cutover::Quarantined
    ) {
        return Err("legacy V1 upgrade quarantine is not awaiting reconciliation");
    }
    let mut digest = [0; 32];
    digest.copy_from_slice(evidence_sha256);
    state.three_usd_reserve_v1_cutover = crate::state::ThreeUsdReserveV1Cutover::Reconciled {
        operator: caller,
        resolved_at_ns,
        evidence_sha256: digest,
    };
    Ok(())
}

pub fn three_usd_reserve_v1_is_retired(state: &crate::state::State) -> bool {
    matches!(
        &state.three_usd_reserve_v1_cutover,
        crate::state::ThreeUsdReserveV1Cutover::Quarantined
            | crate::state::ThreeUsdReserveV1Cutover::Retired
    ) || state.three_usd_reserve_ingress_enabled
        || state.three_pool_canister.is_some_and(|ledger| {
            state.pending_3usd_refunds.values().any(|refund| {
                refund.ledger == ledger
                    && refund.source == crate::state::ThreeUsdRefundSource::LegacyHashedReserve
                    && refund.resolution.is_none()
            })
        })
}

pub fn three_usd_reserve_v2_admission_quarantined(state: &crate::state::State) -> bool {
    matches!(
        &state.three_usd_reserve_v1_cutover,
        crate::state::ThreeUsdReserveV1Cutover::Quarantined
    )
}

/// Before V2 is admitted, preserve the legacy retry worker. After cutover,
/// hold only unresolved legacy/parentless rows; V2 child refunds use their
/// own default-account journal and guard.
pub fn hold_legacy_three_usd_refund_for_cutover(
    state: &crate::state::State,
    ledger: Principal,
) -> bool {
    let cutover_started = state.three_usd_reserve_ingress_enabled
        || matches!(
            &state.three_usd_reserve_v1_cutover,
            crate::state::ThreeUsdReserveV1Cutover::Retired
        );
    cutover_started
        && state.pending_3usd_refunds.values().any(|refund| {
            refund.ledger == ledger
                && refund.resolution.is_none()
                && (refund.source == crate::state::ThreeUsdRefundSource::LegacyHashedReserve
                    || (refund.source == crate::state::ThreeUsdRefundSource::DefaultAccount
                        && refund.parent_absorb_id.is_none()))
        })
}

/// Reconstruct the exact historical legacy-refund transfer tuple so the
/// worker validates the original ledger call rather than inventing fields for
/// old snapshots. Legacy transfers used the backend's hashed reserve account,
/// sent the journaled amount to the SP default account, omitted the fee
/// argument, and derived memo/time from the persisted operation nonce.
pub fn legacy_three_usd_refund_receipt_tuple(
    refund: &crate::state::PendingThreeUsdRefund,
    backend: Principal,
    observed_legacy_fee_e8s: Option<u64>,
) -> Option<crate::state::ThreeUsdReserveRefundTuple> {
    if refund.source != crate::state::ThreeUsdRefundSource::LegacyHashedReserve
        || refund.op_nonce == 0
        || refund.amount_e8s == 0
    {
        return None;
    }
    let (amount_e8s, charged_fee_e8s, fee_e8s) = if refund.legacy_dispatch_retryable {
        let amount = refund.dispatch_amount_e8s?;
        let fee = refund.dispatch_fee_e8s?;
        if amount != refund.amount_e8s {
            return None;
        }
        (amount, fee, Some(fee))
    } else {
        (refund.amount_e8s, observed_legacy_fee_e8s?, None)
    };
    Some(crate::state::ThreeUsdReserveRefundTuple {
        source_owner: backend,
        source_subaccount: Some(protocol_3usd_reserves_subaccount()),
        destination: Account {
            owner: refund.stability_pool,
            subaccount: None,
        },
        amount_e8s,
        charged_fee_e8s,
        fee_e8s,
        memo: refund.op_nonce.to_be_bytes(),
        created_at_time_ns: nonce_to_created_at_time(refund.op_nonce),
    })
}

/// Create the fresh full-principal V1 refund row before any ledger dispatch.
/// Historical rows have no provenance marker and therefore cannot be created
/// through this constructor.
pub fn new_legacy_three_usd_refund(
    stability_pool: Principal,
    ledger: Principal,
    principal_e8s: u64,
    vault_id: u64,
    op_nonce: u128,
) -> Option<crate::state::PendingThreeUsdRefund> {
    if principal_e8s == 0 || op_nonce == 0 {
        return None;
    }
    Some(crate::state::PendingThreeUsdRefund {
        stability_pool,
        ledger,
        amount_e8s: principal_e8s,
        vault_id,
        retry_count: 0,
        op_nonce,
        source: crate::state::ThreeUsdRefundSource::LegacyHashedReserve,
        parent_absorb_id: None,
        dispatch_amount_e8s: None,
        dispatch_fee_e8s: None,
        dispatch_submitted: false,
        legacy_dispatch_retryable: true,
        dispatch_block_index: None,
        resolution: None,
    })
}

/// Explicitly rearm a capped legacy refund only while its persisted row proves
/// no transfer tuple was ever pinned or submitted. The developer action changes
/// only the retry counter; nonce, amount, source, and destination identity stay
/// immutable across the resumed worker attempt.
pub fn rearm_unsent_legacy_three_usd_refund(
    state: &mut crate::state::State,
    caller: Principal,
    op_nonce: u128,
) -> Result<(), &'static str> {
    if caller == Principal::anonymous() || caller != state.developer_principal {
        return Err("only the developer can rearm a held 3USD refund");
    }
    let configured_ledger = state
        .three_pool_canister
        .ok_or("configured 3USD ledger is missing")?;
    let configured_pool = state
        .stability_pool_canister
        .ok_or("registered Stability Pool is missing")?;
    if hold_legacy_three_usd_refund_for_cutover(state, configured_ledger) {
        return Err("legacy 3USD refund is held by reserve cutover state");
    }
    let refund = state
        .pending_3usd_refunds
        .get_mut(&op_nonce)
        .ok_or("pending 3USD refund was not found")?;
    if refund.source != crate::state::ThreeUsdRefundSource::LegacyHashedReserve
        || !refund.legacy_dispatch_retryable
        || refund.resolution.is_some()
        || refund.retry_count < crate::MAX_PENDING_RETRIES
        || refund.dispatch_submitted
        || refund.dispatch_block_index.is_some()
        || refund.dispatch_amount_e8s.is_some()
        || refund.dispatch_fee_e8s.is_some()
        || refund.ledger != configured_ledger
        || refund.stability_pool != configured_pool
    {
        return Err("3USD refund is not a capped, known-unsent legacy row for the configured ledger and pool");
    }
    refund.retry_count = 0;
    Ok(())
}

fn v2_default_account_refund_matches_parent(
    state: &crate::state::State,
    op_nonce: u128,
    refund: &crate::state::PendingThreeUsdRefund,
) -> bool {
    let Some(absorb_id) = refund.parent_absorb_id else {
        return false;
    };
    let key = crate::state::ThreeUsdReserveIngressKey {
        stability_pool: refund.stability_pool,
        vault_id: refund.vault_id,
        absorb_id,
    };
    let Some(journal) = state.three_usd_reserve_ingress_journals.get(&key) else {
        return false;
    };
    let parent_tuple_matches = match &journal.phase {
        crate::state::ThreeUsdReserveIngressPhase::Absorbed { tuple, .. }
        | crate::state::ThreeUsdReserveIngressPhase::FailedAfterTransfer { tuple, .. } => {
            tuple.parent_absorb_id == absorb_id
                && tuple.source.owner == refund.stability_pool
                && tuple.source.subaccount.is_none()
                && tuple.amount_e8s == journal.request.three_usd_amount_e8s
        }
        _ => false,
    };
    journal.ingress_proof_verified
        && journal.request.ledger == refund.ledger
        && journal.protocol_refund_fee_reserve_e8s == refund.amount_e8s
        && parent_tuple_matches
        && journal.refund.as_ref().is_some_and(|child| {
            child.op_nonce == op_nonce
                && child.required_net_credit_e8s == refund.amount_e8s
                && child.settled_receipt.is_none()
        })
}

/// Release the durable V2 dispatch fence after an ICRC BadFee response, which
/// is a typed no-effect result. The caller passes the pre-dispatch snapshot;
/// only the exact submitted tuple linked to the same unresolved parent child
/// is eligible. The amount and nonce remain unchanged and the row is capped
/// until an operator confirms the zero-fee rail is usable again.
pub fn release_v2_default_account_refund_after_bad_fee(
    state: &mut crate::state::State,
    op_nonce: u128,
    expected: crate::state::PendingThreeUsdRefund,
) -> bool {
    if expected.source != crate::state::ThreeUsdRefundSource::DefaultAccount
        || expected.parent_absorb_id.is_none()
        || expected.resolution.is_some()
        || expected.dispatch_submitted
        || expected.dispatch_block_index.is_some()
        || expected.dispatch_amount_e8s.is_some()
        || expected.dispatch_fee_e8s.is_some()
        || !v2_default_account_refund_matches_parent(state, op_nonce, &expected)
    {
        return false;
    }
    let submitted = crate::state::PendingThreeUsdRefund {
        dispatch_submitted: true,
        dispatch_amount_e8s: Some(expected.amount_e8s),
        dispatch_fee_e8s: Some(0),
        ..expected
    };
    let Some(current) = state.pending_3usd_refunds.get_mut(&op_nonce) else {
        return false;
    };
    if *current != submitted || current.dispatch_block_index.is_some() {
        return false;
    }
    current.dispatch_submitted = false;
    current.dispatch_amount_e8s = None;
    current.dispatch_fee_e8s = None;
    current.retry_count = crate::MAX_PENDING_RETRIES;
    true
}

/// Developer rearm for a V2 child refund whose current state proves it is
/// unsent. The row must still match its configured ledger and SP and the exact
/// unresolved refund child in its confirmed parent ingress journal. This
/// changes only retry_count; transfer identity and principal liability remain.
pub fn rearm_unsent_v2_default_account_refund(
    state: &mut crate::state::State,
    caller: Principal,
    op_nonce: u128,
) -> Result<(), &'static str> {
    if caller == Principal::anonymous() || caller != state.developer_principal {
        return Err("only the developer can rearm a held V2 3USD refund");
    }
    let configured_ledger = state
        .three_pool_canister
        .ok_or("configured 3USD ledger is missing")?;
    let configured_pool = state
        .stability_pool_canister
        .ok_or("registered Stability Pool is missing")?;
    let refund = state
        .pending_3usd_refunds
        .get(&op_nonce)
        .copied()
        .ok_or("pending V2 3USD refund was not found")?;
    if refund.source != crate::state::ThreeUsdRefundSource::DefaultAccount
        || refund.parent_absorb_id.is_none()
        || refund.resolution.is_some()
        || refund.retry_count < crate::MAX_PENDING_RETRIES
        || refund.dispatch_submitted
        || refund.dispatch_block_index.is_some()
        || refund.dispatch_amount_e8s.is_some()
        || refund.dispatch_fee_e8s.is_some()
        || refund.ledger != configured_ledger
        || refund.stability_pool != configured_pool
        || !v2_default_account_refund_matches_parent(state, op_nonce, &refund)
    {
        return Err("3USD refund is not a capped, known-unsent V2 child for the configured ledger and pool");
    }
    let current = state
        .pending_3usd_refunds
        .get_mut(&op_nonce)
        .ok_or("pending V2 3USD refund disappeared")?;
    if *current != refund {
        return Err("pending V2 3USD refund changed before rearm");
    }
    current.retry_count = 0;
    Ok(())
}

/// Require the net hashed-account reserve floor, all unresolved legacy refund
/// principal, and the protocol-paid fee. `None` means the checked total
/// overflowed or source accounting is inconsistent, so the caller must hold.
pub fn three_usd_legacy_refund_fee_buffer_sufficient(
    state: &crate::state::State,
    ledger: Principal,
    balance_e8s: u128,
    fee_e8s: u64,
) -> Option<bool> {
    // `protocol_3usd_reserves` aggregates retained backing from both V1 hashed
    // and V2 default-account rails. Remove the V2 realized backing before
    // applying the aggregate floor to the V1 hashed account balance.
    let v2_default_account_backing = state
        .sp_three_usd_reserve_absorb_results_by_proof
        .values()
        .filter(|stored| {
            stored.ledger == ledger
                && stored.proof.ledger_kind
                    == crate::icrc3_proof::SpProofLedger::ThreePoolTransferDefault
        })
        .try_fold(0u128, |total, stored| {
            let realized = realized_three_usd_reserve_credit_e8s(
                stored.three_usd_amount_e8s,
                stored.icusd_debt_covered_e8s,
                stored.result.liquidated_debt,
            )?;
            total.checked_add(u128::from(realized))
        })?;
    let hashed_account_reserve_floor =
        u128::from(state.protocol_3usd_reserves).checked_sub(v2_default_account_backing)?
            .checked_sub(u128::from(state.borrower_3usd_reserves_by_ledger.values().copied().try_fold(0u64, |sum, value| sum.checked_add(value))?))?;
    let unresolved_refunds = state
        .pending_3usd_refunds
        .values()
        .filter(|refund| {
            refund.ledger == ledger
                && refund.source == crate::state::ThreeUsdRefundSource::LegacyHashedReserve
                && refund.resolution.is_none()
        })
        .try_fold(0u128, |total, refund| {
            total.checked_add(u128::from(refund.amount_e8s))
        })?;
    Some(
        hashed_account_reserve_floor
            .checked_add(unresolved_refunds)
            .and_then(|required| required.checked_add(u128::from(fee_e8s)))
            .is_some_and(|required| balance_e8s >= required),
    )
}

#[cfg(test)]
mod legacy_refund_fee_buffer_tests {
    use crate::icrc3_proof::{SpProofLedger, SpWritedownProof};
    use crate::state::{
        PendingThreeUsdRefund, State, StoredThreeUsdReserveAbsorbResult, ThreeUsdRefundSource,
    };
    use candid::Principal;

    #[test]
    fn fresh_legacy_refund_journals_full_principal_before_dispatch() {
        let pool = Principal::from_slice(&[2]);
        let ledger = Principal::from_slice(&[1]);
        let refund = super::new_legacy_three_usd_refund(pool, ledger, 100, 3, 4)
            .expect("valid refund entitlement must be journalable");

        assert_eq!(refund.stability_pool, pool);
        assert_eq!(refund.ledger, ledger);
        assert_eq!(refund.amount_e8s, 100);
        assert_eq!(refund.dispatch_amount_e8s, None);
        assert_eq!(refund.dispatch_fee_e8s, None);
        assert!(!refund.dispatch_submitted);
        assert!(refund.legacy_dispatch_retryable);
        assert_eq!(refund.resolution, None);
        assert!(super::new_legacy_three_usd_refund(pool, ledger, 0, 3, 4).is_none());
        assert!(super::new_legacy_three_usd_refund(pool, ledger, 100, 3, 0).is_none());
    }

    #[test]
    fn protocol_fee_must_be_surplus_to_principal_and_other_refund_liabilities() {
        let ledger = Principal::from_slice(&[1]);
        let row = PendingThreeUsdRefund {
            stability_pool: Principal::from_slice(&[2]),
            ledger,
            amount_e8s: 100,
            vault_id: 3,
            retry_count: 0,
            op_nonce: 4,
            source: ThreeUsdRefundSource::LegacyHashedReserve,
            parent_absorb_id: None,
            dispatch_amount_e8s: None,
            dispatch_fee_e8s: None,
            dispatch_submitted: false,
            legacy_dispatch_retryable: true,
            dispatch_block_index: None,
            resolution: None,
        };
        let mut state = State::default();
        state.protocol_3usd_reserves = 100;
        state.pending_3usd_refunds.insert(row.op_nonce, row);
        assert_eq!(
            super::three_usd_legacy_refund_fee_buffer_sufficient(&state, ledger, 202, 2),
            Some(true),
        );
        assert_eq!(
            super::three_usd_legacy_refund_fee_buffer_sufficient(&state, ledger, 101, 2),
            Some(false),
        );

        // The failed-pull refund is a separate liability from the tracked
        // reserve balance, so both principal amounts must remain backed.
        assert_eq!(
            super::three_usd_legacy_refund_fee_buffer_sufficient(&state, ledger, 102, 2),
            Some(false),
        );
    }

    #[test]
    fn partial_success_refund_is_additive_to_net_tracked_reserves() {
        let ledger = Principal::from_slice(&[1]);
        let pool = Principal::from_slice(&[2]);
        let refund = super::new_legacy_three_usd_refund(pool, ledger, 40, 3, 4)
            .expect("valid partial refund must be journalable");
        let mut state = State::default();
        state.protocol_3usd_reserves = 60;
        state.pending_3usd_refunds.insert(refund.op_nonce, refund);

        assert_eq!(
            super::three_usd_legacy_refund_fee_buffer_sufficient(&state, ledger, 102, 2),
            Some(true),
        );
        assert_eq!(
            super::three_usd_legacy_refund_fee_buffer_sufficient(&state, ledger, 101, 2),
            Some(false),
        );

        state.pending_3usd_refunds.get_mut(&refund.op_nonce).unwrap().resolution =
            Some(crate::state::ThreeUsdRefundResolution::ReceiptVerified {
                block_index: 77,
                fee_e8s: 2,
                reconciled_at_ns: 88,
            });
        assert_eq!(
            super::three_usd_legacy_refund_fee_buffer_sufficient(&state, ledger, 60, 0),
            Some(true),
        );
        assert_eq!(
            super::three_usd_legacy_refund_fee_buffer_sufficient(&state, ledger, 59, 0),
            Some(false),
        );
    }

    #[test]
    fn v2_default_account_backing_is_not_assigned_to_the_legacy_hashed_account() {
        let ledger = Principal::from_slice(&[1]);
        let pool = Principal::from_slice(&[2]);
        let proof = SpWritedownProof {
            block_index: 7,
            ledger_kind: SpProofLedger::ThreePoolTransferDefault,
            vault_id_memo: 3,
        };
        let mut state = State::default();
        // Net reserve backing includes 60 from V2's default account and 100
        // from V1's hashed account. V2's stored proof retains gross ingress 100.
        state.protocol_3usd_reserves = 160;
        state.sp_three_usd_reserve_absorb_results_by_proof.insert(
            (proof.ledger_kind, proof.block_index),
            StoredThreeUsdReserveAbsorbResult {
                caller: pool,
                vault_id: 3,
                absorb_id: 5,
                icusd_debt_covered_e8s: 100,
                three_usd_amount_e8s: 100,
                ledger,
                proof,
                result: crate::StabilityPoolLiquidationResult {
                    success: true,
                    vault_id: 3,
                    liquidated_debt: 60,
                    collateral_received: 50,
                    collateral_type: "ICP".into(),
                    block_index: 7,
                    fee: 0,
                    collateral_price_e8s: 100,
                },
            },
        );
        assert_eq!(
            super::three_usd_legacy_refund_fee_buffer_sufficient(&state, ledger, 102, 2),
            Some(true),
        );
        assert_eq!(
            super::three_usd_legacy_refund_fee_buffer_sufficient(&state, ledger, 101, 2),
            Some(false),
        );
    }
}

pub fn three_pool_canister_change_has_old_ledger_obligations(
    state: &crate::state::State,
    requested: Principal,
) -> bool {
    let Some(old_ledger) = state.three_pool_canister else {
        return false;
    };
    if old_ledger == requested {
        return false;
    }
    state.protocol_3usd_reserves > 0
        || matches!(
            &state.three_usd_reserve_v1_cutover,
            crate::state::ThreeUsdReserveV1Cutover::Quarantined
                | crate::state::ThreeUsdReserveV1Cutover::Retired
        )
        || state
            .pending_3usd_refunds
            .values()
            .any(|refund| refund.ledger == old_ledger && refund.resolution.is_none())
        || state
            .sp_three_usd_reserve_absorb_results_by_proof
            .values()
            .any(|result| result.ledger == old_ledger)
        || state
            .three_usd_reserve_ingress_journals
            .values()
            .any(|journal| {
                journal.request.ledger == old_ledger
                    && match &journal.phase {
                        crate::state::ThreeUsdReserveIngressPhase::SubmittedOrUnknown {
                            ..
                        }
                        | crate::state::ThreeUsdReserveIngressPhase::TransferConfirmed { .. }
                        | crate::state::ThreeUsdReserveIngressPhase::Absorbed { .. } => true,
                        crate::state::ThreeUsdReserveIngressPhase::FailedAfterTransfer {
                            ..
                        } => journal
                            .refund
                            .as_ref()
                            .is_none_or(|refund| refund.settled_receipt.is_none()),
                        _ => false,
                    }
            })
}

pub fn stability_pool_change_has_v2_obligations(
    state: &crate::state::State,
    requested: Principal,
) -> bool {
    let Some(old_pool) = state.stability_pool_canister else {
        return false;
    };
    if old_pool == requested {
        return false;
    }
    state.three_usd_reserve_ingress_enabled
        || matches!(
            &state.three_usd_reserve_v1_cutover,
            crate::state::ThreeUsdReserveV1Cutover::Quarantined
        )
        || state
            .three_usd_reserve_ingress_journals
            .iter()
            .any(|(key, journal)| {
                key.stability_pool == old_pool
                    && match &journal.phase {
                        crate::state::ThreeUsdReserveIngressPhase::AdmissionPending
                        | crate::state::ThreeUsdReserveIngressPhase::SubmittedOrUnknown {
                            ..
                        }
                        | crate::state::ThreeUsdReserveIngressPhase::TransferConfirmed { .. }
                        | crate::state::ThreeUsdReserveIngressPhase::Absorbed { .. } => true,
                        crate::state::ThreeUsdReserveIngressPhase::FailedAfterTransfer {
                            ..
                        } => journal
                            .refund
                            .as_ref()
                            .is_none_or(|refund| refund.settled_receipt.is_none()),
                        crate::state::ThreeUsdReserveIngressPhase::PreTransferRejected {
                            ..
                        }
                        | crate::state::ThreeUsdReserveIngressPhase::NoTransferProven { .. } => {
                            false
                        }
                    }
            })
        || state
            .sp_three_usd_reserve_absorb_results_by_proof
            .values()
            .any(|result| result.caller == old_pool)
        || state
            .pending_3usd_refunds
            .values()
            .any(|refund| refund.stability_pool == old_pool && refund.resolution.is_none())
        // The fallback aggregate is keyed by collateral, not by the pool
        // principal that was configured when the share accrued. Keep the old
        // route bound until those liabilities are admitted into exact mint
        // journal rows; otherwise rotation could send A's accrued share to B.
        || state
            .pending_stability_pool_interest_fallback_e8s
            .values()
            .any(|amount_e8s| *amount_e8s > 0)
}

thread_local! {
    static THREE_USD_INGRESS_IN_FLIGHT:
        std::cell::RefCell<std::collections::BTreeSet<crate::state::ThreeUsdReserveIngressKey>> =
        std::cell::RefCell::new(std::collections::BTreeSet::new());
    static THREE_USD_INGRESS_ADMISSION_IN_FLIGHT: std::cell::Cell<bool> = std::cell::Cell::new(false);
}

/// Serializes V2 pre-pull liquidity checks so two new ingresses cannot both
/// consume the same protocol-funded refund-fee buffer across inter-canister awaits.
pub struct ThreeUsdReserveIngressAdmissionGuard;

impl ThreeUsdReserveIngressAdmissionGuard {
    pub fn try_acquire() -> Option<Self> {
        THREE_USD_INGRESS_ADMISSION_IN_FLIGHT.with(|active| {
            if active.replace(true) { None } else { Some(Self) }
        })
    }
}

impl Drop for ThreeUsdReserveIngressAdmissionGuard {
    fn drop(&mut self) {
        THREE_USD_INGRESS_ADMISSION_IN_FLIGHT.with(|active| active.set(false));
    }
}

fn try_acquire_three_usd_default_account_guard(
    ledger: Principal,
    from_subaccount: Option<[u8; 32]>,
) -> Result<Option<ThreeUsdReserveIngressAdmissionGuard>, TransferError> {
    let protects_three_usd_default = from_subaccount.is_none()
        && crate::state::read_state(|s| s.three_pool_canister == Some(ledger));
    if protects_three_usd_default {
        ThreeUsdReserveIngressAdmissionGuard::try_acquire()
            .map(Some)
            .ok_or_else(|| TransferError::GenericError {
                error_code: Nat::from(0u8),
                message: "3USD default-account transfer is held by an active reserve admission/refund".into(),
            })
    } else {
        Ok(None)
    }
}

pub struct ThreeUsdReserveIngressGuard(crate::state::ThreeUsdReserveIngressKey);

impl ThreeUsdReserveIngressGuard {
    pub fn try_acquire(key: &crate::state::ThreeUsdReserveIngressKey) -> Option<Self> {
        THREE_USD_INGRESS_IN_FLIGHT.with(|keys| {
            keys.borrow_mut().insert(key.clone()).then(|| Self(key.clone()))
        })
    }
}

impl Drop for ThreeUsdReserveIngressGuard {
    fn drop(&mut self) {
        THREE_USD_INGRESS_IN_FLIGHT.with(|keys| {
            keys.borrow_mut().remove(&self.0);
        });
    }
}

fn handle_transfer_outcome(
    ledger: Principal,
    outer: Result<Result<Nat, TransferError>, (i32, String)>,
    receipt: Option<crate::state::UnsupportedIcrcReceipt>,
) -> Result<u64, TransferError> {
    match outer {
        Ok(Ok(block)) => match block.0.to_u64() {
            Some(block) => Ok(block),
            None => {
                if let Some(receipt) = receipt {
                    record_unsupported_icrc_receipt(receipt, block);
                }
                Err(TransferError::GenericError {
                    error_code: Nat::from(0u8),
                    message: unsupported_icrc_receipt_message("transfer"),
                })
            }
        },
        Ok(Err(TransferError::Duplicate { duplicate_of })) => {
            let block = match duplicate_of.0.to_u64() {
                Some(block) => block,
                None => {
                    if let Some(receipt) = receipt {
                        record_unsupported_icrc_receipt(receipt, duplicate_of);
                    }
                    return Err(TransferError::GenericError {
                        error_code: Nat::from(0u8),
                        message: unsupported_icrc_receipt_message("duplicate transfer"),
                    });
                }
            };
            log!(DEBUG,
                "[transfer_idempotent] ledger {} reported Duplicate; treating as success (block {})",
                ledger, block
            );
            Ok(block)
        }
        Ok(Err(TransferError::BadFee { expected_fee })) => {
            if let Some(fee) = expected_fee.0.to_u64() {
                log!(DEBUG,
                    "[transfer_idempotent] ledger {} returned BadFee (expected {}), refreshing cache",
                    ledger, fee
                );
                set_cached_fee(ledger, fee);
            } else {
                log!(DEBUG,
                    "[transfer_idempotent] ledger {} returned an out-of-range BadFee; leaving the fee cache unchanged",
                    ledger
                );
            }
            Err(TransferError::BadFee { expected_fee })
        }
        Ok(Err(other)) => Err(other),
        Err((code, msg)) => Err(TransferError::GenericError {
            error_code: Nat::from(code.max(0) as u64),
            message: msg,
        }),
    }
}

fn handle_transfer_from_outcome(
    ledger: Principal,
    outer: Result<Result<Nat, TransferFromError>, (i32, String)>,
    receipt: Option<crate::state::UnsupportedIcrcReceipt>,
) -> Result<u64, TransferFromError> {
    match outer {
        Ok(Ok(block)) => match block.0.to_u64() {
            Some(block) => Ok(block),
            None => {
                if let Some(receipt) = receipt {
                    record_unsupported_icrc_receipt(receipt, block);
                }
                Err(TransferFromError::GenericError {
                    error_code: Nat::from(0u8),
                    message: unsupported_icrc_receipt_message("transfer_from"),
                })
            }
        },
        Ok(Err(TransferFromError::Duplicate { duplicate_of })) => {
            let block = match duplicate_of.0.to_u64() {
                Some(block) => block,
                None => {
                    if let Some(receipt) = receipt {
                        record_unsupported_icrc_receipt(receipt, duplicate_of);
                    }
                    return Err(TransferFromError::GenericError {
                        error_code: Nat::from(0u8),
                        message: unsupported_icrc_receipt_message("duplicate transfer_from"),
                    });
                }
            };
            log!(DEBUG,
                "[transfer_from_idempotent] ledger {} reported Duplicate; treating as success (block {})",
                ledger, block
            );
            Ok(block)
        }
        Ok(Err(TransferFromError::BadFee { expected_fee })) => {
            if let Some(fee) = expected_fee.0.to_u64() {
                log!(DEBUG,
                    "[transfer_from_idempotent] ledger {} returned BadFee (expected {}), refreshing cache",
                    ledger, fee
                );
                set_cached_fee(ledger, fee);
            } else {
                log!(DEBUG,
                    "[transfer_from_idempotent] ledger {} returned an out-of-range BadFee; leaving the fee cache unchanged",
                    ledger
                );
            }
            Err(TransferFromError::BadFee { expected_fee })
        }
        Ok(Err(other)) => Err(other),
        Err((code, msg)) => Err(TransferFromError::GenericError {
            error_code: Nat::from(code.max(0) as u64),
            message: msg,
        }),
    }
}

/// Represents an error from a management canister call
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallError {
    method: String,
    reason: Reason,
}

impl CallError {
    /// Returns the name of the method that resulted in this error.
    pub fn method(&self) -> &str {
        &self.method
    }

    /// Returns the failure reason.
    pub fn reason(&self) -> &Reason {
        &self.reason
    }
}

impl fmt::Display for CallError {
    fn fmt(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            fmt,
            "management call '{}' failed: {}",
            self.method, self.reason
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// The reason for the management call failure.
pub enum Reason {
    /// Failed to send a signature request because the local output queue is
    /// full.
    QueueIsFull,
    /// The canister does not have enough cycles to submit the request.
    OutOfCycles,
    /// The call failed with an error.
    CanisterError(String),
    /// The management canister rejected the signature request (not enough
    /// cycles, the ECDSA subnet is overloaded, etc.).
    Rejected(String),
}

impl fmt::Display for Reason {
    fn fmt(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QueueIsFull => write!(fmt, "the canister queue is full"),
            Self::OutOfCycles => write!(fmt, "the canister is out of cycles"),
            Self::CanisterError(msg) => write!(fmt, "canister error: {}", msg),
            Self::Rejected(msg) => {
                write!(fmt, "the management canister rejected the call: {}", msg)
            }
        }
    }
}

/// Request XRC's latest available ICP/USD bar. The returned source timestamp
/// still has to pass the separate freshness check before publication.
fn icp_price_request() -> GetExchangeRateRequest {
    let icp = Asset {
        symbol: "ICP".to_string(),
        class: AssetClass::Cryptocurrency,
    };
    let usd = Asset {
        symbol: "USD".to_string(), 
        class: AssetClass::FiatCurrency,
    };

    GetExchangeRateRequest {
        base_asset: icp,
        quote_asset: usd,
        timestamp: None,
    }
}

/// Query the XRC canister to retrieve the latest available ICP/USD price.
/// https://github.com/dfinity/exchange-rate-canister
pub async fn fetch_icp_price() -> Result<GetExchangeRateResult, String> {
    const XRC_CALL_COST_CYCLES: u64 = 1_000_000_000;

    let args = icp_price_request();

    let xrc_principal = read_state(|s| s.xrc_principal);

    let res_xrc: Result<(GetExchangeRateResult,), _> = ic_cdk::api::call::call_with_payment(
        xrc_principal,
        "get_exchange_rate",
        (args.clone(),),  // Clone args for logging
        XRC_CALL_COST_CYCLES,
    )
    .await;

    // Add detailed logging
    match &res_xrc {
        Ok((xr,)) => {
            log!(DEBUG, "[fetch_icp_price] XRC request args: {:?}", args);
            log!(DEBUG, "[fetch_icp_price] XRC response: {:?}", xr);
            Ok(xr.clone())
        }
        Err((code, msg)) => {
            log!(DEBUG, "[fetch_icp_price] XRC request args: {:?}", args);
            log!(DEBUG, "[fetch_icp_price] XRC error code: {:?}, message: {}", code, msg);  // Changed to {:?}
            Err(format!(
                "Error while calling XRC canister ({:?}): {:?}",  // Changed to {:?}
                code, msg
            ))
        }
    }
}

#[cfg(test)]
mod icp_price_request_tests {
    use super::icp_price_request;
    use ic_xrc_types::AssetClass;

    #[test]
    fn requests_latest_icp_usd_bar_without_forcing_previous_minute() {
        let request = icp_price_request();
        assert_eq!(request.base_asset.symbol, "ICP");
        assert_eq!(request.base_asset.class, AssetClass::Cryptocurrency);
        assert_eq!(request.quote_asset.symbol, "USD");
        assert_eq!(request.quote_asset.class, AssetClass::FiatCurrency);
        assert_eq!(request.timestamp, None);
    }
}

/// Fetch USDT/USD or USDC/USD price from the XRC canister.
/// Used on-demand for depeg protection on ckstable operations.
pub async fn fetch_stable_price(symbol: &str) -> Result<GetExchangeRateResult, String> {
    const XRC_CALL_COST_CYCLES: u64 = 1_000_000_000;
    const XRC_MARGIN_SEC: u64 = 60;

    let stable = Asset {
        symbol: symbol.to_string(),
        class: AssetClass::Cryptocurrency,
    };
    let usd = Asset {
        symbol: "USD".to_string(),
        class: AssetClass::FiatCurrency,
    };

    let timestamp_sec = ic_cdk::api::time() / crate::SEC_NANOS - XRC_MARGIN_SEC;

    let args = GetExchangeRateRequest {
        base_asset: stable,
        quote_asset: usd,
        timestamp: Some(timestamp_sec),
    };

    let xrc_principal = read_state(|s| s.xrc_principal);

    let res_xrc: Result<(GetExchangeRateResult,), _> = ic_cdk::api::call::call_with_payment(
        xrc_principal,
        "get_exchange_rate",
        (args.clone(),),
        XRC_CALL_COST_CYCLES,
    )
    .await;

    match &res_xrc {
        Ok((xr,)) => {
            log!(DEBUG, "[fetch_stable_price] XRC request for {}: {:?}", symbol, args);
            log!(DEBUG, "[fetch_stable_price] XRC response: {:?}", xr);
            Ok(xr.clone())
        }
        Err((code, msg)) => {
            log!(DEBUG, "[fetch_stable_price] XRC error for {}: {:?}, message: {}", symbol, code, msg);
            Err(format!(
                "Error fetching {} price from XRC ({:?}): {:?}",
                symbol, code, msg
            ))
        }
    }
}

/// Minimal subset of WaterNeuron's CanisterInfo response.
/// Candid deserialization ignores unknown fields, so we only define what we need.
#[derive(candid::CandidType, serde::Deserialize)]
struct LstCanisterInfo {
    exchange_rate: u64,
}

/// Wave-14a follow-up: compute the final price for an `LstWrapped`
/// collateral from already-fetched inputs. Pure function — does not call
/// XRC or the LST canister.
///
/// Previously, `fetch_collateral_price` issued its own XRC
/// `get_exchange_rate` call for the LST's `base_asset` (e.g. ICP/USD for
/// nICP) even though `xrc::fetch_icp_rate` had just cached the same rate.
/// That duplicated the ~1B-cycle XRC round-trip per LST collateral per
/// refresh tick and also doubled every CDP-14 source-count rejection
/// event (one tagged ICP, a paired one tagged nICP). The duplicated call
/// produced no extra information: the price of nICP is mechanically
/// derived from the ICP price, WaterNeuron's redemption rate, and the
/// configured haircut.
///
/// Returns `None` if any input would yield a non-positive / non-finite
/// price:
///   * `wn_exchange_rate == 0` (LST canister unhealthy or not yet
///     initialized — refuse to publish a price; cached value stays in
///     place).
///   * `haircut < 0` or `haircut >= 1` (misconfiguration).
///   * `underlying_rate <= 0` (no upstream price available).
///
/// `wn_exchange_rate` is the LST canister's `exchange_rate` field, scaled
/// by E8S. For WaterNeuron's nICP this represents "nICP minted per ICP
/// staked", so the multiplier `E8S / wn_exchange_rate` converts an
/// underlying ICP price into the equivalent nICP price (1 nICP redeems
/// for `1 / multiplier` ICP).
pub fn compute_lst_wrapped_price(
    underlying_rate: rust_decimal::Decimal,
    wn_exchange_rate: u64,
    haircut: f64,
) -> Option<rust_decimal::Decimal> {
    use rust_decimal::prelude::FromPrimitive;
    use rust_decimal::Decimal;

    if wn_exchange_rate == 0 {
        return None;
    }
    if underlying_rate <= Decimal::ZERO {
        return None;
    }
    let haircut_dec = Decimal::from_f64(haircut)?;
    if haircut_dec < Decimal::ZERO || haircut_dec >= Decimal::ONE {
        return None;
    }
    let multiplier = Decimal::from(crate::E8S) / Decimal::from(wn_exchange_rate);
    let adjusted = underlying_rate * multiplier * (Decimal::ONE - haircut_dec);
    if adjusted <= Decimal::ZERO {
        return None;
    }
    Some(adjusted)
}

/// Refresh one LstWrapped price against a specific accepted ICP source timestamp.
/// Every timer, on-demand caller, and ICP-coupled caller passes through this
/// shared in-flight guard and the same post-await source/timestamp checks.
pub(crate) async fn refresh_lst_wrapped_price_for_icp_timestamp(
    collateral_type: Principal,
    expected_icp_timestamp_ns: u64,
) -> LstPriceRefreshOutcome {
    refresh_lst_with_one_catch_up(
        collateral_type,
        expected_icp_timestamp_ns,
        refresh_lst_wrapped_price_once,
        || read_state(|state| state.last_icp_timestamp),
    )
    .await
}

async fn refresh_lst_wrapped_price_once(
    collateral_type: Principal,
    expected_icp_timestamp_ns: u64,
) -> LstPriceRefreshOutcome {
    use crate::state::{mutate_state, PriceSource};
    use ic_canister_log::log;
    use crate::logs::TRACE_XRC;
    use rust_decimal::prelude::FromPrimitive;

    let Some(_guard) = LstPriceFetchGuard::try_acquire(collateral_type) else {
        return LstPriceRefreshOutcome::InFlight;
    };

    let snapshot = read_state(|state| {
        let Some(config) = state.get_collateral_config(&collateral_type) else {
            return Err(LstPriceRefreshOutcome::NotLstWrapped);
        };
        let icp_rate = state.last_icp_rate.map(|rate| rate.0);
        lst_refresh_preflight(
            state.last_icp_timestamp,
            expected_icp_timestamp_ns,
            icp_rate.is_some(),
            config.last_price_timestamp,
        )?;
        let icp_rate = icp_rate.ok_or(LstPriceRefreshOutcome::NoIcpPrice)?;
        let source = config.price_source.clone();
        let PriceSource::LstWrapped {
            base_asset,
            rate_canister_id,
            rate_method,
            haircut,
            ..
        } = &source
        else {
            return Err(LstPriceRefreshOutcome::NotLstWrapped);
        };
        if base_asset != "ICP" {
            return Err(LstPriceRefreshOutcome::UnsupportedUnderlying);
        }
        Ok((icp_rate, source.clone(), *rate_canister_id, rate_method.clone(), *haircut))
    });
    let (icp_rate, source, rate_canister_id, rate_method, haircut) = match snapshot {
        Ok(snapshot) => snapshot,
        Err(outcome) => return outcome,
    };

    let rate_result: Result<(LstCanisterInfo,), _> =
        ic_cdk::call(rate_canister_id, rate_method.as_str(), ()).await;
    let info = match rate_result {
        Ok((info,)) => info,
        Err((code, msg)) => {
            log!(
                TRACE_XRC,
                "[fetch_collateral_price] LstWrapped rate canister error for {}: {:?} {}",
                collateral_type,
                code,
                msg
            );
            return LstPriceRefreshOutcome::RateCallFailed;
        }
    };

    let Some(final_rate) = compute_lst_wrapped_price(icp_rate, info.exchange_rate, haircut) else {
        log!(
            TRACE_XRC,
            "[fetch_collateral_price] LstWrapped {}: compute returned None (underlying={}, wn_rate={}, haircut={})",
            collateral_type,
            icp_rate,
            info.exchange_rate,
            haircut
        );
        return LstPriceRefreshOutcome::InvalidRate;
    };
    use rust_decimal::prelude::ToPrimitive;
    let Some(final_rate_f64) = final_rate.to_f64().filter(|value| value.is_finite() && *value > 0.0) else {
        return LstPriceRefreshOutcome::InvalidRate;
    };

    // Revalidate the exact underlying sample and config in the same synchronous
    // state mutation that publishes. A delayed callback can never overwrite a
    // newer ICP observation or a changed LST price-source configuration.
    let published = mutate_state(|state| {
        let Some(config) = state.get_collateral_config(&collateral_type) else {
            return false;
        };
        if lst_publication_preflight(
            state.last_icp_timestamp,
            expected_icp_timestamp_ns,
            config.price_source == source,
            config.last_price_timestamp,
        )
        .is_err()
            || !crate::xrc::source_timestamp_is_fresh(
                expected_icp_timestamp_ns,
                ic_cdk::api::time(),
            )
        {
            return false;
        }
        if !crate::xrc::check_price_sanity_band_at_source(
            state,
            &collateral_type,
            Some(&source),
            expected_icp_timestamp_ns,
            final_rate_f64,
        ) {
            return false;
        }
        state.on_collateral_price_change(&collateral_type, final_rate_f64);
        if let Some(config) = state.collateral_configs.get_mut(&collateral_type) {
            config.last_price_timestamp = Some(expected_icp_timestamp_ns);
        }
        true
    });
    if !published {
        return if read_state(|state| {
            state.last_icp_timestamp != Some(expected_icp_timestamp_ns)
        }) {
            LstPriceRefreshOutcome::IcpTimestampChanged
        } else if read_state(|state| {
            state
                .get_collateral_config(&collateral_type)
                .is_some_and(|config| config.price_source != source)
        }) {
            LstPriceRefreshOutcome::ConfigurationChanged
        } else if read_state(|state| {
            state
                .get_collateral_config(&collateral_type)
                .and_then(|config| config.last_price_timestamp)
                .is_some_and(|timestamp| timestamp >= expected_icp_timestamp_ns)
        }) {
            LstPriceRefreshOutcome::AlreadyCurrent
        } else {
            LstPriceRefreshOutcome::SanityRejected
        };
    }

    crate::event::record_price_update(
        collateral_type,
        final_rate,
        expected_icp_timestamp_ns,
    );
    LstPriceRefreshOutcome::Published
}

/// Generic price fetch for any collateral type using its PriceSource config.
/// Routes to XRC, CoinGecko HTTPS outcall, or LstWrapped depending on config.
pub async fn fetch_collateral_price(collateral_type: Principal) {
    use crate::state::{mutate_state, PriceSource, XrcAssetClass};
    use ic_canister_log::log;
    use crate::logs::TRACE_XRC;
    use rust_decimal::prelude::FromPrimitive;

    let price_source = read_state(|s| {
        s.get_collateral_config(&collateral_type).map(|c| c.price_source.clone())
    });

    let price_source = match price_source {
        Some(ps) => ps,
        None => {
            log!(TRACE_XRC, "[fetch_collateral_price] No config for {}", collateral_type);
            return;
        }
    };

    // LstWrapped prices derive from the cached ICP sample. The shared helper
    // skips already-current samples before making the LST rate-canister call.
    if matches!(&price_source, PriceSource::LstWrapped { .. }) {
        if let Some(timestamp_ns) = read_state(|s| s.last_icp_timestamp) {
            let outcome = refresh_lst_wrapped_price_for_icp_timestamp(collateral_type, timestamp_ns).await;
            if !matches!(outcome, LstPriceRefreshOutcome::Published | LstPriceRefreshOutcome::AlreadyCurrent) {
                log!(
                    TRACE_XRC,
                    "[fetch_collateral_price] LstWrapped refresh for {} did not publish: {:?}",
                    collateral_type,
                    outcome
                );
            }
        } else {
            log!(
                TRACE_XRC,
                "[fetch_collateral_price] LstWrapped {} has no cached ICP price yet",
                collateral_type
            );
        }
        return;
    }

    let now_ns = ic_cdk::api::time();
    let Some(_paid_refresh_lease) = crate::xrc::try_acquire_collateral_price_refresh(
        collateral_type,
        &price_source,
        now_ns,
    ) else {
        log!(
            TRACE_XRC,
            "[fetch_collateral_price] suppressing duplicate paid refresh for {} in this source bar",
            collateral_type
        );
        return;
    };

    // CoinGecko variant uses HTTPS outcalls — completely separate path from XRC
    if let PriceSource::CoinGecko { ref coin_id, ref vs_currency } = price_source {
        let result = fetch_coingecko_price(coin_id, vs_currency).await;
        match result {
            Some(sample) => {
                let now_ns = ic_cdk::api::time();
                if !crate::xrc::source_timestamp_is_fresh(sample.updated_at_ns, now_ns) {
                    log!(
                        TRACE_XRC,
                        "[fetch_collateral_price] CoinGecko {} source timestamp {} is stale or future",
                        coin_id,
                        sample.updated_at_ns
                    );
                    return;
                }
                let ts_nanos = sample.updated_at_ns;
                log!(
                    TRACE_XRC,
                    "[fetch_collateral_price] CoinGecko {} price: {} at {}",
                    coin_id, sample.price, ts_nanos
                );
                // Wave-5 LIQ-007: gate every accepted price through the sanity band
                // (rejects single outliers, accepts after N consecutive confirmations).
                // Fresh samples must reach this gate even if the local cache is
                // younger than its reuse window: outlier confirmations require
                // source observations spaced at least five minutes apart.
                let accepted = mutate_state(|s| {
                    if !crate::xrc::accept_price_at_source(
                        s,
                        &collateral_type,
                        Some(&price_source),
                        ts_nanos,
                        sample.price,
                        ic_cdk::api::time(),
                    ) {
                        return false;
                    }
                    s.on_collateral_price_change(&collateral_type, sample.price);
                    if let Some(config) = s.collateral_configs.get_mut(&collateral_type) {
                        config.last_price_timestamp = Some(ts_nanos);
                    }
                    if let Some(price_dec) = rust_decimal::Decimal::from_f64(sample.price) {
                        crate::event::record_price_update(collateral_type, price_dec, ts_nanos);
                    }
                    true
                });
                if !accepted {
                    log!(
                        TRACE_XRC,
                        "[fetch_collateral_price] rejecting outlier CoinGecko price {} for {}; awaiting confirmation",
                        sample.price, coin_id
                    );
                    return;
                }
            }
            None => {
                log!(TRACE_XRC, "[fetch_collateral_price] CoinGecko failed for {}", coin_id);
            }
        }
        return;
    }

    // XRC-based path (only the `Xrc` variant reaches here now —
    // `LstWrapped` is handled above without an XRC call, and `CoinGecko`
    // is handled in its own branch).
    const XRC_CALL_COST_CYCLES: u64 = 1_000_000_000;
    const XRC_MARGIN_SEC: u64 = 60;

    let (base_asset, base_asset_class, quote_asset, quote_asset_class) = match &price_source {
        PriceSource::Xrc { base_asset, base_asset_class, quote_asset, quote_asset_class } => {
            (base_asset.clone(), base_asset_class.clone(), quote_asset.clone(), quote_asset_class.clone())
        }
        PriceSource::LstWrapped { .. } => unreachable!(), // handled above
        PriceSource::CoinGecko { .. } => unreachable!(), // handled above
    };

    let base = Asset {
        symbol: base_asset.clone(),
        class: match base_asset_class {
            XrcAssetClass::Cryptocurrency => AssetClass::Cryptocurrency,
            XrcAssetClass::FiatCurrency => AssetClass::FiatCurrency,
        },
    };
    let quote = Asset {
        symbol: quote_asset.clone(),
        class: match quote_asset_class {
            XrcAssetClass::Cryptocurrency => AssetClass::Cryptocurrency,
            XrcAssetClass::FiatCurrency => AssetClass::FiatCurrency,
        },
    };

    let timestamp_sec = ic_cdk::api::time() / crate::SEC_NANOS - XRC_MARGIN_SEC;

    let args = GetExchangeRateRequest {
        base_asset: base,
        quote_asset: quote,
        timestamp: Some(timestamp_sec),
    };

    let xrc_principal = read_state(|s| s.xrc_principal);

    let res_xrc: Result<(GetExchangeRateResult,), _> = ic_cdk::api::call::call_with_payment(
        xrc_principal,
        "get_exchange_rate",
        (args.clone(),),
        XRC_CALL_COST_CYCLES,
    )
    .await;

    let underlying_rate = match res_xrc {
        Ok((GetExchangeRateResult::Ok(exchange_rate_result),)) => {
            // Wave-14a CDP-14: source-floor gate for non-ICP collaterals.
            // Same rationale as the ICP path: a thin aggregation is cheaper
            // to manipulate. Emits OracleSourceCountInsufficient and skips
            // the price update; cached price stays in place. The CDP-01
            // consecutive-failure counter is intentionally NOT mutated here
            // (it tracks ICP-only). Per-collateral oracle health is observed
            // via the event count rather than a global circuit breaker.
            let num_sources =
                exchange_rate_result.metadata.base_asset_num_received_rates as u32;
            // Wave-14a CDP-14 follow-up: resolve the per-collateral
            // override (defaults to the global floor when unset). For
            // assets with genuinely thin CEX coverage (e.g. XAUT, which
            // only trades on a handful of exchanges), an admin can drop
            // the floor to 2 via `set_collateral_min_xrc_sources`
            // without weakening the gate for other collaterals.
            let floor = read_state(|s| {
                s.get_collateral_config(&collateral_type)
                    .map(|c| c.effective_min_xrc_sources(s.min_xrc_sources_used))
                    .unwrap_or(s.min_xrc_sources_used)
            });
            if !crate::xrc::xrc_metadata_meets_source_floor(num_sources, floor) {
                log!(
                    TRACE_XRC,
                    "[fetch_collateral_price] rejecting {} rate {}: only {} XRC sources (floor {})",
                    base_asset,
                    exchange_rate_result.rate,
                    num_sources,
                    floor
                );
                crate::storage::record_event(&crate::event::Event::OracleSourceCountInsufficient {
                    collateral_type,
                    num_sources,
                    min_required: floor,
                    timestamp: ic_cdk::api::time(),
                });
                None
            } else {
                let Some(rate) = crate::xrc::xrc_rate_to_decimal(
                    exchange_rate_result.rate,
                    exchange_rate_result.metadata.decimals,
                ) else {
                    log!(
                        TRACE_XRC,
                        "[fetch_collateral_price] rejecting invalid rate/decimals for {}: rate={} decimals={}",
                        base_asset,
                        exchange_rate_result.rate,
                        exchange_rate_result.metadata.decimals
                    );
                    return;
                };

                log!(
                    TRACE_XRC,
                    "[fetch_collateral_price] {} rate: {} at timestamp: {}",
                    base_asset, rate, exchange_rate_result.timestamp
                );

                let Some(ts_nanos) = crate::xrc::xrc_timestamp_secs_to_ns(
                    exchange_rate_result.timestamp,
                )
                .filter(|ts| crate::xrc::source_timestamp_is_fresh(*ts, ic_cdk::api::time()))
                else {
                    log!(
                        TRACE_XRC,
                        "[fetch_collateral_price] rejecting stale, future, or overflowing {} timestamp {}",
                        base_asset,
                        exchange_rate_result.timestamp
                    );
                    return;
                };

                Some((rate, ts_nanos))
            }
        }
        Ok((GetExchangeRateResult::Err(error),)) => {
            log!(TRACE_XRC, "[fetch_collateral_price] XRC error for {}: {:?}", base_asset, error);
            None
        }
        Err((code, msg)) => {
            log!(TRACE_XRC, "[fetch_collateral_price] Call error for {}: {:?} {}", base_asset, code, msg);
            None
        }
    };

    let Some((rate, ts_nanos)) = underlying_rate else { return };

    // Only the plain `Xrc` variant reaches here — `LstWrapped` is handled
    // above without re-fetching from XRC, and `CoinGecko` has its own
    // early-return branch.
    let final_rate = rate;

    // Wave-5 LIQ-007: gate every accepted price through the sanity band.
    let final_rate_f64 = match final_rate.to_f64() {
        Some(v) if v.is_finite() && v > 0.0 => v,
        _ => {
            log!(
                TRACE_XRC,
                "[fetch_collateral_price] {}: dropping non-positive/non-finite final rate {}",
                base_asset, final_rate
            );
            return;
        }
    };
    let accepted = mutate_state(|s| {
        let Some(config) = s.get_collateral_config(&collateral_type) else {
            return false;
        };
        if config.price_source != price_source
            || config.last_price_timestamp.is_some_and(|last_ts| last_ts >= ts_nanos)
        {
            return false;
        }
        if !crate::xrc::accept_price_at_source(
            s,
            &collateral_type,
            Some(&price_source),
            ts_nanos,
            final_rate_f64,
            ic_cdk::api::time(),
        ) {
            return false;
        }
        s.on_collateral_price_change(&collateral_type, final_rate_f64);
        if let Some(config) = s.collateral_configs.get_mut(&collateral_type) {
            config.last_price_timestamp = Some(ts_nanos);
        }
        crate::event::record_price_update(collateral_type, final_rate, ts_nanos);
        true
    });
    if !accepted {
        log!(
            TRACE_XRC,
            "[fetch_collateral_price] rejecting outlier {} rate {} for {}; awaiting confirmation",
            base_asset, final_rate_f64, collateral_type
        );
        return;
    }

}

#[derive(Clone, Copy, Debug, PartialEq)]
struct CoinGeckoPriceSample {
    price: f64,
    updated_at_ns: u64,
}

fn parse_coingecko_price_sample(
    body: &str,
    coin_id: &str,
    vs_currency: &str,
) -> Option<CoinGeckoPriceSample> {
    let json: serde_json::Value = serde_json::from_str(body).ok()?;
    let coin = json.get(coin_id)?;
    let price = coin.get(vs_currency)?.as_f64()?;
    if !price.is_finite() || price <= 0.0 {
        return None;
    }
    let updated_at_ns = coin
        .get("last_updated_at")?
        .as_u64()?
        .checked_mul(crate::SEC_NANOS)?;
    Some(CoinGeckoPriceSample { price, updated_at_ns })
}

/// Old CoinGecko snapshots recorded local fetch time, while fresh samples now
/// record provider time. Invalidate only those timestamps on upgrade so the
/// next price-sensitive operation fetches a provider-timestamped sample.
pub fn invalidate_legacy_coingecko_cache_timestamps(
    state: &mut crate::state::State,
) -> usize {
    state
        .collateral_configs
        .values_mut()
        .filter_map(|config| {
            (matches!(
                &config.price_source,
                crate::state::PriceSource::CoinGecko { .. }
            ) && config.last_price_timestamp.take().is_some())
            .then_some(())
        })
        .count()
}

/// Fetch a token price and provider update time from the CoinGecko
/// simple/price API via HTTPS outcall.
async fn fetch_coingecko_price(coin_id: &str, vs_currency: &str) -> Option<CoinGeckoPriceSample> {
    use ic_cdk::api::management_canister::http_request::{
        http_request, CanisterHttpRequestArgument, HttpHeader, HttpMethod,
        TransformContext,
    };
    use ic_canister_log::log;
    use crate::logs::TRACE_XRC;

    // Response body is small (~50 bytes) but headers can be large (~2-3 KB).
    // IC counts headers + body against this limit before transform strips headers.
    const MAX_RESPONSE_BYTES: u64 = 4096;
    // HTTPS outcall cost: base 49_140_000 + 5_200 per request byte + 10_400 per response byte
    // Plus per-node scaling. 100M gives comfortable headroom for 13-node subnets.
    const OUTCALL_CYCLES: u128 = 100_000_000;

    let url = format!(
        "https://api.coingecko.com/api/v3/simple/price?ids={}&vs_currencies={}&include_last_updated_at=true",
        coin_id, vs_currency
    );

    let request = CanisterHttpRequestArgument {
        url,
        max_response_bytes: Some(MAX_RESPONSE_BYTES),
        method: HttpMethod::GET,
        headers: vec![
            HttpHeader {
                name: "Accept".to_string(),
                value: "application/json".to_string(),
            },
        ],
        body: None,
        transform: Some(TransformContext::from_name(
            "coingecko_transform".to_string(),
            vec![],
        )),
    };

    let result = http_request(request, OUTCALL_CYCLES).await;

    match result {
        Ok((response,)) => {
            let status = response.status.0.to_u64().unwrap_or(0);
            if status != 200 {
                log!(TRACE_XRC, "[coingecko] HTTP {} for {}", status, coin_id);
                return None;
            }

            let body = String::from_utf8(response.body).ok()?;
            parse_coingecko_price_sample(&body, coin_id, vs_currency)
        }
        Err((code, msg)) => {
            log!(TRACE_XRC, "[coingecko] Outcall error for {}: {:?} {}", coin_id, code, msg);
            None
        }
    }
}

#[cfg(test)]
mod coingecko_source_timestamp_tests {
    use super::{invalidate_legacy_coingecko_cache_timestamps, parse_coingecko_price_sample};
    use crate::state::{PriceSource, State};
    use crate::InitArg;
    use candid::Principal;

    #[test]
    fn parser_requires_provider_update_time_and_checks_nanosecond_conversion() {
        let sample = parse_coingecko_price_sample(
            r#"{"coin":{"usd":150.0,"last_updated_at":1700000000}}"#,
            "coin",
            "usd",
        )
        .unwrap();
        assert_eq!(sample.price, 150.0);
        assert_eq!(sample.updated_at_ns, 1_700_000_000_000_000_000);

        assert!(parse_coingecko_price_sample(r#"{"coin":{"usd":150.0}}"#, "coin", "usd").is_none());
        assert!(parse_coingecko_price_sample(
            r#"{"coin":{"usd":150.0,"last_updated_at":18446744074}}"#,
            "coin",
            "usd",
        )
        .is_none());
        assert!(parse_coingecko_price_sample(
            r#"{"coin":{"usd":0.0,"last_updated_at":1700000000}}"#,
            "coin",
            "usd",
        )
        .is_none());
    }

    #[test]
    fn upgrade_invalidates_legacy_local_cache_time_that_is_later_than_provider_time() {
        let now_ns = 1_700_000_100_000_000_000;
        let provider_timestamp_ns = now_ns - 10_000_000_000;
        let legacy_local_timestamp_ns = now_ns - 1_000_000_000;
        assert!(legacy_local_timestamp_ns > provider_timestamp_ns);

        let mut state = State::from(InitArg {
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
        let collateral = state.icp_collateral_type();
        let mut config = state.get_collateral_config(&collateral).unwrap().clone();
        config.price_source = PriceSource::CoinGecko {
            coin_id: "example-token".to_string(),
            vs_currency: "usd".to_string(),
        };
        config.last_price = Some(150.0);
        config.last_price_timestamp = Some(legacy_local_timestamp_ns);
        state.collateral_configs.insert(collateral, config);

        assert_eq!(invalidate_legacy_coingecko_cache_timestamps(&mut state), 1);
        let config = state.get_collateral_config(&collateral).unwrap();
        assert_eq!(config.last_price, Some(150.0));
        assert_eq!(config.last_price_timestamp, None);
        let source = config.price_source.clone();
        assert!(crate::xrc::accept_price_at_source(
            &mut state,
            &collateral,
            Some(&source),
            provider_timestamp_ns,
            150.0,
            now_ns,
        ));
        state.on_collateral_price_change(&collateral, 150.0);
        state
            .collateral_configs
            .get_mut(&collateral)
            .unwrap()
            .last_price_timestamp = Some(provider_timestamp_ns);
        assert_eq!(
            state
                .get_collateral_config(&collateral)
                .unwrap()
                .last_price_timestamp,
            Some(provider_timestamp_ns),
        );
    }

}

pub async fn mint_icusd(amount: ICUSD, to: Principal) -> Result<u64, TransferError> {
    let (ledger, op_nonce) = crate::state::mutate_state(|s| (s.icusd_ledger_principal, s.next_op_nonce()));
    transfer_idempotent(
        ledger,
        None,
        Account { owner: to, subaccount: None },
        amount.to_u64() as u128,
        op_nonce,
        None,
    )
    .await
}

/// Mint icUSD using an exact tuple durably reserved before the first call.
/// Retries must reuse the same tuple so ledger deduplication returns
/// `Duplicate` as the original block after a lost response.
pub async fn mint_icusd_with_exact_tuple(
    tuple: &crate::state::BorrowMintTuple,
) -> Result<u64, TransferError> {
    let client = ICRC1Client {
        runtime: CdkRuntime,
        ledger_canister_id: tuple.ledger,
    };
    let outer = client
        .transfer(TransferArg {
        from_subaccount: None,
            to: Account {
                owner: tuple.destination,
                subaccount: None,
            },
        fee: None,
        created_at_time: Some(tuple.created_at_time_ns),
        memo: Some(Memo::from(tuple.memo.to_vec())),
        amount: Nat::from(tuple.amount_e8s),
        })
        .await;
    handle_borrow_mint_outcome(tuple.ledger, outer)
}

/// Compatibility name retained for existing borrow-mint callers.
pub async fn mint_icusd_with_borrow_tuple(
    tuple: &crate::state::BorrowMintTuple,
) -> Result<u64, TransferError> {
    mint_icusd_with_exact_tuple(tuple).await
}

/// Submit a zero-value, domain-separated operation using the original borrow
/// timestamp. Only an inner typed TooOld response proves that this timestamp
/// has crossed the ledger's deduplication window. Every other outcome remains
/// inconclusive and must leave the borrow journal held.
pub async fn probe_borrow_mint_expiry(
    tuple: &crate::state::BorrowMintTuple,
    vault_id: u64,
    sink: Principal,
) -> Result<(), String> {
    if sink == tuple.destination {
        return Err("borrow expiry probe sink must differ from journal owner".into());
    }
    let mut memo_hash = Sha256::new();
    memo_hash.update(b"RUMI-EXP-PROBE1");
    memo_hash.update(vault_id.to_be_bytes());
    memo_hash.update(tuple.op_nonce.to_be_bytes());
    memo_hash.update(tuple.destination.as_slice());
    let memo = memo_hash.finalize().to_vec();
    let client = ICRC1Client {
        runtime: CdkRuntime,
        ledger_canister_id: tuple.ledger,
    };
    let outcome = client
        .transfer(TransferArg {
            from_subaccount: None,
            to: Account {
                owner: sink,
                subaccount: None,
            },
            fee: Some(Nat::from(0u8)),
            created_at_time: Some(tuple.created_at_time_ns),
            memo: Some(Memo::from(memo)),
            amount: Nat::from(0u8),
        })
        .await;
    classify_borrow_mint_expiry_probe_outcome(outcome)
}

fn classify_borrow_mint_expiry_probe_outcome(
    outcome: Result<Result<Nat, TransferError>, (i32, String)>,
) -> Result<(), String> {
    match outcome {
        Ok(Err(TransferError::TooOld)) => Ok(()),
        Ok(Ok(_)) => Err("zero-value borrow expiry probe succeeded; journal remains held".into()),
        Ok(Err(TransferError::Duplicate { .. })) => {
            Err("zero-value borrow expiry probe was Duplicate; journal remains held".into())
        }
        Ok(Err(error)) => Err(format!(
            "zero-value borrow expiry probe returned {error:?}; journal remains held"
        )),
        Err((code, message)) => Err(format!(
            "zero-value borrow expiry probe call rejected ({code:?}): {message}"
        )),
    }
}

pub enum DurableMintOutcome {
    Confirmed(u64),
    ConfirmedBlockOutOfRange,
    Rejected(TransferError),
}

pub async fn mint_icusd_with_tuple(
    tuple: &crate::state::BorrowMintTuple,
) -> DurableMintOutcome {
    let client = ICRC1Client { runtime: CdkRuntime, ledger_canister_id: tuple.ledger };
    let outer = client.transfer(TransferArg {
        from_subaccount: None,
        to: Account { owner: tuple.destination, subaccount: None },
        fee: None,
        created_at_time: Some(tuple.created_at_time_ns),
        memo: Some(Memo::from(tuple.memo.to_vec())),
        amount: Nat::from(tuple.amount_e8s),
    }).await;
    let confirmed = match &outer {
        Ok(Ok(block)) => Some(block),
        Ok(Err(TransferError::Duplicate { duplicate_of })) => Some(duplicate_of),
        _ => None,
    };
    if confirmed.is_some_and(|block| block.0.to_u64().is_none()) {
        return DurableMintOutcome::ConfirmedBlockOutOfRange;
    }
    match handle_transfer_outcome(tuple.ledger, outer, None) {
        Ok(block) => DurableMintOutcome::Confirmed(block),
        Err(error) => DurableMintOutcome::Rejected(error),
    }
}

/// Borrow debt may only be committed with a representable, exact mint block.
/// The generic transfer wrapper predates the durable borrow journal and maps
/// oversized ledger Nat indices to zero. Keep the journal unresolved instead
/// of recording a false block identity after a successful external mint.
fn handle_borrow_mint_outcome(
    ledger: Principal,
    outer: Result<Result<Nat, TransferError>, (i32, String)>,
) -> Result<u64, TransferError> {
    let confirmed_block = match &outer {
        Ok(Ok(block)) => Some(block),
        Ok(Err(TransferError::Duplicate { duplicate_of })) => Some(duplicate_of),
        _ => None,
    };
    if confirmed_block.is_some_and(|block| block.0.to_u64().is_none()) {
        return Err(TransferError::GenericError {
            error_code: Nat::from(0u8),
            message: "borrow mint was confirmed at a block index outside the journal's supported range; operator reconciliation is required".to_string(),
        });
    }
    handle_transfer_outcome(ledger, outer, None)
}

#[cfg(test)]
mod borrow_mint_outcome_tests {
    use super::*;

    #[test]
    fn oversized_success_and_duplicate_blocks_are_held_instead_of_recorded_as_zero() {
        let ledger = Principal::anonymous();
        let oversized = Nat::from(u128::from(u64::MAX) + 1);
        let success = handle_borrow_mint_outcome(ledger, Ok(Ok(oversized.clone())));
        let duplicate = handle_borrow_mint_outcome(
            ledger,
            Ok(Err(TransferError::Duplicate {
                duplicate_of: oversized,
            })),
        );
        assert!(matches!(success, Err(TransferError::GenericError { .. })));
        assert!(matches!(duplicate, Err(TransferError::GenericError { .. })));
        assert_eq!(
            handle_borrow_mint_outcome(ledger, Ok(Ok(Nat::from(42u64)))),
            Ok(42)
        );
        assert_eq!(
            handle_borrow_mint_outcome(
                ledger,
                Ok(Err(TransferError::Duplicate {
                    duplicate_of: Nat::from(42u64),
                })),
            ),
            Ok(42),
            "an exact-tuple ledger Duplicate is the original positive mint receipt"
        );
    }

    #[test]
    fn expiry_probe_arms_only_on_decoded_typed_too_old() {
        assert_eq!(
            classify_borrow_mint_expiry_probe_outcome(Ok(Err(TransferError::TooOld))),
            Ok(())
        );
        assert!(classify_borrow_mint_expiry_probe_outcome(Ok(Ok(Nat::from(1u8)))).is_err());
        assert!(classify_borrow_mint_expiry_probe_outcome(Ok(Err(
            TransferError::Duplicate {
                duplicate_of: Nat::from(1u8),
            }
        )))
        .is_err());
        assert!(classify_borrow_mint_expiry_probe_outcome(Ok(Err(
            TransferError::BadFee {
                expected_fee: Nat::from(1u8),
            }
        )))
        .is_err());
        // Outer rejects include call failures and Candid decode failures.
        assert!(classify_borrow_mint_expiry_probe_outcome(Err((5, "rejected".into()))).is_err());
    }
}

pub async fn transfer_icusd_from(
    amount: ICUSD,
    caller: Principal,
) -> Result<u64, TransferFromError> {
    let (ledger, op_nonce) =
        crate::state::mutate_state(|s| (s.icusd_ledger_principal, s.next_op_nonce()));
    let protocol_id = ic_cdk::id();
    transfer_from_idempotent(
        ledger,
        Account {
            owner: caller,
            subaccount: None,
        },
        Account {
            owner: protocol_id,
            subaccount: None,
        },
        amount.to_u64() as u128,
        op_nonce,
        None,
    )
    .await
}


/// Thin wrapper around generic transfer_collateral_from for ICP. One-shot
/// callers; retry-loop callers must use `transfer_collateral_from_with_nonce`.
pub async fn transfer_icp_from(amount: ICP, caller: Principal) -> Result<u64, TransferFromError> {
    let ledger = read_state(|s| s.icp_ledger_principal);
    transfer_collateral_from(amount.to_u64(), caller, ledger).await
}

/// Thin wrapper around generic transfer_collateral for ICP. One-shot callers;
/// retry-loop callers must use `transfer_collateral_with_nonce`.
pub async fn transfer_icp(amount: ICP, to: Principal) -> Result<u64, TransferError> {
    let ledger = read_state(|s| s.icp_ledger_principal);
    transfer_collateral(amount.to_u64(), to, ledger).await
}

pub async fn transfer_icusd(amount: ICUSD, to: Principal) -> Result<u64, TransferError> {
    let (ledger, op_nonce) = crate::state::mutate_state(|s| (s.icusd_ledger_principal, s.next_op_nonce()));
    transfer_idempotent(
        ledger,
        None,
        Account { owner: to, subaccount: None },
        amount.to_u64() as u128,
        op_nonce,
        None,
    )
    .await
}

/// Idempotent icUSD transfer with a caller-supplied op_nonce. Wave-4 ICC-007:
/// used by the durable refund queue so retries reuse the same dedup tuple at
/// the icUSD ledger across canister upgrades.
pub async fn transfer_icusd_with_nonce(amount: ICUSD, to: Principal, op_nonce: u128) -> Result<u64, TransferError> {
    let ledger = crate::state::read_state(|s| s.icusd_ledger_principal);
    transfer_idempotent(
        ledger,
        None,
        Account { owner: to, subaccount: None },
        amount.to_u64() as u128,
        op_nonce,
        None,
    )
    .await
}

/// Query the ICRC-1 transfer fee for a given ledger canister.
pub async fn get_ledger_fee(ledger: Principal) -> Result<u64, String> {
    let client = ICRC1Client {
        runtime: CdkRuntime,
        ledger_canister_id: ledger,
    };
    let fee = client.fee().await.map_err(|e| format!("icrc1_fee call failed: {:?}", e))?;
    fee.0
        .to_u64()
        .ok_or_else(|| "icrc1_fee does not fit in u64".to_string())
}

/// Generic collateral transfer: move tokens from the protocol canister to a recipient.
/// The `ledger` parameter is the ICRC-1 ledger canister ID of the collateral token.
///
/// One-shot variant: mints a fresh `op_nonce` per call. Use this for
/// caller-initiated transfers that don't have a persistent retry record.
/// For pending-transfer retry loops, use `transfer_collateral_with_nonce` and
/// pass the nonce stored on the pending entry.
pub async fn transfer_collateral(amount: u64, to: Principal, ledger: Principal) -> Result<u64, TransferError> {
    let op_nonce = crate::state::mutate_state(|s| s.next_op_nonce());
    transfer_collateral_with_nonce(amount, to, ledger, op_nonce).await
}

/// Idempotent collateral transfer with a caller-supplied nonce. Retry-loop
/// callers (process_pending_transfer, try_process_pending_transfers_immediate,
/// schedule_transfer_retry) must persist the nonce alongside the pending entry
/// and pass the same value on every retry so the ledger deduplicates.
pub async fn transfer_collateral_with_nonce(
    amount: u64,
    to: Principal,
    ledger: Principal,
    op_nonce: u128,
) -> Result<u64, TransferError> {
    transfer_idempotent(
        ledger,
        None,
        Account { owner: to, subaccount: None },
        amount as u128,
        op_nonce,
        None,
    )
    .await
}

/// Typed result for journaled collateral dispatch. A returned ledger error is
/// definitive no-effect; an inter-canister reject is ambiguous because the
/// ledger may have committed before the reply was lost.
#[derive(Debug)]
pub enum DurableTransferError {
    LedgerNoEffect(TransferError),
    AmbiguousCall { code: i32, message: String },
    AmbiguousResponse(String),
}

pub(crate) fn reserve_redemption_payout_refund_allowed(
    error: &DurableTransferError,
) -> bool {
    matches!(error, DurableTransferError::LedgerNoEffect(_))
}

fn classify_reserve_redemption_refund_too_old(
    phase: crate::state::ReserveRedemptionPhase,
    exact_tuple_retry: bool,
) -> DurableTransferError {
    if phase == crate::state::ReserveRedemptionPhase::RefundRetrySubmitted && exact_tuple_retry {
        // This request is the exact same tuple that already received a typed
        // no-effect response. TooOld applies to this retry's timestamp and
        // does not erase the earlier proof that the operation tuple had no
        // effect.
        DurableTransferError::LedgerNoEffect(TransferError::TooOld)
    } else {
        DurableTransferError::AmbiguousResponse(
            "ledger returned TooOld; the original refund may have settled".into(),
        )
    }
}

fn classify_durable_transfer_outcome(
    outer: Result<Result<Nat, TransferError>, (i32, String)>,
) -> Result<u64, DurableTransferError> {
    match outer {
        Err((code, message)) => Err(DurableTransferError::AmbiguousCall { code, message }),
        Ok(Err(TransferError::Duplicate { duplicate_of })) => {
            duplicate_of.0.to_u64().ok_or_else(|| DurableTransferError::AmbiguousResponse(
                "duplicate block index does not fit u64".into(),
            ))
        }
        Ok(Err(TransferError::BadFee { expected_fee })) => {
            Err(DurableTransferError::LedgerNoEffect(TransferError::BadFee { expected_fee }))
        }
        Ok(Err(error)) => Err(DurableTransferError::LedgerNoEffect(error)),
        Ok(Ok(block)) => block.0.to_u64().ok_or_else(|| DurableTransferError::AmbiguousResponse(
            "transfer block index does not fit u64".into(),
        )),
    }
}

pub async fn transfer_collateral_with_nonce_status(
    amount: u64,
    to: Principal,
    ledger: Principal,
    op_nonce: u128,
) -> Result<u64, DurableTransferError> {
    transfer_collateral_with_nonce_and_fee_status(amount, None, to, ledger, op_nonce).await
}

async fn transfer_with_nonce_status_and_guard<F, Fut>(
    ledger: Principal,
    from_subaccount: Option<[u8; 32]>,
    dispatch: F,
) -> Result<u64, DurableTransferError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<
        Output = Result<Result<Nat, TransferError>, (i32, String)>,
    >,
{
    let _default_account_guard =
        try_acquire_three_usd_default_account_guard(ledger, from_subaccount).map_err(
            DurableTransferError::LedgerNoEffect,
        )?;
    let result = classify_durable_transfer_outcome(dispatch().await);
    if let Err(DurableTransferError::LedgerNoEffect(TransferError::BadFee { expected_fee })) =
        &result
    {
        if let Some(fee) = expected_fee.0.to_u64() {
            set_cached_fee(ledger, fee);
        }
    }
    result
}

/// Idempotent collateral transfer with a persisted explicit fee. Bot claim
/// transfers use this to make the gross debit (`amount + fee`) equal the
/// collateral removed from the vault. Retries must reuse this exact tuple.
pub async fn transfer_collateral_with_nonce_and_fee_status(
    amount: u64,
    fee_e8s: Option<u64>,
    to: Principal,
    ledger: Principal,
    op_nonce: u128,
) -> Result<u64, DurableTransferError> {
    let client = ICRC1Client {
        runtime: CdkRuntime,
        ledger_canister_id: ledger,
    };
    transfer_with_nonce_status_and_guard(ledger, None, || async move {
        client
            .transfer(TransferArg {
                from_subaccount: None,
                to: Account {
                    owner: to,
                    subaccount: None,
                },
                fee: fee_e8s.map(Nat::from),
                created_at_time: Some(nonce_to_created_at_time(op_nonce)),
                memo: Some(nonce_to_memo(op_nonce)),
                amount: Nat::from(amount),
            })
            .await
    })
    .await
}

/// Dispatch the exact reserve-redemption icUSD pull tuple persisted before
/// the await. Any error leaves the journal in PullSubmitted for reconciliation.
#[derive(Debug)]
pub enum ReserveRedemptionPullError {
    DefinitiveNoEffect(TransferFromError),
    Ambiguous(TransferFromError),
}

fn classify_reserve_redemption_pull_outcome(
    outer: Result<Result<Nat, TransferFromError>, (i32, String)>,
) -> Result<u64, ReserveRedemptionPullError> {
    match outer {
        Ok(Ok(block)) => block.0.to_u64().ok_or_else(|| {
            ReserveRedemptionPullError::Ambiguous(TransferFromError::GenericError {
                error_code: Nat::from(0u8),
                message: "pull block index does not fit u64".into(),
            })
        }),
        Ok(Err(TransferFromError::Duplicate { duplicate_of })) => {
            duplicate_of.0.to_u64().ok_or_else(|| {
                ReserveRedemptionPullError::Ambiguous(TransferFromError::GenericError {
                    error_code: Nat::from(0u8),
                    message: "duplicate pull block index does not fit u64".into(),
                })
            })
        }
        Ok(Err(error @ TransferFromError::GenericError { .. }))
        | Ok(Err(error @ TransferFromError::TooOld)) => {
            Err(ReserveRedemptionPullError::Ambiguous(error))
        }
        Ok(Err(error)) => Err(ReserveRedemptionPullError::DefinitiveNoEffect(error)),
        Err((code, message)) => Err(ReserveRedemptionPullError::Ambiguous(
            TransferFromError::GenericError {
                error_code: Nat::from(code.max(0) as u64),
                message,
            },
        )),
    }
}

pub async fn transfer_reserve_redemption_pull(
    journal: &crate::state::ReserveRedemptionJournal,
) -> Result<u64, ReserveRedemptionPullError> {
    let client = ICRC1Client {
        runtime: CdkRuntime,
        ledger_canister_id: journal.pull_ledger,
    };
    let outer = client
        .transfer_from(TransferFromArgs {
            spender_subaccount: None,
            from: journal.pull_from.clone(),
            to: journal.pull_to.clone(),
            amount: Nat::from(journal.pull_amount_e8s),
            fee: journal.pull_fee_e8s.map(Nat::from),
            created_at_time: Some(journal.pull_created_at_time_ns),
            memo: Some(Memo::from(journal.pull_memo.clone())),
        })
        .await;
    classify_reserve_redemption_pull_outcome(outer)
}

/// Dispatch the exact persisted reserve payout tuple. A ledger GenericError,
/// TooOld, reject, or malformed block index is ambiguous for this flow and
/// must never authorize an icUSD refund.
pub async fn transfer_reserve_redemption_payout(
    journal: &crate::state::ReserveRedemptionJournal,
) -> Result<u64, DurableTransferError> {
    let client = ICRC1Client {
        runtime: CdkRuntime,
        ledger_canister_id: journal.payout_ledger,
    };
    let outer = client
        .transfer(TransferArg {
            from_subaccount: journal.payout_from_subaccount,
            to: journal.payout_to.clone(),
            fee: journal.payout_fee_e6s.map(Nat::from),
            created_at_time: Some(journal.payout_created_at_time_ns),
            memo: Some(Memo::from(journal.payout_memo.clone())),
            amount: Nat::from(journal.payout_amount_e6s),
        })
        .await;
    match outer {
        Ok(Err(TransferError::GenericError { error_code, message })) => {
            Err(DurableTransferError::AmbiguousResponse(format!(
                "ledger GenericError {error_code}: {message}"
            )))
        }
        Ok(Err(TransferError::TooOld)) => Err(DurableTransferError::AmbiguousResponse(
            "ledger returned TooOld; the original payout may have settled".into(),
        )),
        other => classify_durable_transfer_outcome(other),
    }
}

/// Dispatch the exact icUSD refund tuple saved in a reserve-redemption
/// journal. A typed no-effect response permits one exact tuple retry, then a
/// later proven no-effect permits fresh memo/time issuance. Rejects,
/// GenericError, and TooOld on a new tuple remain ambiguous.
pub async fn transfer_reserve_redemption_refund(
    journal: &crate::state::ReserveRedemptionJournal,
) -> Result<u64, DurableTransferError> {
    let (Some(ledger), Some(amount), Some(memo), Some(created_at_time), Some(_nonce)) = (
        journal.refund_ledger,
        journal.refund_amount_e8s,
        journal.refund_memo.as_ref(),
        journal.refund_created_at_time_ns,
        journal.refund_op_nonce,
    ) else {
        return Err(DurableTransferError::AmbiguousResponse(
            "reserve redemption refund tuple is incomplete".into(),
        ));
    };
    let client = ICRC1Client { runtime: CdkRuntime, ledger_canister_id: ledger };
    let outer = client.transfer(TransferArg {
        from_subaccount: None,
        to: Account { owner: journal.caller, subaccount: None },
        fee: None,
        created_at_time: Some(created_at_time),
        memo: Some(Memo::from(memo.clone())),
        amount: Nat::from(amount),
    }).await;
    match outer {
        Ok(Err(TransferError::GenericError { error_code, message })) => {
            Err(DurableTransferError::AmbiguousResponse(format!(
                "ledger GenericError {error_code}: {message}"
            )))
        }
        Ok(Err(TransferError::TooOld)) => Err(
            classify_reserve_redemption_refund_too_old(
                journal.phase,
                journal.refund_retry_is_same_tuple,
            ),
        ),
        other => classify_durable_transfer_outcome(other),
    }
}

/// Dispatch the separately journaled treasury stable-fee leg.
pub async fn transfer_reserve_redemption_treasury_fee(
    journal: &crate::state::ReserveRedemptionJournal,
) -> Result<u64, DurableTransferError> {
    let (Some(ledger), Some(to), Some(amount), Some(memo), Some(created_at_time)) = (
        journal.treasury_ledger,
        journal.treasury_to.as_ref(),
        journal.treasury_amount_e6s,
        journal.treasury_memo.as_ref(),
        journal.treasury_created_at_time_ns,
    ) else {
        return Err(DurableTransferError::AmbiguousResponse(
            "reserve redemption treasury tuple is incomplete".into(),
        ));
    };
    let client = ICRC1Client { runtime: CdkRuntime, ledger_canister_id: ledger };
    let outer = client.transfer(TransferArg {
        from_subaccount: None,
        to: to.clone(),
        fee: None,
        created_at_time: Some(created_at_time),
        memo: Some(Memo::from(memo.clone())),
        amount: Nat::from(amount),
    }).await;
    match outer {
        Ok(Err(TransferError::GenericError { error_code, message })) => {
            Err(DurableTransferError::AmbiguousResponse(format!(
                "ledger GenericError {error_code}: {message}"
            )))
        }
        Ok(Err(TransferError::TooOld)) => Err(DurableTransferError::AmbiguousResponse(
            "ledger returned TooOld; the original treasury fee may have settled".into(),
        )),
        other => classify_durable_transfer_outcome(other),
    }
}

/// Generic collateral transfer_from: pull tokens from a user into the protocol canister.
/// The `ledger` parameter is the ICRC-1 ledger canister ID of the collateral token.
pub async fn transfer_collateral_from(amount: u64, from: Principal, ledger: Principal) -> Result<u64, TransferFromError> {
    let op_nonce = crate::state::mutate_state(|s| s.next_op_nonce());
    let protocol_id = ic_cdk::id();
    transfer_from_idempotent(
        ledger,
        Account { owner: from, subaccount: None },
        Account { owner: protocol_id, subaccount: None },
        amount as u128,
        op_nonce,
        None,
    )
    .await
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VaultCollateralPullDispatchError {
    Ledger(TransferFromError),
    Rejected { code: i32, message: String },
    /// The ledger confirmed the exact pull, but its receipt exceeds the
    /// u64-bound vault/proof interface. The caller must retain and hold it.
    ConfirmedBlockOutOfRange { block_index: Nat },
}

impl VaultCollateralPullDispatchError {
    pub fn is_typed_no_effect(&self) -> bool {
        matches!(self,
            Self::Ledger(TransferFromError::BadFee { .. })
                | Self::Ledger(TransferFromError::BadBurn { .. })
                | Self::Ledger(TransferFromError::InsufficientFunds { .. })
                | Self::Ledger(TransferFromError::InsufficientAllowance { .. })
                | Self::Ledger(TransferFromError::CreatedInFuture { .. })
        )
    }
}

pub async fn transfer_collateral_from_journal(
    journal: &crate::state::VaultCollateralPullJournal,
) -> Result<u64, VaultCollateralPullDispatchError> {
    use icrc_ledger_types::icrc2::transfer_from::TransferFromArgs;
    let client = ICRC1Client { runtime: CdkRuntime, ledger_canister_id: journal.ledger };
    let outer = client.transfer_from(TransferFromArgs {
        spender_subaccount: None,
        from: journal.from.clone(),
        to: journal.to.clone(),
        amount: Nat::from(journal.amount_e8s),
        fee: Some(Nat::from(journal.fee_e8s)),
        created_at_time: Some(journal.created_at_time_ns),
        memo: Some(Memo(journal.memo.to_vec().into())),
    }).await;
    classify_vault_collateral_pull_outcome(outer)
}

fn classify_vault_collateral_pull_outcome(
    outer: Result<Result<Nat, TransferFromError>, (i32, String)>,
) -> Result<u64, VaultCollateralPullDispatchError> {
    let block = match outer {
        Ok(Ok(block)) => block.0,
        Ok(Err(TransferFromError::Duplicate { duplicate_of })) => duplicate_of.0,
        Ok(Err(error)) => return Err(VaultCollateralPullDispatchError::Ledger(error)),
        Err((code, message)) => return Err(VaultCollateralPullDispatchError::Rejected { code, message }),
    };
    u64::try_from(block.clone()).map_err(|_| {
        VaultCollateralPullDispatchError::ConfirmedBlockOutOfRange { block_index: Nat(block) }
    })
}

#[cfg(test)]
mod vault_collateral_pull_error_tests {
    use super::{classify_vault_collateral_pull_outcome, VaultCollateralPullDispatchError as DispatchError};
    use icrc_ledger_types::icrc2::transfer_from::TransferFromError;
    use candid::Nat;

    #[test]
    fn only_explicit_first_attempt_no_effect_errors_release_the_pull_intent() {
        let safe = [
            TransferFromError::BadFee { expected_fee: Nat::from(3u64) },
            TransferFromError::BadBurn { min_burn_amount: Nat::from(1u64) },
            TransferFromError::InsufficientFunds { balance: Nat::from(0u64) },
            TransferFromError::InsufficientAllowance { allowance: Nat::from(0u64) },
            TransferFromError::CreatedInFuture { ledger_time: 1 },
        ];
        for error in safe {
            assert!(DispatchError::Ledger(error).is_typed_no_effect());
        }
        let ambiguous = [
            TransferFromError::TooOld,
            TransferFromError::TemporarilyUnavailable,
            TransferFromError::GenericError { error_code: Nat::from(1u64), message: "unknown".into() },
            TransferFromError::Duplicate { duplicate_of: Nat::from(0u64) },
        ];
        for error in ambiguous {
            assert!(!DispatchError::Ledger(error).is_typed_no_effect());
        }
        assert!(!DispatchError::Rejected { code: 5, message: "reply lost".into() }.is_typed_no_effect());
        assert!(!DispatchError::ConfirmedBlockOutOfRange {
            block_index: Nat::from(u64::MAX as u128 + 1),
        }.is_typed_no_effect());
    }

    #[test]
    fn confirmed_wide_success_and_duplicate_keep_the_exact_nat() {
        let wide = Nat::from(u64::MAX as u128 + 1);
        assert_eq!(
            classify_vault_collateral_pull_outcome(Ok(Ok(wide.clone()))),
            Err(DispatchError::ConfirmedBlockOutOfRange { block_index: wide.clone() }),
        );
        assert_eq!(
            classify_vault_collateral_pull_outcome(Ok(Err(TransferFromError::Duplicate {
                duplicate_of: wide.clone(),
            }))),
            Err(DispatchError::ConfirmedBlockOutOfRange { block_index: wide }),
        );
        assert_eq!(classify_vault_collateral_pull_outcome(Ok(Ok(Nat::from(7u64)))), Ok(7));
    }
}

/// Preflight an owner-funded ICRC-2 transfer and return the ledger's current
/// exact fee. These reads only reduce avoidable submissions; they never prove
/// that a previously dispatched transfer did not occur.
pub async fn preflight_vault_collateral_pull(
    owner: Principal,
    ledger: Principal,
    protocol: Principal,
    amount_e8s: u64,
) -> Result<u64, String> {
    use icrc_ledger_types::icrc2::allowance::{Allowance, AllowanceArgs};
    let fee_result: Result<(Nat,), _> = ic_cdk::call(ledger, "icrc1_fee", ()).await;
    let (fee,) = fee_result.map_err(|(code, message)| format!("icrc1_fee failed ({code:?}): {message}"))?;
    let fee_e8s = u64::try_from(fee.0).map_err(|_| "ledger fee exceeds u64".to_string())?;
    let required = amount_e8s.checked_add(fee_e8s).ok_or_else(|| "amount plus ledger fee overflows".to_string())?;
    let owner_account = Account { owner, subaccount: None };
    let balance_result: Result<(Nat,), _> = ic_cdk::call(ledger, "icrc1_balance_of", (owner_account.clone(),)).await;
    let (balance,) = balance_result.map_err(|(code, message)| format!("icrc1_balance_of failed ({code:?}): {message}"))?;
    let balance = u64::try_from(balance.0).map_err(|_| "owner balance exceeds u64".to_string())?;
    if balance < required { return Err(format!("owner balance {balance} is below amount plus fee {required}")); }

    let allowance_result: Result<(Allowance,), _> = ic_cdk::call(
        ledger,
        "icrc2_allowance",
        (AllowanceArgs {
            account: owner_account,
            spender: Account { owner: protocol, subaccount: None },
        },),
    ).await;
    let (allowance,) = allowance_result.map_err(|(code, message)| format!("icrc2_allowance failed ({code:?}): {message}"))?;
    let allowance_e8s = u64::try_from(allowance.allowance.0).map_err(|_| "allowance exceeds u64".to_string())?;
    if allowance.expires_at.is_some_and(|expires_at| expires_at <= ic_cdk::api::time()) {
        return Err("ICRC-2 allowance is expired".into());
    }
    if allowance_e8s < required { return Err(format!("allowance {allowance_e8s} is below amount plus fee {required}")); }
    Ok(fee_e8s)
}

/// Transfer ckUSDT or ckUSDC from a user to the protocol (for vault repayment/liquidation)
/// Amount is in e6s (6-decimal stable token units)
pub async fn transfer_stable_from(token_type: StableTokenType, amount_e6s: u64, caller: Principal) -> Result<u64, TransferFromError> {
    let ledger_principal = match token_type {
        StableTokenType::CKUSDT => read_state(|s| s.ckusdt_ledger_principal),
        StableTokenType::CKUSDC => read_state(|s| s.ckusdc_ledger_principal),
    }.ok_or_else(|| TransferFromError::GenericError {
        error_code: Nat::from(0u64),
        message: format!("{:?} ledger not configured", token_type),
    })?;

    let op_nonce = crate::state::mutate_state(|s| s.next_op_nonce());
    let protocol_id = ic_cdk::id();
    transfer_from_idempotent(
        ledger_principal,
        Account { owner: caller, subaccount: None },
        Account { owner: protocol_id, subaccount: None },
        amount_e6s as u128,
        op_nonce,
        None,
    )
    .await
}

/// Query the ICRC-1 balance of the protocol canister on any token ledger.
pub async fn get_token_balance(ledger: Principal) -> Result<u64, String> {
    let protocol_id = ic_cdk::id();
    let result: Result<(Nat,), _> = ic_cdk::call(
        ledger,
        "icrc1_balance_of",
        (Account {
            owner: protocol_id,
            subaccount: None,
        },),
    )
    .await;
    match result {
        Ok((balance,)) => Ok(balance.0.to_u64().unwrap_or(0)),
        Err((code, msg)) => Err(format!("icrc1_balance_of failed: {:?} {}", code, msg)),
    }
}

// ─── Protocol 3USD reserves ───

/// 3pool `virtual_price` is scaled by 1e18; LP token amounts use e8 decimals.
const THREE_POOL_VIRTUAL_PRICE_SCALE: u128 = 1_000_000_000_000_000_000;
/// One e8 unit covers only integer-floor rounding in the value conversion.
const THREE_USD_VALUE_TOLERANCE_E8S: u128 = 1;

/// Minimal `get_pool_status` response. Candid record subtyping lets the
/// backend decode this one field and ignore the rest of the pool status.
#[derive(candid::CandidType, serde::Deserialize)]
struct ThreePoolStatusVirtualPrice {
    virtual_price: Nat,
}

/// Read the virtual price from the configured 3pool canister. Update calls
/// invoke query methods in replicated mode, so callers do not rely on an
/// unauthenticated client-side query result.
pub async fn three_pool_virtual_price(three_pool: Principal) -> Result<u128, String> {
    let result: Result<(ThreePoolStatusVirtualPrice,), _> =
        ic_cdk::call(three_pool, "get_pool_status", ()).await;
    let (status,) = result.map_err(|(code, message)| {
        format!("3pool get_pool_status failed ({:?}): {}", code, message)
    })?;
    let virtual_price = status
        .virtual_price
        .0
        .to_u128()
        .ok_or_else(|| "3pool virtual price exceeds u128".to_string())?;
    if virtual_price == 0 {
        return Err("3pool virtual price is zero".to_string());
    }
    Ok(virtual_price)
}

/// Bind reserves transfers and status reads to the single configured 3pool
/// principal, which is also the 3USD ICRC ledger.
pub fn validate_three_usd_ledger(
    configured_pool: Option<Principal>,
    supplied_ledger: Principal,
) -> Result<Principal, String> {
    match configured_pool {
        Some(pool) if pool == supplied_ledger => Ok(pool),
        Some(_) => Err("3USD ledger does not match the configured 3pool canister".to_string()),
        None => Err("3USD ledger has no configured 3pool canister".to_string()),
    }
}

/// Reject 3USD/LP amounts whose independently read pool value cannot cover
/// the icUSD debt. Arithmetic overflow fails closed. The one-e8-unit margin
/// is only for the integer floor used by the SP's matching conversion.
pub fn validate_three_usd_value(
    three_usd_amount_e8s: u64,
    virtual_price_e18: u128,
    debt_covered_e8s: u64,
) -> Result<(), String> {
    let value_e8s = u128::from(three_usd_amount_e8s)
        .checked_mul(virtual_price_e18)
        .ok_or_else(|| "3USD value calculation overflowed".to_string())?
        / THREE_POOL_VIRTUAL_PRICE_SCALE;
    if value_e8s.saturating_add(THREE_USD_VALUE_TOLERANCE_E8S)
        < u128::from(debt_covered_e8s)
    {
        return Err(format!(
            "3USD value {} e8s is below debt covered {} e8s",
            value_e8s, debt_covered_e8s
        ));
    }
    Ok(())
}

pub fn checked_three_usd_reserves_total(current_e8s: u64, added_e8s: u64) -> Result<u64, String> {
    current_e8s
        .checked_add(added_e8s)
        .ok_or_else(|| "3USD reserves accounting capacity exhausted".to_string())
}

/// Principal retained in reserves after the stability pool consumes a
/// proportional share of an ingress. Proof and V2 replay records continue to
/// pin gross ingress; only this realized amount enters reserve backing.
pub fn realized_three_usd_reserve_credit_e8s(
    gross_ingress_e8s: u64,
    debt_covered_e8s: u64,
    debt_realized_e8s: u64,
) -> Option<u64> {
    if debt_covered_e8s == 0 {
        return None;
    }
    let realized_debt = debt_realized_e8s.min(debt_covered_e8s);
    let credit = u128::from(gross_ingress_e8s)
        .checked_mul(u128::from(realized_debt))?
        .checked_div(u128::from(debt_covered_e8s))?;
    u64::try_from(credit).ok()
}

#[cfg(test)]
mod three_usd_value_tests {
    use super::validate_three_usd_value;

    fn v2_ready_state() -> crate::state::State {
        let mut state = crate::state::State::default();
        state.three_pool_canister = Some(candid::Principal::from_slice(&[1]));
        state.three_usd_reserve_v2_client_ready = true;
        state.three_usd_reserve_v1_cutover =
            crate::state::ThreeUsdReserveV1Cutover::NoLegacyExposure;
        state
    }

    #[test]
    fn v2_disable_does_not_reopen_v1_after_admission() {
        let mut state = v2_ready_state();
        super::commit_three_usd_reserve_v2_activation(&mut state).unwrap();
        state.three_usd_reserve_ingress_enabled = false;
        state.three_usd_reserve_v2_client_ready = false;
        assert!(super::three_usd_reserve_v1_is_retired(&state));
    }

    #[test]
    fn v1_dispatch_marker_survives_upgrade_and_clean_completion_survives_later_upgrade() {
        use crate::state::ThreeUsdReserveV1Cutover as Cutover;

        let mut state = v2_ready_state();
        let initial = state.three_usd_reserve_v1_cutover.clone();
        // Written synchronously before the first V1 transfer await. A snapshot
        // taken after that point cannot incorrectly inherit NoLegacyExposure.
        state.three_usd_reserve_v1_cutover = Cutover::Quarantined;
        let mut bytes = Vec::new();
        ciborium::ser::into_writer(&state, &mut bytes).unwrap();
        let restored: crate::state::State = ciborium::de::from_reader(bytes.as_slice()).unwrap();
        assert_eq!(restored.three_usd_reserve_v1_cutover, Cutover::Quarantined);

        state = restored;
        assert!(super::finish_three_usd_reserve_v1_success(
            &mut state, &initial
        ));
        assert_eq!(
            state.three_usd_reserve_v1_cutover,
            Cutover::NoLegacyExposure
        );
        // A later clean upgrade preserves the durable no-open-V1 marker. Only
        // a snapshot with the field missing (old code) defaults to quarantine.
        let mut bytes = Vec::new();
        ciborium::ser::into_writer(&state, &mut bytes).unwrap();
        let restored: crate::state::State = ciborium::de::from_reader(bytes.as_slice()).unwrap();
        assert_eq!(
            restored.three_usd_reserve_v1_cutover,
            Cutover::NoLegacyExposure
        );
    }

    #[test]
    fn v1_and_v2_admission_share_one_guard_across_awaits() {
        let v1 = super::ThreeUsdReserveIngressAdmissionGuard::try_acquire()
            .expect("V1 owns the shared guard while its transfer awaits");
        assert!(super::ThreeUsdReserveIngressAdmissionGuard::try_acquire().is_none());
        drop(v1);
        let v2 = super::ThreeUsdReserveIngressAdmissionGuard::try_acquire()
            .expect("V2 can acquire after V1 completes");
        assert!(super::ThreeUsdReserveIngressAdmissionGuard::try_acquire().is_none());
        drop(v2);
    }

    #[test]
    fn old_enabled_v2_snapshot_cannot_admit_fresh_work_while_quarantined() {
        let mut state = v2_ready_state();
        state.three_usd_reserve_ingress_enabled = true;
        state.three_usd_reserve_v1_cutover = crate::state::ThreeUsdReserveV1Cutover::Quarantined;
        assert!(super::three_usd_reserve_v2_admission_quarantined(&state));
    }

    #[test]
    fn ledger_and_pool_rotation_are_blocked_by_old_cutover_obligations() {
        let old_ledger = candid::Principal::from_slice(&[1]);
        let new_ledger = candid::Principal::from_slice(&[2]);
        let old_pool = candid::Principal::from_slice(&[3]);
        let new_pool = candid::Principal::from_slice(&[4]);
        let mut state = v2_ready_state();
        state.three_usd_reserve_v1_cutover =
            crate::state::ThreeUsdReserveV1Cutover::NoLegacyExposure;
        state.three_pool_canister = Some(old_ledger);
        state.stability_pool_canister = Some(old_pool);
        assert!(!super::three_pool_canister_change_has_old_ledger_obligations(&state, new_ledger));
        assert!(!super::stability_pool_change_has_v2_obligations(
            &state, new_pool
        ));
        state.three_usd_reserve_v1_cutover =
            crate::state::ThreeUsdReserveV1Cutover::Quarantined;
        assert!(super::stability_pool_change_has_v2_obligations(
            &state, new_pool
        ));
        state.three_usd_reserve_v1_cutover =
            crate::state::ThreeUsdReserveV1Cutover::NoLegacyExposure;

        state.protocol_3usd_reserves = 1;
        assert!(super::three_pool_canister_change_has_old_ledger_obligations(&state, new_ledger));
        state.protocol_3usd_reserves = 0;
        state.three_usd_reserve_ingress_enabled = true;
        assert!(super::stability_pool_change_has_v2_obligations(
            &state, new_pool
        ));
        assert!(!super::three_pool_canister_change_has_old_ledger_obligations(&state, old_ledger));
    }

    #[test]
    fn pool_rotation_stays_blocked_for_fallback_interest_but_missing_target_can_be_set() {
        let old_pool = candid::Principal::from_slice(&[3]);
        let new_pool = candid::Principal::from_slice(&[4]);
        let collateral = candid::Principal::from_slice(&[5]);
        let mut state = v2_ready_state();
        state.stability_pool_canister = Some(old_pool);
        state
            .pending_stability_pool_interest_fallback_e8s
            .insert(collateral, 765);

        assert!(super::stability_pool_change_has_v2_obligations(&state, new_pool));
        assert!(!super::stability_pool_change_has_v2_obligations(&state, old_pool));

        state
            .pending_stability_pool_interest_fallback_e8s
            .remove(&collateral);
        state.pending_treasury_interest_mints.insert(
            9,
            crate::state::TreasuryInterestMintJournal {
                tuple: crate::state::BorrowMintTuple {
                    ledger: candid::Principal::from_slice(&[6]),
                    destination: old_pool,
                    amount_e8s: 765,
                    memo: [0; 16],
                    created_at_time_ns: 1,
                    op_nonce: 9,
                },
                treasury: old_pool,
                route: crate::state::TreasuryInterestMintRoute::StabilityPool {
                    collateral_type: collateral,
                },
                phase: crate::state::TreasuryInterestMintPhase::MintPending,
                history_floor: None,
                expiry_proven: false,
                absence_scan: None,
            },
        );
        // Already-admitted rows carry their destination in the exact tuple;
        // they remain independently retryable across a later route change.
        assert!(!super::stability_pool_change_has_v2_obligations(&state, new_pool));

        // Missing-target shares have not been bound to a pool yet, so initial
        // registration must remain possible to let the fallback drain.
        state.stability_pool_canister = None;
        assert!(!super::stability_pool_change_has_v2_obligations(&state, new_pool));
    }

    #[test]
    fn cutover_attestation_cannot_race_an_admitted_ingress() {
        let guard = super::ThreeUsdReserveIngressAdmissionGuard::try_acquire().unwrap();
        assert!(super::ThreeUsdReserveIngressAdmissionGuard::try_acquire().is_none());
        drop(guard);
        assert!(super::ThreeUsdReserveIngressAdmissionGuard::try_acquire().is_some());
    }

    #[test]
    fn upgrade_quarantine_requires_developer_attestation_and_pending_legacy_refund_resolution() {
        use crate::state::{
            PendingThreeUsdRefund, ThreeUsdRefundResolution, ThreeUsdRefundSource,
            ThreeUsdReserveV1Cutover,
        };
        use candid::Principal;

        let developer = Principal::from_slice(&[9]);
        let mut state = v2_ready_state();
        state.developer_principal = developer;
        state.three_usd_reserve_v1_cutover = ThreeUsdReserveV1Cutover::Quarantined;
        let evidence = [7u8; 32];
        assert!(super::record_three_usd_reserve_v1_cutover_reconciliation(
            &mut state,
            Principal::from_slice(&[8]),
            &evidence,
            10,
        )
        .is_err());
        super::record_three_usd_reserve_v1_cutover_reconciliation(
            &mut state, developer, &evidence, 10,
        )
        .unwrap();

        let ledger = state.three_pool_canister.unwrap();
        state.pending_3usd_refunds.insert(
            12,
            PendingThreeUsdRefund {
                stability_pool: Principal::from_slice(&[3]),
                ledger,
                amount_e8s: 100,
                vault_id: 4,
                retry_count: 5,
                op_nonce: 12,
                source: ThreeUsdRefundSource::LegacyHashedReserve,
                parent_absorb_id: None,
                dispatch_amount_e8s: None,
                dispatch_fee_e8s: None,
                dispatch_submitted: true,
                legacy_dispatch_retryable: false,
                dispatch_block_index: None,
                resolution: None,
            },
        );
        assert!(super::commit_three_usd_reserve_v2_activation(&mut state).is_err());
        assert!(!super::hold_legacy_three_usd_refund_for_cutover(
            &state, ledger
        ));
        state.pending_3usd_refunds.get_mut(&12).unwrap().resolution =
            Some(ThreeUsdRefundResolution::ReceiptVerified {
                block_index: 19,
                fee_e8s: 0,
                reconciled_at_ns: 20,
            });
        assert!(super::commit_three_usd_reserve_v2_activation(&mut state).is_ok());
        assert!(!super::hold_legacy_three_usd_refund_for_cutover(
            &state, ledger
        ));
    }

    #[test]
    fn value_binding_covers_debt_and_fails_closed() {
        const VP: u128 = 1_000_000_000_000_000_000;
        assert!(validate_three_usd_value(1_000_000_000, VP, 1_000_000_000).is_ok());
        assert!(validate_three_usd_value(1, VP, 10_000_000).is_err());
        assert!(validate_three_usd_value(99, VP, 100).is_ok()); // one-e8 rounding tolerance
        assert!(validate_three_usd_value(u64::MAX, u128::MAX, 1).is_err());

        // A value sufficient at the pre-transfer rate becomes insufficient
        // when the independently re-read pool virtual price falls.
        let amount = 1_000_000_000;
        let debt = 1_000_000_000;
        assert!(validate_three_usd_value(amount, VP, debt).is_ok());
        assert!(validate_three_usd_value(amount, 800_000_000_000_000_000, debt).is_err());
    }

    #[test]
    fn ledger_must_equal_the_configured_pool_principal() {
        use candid::Principal;

        let pool = Principal::from_slice(&[1]);
        let other_ledger = Principal::from_slice(&[2]);
        assert_eq!(super::validate_three_usd_ledger(Some(pool), pool), Ok(pool));
        assert!(super::validate_three_usd_ledger(Some(pool), other_ledger).is_err());
        assert!(super::validate_three_usd_ledger(None, pool).is_err());
    }

    #[test]
    fn reserves_capacity_rejects_overflow() {
        assert_eq!(super::checked_three_usd_reserves_total(7, 5), Ok(12));
        assert!(super::checked_three_usd_reserves_total(u64::MAX, 1).is_err());
        assert_eq!(
            super::realized_three_usd_reserve_credit_e8s(100, 100, 60),
            Some(60),
        );
        assert_eq!(
            super::realized_three_usd_reserve_credit_e8s(100, 100, 101),
            Some(100),
        );
        assert_eq!(
            super::realized_three_usd_reserve_credit_e8s(100, 0, 0),
            None,
        );
    }
}

/// Deterministic subaccount for protocol-held 3USD reserves from SP liquidations.
pub fn protocol_3usd_reserves_subaccount() -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"protocol_3usd_reserves");
    hasher.finalize().into()
}

/// Pull 3USD from the stability pool into the protocol's reserves subaccount via ICRC-2.
/// The SP must have approved this canister to spend `amount` on `ledger` beforehand.
pub async fn transfer_3usd_to_reserves(
    ledger: Principal,
    from: Principal,
    amount: u64,
) -> Result<u64, TransferFromError> {
    let op_nonce = crate::state::mutate_state(|s| s.next_op_nonce());
    let protocol_id = ic_cdk::id();
    transfer_from_idempotent(
        ledger,
        Account { owner: from, subaccount: None },
        Account {
            owner: protocol_id,
            subaccount: Some(protocol_3usd_reserves_subaccount()),
        },
        amount as u128,
        op_nonce,
        None,
    )
    .await
}

// ─── Push-deposit helpers (Oisy wallet integration) ───

/// Compute a deterministic deposit subaccount for a given caller.
/// Subaccount = SHA-256(b"rumi-deposit" || caller.as_slice())
pub fn compute_deposit_subaccount(caller: &Principal) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"rumi-deposit");
    hasher.update(caller.as_slice());
    hasher.finalize().into()
}

/// Return the deposit Account for a caller. The account is owned by the
/// backend canister with a caller-specific subaccount.
pub fn get_deposit_account_for(caller: &Principal) -> Account {
    Account {
        owner: ic_cdk::id(),
        subaccount: Some(compute_deposit_subaccount(caller)),
    }
}

/// Query the ICRC-1 balance of a specific account on a ledger.
pub async fn get_balance_of(account: Account, ledger: Principal) -> Result<u64, String> {
    let result: Result<(Nat,), _> = ic_cdk::call(
        ledger,
        "icrc1_balance_of",
        (account,),
    )
    .await;
    match result {
        Ok((balance,)) => Ok(balance.0.to_u64().unwrap_or(0)),
        Err((code, msg)) => Err(format!("icrc1_balance_of failed: {:?} {}", code, msg)),
    }
}

#[derive(Debug)]
pub(crate) enum SweepDepositError {
    Transfer(String),
    Ledger(TransferError),
    AmbiguousCall { code: i32, message: String },
    AmbiguousResponse(String),
    AmountTooLow { minimum_amount: u64 },
    ExceedsCapacity { amount: u64, maximum_amount: u64 },
    PendingUnknown,
}

#[derive(Clone, Debug)]
pub(crate) struct SweepDepositReceipt {
    pub amount_e8s: u64,
    pub block_index: u64,
    pub journal: PushSweepJournal,
}

impl std::fmt::Display for SweepDepositError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transfer(message) => f.write_str(message),
            Self::Ledger(error) => write!(f, "sweep transfer error: {:?}", error),
            Self::AmbiguousCall { code, message } => {
                write!(f, "sweep transfer call outcome is ambiguous ({code}): {message}")
            }
            Self::AmbiguousResponse(message) => {
                write!(f, "sweep transfer response is ambiguous: {message}")
            }
            Self::AmountTooLow { minimum_amount } => {
                write!(f, "Deposit amount is below minimum {minimum_amount}")
            }
            Self::ExceedsCapacity { amount, maximum_amount } => write!(
                f,
                "Deposit amount ({amount}) exceeds the vault's remaining collateral capacity ({maximum_amount})"
            ),
            Self::PendingUnknown => f.write_str("a prior push sweep may have transferred funds; retry the same operation and prove the exact ledger transfer before starting another sweep"),
        }
    }
}

/// Sweep a pushed deposit only when its net amount fits the vault's inclusive
/// minimum/maximum bounds. Both checks run before the irreversible transfer.
pub(crate) async fn sweep_deposit_for_request(
    caller: &Principal,
    ledger: Principal,
    ledger_fee: u64,
    minimum_transfer_amount: u64,
    max_transfer_amount: u64,
    request: PushSweepRequest,
) -> Result<SweepDepositReceipt, SweepDepositError> {
    let subaccount = compute_deposit_subaccount(caller);
    let mut journal = if let Some(j) = read_state(|s| s.push_sweep_journals.get(caller).cloned()) {
        if j.owner != *caller || j.request != request || j.ledger != ledger {
            return Err(SweepDepositError::Transfer("an unresolved push sweep is bound to another owner/vault operation".into()));
        }
        j
    } else {
        let balance = get_balance_of(Account { owner: ic_cdk::id(), subaccount: Some(subaccount) }, ledger)
            .await.map_err(SweepDepositError::Transfer)?;
        let fee = cached_fee_for(ledger).unwrap_or(ledger_fee);
        if balance == 0 { return Err(SweepDepositError::Transfer("No deposit found in subaccount".into())); }
        if balance <= fee { return Err(SweepDepositError::Transfer(format!("Deposit balance ({balance}) is not enough to cover the ledger fee ({fee})"))); }
        let amount_e8s = balance - fee;
        ensure_sweep_amount_within_bounds(amount_e8s, minimum_transfer_amount, max_transfer_amount)?;
        mutate_state(|s| {
            if let Some(j) = s.push_sweep_journals.get(caller) {
                if j.owner == *caller && j.request == request && j.ledger == ledger { return Ok(j.clone()); }
                return Err(SweepDepositError::Transfer("an unresolved push sweep is bound to another owner/vault operation".into()));
            }
            let vault_id = match &request {
                PushSweepRequest::OpenVault { .. } => s.increment_vault_id(),
                PushSweepRequest::AddMargin { vault_id } => *vault_id,
            };
            let op_nonce = s.next_op_nonce_at(ic_cdk::api::time());
            let j = PushSweepJournal {
                owner: *caller, request: request.clone(), vault_id, ledger,
                from_subaccount: subaccount, to_owner: ic_cdk::id(), amount_e8s,
                fee_e8s: fee, memo: op_nonce.to_be_bytes().to_vec(),
                created_at_time_ns: nonce_to_created_at_time(op_nonce), op_nonce,
                dispatch_attempts: 0,
            };
            s.push_sweep_journals.insert(*caller, j.clone());
            Ok(j)
        })?
    };

    journal = mutate_state(|s| s.mark_push_sweep_dispatched(caller, &journal))
        .map_err(SweepDepositError::Transfer)?;
    let attempt = journal.dispatch_attempts;
    let block = transfer_deposit_idempotent_status(&journal).await.map_err(|error| {
        if attempt == 1 && matches!(&error, DurableTransferError::LedgerNoEffect(_)) {
            mutate_state(|s| s.release_push_sweep_after_first_no_effect(caller, &journal));
        }
        match error {
        DurableTransferError::LedgerNoEffect(TransferError::BadFee { expected_fee }) => {
            if attempt == 1 { SweepDepositError::Ledger(TransferError::BadFee { expected_fee }) } else { SweepDepositError::PendingUnknown }
        }
        DurableTransferError::LedgerNoEffect(error) if attempt == 1 => SweepDepositError::Ledger(error),
        // After an earlier ambiguous attempt, even a no-effect response (most
        // notably TooOld after the ledger's dedup horizon) cannot prove that
        // the original request never committed. Keep the saved tuple held.
        DurableTransferError::LedgerNoEffect(_) => SweepDepositError::PendingUnknown,
        DurableTransferError::AmbiguousCall { code, message } => {
            SweepDepositError::AmbiguousCall { code, message }
        }
        DurableTransferError::AmbiguousResponse(message) => {
            SweepDepositError::AmbiguousResponse(message)
        }
    }})?;

    log!(DEBUG,
        "[sweep_deposit] Swept {} from subaccount for {} on ledger {} (block {})",
        journal.amount_e8s, caller, ledger, block
    );

    Ok(SweepDepositReceipt { amount_e8s: journal.amount_e8s, block_index: block, journal })
}

async fn transfer_deposit_idempotent_status(
    journal: &PushSweepJournal,
) -> Result<u64, DurableTransferError> {
    let client = ICRC1Client { runtime: CdkRuntime, ledger_canister_id: journal.ledger };
    let outcome = client.transfer(push_sweep_transfer_arg(journal)).await;
    let result = classify_push_sweep_outcome(outcome);
    if let Err(DurableTransferError::LedgerNoEffect(TransferError::BadFee { expected_fee })) = &result {
        if let Some(fee) = expected_fee.0.to_u64() {
            set_cached_fee(journal.ledger, fee);
        }
    }
    result
}

/// A ledger `GenericError` is not accepted as proof of no transfer: a ledger
/// can commit and then fail while forming its response. Only a successful
/// block or exact-tuple Duplicate proves positive settlement.
fn classify_push_sweep_outcome(
    outcome: Result<Result<Nat, TransferError>, (i32, String)>,
) -> Result<u64, DurableTransferError> {
    match outcome {
        Ok(Err(TransferError::GenericError { error_code, message })) => {
            Err(DurableTransferError::AmbiguousResponse(format!(
                "ledger GenericError {error_code}: {message}"
            )))
        }
        other => classify_durable_transfer_outcome(other),
    }
}

fn push_sweep_transfer_arg(journal: &PushSweepJournal) -> TransferArg {
    TransferArg {
        from_subaccount: Some(journal.from_subaccount),
        to: Account { owner: journal.to_owner, subaccount: None },
        fee: Some(Nat::from(journal.fee_e8s)),
        created_at_time: Some(journal.created_at_time_ns),
        memo: Some(Memo::from(journal.memo.clone())),
        amount: Nat::from(journal.amount_e8s),
    }
}

async fn transfer_deposit_after_bounds<F, Fut>(
    transfer_amount: u64,
    minimum_transfer_amount: u64,
    max_transfer_amount: u64,
    transfer: F,
) -> Result<Result<u64, DurableTransferError>, SweepDepositError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<u64, DurableTransferError>>,
{
    ensure_sweep_amount_within_bounds(
        transfer_amount,
        minimum_transfer_amount,
        max_transfer_amount,
    )?;
    Ok(transfer().await)
}

fn ensure_sweep_amount_within_bounds(
    transfer_amount: u64,
    minimum_transfer_amount: u64,
    max_transfer_amount: u64,
) -> Result<(), SweepDepositError> {
    if transfer_amount < minimum_transfer_amount {
        return Err(SweepDepositError::AmountTooLow {
            minimum_amount: minimum_transfer_amount,
        });
    }
    if transfer_amount > max_transfer_amount {
        return Err(SweepDepositError::ExceedsCapacity {
            amount: transfer_amount,
            maximum_amount: max_transfer_amount,
        });
    }
    Ok(())
}

/// Approve a spender to transfer icUSD from the protocol canister.
/// Used by interest distribution to approve the 3pool for `donate`.
///
/// Sets `created_at_time` from a fresh nonce so the ledger can dedup, and
/// treats `ApproveError::Duplicate { duplicate_of }` as success (the approve
/// already landed at that block — same effective allowance).
pub async fn approve_icusd(spender: Principal, amount: u64) -> Result<u64, ApproveError> {
    if generic_icrc_dispatch_is_held() {
        return Err(ApproveError::GenericError {
            error_code: Nat::from(0u8),
            message: "generic ICRC dispatch is held by an unrepresentable confirmed receipt"
                .into(),
        });
    }
    let (ledger, op_nonce) = crate::state::mutate_state(|s| (s.icusd_ledger_principal, s.next_op_nonce()));
    let created_at_time = nonce_to_created_at_time(op_nonce);
    let memo = nonce_to_memo(op_nonce);
    let spender_account = Account { owner: spender, subaccount: None };
    let receipt = crate::state::UnsupportedIcrcReceipt {
        operation_id: op_nonce,
        operation: crate::state::UnsupportedIcrcOperation::Approve,
        ledger,
        source: Some(Account { owner: ic_cdk::id(), subaccount: None }),
        destination: spender_account.clone(),
        amount: Nat::from(amount),
        fee: None,
        created_at_time,
        memo: memo.0.as_slice().to_vec(),
        block_index: Nat::from(0u8),
    };

    let result: Result<(Result<Nat, ApproveError>,), _> = ic_cdk::call(
        ledger,
        "icrc2_approve",
        (ApproveArgs {
            from_subaccount: None,
            spender: spender_account,
            amount: Nat::from(amount),
            expected_allowance: None,
            expires_at: None,
            fee: None,
            created_at_time: Some(created_at_time),
            memo: Some(memo),
        },),
    ).await;
    handle_approve_outcome(ledger, result.map(|(outcome,)| outcome), Some(receipt))
}

fn handle_approve_outcome(
    ledger: Principal,
    outer: Result<
        Result<Nat, ApproveError>,
        (ic_cdk::api::call::RejectionCode, String),
    >,
    receipt: Option<crate::state::UnsupportedIcrcReceipt>,
) -> Result<u64, ApproveError> {
    match outer {
        Ok(Ok(block_index)) => match block_index.0.to_u64() {
            Some(block) => Ok(block),
            None => {
                if let Some(receipt) = receipt {
                    record_unsupported_icrc_receipt(receipt, block_index);
                }
                Err(ApproveError::GenericError {
                    error_code: Nat::from(0u8),
                    message: unsupported_icrc_receipt_message("approval"),
                })
            }
        },
        Ok(Err(ApproveError::Duplicate { duplicate_of })) => {
            let block = match duplicate_of.0.to_u64() {
                Some(block) => block,
                None => {
                    if let Some(receipt) = receipt {
                        record_unsupported_icrc_receipt(receipt, duplicate_of);
                    }
                    return Err(ApproveError::GenericError {
                        error_code: Nat::from(0u8),
                        message: unsupported_icrc_receipt_message("duplicate approval"),
                    });
                }
            };
            log!(DEBUG,
                "[approve_icusd] ledger {} reported Duplicate; treating as success (block {})",
                ledger, block
            );
            Ok(block)
        }
        Ok(Err(ApproveError::BadFee { expected_fee })) => {
            if let Some(fee) = expected_fee.0.to_u64() {
                set_cached_fee(ledger, fee);
            } else {
                log!(DEBUG,
                    "[approve_icusd] ledger {} returned an out-of-range BadFee; leaving the fee cache unchanged",
                    ledger
                );
            }
            Err(ApproveError::BadFee { expected_fee })
        }
        Ok(Err(e)) => Err(e),
        Err((code, msg)) => Err(ApproveError::GenericError {
            error_code: Nat::from(code as u64),
            message: msg,
        }),
    }
}

#[cfg(test)]
mod generic_icrc_nat_boundary_tests {
    use super::{
        generic_icrc_dispatch_is_held, handle_approve_outcome, handle_transfer_from_outcome,
        handle_transfer_outcome, LEDGER_FEE_CACHE,
    };
    use candid::{Nat, Principal};
    use icrc_ledger_types::icrc1::account::Account;
    use icrc_ledger_types::icrc1::transfer::TransferError;
    use icrc_ledger_types::icrc2::approve::ApproveError;
    use icrc_ledger_types::icrc2::transfer_from::TransferFromError;

    fn wide() -> Nat {
        Nat::from(u128::from(u64::MAX) + 1)
    }

    fn receipt(
        operation_id: u128,
        operation: crate::state::UnsupportedIcrcOperation,
    ) -> crate::state::UnsupportedIcrcReceipt {
        crate::state::UnsupportedIcrcReceipt {
            operation_id,
            operation,
            ledger: Principal::from_slice(&[91]),
            source: Some(Account {
                owner: Principal::from_slice(&[1]),
                subaccount: None,
            }),
            destination: Account {
                owner: Principal::from_slice(&[2]),
                subaccount: None,
            },
            amount: Nat::from(5u8),
            fee: None,
            created_at_time: 7,
            memo: vec![8],
            block_index: Nat::from(0u8),
        }
    }

    fn assert_quarantined(operation_id: u128) {
        let stored = crate::state::read_state(|state| {
            state.unsupported_icrc_receipts.get(&operation_id).cloned()
        })
        .expect("wide confirmed receipt must be durable");
        assert_eq!(stored.block_index, wide());
        assert!(generic_icrc_dispatch_is_held());
    }

    #[test]
    fn confirmed_wide_block_indexes_are_quarantined_and_hold_future_dispatch() {
        let ledger = Principal::from_slice(&[91]);
        crate::state::replace_state(crate::state::State::default());
        assert!(matches!(
            handle_transfer_outcome(
                ledger,
                Ok(Ok(wide())),
                Some(receipt(1, crate::state::UnsupportedIcrcOperation::Transfer)),
            ),
            Err(TransferError::GenericError { .. })
        ));
        assert_quarantined(1);

        crate::state::replace_state(crate::state::State::default());
        assert!(matches!(
            handle_transfer_from_outcome(
                ledger,
                Ok(Err(TransferFromError::Duplicate { duplicate_of: wide() })),
                Some(receipt(
                    2,
                    crate::state::UnsupportedIcrcOperation::TransferFrom,
                )),
            ),
            Err(TransferFromError::GenericError { .. })
        ));
        assert_quarantined(2);
        let blocked_retry = futures::executor::block_on(super::transfer_from_idempotent(
            ledger,
            Account {
                owner: Principal::from_slice(&[1]),
                subaccount: None,
            },
            Account {
                owner: Principal::from_slice(&[2]),
                subaccount: None,
            },
            5,
            99,
            None,
        ));
        assert!(matches!(
            blocked_retry,
            Err(TransferFromError::GenericError { .. })
        ));

        crate::state::replace_state(crate::state::State::default());
        assert!(matches!(
            handle_approve_outcome(
                ledger,
                Ok(Ok(wide())),
                Some(receipt(3, crate::state::UnsupportedIcrcOperation::Approve)),
            ),
            Err(ApproveError::GenericError { .. })
        ));
        assert_quarantined(3);
    }

    #[test]
    fn wide_bad_fee_never_overwrites_the_cache_with_zero() {
        let ledger = Principal::from_slice(&[92]);
        LEDGER_FEE_CACHE.with(|cache| {
            cache.borrow_mut().insert(ledger, (77, 1));
        });

        assert!(matches!(
            handle_transfer_outcome(
                ledger,
                Ok(Err(TransferError::BadFee { expected_fee: wide() })),
                None,
            ),
            Err(TransferError::BadFee { .. })
        ));
        assert!(matches!(
            handle_transfer_from_outcome(
                ledger,
                Ok(Err(TransferFromError::BadFee { expected_fee: wide() })),
                None,
            ),
            Err(TransferFromError::BadFee { .. })
        ));
        assert!(matches!(
            handle_approve_outcome(
                ledger,
                Ok(Err(ApproveError::BadFee { expected_fee: wide() })),
                None,
            ),
            Err(ApproveError::BadFee { .. })
        ));

        LEDGER_FEE_CACHE.with(|cache| {
            assert_eq!(cache.borrow().get(&ledger).map(|(fee, _)| *fee), Some(77));
            cache.borrow_mut().remove(&ledger);
        });
    }

    #[test]
    fn representable_blocks_keep_existing_success_semantics() {
        let ledger = Principal::from_slice(&[93]);
        assert_eq!(
            handle_transfer_outcome(ledger, Ok(Ok(Nat::from(7u64))), None),
            Ok(7)
        );
        assert_eq!(
            handle_transfer_from_outcome(
                ledger,
                Ok(Err(TransferFromError::Duplicate { duplicate_of: Nat::from(8u64) })),
                None,
            ),
            Ok(8)
        );
        assert_eq!(
            handle_approve_outcome(ledger, Ok(Ok(Nat::from(9u64))), None),
            Ok(9)
        );
    }

    #[test]
    fn legacy_state_without_quarantine_map_decodes_empty() {
        let state = crate::state::State::default();
        let mut encoded = Vec::new();
        ciborium::ser::into_writer(&state, &mut encoded).unwrap();
        let mut value: ciborium::value::Value =
            ciborium::de::from_reader(encoded.as_slice()).unwrap();
        let ciborium::value::Value::Map(fields) = &mut value else {
            panic!("State CBOR must be a map")
        };
        fields.retain(|(key, _)| {
            !matches!(key, ciborium::value::Value::Text(text) if text == "unsupported_icrc_receipts")
        });
        let mut legacy = Vec::new();
        ciborium::ser::into_writer(&value, &mut legacy).unwrap();
        let restored: crate::state::State =
            ciborium::de::from_reader(legacy.as_slice()).unwrap();
        assert!(restored.unsupported_icrc_receipts.is_empty());
    }

    #[test]
    fn populated_wide_receipt_survives_state_cbor_round_trip() {
        let mut state = crate::state::State::default();
        let mut wide_receipt = receipt(44, crate::state::UnsupportedIcrcOperation::Transfer);
        wide_receipt.block_index = wide();
        state
            .unsupported_icrc_receipts
            .insert(wide_receipt.operation_id, wide_receipt.clone());

        let mut encoded = Vec::new();
        ciborium::ser::into_writer(&state, &mut encoded).unwrap();
        let restored: crate::state::State =
            ciborium::de::from_reader(encoded.as_slice()).unwrap();

        assert_eq!(
            restored.unsupported_icrc_receipts.get(&44),
            Some(&wide_receipt)
        );
        assert_eq!(
            restored.unsupported_icrc_receipts[&44].block_index,
            wide()
        );
    }
}

#[cfg(test)]
mod sweep_deposit_limit_tests {
    use super::{
        classify_durable_transfer_outcome, classify_push_sweep_outcome, push_sweep_transfer_arg,
        transfer_deposit_after_bounds, transfer_with_nonce_status_and_guard,
        DurableTransferError, SweepDepositError, ThreeUsdReserveIngressAdmissionGuard,
    };
    use crate::state::{PushSweepJournal, PushSweepRequest};
    use candid::Principal;
    use candid::Nat;
    use icrc_ledger_types::icrc1::transfer::TransferError;
    use std::cell::Cell;

    #[test]
    fn sweep_limit_accepts_exact_remaining_capacity() {
        let transferred = Cell::new(false);
        let result = futures::executor::block_on(transfer_deposit_after_bounds(
            12,
            3,
            12,
            || {
                transferred.set(true);
                async { Ok(44) }
            },
        ));
        assert_eq!(result.unwrap().unwrap(), 44);
        assert!(transferred.get());
    }

    #[test]
    fn sweep_limit_rejects_before_transfer_when_capacity_is_exceeded() {
        let transferred = Cell::new(false);
        assert!(matches!(
            futures::executor::block_on(transfer_deposit_after_bounds(
                13,
                3,
                12,
                || {
                    transferred.set(true);
                    async { Ok(44) }
                },
            )),
            Err(SweepDepositError::ExceedsCapacity { .. })
        ));
        assert!(!transferred.get());
    }

    #[test]
    fn sweep_limit_rejects_below_minimum_before_transfer() {
        let transferred = Cell::new(false);
        assert!(matches!(
            futures::executor::block_on(transfer_deposit_after_bounds(
                2,
                3,
                12,
                || {
                    transferred.set(true);
                    async { Ok(44) }
                },
            )),
            Err(SweepDepositError::AmountTooLow { minimum_amount: 3 })
        ));
        assert!(!transferred.get());
    }

    #[test]
    fn sweep_transfer_classifies_ledger_no_effect_separately_from_ambiguous_reject() {
        let no_effect = classify_durable_transfer_outcome(Ok(Err(TransferError::BadFee {
            expected_fee: Nat::from(10u64),
        })));
        assert!(matches!(
            no_effect,
            Err(DurableTransferError::LedgerNoEffect(TransferError::BadFee { .. }))
        ));

        let ambiguous = classify_durable_transfer_outcome(Err((5, "ledger call rejected".into())));
        assert!(matches!(
            ambiguous,
            Err(DurableTransferError::AmbiguousCall { code: 5, .. })
        ));

        let typed_no_effect = classify_durable_transfer_outcome(Ok(Err(
            TransferError::TemporarilyUnavailable,
        )));
        assert!(matches!(
            typed_no_effect,
            Err(DurableTransferError::LedgerNoEffect(
                TransferError::TemporarilyUnavailable
            ))
        ));
    }

    #[test]
    fn reserve_payout_commit_with_lost_reply_never_authorizes_refund() {
        let committed_but_reply_lost = DurableTransferError::AmbiguousResponse(
            "ledger committed payout but the reply could not be decoded".into(),
        );
        assert!(!super::reserve_redemption_payout_refund_allowed(
            &committed_but_reply_lost
        ));
        let definite_no_effect = DurableTransferError::LedgerNoEffect(
            TransferError::BadFee { expected_fee: Nat::from(10u64) },
        );
        assert!(super::reserve_redemption_payout_refund_allowed(
            &definite_no_effect
        ));
    }

    #[test]
    fn refund_too_old_is_no_effect_only_after_a_typed_no_effect_retry() {
        use crate::state::ReserveRedemptionPhase as Phase;

        assert!(matches!(
            super::classify_reserve_redemption_refund_too_old(Phase::RefundRetrySubmitted, true),
            DurableTransferError::LedgerNoEffect(TransferError::TooOld)
        ));
        for phase in [Phase::RefundSubmitted, Phase::RefundNoEffect, Phase::PayoutSettled] {
            assert!(matches!(
                super::classify_reserve_redemption_refund_too_old(phase, false),
                DurableTransferError::AmbiguousResponse(_)
            ), "TooOld must remain ambiguous outside the persisted same-tuple retry dispatch");
        }
        assert!(matches!(
            super::classify_reserve_redemption_refund_too_old(Phase::RefundRetrySubmitted, false),
            DurableTransferError::AmbiguousResponse(_)
        ), "TooOld on a newly renewed tuple is still its ambiguous first attempt");
    }

    #[test]
    fn reserve_pull_releases_only_typed_no_effect_and_holds_rejects() {
        use icrc_ledger_types::icrc2::transfer_from::TransferFromError;

        assert!(matches!(
            super::classify_reserve_redemption_pull_outcome(Ok(Err(
                TransferFromError::InsufficientAllowance {
                    allowance: Nat::from(0u64),
                }
            ))),
            Err(super::ReserveRedemptionPullError::DefinitiveNoEffect(
                TransferFromError::InsufficientAllowance { .. }
            ))
        ));
        assert!(matches!(
            super::classify_reserve_redemption_pull_outcome(Err((5, "reply lost".into()))),
            Err(super::ReserveRedemptionPullError::Ambiguous(_))
        ));
        assert!(matches!(
            super::classify_reserve_redemption_pull_outcome(Ok(Err(
                TransferFromError::GenericError {
                    error_code: Nat::from(5u64),
                    message: "ledger response ambiguous".into(),
                }
            ))),
            Err(super::ReserveRedemptionPullError::Ambiguous(_))
        ));
    }

    #[test]
    fn durable_transfer_requires_a_representable_block_index() {
        assert_eq!(
            classify_durable_transfer_outcome(Ok(Ok(Nat::from(123u64)))).unwrap(),
            123
        );
        assert_eq!(
            classify_durable_transfer_outcome(Ok(Err(TransferError::Duplicate {
                duplicate_of: Nat::from(456u64),
            })))
            .unwrap(),
            456
        );

        assert!(matches!(
            classify_durable_transfer_outcome(Ok(Ok(Nat::from(u64::MAX as u128 + 1)))),
            Err(DurableTransferError::AmbiguousResponse(_))
        ));
        assert!(matches!(
            classify_durable_transfer_outcome(Ok(Err(TransferError::Duplicate {
                duplicate_of: Nat::from(u64::MAX as u128 + 1),
            }))),
            Err(DurableTransferError::AmbiguousResponse(_))
        ));
    }

    #[test]
    fn concurrent_three_usd_default_account_admission_blocks_status_transfer_before_dispatch() {
        let ledger = Principal::from_slice(&[17]);
        crate::state::replace_state(crate::state::State::default());
        crate::state::mutate_state(|state| state.three_pool_canister = Some(ledger));

        let existing_admission = ThreeUsdReserveIngressAdmissionGuard::try_acquire()
            .expect("first 3USD default-account operation acquires the guard");
        let dispatched = std::cell::Cell::new(false);
        let held = futures::executor::block_on(transfer_with_nonce_status_and_guard(
            ledger,
            None,
            || async {
                dispatched.set(true);
                Ok(Ok(Nat::from(77u64)))
            },
        ));
        assert!(matches!(
            held,
            Err(DurableTransferError::LedgerNoEffect(
                TransferError::GenericError { .. }
            ))
        ));
        assert!(!dispatched.get(), "guard rejection must precede ledger dispatch");

        drop(existing_admission);
        let retried = futures::executor::block_on(transfer_with_nonce_status_and_guard(
            ledger,
            None,
            || async {
                dispatched.set(true);
                Ok(Ok(Nat::from(78u64)))
            },
        ));
        assert_eq!(retried.unwrap(), 78);
        assert!(dispatched.get(), "transfer may dispatch after guard release");
    }

    #[test]
    fn reply_loss_retry_reuses_complete_transfer_tuple_and_duplicate_proves_credit_block() {
        let journal = PushSweepJournal {
            owner: Principal::from_slice(&[1]),
            request: PushSweepRequest::AddMargin { vault_id: 91 },
            vault_id: 91,
            ledger: Principal::from_slice(&[2]),
            from_subaccount: [3; 32],
            to_owner: Principal::from_slice(&[4]),
            amount_e8s: 5_000,
            fee_e8s: 100,
            memo: 77u128.to_be_bytes().to_vec(),
            created_at_time_ns: 12_000,
            op_nonce: 77,
            dispatch_attempts: 1,
        };
        let original = push_sweep_transfer_arg(&journal);
        let retry = push_sweep_transfer_arg(&PushSweepJournal { dispatch_attempts: 2, ..journal });
        assert_eq!(original.from_subaccount, retry.from_subaccount);
        assert_eq!(original.to, retry.to);
        assert_eq!(original.amount, retry.amount);
        assert_eq!(original.fee, retry.fee);
        assert_eq!(original.memo, retry.memo);
        assert_eq!(original.created_at_time, retry.created_at_time);

        assert!(matches!(
            classify_push_sweep_outcome(Ok(Err(TransferError::GenericError {
                error_code: Nat::from(5u64), message: "commit then response error".into(),
            }))),
            Err(DurableTransferError::AmbiguousResponse(_))
        ));
        assert_eq!(
            classify_push_sweep_outcome(Ok(Err(TransferError::Duplicate {
                duplicate_of: Nat::from(123u64),
            }))).unwrap(),
            123
        );
        assert!(matches!(
            classify_push_sweep_outcome(Ok(Err(TransferError::TooOld))),
            Err(DurableTransferError::LedgerNoEffect(TransferError::TooOld))
        ));
    }
}
