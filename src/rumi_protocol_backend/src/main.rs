use candid::{candid_method, Principal};
use candid::{CandidType, Deserialize};
use ic_canister_log::log;
use ic_canisters_http_types::{HttpRequest, HttpResponse, HttpResponseBuilder};
use ic_cdk_macros::{init, post_upgrade, pre_upgrade, query, update};
use rumi_protocol_backend::chains::evm::public_readiness::{
    bounded_distinct_rpc_endpoint_count, collateral_config_matches_expected,
    conflux_mainnet_public_risk_blockers, debt_config_matches_expected, effective_debt_config,
    enforce_conflux_mainnet_public_risk_gate, expected_evm_rpc_principal,
    expected_liquidation_config_digest, hot_wallet_balance_is_fresh, liquidation_config_digest,
    liquidation_config_matches_expected, CONFLUX_MAINNET_EXPECTED_ECDSA_KEY_NAME,
    CONFLUX_MAINNET_PUBLIC_ICUSD_CONTRACT, HOT_WALLET_BALANCE_MAX_AGE_NS,
};
use rumi_protocol_backend::event;
use rumi_protocol_backend::logs::DEBUG;
use rumi_protocol_backend::management;
use rumi_protocol_backend::state::mutate_state;
use rumi_protocol_backend::storage::events;
use rumi_protocol_backend::treasury;
use rumi_protocol_backend::LiquidityStatus;
use rumi_protocol_backend::{
    event::Event,
    logs::INFO,
    numeric::{Ratio, UsdIcp, ICP, ICUSD},
    state::{read_state, replace_state, Mode, RateCurveV2, State},
    vault::{CandidVault, OpenVaultSuccess, VaultArg},
    CollateralInterestInfo, CollateralSnapshot, CollateralTotals, EventTypeFilter,
    BotProofAuditEventsResponse, BotProofAuditRecord, EventsByPrincipalPagedResponse, Fees,
    ForwardFilteredEventsResponse, GetEventsArg,
    GetEventsFilteredResponse, GetSnapshotsArg, InterestSplitArg, PerCollateralRateCurve,
    PreparedRedemptionOffer, ProtocolArg, ProtocolError, ProtocolSnapshot, ProtocolStatus,
    RedeemQuotedRequest, RedemptionError, RedemptionOfferRefreshError, RedemptionPreview,
    RedemptionQueue, RedemptionQuote, RedemptionResult, ReserveBalance, ReserveRedemptionResult,
    StabilityPoolLiquidationResult, StableTokenType, SuccessWithFee, SupplyAudit, SupplyAuditEntry,
    VaultArgWithToken, VaultHistoryPagedResponse, VaultsPageResponse, XrpSpAbsorbPreflight,
    XrpSpAbsorbRequest, XrpSpAbsorbResult, MAX_EVENTS_BY_PRINCIPAL_LEGACY,
    MAX_EVENTS_BY_PRINCIPAL_OUTPUT, MAX_EVENTS_BY_PRINCIPAL_SCAN, MAX_VAULTS_LEGACY_PAGE,
    MAX_VAULTS_PAGE_LIMIT, MAX_VAULT_HISTORY, PROTOCOL_STATUS_SNAPSHOT_TTL_NANOS,
    TREASURY_STATS_SNAPSHOT_TTL_NANOS,
};
use rust_decimal::prelude::FromPrimitive;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;

/// Stability pool configuration
#[derive(CandidType, Deserialize, Debug)]
pub struct StabilityPoolConfig {
    pub stability_pool_canister: Option<Principal>,
    pub liquidation_discount: u64,
    pub enabled: bool,
}

#[derive(CandidType, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PendingIcusdRefundView {
    pub burn_block_index: u64,
    pub amount_e8s: u64,
    pub retry_count: u8,
    pub held_for_manual_retry: bool,
}

#[derive(CandidType, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ReserveRedemptionStatus {
    pub icusd_amount_e8s: u64,
    pub stable_token: Principal,
    pub stable_amount_e6s: u64,
    pub treasury_fee_e6s: u64,
    pub pull_block_index: Option<u64>,
    pub payout_block_index: Option<u64>,
    pub treasury_block_index: Option<u64>,
    pub refund_amount_e8s: Option<u64>,
    pub refund_block_index: Option<u64>,
    pub phase: String,
}

/// Controller-only release preflight view. The sole journal's presence and
/// operation ID are enough to detect downgrade-sensitive retained state.
#[derive(CandidType, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ReserveRedemptionAdminStatus {
    pub journal_count: u64,
    pub operation_id: Option<u128>,
    pub phase: Option<String>,
    pub unresolved_leg: Option<ReserveRedemptionLegHint>,
}

/// Exact transfer coordinates for resolving the current ambiguous ledger leg.
/// The tuple is copied from the durable journal; `spender` is populated only
/// for the ICRC-2 pull.
#[derive(CandidType, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ReserveRedemptionLegHint {
    pub leg: String,
    pub ledger: Principal,
    pub from: icrc_ledger_types::icrc1::account::Account,
    pub to: icrc_ledger_types::icrc1::account::Account,
    pub amount: u64,
    pub memo: Vec<u8>,
    pub created_at_time_ns: u64,
    pub spender: Option<icrc_ledger_types::icrc1::account::Account>,
}

fn reserve_redemption_unresolved_leg_hint(
    row: &rumi_protocol_backend::state::ReserveRedemptionJournal,
) -> Option<ReserveRedemptionLegHint> {
    use rumi_protocol_backend::state::ReserveRedemptionPhase as P;
    use icrc_ledger_types::icrc1::account::Account;

    let backend_account = |subaccount: Option<[u8; 32]>| Account {
        owner: row.pull_to.owner,
        subaccount,
    };
    match row.phase {
        P::PullSubmitted => Some(ReserveRedemptionLegHint {
            leg: "pull".into(),
            ledger: row.pull_ledger,
            from: row.pull_from.clone(),
            to: row.pull_to.clone(),
            amount: row.pull_amount_e8s,
            memo: row.pull_memo.clone(),
            created_at_time_ns: row.pull_created_at_time_ns,
            spender: Some(backend_account(None)),
        }),
        P::PayoutSubmitted | P::PayoutAmbiguous => Some(ReserveRedemptionLegHint {
            leg: "payout".into(),
            ledger: row.payout_ledger,
            from: backend_account(row.payout_from_subaccount),
            to: row.payout_to.clone(),
            amount: row.payout_amount_e6s,
            memo: row.payout_memo.clone(),
            created_at_time_ns: row.payout_created_at_time_ns,
            spender: None,
        }),
        P::TreasuryFeeSubmitted | P::TreasuryFeeAmbiguous => Some(ReserveRedemptionLegHint {
            leg: "treasury_fee".into(),
            ledger: row.treasury_ledger?,
            from: backend_account(None),
            to: row.treasury_to.clone()?,
            amount: row.treasury_amount_e6s?,
            memo: row.treasury_memo.clone()?,
            created_at_time_ns: row.treasury_created_at_time_ns?,
            spender: None,
        }),
        P::RefundSubmitted | P::RefundRetrySubmitted => Some(ReserveRedemptionLegHint {
            leg: "refund".into(),
            ledger: row.refund_ledger?,
            from: backend_account(None),
            to: Account { owner: row.caller, subaccount: None },
            amount: row.refund_amount_e8s?,
            memo: row.refund_memo.clone()?,
            created_at_time_ns: row.refund_created_at_time_ns?,
            spender: None,
        }),
        _ => None,
    }
}

fn reserve_redemption_phase_name(
    phase: rumi_protocol_backend::state::ReserveRedemptionPhase,
) -> &'static str {
    use rumi_protocol_backend::state::ReserveRedemptionPhase as P;
    match phase {
        P::PullSubmitted => "pull_submitted",
        P::PullSettled => "pull_settled",
        P::PayoutSubmitted => "payout_submitted",
        P::PayoutNoEffect => "payout_no_effect",
        P::PayoutSettled => "payout_settled",
        P::PayoutAmbiguous => "payout_ambiguous",
        P::TreasuryFeeSubmitted => "treasury_fee_submitted",
        P::TreasuryFeeSettled => "treasury_fee_settled",
        P::TreasuryFeeNoEffect => "treasury_fee_no_effect",
        P::TreasuryFeeAmbiguous => "treasury_fee_ambiguous",
        P::RefundSubmitted => "refund_submitted",
        P::RefundRetrySubmitted => "refund_retry_submitted",
        P::RefundNoEffect => "refund_no_effect",
        P::RefundSettled => "refund_settled",
    }
}

fn reserve_redemption_admin_status_in(state: &State) -> ReserveRedemptionAdminStatus {
    let journal_count = u64::try_from(state.reserve_redemption_journals.len()).unwrap_or(u64::MAX);
    let sole = if journal_count == 1 {
        state.reserve_redemption_journals.values().next()
    } else {
        None
    };
    ReserveRedemptionAdminStatus {
        journal_count,
        operation_id: sole.map(|row| row.operation_id),
        phase: sole.map(|row| reserve_redemption_phase_name(row.phase).to_string()),
        unresolved_leg: sole.and_then(reserve_redemption_unresolved_leg_hint),
    }
}

fn controller_authorization(is_controller: bool) -> Result<(), ProtocolError> {
    if is_controller {
        Ok(())
    } else {
        Err(ProtocolError::CallerNotOwner)
    }
}

fn reserve_redemption_status_in(
    state: &State,
    caller: Principal,
) -> Option<ReserveRedemptionStatus> {
    let row = state
        .reserve_redemption_journals
        .values()
        .find(|row| row.caller == caller)?;
    Some(ReserveRedemptionStatus {
        icusd_amount_e8s: row.icusd_amount_e8s,
        stable_token: row.payout_ledger,
        stable_amount_e6s: row.payout_amount_e6s,
        treasury_fee_e6s: row.treasury_amount_e6s.unwrap_or(0),
        pull_block_index: row.pull_block_index,
        payout_block_index: row.payout_block_index,
        treasury_block_index: row.treasury_block_index,
        refund_amount_e8s: row.refund_amount_e8s,
        refund_block_index: row.refund_block_index,
        phase: reserve_redemption_phase_name(row.phase).into(),
    })
}

fn reserve_redemption_status_for(caller: Principal) -> Option<ReserveRedemptionStatus> {
    read_state(|state| reserve_redemption_status_in(state, caller))
}

fn pending_refund_visible_to(claim_owner: Principal, caller: Principal) -> bool {
    claim_owner == caller
}

#[cfg(feature = "self_check")]
fn ok_or_die(result: Result<(), String>) {
    if let Err(msg) = result {
        ic_cdk::println!("{}", msg);
        ic_cdk::trap(&msg);
    }
}

/// Checks that Elliptic Core Canister state is internally consistent.
#[cfg(feature = "self_check")]
fn check_invariants() -> Result<(), String> {
    use rumi_protocol_backend::event::replay_with_pending_payout_events;

    read_state(|s| {
        s.check_invariants()?;

        let events: Vec<_> = rumi_protocol_backend::storage::events().collect();
        let recovered_state = replay_with_pending_payout_events(
            events.clone().into_iter(),
            rumi_protocol_backend::storage::pending_payout_events(),
        )
        .unwrap_or_else(|e| panic!("failed to replay log {:?}: {:?}", events, e));

        recovered_state.check_invariants()?;

        // A running timer can temporarily violate invariants.
        if (!s.is_timer_running) {
            s.check_semantically_eq(&recovered_state)?;
        }

        Ok(())
    })
}

fn check_postcondition<T>(t: T) -> T {
    #[cfg(feature = "self_check")]
    ok_or_die(check_invariants());
    t
}

/// Validates caller identity and ensures a fresh price is available.
/// If the cached ICP price is older than the freshness threshold, triggers
/// an on-demand XRC fetch before proceeding. This allows the background
/// timer to poll lazily (every 300s) while guaranteeing fresh prices for
/// actual operations.
///
/// Wave-14c CDP-16: this function is `async` because the on-demand XRC
/// fetch (`ensure_fresh_price().await`) is a real `await` suspension point
/// whenever the cached price misses the freshness window. Callers must NOT
/// hold a `read_state` snapshot or any in-flight reference across
/// `validate_call().await`: state can mutate during the suspension (e.g.
/// the price gets refreshed, mode flips, an admin setter runs). Always
/// re-read the fields you need AFTER `validate_call().await` returns.
///
/// The cache-hit path is also async (no work done other than the conditional)
/// but yields once to the executor; in either case, treat the call as a
/// suspension boundary.
async fn validate_call() -> Result<(), ProtocolError> {
    validate_authenticated_not_frozen()?;
    rumi_protocol_backend::xrc::ensure_fresh_price().await
}

/// Journal recovery may finish an exact reserved borrow without fresh market
/// data. Frozen state still suspends every state-changing operation.
fn validate_authenticated_not_frozen() -> Result<(), ProtocolError> {
    if ic_cdk::caller() == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    validate_not_frozen()
}

/// Exact collateral-pull replays must be able to resolve after mode/oracle
/// changes. The vault module still checks owner, operation ID, and full request
/// equality before it can redispatch the pinned tuple.
fn has_recoverable_vault_operation(owner: Principal, operation_id: u64) -> bool {
    rumi_protocol_backend::state::read_state(|state| {
        state.vault_collateral_pull_journals.get(&owner).is_some_and(|journal| {
            journal.operation_id == operation_id
                && !matches!(
                    journal.phase,
                    rumi_protocol_backend::state::VaultCollateralPullPhase::Prepared
                        | rumi_protocol_backend::state::VaultCollateralPullPhase::SafeNoEffect { .. }
                )
        })
    })
}

/// The emergency freeze remains authoritative even for exact ledger retries.
fn validate_not_frozen() -> Result<(), ProtocolError> {
    if read_state(|s| s.frozen) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "Protocol is frozen. All operations are suspended pending admin review.".to_string(),
        ));
    }
    Ok(())
}

fn has_owned_pending_borrow_in_state(
    state: &rumi_protocol_backend::state::State,
    caller: Principal,
    vault_id: u64,
) -> bool {
    state
        .pending_borrow_mints
        .get(&vault_id)
        .is_some_and(|journal| journal.owner == caller)
}

fn validate_mode() -> Result<(), ProtocolError> {
    match read_state(|s| s.mode) {
        // Shared constructor keeps this entry-layer gate byte-identical to the
        // vault-module gates in vault::redeem_collateral / redeem_reserves
        // (audit RED-101).
        Mode::ReadOnly => Err(ProtocolError::read_only_mode()),
        Mode::GeneralAvailability => Ok(()),
        Mode::Recovery => Ok(()),
    }
}

/// Validates price freshness for liquidation operations.
/// Liquidations are critical for protocol solvency, so we require fresh prices.
fn validate_price_for_liquidation() -> Result<(), ProtocolError> {
    read_state(|s| s.check_price_not_too_old())
}

/// Wave-5 LIQ-007: emergency brake for liquidations. Decoupled from `validate_mode`
/// because ReadOnly auto-latches on TCR < 100% and liquidations should remain open
/// in that state (they reduce bad debt). `liquidation_frozen` is the explicit
/// admin switch to halt liquidations during a confirmed oracle/dependency outage
/// where liquidating against the cached price would be unsafe.
fn validate_liquidation_not_frozen() -> Result<(), ProtocolError> {
    if read_state(|s| s.liquidation_frozen) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "Liquidations are currently frozen by admin.".to_string(),
        ));
    }
    Ok(())
}

/// Wave-5 LIQ-006: refresh the cached price for a vault's collateral type before
/// a liquidation runs. `validate_price_for_liquidation` only checks the ICP
/// timestamp; for non-ICP vaults the cached `last_price` could be arbitrarily
/// stale if that collateral's background fetch has been failing. Looks up
/// `vault.collateral_type` via a small read_state, then awaits the on-demand
/// fetch. If the vault doesn't exist, we let the downstream call surface its
/// own `Vault not found` error rather than masking it here.
async fn validate_freshness_for_vault(vault_id: u64) -> Result<(), ProtocolError> {
    let collateral_type = read_state(|s| {
        s.vault_id_to_vaults
            .get(&vault_id)
            .map(|v| v.collateral_type)
    });
    match collateral_type {
        Some(ct) => rumi_protocol_backend::xrc::ensure_fresh_price_for(&ct).await,
        None => Ok(()),
    }
}

/// Debt-free native-XRP withdrawal is an ownership/accounting operation. All other
/// withdrawals retain their oracle gates; the vault module re-reads current state.
async fn validate_withdrawal_call(
    vault_id: u64,
    refresh_collateral: bool,
) -> Result<(), ProtocolError> {
    validate_authenticated_not_frozen()?;
    let (without_oracle, native_xrp) = read_state(|s| {
        (
            rumi_protocol_backend::vault::native_xrp_withdrawal_without_oracle(
                s,
                ic_cdk::caller(),
                vault_id,
            ),
            s.vault_id_to_vaults
                .get(&vault_id)
                .and_then(|v| s.get_collateral_config(&v.collateral_type))
                .is_some_and(|c| c.is_native_xrp()),
        )
    });
    if !without_oracle {
        validate_call().await?;
        if refresh_collateral || native_xrp {
            validate_freshness_for_vault(vault_id).await?;
        }
        validate_authenticated_not_frozen()?;
    }
    Ok(())
}

/// Audit ORACLE-001: refresh a collateral's cached price before a debt-increasing
/// or collateral-decreasing op whose collateral is given directly (the open-*
/// endpoints). `None` means ICP (the default collateral). `ensure_fresh_price_for`
/// delegates to `ensure_fresh_price` for ICP, so this is safe to call
/// unconditionally and mirrors `validate_freshness_for_vault` for the
/// by-vault-id endpoints. Without it, a non-ICP collateral whose background
/// fetch has been failing would let the borrower mint against a stale price.
async fn validate_freshness_for_collateral(
    collateral_type: Option<Principal>,
) -> Result<(), ProtocolError> {
    let ct = collateral_type.unwrap_or_else(|| read_state(|s| s.icp_collateral_type()));
    rumi_protocol_backend::xrc::ensure_fresh_price_for(&ct).await
}

/// Pre-filter to reduce cycle waste from anonymous spam.
/// Runs on ONE replica without consensus. Can be bypassed by malicious nodes.
/// NOT a security boundary — all real access control is inside each #[update] method.
#[ic_cdk_macros::inspect_message]
fn inspect_message() {
    let method = ic_cdk::api::call::method_name();
    let caller = ic_cdk::caller();

    match method.as_str() {
        // Query-like reads exposed as update for certification: accept all callers
        // and the read-only offer preparation endpoint never transfers funds.
        "icrc21_canister_call_consent_message" => {
            if rumi_protocol_backend::icrc21::consent_ingress_allowed(
                &method,
                ic_cdk::api::call::arg_data_raw_size(),
            ) {
                ic_cdk::api::call::accept_message();
            }
        }
        "icrc10_supported_standards" | "prepare_redemption_offer" | "get_three_usd_repayment_quote" => {
            ic_cdk::api::call::accept_message();
        }
        // M2 EVM-native self-serve: authority is the EIP-712 signature, so the IC
        // caller is irrelevant and ANONYMOUS ingress MUST be accepted (a relayer or
        // a wallet's anonymous agent forwards the signed intent). The in-method
        // signature verification + per-owner nonce/cap are the real boundary; this
        // accept just lets the message reach the method body. inspect_message is a
        // single-replica pre-filter, never a security boundary.
        "open_chain_vault_evm"
        | "borrow_chain_vault_evm"
        | "withdraw_chain_collateral_evm"
        | "close_chain_vault_evm" => {
            ic_cdk::api::call::accept_message();
        }
        // Everything else requires a non-anonymous caller
        _ => {
            if caller != Principal::anonymous() {
                ic_cdk::api::call::accept_message();
            }
            // Anonymous callers silently rejected — saves cycles on Candid decoding
        }
    }
}

// Wave-14b CDP-12 follow-up: track the active TimerId for each of the
// three CDP-12 timers so the developer-gated setters can clear-and-re-
// register in place. Transient (not persisted): every upgrade re-runs
// `setup_timers` which assigns fresh ids.
thread_local! {
    static XRC_FETCH_TIMER_ID: std::cell::Cell<Option<ic_cdk_timers::TimerId>> =
        const { std::cell::Cell::new(None) };
    static INTEREST_TREASURY_TIMER_ID: std::cell::Cell<Option<ic_cdk_timers::TimerId>> =
        const { std::cell::Cell::new(None) };
    static VAULT_CHECK_TIMER_ID: std::cell::Cell<Option<ic_cdk_timers::TimerId>> =
        const { std::cell::Cell::new(None) };
    // Phase 1b Task 15: Monad async loops. Same transient (not-persisted)
    // lifecycle — re-assigned fresh ids by `setup_timers` on every upgrade.
    static SETTLEMENT_TIMER_ID: std::cell::Cell<Option<ic_cdk_timers::TimerId>> =
        const { std::cell::Cell::new(None) };
    static OBSERVER_TIMER_ID: std::cell::Cell<Option<ic_cdk_timers::TimerId>> =
        const { std::cell::Cell::new(None) };
    // Task 12: foreign-chain interest harvest. Same transient lifecycle.
    static CHAIN_INTEREST_TIMER_ID: std::cell::Cell<Option<ic_cdk_timers::TimerId>> =
        const { std::cell::Cell::new(None) };
    // De-scaffold pass (2026-08-20): XRC-sourced chains price feed. Same
    // transient (not-persisted) lifecycle as every other timer here.
    static CHAINS_PRICE_TIMER_ID: std::cell::Cell<Option<ic_cdk_timers::TimerId>> =
        const { std::cell::Cell::new(None) };
    // Chain-1030-only proactive hot-wallet cache refresh. Fixed cadence (not
    // operator-tunable), independent of `observer_tick_interval_secs`, so
    // tuning the observer cadence can never widen the public-admission
    // stale-cache window. Same transient (not-persisted) lifecycle.
    static CONFLUX_HOT_WALLET_REFRESH_TIMER_ID: std::cell::Cell<Option<ic_cdk_timers::TimerId>> =
        const { std::cell::Cell::new(None) };
}

fn register_xrc_fetch_timer() {
    let secs = read_state(|s| s.xrc_fetch_interval_secs);
    XRC_FETCH_TIMER_ID.with(|cell| {
        if let Some(old) = cell.get() {
            ic_cdk_timers::clear_timer(old);
        }
        let new_id =
            ic_cdk_timers::set_timer_interval(std::time::Duration::from_secs(secs), || {
                ic_cdk::spawn(rumi_protocol_backend::xrc::fetch_icp_rate())
            });
        cell.set(Some(new_id));
    });
}

fn register_interest_treasury_timer() {
    let secs = read_state(|s| s.interest_treasury_tick_interval_secs);
    INTEREST_TREASURY_TIMER_ID.with(|cell| {
        if let Some(old) = cell.get() {
            ic_cdk_timers::clear_timer(old);
        }
        let new_id =
            ic_cdk_timers::set_timer_interval(std::time::Duration::from_secs(secs), || {
                ic_cdk::spawn(rumi_protocol_backend::xrc::interest_and_treasury_tick())
            });
        cell.set(Some(new_id));
    });
}

fn register_vault_check_timer() {
    let secs = read_state(|s| s.vault_check_tick_interval_secs);
    VAULT_CHECK_TIMER_ID.with(|cell| {
        if let Some(old) = cell.get() {
            ic_cdk_timers::clear_timer(old);
        }
        let new_id =
            ic_cdk_timers::set_timer_interval(std::time::Duration::from_secs(secs), || {
                ic_cdk::spawn(rumi_protocol_backend::xrc::vault_check_tick())
            });
        cell.set(Some(new_id));
    });
}

/// M2 Task 8: chain-kind timer dispatch. ONE observer fan-out and ONE settlement
/// fan-out run all registered chains, dispatching each chain to its kind's
/// `run_observer` / `run_settlement` by `ChainId` (501 == Solana, everything else
/// Monad). This keeps a SINGLE timer pair total (no per-kind timer proliferation)
/// while letting the two chains run different worker code.
///
/// - Monad chains ALWAYS run (behavior identical to the prior
///   `monad::observer_tick` / `settlement_tick` fan-out).
/// - Solana chains run ONLY when `solana_workers_enabled` is true, so Solana
///   stays DARK by default (no signing-subnet / SOL-RPC cycle burn) until the
///   operator flips the flag via `set_solana_workers_enabled`.
///
/// Borrow discipline: the chain-id list and the `solana_workers_enabled` bool are
/// snapshotted OUT of state under a synchronous `read_state` BEFORE the await
/// loop; no state borrow is held across a `run_observer`/`run_settlement` await
/// (each carries its own re-entrancy + mode/halt guards). No-op when no chain is
/// registered (the Vec is empty), so it is safe to run on a canister before any
/// chain is configured.

const SOLANA_CHAIN_ID: rumi_protocol_backend::chains::config::ChainId =
    rumi_protocol_backend::chains::solana::config::SOLANA_CHAIN_ID;

/// Snapshot the registered chain-id list plus the Solana enable flag (one
/// synchronous read; nothing held across an await).
fn registered_chains_and_solana_flag() -> (Vec<rumi_protocol_backend::chains::config::ChainId>, bool)
{
    read_state(|s| {
        let chains = s
            .multi_chain
            .chain_configs
            .iter()
            .filter(|(_, c)| {
                matches!(
                    c.status,
                    rumi_protocol_backend::chains::config::ChainStatus::Registered
                )
            })
            .map(|(id, _)| *id)
            .collect();
        (chains, s.solana_workers_enabled)
    })
}

/// Observer fan-out: dispatch each registered chain to its kind's `run_observer`.
async fn run_all_observers() {
    let (chains, solana_enabled) = registered_chains_and_solana_flag();
    for chain in chains {
        if chain == SOLANA_CHAIN_ID {
            if solana_enabled {
                rumi_protocol_backend::chains::solana::deposit_watch::run_observer(chain).await;
            }
            // Solana not enabled: skip (stays dark, no cycle burn).
        } else {
            rumi_protocol_backend::chains::monad::deposit_watch::run_observer(chain).await;
        }
    }
}

/// Settlement fan-out: dispatch each registered chain to its kind's `run_settlement`.
async fn run_all_settlements() {
    let (chains, solana_enabled) = registered_chains_and_solana_flag();
    for chain in chains {
        if chain == SOLANA_CHAIN_ID {
            if solana_enabled {
                rumi_protocol_backend::chains::solana::settlement::run_settlement(chain).await;
            }
            // Solana not enabled: skip (stays dark, no cycle burn).
        } else {
            rumi_protocol_backend::chains::monad::settlement::run_settlement(chain).await;
        }
    }
}

/// Phase 1b Task 15: register Timer D (settlement fan-out). Clears any existing
/// id and re-registers in place so the setter can re-tune live.
///
/// FLOOR: a 0 interval (serde-default-missing on an old snapshot, or a bad
/// setter value that slipped past validation) is forced to 30s, never 0 — a 0s
/// `set_timer_interval` is a busy-loop and the #1 cycle burner (this is the
/// heartbeat-cost regression the protocol removed a heartbeat to avoid).
fn register_settlement_timer() {
    let secs = read_state(|s| s.settlement_tick_interval_secs);
    let secs = if secs == 0 { 30 } else { secs.max(1) };
    SETTLEMENT_TIMER_ID.with(|cell| {
        if let Some(old) = cell.get() {
            ic_cdk_timers::clear_timer(old);
        }
        let new_id =
            ic_cdk_timers::set_timer_interval(std::time::Duration::from_secs(secs), || {
                ic_cdk::spawn(run_all_settlements())
            });
        cell.set(Some(new_id));
    });
}

/// Task 12: interest harvest fan-out — for each registered EVM chain, resolve its
/// interest-treasury recipient + APR and enqueue `InterestMint` ops for every
/// eligible vault. The settlement worker (Timer D) then mints/confirms them.
/// Interest accrual is EVM-only in Phase 1b (Solana has no on-chain mint path
/// here), so Solana is skipped. No-op in ReadOnly mode. No state borrow is held
/// across the treasury-address derive `.await`.
async fn run_all_chain_interest_harvests() {
    if read_state(|s| s.mode == Mode::ReadOnly) {
        return;
    }
    let (chains, _solana_enabled) = registered_chains_and_solana_flag();
    let now = ic_cdk::api::time();
    for chain in chains {
        if chain == SOLANA_CHAIN_ID {
            continue; // interest accrual is EVM-only in Phase 1b
        }
        if let Err(e) = harvest_one_chain_interest(chain, now).await {
            log!(INFO, "[interest harvest chain={:?}] skipped: {}", chain, e);
        }
    }
}

/// Harvest interest for one EVM chain: resolve `apr_bps` + the interest-treasury
/// address (async, cached), then run the in-state harvest. Interest-mint ids are
/// drawn from the SAME `chain_vault_id_counter` as vault opens (guaranteeing
/// global disjointness from real vault ids and prior interest mints): read the
/// counter, hand the harvest a fresh-id closure over a LOCAL copy, write the
/// advanced value back — all inside one `mutate_state`, so the closure never
/// reborrows `s`.
async fn harvest_one_chain_interest(
    chain: rumi_protocol_backend::chains::config::ChainId,
    now: u64,
) -> Result<u64, String> {
    let apr_bps =
        match rumi_protocol_backend::chains::collateral_config::chain_collateral_config(chain) {
            Some(c) if c.interest_apr_bps > 0 => c.interest_apr_bps,
            Some(_) => return Ok(0), // a configured 0-rate chain accrues nothing
            None => return Err(format!("no collateral config for chain {}", chain.0)),
        };
    let treasury =
        rumi_protocol_backend::chains::evm::tecdsa::cached_interest_treasury_address(chain)
            .await
            .map(|(_path, addr)| addr)
            .map_err(|e| format!("interest-treasury address derive failed: {e}"))?;
    let threshold = read_state(|s| s.chain_interest_min_realize_e8s);
    let enqueued = mutate_state(|s| {
        let mut k = s.chain_vault_id_counter;
        let ops = rumi_protocol_backend::chains::interest::harvest_chain_interest_in_state(
            &mut s.multi_chain,
            chain,
            apr_bps,
            threshold,
            &treasury,
            now,
            || {
                k += 1;
                k
            },
        );
        s.chain_vault_id_counter = k;
        ops.len() as u64
    });
    if enqueued > 0 {
        log!(
            INFO,
            "[interest harvest chain={:?}] enqueued {} interest mint(s) to treasury {}",
            chain,
            enqueued,
            treasury
        );
    }
    Ok(enqueued)
}

/// Task 12: register the interest-harvest timer. Clears + re-registers in place
/// so the setter can re-tune live. FLOOR: a 0 interval is forced to the 1-year
/// default (never a busy-loop), mirroring the settlement/observer timers.
fn register_chain_interest_timer() {
    let secs = read_state(|s| s.chain_interest_tick_interval_secs);
    let secs = if secs == 0 { 31_536_000 } else { secs };
    CHAIN_INTEREST_TIMER_ID.with(|cell| {
        if let Some(old) = cell.get() {
            ic_cdk_timers::clear_timer(old);
        }
        let new_id =
            ic_cdk_timers::set_timer_interval(std::time::Duration::from_secs(secs), || {
                ic_cdk::spawn(run_all_chain_interest_harvests())
            });
        cell.set(Some(new_id));
    });
}

/// Phase 1b Task 15: register the inbound observer fan-out. Same
/// clear-and-re-register-in-place + 0-floor protection as the settlement timer.
fn register_observer_timer() {
    let secs = read_state(|s| s.observer_tick_interval_secs);
    let secs = if secs == 0 { 30 } else { secs.max(1) };
    OBSERVER_TIMER_ID.with(|cell| {
        if let Some(old) = cell.get() {
            ic_cdk_timers::clear_timer(old);
        }
        let new_id =
            ic_cdk_timers::set_timer_interval(std::time::Duration::from_secs(secs), || {
                ic_cdk::spawn(run_all_observers())
            });
        cell.set(Some(new_id));
    });
}

/// De-scaffold pass (2026-08-20): register the XRC-sourced chains price
/// timer. 900s cadence. Chain-1030 public readiness allows a 1,800s maximum
/// price age, so this removes redundant XRC work while leaving a full 15-minute
/// safety margin before the fail-closed stale-price gate.
/// (`xrc::FETCHING_ICP_RATE_INTERVAL`, `xrc::DEFAULT_COLLATERAL_PRICE_FETCH_SECS`).
/// No settable interval: unlike the ICP/collateral price timers this one has
/// no operator-facing tuning knob (yet) since it's gated to zero cost until a
/// chain is actually configured; a fixed cadence keeps this PR from touching
/// `State`'s persisted shape at all. Clears + re-registers in place, same as
/// every other timer here, so a repeated `setup_timers()` call (upgrade)
/// never leaks a duplicate interval timer.
fn register_chains_price_timer() {
    CHAINS_PRICE_TIMER_ID.with(|cell| {
        if let Some(old) = cell.get() {
            ic_cdk_timers::clear_timer(old);
        }
        let new_id = ic_cdk_timers::set_timer_interval(std::time::Duration::from_secs(900), || {
            ic_cdk::spawn(rumi_protocol_backend::xrc::fetch_chains_prices())
        });
        cell.set(Some(new_id));
    });
}

/// Fixed 60s cadence, independent of `observer_tick_interval_secs`. See
/// `public_readiness::CONFLUX_HOT_WALLET_PROACTIVE_REFRESH_MIN_AGE_NS` and
/// `deposit_watch::run_conflux_hot_wallet_proactive_refresh` for the
/// rationale: a healthy RPC must refresh chain 1030's hot-wallet cache well
/// ahead of the unchanged `HOT_WALLET_BALANCE_MAX_AGE_NS` public-admission
/// TTL, no matter how the (separately tunable) observer cadence is set. No
/// operator-facing tuning knob, matching `register_chains_price_timer`: this
/// keeps the change from touching `State`'s persisted shape.
fn register_conflux_hot_wallet_refresh_timer() {
    CONFLUX_HOT_WALLET_REFRESH_TIMER_ID.with(|cell| {
        if let Some(old) = cell.get() {
            ic_cdk_timers::clear_timer(old);
        }
        let new_id = ic_cdk_timers::set_timer_interval(std::time::Duration::from_secs(60), || {
            ic_cdk::spawn(
                rumi_protocol_backend::chains::evm::deposit_watch::run_conflux_hot_wallet_proactive_refresh(),
            )
        });
        cell.set(Some(new_id));
    });
}

fn setup_timers() {
    rumi_protocol_backend::nicp_redemption::adoption::register_timer();
    // ── Immediate price fetch (fire on the very next execution round) ───────
    // Prices are ephemeral and not stored as events, so after an upgrade
    // the collateral configs have stale or missing prices.  An immediate
    // fetch ensures CRs are correct within seconds instead of waiting
    // up to 5 minutes for the first interval tick.
    ic_cdk_timers::set_timer(std::time::Duration::ZERO, || {
        ic_cdk::spawn(rumi_protocol_backend::xrc::fetch_icp_rate())
    });
    let non_icp_collaterals_immediate: Vec<candid::Principal> = read_state(|s| {
        let icp = s.icp_collateral_type();
        s.collateral_configs
            .keys()
            .filter(|ct| **ct != icp)
            .cloned()
            .collect()
    });
    for ledger_id in non_icp_collaterals_immediate {
        ic_cdk_timers::set_timer(std::time::Duration::ZERO, move || {
            rumi_protocol_backend::xrc::spawn_collateral_price_fetch_if_needed(ledger_id)
        });
    }

    // ── Wave-14b CDP-12: three independent timers ────────────────────────
    // Cadences live in State and are tunable via developer-gated setters
    // (`set_xrc_fetch_interval_secs`, `set_interest_treasury_tick_interval_secs`,
    // `set_vault_check_tick_interval_secs`). The setters call into the
    // `register_*` helpers below to clear and re-register the affected
    // timer in place, so an interval change takes effect immediately
    // without a canister upgrade.
    register_xrc_fetch_timer();
    register_interest_treasury_timer();
    register_vault_check_timer();

    // Price timers for all non-ICP collateral types (timers don't survive upgrades,
    // so we re-register them here for any collateral added via add_collateral_token).
    // Wave-9d DOS-011: register through `xrc::register_collateral_price_timer` so
    // each closure gates the XRC fetch on lifecycle state. Frozen, Deprecated, and
    // fully retired Sunset collateral keep their timers alive but skip the ~1B-cycle
    // XRC call; an in-progress Sunset remains priced through final vault closure.
    let non_icp_collaterals: Vec<candid::Principal> = read_state(|s| {
        let icp = s.icp_collateral_type();
        s.collateral_configs
            .keys()
            .filter(|ct| **ct != icp)
            .cloned()
            .collect()
    });
    for ledger_id in non_icp_collaterals {
        log!(
            INFO,
            "[setup_timers] Registering price timer for collateral {}",
            ledger_id
        );
        rumi_protocol_backend::xrc::register_collateral_price_timer(ledger_id);
    }

    // clean_stale_operations timer removed — the old implementation dangerously
    // auto-reset Recovery→GA mode based on a timeout. Mode is now managed by
    // update_mode() (automatic) and admin functions (manual).

    // ── Hourly protocol snapshot ────────────────────────────────────────────
    // First snapshot fires after 5 seconds (let prices load first).
    ic_cdk_timers::set_timer(std::time::Duration::from_secs(5), || {
        capture_protocol_snapshot();
    });
    ic_cdk_timers::set_timer_interval(std::time::Duration::from_secs(3600), || {
        capture_protocol_snapshot();
    });

    // ── Phase 1b Task 15: Monad async loops (Timer D + inbound observer) ─────
    // Both tick fns fan out over registered+enabled chains and are NO-OPS when
    // no chain is registered, so they are safe to run on the staging canister
    // before Monad is configured. Cadences live in State (default 300s) and are
    // tunable via `set_settlement_tick_interval_secs` /
    // `set_observer_tick_interval_secs`, which re-register in place. The register
    // helpers FLOOR a 0 interval to 30s (never a busy-loop). Per-chain
    // re-entrancy guards in run_settlement/run_observer prevent overlapping ticks
    // from double-processing an op.
    register_settlement_timer();
    register_observer_timer();
    // Task 12: foreign-chain interest harvest. Defaults to a ~1-year interval
    // (effectively OFF) so realization is deliberate; tunable via
    // `set_chain_interest_tick_interval_secs`. No-op when no EVM chain is
    // registered, so it is safe to register on staging before any chain exists.
    register_chain_interest_timer();
    // De-scaffold pass (2026-08-20): XRC-sourced chains price feed. The
    // gate inside `fetch_chains_prices` (chains registered AND carrying a
    // liquidation config row) makes this a no-op, zero-XRC-call timer on
    // any canister with no chain configured, so it is safe to register everywhere.
    register_chains_price_timer();
    register_conflux_hot_wallet_refresh_timer();
}

fn capture_protocol_snapshot() {
    let snapshot = read_state(|s| {
        let mut total_collateral_value_usd: u64 = 0;
        let mut total_debt: u64 = 0;
        let mut total_vault_count: u64 = 0;
        let mut collateral_snapshots = Vec::new();

        for (ct, config) in s.collateral_configs.iter() {
            let col_total = s.total_collateral_for(ct);
            let debt = s.total_debt_for_collateral(ct).to_u64();
            let vault_count = s
                .collateral_to_vault_ids
                .get(ct)
                .map(|ids| ids.len() as u64)
                .unwrap_or(0);
            let price = config.last_price.unwrap_or(0.0);

            // Convert collateral to USD value (e8s) through the checked
            // shared conversion; config precision must never trap a snapshot.
            let usd_e8s = rumi_protocol_backend::numeric::collateral_usd_value(
                col_total,
                Decimal::try_from(price).unwrap_or_default(),
                config.decimals,
            )
            .to_u64();

            total_collateral_value_usd = total_collateral_value_usd.saturating_add(usd_e8s);
            total_debt = total_debt.saturating_add(debt);
            total_vault_count = total_vault_count.saturating_add(vault_count);

            collateral_snapshots.push(CollateralSnapshot {
                collateral_type: *ct,
                total_collateral: col_total,
                total_debt: debt,
                vault_count,
                price,
            });
        }

        ProtocolSnapshot {
            timestamp: ic_cdk::api::time(),
            total_collateral_value_usd,
            total_debt,
            total_vault_count,
            collateral_snapshots,
        }
    });

    rumi_protocol_backend::storage::record_snapshot(&snapshot);
}

fn main() {}

#[candid_method(init)]
#[init]
fn init(arg: ProtocolArg) {
    // UPG-006: refuse to init with non-empty stable memory. Catches accidental
    // reinstalls of a canister that already has persisted state. Reinstall mode
    // wipes stable memory before init runs (per IC spec), so this primarily
    // documents intent and guards against future IC behavior changes or hand-
    // crafted install_code calls that do not zero stable memory first.
    assert!(
        ic_cdk::api::stable::stable64_size() == 0,
        "refusing to init: stable memory non-empty; use upgrade mode not reinstall"
    );
    match arg {
        ProtocolArg::Init(init_arg) => {
            log!(
                INFO,
                "[init] initialized Rumi Protocol with args: {:?}",
                init_arg
            );
            rumi_protocol_backend::storage::record_event(&Event::Init(init_arg.clone()));
            replace_state(State::from(init_arg));
        }
        ProtocolArg::Upgrade(_) => ic_cdk::trap("expected Init got Upgrade"),
    }
    setup_timers();
}

#[pre_upgrade]
fn pre_upgrade() {
    use rumi_protocol_backend::storage::save_state_to_stable;

    read_state(|state| {
        save_state_to_stable(state);
    });

    log!(INFO, "[pre_upgrade]: state serialized to stable memory");
}

/// Apply the safe default only when no developer configuration has been
/// recorded. An empty set with the marker set is an intentional disable.
fn default_bot_allowlist_if_unconfigured(state: &mut State) -> bool {
    if state.bot_allowed_collateral_types_configured {
        return false;
    }
    state.bot_allowed_collateral_types.clear();
    state
        .bot_allowed_collateral_types
        .insert(state.icp_ledger_principal);
    state.bot_allowed_collateral_types_configured = true;
    true
}

/// Apply the safe default to a legacy snapshot only when a bot is configured.
fn migrate_legacy_bot_allowlist(state: &mut State) -> bool {
    state.liquidation_bot_principal.is_some() && default_bot_allowlist_if_unconfigured(state)
}

#[post_upgrade]
fn post_upgrade(arg: ProtocolArg) {
    use rumi_protocol_backend::event::replay_with_pending_payout_events;
    use rumi_protocol_backend::storage::{
        count_events, events, pending_payout_events, record_event,
    };

    let start = ic_cdk::api::instruction_counter();

    // Extract and record the upgrade event
    let upgrade_args = match arg {
        ProtocolArg::Init(_) => ic_cdk::trap("expected Upgrade got Init"),
        ProtocolArg::Upgrade(args) => {
            log!(INFO, "[upgrade]: updating configuration with {:?}", args);
            record_event(&Event::Upgrade(args.clone()));
            args
        }
    };

    // Try to restore from stable memory (fast path, no drift)
    let mut state = match rumi_protocol_backend::storage::load_state_from_stable() {
        Some(mut state) => {
            log!(
                INFO,
                "[upgrade]: restored state from stable memory (skipped event replay of {} events)",
                count_events()
            );
            // Apply upgrade args to the restored state (the snapshot was taken
            // before this upgrade event, so we must apply it explicitly)
            let pre_upgrade_ckusdc_ledger = state.ckusdc_ledger_principal;
            // Hold-only upgrade args apply before state publication or timers.
            state.upgrade(upgrade_args);
            bind_legacy_bot_payment_tombstones(&mut state, pre_upgrade_ckusdc_ledger);
            state
        }
        None => {
            // Fallback: replay events (first upgrade after this change, or recovery)
            log!(
                INFO,
                "[upgrade]: no stable state found, replaying {} events",
                count_events()
            );
            replay_with_pending_payout_events(events(), pending_payout_events()).unwrap_or_else(
                |e| {
                    ic_cdk::trap(&format!(
                        "[upgrade]: failed to replay the event log: {:?}",
                        e
                    ))
                },
            )
        }
    };
    rumi_protocol_backend::cksol_icp_paid::mark_interrupted_minter_calls(&mut state, ic_cdk::api::time());
    let held_amm1_donations = state.migrate_legacy_amm1_donations();
    if held_amm1_donations > 0 {
        log!(
            INFO,
            "[upgrade]: held {} legacy AMM1 donation rows for reconciliation; no mint was retried",
            held_amm1_donations
        );
    }

    let xrp_guardrail_migration =
        rumi_protocol_backend::state::enforce_xrp_launch_guardrails(&mut state);
    if let Some(previous) = xrp_guardrail_migration.previous_status {
        log!(
            INFO,
            "[upgrade]: froze XRP collateral status from {:?} because the configured Schnorr key is not production",
            previous
        );
    }
    for (collateral_type, decimals, previous_status) in
        rumi_protocol_backend::state::freeze_unsupported_collateral_precision(&mut state)
    {
        log!(
            INFO,
            "[upgrade]: froze collateral {} with unsupported {}-decimal precision from {:?}",
            collateral_type,
            decimals,
            previous_status
        );
    }

    if state.migrate_deficit_readonly_latch() {
        log!(
            INFO,
            "[upgrade]: preserved or activated the deficit-driven ReadOnly latch"
        );
    }

    // Post-upgrade validation: ensure collateral_configs is consistent
    validate_collateral_state(&state);

    replace_state(state);

    // CoinGecko snapshots before provider-time caching used local fetch time,
    // which could overstate source freshness. Force a provider-timestamped
    // sample before a price-sensitive operation reuses each CoinGecko cache.
    let invalidated_coingecko_caches = mutate_state(|state| {
        rumi_protocol_backend::management::invalidate_legacy_coingecko_cache_timestamps(state)
    });
    if invalidated_coingecko_caches > 0 {
        log!(
            INFO,
            "[post_upgrade] invalidated {} legacy CoinGecko cache timestamps",
            invalidated_coingecko_caches
        );
    }

    // Migration: set last_accrual_time for any existing vaults that have it at 0.
    // This avoids a massive retroactive accrual on first tick.
    let now = ic_cdk::api::time();
    let migrated = mutate_state(|s| {
        let mut count = 0u64;
        for vault in s.vault_id_to_vaults.values_mut() {
            if vault.last_accrual_time == 0 {
                vault.last_accrual_time = now;
                count += 1;
            }
        }
        count
    });
    if migrated > 0 {
        log!(
            INFO,
            "[upgrade]: migrated {} vaults: set last_accrual_time to {}",
            migrated,
            now
        );
    }

    // Task 12: mirror the above for FOREIGN-CHAIN vaults — stamp
    // last_interest_accrual_ns for any that decoded with 0 (a vault from a
    // pre-interest-field snapshot), so the first interest harvest does not bill
    // from the unix epoch. New vaults are stamped at mint-confirm; idempotent.
    mutate_state(|s| {
        rumi_protocol_backend::chains::supply::stamp_chain_interest_accrual_start(
            &mut s.multi_chain,
            now,
        );
    });

    // Legacy snapshots have no marker recording whether the developer ever
    // configured the bot allowlist. Default those snapshots to ICP once, while
    // preserving an explicitly configured empty set (bot disabled).
    mutate_state(|s| {
        if migrate_legacy_bot_allowlist(s) {
            log!(
                INFO,
                "[upgrade]: legacy bot allowlist defaulted to configured ICP ledger"
            );
        }
    });

    // CL14: migrate legacy receipts without inventing a replacement attempt
    // nonce; rows lacking exact ledger arguments remain held for reconciliation.
    let nonce_collisions = mutate_state(|s| {
        s.migrate_legacy_pending_payout_rows(ic_cdk::api::time())
    });
    if nonce_collisions > 0 {
        log!(
            INFO,
            "[upgrade]: quarantined {} pending payout receipts with duplicate ledger attempt nonces",
            nonce_collisions
        );
    }

    // One-time: remove PHASMA test collateral and clean up empty vaults
    mutate_state(|s| {
        let phasma = candid::Principal::from_text("np5km-uyaaa-aaaaq-aadrq-cai").unwrap();
        if s.collateral_configs.remove(&phasma).is_some() {
            log!(
                INFO,
                "[upgrade]: removed PHASMA test collateral from configs"
            );
        }
        // Remove empty vaults (fully liquidated shells with zero debt and zero collateral)
        // XRPL icUSD lane: never remove a vault that carries an XRPL exclusion, an
        // accrual freeze, or an unresolved borrow/repayment operation (its settlement
        // needs the vault, and the shell is its only record).
        let empty_vault_ids: Vec<u64> = s
            .vault_id_to_vaults
            .iter()
            .filter(|(id, v)| {
                v.borrowed_icusd_amount.0 == 0
                    && v.collateral_amount == 0
                    && !s.xrpl_icusd.vault_has_open_operation(**id)
            })
            .map(|(id, _)| *id)
            .collect();
        for vault_id in &empty_vault_ids {
            s.remove_vault_and_unindex(*vault_id);
        }
        if !empty_vault_ids.is_empty() {
            log!(
                INFO,
                "[upgrade]: cleaned up {} empty vaults: {:?}",
                empty_vault_ids.len(),
                empty_vault_ids
            );
        }
    });

    // Wave-8b LIQ-002 migration: rebuild `vault_cr_index` from
    // `vault_id_to_vaults`. The index is `serde(skip_serializing)` (kept out
    // of the on-disk snapshot to avoid a state-format migration), so it is
    // empty after `replace_state(state)`. Walking the surviving vaults and
    // re-keying each one converges the index to the post-upgrade CR
    // distribution. O(N log N) one-shot. Empty for fresh installs.
    let reindexed = mutate_state(|s| {
        let vault_ids: Vec<u64> = s.vault_id_to_vaults.keys().copied().collect();
        let count = vault_ids.len();
        for vid in vault_ids {
            s.reindex_vault_cr(vid);
        }
        count
    });
    log!(
        INFO,
        "[upgrade]: Wave-8b LIQ-002 migration rebuilt vault_cr_index for {} vault(s)",
        reindexed,
    );

    // Converge the remaining secondary vault indexes with the primary map.
    // collateral_to_vault_ids accumulated stale ids in the persisted snapshot
    // (mainnet 2026-06-11: 185 indexed ids vs 82 open vaults) because close
    // paths never unindexed; the runtime fix stops new drift and this sweep
    // heals what the snapshot still carries. Idempotent — a no-op once
    // consistent.
    let (stale_ids, missing_ids, empty_principals) = mutate_state(|s| {
        let (stale, missing) = s.rebuild_collateral_index();
        let empties = s.prune_empty_principal_entries();
        (stale, missing, empties)
    });
    log!(
        INFO,
        "[upgrade]: vault-index sweep: dropped {} stale collateral-index id(s), \
         re-added {} missing id(s), pruned {} empty principal entr(y/ies)",
        stale_ids,
        missing_ids,
        empty_principals,
    );

    let end = ic_cdk::api::instruction_counter();

    log!(
        INFO,
        "[upgrade]: replaying events consumed {} instructions",
        end - start
    );

    // Defense-in-depth: clear transient runtime locks unconditionally on every
    // upgrade. The matching State fields now use `serde(skip_serializing)` so
    // future upgrades won't re-introduce a stuck lock, but snapshots written by
    // the OLD code (before that change shipped) can still carry `true`. Locks
    // guard in-flight async futures that the upgrade has already killed, so
    // resetting them here is always correct.
    mutate_state(|s| {
        s.is_fetching_rate = false;
        s.is_timer_running = false;
    });

    // Phase 1b breadcrumb: confirm the multi_chain root survived the upgrade.
    // The V1->V2 migration happens automatically via the `#[serde(default)]`
    // in-place decode of `State.multi_chain` (four V1 fields map across by
    // name; the five new V2 fields hit serde-default and come up empty). No
    // explicit migrate call is needed here; `migrate_multi_chain_state` exists
    // as the unit-tested template for the NEXT version bump.
    let (chains, chain_vaults) = read_state(|s| {
        (
            s.multi_chain.chain_configs.len(),
            s.multi_chain.chain_vaults.len(),
        )
    });
    log!(
        INFO,
        "[post_upgrade] multi_chain: {} chains, {} chain_vaults",
        chains,
        chain_vaults
    );

    // XRPL icUSD lane: normalise calls that were in flight across the upgrade and
    // re-arm the one-shot tick only if durable work remains (idle-free otherwise).
    rumi_protocol_backend::xrpl_icusd::on_post_upgrade();

    setup_timers();
    // Async futures are cancelled by an upgrade. Resume durable payout and
    // refund queues from stable state instead of waiting for an unrelated call.
    ic_cdk_timers::set_timer(std::time::Duration::ZERO, || {
        ic_cdk::spawn(rumi_protocol_backend::process_pending_transfer())
    });
}

/// Validates that the State has consistent collateral configuration after replay.
/// Logs warnings for any inconsistencies but does not trap — the canister must
/// still upgrade successfully even if data is slightly off.
fn validate_collateral_state(state: &State) {
    // 1. Check that ICP is in collateral_configs
    let icp = state.icp_collateral_type();
    if !state.collateral_configs.contains_key(&icp) {
        log!(
            INFO,
            "[post_upgrade_validation] WARNING: ICP ledger {} not found in collateral_configs!",
            icp
        );
    } else {
        log!(
            INFO,
            "[post_upgrade_validation] ICP collateral config present"
        );
    }

    // 2. Check that all vaults reference a known collateral type
    let mut orphaned_vaults = 0u64;
    for (vault_id, vault) in &state.vault_id_to_vaults {
        if vault.collateral_type == candid::Principal::anonymous() {
            log!(
                INFO,
                "[post_upgrade_validation] WARNING: vault #{} still has anonymous collateral_type",
                vault_id
            );
            orphaned_vaults += 1;
        } else if !state
            .collateral_configs
            .contains_key(&vault.collateral_type)
        {
            log!(
                INFO,
                "[post_upgrade_validation] WARNING: vault #{} references unknown collateral {}",
                vault_id,
                vault.collateral_type
            );
            orphaned_vaults += 1;
        }
    }
    if orphaned_vaults == 0 {
        log!(
            INFO,
            "[post_upgrade_validation] All {} vaults have valid collateral_type",
            state.vault_id_to_vaults.len()
        );
    } else {
        log!(
            INFO,
            "[post_upgrade_validation] {} vault(s) with invalid collateral_type!",
            orphaned_vaults
        );
    }

    // 3. Log summary of collateral configs
    log!(
        INFO,
        "[post_upgrade_validation] {} collateral types configured",
        state.collateral_configs.len()
    );
    for (ct, config) in &state.collateral_configs {
        log!(
            INFO,
            "[post_upgrade_validation]   {} => status={:?}, decimals={}, price={:?}",
            ct,
            config.status,
            config.decimals,
            config.last_price
        );
    }
}

#[candid_method(query)]
#[query]
fn get_protocol_status() -> ProtocolStatus {
    let now = ic_cdk::api::time();

    // Wave-9b DOS-006: try the cache first. The cache is filled
    // exclusively by the XRC tick (`xrc::fetch_icp_rate`, ~5 min
    // interval). IC queries cannot reliably persist state mutations,
    // so cache misses recompute inline without writing back — the
    // next XRC tick will repopulate. The TTL is intentionally short
    // (5s); within 5s of the last XRC-tick cache fill, queries hit
    // the cache. Beyond 5s we fall through to live recompute, which
    // protects against serving aggregates that are arbitrarily old
    // if the XRC tick is delayed (network outage, frozen mode, etc.).
    let cached = read_state(|s| {
        s.protocol_status_snapshot.as_ref().and_then(|(ts, snap)| {
            if now.saturating_sub(*ts) < PROTOCOL_STATUS_SNAPSHOT_TTL_NANOS {
                Some((*ts, snap.clone()))
            } else {
                None
            }
        })
    });
    let (snapshot_ts_ns, snapshot) = match cached {
        Some(hit) => hit,
        None => {
            // Cache miss / expired: recompute inline. Do NOT write
            // back from a query — IC query state mutations are not
            // persisted across calls. The next XRC tick will refresh
            // the cache.
            let snap = read_state(|s| s.compute_protocol_status_snapshot());
            (now, snap)
        }
    };

    // Live fields: read fresh on every call. The cache MUST NOT mask
    // an admin kill switch (`frozen`, `manual_mode_override`,
    // `liquidation_breaker_tripped`), the current `mode`, the latest
    // XRC price (`last_icp_rate`/`last_icp_timestamp`), the running
    // breaker window total, or the deficit accounting fields. All
    // other fields below are config-shaped (admin-set, change rarely)
    // but cheap to read so we read them live too.
    read_state(|s| ProtocolStatus {
        last_icp_rate: s
            .last_icp_rate
            .unwrap_or(UsdIcp::from(Decimal::ZERO))
            .to_f64(),
        last_icp_timestamp: s.last_icp_timestamp.unwrap_or(0),
        total_icp_margin: snapshot.total_icp_margin,
        total_icusd_borrowed: snapshot.total_icusd_borrowed,
        total_collateral_ratio: s.total_collateral_ratio.to_f64(),
        mode: s.mode,
        liquidation_bonus: s.liquidation_bonus.to_f64(),
        recovery_target_cr: (s.recovery_mode_threshold * s.recovery_cr_multiplier).to_f64(),
        recovery_mode_threshold: s.recovery_mode_threshold.to_f64(),
        recovery_cr_multiplier: s.recovery_cr_multiplier.to_f64(),
        reserve_redemptions_enabled: s.reserve_redemptions_enabled,
        reserve_redemption_fee: s.reserve_redemption_fee.to_f64(),
        ckstable_repay_fee: s.ckstable_repay_fee.to_f64(),
        min_icusd_amount: s.min_icusd_amount.to_u64(),
        dust_liquidation_threshold_e8s: s.dust_liquidation_threshold.to_u64(),
        global_icusd_mint_cap: s.global_icusd_mint_cap,
        frozen: s.frozen,
        manual_mode_override: s.manual_mode_override,
        interest_pool_share: s.interest_pool_share.to_f64(),
        weighted_average_interest_rate: snapshot.weighted_average_interest_rate,
        borrowing_fee_curve_resolved: snapshot.borrowing_fee_curve_resolved.clone(),
        per_collateral_interest: snapshot
            .per_collateral_interest
            .iter()
            .map(|p| CollateralInterestInfo {
                collateral_type: p.collateral_type,
                total_debt_e8s: p.total_debt_e8s,
                weighted_interest_rate: p.weighted_interest_rate,
            })
            .collect(),
        per_collateral_rate_curves: snapshot
            .per_collateral_rate_curves
            .iter()
            .map(|p| PerCollateralRateCurve {
                collateral_type: p.collateral_type,
                base_rate: p.base_rate,
                markers: p.markers.clone(),
            })
            .collect(),
        interest_split: s
            .interest_split
            .iter()
            .map(|r| {
                let dest = match &r.destination {
                    rumi_protocol_backend::state::InterestDestination::StabilityPool => {
                        "stability_pool".to_string()
                    }
                    rumi_protocol_backend::state::InterestDestination::Treasury => {
                        "treasury".to_string()
                    }
                    rumi_protocol_backend::state::InterestDestination::ThreePool => {
                        "three_pool".to_string()
                    }
                    rumi_protocol_backend::state::InterestDestination::Amm1 => "amm1".to_string(),
                };
                InterestSplitArg {
                    destination: dest,
                    bps: r.bps,
                }
            })
            .collect(),
        // Wave-8e LIQ-005 — live (changes on liquidation/redemption + admin)
        protocol_deficit_icusd: s.protocol_deficit_icusd.to_u64(),
        total_deficit_repaid_icusd: s.total_deficit_repaid_icusd.to_u64(),
        deficit_repayment_fraction: s.deficit_repayment_fraction.to_f64(),
        deficit_readonly_threshold_e8s: s.deficit_readonly_threshold_e8s,
        // Wave-10 LIQ-008 — live (windowed total depends on `now`,
        // breaker_tripped is an admin/auto kill switch).
        breaker_window_ns: s.breaker_window_ns,
        breaker_window_debt_ceiling_e8s: s.breaker_window_debt_ceiling_e8s,
        windowed_liquidation_total_e8s: s.windowed_liquidation_total(now),
        liquidation_breaker_tripped: s.liquidation_breaker_tripped,
        // Wave-9b DOS-006
        snapshot_ts_ns,
    })
}

#[candid_method(query)]
#[query]
fn cycles_status() -> rumi_cycle_manager::CycleManagerCyclesStatus {
    let operational = read_state(|s| !s.frozen && !s.liquidation_breaker_tripped);
    rumi_cycle_manager::self_cycles_status(
        5_000_000_000_000,
        operational,
        rumi_cycle_manager::DEFAULT_FREEZE_THRESHOLD_SECS,
    )
}

#[candid_method(query)]
#[query]
fn cycle_manager_metrics() -> Vec<rumi_cycle_manager::CycleManagerMetric> {
    read_state(|s| {
        vec![
            rumi_cycle_manager::metric(
                "op:vault:count",
                s.vault_id_to_vaults.len() as u64,
                s.vault_id_to_vaults.len() as u64,
                Some("active protocol vault records"),
            ),
            rumi_cycle_manager::metric(
                "op:liquidation:count",
                s.bot_claims.len() as u64,
                s.bot_claims.len() as u64,
                Some("pending liquidation bot claims"),
            ),
            rumi_cycle_manager::metric(
                "ledger:icusd:count",
                1,
                s.multi_chain.total_supply_all_chains_e8s(),
                Some("multi-chain icUSD supply in e8s"),
            ),
            rumi_cycle_manager::metric(
                "call:pending_transfers:count",
                s.pending_margin_transfers
                    .len()
                    .saturating_add(s.pending_excess_transfers.len())
                    .saturating_add(s.pending_redemption_transfer.len()) as u64,
                0u64,
                Some("pending ledger transfer journals"),
            ),
        ]
    })
}

/// Phase 1a: canonical multi-chain icUSD supply (sum across all chains).
/// Equals `sum(state.multi_chain.chain_supplies.values())`. Returns 0 when
/// no chains are registered (the Phase 1a default state).
///
/// Note: this query is read-only and does NOT exercise the invariant
/// check. Operators investigating drift should call `get_supply_audit`
/// for the per-chain breakdown.
#[candid_method(query)]
#[query]
fn get_global_icusd_supply() -> u128 {
    read_state(|s| s.multi_chain.total_supply_all_chains_e8s())
}

/// Phase 1a: per-chain breakdown for external auditors. Iterates
/// `multi_chain.chain_configs` in chain-id order so the response shape is
/// deterministic.
#[candid_method(query)]
#[query]
fn get_supply_audit() -> SupplyAudit {
    read_state(|s| {
        let mut per_chain = Vec::with_capacity(s.multi_chain.chain_configs.len());
        for (chain_id, cfg) in s.multi_chain.chain_configs.iter() {
            let supply = s
                .multi_chain
                .chain_supplies
                .get(chain_id)
                .copied()
                .unwrap_or(0);
            per_chain.push(SupplyAuditEntry {
                chain_id: *chain_id,
                display_name: cfg.display_name.clone(),
                supply_e8s: supply,
            });
        }
        SupplyAudit {
            total_e8s: per_chain.iter().map(|e| e.supply_e8s).sum(),
            per_chain,
        }
    })
}

/// Developer-gated, side-effect-free replicated update method committing to one
/// chain's live stored RPC endpoint set and effective quorum. The response
/// intentionally contains no endpoint URL text: configured URLs may embed
/// provider credentials. Recovery tooling compares this digest/count/quorum to
/// an independently sealed local provider set before dispatching any chain-admin
/// mutation. This is deliberately an update export so the response is produced
/// by replicated execution rather than an uncertified fast query.
#[candid_method(update)]
#[update]
fn get_chain_rpc_endpoint_set_digest(
    chain_id: rumi_protocol_backend::chains::config::ChainId,
) -> Result<
    rumi_protocol_backend::chains::config::ChainRpcEndpointSetDigestV1,
    rumi_protocol_backend::chains::config::ChainRpcEndpointDigestError,
> {
    use rumi_protocol_backend::chains::config::{
        chain_rpc_endpoint_set_digest, ChainRpcEndpointDigestError,
    };

    let caller = ic_cdk::caller();
    read_state(|s| {
        if s.developer_principal != caller {
            return Err(ChainRpcEndpointDigestError::Unauthorized);
        }
        let config = s
            .multi_chain
            .chain_configs
            .get(&chain_id)
            .ok_or(ChainRpcEndpointDigestError::ChainNotRegistered(chain_id))?;
        Ok(chain_rpc_endpoint_set_digest(config))
    })
}

// Phase 1a: developer-gated chain-registry admin endpoints.

#[candid_method(update)]
#[update]
fn register_chain(
    arg: rumi_protocol_backend::chains::config::RegisterChainArg,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let now = ic_cdk::api::time();
    let chain_id = arg.chain_id;
    let display_name = arg.display_name.clone();
    let result = mutate_state(|s| {
        rumi_protocol_backend::chains::admin::register_chain_in_state(&mut s.multi_chain, arg, now)
    });
    match result {
        Ok(_) => {
            rumi_protocol_backend::storage::record_event(
                &rumi_protocol_backend::event::Event::ChainRegistered {
                    chain_id,
                    display_name,
                    timestamp: now,
                },
            );
            log!(INFO, "[register_chain] chain_id={:?} registered", chain_id);
            Ok(())
        }
        Err(e) => Err(ProtocolError::ChainAdmin(format!("{:?}", e))),
    }
}

#[candid_method(update)]
#[update]
fn disable_chain(
    chain_id: rumi_protocol_backend::chains::config::ChainId,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let result = mutate_state(|s| {
        rumi_protocol_backend::chains::admin::disable_chain_in_state(&mut s.multi_chain, chain_id)
    });
    match result {
        Ok(()) => {
            let now = ic_cdk::api::time();
            rumi_protocol_backend::storage::record_event(
                &rumi_protocol_backend::event::Event::ChainDisabled {
                    chain_id,
                    timestamp: now,
                },
            );
            log!(INFO, "[disable_chain] chain_id={:?} disabled", chain_id);
            Ok(())
        }
        Err(e) => Err(ProtocolError::ChainAdmin(format!("{:?}", e))),
    }
}

/// Reverse `disable_chain`: flip a `Disabled` chain back to `Registered`.
///
/// `disable_chain` is the post-launch emergency stop: it blocks new opens and
/// borrows, hands the chain's native pair back to manual pricing, AND drops the
/// chain from the observer/settlement worker fan-outs, so exits enqueued while
/// it is Disabled are accepted but not broadcast. This is its recovery half,
/// and it is what makes that stop REVERSIBLE: without it a disabled chain with
/// any open vault could never be re-enabled (`register_chain` refuses a present
/// `chain_id`, `delete_chain` refuses a chain with any supply or vault), so a
/// queued exit would strand permanently. Re-enabling restores the workers and
/// those queued exits drain.
///
/// Developer-gated, like every other chain-admin mutation. Adds no persisted
/// field and preserves all per-chain state (see `enable_chain_in_state`).
/// Records the existing durable `Event::ChainConfigUpdated`, since this IS a chain
/// config change (the `status` field), and reusing the shipped variant avoids
/// adding an event shape that every historical log reader would have to learn.
/// The explicit `Disabled -> Registered` transition is written to the INFO log
/// so an operator reading the log can tell this apart from an ordinary
/// `set_chain_config` edit.
///
/// Re-enabling reopens the gate; it does NOT vouch for the chain's price
/// freshness. An open after enable still has to pass the price
/// presence/staleness checks, which is why the documented recovery order is
/// disable, rebaseline the price manually, verify it, and only then enable.
#[candid_method(update)]
#[update]
fn enable_chain(
    chain_id: rumi_protocol_backend::chains::config::ChainId,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let result = mutate_state(|s| {
        rumi_protocol_backend::chains::admin::enable_chain_in_state(&mut s.multi_chain, chain_id)
    });
    match result {
        Ok(()) => {
            let now = ic_cdk::api::time();
            rumi_protocol_backend::storage::record_event(
                &rumi_protocol_backend::event::Event::ChainConfigUpdated {
                    chain_id,
                    timestamp: now,
                },
            );
            log!(
                INFO,
                "[enable_chain] chain_id={:?} status Disabled -> Registered (risk operations and \
                 XRC price authority restored)",
                chain_id
            );
            Ok(())
        }
        Err(e) => Err(ProtocolError::ChainAdmin(format!("{:?}", e))),
    }
}

#[candid_method(update)]
#[update]
fn set_chain_config(
    chain_id: rumi_protocol_backend::chains::config::ChainId,
    update: rumi_protocol_backend::chains::config::UpdateChainConfigArg,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let result = mutate_state(|s| {
        rumi_protocol_backend::chains::admin::update_chain_config_in_state(
            &mut s.multi_chain,
            chain_id,
            update,
        )
    });
    match result {
        Ok(()) => {
            let now = ic_cdk::api::time();
            rumi_protocol_backend::storage::record_event(
                &rumi_protocol_backend::event::Event::ChainConfigUpdated {
                    chain_id,
                    timestamp: now,
                },
            );
            log!(INFO, "[set_chain_config] chain_id={:?} updated", chain_id);
            Ok(())
        }
        Err(e) => Err(ProtocolError::ChainAdmin(format!("{:?}", e))),
    }
}

/// Resolve the per-chain EVM vault params (native price symbol + min CR) for a
/// dev-gated chain-vault op. Errors if `chain` is not a known EVM chain or has
/// no collateral config. For Monad (10143) this returns ("MON", 13_000) and for
/// Conflux (71) ("CFX", 13_300), so the EVM endpoints are chain-agnostic.
///
/// Takes the already-borrowed `&State` rather than re-entering `read_state`
/// itself, so it is safe to call from inside a `mutate_state`/`read_state`
/// closure (mirrors `settlement_proof_ids_from_state`). A `mutate_state` call
/// already holds the `STATE` RefCell's mutable borrow for its whole closure;
/// calling back into `read_state` from within that closure panics with
/// "already mutably borrowed" (`chain_debt_configs` used to be looked up via a
/// nested `read_state` here, which is exactly that trap - see
/// `withdraw_chain_collateral` / `close_chain_vault` below).
fn evm_vault_params_from_state(
    state: &State,
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Result<(&'static str, u64, u128, Option<u128>), ProtocolError> {
    let symbol = rumi_protocol_backend::chains::evm::evm_chain_config(chain)
        .map(|c| c.native_symbol)
        .ok_or_else(|| {
            ProtocolError::ChainAdmin(format!("chain {} is not a known EVM chain", chain.0))
        })?;
    let cfg = rumi_protocol_backend::chains::collateral_config::chain_collateral_config(chain)
        .ok_or_else(|| {
            ProtocolError::ChainAdmin(format!("no collateral config for chain {}", chain.0))
        })?;
    let debt_cfg = state
        .multi_chain
        .chain_debt_configs
        .get(&chain)
        .copied()
        .unwrap_or_else(|| {
            rumi_protocol_backend::chains::collateral_config::ChainDebtConfigV1::from_collateral_config(cfg)
        });
    Ok((
        symbol,
        cfg.min_cr_e4,
        debt_cfg.min_vault_debt_e8s,
        debt_cfg.debt_ceiling_e8s,
    ))
}

/// Convenience wrapper for call sites that are NOT already inside a
/// `mutate_state`/`read_state` closure. Do not call this from within one - use
/// `evm_vault_params_from_state(s, chain)` with the closure's own `s` instead.
fn evm_vault_params(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Result<(&'static str, u64, u128, Option<u128>), ProtocolError> {
    read_state(|s| evm_vault_params_from_state(s, chain))
}

/// Phase 1b Task 12: open a foreign-chain EVM (Monad or Conflux) vault, OPEN-THEN-VERIFY.
///
/// Creates the vault in `AwaitingDeposit` with the DECLARED collateral and the
/// intended mint in `pending_mint_e8s`; enqueues NO mint. The caller then reads
/// the vault's `custody_address` (Task 14 `get_chain_vault`) and deposits the
/// native token (MON on Monad, CFX on Conflux) there. deposit-watch verifies the
/// on-chain balance covers the declared collateral at finality, flips the vault
/// to `MintPending`, and enqueues the mint. icUSD is only ever minted against a
/// verified on-chain deposit. The native price symbol and min CR are resolved
/// per-chain from the compile-time configs (see `evm_vault_params`).
///
/// Developer-gated for Phase 1b (matches the chain-admin endpoints). Async
/// because deriving the per-user custody address calls tECDSA. Borrow
/// discipline: no `read_state`/`mutate_state` borrow is held across the
/// `derive_evm_address(...).await`.
#[candid_method(update)]
#[update]
async fn open_chain_vault(
    collateral_chain: rumi_protocol_backend::chains::config::ChainId,
    collateral_e18: u128,
    debt_e8s: u128,
    mint_recipient: String,
) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    // Resolve the per-chain price symbol + min CR early so a non-EVM chain fails
    // fast (before reserving a vault id or paying for the tECDSA derive).
    let (symbol, min_cr, min_debt, ceiling) = evm_vault_params(collateral_chain)?;
    // Reserve the vault id BEFORE the async derive so the derivation path
    // (chain, caller, vault_id) is unique even across concurrent opens.
    let vault_id = mutate_state(|s| {
        s.chain_vault_id_counter += 1;
        s.chain_vault_id_counter
    });
    let path = rumi_protocol_backend::chains::evm::tecdsa::custody_derivation_path(
        collateral_chain,
        caller,
        vault_id,
    );
    let (_pubkey, custody) = rumi_protocol_backend::chains::evm::tecdsa::derive_evm_address(path)
        .await
        .map_err(|e| ProtocolError::ChainAdmin(format!("derive: {e}")))?;
    let now = ic_cdk::api::time();
    let res = mutate_state(|s| {
        rumi_protocol_backend::chains::vault::open_chain_vault_in_state(
            &mut s.multi_chain,
            collateral_chain,
            caller,
            custody,
            collateral_e18,
            debt_e8s,
            mint_recipient,
            rumi_protocol_backend::chains::evm::tecdsa::is_valid_evm_address,
            symbol,
            min_cr,
            min_debt,
            ceiling,
            now,
            vault_id,
        )
    });
    res.map(|()| vault_id)
        .map_err(|e| ProtocolError::ChainAdmin(format!("{e:?}")))
}

/// Phase 1b Task 13: withdraw foreign-chain EVM (Monad or Conflux) collateral.
///
/// Resolves the vault's chain from state, then CR-checks the REMAINING
/// collateral against that chain's `min_cr_e4` (debt-free vaults skip the
/// check), RESERVES the withdrawn amount (decrements `collateral_amount_native`
/// at enqueue), and enqueues a `NativeWithdrawal` op that Timer D signs and
/// broadcasts. A vault that becomes empty AND debt-free flips to `Closing` here
/// and `Closed` once the transfer confirms.
///
/// There is NO repay endpoint: the user burns icUSD on-chain and the burn-watch
/// observer decrements `debt_e8s` + chain supply. This path moves only
/// collateral. Synchronous — `dest_address` is supplied by the caller, so no
/// tECDSA derive is needed; signing happens later in Timer D. Developer-gated.
///
/// CONCURRENCY INVARIANT (audit FLAG-16): this MUST stay synchronous. Its
/// safety against double-withdraw rests on the reserve-at-enqueue happening
/// atomically within this single message (no `GuardPrincipal` is taken, unlike
/// the ICP-native vault ops). Adding ANY `.await` here re-opens a read->await->
/// write race; if you must, acquire a per-vault `GuardPrincipal` first.
#[candid_method(update)]
#[update]
fn withdraw_chain_collateral(
    vault_id: u64,
    amount_e18: u128,
    dest_address: String,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let now = ic_cdk::api::time();
    mutate_state(|s| {
        let vault = s
            .multi_chain
            .chain_vaults
            .get(&vault_id)
            .ok_or_else(|| ProtocolError::ChainAdmin("unknown vault".into()))?;
        // M2 review finding E: an EVM-owned (self-serve) vault may ONLY be driven
        // by its EVM signer via the `_evm` methods — the operator must not be able
        // to move a user's collateral. Refuse the dev path for such vaults.
        if vault.owner_evm.is_some() {
            return Err(ProtocolError::ChainAdmin(
                "vault is EVM-owned; use the signed _evm endpoint".into(),
            ));
        }
        let chain = vault.collateral_chain;
        // Use the already-borrowed `s` here, NOT `evm_vault_params(chain)` - that
        // convenience wrapper re-enters `read_state`, which panics ("already
        // mutably borrowed") since we are already inside this `mutate_state`
        // closure's mutable borrow of `STATE`.
        let (symbol, min_cr, _, _) = evm_vault_params_from_state(s, chain)?;
        rumi_protocol_backend::chains::vault::withdraw_collateral_in_state(
            &mut s.multi_chain,
            vault_id,
            amount_e18,
            dest_address,
            rumi_protocol_backend::chains::evm::tecdsa::is_valid_evm_address,
            symbol,
            min_cr,
            now,
        )
        .map_err(|e| ProtocolError::ChainAdmin(format!("{e:?}")))
    })
}

/// Phase 1b Task 13: close a debt-free foreign-chain EVM (Monad or Conflux) vault.
///
/// Requires the vault's `debt_e8s == 0` (repay first by burning icUSD on the
/// foreign chain), then withdraws the FULL remaining collateral to `dest_address`
/// (vault -> `Closing`, then `Closed` on the transfer's confirmation).
/// Synchronous + developer-gated (mirrors `withdraw_chain_collateral`).
/// CONCURRENCY INVARIANT (audit FLAG-16): keep synchronous — see
/// `withdraw_chain_collateral`; adding an `.await` needs a per-vault guard.
#[candid_method(update)]
#[update]
fn close_chain_vault(vault_id: u64, dest_address: String) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let now = ic_cdk::api::time();
    mutate_state(|s| {
        let vault = s
            .multi_chain
            .chain_vaults
            .get(&vault_id)
            .ok_or_else(|| ProtocolError::ChainAdmin("unknown vault".into()))?;
        // M2 review finding E: an EVM-owned (self-serve) vault may ONLY be driven
        // by its EVM signer via the `_evm` methods — the operator must not be able
        // to move a user's collateral. Refuse the dev path for such vaults.
        if vault.owner_evm.is_some() {
            return Err(ProtocolError::ChainAdmin(
                "vault is EVM-owned; use the signed _evm endpoint".into(),
            ));
        }
        let chain = vault.collateral_chain;
        // Same nested-borrow trap as `withdraw_chain_collateral` above: use the
        // closure's own `s` instead of the `read_state`-wrapping convenience fn.
        let (symbol, min_cr, _, _) = evm_vault_params_from_state(s, chain)?;
        rumi_protocol_backend::chains::vault::close_chain_vault_in_state(
            &mut s.multi_chain,
            vault_id,
            dest_address,
            rumi_protocol_backend::chains::evm::tecdsa::is_valid_evm_address,
            symbol,
            min_cr,
            now,
        )
        .map_err(|e| ProtocolError::ChainAdmin(format!("{e:?}")))
    })
}

// ─── M2: EVM-native self-serve vault endpoints (EIP-712 signed, anonymous) ────
//
// Authority is the EVM signature, NEVER the IC caller (anonymous ingress is
// accepted; see inspect_message). The vault is owned by a synthetic principal
// derived from the recovered signer. The dev-gated endpoints above stay for
// operator/test use; these are the self-serve variants.

/// Verified, authenticated intent context shared by all four `_evm` methods.
#[derive(Debug)]
struct VerifiedIntent {
    chain: rumi_protocol_backend::chains::config::ChainId,
    /// Lowercase `0x` recovered signer; the authoritative EVM owner.
    owner_evm: String,
    /// Vault owner key = `synthetic_owner(chain, signer)`.
    synthetic: candid::Principal,
    symbol: &'static str,
    min_cr: u64,
    min_vault_debt_e8s: u128,
    debt_ceiling_e8s: Option<u128>,
}

/// Resolve per-chain params + the deployed IcUSD contract (for the EIP-712
/// domain) + the current time, then delegate to the pure
/// `eip712::verify_intent`. Maps every failure to `ProtocolError::EvmAuth`. No
/// `.await` (callable from the synchronous methods).
fn verify_intent_ctx(
    intent: &rumi_protocol_backend::chains::evm::eip712::VaultIntent,
    signature: &[u8],
    expected_action: rumi_protocol_backend::chains::evm::eip712::IntentAction,
) -> Result<VerifiedIntent, ProtocolError> {
    let chain = rumi_protocol_backend::chains::config::ChainId(intent.chain_id as u32);
    // Resolve symbol + min CR (fails fast for a non-EVM / unregistered chain).
    let (symbol, min_cr, min_vault_debt_e8s, debt_ceiling_e8s) =
        evm_vault_params(chain).map_err(|e| ProtocolError::EvmAuth(format!("{e:?}")))?;
    // The deployed IcUSD address binds the EIP-712 domain to this chain+deployment.
    let contract = read_state(|s| s.multi_chain.chain_contracts.get(&chain).cloned())
        .ok_or_else(|| ProtocolError::EvmAuth(format!("no contract set for chain {}", chain.0)))?;
    let now_secs = ic_cdk::api::time() / 1_000_000_000;
    let (owner_evm, synthetic) = rumi_protocol_backend::chains::evm::eip712::verify_intent(
        intent,
        signature,
        expected_action,
        &contract,
        now_secs,
    )
    .map_err(|e| ProtocolError::EvmAuth(format!("{e:?}")))?;
    Ok(VerifiedIntent {
        chain,
        owner_evm,
        synthetic,
        symbol,
        min_cr,
        min_vault_debt_e8s,
        debt_ceiling_e8s,
    })
}

/// Authorize a borrow/withdraw/close `_evm` op against an existing vault: the
/// vault must be owned by `synthetic` AND carry a matching `owner_evm`. Read-only.
fn evm_owns_vault(s: &State, vault_id: u64, v: &VerifiedIntent) -> bool {
    s.multi_chain
        .chain_vaults
        .get(&vault_id)
        .map(|vault| {
            vault.owner == v.synthetic
                && vault
                    .owner_evm
                    .as_deref()
                    .map(|a| a.eq_ignore_ascii_case(&v.owner_evm))
                    .unwrap_or(false)
        })
        .unwrap_or(false)
}

/// EVM-signed `Open` (async — derives the per-vault custody address via tECDSA).
///
/// Saga/TOCTOU: the nonce is consumed + the per-owner cap checked + the vault id
/// reserved in ONE pre-await `mutate_state` (spend-on-attempt), so a same-nonce
/// double-submit is rejected before the costly derive and no duplicate vault can
/// be created. A failed derive leaves the nonce spent — the user re-signs with
/// `nonce + 1` (a spent counter is harmless; no funds move on this path).
#[candid_method(update)]
#[update]
async fn open_chain_vault_evm(
    intent: rumi_protocol_backend::chains::evm::eip712::VaultIntent,
    signature: Vec<u8>,
) -> Result<u64, ProtocolError> {
    // Anonymous EVM opens remain disabled until a separately reviewed scarce,
    // economic admission mechanism is implemented. This must run before
    // signature verification, nonce allocation, vault-id reservation, or tECDSA.
    ensure_evm_open_admission()?;
    use rumi_protocol_backend::chains::evm::eip712::IntentAction;
    let v = verify_intent_ctx(&intent, &signature, IntentAction::Open)?;
    let pre_await_now_ns = ic_cdk::api::time();
    // Pre-await atomic: enforce the authoritative mainnet public gate before
    // consuming the nonce, then enforce the owner cap and reserve a vault id.
    let vault_id = mutate_state(|s| {
        enforce_conflux_mainnet_public_risk_gate(s, v.chain, pre_await_now_ns)?;
        s.multi_chain
            .consume_evm_nonce(&v.synthetic, intent.nonce)
            .map_err(|expected| {
                ProtocolError::EvmAuth(format!(
                    "bad nonce: got {}, expected {}",
                    intent.nonce, expected
                ))
            })?;
        if s.multi_chain.count_owner_active_vaults(&v.synthetic)
            >= rumi_protocol_backend::chains::vault::MAX_VAULTS_PER_OWNER
        {
            return Err(ProtocolError::EvmAuth("per-owner vault cap reached".into()));
        }
        s.chain_vault_id_counter += 1;
        Ok(s.chain_vault_id_counter)
    })?;
    // tECDSA derive of the per-vault custody address, keyed by the synthetic owner.
    let path = rumi_protocol_backend::chains::evm::tecdsa::custody_derivation_path(
        v.chain,
        v.synthetic,
        vault_id,
    );
    let (_pubkey, custody) = rumi_protocol_backend::chains::evm::tecdsa::derive_evm_address(path)
        .await
        .map_err(|e| ProtocolError::EvmAuth(format!("derive: {e}")))?;
    let now = ic_cdk::api::time();
    let owner_evm = v.owner_evm.clone();
    mutate_state(|s| {
        // IC messages can interleave while the tECDSA derivation is awaited.
        // Re-run the exact same authoritative predicate in the insertion
        // message so a disable/breaker/config change cannot race the pre-check.
        enforce_conflux_mainnet_public_risk_gate(s, v.chain, now)?;
        // Re-check the per-owner cap on the AUTHORITATIVE map before inserting
        // (M2 review finding C). The pre-await check can be raced: several opens
        // for the same owner (distinct nonces) all pass their pre-await count
        // while their vaults are still mid-derive and not yet inserted. Without
        // this re-check, a pipelined burst could blow past MAX_VAULTS_PER_OWNER.
        // The loser forfeits its (already-spent) nonce — consistent with the
        // async open's spend-on-attempt semantics.
        if s.multi_chain.count_owner_active_vaults(&v.synthetic)
            >= rumi_protocol_backend::chains::vault::MAX_VAULTS_PER_OWNER
        {
            return Err(ProtocolError::EvmAuth("per-owner vault cap reached".into()));
        }
        rumi_protocol_backend::chains::vault::open_chain_vault_in_state(
            &mut s.multi_chain,
            v.chain,
            v.synthetic,
            custody,
            intent.collateral_wei,
            intent.debt_e8s,
            owner_evm.clone(), // mint_recipient == owner (recipient forced == owner)
            rumi_protocol_backend::chains::evm::tecdsa::is_valid_evm_address,
            v.symbol,
            v.min_cr,
            v.min_vault_debt_e8s,
            v.debt_ceiling_e8s,
            now,
            vault_id,
        )
        .map_err(|e| ProtocolError::EvmAuth(format!("{e:?}")))?;
        // Stamp the EVM owner so borrow/withdraw/close can re-authorize.
        if let Some(vault) = s.multi_chain.chain_vaults.get_mut(&vault_id) {
            vault.owner_evm = Some(owner_evm.clone());
        }
        Ok(vault_id)
    })
}

/// Default-off release hold for public EVM vault creation. Enabling requires a
/// reviewed admission mechanism that cannot be exhausted by unfunded opens.
const EVM_OPEN_ADMISSION_ENABLED: bool = false;

fn ensure_evm_open_admission() -> Result<(), ProtocolError> {
    if EVM_OPEN_ADMISSION_ENABLED {
        Ok(())
    } else {
        Err(ProtocolError::EvmAuth(
            "EVM vault opening is disabled pending bounded admission".into(),
        ))
    }
}

/// Reject EVM payouts whose value cannot cover the transaction's worst-case
/// intrinsic gas reserve. The fee ceiling is taken from the persisted chain
/// config; missing or non-EVM config fails closed. A legacy Open vault whose
/// entire balance is at or below this floor has no automatic close path and
/// requires a separately reviewed recovery disposition before EVM re-enable.
fn enforce_evm_withdrawal_floor(
    state: &State,
    chain: rumi_protocol_backend::chains::config::ChainId,
    amount_wei: u128,
) -> Result<(), ProtocolError> {
    let reserve = evm_withdrawal_gas_reserve(state, chain)?;
    if amount_wei <= reserve {
        return Err(ProtocolError::EvmAuth(
            "withdrawal is zero or below the configured gas-reserve floor".into(),
        ));
    }
    Ok(())
}

fn evm_withdrawal_gas_reserve(
    state: &State,
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Result<u128, ProtocolError> {
    use rumi_protocol_backend::chains::config::GasStrategy;
    let config = state
        .multi_chain
        .chain_configs
        .get(&chain)
        .ok_or_else(|| ProtocolError::EvmAuth("missing EVM chain config".into()))?;
    let max_fee_gwei = match &config.gas_strategy {
        GasStrategy::EvmEip1559 {
            max_fee_gwei_ceiling,
            ..
        } => *max_fee_gwei_ceiling,
        GasStrategy::EvmLegacy {
            gas_price_gwei_ceiling,
        } => *gas_price_gwei_ceiling,
        _ => return Err(ProtocolError::EvmAuth("non-EVM gas strategy".into())),
    };
    let reserve = (rumi_protocol_backend::chains::evm::tx::NATIVE_WITHDRAWAL_GAS_LIMIT as u128)
        .checked_mul(max_fee_gwei as u128)
        .and_then(|value| value.checked_mul(1_000_000_000))
        .ok_or_else(|| ProtocolError::EvmAuth("withdrawal gas reserve overflow".into()))?;
    Ok(reserve)
}

fn enforce_evm_withdrawal_remainder_floor(
    state: &State,
    chain: rumi_protocol_backend::chains::config::ChainId,
    current_balance_wei: u128,
    withdrawal_wei: u128,
) -> Result<(), ProtocolError> {
    let remaining = current_balance_wei.saturating_sub(withdrawal_wei);
    let reserve = evm_withdrawal_gas_reserve(state, chain)?;
    if remaining != 0 && remaining <= reserve {
        return Err(ProtocolError::EvmAuth(
            "partial withdrawal would leave collateral below the gas-reserve floor; withdraw the full balance to close".into(),
        ));
    }
    Ok(())
}

/// EVM-signed `Borrow` (synchronous — no `.await`, so the nonce check + op +
/// nonce bump are atomic in one message; preserves the FLAG-16 sync invariant).
/// Spend-on-success: a failed op does not burn the nonce.
#[candid_method(update)]
#[update]
fn borrow_chain_vault_evm(
    intent: rumi_protocol_backend::chains::evm::eip712::VaultIntent,
    signature: Vec<u8>,
) -> Result<(), ProtocolError> {
    use rumi_protocol_backend::chains::evm::eip712::IntentAction;
    let v = verify_intent_ctx(&intent, &signature, IntentAction::Borrow)?;
    let now = ic_cdk::api::time();
    mutate_state(|s| {
        // Borrow is synchronous, so gate + vault mutation + nonce bump remain
        // atomic in this one state borrow. No failure can partially spend the
        // nonce or create pending debt.
        enforce_conflux_mainnet_public_risk_gate(s, v.chain, now)?;
        if !evm_owns_vault(s, intent.vault_id, &v) {
            return Err(ProtocolError::EvmAuth("not the vault owner".into()));
        }
        let expected = s.multi_chain.expected_evm_nonce(&v.synthetic);
        if intent.nonce != expected {
            return Err(ProtocolError::EvmAuth(format!(
                "bad nonce: got {}, expected {}",
                intent.nonce, expected
            )));
        }
        rumi_protocol_backend::chains::vault::borrow_chain_vault_in_state(
            &mut s.multi_chain,
            intent.vault_id,
            intent.debt_e8s,
            v.owner_evm.clone(),
            rumi_protocol_backend::chains::evm::tecdsa::is_valid_evm_address,
            v.symbol,
            v.min_cr,
            v.min_vault_debt_e8s,
            v.debt_ceiling_e8s,
            now,
        )
        .map_err(|e| ProtocolError::EvmAuth(format!("{e:?}")))?;
        s.multi_chain
            .evm_owner_nonces
            .insert(v.synthetic, expected.saturating_add(1));
        Ok(())
    })
}

fn enforce_evm_withdraw_public_risk_gate(
    state: &State,
    vault_id: u64,
    chain: rumi_protocol_backend::chains::config::ChainId,
    now_ns: u64,
) -> Result<(), ProtocolError> {
    match state
        .multi_chain
        .chain_vaults
        .get(&vault_id)
        .map(|vault| vault.debt_e8s)
    {
        Some(0) => Ok(()),
        Some(_) | None => enforce_conflux_mainnet_public_risk_gate(state, chain, now_ns),
    }
}

/// EVM-signed `WithdrawCollateral` (synchronous; spend-on-success). The released
/// collateral goes to `owner_evm` (recipient forced == owner).
#[candid_method(update)]
#[update]
fn withdraw_chain_collateral_evm(
    intent: rumi_protocol_backend::chains::evm::eip712::VaultIntent,
    signature: Vec<u8>,
) -> Result<(), ProtocolError> {
    use rumi_protocol_backend::chains::evm::eip712::IntentAction;
    let v = verify_intent_ctx(&intent, &signature, IntentAction::WithdrawCollateral)?;
    let now = ic_cdk::api::time();
    mutate_state(|s| {
        if !evm_owns_vault(s, intent.vault_id, &v) {
            return Err(ProtocolError::EvmAuth("not the vault owner".into()));
        }
        // A debt-bearing partial withdrawal reduces backing while debt remains,
        // so it is a public risk increase just like Open/Borrow. Keep this check
        // inside the same synchronous state mutation and before nonce spend or
        // queue mutation. Debt-free exits remain available while readiness is
        // degraded or the chain is Disabled.
        enforce_evm_withdraw_public_risk_gate(s, intent.vault_id, v.chain, now)?;
        enforce_evm_withdrawal_floor(s, v.chain, intent.collateral_wei)?;
        let current_collateral = s
            .multi_chain
            .chain_vaults
            .get(&intent.vault_id)
            .map(|vault| vault.collateral_amount_native)
            .ok_or_else(|| ProtocolError::EvmAuth("unknown vault".into()))?;
        enforce_evm_withdrawal_remainder_floor(
            s,
            v.chain,
            current_collateral,
            intent.collateral_wei,
        )?;
        let expected = s.multi_chain.expected_evm_nonce(&v.synthetic);
        if intent.nonce != expected {
            return Err(ProtocolError::EvmAuth(format!(
                "bad nonce: got {}, expected {}",
                intent.nonce, expected
            )));
        }
        rumi_protocol_backend::chains::vault::withdraw_collateral_in_state(
            &mut s.multi_chain,
            intent.vault_id,
            intent.collateral_wei,
            v.owner_evm.clone(),
            rumi_protocol_backend::chains::evm::tecdsa::is_valid_evm_address,
            v.symbol,
            v.min_cr,
            now,
        )
        .map_err(|e| ProtocolError::EvmAuth(format!("{e:?}")))?;
        s.multi_chain
            .evm_owner_nonces
            .insert(v.synthetic, expected.saturating_add(1));
        Ok(())
    })
}

/// EVM-signed `Close` (synchronous; spend-on-success). Requires `debt_e8s == 0`
/// (repay first by burning icUSD on-chain); returns all collateral to `owner_evm`.
#[candid_method(update)]
#[update]
fn close_chain_vault_evm(
    intent: rumi_protocol_backend::chains::evm::eip712::VaultIntent,
    signature: Vec<u8>,
) -> Result<(), ProtocolError> {
    use rumi_protocol_backend::chains::evm::eip712::IntentAction;
    let v = verify_intent_ctx(&intent, &signature, IntentAction::Close)?;
    let now = ic_cdk::api::time();
    mutate_state(|s| {
        if !evm_owns_vault(s, intent.vault_id, &v) {
            return Err(ProtocolError::EvmAuth("not the vault owner".into()));
        }
        let amount = s
            .multi_chain
            .chain_vaults
            .get(&intent.vault_id)
            .map(|vault| vault.collateral_amount_native)
            .ok_or_else(|| ProtocolError::EvmAuth("unknown vault".into()))?;
        enforce_evm_withdrawal_floor(s, v.chain, amount)?;
        let expected = s.multi_chain.expected_evm_nonce(&v.synthetic);
        if intent.nonce != expected {
            return Err(ProtocolError::EvmAuth(format!(
                "bad nonce: got {}, expected {}",
                intent.nonce, expected
            )));
        }
        rumi_protocol_backend::chains::vault::close_chain_vault_in_state(
            &mut s.multi_chain,
            intent.vault_id,
            v.owner_evm.clone(),
            rumi_protocol_backend::chains::evm::tecdsa::is_valid_evm_address,
            v.symbol,
            v.min_cr,
            now,
        )
        .map_err(|e| ProtocolError::EvmAuth(format!("{e:?}")))?;
        s.multi_chain
            .evm_owner_nonces
            .insert(v.synthetic, expected.saturating_add(1));
        Ok(())
    })
}

// ─── Solana M2 vault endpoints (developer-gated) ─────────────────────────────
//
// These mirror the Monad vault endpoints above (`open_chain_vault`,
// `withdraw_chain_collateral`, `close_chain_vault`) one-for-one, swapping the
// Monad primitives for Solana: threshold-Ed25519 custody derivation instead of
// tECDSA, the base58 address validator (`is_valid_solana_address`) instead of
// the EVM one, and the `"SOL"` manual-price key instead of `"MON"`. They call
// the chain-agnostic helpers in `chains::vault` directly (the Monad endpoints go
// through the `chains::monad::chain_vault` wrappers, which bake in the EVM
// validator + `"MON"`). The collateral/amount fields carry LAMPORTS (u128) here;
// the field is generic native base units (`ChainVaultV1.collateral_amount_native`).

/// Open a Solana chain vault, OPEN-THEN-VERIFY (mirrors `open_chain_vault`).
///
/// Creates the vault in `AwaitingDeposit` with the DECLARED collateral
/// (lamports) and the intended mint in `pending_mint_e8s`; enqueues NO mint. The
/// caller then reads the vault's `custody_address` (`get_chain_vault`) and
/// deposits SOL there. deposit-watch (Task 9) verifies the on-chain balance
/// covers the declared collateral at finality, flips the vault to `MintPending`,
/// and enqueues the mint. icUSD is only ever minted against a verified on-chain
/// deposit.
///
/// Developer-gated. Async because deriving the per-user custody address calls
/// threshold Ed25519. Borrow discipline: the `vault_id` is reserved in one
/// `mutate_state`, the custody derive is `.await`ed with NO state borrow held,
/// then the vault is opened + cloned out in a second `mutate_state`.
#[candid_method(update)]
#[update]
async fn open_solana_vault(
    collateral_lamports: u128,
    debt_e8s: u128,
    mint_recipient_base58: String,
) -> Result<rumi_protocol_backend::chains::monad::chain_vault::ChainVaultV1, ProtocolError> {
    use rumi_protocol_backend::chains::solana::{config, ted25519};
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    // Reserve the vault id BEFORE the async derive so the derivation path
    // (chain, caller, vault_id) is unique even across concurrent opens.
    let vault_id = mutate_state(|s| {
        s.chain_vault_id_counter += 1;
        s.chain_vault_id_counter
    });
    let path = ted25519::custody_derivation_path(config::SOLANA_CHAIN_ID, caller, vault_id);
    let (_pubkey, custody) = ted25519::derive_solana_address(path)
        .await
        .map_err(|e| ProtocolError::ChainAdmin(format!("derive: {e}")))?;
    let now = ic_cdk::api::time();
    mutate_state(|s| {
        rumi_protocol_backend::chains::vault::open_chain_vault_in_state(
            &mut s.multi_chain,
            config::SOLANA_CHAIN_ID,
            caller,
            custody,
            collateral_lamports,
            debt_e8s,
            mint_recipient_base58,
            ted25519::is_valid_solana_address,
            "SOL",
            config::SOLANA_MIN_CR_E4,
            0,    // min_vault_debt: no floor for Solana (Increment 0 targets Conflux)
            None, // no debt ceiling for Solana yet
            now,
            vault_id,
        )
        .map_err(|e| ProtocolError::ChainAdmin(format!("{e:?}")))?;
        // Return the inserted vault. `open_chain_vault_in_state` inserts it on
        // success, so the lookup cannot miss.
        Ok(s.multi_chain
            .chain_vaults
            .get(&vault_id)
            .cloned()
            .expect("vault present: just inserted"))
    })
}

/// Withdraw Solana collateral (mirrors `withdraw_chain_collateral`).
///
/// CONCURRENCY INVARIANT (audit FLAG-16): keep synchronous — see
/// `withdraw_chain_collateral`; adding an `.await` needs a per-vault guard.
///
/// CR-checks the REMAINING collateral against `SOLANA_MIN_CR_E4` (debt-free
/// vaults skip the check), RESERVES the withdrawn lamports, and enqueues a
/// `NativeWithdrawal` op for the Task-8 settlement worker to sign + broadcast. A
/// vault that becomes empty AND debt-free flips to `Closing` here. There is NO
/// repay endpoint: the user burns icUSD on Solana and burn-watch decrements
/// `debt_e8s` + chain supply. Synchronous (the `dest_address` is supplied by the
/// caller; signing happens later in the settlement worker). Developer-gated.
#[candid_method(update)]
#[update]
fn withdraw_solana_collateral(
    vault_id: u64,
    amount_lamports: u128,
    dest_address: String,
) -> Result<(), ProtocolError> {
    use rumi_protocol_backend::chains::solana::{config, ted25519};
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let now = ic_cdk::api::time();
    mutate_state(|s| {
        let vault = s
            .multi_chain
            .chain_vaults
            .get(&vault_id)
            .ok_or_else(|| ProtocolError::ChainAdmin("unknown vault".into()))?;
        // Parity with `withdraw_chain_collateral` (M2 review finding E): an
        // EVM-owned (self-serve) vault may ONLY be driven by its EVM signer via
        // the signed `_evm` methods; the operator must not be able to move a
        // user's collateral. A debt-free EVM-owned vault would otherwise slip
        // past this Solana admin path unrefused, since the CR check below is
        // skipped for debt-free vaults and the price-symbol mismatch is only an
        // incidental defense, not an intended gate.
        if vault.owner_evm.is_some() {
            return Err(ProtocolError::ChainAdmin(
                "vault is EVM-owned; use the signed _evm endpoint".into(),
            ));
        }
        rumi_protocol_backend::chains::vault::withdraw_collateral_in_state(
            &mut s.multi_chain,
            vault_id,
            amount_lamports,
            dest_address,
            ted25519::is_valid_solana_address,
            "SOL",
            config::SOLANA_MIN_CR_E4,
            now,
        )
        .map_err(|e| ProtocolError::ChainAdmin(format!("{e:?}")))
    })
}

/// Close a debt-free Solana chain vault (mirrors `close_chain_vault`).
///
/// Requires the vault's `debt_e8s == 0` (repay first by burning icUSD on
/// Solana), then withdraws the FULL remaining collateral to `dest_address`
/// (vault -> `Closing`, then `Closed` on the transfer's confirmation).
/// Synchronous + developer-gated. CONCURRENCY INVARIANT (audit FLAG-16): keep
/// synchronous — see `withdraw_chain_collateral`; an `.await` needs a guard.
#[candid_method(update)]
#[update]
fn close_solana_vault(vault_id: u64, dest_address: String) -> Result<(), ProtocolError> {
    use rumi_protocol_backend::chains::solana::{config, ted25519};
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let now = ic_cdk::api::time();
    mutate_state(|s| {
        let vault = s
            .multi_chain
            .chain_vaults
            .get(&vault_id)
            .ok_or_else(|| ProtocolError::ChainAdmin("unknown vault".into()))?;
        // Parity with `close_chain_vault` (M2 review finding E): an EVM-owned
        // (self-serve) vault may ONLY be driven by its EVM signer via the signed
        // `_evm` methods. `close` requires `debt_e8s == 0`, so the CR check
        // inside `close_chain_vault_in_state` is a no-op here too; without this
        // refusal a debt-free EVM-owned vault's collateral could be moved by the
        // operator through this Solana admin path.
        if vault.owner_evm.is_some() {
            return Err(ProtocolError::ChainAdmin(
                "vault is EVM-owned; use the signed _evm endpoint".into(),
            ));
        }
        rumi_protocol_backend::chains::vault::close_chain_vault_in_state(
            &mut s.multi_chain,
            vault_id,
            dest_address,
            ted25519::is_valid_solana_address,
            "SOL",
            config::SOLANA_MIN_CR_E4,
            now,
        )
        .map_err(|e| ProtocolError::ChainAdmin(format!("{e:?}")))
    })
}

// Phase 1b Task 14: query + admin surface for the foreign-chain working set.
//
// NOTE: `get_user_deposit_address` is intentionally omitted. Custody is
// PER-VAULT (the address is derived with nonce = vault_id inside
// `open_chain_vault`), so a user's deposit address is the vault's
// `custody_address`, returned by `get_chain_vault` after open. A nonce=0
// per-user address would be one NO vault ever uses — surfacing it would be
// misleading. Use `get_chain_vault(vault_id)` for the deposit address.

/// Derive the per-chain SETTLEMENT (minter) address — the tECDSA-derived EVM
/// address whose private share the canister controls for that chain. Operators
/// grant `MINTER_ROLE` on `IcUSD.sol` to this address. Async (the derive hits
/// the management/signing subnet). Developer-gated: derivation costs cycles and
/// a signing-subnet call, so it is not exposed to arbitrary callers even though
/// it is read-only. No state borrow is held across the `.await`.
#[candid_method(update)]
#[update]
async fn get_chain_settlement_address(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Result<String, ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let path = rumi_protocol_backend::chains::monad::tecdsa::settlement_derivation_path(chain);
    rumi_protocol_backend::chains::monad::tecdsa::derive_evm_address(path)
        .await
        .map(|(_pubkey, addr)| addr)
        .map_err(|e| ProtocolError::ChainAdmin(format!("derive: {e}")))
}

/// Return a single foreign-chain vault by id (the `custody_address` field is the
/// user's deposit address). Public read-only query; no gate.
#[candid_method(query)]
#[query]
fn get_chain_vault(
    vault_id: u64,
) -> Option<rumi_protocol_backend::chains::monad::chain_vault::ChainVaultV1> {
    read_state(|s| s.multi_chain.chain_vaults.get(&vault_id).cloned())
}

const MAX_CHAIN_VAULT_PAGE_SCAN: u16 = 500;

#[derive(candid::CandidType, serde::Deserialize, Clone, Debug)]
pub struct ChainVaultPage {
    pub vaults: Vec<rumi_protocol_backend::chains::monad::chain_vault::ChainVaultV1>,
    /// Global vault id of the last map entry examined. Pass this value back as
    /// `start_after_global_vault_id` to continue. `None` on the terminal page.
    pub next_start_after: Option<u64>,
    pub done: bool,
    /// Number of GLOBAL map entries examined, including non-matching chains.
    /// Always in `1..=min(scan_limit, 500)` unless the cursor is already terminal.
    pub scanned_count: u16,
}

fn list_chain_vaults_page_in_state(
    state: &State,
    chain: rumi_protocol_backend::chains::config::ChainId,
    start_after_global_vault_id: Option<u64>,
    scan_limit: u16,
) -> ChainVaultPage {
    use std::ops::Bound::{Excluded, Unbounded};

    let effective_limit = scan_limit.clamp(1, MAX_CHAIN_VAULT_PAGE_SCAN) as usize;
    let global_last_vault_id = state
        .multi_chain
        .chain_vaults
        .last_key_value()
        .map(|(vault_id, _)| *vault_id);
    let mut vaults = Vec::new();
    let mut scanned_count = 0u16;
    let mut last_scanned = None;

    let range_start = start_after_global_vault_id
        .map(Excluded)
        .unwrap_or(Unbounded);
    for (vault_id, vault) in state
        .multi_chain
        .chain_vaults
        .range((range_start, Unbounded))
        .take(effective_limit)
    {
        scanned_count = scanned_count.saturating_add(1);
        last_scanned = Some(*vault_id);
        if vault.collateral_chain == chain {
            vaults.push(vault.clone());
        }
    }

    let done = match (last_scanned, global_last_vault_id) {
        (None, _) => true,
        (Some(last_scanned), Some(global_last)) => last_scanned >= global_last,
        (Some(_), None) => true,
    };
    ChainVaultPage {
        vaults,
        next_start_after: if done { None } else { last_scanned },
        done,
        scanned_count,
    }
}

/// Bounded global-cursor page over foreign-chain vaults. Each call examines at
/// most 500 GLOBAL vault-map entries; sparse chains still make monotonic cursor
/// progress and are never silently truncated at the first 500 global rows.
#[candid_method(query)]
#[query]
fn list_chain_vaults_page(
    chain: rumi_protocol_backend::chains::config::ChainId,
    start_after_global_vault_id: Option<u64>,
    scan_limit: u16,
) -> ChainVaultPage {
    read_state(|state| {
        list_chain_vaults_page_in_state(state, chain, start_after_global_vault_id, scan_limit)
    })
}

/// List the foreign-chain vaults whose `collateral_chain == chain`, CLAMPED to
/// at most 500 entries. The clamp follows the Wave-9a DOS-pagination convention:
/// an unbounded query over a growing map is a cycle-DoS vector. Compatibility
/// only: new callers must use `list_chain_vaults_page`. Public query.
#[candid_method(query)]
#[query]
fn list_chain_vaults(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Vec<rumi_protocol_backend::chains::monad::chain_vault::ChainVaultV1> {
    const MAX_CHAIN_VAULTS_RETURNED: usize = 500;
    read_state(|s| {
        s.multi_chain
            .chain_vaults
            .values()
            .filter(|v| v.collateral_chain == chain)
            .take(MAX_CHAIN_VAULTS_RETURNED)
            .cloned()
            .collect()
    })
}

/// True iff `chain`'s settlement queue holds any NON-terminal op (`Queued` or
/// `Inflight`), false once the worker has drained it (no op, or only terminal
/// `Succeeded`/`Failed` ops awaiting prune). Lets a caller observe whether a
/// chain's settlement worker has finished its outbound work without inspecting
/// individual ops. Returns false for an unregistered chain (no queue). Public
/// read-only query; no gate (mirrors `get_chain_vault`).
#[candid_method(query)]
#[query]
fn chain_has_active_settlement_op(chain: rumi_protocol_backend::chains::config::ChainId) -> bool {
    read_state(|s| {
        s.multi_chain
            .settlement_queues
            .get(&chain)
            .map(|q| q.has_active_op())
            .unwrap_or(false)
    })
}

/// Public, derived-only readiness projection for a foreign EVM chain.
///
/// This deliberately exposes only the configured endpoint count, never the raw
/// URLs (which may contain provider credentials), and makes no claim that the
/// configured endpoints are operated independently. Every field is a fixed-size
/// scalar or one bounded map lookup; the query never scans vaults, burn keys, or
/// settlement queues.
#[derive(candid::CandidType, serde::Deserialize, Clone, Debug)]
pub struct ChainPublicLaunchStatus {
    pub chain_id: rumi_protocol_backend::chains::config::ChainId,
    pub configured: bool,
    pub status: Option<rumi_protocol_backend::chains::config::ChainStatus>,
    pub registered: bool,
    pub native_symbol: Option<String>,
    pub bound_icusd_contract: Option<String>,
    pub icusd_contract_matches_expected: bool,
    pub effective_evm_rpc_principal: candid::Principal,
    pub evm_rpc_principal_matches_expected: bool,
    pub chains_ecdsa_key_name: String,
    pub chains_ecdsa_key_matches_expected: bool,
    pub rpc_endpoint_count: u32,
    pub rpc_min_quorum_providers: u32,
    pub rpc_effective_agreement_requirement: u32,
    pub rpc_configuration_sufficient: bool,
    pub finality_depth: Option<u32>,
    pub min_cr_e4: Option<u64>,
    pub liquidation_threshold_e4: Option<u64>,
    pub collateral_config_matches_expected: bool,
    pub effective_debt_config:
        Option<rumi_protocol_backend::chains::collateral_config::ChainDebtConfigV1>,
    pub debt_config_matches_expected: bool,
    pub chain_supply_e8s: u128,
    pub chain_reserve_backing_e8s: u128,
    pub chain_pending_burn_e8s: u128,
    pub liquidation_configured: bool,
    pub liquidation_enabled: bool,
    pub liquidation_config_matches_expected: bool,
    pub liquidation_config_digest: Option<String>,
    pub expected_liquidation_config_digest: String,
    pub max_price_age_ns: Option<u64>,
    pub collateral_price_e8: Option<u64>,
    pub collateral_price_set_at_ns: Option<u64>,
    pub collateral_price_age_ns: Option<u64>,
    pub collateral_price_is_fresh: bool,
    pub protocol_mode: Mode,
    pub protocol_frozen: bool,
    pub invariant_halted: bool,
    pub reorg_halted: bool,
    pub bad_debt_e8s: u128,
    pub bad_debt_threshold_e8s: Option<u128>,
    pub bad_debt_circuit_tripped: bool,
    pub bad_debt_tripped_at_ns: Option<u64>,
    pub burn_cursor: u64,
    pub hot_wallet_balance_e18: Option<u128>,
    pub hot_wallet_min_balance_e18: u128,
    pub hot_wallet_ready: Option<bool>,
    pub hot_wallet_balance_refreshed_at_ns: Option<u64>,
    pub hot_wallet_balance_age_ns: Option<u64>,
    pub hot_wallet_balance_max_age_ns: u64,
    pub hot_wallet_balance_is_fresh: bool,
    pub public_open_ready: bool,
    /// Stable, machine-readable reason codes. Empty iff `public_open_ready`.
    pub blocking_reasons: Vec<String>,
}

fn chain_public_launch_status_in_state(
    state: &State,
    chain: rumi_protocol_backend::chains::config::ChainId,
    now_ns: u64,
) -> ChainPublicLaunchStatus {
    use rumi_protocol_backend::chains::config::{
        effective_min_quorum_providers, ChainStatus, DEFAULT_MIN_QUORUM_PROVIDERS,
    };

    let config = state.multi_chain.chain_configs.get(&chain);
    let (rpc_endpoint_count, rpc_endpoint_configuration_bounded) =
        bounded_distinct_rpc_endpoint_count(config);
    let rpc_min_quorum_providers = config
        .map(effective_min_quorum_providers)
        .unwrap_or(DEFAULT_MIN_QUORUM_PROVIDERS);
    let rpc_strict_majority = rpc_endpoint_count / 2 + 1;
    let rpc_effective_agreement_requirement = rpc_min_quorum_providers.max(rpc_strict_majority);
    let rpc_configuration_sufficient = rpc_endpoint_configuration_bounded
        && rpc_endpoint_count >= rpc_effective_agreement_requirement;

    let evm_config = rumi_protocol_backend::chains::evm::evm_chain_config(chain);
    let native_symbol = evm_config.map(|cfg| cfg.native_symbol.to_string());
    let collateral_config =
        rumi_protocol_backend::chains::collateral_config::chain_collateral_config(chain);
    let min_cr_e4 = collateral_config.map(|config| config.min_cr_e4);
    let liquidation_threshold_e4 = collateral_config.map(|config| config.liquidation_threshold_e4);
    let collateral_config_matches_expected = collateral_config
        .map(collateral_config_matches_expected)
        .unwrap_or(false);
    let effective_debt_config = effective_debt_config(state, chain);
    let debt_config_matches_expected = debt_config_matches_expected(state, chain);

    let liquidation_config = state.multi_chain.chain_liquidation_configs.get(&chain);
    let liquidation_config_matches_expected = liquidation_config
        .map(liquidation_config_matches_expected)
        .unwrap_or(false);
    let liquidation_config_digest = liquidation_config.map(liquidation_config_digest);
    let max_price_age_ns = liquidation_config.map(|cfg| cfg.max_price_age_ns);
    let price = native_symbol
        .as_deref()
        .and_then(|symbol| state.multi_chain.get_manual_price(chain, symbol));
    let collateral_price_e8 = price.map(|(value, _)| value);
    let collateral_price_set_at_ns = price.map(|(_, set_at)| set_at);
    let collateral_price_age_ns = collateral_price_set_at_ns
        .filter(|set_at| *set_at > 0)
        .map(|set_at| now_ns.saturating_sub(set_at));
    let collateral_price_is_fresh = matches!(
        (collateral_price_e8, collateral_price_set_at_ns, max_price_age_ns),
        (Some(price), Some(set_at), Some(max_age))
            if price > 0
                && set_at > 0
                && max_age > 0
                && now_ns.saturating_sub(set_at) <= max_age
    );
    let chain_supply_e8s = state
        .multi_chain
        .chain_supplies
        .get(&chain)
        .copied()
        .unwrap_or(0);
    let chain_reserve_backing_e8s = state
        .multi_chain
        .reserve_backing_e8s
        .get(&chain)
        .copied()
        .unwrap_or(0);
    let chain_pending_burn_e8s = state
        .multi_chain
        .pending_chain_burn_e8s
        .get(&chain)
        .copied()
        .unwrap_or(0);
    let bad_debt_e8s = state
        .multi_chain
        .chain_bad_debt_e8s
        .get(&chain)
        .copied()
        .unwrap_or(0);
    let bad_debt_threshold_e8s = state
        .multi_chain
        .chain_bad_debt_circuit_threshold_e8s
        .get(&chain)
        .copied();
    let bad_debt_circuit_tripped = state.multi_chain.chain_bad_debt_circuit_tripped(chain);
    let hot_wallet_balance_e18 = state
        .multi_chain
        .hot_wallet_balance_e18
        .get(&chain)
        .copied();
    let hot_wallet_ready =
        hot_wallet_balance_e18.map(rumi_protocol_backend::chains::evm::hardening::hot_wallet_ok);
    let hot_wallet_balance_refreshed_at_ns = state
        .multi_chain
        .hot_wallet_balance_refreshed_at_ns
        .get(&chain)
        .copied();
    let hot_wallet_balance_age_ns = hot_wallet_balance_refreshed_at_ns
        .filter(|timestamp| *timestamp > 0)
        .map(|timestamp| now_ns.saturating_sub(timestamp));
    let hot_wallet_balance_is_fresh = hot_wallet_balance_is_fresh(state, chain, now_ns);

    let configured = config.is_some();
    let registered = matches!(config.map(|cfg| cfg.status), Some(ChainStatus::Registered));
    let liquidation_configured = liquidation_config.is_some();
    let liquidation_enabled = liquidation_config.map(|cfg| cfg.enabled).unwrap_or(false);
    let invariant_halted = state.multi_chain.invariant_halted;
    let reorg_halted = state
        .multi_chain
        .reorg_halted
        .get(&chain)
        .copied()
        .unwrap_or(false);
    let burn_cursor = state
        .multi_chain
        .last_observed_block
        .get(&chain)
        .copied()
        .unwrap_or(0);
    let bound_icusd_contract = state.multi_chain.chain_contracts.get(&chain).cloned();
    let icusd_contract_matches_expected = bound_icusd_contract
        .as_deref()
        .map(|contract| contract.eq_ignore_ascii_case(CONFLUX_MAINNET_PUBLIC_ICUSD_CONTRACT))
        .unwrap_or(false);
    let effective_evm_rpc_principal =
        rumi_protocol_backend::chains::evm::evm_rpc::evm_rpc_principal_in_state(state);
    let evm_rpc_principal_matches_expected =
        effective_evm_rpc_principal == expected_evm_rpc_principal();
    let chains_ecdsa_key_name = state.chains_ecdsa_key_name.clone();
    let chains_ecdsa_key_matches_expected =
        chains_ecdsa_key_name == CONFLUX_MAINNET_EXPECTED_ECDSA_KEY_NAME;
    let blocking_reasons: Vec<String> = conflux_mainnet_public_risk_blockers(state, chain, now_ns)
        .into_iter()
        .map(str::to_string)
        .collect();

    ChainPublicLaunchStatus {
        chain_id: chain,
        configured,
        status: config.map(|cfg| cfg.status),
        registered,
        native_symbol,
        bound_icusd_contract,
        icusd_contract_matches_expected,
        effective_evm_rpc_principal,
        evm_rpc_principal_matches_expected,
        chains_ecdsa_key_name,
        chains_ecdsa_key_matches_expected,
        rpc_endpoint_count,
        rpc_min_quorum_providers,
        rpc_effective_agreement_requirement,
        rpc_configuration_sufficient,
        finality_depth: config.map(|config| config.finality_depth),
        min_cr_e4,
        liquidation_threshold_e4,
        collateral_config_matches_expected,
        effective_debt_config,
        debt_config_matches_expected,
        chain_supply_e8s,
        chain_reserve_backing_e8s,
        chain_pending_burn_e8s,
        liquidation_configured,
        liquidation_enabled,
        liquidation_config_matches_expected,
        liquidation_config_digest,
        expected_liquidation_config_digest: expected_liquidation_config_digest(),
        max_price_age_ns,
        collateral_price_e8,
        collateral_price_set_at_ns,
        collateral_price_age_ns,
        collateral_price_is_fresh,
        protocol_mode: state.mode,
        protocol_frozen: state.frozen,
        invariant_halted,
        reorg_halted,
        bad_debt_e8s,
        bad_debt_threshold_e8s,
        bad_debt_circuit_tripped,
        bad_debt_tripped_at_ns: state
            .multi_chain
            .chain_bad_debt_circuit_tripped_at_ns
            .get(&chain)
            .copied(),
        burn_cursor,
        hot_wallet_balance_e18,
        hot_wallet_min_balance_e18:
            rumi_protocol_backend::chains::evm::hardening::HOT_WALLET_MIN_E18,
        hot_wallet_ready,
        hot_wallet_balance_refreshed_at_ns,
        hot_wallet_balance_age_ns,
        hot_wallet_balance_max_age_ns: HOT_WALLET_BALANCE_MAX_AGE_NS,
        hot_wallet_balance_is_fresh,
        public_open_ready: blocking_reasons.is_empty(),
        blocking_reasons,
    }
}

/// Consolidated, anonymous-safe public launch/readiness status. This is a
/// synchronous projection over current canister state and performs no outcalls.
#[candid_method(query)]
#[query]
fn get_chain_public_launch_status(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> ChainPublicLaunchStatus {
    let now_ns = ic_cdk::api::time();
    read_state(|state| chain_public_launch_status_in_state(state, chain, now_ns))
}

/// Result of a bounded developer-triggered settlement gas-balance refresh.
#[derive(candid::CandidType, serde::Deserialize, Clone, Debug)]
pub struct ChainHotWalletBalanceRefresh {
    pub chain_id: rumi_protocol_backend::chains::config::ChainId,
    pub balance_e18: u128,
    pub refreshed_at_ns: u64,
}

/// Refresh the cached settlement hot-wallet balance without requiring an
/// active settlement op. This is deliberately allowed while a known EVM chain
/// is Disabled so launch preflight can prove gas solvency before the separately
/// authorized enable. Only a successful RPC read updates balance+timestamp.
#[candid_method(update)]
#[update]
async fn refresh_chain_hot_wallet_balance(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Result<ChainHotWalletBalanceRefresh, ProtocolError> {
    let caller = ic_cdk::caller();
    let allowed = read_state(|state| {
        state.developer_principal == caller
            && state.multi_chain.chain_configs.contains_key(&chain)
            && rumi_protocol_backend::chains::evm::evm_chain_config(chain).is_some()
    });
    if !allowed {
        return Err(ProtocolError::ChainAdmin(
            "not developer or unknown EVM chain".into(),
        ));
    }
    let balance_e18 =
        rumi_protocol_backend::chains::evm::deposit_watch::refresh_hot_wallet_balance(chain)
            .await
            .map_err(|error| {
                ProtocolError::TemporarilyUnavailable(format!("hot-wallet refresh failed: {error}"))
            })?;
    let refreshed_at_ns = read_state(|state| {
        state
            .multi_chain
            .hot_wallet_balance_refreshed_at_ns
            .get(&chain)
            .copied()
            .unwrap_or(0)
    });
    Ok(ChainHotWalletBalanceRefresh {
        chain_id: chain,
        balance_e18,
        refreshed_at_ns,
    })
}

fn expected_evm_nonce_in_state(
    state: &State,
    chain: rumi_protocol_backend::chains::config::ChainId,
    owner: &str,
) -> Result<u64, ProtocolError> {
    if rumi_protocol_backend::chains::evm::evm_chain_config(chain).is_none() {
        return Err(ProtocolError::EvmAuth(format!(
            "chain {} is not a supported EVM chain",
            chain.0
        )));
    }
    // Reject before hex decoding so an anonymous caller cannot trigger a second
    // allocation and linear hex parse over an arbitrarily long decoded text
    // value. The canonical parser accepts either 40 hex chars or the same value
    // with a 0x prefix.
    if !matches!(owner.len(), 40 | 42) {
        return Err(ProtocolError::EvmAuth(
            "invalid EVM owner address: expected 20-byte hex address".into(),
        ));
    }
    let synthetic = rumi_protocol_backend::chains::evm::eip712::synthetic_owner(chain, owner)
        .map_err(|error| ProtocolError::EvmAuth(format!("invalid EVM owner address: {error}")))?;
    Ok(state.multi_chain.expected_evm_nonce(&synthetic))
}

/// Return the exact next EIP-712 typed-intent nonce for `(chain, owner)`.
/// Read-only and anonymous-safe: the nonce is public replay-protection state,
/// while malformed addresses and non-EVM chains fail explicitly.
#[candid_method(query)]
#[query]
fn get_expected_evm_nonce(
    chain: rumi_protocol_backend::chains::config::ChainId,
    owner: String,
) -> Result<u64, ProtocolError> {
    read_state(|state| expected_evm_nonce_in_state(state, chain, &owner))
}

#[cfg(test)]
mod chain_public_launch_status_tests {
    use super::{
        chain_public_launch_status_in_state, conflux_mainnet_public_risk_blockers,
        enforce_conflux_mainnet_public_risk_gate, enforce_evm_withdraw_public_risk_gate,
        expected_evm_nonce_in_state, ChainPublicLaunchStatus, Mode, ProtocolError, State,
    };
    use candid::Principal;
    use rumi_protocol_backend::chains::collateral_config::{
        chain_collateral_config, ChainDebtConfigV1,
    };
    use rumi_protocol_backend::chains::config::{ChainConfigV3, ChainId, ChainStatus, GasStrategy};
    use rumi_protocol_backend::chains::evm::eip712::synthetic_owner;
    use rumi_protocol_backend::chains::evm::evm_rpc::default_evm_rpc_principal;
    use rumi_protocol_backend::chains::evm::hardening::HOT_WALLET_MIN_E18;
    use rumi_protocol_backend::chains::evm::public_readiness::{
        collateral_config_matches_expected, expected_liquidation_config,
        CONFLUX_MAINNET_BAD_DEBT_CIRCUIT_THRESHOLD_E8S, HOT_WALLET_BALANCE_MAX_AGE_NS,
    };
    use rumi_protocol_backend::chains::liquidation_config::ChainLiquidationConfigV1;
    use rumi_protocol_backend::chains::monad::chain_vault::{ChainVaultStatus, ChainVaultV1};

    const CFX: ChainId = ChainId(1030);
    const OWNER: &str = "0x7f3c739b61ba95c43f22a0c50714ca9d6af05d0f";

    fn ready_state() -> State {
        let mut state = State::default();
        state.chains_ecdsa_key_name = "key_1".into();
        state.mode = Mode::GeneralAvailability;
        state.multi_chain.chain_configs.insert(
            CFX,
            ChainConfigV3 {
                chain_id: CFX,
                display_name: "ConfluxESpaceMainnet".into(),
                rpc_endpoints: vec![
                    "https://provider-a.invalid".into(),
                    "https://provider-b.invalid".into(),
                    "https://provider-c.invalid".into(),
                ],
                finality_depth: 400,
                gas_strategy: GasStrategy::EvmEip1559 {
                    max_priority_fee_gwei: 1,
                    max_fee_gwei_ceiling: 200,
                },
                chain_native_decimals: 18,
                registered_at_ns: 1,
                status: ChainStatus::Registered,
                burn_watch_poll_enabled: false,
                min_quorum_providers: Some(2),
            },
        );
        state.multi_chain.chain_supplies.insert(CFX, 0);
        state
            .multi_chain
            .chain_contracts
            .insert(CFX, "0x8ddb0a13b26ed28912e4b8cca99bc3e8c66df7ff".into());
        state
            .multi_chain
            .chain_liquidation_configs
            .insert(CFX, expected_liquidation_config());
        state
            .multi_chain
            .set_manual_price(CFX, "CFX".into(), 8_000_000, 1_000);
        state
            .multi_chain
            .chain_bad_debt_circuit_threshold_e8s
            .insert(CFX, CONFLUX_MAINNET_BAD_DEBT_CIRCUIT_THRESHOLD_E8S);
        state
            .multi_chain
            .hot_wallet_balance_e18
            .insert(CFX, HOT_WALLET_MIN_E18);
        state
            .multi_chain
            .hot_wallet_balance_refreshed_at_ns
            .insert(CFX, 1_000);
        state.multi_chain.last_observed_block.insert(CFX, 1);
        state
    }

    fn assert_blocked(status: &ChainPublicLaunchStatus, reason: &str) {
        assert!(!status.public_open_ready);
        assert!(
            status
                .blocking_reasons
                .iter()
                .any(|actual| actual == reason),
            "missing {reason:?} in {:?}",
            status.blocking_reasons
        );
    }

    fn assert_reason(state: &State, now_ns: u64, reason: &str) {
        let blockers = conflux_mainnet_public_risk_blockers(state, CFX, now_ns);
        assert!(
            blockers.contains(&reason),
            "missing {reason:?} in {blockers:?}"
        );
    }

    #[test]
    fn readiness_is_true_only_for_complete_fresh_clear_configuration() {
        let status = chain_public_launch_status_in_state(&ready_state(), CFX, 1_500);
        assert!(status.public_open_ready, "{:?}", status.blocking_reasons);
        assert!(status.blocking_reasons.is_empty());
        assert_eq!(status.rpc_endpoint_count, 3);
        assert_eq!(status.rpc_min_quorum_providers, 2);
        assert_eq!(status.rpc_effective_agreement_requirement, 2);
        assert!(status.rpc_configuration_sufficient);
        assert_eq!(status.min_cr_e4, Some(15_000));
        assert_eq!(status.liquidation_threshold_e4, Some(13_300));
        assert_eq!(status.collateral_price_age_ns, Some(500));
        assert!(status.collateral_price_is_fresh);
        assert_eq!(status.hot_wallet_ready, Some(true));
        assert_eq!(status.finality_depth, Some(400));
        assert_eq!(status.burn_cursor, 1);
        assert!(status.icusd_contract_matches_expected);
        assert_eq!(
            status.effective_evm_rpc_principal,
            default_evm_rpc_principal()
        );
        assert!(status.evm_rpc_principal_matches_expected);
        assert_eq!(status.chains_ecdsa_key_name, "key_1");
        assert!(status.chains_ecdsa_key_matches_expected);
        assert!(status.debt_config_matches_expected);
        assert!(status.collateral_config_matches_expected);
        assert!(status.liquidation_config_matches_expected);
        assert_eq!(
            status.liquidation_config_digest.as_deref(),
            Some(status.expected_liquidation_config_digest.as_str())
        );
        assert_eq!(
            status.expected_liquidation_config_digest,
            "f8e0e56193bf3f2472ca8645dfee29956644cd01a0d2c06970b348328930b29c"
        );
        assert!(status.hot_wallet_balance_is_fresh);
        assert_eq!(status.hot_wallet_balance_age_ns, Some(500));
        assert_eq!(
            status.bad_debt_threshold_e8s,
            Some(CONFLUX_MAINNET_BAD_DEBT_CIRCUIT_THRESHOLD_E8S)
        );
    }

    #[test]
    fn readiness_fails_closed_for_unknown_chain() {
        let status = chain_public_launch_status_in_state(&State::default(), ChainId(999), 1_500);
        assert_eq!(
            status.blocking_reasons,
            vec!["not_conflux_mainnet_public_chain"]
        );
        assert_eq!(status.min_cr_e4, None);
        assert_eq!(status.liquidation_threshold_e4, None);
    }

    #[test]
    fn readiness_reports_each_runtime_safety_failure() {
        let mut state = ready_state();
        state.evm_rpc_principal_override = Some(Principal::from_slice(&[9; 29]));
        assert_reason(&state, 1_500, "evm_rpc_principal_mismatch");
        let status = chain_public_launch_status_in_state(&state, CFX, 1_500);
        assert!(!status.evm_rpc_principal_matches_expected);

        let mut state = ready_state();
        state.chains_ecdsa_key_name = "test_key_1".into();
        assert_reason(&state, 1_500, "chains_ecdsa_key_mismatch");
        let status = chain_public_launch_status_in_state(&state, CFX, 1_500);
        assert!(!status.chains_ecdsa_key_matches_expected);

        let mut state = ready_state();
        state
            .multi_chain
            .chain_configs
            .get_mut(&CFX)
            .unwrap()
            .status = ChainStatus::Disabled;
        state.multi_chain.reorg_halted.insert(CFX, true);
        state.multi_chain.invariant_halted = true;
        state
            .multi_chain
            .chain_bad_debt_circuit_tripped_at_ns
            .insert(CFX, 1_250);
        state.multi_chain.hot_wallet_balance_e18.insert(CFX, 1);
        state
            .multi_chain
            .set_manual_price(CFX, "CFX".into(), 8_000_000, 1);

        let status = chain_public_launch_status_in_state(&state, CFX, 1_800_000_001_001);
        for reason in [
            "chain_disabled",
            "collateral_price_stale",
            "supply_invariant_halted",
            "reorg_halted",
            "bad_debt_circuit_tripped",
            "hot_wallet_balance_low",
        ] {
            assert_blocked(&status, reason);
        }
    }

    #[test]
    fn readiness_requires_proven_gas_and_the_exact_bad_debt_breaker_threshold() {
        let mut state = ready_state();
        state.multi_chain.hot_wallet_balance_e18.remove(&CFX);
        state
            .multi_chain
            .chain_bad_debt_circuit_threshold_e8s
            .remove(&CFX);
        let status = chain_public_launch_status_in_state(&state, CFX, 1_500);
        assert_blocked(&status, "hot_wallet_balance_unknown");
        assert_blocked(&status, "bad_debt_circuit_not_configured");

        // Setter validation rejects zero, but a status projection must remain
        // fail-closed even against corrupt or hand-restored state.
        state
            .multi_chain
            .chain_bad_debt_circuit_threshold_e8s
            .insert(CFX, 0);
        let status = chain_public_launch_status_in_state(&state, CFX, 1_500);
        assert_blocked(&status, "bad_debt_circuit_not_configured");

        for threshold in [
            CONFLUX_MAINNET_BAD_DEBT_CIRCUIT_THRESHOLD_E8S - 1,
            CONFLUX_MAINNET_BAD_DEBT_CIRCUIT_THRESHOLD_E8S + 1,
        ] {
            state
                .multi_chain
                .chain_bad_debt_circuit_threshold_e8s
                .insert(CFX, threshold);
            let status = chain_public_launch_status_in_state(&state, CFX, 1_500);
            assert_blocked(&status, "bad_debt_circuit_threshold_mismatch");
            let error = enforce_conflux_mainnet_public_risk_gate(&state, CFX, 1_500)
                .expect_err("mismatched bad-debt threshold must fail the gate");
            assert!(matches!(error, ProtocolError::EvmAuth(_)));
        }

        state
            .multi_chain
            .chain_bad_debt_circuit_threshold_e8s
            .insert(CFX, CONFLUX_MAINNET_BAD_DEBT_CIRCUIT_THRESHOLD_E8S);
        let status = chain_public_launch_status_in_state(&state, CFX, 1_500);
        assert!(!status
            .blocking_reasons
            .iter()
            .any(|reason| reason.starts_with("bad_debt_circuit_")));
    }

    #[test]
    fn readiness_requires_fresh_hot_wallet_proof() {
        let mut state = ready_state();
        // The fresh key-change path clears both maps. Readiness must not retain
        // a false-green result until the current key/address is refreshed.
        state.multi_chain.hot_wallet_balance_e18.remove(&CFX);
        state
            .multi_chain
            .hot_wallet_balance_refreshed_at_ns
            .remove(&CFX);
        assert_reason(&state, 1_500, "hot_wallet_balance_unknown");
        assert_reason(&state, 1_500, "hot_wallet_balance_timestamp_unknown");

        state
            .multi_chain
            .hot_wallet_balance_e18
            .insert(CFX, HOT_WALLET_MIN_E18);
        state
            .multi_chain
            .hot_wallet_balance_refreshed_at_ns
            .insert(CFX, 1);
        assert_reason(
            &state,
            HOT_WALLET_BALANCE_MAX_AGE_NS + 2,
            "hot_wallet_balance_stale",
        );
    }

    #[test]
    fn effective_rpc_agreement_is_floor_or_strict_majority_whichever_is_larger() {
        let mut state = ready_state();
        state
            .multi_chain
            .chain_configs
            .get_mut(&CFX)
            .unwrap()
            .rpc_endpoints
            .push("https://provider-d.invalid".into());
        let status = chain_public_launch_status_in_state(&state, CFX, 1_500);
        assert_eq!(status.rpc_endpoint_count, 4);
        assert_eq!(status.rpc_min_quorum_providers, 2);
        assert_eq!(status.rpc_effective_agreement_requirement, 3);
        assert!(status.rpc_configuration_sufficient);
    }

    #[test]
    fn authoritative_gate_covers_every_configuration_failure_without_scans() {
        let mut state = ready_state();
        state
            .multi_chain
            .chain_configs
            .get_mut(&CFX)
            .unwrap()
            .status = ChainStatus::Disabled;
        assert_reason(&state, 1_500, "chain_disabled");

        let mut state = ready_state();
        state
            .multi_chain
            .chain_configs
            .get_mut(&CFX)
            .unwrap()
            .chain_native_decimals = 17;
        assert_reason(&state, 1_500, "conflux_mainnet_config_mismatch");

        let mut state = ready_state();
        state.multi_chain.chain_contracts.remove(&CFX);
        assert_reason(&state, 1_500, "icusd_contract_not_bound");
        state
            .multi_chain
            .chain_contracts
            .insert(CFX, "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into());
        assert_reason(&state, 1_500, "icusd_contract_mismatch");

        let mut state = ready_state();
        state
            .multi_chain
            .chain_configs
            .get_mut(&CFX)
            .unwrap()
            .rpc_endpoints = vec!["https://same.invalid".into(), "https://same.invalid".into()];
        assert_reason(&state, 1_500, "rpc_distinct_endpoints_insufficient");

        let mut state = ready_state();
        let config = state.multi_chain.chain_configs.get_mut(&CFX).unwrap();
        config.rpc_endpoints.truncate(2);
        config.min_quorum_providers = Some(3);
        assert_reason(&state, 1_500, "rpc_agreement_unsatisfiable");

        let mut state = ready_state();
        state
            .multi_chain
            .chain_configs
            .get_mut(&CFX)
            .unwrap()
            .rpc_endpoints = (0..17)
            .map(|index| format!("https://provider-{index}.invalid"))
            .collect();
        assert_reason(&state, 1_500, "rpc_endpoint_configuration_too_large");

        let mut state = ready_state();
        state
            .multi_chain
            .chain_configs
            .get_mut(&CFX)
            .unwrap()
            .finality_depth = 399;
        assert_reason(&state, 1_500, "finality_depth_mismatch");

        let mut state = ready_state();
        state.multi_chain.chain_debt_configs.insert(
            CFX,
            ChainDebtConfigV1 {
                min_vault_debt_e8s: 9_999_999,
                debt_ceiling_e8s: Some(50_000_000_000),
            },
        );
        assert_reason(&state, 1_500, "debt_config_mismatch");
        state.multi_chain.chain_debt_configs.insert(
            CFX,
            ChainDebtConfigV1 {
                min_vault_debt_e8s: 10_000_000,
                debt_ceiling_e8s: None,
            },
        );
        assert_reason(&state, 1_500, "debt_config_mismatch");

        let mut state = ready_state();
        state.multi_chain.chain_liquidation_configs.remove(&CFX);
        assert_reason(&state, 1_500, "liquidation_config_missing");
        let mut state = ready_state();
        state
            .multi_chain
            .chain_liquidation_configs
            .get_mut(&CFX)
            .unwrap()
            .enabled = false;
        assert_reason(&state, 1_500, "liquidation_disabled");

        let route_mutations: [fn(&mut ChainLiquidationConfigV1); 7] = [
            |cfg| cfg.router = "0x0000000000000000000000000000000000000001".into(),
            |cfg| cfg.factory = "0x0000000000000000000000000000000000000002".into(),
            |cfg| cfg.pair = "0x0000000000000000000000000000000000000003".into(),
            |cfg| cfg.collateral_token = "0x0000000000000000000000000000000000000004".into(),
            |cfg| cfg.settle_stable_token = "0x0000000000000000000000000000000000000005".into(),
            // The pre-launch production row used a $2,000 ceiling. A backend
            // carrying the tightened $1,800 invariant must reject that row
            // until the live config is updated, so the transition fails closed.
            |cfg| cfg.max_swap_value_e8s = 200_000_000_000,
            |cfg| cfg.max_price_age_ns = 1,
        ];
        for mutate in route_mutations {
            let mut state = ready_state();
            mutate(
                state
                    .multi_chain
                    .chain_liquidation_configs
                    .get_mut(&CFX)
                    .unwrap(),
            );
            assert_reason(&state, 1_500, "liquidation_config_mismatch");
        }

        let mut collateral = chain_collateral_config(CFX).unwrap();
        assert!(collateral_config_matches_expected(collateral));
        collateral.liquidation_penalty_bps = 1_199;
        assert!(!collateral_config_matches_expected(collateral));

        let error = enforce_conflux_mainnet_public_risk_gate(&state, CFX, 1_500)
            .expect_err("disabled liquidation must fail the authoritative gate");
        assert!(matches!(error, ProtocolError::EvmAuth(_)));
    }

    #[test]
    fn authoritative_gate_covers_every_runtime_failure_and_classifies_it_temporary() {
        let mut state = ready_state();
        state.multi_chain.manual_prices.remove(&(CFX, "CFX".into()));
        assert_reason(&state, 1_500, "collateral_price_missing");

        let mut state = ready_state();
        state
            .multi_chain
            .set_manual_price(CFX, "CFX".into(), 0, 1_000);
        assert_reason(&state, 1_500, "collateral_price_zero");

        let mut state = ready_state();
        state
            .multi_chain
            .set_manual_price(CFX, "CFX".into(), 8_000_000, 0);
        assert_reason(&state, 1_500, "collateral_price_timestamp_missing");

        let mut state = ready_state();
        state
            .multi_chain
            .chain_liquidation_configs
            .get_mut(&CFX)
            .unwrap()
            .max_price_age_ns = 0;
        assert_reason(&state, 1_500, "price_freshness_limit_missing");

        let mut state = ready_state();
        assert_reason(&state, 1_800_000_001_001, "collateral_price_stale");
        state.mode = Mode::Recovery;
        assert_reason(&state, 1_500, "protocol_mode_not_general_availability");
        state.mode = Mode::GeneralAvailability;
        state.frozen = true;
        assert_reason(&state, 1_500, "protocol_frozen");
        state.frozen = false;
        state.multi_chain.invariant_halted = true;
        assert_reason(&state, 1_500, "supply_invariant_halted");
        state.multi_chain.invariant_halted = false;
        state.multi_chain.reorg_halted.insert(CFX, true);
        assert_reason(&state, 1_500, "reorg_halted");

        let mut state = ready_state();
        state
            .multi_chain
            .chain_bad_debt_circuit_threshold_e8s
            .remove(&CFX);
        assert_reason(&state, 1_500, "bad_debt_circuit_not_configured");

        let mut state = ready_state();
        state
            .multi_chain
            .chain_bad_debt_circuit_tripped_at_ns
            .insert(CFX, 1);
        assert_reason(&state, 1_500, "bad_debt_circuit_tripped");

        let mut state = ready_state();
        state.multi_chain.last_observed_block.remove(&CFX);
        assert_reason(&state, 1_500, "burn_cursor_unseeded");

        let mut state = ready_state();
        state.multi_chain.hot_wallet_balance_e18.remove(&CFX);
        assert_reason(&state, 1_500, "hot_wallet_balance_unknown");

        let mut state = ready_state();
        state.multi_chain.hot_wallet_balance_e18.insert(CFX, 1);
        assert_reason(&state, 1_500, "hot_wallet_balance_low");
        let error = enforce_conflux_mainnet_public_risk_gate(&state, CFX, 1_500)
            .expect_err("runtime gas failure must fail the authoritative gate");
        assert!(matches!(error, ProtocolError::TemporarilyUnavailable(_)));
    }

    #[test]
    fn authoritative_conflux_gate_does_not_apply_to_other_chains() {
        assert!(
            enforce_conflux_mainnet_public_risk_gate(&State::default(), ChainId(71), 0).is_ok()
        );
        assert!(
            enforce_conflux_mainnet_public_risk_gate(&State::default(), ChainId(10_143), 0).is_ok()
        );
    }

    #[test]
    fn signed_withdraw_gate_blocks_debt_bearing_risk_but_preserves_debt_free_exit() {
        let mut state = ready_state();
        state
            .multi_chain
            .chain_configs
            .get_mut(&CFX)
            .unwrap()
            .status = ChainStatus::Disabled;
        state.multi_chain.chain_vaults.insert(
            7,
            ChainVaultV1 {
                vault_id: 7,
                owner: Principal::anonymous(),
                collateral_chain: CFX,
                custody_address: "0x0000000000000000000000000000000000000007".into(),
                collateral_amount_native: 5_000_000_000_000_000_000,
                debt_e8s: 10_000_000,
                mint_recipient: OWNER.into(),
                pending_mint_e8s: 0,
                status: ChainVaultStatus::Open,
                opened_at_ns: 1,
                owner_evm: Some(OWNER.into()),
                last_interest_accrual_ns: 1,
                pending_interest_mint_e8s: 0,
                pending_liquidation: None,
            },
        );
        let error = enforce_evm_withdraw_public_risk_gate(&state, 7, CFX, 1_500)
            .expect_err("debt-bearing withdrawal must honor Disabled");
        assert!(matches!(error, ProtocolError::EvmAuth(_)));

        state.multi_chain.chain_vaults.get_mut(&7).unwrap().debt_e8s = 0;
        assert!(enforce_evm_withdraw_public_risk_gate(&state, 7, CFX, 1_500).is_ok());
    }

    #[test]
    fn expected_nonce_is_exact_per_chain_owner_and_rejects_malformed_inputs() {
        let mut state = ready_state();
        let owner = synthetic_owner(CFX, OWNER).unwrap();
        state.multi_chain.evm_owner_nonces.insert(owner, 7);

        assert_eq!(expected_evm_nonce_in_state(&state, CFX, OWNER).unwrap(), 7);
        assert!(expected_evm_nonce_in_state(&state, CFX, "not-an-address").is_err());
        assert!(expected_evm_nonce_in_state(&state, CFX, &"a".repeat(1_000_000)).is_err());
        assert!(expected_evm_nonce_in_state(&state, ChainId(999), OWNER).is_err());
    }
}

#[cfg(test)]
mod chain_vault_page_tests {
    use super::{list_chain_vaults_page_in_state, State, MAX_CHAIN_VAULT_PAGE_SCAN};
    use candid::Principal;
    use rumi_protocol_backend::chains::config::ChainId;
    use rumi_protocol_backend::chains::monad::chain_vault::{ChainVaultStatus, ChainVaultV1};
    use std::collections::BTreeSet;

    const TARGET: ChainId = ChainId(1030);
    const OTHER: ChainId = ChainId(71);

    fn vault(vault_id: u64, chain: ChainId) -> ChainVaultV1 {
        ChainVaultV1 {
            vault_id,
            owner: Principal::anonymous(),
            collateral_chain: chain,
            custody_address: format!("0x{vault_id:040x}"),
            collateral_amount_native: 5_000_000_000_000_000_000,
            debt_e8s: 0,
            mint_recipient: "0x1111111111111111111111111111111111111111".into(),
            pending_mint_e8s: 10_000_000,
            status: ChainVaultStatus::AwaitingDeposit,
            opened_at_ns: vault_id,
            owner_evm: None,
            last_interest_accrual_ns: 0,
            pending_interest_mint_e8s: 0,
            pending_liquidation: None,
        }
    }

    fn populated_state(count: u64) -> State {
        let mut state = State::default();
        for vault_id in 1..=count {
            let chain = if vault_id % 7 == 0 { TARGET } else { OTHER };
            state
                .multi_chain
                .chain_vaults
                .insert(vault_id, vault(vault_id, chain));
        }
        state
    }

    #[test]
    fn cursor_pages_reach_matches_beyond_500_without_duplicates_or_gaps() {
        let state = populated_state(1_205);
        let expected: Vec<u64> = state
            .multi_chain
            .chain_vaults
            .values()
            .filter(|vault| vault.collateral_chain == TARGET)
            .map(|vault| vault.vault_id)
            .collect();
        assert!(expected.iter().any(|vault_id| *vault_id > 500));

        let mut cursor = None;
        let mut actual = Vec::new();
        let mut prior_cursor = None;
        loop {
            let page = list_chain_vaults_page_in_state(&state, TARGET, cursor, 137);
            assert!(page.scanned_count <= 137);
            actual.extend(page.vaults.into_iter().map(|vault| vault.vault_id));
            if page.done {
                assert_eq!(page.next_start_after, None);
                break;
            }
            let next = page.next_start_after.expect("non-terminal page cursor");
            if let Some(previous) = prior_cursor {
                assert!(next > previous, "cursor must advance monotonically");
            }
            prior_cursor = Some(next);
            cursor = Some(next);
        }

        assert_eq!(actual, expected);
        assert_eq!(
            actual.iter().copied().collect::<BTreeSet<_>>().len(),
            actual.len()
        );
    }

    #[test]
    fn cursor_page_clamps_work_and_reports_terminal_cursor() {
        let state = populated_state(700);
        let first = list_chain_vaults_page_in_state(&state, TARGET, None, u16::MAX);
        assert_eq!(first.scanned_count, MAX_CHAIN_VAULT_PAGE_SCAN);
        assert_eq!(first.next_start_after, Some(500));
        assert!(!first.done);
        assert!(first
            .vaults
            .iter()
            .all(|vault| vault.collateral_chain == TARGET));

        let terminal = list_chain_vaults_page_in_state(&state, TARGET, Some(700), 500);
        assert_eq!(terminal.scanned_count, 0);
        assert!(terminal.vaults.is_empty());
        assert!(terminal.done);
        assert_eq!(terminal.next_start_after, None);

        // A zero caller limit still makes exactly one row of progress, avoiding
        // a cursor that can never advance.
        let one = list_chain_vaults_page_in_state(&state, TARGET, None, 0);
        assert_eq!(one.scanned_count, 1);
        assert_eq!(one.next_start_after, Some(1));
    }
}

/// Record the deployed `IcUSD.sol` (or equivalent) contract address for a chain.
/// Developer-gated.
#[candid_method(update)]
#[update]
fn set_chain_contract(
    chain: rumi_protocol_backend::chains::config::ChainId,
    address: String,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    // Fail-fast on a malformed contract address: an unvalidated value flows into
    // the mint calldata's `to` (`tx::abi_word_address`) and panics deep on the
    // settlement worker path, after the re-entrancy guard + awaits, permanently
    // blocking the chain's worker. A deploy-time typo is enough.
    //
    // Chain-aware: Solana's SPL mint is a base58 32-byte address, not an EVM
    // 0x-hex one. Validate it with the Solana base58 check; every other chain
    // (Monad + any EVM chain) keeps the original EVM validation unchanged.
    if chain == rumi_protocol_backend::chains::solana::config::SOLANA_CHAIN_ID {
        if !rumi_protocol_backend::chains::solana::ted25519::is_valid_solana_address(&address) {
            return Err(ProtocolError::ChainAdmin(format!(
                "invalid Solana address: {address}"
            )));
        }
    } else if !rumi_protocol_backend::chains::monad::tecdsa::is_valid_evm_address(&address) {
        return Err(ProtocolError::ChainAdmin(format!(
            "invalid EVM address: {address}"
        )));
    }
    mutate_state(|s| {
        s.multi_chain.chain_contracts.insert(chain, address.clone());
    });
    log!(
        INFO,
        "[set_chain_contract] chain={:?} address={}",
        chain,
        address
    );
    Ok(())
}

fn validate_chain_liquidation_config_inputs(
    chain: rumi_protocol_backend::chains::config::ChainId,
    config: &rumi_protocol_backend::chains::liquidation_config::ChainLiquidationConfigV1,
) -> Result<(), ProtocolError> {
    read_state(|state| validate_chain_liquidation_config_inputs_in_state(state, chain, config))
}

fn validate_chain_liquidation_config_inputs_in_state(
    state: &State,
    chain: rumi_protocol_backend::chains::config::ChainId,
    config: &rumi_protocol_backend::chains::liquidation_config::ChainLiquidationConfigV1,
) -> Result<(), ProtocolError> {
    config
        .validate()
        .map_err(|e| ProtocolError::ChainAdmin(format!("invalid liquidation config: {e:?}")))?;
    if rumi_protocol_backend::chains::evm::evm_chain_config(chain).is_none() {
        return Err(ProtocolError::ChainAdmin(format!(
            "chain {} is not a known EVM chain",
            chain.0
        )));
    }
    let chain_status = state
        .multi_chain
        .chain_configs
        .get(&chain)
        .map(|c| c.status);
    if chain_status.is_none() {
        return Err(ProtocolError::ChainAdmin(format!(
            "unknown chain {}",
            chain.0
        )));
    }
    // Finding #16: the penalty cushion MUST exceed the slippage + oracle-divergence
    // budget, or a swap can structurally deliver less stable than the debt it
    // clears (under-cover). Increment 3 adds the max_dex_oracle_divergence_bps term.
    if config.enabled {
        let penalty_bps =
            rumi_protocol_backend::chains::collateral_config::chain_collateral_config(chain)
                .map(|c| c.liquidation_penalty_bps)
                .ok_or_else(|| {
                    ProtocolError::ChainAdmin(format!("no collateral config for chain {}", chain.0))
                })?;
        let budget_bps = (config.slippage_cap_bps as u64)
            .saturating_add(config.max_dex_oracle_divergence_bps as u64);
        if budget_bps >= penalty_bps {
            return Err(ProtocolError::ChainAdmin(format!(
                "slippage_cap_bps {} + max_dex_oracle_divergence_bps {} must be < liquidation_penalty_bps {} (penalty cushion, finding #16)",
                config.slippage_cap_bps, config.max_dex_oracle_divergence_bps, penalty_bps
            )));
        }
    }
    Ok(())
}

async fn validate_liquidation_factory_pair(
    chain: rumi_protocol_backend::chains::config::ChainId,
    config: &rumi_protocol_backend::chains::liquidation_config::ChainLiquidationConfigV1,
) -> Result<(), ProtocolError> {
    match config.dex {
        rumi_protocol_backend::chains::liquidation_config::DexKind::UniswapV2 => {}
    }
    let (_latest, finalized) =
        rumi_protocol_backend::chains::evm::evm_rpc::fetch_block_numbers(chain)
            .await
            .map_err(|e| {
                ProtocolError::ChainAdmin(format!("factory pair sanity block read failed: {e}"))
            })?;
    let derived_pair = rumi_protocol_backend::chains::evm::evm_rpc::get_factory_pair(
        chain,
        &config.factory,
        &config.collateral_token,
        &config.settle_stable_token,
        finalized,
    )
    .await
    .map_err(|e| ProtocolError::ChainAdmin(format!("factory pair sanity getPair failed: {e}")))?;
    validate_liquidation_factory_pair_match(config, &derived_pair)
}

fn validate_liquidation_factory_pair_match(
    config: &rumi_protocol_backend::chains::liquidation_config::ChainLiquidationConfigV1,
    derived_pair: &str,
) -> Result<(), ProtocolError> {
    let derived_pair =
        rumi_protocol_backend::chains::liquidation_config::canonical_evm_address(derived_pair)
            .map_err(|e| ProtocolError::ChainAdmin(format!("invalid factory pair: {e:?}")))?;
    let pinned_pair =
        rumi_protocol_backend::chains::liquidation_config::canonical_evm_address(&config.pair)
            .map_err(|e| ProtocolError::ChainAdmin(format!("invalid pinned pair: {e:?}")))?;
    if derived_pair != pinned_pair {
        return Err(ProtocolError::ChainAdmin(format!(
            "factory getPair({}, {}) returned {}, expected pinned pair {}",
            config.collateral_token, config.settle_stable_token, derived_pair, pinned_pair
        )));
    }
    Ok(())
}

/// Set (or replace) the per-chain liquidation config (spec 8, Tier B): the DEX
/// wiring + risk knobs the bot path will read. Developer-gated. The config is
/// validated (known EVM chain in Registered or Disabled state, EVM addresses
/// well-formed, penalty cushion safe) before persisting; enabling also checks
/// the UniswapV2 factory-derived pair matches the pinned pair. This permits
/// closed staging without opening a public risk window. A rejected config
/// mutates nothing.
#[candid_method(update)]
#[update]
async fn set_chain_liquidation_config(
    chain: rumi_protocol_backend::chains::config::ChainId,
    config: rumi_protocol_backend::chains::liquidation_config::ChainLiquidationConfigV1,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    validate_chain_liquidation_config_inputs(chain, &config)?;
    if config.enabled {
        validate_liquidation_factory_pair(chain, &config).await?;
        // State may have changed during the RPC await. Re-check all synchronous
        // invariants immediately before mutating.
        validate_chain_liquidation_config_inputs(chain, &config)?;
    }
    mutate_state(|s| {
        s.multi_chain
            .chain_liquidation_configs
            .insert(chain, config.clone());
    });
    log!(
        INFO,
        "[set_chain_liquidation_config] chain={:?} dex={:?} enabled={}",
        chain,
        config.dex,
        config.enabled
    );
    Ok(())
}

/// Return the per-chain liquidation config, or None if unset. Public read-only
/// query (mirrors `get_chain_vault`); the config is operator DEX wiring + risk
/// knobs, no secrets.
#[candid_method(query)]
#[query]
fn get_chain_liquidation_config(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Option<rumi_protocol_backend::chains::liquidation_config::ChainLiquidationConfigV1> {
    read_state(|s| s.multi_chain.chain_liquidation_configs.get(&chain).cloned())
}

fn validate_chain_debt_config(
    chain: rumi_protocol_backend::chains::config::ChainId,
    config: rumi_protocol_backend::chains::collateral_config::ChainDebtConfigV1,
) -> Result<(), ProtocolError> {
    if rumi_protocol_backend::chains::collateral_config::chain_collateral_config(chain).is_none() {
        return Err(ProtocolError::ChainAdmin(format!(
            "no collateral config for chain {}",
            chain.0
        )));
    }
    if let Some(ceiling) = config.debt_ceiling_e8s {
        if ceiling < config.min_vault_debt_e8s {
            return Err(ProtocolError::ChainAdmin(format!(
                "debt_ceiling_e8s {} must be >= min_vault_debt_e8s {}",
                ceiling, config.min_vault_debt_e8s
            )));
        }
    }
    Ok(())
}

/// Persist Tier-B debt knobs for a chain. Missing config means the compile-time
/// defaults from `chain_collateral_config` remain authoritative.
#[candid_method(update)]
#[update]
fn set_chain_debt_config(
    chain: rumi_protocol_backend::chains::config::ChainId,
    config: rumi_protocol_backend::chains::collateral_config::ChainDebtConfigV1,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    validate_chain_debt_config(chain, config)?;
    mutate_state(|s| {
        s.multi_chain.chain_debt_configs.insert(chain, config);
    });
    log!(
        INFO,
        "[set_chain_debt_config] chain={:?} min_vault_debt_e8s={} debt_ceiling_e8s={:?}",
        chain,
        config.min_vault_debt_e8s,
        config.debt_ceiling_e8s
    );
    Ok(())
}

/// Return the explicit Tier-B debt override for `chain`, if one has been set.
#[candid_method(query)]
#[query]
fn get_chain_debt_config(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Option<rumi_protocol_backend::chains::collateral_config::ChainDebtConfigV1> {
    read_state(|s| s.multi_chain.chain_debt_configs.get(&chain).copied())
}

/// Return the debt config actually used by EVM open/borrow: explicit override
/// when present, otherwise the compile-time collateral default.
#[candid_method(query)]
#[query]
fn get_effective_chain_debt_config(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Option<rumi_protocol_backend::chains::collateral_config::ChainDebtConfigV1> {
    let base = rumi_protocol_backend::chains::collateral_config::chain_collateral_config(chain)?;
    Some(read_state(|s| s.multi_chain.chain_debt_configs.get(&chain).copied()).unwrap_or_else(
        || rumi_protocol_backend::chains::collateral_config::ChainDebtConfigV1::from_collateral_config(base),
    ))
}

#[derive(candid::CandidType, serde::Deserialize, Clone, Debug)]
pub struct ChainBadDebtCircuitStatus {
    pub chain_id: rumi_protocol_backend::chains::config::ChainId,
    pub registered: bool,
    pub bad_debt_e8s: u128,
    pub threshold_e8s: Option<u128>,
    pub tripped: bool,
    pub tripped_at_ns: Option<u64>,
}

/// Public read-only status for the per-chain bad-debt circuit. No secrets.
#[candid_method(query)]
#[query]
fn get_chain_bad_debt_circuit_status(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> ChainBadDebtCircuitStatus {
    read_state(|s| ChainBadDebtCircuitStatus {
        chain_id: chain,
        registered: s.multi_chain.chain_configs.contains_key(&chain),
        bad_debt_e8s: s
            .multi_chain
            .chain_bad_debt_e8s
            .get(&chain)
            .copied()
            .unwrap_or(0),
        threshold_e8s: s
            .multi_chain
            .chain_bad_debt_circuit_threshold_e8s
            .get(&chain)
            .copied(),
        tripped: s.multi_chain.chain_bad_debt_circuit_tripped(chain),
        tripped_at_ns: s
            .multi_chain
            .chain_bad_debt_circuit_tripped_at_ns
            .get(&chain)
            .copied(),
    })
}

/// Developer-gated threshold setter. `None` disables the circuit for the chain
/// and clears any existing latch; `Some(0)` is rejected to avoid ambiguous
/// always-trip semantics.
#[candid_method(update)]
#[update]
fn set_chain_bad_debt_circuit_threshold(
    chain: rumi_protocol_backend::chains::config::ChainId,
    threshold_e8s: Option<u128>,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    if !read_state(|s| s.multi_chain.chain_configs.contains_key(&chain)) {
        return Err(ProtocolError::ChainAdmin(format!(
            "chain {} is not registered",
            chain.0
        )));
    }
    let now = ic_cdk::api::time();
    let was_tripped = read_state(|s| s.multi_chain.chain_bad_debt_circuit_tripped(chain));
    mutate_state(|s| {
        s.multi_chain
            .set_chain_bad_debt_circuit_threshold(chain, threshold_e8s, now)
    })
    .map_err(ProtocolError::ChainAdmin)?;
    let status = get_chain_bad_debt_circuit_status(chain);
    rumi_protocol_backend::storage::record_event(
        &rumi_protocol_backend::event::Event::ChainBadDebtCircuitThresholdSet {
            chain_id: chain,
            threshold_e8s,
            timestamp: now,
        },
    );
    if status.tripped && !was_tripped {
        rumi_protocol_backend::storage::record_event(
            &rumi_protocol_backend::event::Event::ChainBadDebtCircuitTripped {
                chain_id: chain,
                bad_debt_e8s: status.bad_debt_e8s,
                total_bad_debt_e8s: status.bad_debt_e8s,
                threshold_e8s: status.threshold_e8s.unwrap_or(0),
                timestamp: now,
            },
        );
    }
    log!(
        INFO,
        "[set_chain_bad_debt_circuit_threshold] chain={:?} threshold={:?} tripped={}",
        chain,
        threshold_e8s,
        status.tripped
    );
    Ok(())
}

/// Developer-gated manual clear for the bad-debt circuit. Cumulative bad-debt
/// accounting and the configured threshold are preserved.
#[candid_method(update)]
#[update]
fn clear_chain_bad_debt_circuit(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    if !read_state(|s| s.multi_chain.chain_configs.contains_key(&chain)) {
        return Err(ProtocolError::ChainAdmin(format!(
            "chain {} is not registered",
            chain.0
        )));
    }
    let now = ic_cdk::api::time();
    let cleared = mutate_state(|s| s.multi_chain.clear_chain_bad_debt_circuit(chain));
    if cleared {
        let total_bad_debt_e8s = read_state(|s| {
            s.multi_chain
                .chain_bad_debt_e8s
                .get(&chain)
                .copied()
                .unwrap_or(0)
        });
        rumi_protocol_backend::storage::record_event(
            &rumi_protocol_backend::event::Event::ChainBadDebtCircuitCleared {
                chain_id: chain,
                total_bad_debt_e8s,
                timestamp: now,
            },
        );
    }
    log!(
        INFO,
        "[clear_chain_bad_debt_circuit] chain={:?} cleared={}",
        chain,
        cleared
    );
    Ok(())
}

/// A chain vault currently liquidatable on `chain` (CR below the liquidation
/// threshold), with its interest-aware CR + sizing surfaced for an operator/SP.
/// The discovery channel for the SP fallback (finding #30; SP-specific
/// bot-failed filtering landed in Increment 4,
/// `stability_pool_liquidate_chain_vault`).
#[derive(CandidType, Deserialize, Debug, Clone)]
pub struct ChainLiquidatableVault {
    pub vault_id: u64,
    pub chain_id: rumi_protocol_backend::chains::config::ChainId,
    pub chain_collateral_sentinel: Principal,
    pub sp_attempted: bool,
    pub debt_e8s: u128,
    pub effective_debt_e8s: u128,
    pub collateral_native: u128,
    pub cr_e4: u64,
    pub liquidation_threshold_e4: u64,
    pub sized_repay_e8s: u128,
}

#[derive(CandidType, Deserialize, Debug, Clone)]
pub struct ChainStabilityPoolLiquidationResult {
    pub success: bool,
    pub vault_id: u64,
    pub chain_id: rumi_protocol_backend::chains::config::ChainId,
    pub liquidated_debt_e8s: u128,
    pub collateral_received_native: u128,
    pub claim_id: u64,
    pub custody_address: String,
    pub block_index: u64,
    pub collateral_price_e8s: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChainSpAbsorbSnapshot {
    chain: rumi_protocol_backend::chains::config::ChainId,
    price_e8: u64,
    native_decimals: u8,
    liquidation_penalty_bps: u64,
}

const CHAIN_SP_ABSORB_PREFLIGHT_TTL_NS: u64 = 15 * 60 * 1_000_000_000;

/// Resolve the chain's native collateral symbol (the manual-price key) for the
/// liquidation path. `Err` if the chain is not a known EVM chain.
fn liquidation_price_symbol(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Result<&'static str, ProtocolError> {
    rumi_protocol_backend::chains::evm::evm_chain_config(chain)
        .map(|c| c.native_symbol)
        .ok_or_else(|| {
            ProtocolError::ChainAdmin(format!("chain {} is not a known EVM chain", chain.0))
        })
}

fn chain_sp_absorb_snapshot(
    state: &rumi_protocol_backend::chains::multi_chain_state::MultiChainState,
    vault_id: u64,
    now_ns: u64,
) -> Result<ChainSpAbsorbSnapshot, ProtocolError> {
    use rumi_protocol_backend::chains::collateral_config::chain_collateral_config;
    use rumi_protocol_backend::chains::liquidation as liq;

    if state.invariant_halted {
        return Err(ProtocolError::SupplyInvariantHalted);
    }
    let vault = state
        .chain_vaults
        .get(&vault_id)
        .ok_or_else(|| ProtocolError::ChainAdmin(format!("unknown chain vault {vault_id}")))?;
    let chain = vault.collateral_chain;
    if state.reorg_halted.get(&chain).copied().unwrap_or(false) {
        return Err(ProtocolError::ChainAdmin(format!(
            "chain {} reorg halted",
            chain.0
        )));
    }
    if !state.sp_attempted_chain_vaults.contains(&vault_id) {
        return Err(ProtocolError::ChainAdmin(format!(
            "chain vault {vault_id} missing sp_attempted escalation gate"
        )));
    }
    let cfg = state.chain_liquidation_configs.get(&chain).ok_or_else(|| {
        ProtocolError::ChainAdmin(format!("no chain liquidation config for chain {}", chain.0))
    })?;
    let symbol = liquidation_price_symbol(chain)?;
    let price_e8 = liq::fresh_chain_price_e8(state, chain, symbol, now_ns, cfg.max_price_age_ns)
        .map_err(|e| {
            ProtocolError::ChainAdmin(format!("fresh chain price unavailable for {symbol}: {e:?}"))
        })?;
    let native_decimals = state
        .chain_configs
        .get(&chain)
        .map(|c| c.chain_native_decimals)
        .unwrap_or(18);
    let collateral_cfg = chain_collateral_config(chain).ok_or_else(|| {
        ProtocolError::ChainAdmin(format!("no collateral config for chain {}", chain.0))
    })?;
    let eff_debt = liq::effective_debt_e8s(
        vault.debt_e8s,
        vault.pending_interest_mint_e8s,
        collateral_cfg.interest_apr_bps,
        now_ns.saturating_sub(vault.last_interest_accrual_ns),
    );
    let cr_e4 = rumi_protocol_backend::chains::vault::collateral_ratio_e4(
        vault.collateral_amount_native,
        native_decimals,
        price_e8,
        eff_debt,
    );
    if cr_e4 >= collateral_cfg.liquidation_threshold_e4 {
        return Err(ProtocolError::ChainAdmin(format!(
            "chain vault {vault_id} is no longer liquidatable: cr_e4 {} >= threshold {}",
            cr_e4, collateral_cfg.liquidation_threshold_e4
        )));
    }
    Ok(ChainSpAbsorbSnapshot {
        chain,
        price_e8,
        native_decimals,
        liquidation_penalty_bps: collateral_cfg.liquidation_penalty_bps,
    })
}

fn chain_sp_absorb_preflight_snapshot(
    state: &rumi_protocol_backend::chains::multi_chain_state::MultiChainState,
    vault_id: u64,
    expected_icusd_burn_e8s: u64,
    now_ns: u64,
) -> Result<ChainSpAbsorbSnapshot, ProtocolError> {
    let snapshot = chain_sp_absorb_snapshot(state, vault_id, now_ns)?;
    let live_debt = state
        .chain_vaults
        .get(&vault_id)
        .map(|v| v.debt_e8s)
        .ok_or_else(|| ProtocolError::ChainAdmin(format!("unknown chain vault {vault_id}")))?;
    if live_debt != expected_icusd_burn_e8s as u128 {
        return Err(ProtocolError::GenericError(format!(
            "SP chain absorb preflight rejected: expected burn {} does not match live debt {} for vault {}",
            expected_icusd_burn_e8s, live_debt, vault_id
        )));
    }
    Ok(snapshot)
}

fn chain_sp_absorb_snapshot_from_preflight(
    preflight: &rumi_protocol_backend::state::StoredChainSpAbsorbPreflight,
) -> ChainSpAbsorbSnapshot {
    ChainSpAbsorbSnapshot {
        chain: preflight.chain_id,
        price_e8: preflight.price_e8,
        native_decimals: preflight.native_decimals,
        liquidation_penalty_bps: preflight.liquidation_penalty_bps,
    }
}

fn matching_chain_absorb_preflight(
    state: &rumi_protocol_backend::state::State,
    vault_id: u64,
    icusd_burned_e8s: u64,
    caller: Principal,
    now_ns: u64,
) -> Option<rumi_protocol_backend::state::StoredChainSpAbsorbPreflight> {
    let preflight = state.sp_chain_absorb_preflights.get(&vault_id)?;
    if preflight.caller == caller
        && preflight.icusd_burn_e8s == icusd_burned_e8s
        && preflight.expires_at_ns >= now_ns
    {
        Some(preflight.clone())
    } else {
        None
    }
}

/// Dev-gated manual/permissionless liquidation trigger (spec §7). Runs the
/// IDENTICAL gate as the detection tick (so a manual caller can never liquidate a
/// vault the timer wouldn't). Synchronous: reads price from state, sizes, and
/// enqueues in one mutate_state. Bot tier only in Increment 2; the enqueued
/// `LiquidationSwap` op is inert until Increment 3.
#[candid_method(update)]
#[update]
fn liquidate_chain_vault(vault_id: u64) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let chain = read_state(|s| {
        s.multi_chain
            .chain_vaults
            .get(&vault_id)
            .map(|v| v.collateral_chain)
    })
    .ok_or_else(|| ProtocolError::ChainAdmin(format!("unknown vault {vault_id}")))?;
    let threshold =
        rumi_protocol_backend::chains::collateral_config::chain_collateral_config(chain)
            .map(|c| c.liquidation_threshold_e4)
            .ok_or_else(|| {
                ProtocolError::ChainAdmin(format!("no collateral config for chain {}", chain.0))
            })?;
    let symbol = liquidation_price_symbol(chain)?;
    let now = ic_cdk::api::time();
    mutate_state(|s| {
        rumi_protocol_backend::chains::vault::begin_liquidation_in_state(
            &mut s.multi_chain,
            vault_id,
            rumi_protocol_backend::chains::evm::tecdsa::is_valid_evm_address,
            symbol,
            threshold,
            now,
        )
    })
    .map_err(|e| ProtocolError::ChainAdmin(format!("{e:?}")))
}

/// Deterministic Principal key for chain-native collateral in the Stability Pool.
/// This is a metadata key, never an ICRC ledger canister. The byte layout uses a
/// reserved Rumi prefix plus the little-endian chain id and a non-canister tag.
fn chain_collateral_sentinel(chain: rumi_protocol_backend::chains::config::ChainId) -> Principal {
    let mut bytes = [0u8; 29];
    let prefix = b"rumi-chain-collateral";
    bytes[..prefix.len()].copy_from_slice(prefix);
    bytes[24..28].copy_from_slice(&chain.0.to_le_bytes());
    bytes[28] = 0x7f;
    Principal::from_slice(&bytes)
}

fn chain_liquidatable_vaults_in_state(
    state: &rumi_protocol_backend::chains::multi_chain_state::MultiChainState,
    chain: rumi_protocol_backend::chains::config::ChainId,
    now: u64,
) -> Vec<ChainLiquidatableVault> {
    use rumi_protocol_backend::chains::collateral_config::chain_collateral_config;
    use rumi_protocol_backend::chains::liquidation as liq;
    use rumi_protocol_backend::chains::monad::chain_vault::ChainVaultStatus;
    let symbol = match liquidation_price_symbol(chain) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let cc = chain_collateral_config(chain);
    let threshold = match cc.map(|c| c.liquidation_threshold_e4) {
        Some(t) => t,
        None => return Vec::new(),
    };
    let apr_bps = cc.map(|c| c.interest_apr_bps).unwrap_or(0);
    let max_age = state
        .chain_liquidation_configs
        .get(&chain)
        .map(|c| c.max_price_age_ns)
        .unwrap_or(0);
    let price = match liq::fresh_chain_price_e8(state, chain, symbol, now, max_age) {
        Ok(p) => p,
        Err(_) => return Vec::new(),
    };
    let nd = state
        .chain_configs
        .get(&chain)
        .map(|c| c.chain_native_decimals)
        .unwrap_or(18);
    let bonus = liq::bonus_e4_from_penalty_bps(cc.map(|c| c.liquidation_penalty_bps).unwrap_or(0));
    let target = cc.map(|c| c.recovery_target_cr_e4).unwrap_or(15_500);
    let sentinel = chain_collateral_sentinel(chain);
    state
        .chain_vaults
        .values()
        .filter(|v| {
            v.collateral_chain == chain
                && v.status == ChainVaultStatus::Open
                && v.pending_mint_e8s == 0
                && v.pending_interest_mint_e8s == 0
                && v.pending_liquidation.is_none()
                && v.debt_e8s > 0
        })
        .filter_map(|v| {
            let eff = liq::effective_debt_e8s(
                v.debt_e8s,
                v.pending_interest_mint_e8s,
                apr_bps,
                now.saturating_sub(v.last_interest_accrual_ns),
            );
            let cr = rumi_protocol_backend::chains::vault::collateral_ratio_e4(
                v.collateral_amount_native,
                nd,
                price,
                eff,
            );
            if cr >= threshold {
                return None;
            }
            let cv = liq::collateral_value_e8s(v.collateral_amount_native, nd, price);
            Some(ChainLiquidatableVault {
                vault_id: v.vault_id,
                chain_id: chain,
                chain_collateral_sentinel: sentinel,
                sp_attempted: state.sp_attempted_chain_vaults.contains(&v.vault_id),
                debt_e8s: v.debt_e8s,
                effective_debt_e8s: eff,
                collateral_native: v.collateral_amount_native,
                cr_e4: cr,
                liquidation_threshold_e4: threshold,
                sized_repay_e8s: liq::sized_repay_e8s(eff, cv, target, bonus),
            })
        })
        .take(500)
        .collect()
}

/// Public read: vaults currently liquidatable on `chain` (CR below the
/// liquidation threshold, Open, not already marked, no in-flight mint). Capped
/// for DOS safety. Returns empty if the chain has no collateral config or no
/// fresh price.
#[candid_method(query)]
#[query]
fn get_chain_liquidatable_vaults(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Vec<ChainLiquidatableVault> {
    let now = ic_cdk::api::time();
    read_state(|s| chain_liquidatable_vaults_in_state(&s.multi_chain, chain, now))
}

/// Manual-price readout for `(chain, symbol)`: the USD e8 price plus the
/// wall-clock nanosecond timestamp of the last write (audit F-01 freshness).
/// `set_at_ns == 0` means the price was set before the V5 upgrade (timestamp
/// not yet recorded); it self-heals on the next refresh.
#[derive(CandidType, Deserialize, Debug, Clone)]
pub struct ManualPriceInfo {
    pub price_e8: u64,
    pub set_at_ns: u64,
}

/// Set a manual collateral price override for `(chain, symbol)` as a USD e8
/// value (e.g. $2.00 == 2_0000_0000). Phase 1b uses manual prices for foreign
/// collateral; a real oracle is a later task. Callable by the developer OR the
/// narrowly-scoped price-pusher principal (audit F-01) so the always-online CFX
/// price monitor can refresh without holding the full developer key. Stamps the
/// write time so `get_manual_collateral_price` can expose freshness.
///
/// Refuses outright, for EVERY caller, while the pair is XRC-managed (see the
/// one-price-writer gate in the body): manual pricing is available only while
/// the chain is disabled.
#[candid_method(update)]
#[update]
fn set_manual_collateral_price(
    chain: rumi_protocol_backend::chains::config::ChainId,
    symbol: String,
    price_e8: u64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| !s.is_price_setter_authorized(caller, chain.0, &symbol)) {
        return Err(ProtocolError::ChainAdmin(
            "not authorized to set price".into(),
        ));
    }
    // ONE PRICE WRITER. A registered chain carrying a chain_liquidation_configs
    // row is "XRC-managed" (xrc::chain_is_xrc_managed); combined with the
    // chain's native symbol that is exactly the pair the automatic XRC timer
    // writes (xrc::pair_is_xrc_managed). While a pair is XRC-managed the timer
    // is its SOLE writer, and this endpoint rejects EVERY caller: the
    // narrowly-scoped price pusher and the developer alike.
    //
    // The developer used to be exempt on the reasoning that a single trusted
    // operator cannot race itself. That is wrong about the failure this gate
    // exists to prevent. The race is not operator-vs-operator, it is
    // WRITER-vs-WRITER on one `MultiChainState::set_manual_price` cell: the
    // timer fires from its own message, on its own schedule, with no ordering
    // relationship to an operator's ingress call. A manual write can land
    // between a timer fetch and its write and be silently overwritten seconds
    // later, or overwrite a fresher automatic sample, and with the
    // source-time monotonicity rule below, a manual write also re-baselines the
    // timestamp and price the timer's next sample is judged against. Two
    // writers on one cell is the defect, regardless of who holds the second
    // key.
    //
    // The developer keeps full manual control; it is now sequenced rather than
    // concurrent. `disable_chain` makes the pair unmanaged (it flips
    // `chain_is_registered` false, which also stops the timer fetching for the
    // pair), the developer rebaselines and verifies the price manually, and
    // `enable_chain` hands authority back to XRC. That order is the documented
    // recovery procedure, and it is what the deterministic liquidation PocketIC
    // fixtures now follow when they need to move a price after staging a
    // liquidation config row.
    if read_state(|s| rumi_protocol_backend::xrc::pair_is_xrc_managed(s, chain, &symbol)) {
        return Err(ProtocolError::ChainAdmin(format!(
            "chain {} symbol {} is XRC-managed (registered + a liquidation config row is \
             present): the automatic XRC price timer is the SOLE writer of this pair, for \
             every caller including the developer, so there is never a last-writer-wins race \
             on it. To take manual control, disable_chain (which also stops the XRC timer for \
             this pair), set the price, verify it, then enable_chain to hand authority back to \
             XRC.",
            chain.0, symbol
        )));
    }
    // Reject a zero price. A 0 price drives `collateral_ratio_e4` to 0, which
    // fails-closed (every open/withdraw with debt rejects with BelowMinCr), so
    // it cannot mint under-collateralized — but it is never a legitimate value
    // and silently freezes the chain's vaults. Catch the fat-finger explicitly.
    if price_e8 == 0 {
        return Err(ProtocolError::ChainAdmin(
            "price_e8 must be greater than 0".into(),
        ));
    }
    let now = ic_cdk::api::time();
    mutate_state(|s| {
        s.multi_chain
            .set_manual_price(chain, symbol.clone(), price_e8, now);
    });
    log!(
        INFO,
        "[set_manual_collateral_price] chain={:?} symbol={} price_e8={} set_at_ns={}",
        chain,
        symbol,
        price_e8,
        now
    );
    Ok(())
}

/// Read the on-chain manual collateral price and its freshness timestamp for
/// `(chain, symbol)`. Returns `None` if no price is set. This is the read path
/// the off-chain CFX monitor uses to verify its writes landed and to know how
/// stale the canister's own manual price is (audit F-01). Read-only query.
#[candid_method(query)]
#[query]
fn get_manual_collateral_price(
    chain: rumi_protocol_backend::chains::config::ChainId,
    symbol: String,
) -> Option<ManualPriceInfo> {
    read_state(|s| {
        s.multi_chain
            .get_manual_price(chain, &symbol)
            .map(|(price_e8, set_at_ns)| ManualPriceInfo {
                price_e8,
                set_at_ns,
            })
    })
}

/// Grant, rotate, or revoke (`None` principal) the narrowly-scoped price-pusher.
/// `allowed` is the exact set of `(chain_id, symbol)` pairs the pusher may set —
/// it may set NOTHING outside this list (and the developer is never constrained
/// by it). Passing an empty `allowed` with a `Some` principal registers a pusher
/// that can set nothing (fail-closed) until scope is granted. The pusher may ONLY
/// call `set_manual_collateral_price`, never any other endpoint. Developer-gated.
#[candid_method(update)]
#[update]
fn set_price_pusher_principal(
    principal: Option<Principal>,
    allowed: Vec<(u32, String)>,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    // The anonymous principal must never be the pusher: it would authorize ALL
    // unauthenticated ingress to set prices for the allow-listed pairs.
    if principal == Some(Principal::anonymous()) {
        return Err(ProtocolError::ChainAdmin(
            "price pusher cannot be the anonymous principal".into(),
        ));
    }
    let allowed_set: std::collections::BTreeSet<(u32, String)> = allowed.into_iter().collect();
    let allowed_count = allowed_set.len();
    mutate_state(|s| {
        s.price_pusher_principal = principal;
        s.price_pusher_allowed = allowed_set;
    });
    log!(
        INFO,
        "[set_price_pusher_principal] principal={:?} allowed_pairs={}",
        principal,
        allowed_count
    );
    Ok(())
}

/// Read the currently-authorized price-pusher principal (`None` if unset).
#[candid_method(query)]
#[query]
fn get_price_pusher_principal() -> Option<Principal> {
    read_state(|s| s.price_pusher_principal)
}

/// Read the `(chain_id, symbol)` pairs the price-pusher principal is allowed to set.
#[candid_method(query)]
#[query]
fn get_price_pusher_allowed() -> Vec<(u32, String)> {
    read_state(|s| s.price_pusher_allowed.iter().cloned().collect())
}

fn apply_fresh_evm_rpc_principal_change_in_state(
    state: &mut State,
    principal: candid::Principal,
) -> Result<bool, ProtocolError> {
    let effective = rumi_protocol_backend::chains::evm::evm_rpc::evm_rpc_principal_in_state(state);
    if principal == effective {
        return Ok(false);
    }
    if evm_key_rail_has_setup(state) {
        return Err(ProtocolError::ChainAdmin(
            "cannot change the EVM RPC canister after any EVM rail setup or RPC/key-bound state exists; set it on a truly fresh rail before registration, binding, proofs, settlement, or vault creation".into(),
        ));
    }
    state.evm_rpc_principal_override = Some(principal);
    // A successful fresh trust-anchor selection invalidates every cached gas
    // solvency proof. Unknown-chain/orphan entries are cleared defensively too.
    state.multi_chain.hot_wallet_balance_e18.clear();
    state.multi_chain.hot_wallet_balance_refreshed_at_ns.clear();
    Ok(true)
}

/// Override the EVM RPC canister principal the shared EVM wrapper talks to.
/// This PocketIC/local-test escape hatch is developer-gated and may select a
/// non-default principal only while the EVM rail is truly fresh. Once any EVM
/// setup or trust-bound state exists, only an idempotent same-principal call is
/// accepted; production chain 1030 separately requires the official default.
#[candid_method(update)]
#[update]
fn set_evm_rpc_principal(principal: candid::Principal) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let changed = mutate_state(|s| apply_fresh_evm_rpc_principal_change_in_state(s, principal))?;
    if !changed {
        return Ok(());
    }
    log!(INFO, "[set_evm_rpc_principal] principal={}", principal);
    Ok(())
}

/// The effective EVM RPC canister principal plus whether it's a
/// developer-set override (as opposed to the built-in production default).
#[derive(CandidType, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct EvmRpcPrincipalInfo {
    pub effective: candid::Principal,
    pub overridden: bool,
}

/// De-scaffold pass (2026-08-20, additive candid): reports the EVM RPC
/// canister principal chains calls actually route through right now. Lets an
/// operator verify, before registering a chain for real (see the go-live
/// checklist at the top of chains/mod.rs, item 5), that no stale
/// `set_evm_rpc_principal` override is left pointing production traffic at a
/// PocketIC/staging mock.
#[candid_method(query)]
#[query]
fn get_evm_rpc_principal() -> EvmRpcPrincipalInfo {
    EvmRpcPrincipalInfo {
        effective: rumi_protocol_backend::chains::evm::evm_rpc::evm_rpc_principal(),
        overridden: read_state(|s| s.evm_rpc_override().is_some()),
    }
}

/// Clear the global supply-invariant halt (set by the Timer-B self-check on
/// drift). Use only AFTER manually confirming `total_supply_all_chains_e8s`
/// matches `total_chain_vault_debt_e8s`. Developer-gated.
#[candid_method(update)]
#[update]
fn clear_invariant_halt() -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    // Refuse to clear into a still-diverged state. The halt exists because the
    // Timer-B self-check found `sum(chain_supplies) != total_chain_vault_debt`;
    // clearing it blind would re-enable cross-chain supply mutation on top of a
    // known-bad invariant. Re-verify against live state and only clear when the
    // internal invariant actually holds again (the operator is still expected to
    // have reconciled against on-chain reality first).
    let result = mutate_state(|s| {
        let total_debt = s.multi_chain.total_chain_vault_debt_e8s();
        match rumi_protocol_backend::chains::supply::check_invariant(&s.multi_chain, total_debt) {
            Ok(()) => {
                s.multi_chain.invariant_halted = false;
                Ok(())
            }
            Err(e) => Err(ProtocolError::ChainAdmin(format!(
                "refusing to clear invariant halt: supply invariant still diverged ({e:?}); \
                 reconcile chain_supplies vs vault debt first"
            ))),
        }
    });
    if result.is_ok() {
        log!(
            INFO,
            "[clear_invariant_halt] global invariant halt cleared (invariant re-verified)"
        );
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettlementProofKind {
    Pending,
    Reserve,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SettlementProofContext {
    contract: String,
    finality_depth: u64,
    settle_stable_token: Option<String>,
    settle_stable_decimals: Option<u8>,
    reserve_address: Option<String>,
}

#[derive(CandidType, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SettlementProofIds {
    pub pending: Vec<String>,
    pub reserve: Vec<String>,
}

fn chain_finality_depth_or_default(
    s: &State,
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> u64 {
    s.multi_chain
        .chain_configs
        .get(&chain)
        .map(|cfg| cfg.finality_depth as u64)
        .unwrap_or(0)
}

fn settlement_proof_context(
    s: &State,
    chain: rumi_protocol_backend::chains::config::ChainId,
    kind: SettlementProofKind,
) -> Result<SettlementProofContext, ProtocolError> {
    let cfg = s
        .multi_chain
        .chain_configs
        .get(&chain)
        .ok_or_else(|| ProtocolError::ChainAdmin(format!("unknown chain {}", chain.0)))?;
    let contract = s
        .multi_chain
        .chain_contracts
        .get(&chain)
        .cloned()
        .ok_or_else(|| {
            ProtocolError::ChainAdmin(format!("no icUSD contract for chain {}", chain.0))
        })?;
    let (settle_stable_token, settle_stable_decimals) = match kind {
        SettlementProofKind::Pending => (None, None),
        SettlementProofKind::Reserve => {
            let liq_cfg = s
                .multi_chain
                .chain_liquidation_configs
                .get(&chain)
                .ok_or_else(|| {
                    ProtocolError::ChainAdmin(format!(
                        "no chain liquidation config for chain {}",
                        chain.0
                    ))
                })?;
            (
                Some(liq_cfg.settle_stable_token.clone()),
                Some(liq_cfg.settle_stable_decimals),
            )
        }
    };

    Ok(SettlementProofContext {
        contract,
        finality_depth: cfg.finality_depth as u64,
        settle_stable_token,
        settle_stable_decimals,
        reserve_address: None,
    })
}

fn settlement_proof_ids_from_state(s: &State) -> SettlementProofIds {
    let mut pending: Vec<String> = s
        .multi_chain
        .settled_pending_burn_proofs
        .keys()
        .cloned()
        .collect();
    let mut reserve: Vec<String> = s
        .multi_chain
        .settled_reserve_burn_proofs
        .keys()
        .cloned()
        .collect();
    pending.sort();
    reserve.sort();
    SettlementProofIds { pending, reserve }
}

fn map_settlement_proof_error(
    e: rumi_protocol_backend::chains::evm::settlement_proof::SettlementProofError,
) -> ProtocolError {
    ProtocolError::ChainAdmin(format!("settlement proof rejected: {e:?}"))
}

fn map_proof_backed_settlement_error(
    e: rumi_protocol_backend::chains::supply::ProofBackedSettlementError,
) -> ProtocolError {
    ProtocolError::ChainAdmin(format!("{e:?}"))
}

async fn fetch_settlement_receipt(
    chain: rumi_protocol_backend::chains::config::ChainId,
    tx_hash: &str,
) -> Result<rumi_protocol_backend::chains::evm::evm_rpc::TxReceiptWithLogs, ProtocolError> {
    rumi_protocol_backend::chains::evm::evm_rpc::get_transaction_receipt_with_logs(chain, tx_hash)
        .await
        .map_err(|e| {
            ProtocolError::TemporarilyUnavailable(format!("receipt RPC error; retry: {e}"))
        })?
        .ok_or_else(|| ProtocolError::TemporarilyUnavailable("receipt not found; retry".into()))
}

async fn require_settlement_receipt_final(
    chain: rumi_protocol_backend::chains::config::ChainId,
    block_number: u64,
    finality_depth: u64,
) -> Result<(), ProtocolError> {
    let final_enough = rumi_protocol_backend::chains::evm::evm_rpc::is_block_final(
        chain,
        block_number,
        finality_depth,
    )
    .await
    .map_err(|e| {
        ProtocolError::TemporarilyUnavailable(format!("finality check failed; retry: {e}"))
    })?;
    if final_enough {
        Ok(())
    } else {
        Err(ProtocolError::TemporarilyUnavailable(
            "receipt not yet final; retry".into(),
        ))
    }
}

fn require_settlement_receipt_success(
    receipt: &rumi_protocol_backend::chains::evm::evm_rpc::TxReceiptWithLogs,
) -> Result<(), ProtocolError> {
    if receipt.success {
        Ok(())
    } else {
        Err(ProtocolError::ChainAdmin(
            "settlement proof rejected: ReceiptReverted".into(),
        ))
    }
}

/// Developer-gated proof-backed reconciliation for the SP pending-burn path.
#[candid_method(update)]
#[update]
async fn settle_pending_chain_burn_with_proof(
    chain: rumi_protocol_backend::chains::config::ChainId,
    proof: rumi_protocol_backend::chains::evm::settlement_proof::BurnSettlementProofArg,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }

    let ctx = read_state(|s| settlement_proof_context(s, chain, SettlementProofKind::Pending))?;
    let receipt = fetch_settlement_receipt(chain, &proof.tx_hash).await?;
    require_settlement_receipt_success(&receipt)?;
    require_settlement_receipt_final(chain, receipt.block_number, ctx.finality_depth).await?;
    let verified =
        rumi_protocol_backend::chains::evm::settlement_proof::verify_pending_burn_receipt(
            &ctx.contract,
            &proof,
            &receipt,
        )
        .map_err(map_settlement_proof_error)?;
    let amount_e8s = verified.amount_e8s;
    let proof_id = verified.proof_id.clone();
    let timestamp = ic_cdk::api::time();

    mutate_state(|s| {
        rumi_protocol_backend::chains::supply::settle_pending_chain_burn_with_verified_proof(
            &mut s.multi_chain,
            chain,
            verified,
            timestamp,
        )
    })
    .map_err(map_proof_backed_settlement_error)?;

    rumi_protocol_backend::storage::record_event(&Event::ChainPendingBurnSettled {
        chain_id: chain,
        amount_e8s,
        proof: proof_id.clone(),
        timestamp,
    });
    log!(
        INFO,
        "[settle_pending_chain_burn_with_proof] chain={:?} amount_e8s={} proof_id={}",
        chain,
        amount_e8s,
        proof_id
    );
    Ok(())
}

/// Developer-gated proof-backed reconciliation for Tier-1 reserve retirement.
#[candid_method(update)]
#[update]
async fn settle_reserve_burn_with_proof(
    chain: rumi_protocol_backend::chains::config::ChainId,
    proof: rumi_protocol_backend::chains::evm::settlement_proof::ReserveSettlementProofArg,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }

    let mut ctx = read_state(|s| settlement_proof_context(s, chain, SettlementProofKind::Reserve))?;
    let (_, reserve_address) =
        rumi_protocol_backend::chains::evm::tecdsa::cached_reserve_address(chain)
            .await
            .map_err(|e| {
                ProtocolError::TemporarilyUnavailable(format!(
                    "reserve address derivation failed; retry: {e}"
                ))
            })?;
    ctx.reserve_address = Some(reserve_address);

    let burn_receipt = fetch_settlement_receipt(chain, &proof.burn_tx_hash).await?;
    require_settlement_receipt_success(&burn_receipt)?;
    require_settlement_receipt_final(chain, burn_receipt.block_number, ctx.finality_depth).await?;
    let reserve_receipt = fetch_settlement_receipt(chain, &proof.reserve_tx_hash).await?;
    require_settlement_receipt_success(&reserve_receipt)?;
    require_settlement_receipt_final(chain, reserve_receipt.block_number, ctx.finality_depth)
        .await?;

    let verified =
        rumi_protocol_backend::chains::evm::settlement_proof::verify_reserve_burn_receipts(
            &ctx.contract,
            ctx.settle_stable_token
                .as_deref()
                .expect("reserve context has settle stable token"),
            ctx.reserve_address
                .as_deref()
                .expect("reserve address derived"),
            ctx.settle_stable_decimals
                .expect("reserve context has settle stable decimals"),
            &proof,
            &burn_receipt,
            &reserve_receipt,
        )
        .map_err(map_settlement_proof_error)?;
    let amount_e8s = verified.amount_e8s;
    let proof_id = verified.proof_id.clone();
    let timestamp = ic_cdk::api::time();

    mutate_state(|s| {
        rumi_protocol_backend::chains::supply::settle_reserve_burn_with_verified_proof(
            &mut s.multi_chain,
            chain,
            verified,
            timestamp,
        )
    })
    .map_err(map_proof_backed_settlement_error)?;

    rumi_protocol_backend::storage::record_event(&Event::ChainReserveBurnSettled {
        chain_id: chain,
        amount_e8s,
        proof: proof_id.clone(),
        timestamp,
    });
    log!(
        INFO,
        "[settle_reserve_burn_with_proof] chain={:?} amount_e8s={} proof_id={}",
        chain,
        amount_e8s,
        proof_id
    );
    Ok(())
}

#[candid_method(query)]
#[query]
fn get_settlement_proof_ids(
    _chain: Option<rumi_protocol_backend::chains::config::ChainId>,
) -> SettlementProofIds {
    read_state(settlement_proof_ids_from_state)
}

#[candid_method(query)]
#[query]
fn get_pending_chain_burn_aging(
) -> Vec<rumi_protocol_backend::chains::multi_chain_state::PendingChainBurnAging> {
    let now_ns = ic_cdk::api::time();
    read_state(|s| s.multi_chain.pending_chain_burn_aging(now_ns))
}

/// DISABLED (2026-08-20, de-scaffold pass). This was the unverified, freeform-
/// proof-string reconciliation path for the SP pending-burn accounting: any
/// caller passing the developer gate could book an arbitrary `amount_e8s` with
/// nothing but a human-typed `proof` string, no receipt verification at all.
/// The receipt-verified replacement, `settle_pending_chain_burn_with_proof`,
/// actually fetches and validates the on-chain burn receipt before settling.
/// The candid signature is kept EXACTLY as-is (a breaking removal would ripple
/// into any live caller still pointed at the old method); the body now just
/// refuses, unconditionally, before touching state or the caller's identity.
#[candid_method(update)]
#[update]
fn settle_pending_chain_burn(
    _chain: rumi_protocol_backend::chains::config::ChainId,
    _amount_e8s: u128,
    _proof: String,
) -> Result<(), ProtocolError> {
    Err(ProtocolError::ChainAdmin(
        "disabled: use settle_pending_chain_burn_with_proof (receipt-verified)".into(),
    ))
}

/// DISABLED (2026-08-20, de-scaffold pass). Same rationale as
/// `settle_pending_chain_burn` above, for Tier-1 reserve retirement: the
/// receipt-verified replacement is `settle_reserve_burn_with_proof`.
#[candid_method(update)]
#[update]
fn settle_reserve_burn(
    _chain: rumi_protocol_backend::chains::config::ChainId,
    _amount_e8s: u128,
    _proof: String,
) -> Result<(), ProtocolError> {
    Err(ProtocolError::ChainAdmin(
        "disabled: use settle_reserve_burn_with_proof (receipt-verified)".into(),
    ))
}

/// Clear a chain's reorg circuit breaker. Resets BOTH `reorg_halted` AND the
/// `reorg_suspect_streak` debounce counter (Task 11): clearing the halt without
/// also zeroing the streak would let the very next suspect observer tick push
/// the streak back over `REORG_CONFIRM_TICKS` and re-halt the chain.
/// Developer-gated.
#[candid_method(update)]
#[update]
fn clear_reorg_halt(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    mutate_state(|s| {
        s.multi_chain.reorg_halted.remove(&chain);
        s.multi_chain.reorg_suspect_streak.remove(&chain);
    });
    log!(
        INFO,
        "[clear_reorg_halt] chain={:?} reorg halt + suspect streak cleared",
        chain
    );
    Ok(())
}

/// Manual EVM observer cursor writes are disabled. A developer-supplied height
/// is not proof of contiguous Burn-log coverage or current external finality;
/// only the observer's completed scan may advance the cursor and proof floor.
/// Fresh-chain activation remains unavailable until a separately verified
/// quorum-tip setup path is implemented.
#[candid_method(update)]
#[update]
fn set_last_observed_block(
    chain: rumi_protocol_backend::chains::config::ChainId,
    _block: u64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if caller == candid::Principal::anonymous() || read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let _ = chain;
    Err(ProtocolError::ChainAdmin(
        "manual observer cursor seeding is disabled; EVM activation requires a verified finalized-tip and contiguous Burn-log coverage path".into(),
    ))
}

/// Read the burn-watch cursor (`last_observed_block`) for a chain. Returns 0 when
/// unseeded. Ungated query — used by tests and Task-D staging verification to
/// confirm the cursor advances.
#[candid_method(query)]
#[query]
fn get_last_observed_block(chain: rumi_protocol_backend::chains::config::ChainId) -> u64 {
    read_state(|s| {
        s.multi_chain
            .last_observed_block
            .get(&chain)
            .copied()
            .unwrap_or(0)
    })
}

/// Phase 1c notify-then-verify: submit a burn transaction hash for verification.
///
/// OPERATOR-ONLY: only the configured non-anonymous developer may submit a tx
/// hash. The verify path (`verify_and_apply_burn_proof`) fetches the receipt via ONE
/// `eth_getTransactionReceipt`, rejects forgeries (only Burn logs emitted by the
/// configured icUSD contract count, and the amount/vault come FROM the log, never
/// from the caller), requires finality, and dedups by chain-qualified replay IDs
/// until the observer advances a monotonic finalized-coverage floor. Covered
/// historical replays are rejected, so pruning observer cache entries cannot
/// make an old burn eligible again. Returns newly applied burns. This replaces
/// the continuous `eth_getLogs` burn-scan as
/// the PRIMARY burn-observation path (one outcall per actual burn instead of
/// O(blocks produced)).
///
/// Finality lag is surfaced as `TemporarilyUnavailable` so the caller (the
/// frontend, per plan Task 7) can poll-and-retry until the receipt is final.
///
/// This closes the global admission-budget starvation path: a per-caller limit
/// cannot prevent attackers rotating principals, while any rejected caller is
/// stopped before the receipt and finality RPCs. A future permissionless lane
/// requires a global anti-Sybil admission design.
#[candid_method(update)]
#[update]
async fn submit_burn_proof(
    chain_id: rumi_protocol_backend::chains::config::ChainId,
    tx_hash: String,
) -> Result<u32, ProtocolError> {
    use rumi_protocol_backend::chains::monad::burn_proof::{
        run_if_burn_proof_operator, verify_and_apply_burn_proof, BurnProofError,
    };

    let caller = ic_cdk::caller();
    let operator = read_state(|s| s.developer_principal);
    let verification = run_if_burn_proof_operator(caller, operator, || {
        verify_and_apply_burn_proof(chain_id, &tx_hash)
    });
    let Some(verification) = verification else {
        return Err(ProtocolError::ChainAdmin(
            "submit_burn_proof is restricted to the configured non-anonymous operator".into(),
        ));
    };

    match verification.await {
        Ok(n) => {
            if n > 0 {
                log!(
                    INFO,
                    "[submit_burn_proof] chain={:?} tx={} applied {} burn(s)",
                    chain_id,
                    tx_hash,
                    n
                );
            }
            Ok(n)
        }
        // Transient: the receipt is not yet mined or not yet buried under
        // finality_depth confirmations. The caller should retry.
        Err(BurnProofError::Pending) | Err(BurnProofError::NotFinal) => Err(
            ProtocolError::TemporarilyUnavailable("receipt not yet final; retry".into()),
        ),
        // A transport/RPC failure is also retryable.
        Err(BurnProofError::Rpc(e)) => Err(ProtocolError::TemporarilyUnavailable(format!(
            "burn-proof RPC error; retry: {}",
            e
        ))),
        // The chain is temporarily reorg-halted (operator circuit breaker).
        // Nothing was consumed or recorded, so the identical proof is
        // processable once the halt is cleared. Retryable, not terminal.
        Err(BurnProofError::ReorgHalted) => Err(ProtocolError::TemporarilyUnavailable(
            "chain is reorg-halted; retry after the halt clears".into(),
        )),
        Err(BurnProofError::ReplayIndexFull) => Err(ProtocolError::TemporarilyUnavailable(
            "burn-proof replay index is full; retry after the observer advances its coverage floor".into(),
        )),
        Err(BurnProofError::LegacyHistoryHeld { block, held_through }) => {
            Err(ProtocolError::TemporarilyUnavailable(format!(
                "burn proof at block {} is in legacy history with unknown log-scan coverage through {}; explicit operator reconciliation is required",
                block, held_through
            )))
        }
        // Terminal: reverted tx, unknown chain/contract, or a halt-class
        // supply-invariant failure. None of these is fixed by retrying.
        Err(e) => Err(ProtocolError::ChainAdmin(format!(
            "burn proof rejected: {:?}",
            e
        ))),
    }
}

/// Phase 1c: developer-gated toggle for the EMERGENCY continuous `eth_getLogs`
/// burn-watch poll-scan on a chain. Default OFF (notify-then-verify only, via
/// `submit_burn_proof`). Flip ON only for a targeted catch-up — the scan costs
/// O(blocks produced), so leave it OFF in steady state. No-op (Ok) if the chain
/// is not registered. Persisted in `ChainConfigV2.burn_watch_poll_enabled`.
#[candid_method(update)]
#[update]
fn set_burn_watch_poll_enabled(
    chain_id: rumi_protocol_backend::chains::config::ChainId,
    enabled: bool,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    mutate_state(|s| {
        if let Some(c) = s.multi_chain.chain_configs.get_mut(&chain_id) {
            c.burn_watch_poll_enabled = enabled;
        }
    });
    log!(
        INFO,
        "[set_burn_watch_poll_enabled] chain={:?} burn-watch poll-scan {}",
        chain_id,
        if enabled { "ENABLED" } else { "disabled" }
    );
    Ok(())
}

/// Delete a chain entirely. Permitted only when the chain carries ZERO supply
/// and NO chain_vaults reference it (so deletion cannot orphan debt/collateral);
/// purges every per-chain map. Developer-gated. This DELETES (not disables) a
/// chain, so it does not record `Event::ChainDisabled`.
#[candid_method(update)]
#[update]
fn delete_chain(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let result = mutate_state(|s| {
        rumi_protocol_backend::chains::admin::delete_chain_in_state(&mut s.multi_chain, chain)
    });
    match result {
        Ok(()) => {
            log!(
                INFO,
                "[delete_chain] chain={:?} deleted (all per-chain state purged)",
                chain
            );
            Ok(())
        }
        Err(e) => Err(ProtocolError::ChainAdmin(format!("{e:?}"))),
    }
}

/// Developer-gated recovery for a foreign-chain vault wedged in `MintPending`
/// after its mint permanently reverted (audit FLAG-4). When a mint reverts at
/// finality the worker clears `pending_mint_e8s` but leaves the vault
/// `MintPending`; there is no transition out (withdraw/close require `Open`, and
/// the mint can never re-confirm with `pending == 0`), so the deposited
/// collateral would be locked forever. This transitions a genuinely-stuck vault
/// back to `Open` (debt is 0 under Design B — the mint was never confirmed) so
/// the existing dev-gated `close_chain_vault` / `withdraw_chain_collateral` can
/// return the collateral. Rejects unless the vault is on `chain`, is
/// `MintPending`, has `pending_mint_e8s == 0`, and has NO live (Queued/Inflight)
/// Mint op left.
#[candid_method(update)]
#[update]
async fn recover_stuck_chain_vault(
    chain: rumi_protocol_backend::chains::config::ChainId,
    vault_id: u64,
) -> Result<(), ProtocolError> {
    // M-09 (RECOV-02): this used to flip MintPending->Open on the unverified
    // `pending_mint_e8s == 0` alone. It now delegates to the chains recovery
    // module, which RE-VERIFIES on-chain (via the EVM-RPC quorum) that the mint
    // did NOT actually land before releasing collateral. Async because the
    // verification makes inter-canister RPC calls.
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    rumi_protocol_backend::chains::recovery::recover_stuck_chain_vault_verified(chain, vault_id)
        .await
        .map_err(|e| ProtocolError::ChainAdmin(format!("{e}")))?;
    log!(INFO, "[recover_stuck_chain_vault] chain={:?} vault={} MintPending->Open (on-chain-verified mint did NOT land; collateral now recoverable via close/withdraw)", chain, vault_id);
    Ok(())
}

/// Developer-gated resolution for a settlement op wedged `Inflight` (audit
/// FLAG-10). `select_next_op` is strictly one-in-flight per chain, so an op whose
/// tx never confirms blocks EVERY later op for that chain (the Solana path has no
/// automatic same-bytes rebroadcast yet). This marks the op `Failed` and applies
/// the SAME per-kind reversal as the confirm-reverted path (clear a Mint's
/// `pending_mint_e8s`; restore a NativeWithdrawal's reserved collateral and flip
/// `Closing -> Open`) so the queue can advance.
///
/// DANGER: the operator MUST first verify on-chain that the op's tx did NOT land.
/// Marking a Mint `Failed` after its tx actually minted on-chain would leave
/// icUSD minted with no recorded debt (an unbacked mint). Rejects unless the op
/// is currently `Inflight`.
#[candid_method(update)]
#[update]
async fn resolve_stuck_settlement_op(
    chain: rumi_protocol_backend::chains::config::ChainId,
    op_id: u64,
) -> Result<(), ProtocolError> {
    // M-08 (RECOV-01): this used to reverse the op on pure operator assertion
    // (no `.await`, no on-chain re-read). It now delegates to the chains recovery
    // module, which RE-READS the op's tx receipt through the EVM-RPC quorum and
    // REFUSES the reversal if the tx actually landed (reversing a landed Mint
    // would leave an unbacked mint). Async because the verification makes
    // inter-canister RPC calls.
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let did_reverse =
        rumi_protocol_backend::chains::recovery::resolve_stuck_settlement_op_verified(chain, op_id)
            .await
            .map_err(|e| ProtocolError::ChainAdmin(format!("{e}")))?;
    if did_reverse {
        log!(INFO, "[resolve_stuck_settlement_op] chain={:?} op={} marked Failed + reversed (on-chain-verified NOT landed)", chain, op_id);
    } else {
        log!(INFO, "[resolve_stuck_settlement_op] chain={:?} op={} no longer Inflight at commit (concurrent confirm); no-op", chain, op_id);
    }
    Ok(())
}

/// On-demand reconciliation report for a chain (audit FLAG-2). Compares the real
/// on-chain icUSD `totalSupply()` (read at the finalized cursor, consensus-safe
/// specific block) against the canister's recorded `chain_supplies` plus any
/// in-flight mints.
#[derive(candid::CandidType, serde::Deserialize, Clone, Debug)]
pub struct ChainSupplyReconciliation {
    pub chain_id: rumi_protocol_backend::chains::config::ChainId,
    pub finalized_block: u64,
    pub onchain_total_supply_e8s: u128,
    pub recorded_supply_e8s: u128,
    pub in_flight_mint_e8s: u128,
    /// True iff on-chain supply exceeds recorded + in-flight mints: the
    /// unbacked-mint signature that the periodic self-check (two internal mirror
    /// fields) structurally cannot detect.
    pub unbacked_excess: bool,
    /// Signed gap = onchain - recorded. Positive => excess (possible unbacked
    /// mint); negative => deficit (an unsubmitted burn the backstop handles).
    pub gap_e8s: i128,
    /// INFORMATIONAL breakdown of the unified supply invariant's RHS for this
    /// chain (spec 5.4, findings #17/#20/#29). These are backing RECLASSIFICATION,
    /// NOT on-chain supply, so they MUST NOT enter `unbacked_excess` (which is the
    /// on-chain-vs-recorded truth check) — adding them there would mask a real
    /// unbacked mint. They are surfaced purely so the operator sees the
    /// debt/reserve/pending-burn split. 0 until Increment 2+ populates them.
    pub reserve_backing_e8s: u128,
    pub pending_chain_burn_e8s: u128,
    /// Physical USDC the reserve address holds for this chain (native base units,
    /// 18-dec on eSpace). Bookkeeping of the ASSET; informational only.
    pub reserve_usdc_native: u128,
}

/// Operator report for Inc 5 reserve/bridge reconciliation. Book values are
/// always returned; the on-chain settle-stable balance is best-effort because it
/// depends on configured DEX token, seeded finalized cursor, reserve-address
/// derivation, and EVM RPC availability.
#[derive(candid::CandidType, serde::Deserialize, Clone, Debug)]
pub struct ChainReserveReport {
    pub chain_id: rumi_protocol_backend::chains::config::ChainId,
    pub recorded_supply_e8s: u128,
    pub reserve_backing_e8s: u128,
    pub reserve_usdc_native: u128,
    pub pending_chain_burn_e8s: u128,
    pub bad_debt_e8s: u128,
    pub finalized_block: u64,
    pub settle_stable_token: Option<String>,
    pub reserve_address: Option<String>,
    pub onchain_usdc_balance_native: Option<u128>,
    pub onchain_usdc_error: Option<String>,
}

/// Developer-gated reserve reconciliation view. Uses an update method because
/// the optional `balanceOf` probe makes an inter-canister EVM RPC call and burns
/// cycles; no protocol state is mutated.
#[candid_method(update)]
#[update]
async fn get_chain_reserves(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Result<ChainReserveReport, ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let (
        registered,
        recorded_supply,
        reserve_backing,
        reserve_usdc,
        pending_burn,
        bad_debt,
        finalized_block,
        settle_stable_token,
    ) = read_state(|s| {
        (
            s.multi_chain.chain_configs.contains_key(&chain),
            s.multi_chain
                .chain_supplies
                .get(&chain)
                .copied()
                .unwrap_or(0),
            s.multi_chain
                .reserve_backing_e8s
                .get(&chain)
                .copied()
                .unwrap_or(0),
            s.multi_chain
                .reserve_usdc_native
                .get(&chain)
                .copied()
                .unwrap_or(0),
            s.multi_chain
                .pending_chain_burn_e8s
                .get(&chain)
                .copied()
                .unwrap_or(0),
            s.multi_chain
                .chain_bad_debt_e8s
                .get(&chain)
                .copied()
                .unwrap_or(0),
            s.multi_chain
                .last_observed_block
                .get(&chain)
                .copied()
                .unwrap_or(0),
            s.multi_chain
                .chain_liquidation_configs
                .get(&chain)
                .map(|c| c.settle_stable_token.clone())
                .filter(|token| !token.is_empty()),
        )
    });
    if !registered {
        return Err(ProtocolError::ChainAdmin(format!(
            "chain {} is not registered",
            chain.0
        )));
    }

    let mut report = ChainReserveReport {
        chain_id: chain,
        recorded_supply_e8s: recorded_supply,
        reserve_backing_e8s: reserve_backing,
        reserve_usdc_native: reserve_usdc,
        pending_chain_burn_e8s: pending_burn,
        bad_debt_e8s: bad_debt,
        finalized_block,
        settle_stable_token: settle_stable_token.clone(),
        reserve_address: None,
        onchain_usdc_balance_native: None,
        onchain_usdc_error: None,
    };

    let Some(token) = settle_stable_token else {
        report.onchain_usdc_error = Some("settle stable token not configured".into());
        return Ok(report);
    };
    if finalized_block == 0 {
        report.onchain_usdc_error = Some("finalized cursor unseeded".into());
        return Ok(report);
    }

    let reserve_address =
        match rumi_protocol_backend::chains::evm::tecdsa::cached_reserve_address(chain).await {
            Ok((_path, address)) => address,
            Err(e) => {
                report.onchain_usdc_error = Some(format!("reserve address derive failed: {e}"));
                return Ok(report);
            }
        };
    report.reserve_address = Some(reserve_address.clone());
    match rumi_protocol_backend::chains::evm::evm_rpc::erc20_balance_of(
        chain,
        &token,
        &reserve_address,
        finalized_block,
    )
    .await
    {
        Ok(balance) => report.onchain_usdc_balance_native = Some(balance),
        Err(e) => report.onchain_usdc_error = Some(format!("reserve balance read failed: {e}")),
    }
    Ok(report)
}

/// Developer-gated, on-demand supply reconciliation against the chain (audit
/// FLAG-2). The Timer-B self-check only compares two INTERNAL mirror fields
/// (`sum(chain_supplies)` vs `total_chain_vault_debt`), which are kept in
/// lockstep and so cannot reveal canister-vs-chain drift. This reads the real
/// on-chain `totalSupply()` at the finalized cursor and reports the gap, so an
/// unbacked mint (on-chain supply ABOVE recorded, with no in-flight mint) is
/// detectable even when recorded debt is 0 (which the observer's per-tick alarm
/// skips on its no-debt fast path).
#[candid_method(update)]
#[update]
async fn reconcile_chain_supply(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Result<ChainSupplyReconciliation, ProtocolError> {
    use rumi_protocol_backend::chains::settlement_queue::{SettlementOpKind, SettlementOpStatus};
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let (contract, recorded, in_flight, cursor, reserve_backing, pending_burn, reserve_usdc) =
        read_state(|s| {
            let contract = s.multi_chain.chain_contracts.get(&chain).cloned();
            let recorded = s
                .multi_chain
                .chain_supplies
                .get(&chain)
                .copied()
                .unwrap_or(0);
            let in_flight = s
                .multi_chain
                .settlement_queues
                .get(&chain)
                .map(|q| {
                    q.pending
                        .values()
                        .filter_map(|op| match &op.kind {
                            SettlementOpKind::Mint { amount_e8s, .. }
                                if matches!(
                                    op.status,
                                    SettlementOpStatus::Queued
                                        | SettlementOpStatus::Inflight { .. }
                                ) =>
                            {
                                Some(*amount_e8s)
                            }
                            _ => None,
                        })
                        .sum::<u128>()
                })
                .unwrap_or(0);
            let cursor = s
                .multi_chain
                .last_observed_block
                .get(&chain)
                .copied()
                .unwrap_or(0);
            // Informational RHS breakdown for this chain (NOT part of the
            // unbacked_excess check — findings #17/#20/#29).
            let reserve_backing = s
                .multi_chain
                .reserve_backing_e8s
                .get(&chain)
                .copied()
                .unwrap_or(0);
            let pending_burn = s
                .multi_chain
                .pending_chain_burn_e8s
                .get(&chain)
                .copied()
                .unwrap_or(0);
            let reserve_usdc = s
                .multi_chain
                .reserve_usdc_native
                .get(&chain)
                .copied()
                .unwrap_or(0);
            (
                contract,
                recorded,
                in_flight,
                cursor,
                reserve_backing,
                pending_burn,
                reserve_usdc,
            )
        });
    let contract = contract.ok_or_else(|| {
        ProtocolError::ChainAdmin(format!(
            "no icUSD contract configured for chain {:?}",
            chain
        ))
    })?;
    if cursor == 0 {
        return Err(ProtocolError::ChainAdmin(
            "finalized cursor unseeded; call set_last_observed_block(chain, <tip>) first".into(),
        ));
    }
    let onchain = rumi_protocol_backend::chains::monad::evm_rpc::erc20_total_supply_at(
        chain, &contract, cursor,
    )
    .await
    .map_err(|e| {
        ProtocolError::TemporarilyUnavailable(format!("totalSupply read failed; retry: {e}"))
    })?;
    let gap_e8s = onchain as i128 - recorded as i128;
    // The unbacked-excess test compares on-chain totalSupply against recorded
    // chain_supplies (+ in-flight mints) ONLY. reserve_backing / pending_chain_burn
    // are internal backing reclassification that never change on-chain totalSupply,
    // so they MUST stay out of this inequality or they would mask a real unbacked
    // mint (findings #17/#20/#29). They are reported below as informational fields.
    let unbacked_excess = onchain > recorded.saturating_add(in_flight);
    if unbacked_excess {
        log!(INFO, "[reconcile_chain_supply] chain={:?} UNBACKED EXCESS: onchain {} > recorded {} + in_flight {} (block {})", chain, onchain, recorded, in_flight, cursor);
    }
    Ok(ChainSupplyReconciliation {
        chain_id: chain,
        finalized_block: cursor,
        onchain_total_supply_e8s: onchain,
        recorded_supply_e8s: recorded,
        in_flight_mint_e8s: in_flight,
        unbacked_excess,
        gap_e8s,
        reserve_backing_e8s: reserve_backing,
        pending_chain_burn_e8s: pending_burn,
        reserve_usdc_native: reserve_usdc,
    })
}

#[candid_method(query)]
#[query]
fn get_protocol_config() -> rumi_protocol_backend::ProtocolConfig {
    use rumi_protocol_backend::ProtocolConfig;
    read_state(|s| ProtocolConfig {
        mode: s.mode,
        frozen: s.frozen,
        manual_mode_override: s.manual_mode_override,

        borrowing_fee: s.get_borrowing_fee().to_f64(),
        redemption_fee_floor: s.redemption_fee_floor.to_f64(),
        redemption_fee_ceiling: s.redemption_fee_ceiling.to_f64(),
        reserve_redemption_fee: s.reserve_redemption_fee.to_f64(),
        ckstable_repay_fee: s.ckstable_repay_fee.to_f64(),
        liquidation_bonus: s.liquidation_bonus.to_f64(),
        liquidation_protocol_share: s.get_liquidation_protocol_share().to_f64(),

        rmr_floor: s.rmr_floor.to_f64(),
        rmr_ceiling: s.rmr_ceiling.to_f64(),
        rmr_floor_cr: s.rmr_floor_cr.to_f64(),
        rmr_ceiling_cr: s.rmr_ceiling_cr.to_f64(),

        recovery_cr_multiplier: s.recovery_cr_multiplier.to_f64(),
        recovery_mode_threshold: s.recovery_mode_threshold.to_f64(),
        max_partial_liquidation_ratio: s.max_partial_liquidation_ratio.to_f64(),

        min_icusd_amount: s.min_icusd_amount.to_u64(),
        global_icusd_mint_cap: s.global_icusd_mint_cap,
        interest_flush_threshold_e8s: s.interest_flush_threshold_e8s,

        interest_split: s
            .interest_split
            .iter()
            .map(|r| {
                let dest = match &r.destination {
                    rumi_protocol_backend::state::InterestDestination::StabilityPool => {
                        "stability_pool".to_string()
                    }
                    rumi_protocol_backend::state::InterestDestination::Treasury => {
                        "treasury".to_string()
                    }
                    rumi_protocol_backend::state::InterestDestination::ThreePool => {
                        "three_pool".to_string()
                    }
                    rumi_protocol_backend::state::InterestDestination::Amm1 => "amm1".to_string(),
                };
                InterestSplitArg {
                    destination: dest,
                    bps: r.bps,
                }
            })
            .collect(),

        global_rate_curve: s
            .global_rate_curve
            .markers
            .iter()
            .map(|m| (m.cr_level.to_f64(), m.multiplier.to_f64()))
            .collect(),
        recovery_rate_curve: s
            .recovery_rate_curve
            .iter()
            .map(|m| (format!("{:?}", m.threshold), m.multiplier.to_f64()))
            .collect(),
        borrowing_fee_curve: match &s.borrowing_fee_curve {
            Some(curve) => s
                .resolve_curve(curve, None)
                .iter()
                .map(|(cr, mult)| (cr.to_f64(), mult.to_f64()))
                .collect(),
            None => vec![],
        },

        reserve_redemptions_enabled: s.reserve_redemptions_enabled,
        ckusdt_enabled: s.ckusdt_enabled,
        ckusdc_enabled: s.ckusdc_enabled,

        icpswap_routing_enabled: s.icpswap_routing_enabled,

        treasury_principal: s.treasury_principal,
        stability_pool_canister: s.stability_pool_canister,
        three_pool_canister: s.three_pool_canister,
        ckusdt_ledger_principal: s.ckusdt_ledger_principal,
        ckusdc_ledger_principal: s.ckusdc_ledger_principal,

        liquidation_bot_principal: s.liquidation_bot_principal,
        bot_budget_total_e8s: s.bot_budget_total_e8s,
        bot_budget_remaining_e8s: s.bot_budget_remaining_e8s,
        bot_allowed_collateral_types: s.bot_allowed_collateral_types.iter().cloned().collect(),
        bot_cr_tolerance_bps: s.bot_cr_tolerance_bps,

        collateral_configs: s
            .collateral_configs
            .iter()
            .map(|(ct, config)| {
                let mut cfg = config.clone();
                cfg.recovery_target_cr = cfg.borrow_threshold_ratio * s.recovery_cr_multiplier;
                (*ct, cfg)
            })
            .collect(),
    })
}

#[candid_method(query)]
#[query]
fn get_fees(redeemed_amount: u64) -> Fees {
    read_state(|s| {
        let icp_ct = s.icp_collateral_type();
        Fees {
            borrowing_fee: s.get_borrowing_fee().to_f64(),
            redemption_fee: s
                .get_redemption_fee_for(&icp_ct, redeemed_amount.into())
                .to_f64(),
        }
    })
}

#[candid_method(query)]
#[query]
fn get_fees_for_collateral(collateral_type: Principal, redeemed_amount: u64) -> Fees {
    read_state(|s| Fees {
        borrowing_fee: s.get_borrowing_fee().to_f64(),
        redemption_fee: s
            .get_redemption_fee_for(&collateral_type, redeemed_amount.into())
            .to_f64(),
    })
}

/// Legacy entry point for the explorer's per-vault timeline. Kept for
/// backwards-compat with cached frontend bundles, but now bounded:
/// returns at most `MAX_VAULT_HISTORY` matches. When a vault has more
/// than that many events, the newest matches are returned in chronological
/// order (the frontend reverses for newest-first display). For full
/// historical access, use `get_vault_history_paged`.
///
/// Audit Wave 9a (DOS-001): the previous unbounded scan walked every
/// stable-log entry and decoded each one for `is_vault_related`. The
/// per-call cost scaled linearly with total event-log size; this cap
/// bounds the response to the most relevant slice.
#[candid_method(query)]
#[query]
fn get_vault_history(vault_id: u64) -> Vec<(u64, Event)> {
    if ic_cdk::api::data_certificate().is_none() {
        ic_cdk::trap("update call rejected");
    }

    // Forward scan with a bounded ring buffer keeps the response size
    // O(MAX_VAULT_HISTORY) regardless of total log length. Order in
    // the buffer is chronological (oldest of the latest 200 first),
    // matching the previous semantic — the frontend already reverses
    // for newest-first display.
    let mut buf: std::collections::VecDeque<(u64, Event)> =
        std::collections::VecDeque::with_capacity(MAX_VAULT_HISTORY);
    for (idx, event) in events().enumerate() {
        if event.is_vault_related(&vault_id) {
            if buf.len() == MAX_VAULT_HISTORY {
                buf.pop_front();
            }
            buf.push_back((idx as u64, event));
        }
    }
    buf.into_iter().collect()
}

/// Paginated per-vault timeline. `start` indexes into matches sorted
/// newest-first; `length` is the page size (capped at
/// `MAX_VAULT_HISTORY_PAGE`). `total` is the total matched-event count
/// for this vault so the caller can render accurate page indicators.
///
/// Audit Wave 9a (DOS-001): bounds response size and gives the
/// explorer paged access to a vault's full history without forcing a
/// single round-trip.
#[candid_method(query)]
#[query]
fn get_vault_history_paged(vault_id: u64, start: u64, length: u64) -> VaultHistoryPagedResponse {
    if ic_cdk::api::data_certificate().is_none() {
        ic_cdk::trap("update call rejected");
    }

    let length = length.min(MAX_VAULT_HISTORY as u64);

    // Keep the response bounded even when a vault has a long history. Normal
    // pages use a bounded ring buffer; pathological page numbers fall back to
    // two bounded-memory passes so `total` remains exact.
    let (total, events_page) = collect_paged_event_matches(
        || events(),
        start,
        length,
        |event| event.is_vault_related(&vault_id),
    );

    VaultHistoryPagedResponse {
        total,
        events: events_page,
    }
}

/// Collect one newest-first page from an append-only event stream without
/// materializing the complete matching result set.
///
/// A bounded ring buffer handles normal page requests in one pass. A second
/// pass is used only when a pathological page number would require retaining
/// more than the hard buffer cap. This preserves exact `total` semantics while
/// avoiding an allocation proportional to the full event log.
const MAX_PAGED_EVENT_BUFFER: usize = 5_000;
const MAX_PAGED_EVENT_PAGE_SIZE: u64 = MAX_VAULT_HISTORY as u64;

fn collect_paged_event_matches<T, I, S, P>(
    source: S,
    newest_offset: u64,
    page_size: u64,
    predicate: P,
) -> (u64, Vec<(u64, T)>)
where
    S: Fn() -> I,
    I: Iterator<Item = T>,
    P: Fn(&T) -> bool,
{
    let page_size = page_size.min(MAX_PAGED_EVENT_PAGE_SIZE);
    if page_size == 0 {
        let total = source().filter(|event| predicate(event)).count() as u64;
        return (total, Vec::new());
    }

    let requested_capacity = newest_offset.saturating_add(page_size);
    if requested_capacity <= MAX_PAGED_EVENT_BUFFER as u64 {
        let mut total = 0_u64;
        let requested_capacity = requested_capacity as usize;
        let mut latest = std::collections::VecDeque::with_capacity(requested_capacity);
        for (index, event) in source().enumerate() {
            if predicate(&event) {
                total = total.saturating_add(1);
                if latest.len() == requested_capacity {
                    latest.pop_front();
                }
                latest.push_back((index as u64, event));
            }
        }

        let page_end = total.saturating_sub(newest_offset);
        if page_end == 0 {
            return (total, Vec::new());
        }
        let page_start = page_end.saturating_sub(page_size);
        let first_retained = total.saturating_sub(latest.len() as u64);
        let local_start = page_start.saturating_sub(first_retained) as usize;
        let local_end = page_end.saturating_sub(first_retained) as usize;
        let mut page_events: Vec<(u64, T)> = latest
            .into_iter()
            .skip(local_start)
            .take(local_end.saturating_sub(local_start))
            .collect();
        page_events.reverse();
        return (total, page_events);
    }

    let total = source().filter(|event| predicate(event)).count() as u64;
    let page_end = total.saturating_sub(newest_offset);
    if page_end == 0 {
        return (total, Vec::new());
    }
    let page_start = page_end.saturating_sub(page_size);

    let mut matching_index = 0_u64;
    let mut page_events = Vec::with_capacity((page_end - page_start) as usize);
    for (index, event) in source().enumerate() {
        if predicate(&event) {
            if matching_index >= page_start && matching_index < page_end {
                page_events.push((index as u64, event));
            }
            matching_index = matching_index.saturating_add(1);
            if matching_index >= page_end {
                break;
            }
        }
    }
    page_events.reverse();
    (total, page_events)
}

#[candid_method(query)]
#[query]
fn get_events(args: GetEventsArg) -> Vec<Event> {
    const MAX_EVENTS_PER_QUERY: usize = 2000;
    let Ok(start) = usize::try_from(args.start) else {
        return Vec::new();
    };
    let length = args.length.min(MAX_EVENTS_PER_QUERY as u64) as usize;

    events().skip(start).take(length).collect()
}

#[candid_method(query)]
#[query]
fn get_event_count() -> u64 {
    rumi_protocol_backend::storage::count_events()
}

const MAX_BOT_PROOF_AUDIT_SCAN_LENGTH: u64 = 500;

fn bot_proof_audit_page(
    scan_start: u64,
    scan_length: u64,
    total_journal_entries: u64,
    entries: impl Iterator<Item = (u64, rumi_protocol_backend::storage::PendingPayoutJournalEntry)>,
) -> BotProofAuditEventsResponse {
    let scan_end = scan_start
        .saturating_add(scan_length.min(MAX_BOT_PROOF_AUDIT_SCAN_LENGTH))
        .min(total_journal_entries);
    let events = entries
        .filter(|(journal_index, _)| *journal_index >= scan_start && *journal_index < scan_end)
        .filter_map(|(journal_index, entry)| {
            match entry.event {
                rumi_protocol_backend::event::PendingPayoutEvent::BotProofAudit { event } => {
                    Some(BotProofAuditRecord {
                        journal_index,
                        after_event_count: entry.after_event_count,
                        event,
                    })
                }
                _ => None,
            }
        })
        .collect();
    BotProofAuditEventsResponse {
        events,
        scan_end,
        exhausted: scan_end >= total_journal_entries,
        total_journal_entries,
    }
}

fn bot_proof_audit_query_authorized(caller: Principal, developer: Principal) -> bool {
    caller == developer
}

/// Scans the ordered private journal for bot proof transitions. `scan_start`
/// and `scan_end` address journal entries, including payout entries, so callers
/// must resume at `scan_end` even when a page contains no bot audit records.
#[candid_method(query)]
#[query]
fn get_bot_proof_audit_events(
    scan_start: u64,
    scan_length: u64,
) -> Result<BotProofAuditEventsResponse, ProtocolError> {
    let caller = ic_cdk::caller();
    let developer = read_state(|s| s.developer_principal);
    if !bot_proof_audit_query_authorized(caller, developer) {
        return Err(ProtocolError::GenericError(
            "Unauthorized: developer only".to_string(),
        ));
    }

    let total = rumi_protocol_backend::storage::private_journal_entry_count();
    let scan_end = scan_start
        .saturating_add(scan_length.min(MAX_BOT_PROOF_AUDIT_SCAN_LENGTH))
        .min(total);
    let entries = (scan_start.min(total)..scan_end).filter_map(|index| {
        rumi_protocol_backend::storage::private_journal_entry_at(index)
            .map(|entry| (index, entry))
    });
    Ok(bot_proof_audit_page(scan_start, scan_length, total, entries))
}

/// Recording-time timestamp for `length` consecutive events starting at
/// `start`. Slots past the end of the side log come back as `0`; the
/// frontend uses these to fill in a real time on admin/upgrade rows whose
/// event payloads have no inline `timestamp` field. Pre-existing events
/// (recorded before this side log shipped) also surface as `0`.
///
/// Cap is high enough (80k) to cover the entire current event log in a
/// single round-trip — at 8 bytes per nat64 that's a 640 KB response,
/// well under the 2 MB IC reply limit. Without that headroom the
/// frontend's mixed-feed admin scope (which spans tens of thousands of
/// indices) misses every event past the first 2k of the requested range.
#[candid_method(query)]
#[query]
fn get_event_timestamps(start: u64, length: u64) -> Vec<u64> {
    if ic_cdk::api::data_certificate().is_none() {
        ic_cdk::trap("update call rejected");
    }
    const MAX: u64 = 80_000;
    rumi_protocol_backend::storage::get_event_timestamps(start, length.min(MAX))
}

/// Server-side filtered event query, paginated newest-first.
/// `start` is the page number (0-indexed) into the *filtered* result set;
/// `length` is page size (capped at `MAX_PAGE_SIZE`).
///
/// Filter semantics (all AND-combined):
/// - `types`: empty/null preserves the legacy behavior of hiding
///   `AccrueInterest`/`PriceUpdate`. When non-empty, only matching variants
///   are included (those two are returnable if explicitly requested).
/// - `principal`: matches via `Event::involves_principal`.
/// - `collateral_token`: matches via `Event::collateral_token` using a
///   per-query `vault_id → collateral_type` lookup built from `OpenVault`.
/// - `time_range`: events with no `timestamp_ns` are excluded.
/// - `min_size_e8s`: events with no `size_e8s_usd` pass through.
///
/// `total` is the matched count across the entire log (not the scanned slice),
/// so the frontend can render accurate result counters.
///
/// Results are cached for `FILTERED_EVENTS_TTL_NS` (10s) keyed on the full
/// filter spec + page, since events append continuously and stale results
/// would hide just-recorded activity.
#[candid_method(query)]
#[query]
fn get_events_filtered(args: GetEventsArg) -> GetEventsFilteredResponse {
    if ic_cdk::api::data_certificate().is_none() {
        ic_cdk::trap("update call rejected");
    }
    const MAX_PAGE_SIZE: usize = 200;
    let page_size = args.length.min(MAX_PAGE_SIZE as u64);
    let page = args.start;

    let now = ic_cdk::api::time();
    let cache_key = filtered_events_cache_key(&args, page, page_size);
    if let Some(cached) = read_filtered_events_cache(cache_key, now) {
        return cached;
    }

    let vault_lookup = if args.collateral_token.is_some() {
        build_vault_collateral_lookup()
    } else {
        std::collections::HashMap::new()
    };

    let icp_price_e8s = read_state(|s| {
        s.collateral_configs
            .get(&s.icp_ledger_principal)
            .and_then(|c| c.last_price)
            .map(|p| (p * 100_000_000.0) as u64)
            .unwrap_or(0)
    });

    let types_set: Option<std::collections::HashSet<EventTypeFilter>> = args
        .types
        .as_ref()
        .filter(|v| !v.is_empty())
        .map(|v| v.iter().cloned().collect());

    let admin_labels_set: Option<std::collections::HashSet<String>> = args
        .admin_labels
        .as_ref()
        .filter(|v| !v.is_empty())
        .map(|v| v.iter().cloned().collect());

    let (total, page_events) = collect_paged_event_matches(
        || events(),
        page.saturating_mul(page_size),
        page_size,
        |event| {
            event.passes_filters(
                types_set.as_ref(),
                args.principal.as_ref(),
                args.collateral_token.as_ref(),
                args.time_range.as_ref(),
                args.min_size_e8s,
                admin_labels_set.as_ref(),
                &vault_lookup,
                icp_price_e8s,
            )
        },
    );

    let resp = GetEventsFilteredResponse {
        total,
        events: page_events,
    };
    write_filtered_events_cache(cache_key, now, &resp);
    resp
}

/// Forward, id-cursored, type-filtered event scan for incremental ingestion.
/// Scans the window `[start, start+max_scan)` of the global event log (oldest
/// first), returns the events passing the `types` filter paired with their
/// GLOBAL log index, and a `next_start` cursor to resume from without gaps or
/// repeats.
///
/// Unlike `get_events_filtered` (newest-first, paged by page number, no stable
/// cursor), this is a forward window keyed on the stable global index. A poller
/// ingests every matching event exactly once by advancing `start := next_start`
/// until `reached_end`, then resumes from the same cursor as new events append.
/// `events().enumerate().skip(start)` seeks in O(1) (`EventIterator::nth`), so
/// per-call cost is O(max_scan) regardless of how deep `start` is. Only the
/// `types` facet is applied (principal/collateral/size/time are not), matching
/// the points-canister ingestion use case. Added for `rumi_points` (airdrop).
const FORWARD_FILTERED_MAX_SCAN: u64 = 2000;

/// Bound a forward event cursor to the addressable range of the deployed
/// wasm target. Returning `None` means the requested window would end beyond
/// `usize::MAX`; callers must leave the cursor unchanged rather than advance
/// to a position they cannot seek to on wasm32.
fn bounded_forward_event_cursor(start: u64, scan: u64, count: u64) -> Option<(u64, bool)> {
    let start_usize = usize::try_from(start).ok()?;
    if start >= count {
        return Some((count, true));
    }
    if scan > (usize::MAX - start_usize) as u64 {
        return None;
    }
    let next_start = start.saturating_add(scan).min(count);
    Some((next_start, next_start >= count))
}

/// Pure forward-scan + type-filter + cursor logic, generic over the event source
/// so it is unit-testable with a `Vec<Event>`. `count` is the total event count
/// (the resume cursor is clamped to it). Production passes `events()` +
/// `count_events()`; the O(1) seek of `EventIterator::nth` keeps the real scan at
/// O(max_scan) regardless of `start`.
fn scan_events_forward_filtered<I: Iterator<Item = Event>>(
    source: I,
    start: u64,
    max_scan: u64,
    count: u64,
    types_set: Option<&std::collections::HashSet<EventTypeFilter>>,
) -> ForwardFilteredEventsResponse {
    let scan = max_scan.min(FORWARD_FILTERED_MAX_SCAN);
    let Some((next_start, reached_end)) = bounded_forward_event_cursor(start, scan, count) else {
        return ForwardFilteredEventsResponse {
            events: Vec::new(),
            next_start: start,
            reached_end: false,
        };
    };
    if start >= count {
        return ForwardFilteredEventsResponse {
            events: Vec::new(),
            next_start,
            reached_end,
        };
    }
    let Some(start_usize) = usize::try_from(start).ok() else {
        return ForwardFilteredEventsResponse {
            events: Vec::new(),
            next_start: start,
            reached_end: false,
        };
    };
    let empty_lookup = std::collections::HashMap::new();
    let matched: Vec<(u64, Event)> = source
        .enumerate()
        .skip(start_usize)
        .take(scan as usize)
        .filter(|(_, e)| {
            e.passes_filters(types_set, None, None, None, None, None, &empty_lookup, 0)
        })
        .map(|(i, e)| (i as u64, e))
        .collect();
    ForwardFilteredEventsResponse {
        events: matched,
        next_start,
        reached_end: next_start >= count,
    }
}

#[candid_method(query)]
#[query]
fn get_events_forward_filtered(
    start: u64,
    max_scan: u64,
    types: Option<Vec<EventTypeFilter>>,
) -> ForwardFilteredEventsResponse {
    // NOTE: intentionally NO `data_certificate()` "update call rejected" guard
    // here (unlike `get_events_filtered`). This endpoint is designed to be polled
    // by another canister (rumi_points) via an inter-canister call, which runs in
    // replicated context where `data_certificate()` is `None`; the guard would
    // reject every poll. The scan is O(max_scan)-bounded, so replicated execution
    // is acceptable.
    let types_set: Option<std::collections::HashSet<EventTypeFilter>> = types
        .as_ref()
        .filter(|v| !v.is_empty())
        .map(|v| v.iter().cloned().collect());
    let count = rumi_protocol_backend::storage::count_events();
    scan_events_forward_filtered(events(), start, max_scan, count, types_set.as_ref())
}

/// Build `vault_id → collateral_type` by walking `OpenVault` events.
/// Called only when the `collateral_token` filter is active. Cheap relative
/// to the surrounding event scan since `OpenVault` is a small fraction of
/// total events.
fn build_vault_collateral_lookup() -> std::collections::HashMap<u64, Principal> {
    let mut map = std::collections::HashMap::new();
    for event in events() {
        if let Event::OpenVault { vault, .. } = event {
            map.insert(vault.vault_id, vault.collateral_type);
        }
    }
    map
}

const FILTERED_EVENTS_TTL_NS: u64 = 10 * 1_000_000_000;

thread_local! {
    static FILTERED_EVENTS_CACHE: std::cell::RefCell<
        std::collections::HashMap<u64, (u64, GetEventsFilteredResponse)>
    > = std::cell::RefCell::new(std::collections::HashMap::new());
}

fn filtered_events_cache_key(args: &GetEventsArg, page: u64, page_size: u64) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    page.hash(&mut hasher);
    page_size.hash(&mut hasher);
    args.types.hash(&mut hasher);
    args.principal.hash(&mut hasher);
    args.collateral_token.hash(&mut hasher);
    args.time_range.hash(&mut hasher);
    args.min_size_e8s.hash(&mut hasher);
    hasher.finish()
}

fn read_filtered_events_cache(key: u64, now: u64) -> Option<GetEventsFilteredResponse> {
    FILTERED_EVENTS_CACHE.with(|c| {
        c.borrow().get(&key).and_then(|(at, resp)| {
            if now.saturating_sub(*at) < FILTERED_EVENTS_TTL_NS {
                Some(GetEventsFilteredResponse {
                    total: resp.total,
                    events: resp.events.clone(),
                })
            } else {
                None
            }
        })
    })
}

fn write_filtered_events_cache(key: u64, now: u64, resp: &GetEventsFilteredResponse) {
    FILTERED_EVENTS_CACHE.with(|c| {
        let snapshot = GetEventsFilteredResponse {
            total: resp.total,
            events: resp.events.clone(),
        };
        c.borrow_mut().insert(key, (now, snapshot));
    });
}

/// Legacy entry point for the explorer's per-principal activity feed.
/// Returns up to `MAX_RESULTS` matches in newest-first order. The
/// previous implementation materialised every match before slicing;
/// we now use a bounded ring buffer so memory is O(MAX_RESULTS)
/// regardless of total log length.
///
/// Audit Wave 9a (DOS-003): bounds response size and intermediate
/// memory. The full-log scan complexity is unchanged — for callers
/// that need to walk a very large log without paying that O(N) cost
/// per call, use `get_events_by_principal_paged` to scan a bounded
/// window per call.
#[candid_method(query)]
#[query]
fn get_events_by_principal(principal: Principal) -> Vec<(u64, Event)> {
    if ic_cdk::api::data_certificate().is_none() {
        ic_cdk::trap("update call rejected");
    }

    let mut buf: std::collections::VecDeque<(u64, Event)> =
        std::collections::VecDeque::with_capacity(MAX_EVENTS_BY_PRINCIPAL_LEGACY);
    for (idx, event) in events().enumerate() {
        if !event.is_accrue_interest() && event.involves_principal(&principal) {
            if buf.len() == MAX_EVENTS_BY_PRINCIPAL_LEGACY {
                buf.pop_front();
            }
            buf.push_back((idx as u64, event));
        }
    }
    // Newest-first matches the legacy `.rev().take(MAX_RESULTS)` ordering.
    buf.into_iter().rev().collect()
}

/// Cursor-paginated principal activity feed. Caller passes
/// `scan_start` (event-log index to begin scanning at, inclusive) and
/// `scan_length` (number of log entries to walk in this call, capped
/// at `MAX_SCAN_LENGTH`). The response reports the matches found in
/// that window, the `scan_end` index where the next call should
/// resume, and an `exhausted` flag set true once the scan reaches
/// the current end of the event log.
///
/// Audit Wave 9a (DOS-003): bounds the per-call scan window so a
/// caller paging through a very large log can never trigger an
/// unbounded query — the scan stays under the cycle budget for any
/// log size. Output is also capped at `MAX_OUTPUT_PER_CALL` matches
/// to bound the response payload.
#[candid_method(query)]
#[query]
fn get_events_by_principal_paged(
    principal: Principal,
    scan_start: u64,
    scan_length: u64,
) -> EventsByPrincipalPagedResponse {
    if ic_cdk::api::data_certificate().is_none() {
        ic_cdk::trap("update call rejected");
    }

    let total_events = rumi_protocol_backend::storage::count_events();
    let scan_length = scan_length.min(MAX_EVENTS_BY_PRINCIPAL_SCAN);
    let bounded_cursor = bounded_forward_event_cursor(scan_start, scan_length, total_events);
    let scan_end = bounded_cursor.map(|(next, _)| next).unwrap_or(scan_start);

    let mut events_page: Vec<(u64, Event)> = Vec::new();
    if scan_start < total_events && scan_length > 0 {
        if bounded_cursor.is_some() {
            if let Ok(scan_start_usize) = usize::try_from(scan_start) {
                for (offset, event) in events()
                    .skip(scan_start_usize)
                    .take(scan_length as usize)
                    .enumerate()
                {
                    if !event.is_accrue_interest() && event.involves_principal(&principal) {
                        let idx = scan_start.saturating_add(offset as u64);
                        events_page.push((idx, event));
                        if events_page.len() == MAX_EVENTS_BY_PRINCIPAL_OUTPUT {
                            break;
                        }
                    }
                }
            }
        }
    }

    EventsByPrincipalPagedResponse {
        events: events_page,
        scan_end,
        exhausted: scan_end >= total_events,
        total_events,
    }
}

#[candid_method(query)]
#[query]
fn get_protocol_snapshots(args: GetSnapshotsArg) -> Vec<ProtocolSnapshot> {
    if ic_cdk::api::data_certificate().is_none() {
        ic_cdk::trap("update call rejected");
    }
    const MAX_SNAPSHOTS_PER_QUERY: usize = 2000;
    let Ok(start) = usize::try_from(args.start) else {
        return Vec::new();
    };
    let length = args.length.min(MAX_SNAPSHOTS_PER_QUERY as u64) as usize;

    rumi_protocol_backend::storage::snapshots()
        .skip(start)
        .take(length)
        .collect()
}

#[candid_method(query)]
#[query]
fn get_snapshot_count() -> u64 {
    rumi_protocol_backend::storage::count_snapshots()
}

#[candid_method(query)]
#[query]
fn get_liquidity_status(owner: Principal) -> LiquidityStatus {
    let total_liquidity_provided = read_state(|s| s.total_provided_liquidity_amount());
    let liquidity_pool_share = if total_liquidity_provided == 0 {
        0.0
    } else {
        read_state(|s| {
            (s.get_provided_liquidity(owner) / s.total_provided_liquidity_amount()).to_f64()
        })
    };
    read_state(|s| LiquidityStatus {
        liquidity_provided: s.get_provided_liquidity(owner).to_u64(),
        total_liquidity_provided: s.total_provided_liquidity_amount().to_u64(),
        liquidity_pool_share,
        available_liquidity_reward: s.get_liquidity_returns_of(owner).to_u64(),
        total_available_returns: s.total_available_returns().to_u64(),
    })
}

/// Vault lookup. With `target = Some(principal)` returns every vault
/// owned by that principal (naturally bounded — typical principals own
/// 1-2 vaults; the per-principal index walks at most a few entries).
/// With `target = None` returns the first `MAX_VAULTS_LEGACY_PAGE`
/// vaults by ascending `vault_id`. For full enumeration use
/// `get_vaults_page` with cursoring.
///
/// Audit Wave 9a (DOS-004): the previous `target = None` branch cloned
/// every vault and Candid-encoded the full set — at 10k+ vaults that
/// pushed reply sizes into the megabyte range. The cap bounds the
/// legacy reply; new callers paginate.
#[candid_method(query)]
#[query]
fn get_vaults(target: Option<Principal>) -> Vec<CandidVault> {
    match target {
        Some(target) => read_state(|s| match s.principal_to_vault_ids.get(&target) {
            Some(vault_ids) => vault_ids
                .iter()
                .map(|id| {
                    let vault = s.vault_id_to_vaults.get(id).cloned().unwrap();
                    CandidVault::from_state(vault, s)
                })
                .collect(),
            None => vec![],
        }),
        None => read_state(|s| {
            s.vault_id_to_vaults
                .values()
                .take(MAX_VAULTS_LEGACY_PAGE)
                .cloned()
                .map(|vault| CandidVault::from_state(vault, s))
                .collect::<Vec<CandidVault>>()
        }),
    }
}

/// Owner-authenticated recovery view for borrow mints whose top-level result
/// may have been lost. It exposes only vault, gross raw amount, and phase.
#[candid_method(query)]
#[query]
fn get_my_pending_borrow_mints() -> Vec<rumi_protocol_backend::state::BorrowMintStatus> {
    rumi_protocol_backend::state::pending_borrow_mint_statuses(ic_cdk::caller())
}

/// Owner-authenticated view of durable borrowing-fee outbox rows.
#[candid_method(query)]
#[query]
fn get_my_pending_borrow_fee_mints(
    after_op_nonce: Option<u128>,
    limit: u16,
) -> Result<rumi_protocol_backend::state::BorrowFeeMintRecoveryPage, ProtocolError> {
    rumi_protocol_backend::state::pending_borrow_fee_mint_recovery_page(
        Some(ic_cdk::caller()),
        after_op_nonce,
        limit,
    )
    .map_err(ProtocolError::GenericError)
}

/// Developer-only bounded recovery listing for retained fee outbox rows.
#[candid_method(query)]
#[query]
fn get_pending_borrow_fee_mint_recovery_page(
    after_op_nonce: Option<u128>,
    limit: u16,
) -> Result<rumi_protocol_backend::state::BorrowFeeMintRecoveryPage, ProtocolError> {
    if ic_cdk::caller() != rumi_protocol_backend::state::read_state(|s| s.developer_principal)
        || ic_cdk::caller() == Principal::anonymous()
    {
        return Err(ProtocolError::CallerNotOwner);
    }
    rumi_protocol_backend::state::pending_borrow_fee_mint_recovery_page(None, after_op_nonce, limit)
        .map_err(ProtocolError::GenericError)
}

/// Developer-only paginated view of retained treasury-interest mint rows.
/// Each item includes the complete pinned ledger tuple and current phase.
#[candid_method(query)]
#[query]
fn get_pending_treasury_interest_mint_recovery_page(
    after_op_nonce: Option<u128>,
    limit: u16,
) -> Result<rumi_protocol_backend::treasury::TreasuryInterestMintRecoveryPage, ProtocolError> {
    let caller = ic_cdk::caller();
    if caller == Principal::anonymous()
        || caller != rumi_protocol_backend::state::read_state(|s| s.developer_principal)
    {
        return Err(ProtocolError::CallerNotOwner);
    }
    rumi_protocol_backend::treasury::treasury_interest_mint_recovery_page(
        after_op_nonce,
        limit,
    ).map_err(ProtocolError::GenericError)
}

/// Reconcile a held treasury-interest mint only from a positive exact ICRC-3
/// block. No mint is submitted by this recovery method.
#[candid_method(update)]
#[update]
async fn reconcile_pending_treasury_interest_mint_from_block(
    op_nonce: u128,
    candidate_block_index: u64,
) -> Result<(), ProtocolError> {
    rumi_protocol_backend::treasury::reconcile_treasury_interest_mint_from_block(
        op_nonce,
        candidate_block_index,
    ).await.map_err(ProtocolError::GenericError)
}

/// Developer-only bounded recovery for a held Treasury-interest mint. Each
/// call advances at most one direct ICRC-3 page or performs one proof-backed
/// transition; no recovery call resends the old tuple.
#[candid_method(update)]
#[update]
async fn advance_pending_treasury_interest_mint_recovery(
    op_nonce: u128,
) -> Result<(), ProtocolError> {
    rumi_protocol_backend::treasury::advance_pending_treasury_interest_mint_recovery(
        op_nonce,
    ).await.map_err(ProtocolError::GenericError)
}

/// Developer-only paginated view of exact Treasury-directed CK stablecoin
/// transfer obligations and their current recovery phase.
#[candid_method(query)]
#[query]
fn get_pending_treasury_stable_transfer_recovery_page(
    after_source: Option<rumi_protocol_backend::state::TreasuryStableTransferSource>, limit: u16,
) -> Result<rumi_protocol_backend::treasury::TreasuryStableTransferRecoveryPage, ProtocolError> {
    let caller = ic_cdk::caller();
    if caller == Principal::anonymous()
        || caller != rumi_protocol_backend::state::read_state(|s| s.developer_principal) {
        return Err(ProtocolError::CallerNotOwner);
    }
    rumi_protocol_backend::treasury::treasury_stable_transfer_recovery_page(after_source, limit)
        .map_err(ProtocolError::GenericError)
}

/// Developer-authorized config resolution or one bounded exact-receipt scan
/// step. This never changes or blindly retries a frozen transfer tuple.
#[candid_method(update)]
#[update]
async fn advance_pending_treasury_stable_transfer_recovery(op_nonce: u128) -> Result<(), ProtocolError> {
    rumi_protocol_backend::treasury::advance_pending_treasury_stable_transfer_recovery(
        op_nonce, ic_cdk::caller(),
    ).await.map_err(ProtocolError::GenericError)
}

#[candid_method(update)]
#[update]
fn resolve_pending_treasury_stable_transfer(op_nonce: u128) -> Result<(), ProtocolError> {
    rumi_protocol_backend::treasury::resolve_pending_treasury_stable_transfer(
        op_nonce, ic_cdk::caller(),
    ).map_err(ProtocolError::GenericError)
}

/// Retry a retained borrowing-fee mint with its original ledger tuple, or
/// retry its idempotent treasury deposit notification.
#[candid_method(update)]
#[update]
async fn retry_pending_borrow_fee_mint(borrow_op_nonce: u128) -> Result<(), ProtocolError> {
    validate_authenticated_not_frozen()?;
    check_postcondition(
        rumi_protocol_backend::vault::retry_pending_borrow_fee_mint(borrow_op_nonce).await,
    )
}

/// Bind a formerly missing treasury destination after explicit developer
/// review, then dispatch the tuple created by this one-time binding.
#[candid_method(update)]
#[update]
async fn bind_and_retry_missing_borrow_fee_treasury(
    borrow_op_nonce: u128,
) -> Result<(), ProtocolError> {
    validate_authenticated_not_frozen()?;
    check_postcondition(
        rumi_protocol_backend::vault::bind_and_retry_missing_borrow_fee_treasury(
            borrow_op_nonce,
        )
        .await,
    )
}

/// Reconcile an ambiguous borrowing-fee mint from an exact ICRC-3 block.
#[candid_method(update)]
#[update]
async fn reconcile_pending_borrow_fee_mint_from_block(
    borrow_op_nonce: u128,
    candidate_block_index: u64,
) -> Result<(), ProtocolError> {
    validate_authenticated_not_frozen()?;
    check_postcondition(
        rumi_protocol_backend::vault::reconcile_pending_borrow_fee_mint_from_block(
            borrow_op_nonce,
            candidate_block_index,
        )
        .await,
    )
}

/// Reconcile an ambiguous borrow only from a positive, exact ICRC-3 mint
/// receipt. Candidate indexes are untrusted and checked against the journal.
#[candid_method(update)]
#[update]
async fn reconcile_pending_borrow_mint_from_block(
    vault_id: u64,
    candidate_block_index: u64,
) -> Result<SuccessWithFee, ProtocolError> {
    validate_authenticated_not_frozen()?;
    check_postcondition(
        rumi_protocol_backend::vault::reconcile_pending_borrow_mint_from_block(
            vault_id,
            candidate_block_index,
        )
        .await,
    )
}

/// Continue a bounded fixed-tip ICRC-3 recovery for one pending borrow mint.
/// Caller supplies only the vault ID; the persisted journal defines all evidence.
#[candid_method(update)]
#[update]
async fn advance_pending_borrow_mint_recovery(vault_id: u64) -> Result<(), ProtocolError> {
    validate_authenticated_not_frozen()?;
    check_postcondition(
        rumi_protocol_backend::vault::advance_pending_borrow_mint_recovery(vault_id).await,
    )
}

/// Paginated vault enumeration. Returns vaults with `vault_id >= start_id`
/// up to `limit` entries (capped at `MAX_VAULTS_PAGE_LIMIT`), ordered
/// ascending by `vault_id`. `next_start_id` is `Some(id)` when more
/// vaults remain past this page, `None` when the end of the map is
/// reached.
///
/// Audit Wave 9a (DOS-004): replaces unbounded `get_all_vaults` /
/// `get_vaults(None)` reads with a cursor-based page so single-call
/// reply size and instructions stay bounded at any TVL.
#[candid_method(query)]
#[query]
fn get_vaults_page(start_id: u64, limit: u64) -> VaultsPageResponse {
    let limit = limit.min(MAX_VAULTS_PAGE_LIMIT) as usize;

    read_state(|s| {
        let mut iter = s.vault_id_to_vaults.range(start_id..);
        let mut vaults = Vec::with_capacity(limit);
        for (_, vault) in iter.by_ref().take(limit) {
            vaults.push(CandidVault::from_state(vault.clone(), s));
        }
        let next_start_id = iter.next().map(|(id, _)| *id);
        VaultsPageResponse {
            vaults,
            next_start_id,
        }
    })
}

/// Total vault count (open + closed). Used by the explorer to size
/// pagination controls without fetching the full vault list. Audit
/// Wave 9a (DOS-004) companion to `get_vaults_page`.
#[candid_method(query)]
#[query]
fn get_vault_count() -> u64 {
    read_state(|s| s.vault_id_to_vaults.len() as u64)
}

// Vault related operations
#[candid_method(update)]
#[update]
async fn redeem_icp(icusd_amount: u64) -> Result<SuccessWithFee, ProtocolError> {
    validate_call().await?;
    // Wave-9 RED-003 / RED-101: gate the ICP redemption path on protocol mode,
    // matching redeem_collateral. This endpoint was the RED-003 fix's blind spot
    // (it reaches the same collateral-seizing path via vault::redeem_icp ->
    // vault::redeem_collateral). Defense in depth alongside the shared
    // vault-module gate now in vault::redeem_collateral.
    validate_mode()?;
    check_postcondition(rumi_protocol_backend::vault::redeem_icp(icusd_amount).await)
}

/// Generic collateral redemption: burn icUSD and receive any collateral type.
/// `redeem_icp` remains as a convenience wrapper for ICP specifically.
#[candid_method(update)]
#[update]
async fn redeem_collateral(
    collateral_type: Principal,
    icusd_amount: u64,
) -> Result<SuccessWithFee, ProtocolError> {
    validate_call().await?;
    // Wave-9 RED-003: gate redemption on protocol mode. ReadOnly auto-latches
    // when total collateral ratio drops below 100% (Wave-1) or when the
    // deficit account crosses the configured threshold (Wave-8e LIQ-005);
    // both are insolvency signals where further redemption would deepen the
    // bad-debt position by extracting collateral from a protocol that
    // already owes more than it holds.
    validate_mode()?;
    // The vault path refreshes and validates every eligible collateral that
    // participates in the global health sort. Refreshing only the caller's
    // requested type here could leave a stale competing asset at the front.
    check_postcondition(
        rumi_protocol_backend::vault::redeem_collateral(collateral_type, icusd_amount).await,
    )
}

#[candid_method(query)]
#[query]
fn get_redemption_rate() -> f64 {
    read_state(|s| {
        let icp_ct = s.icp_collateral_type();
        s.get_redemption_fee_for(&icp_ct, ICUSD::from(100_000_000))
            .to_f64()
    })
}

/// Snapshot the exact consecutive collateral runs the backend would consume,
/// ordered by the vault CR label's underlying health shade.
#[candid_method(query)]
#[query]
fn get_redemption_queue() -> RedemptionQueue {
    rumi_protocol_backend::vault::get_redemption_queue()
}

/// Cached-price redemption preview. It is advisory only and can include stale
/// prices; execution requires `prepare_redemption_offer` followed by the normal
/// explicitly quoted submit path.
#[candid_method(query)]
#[query]
fn get_redemption_preview(amount_e8s: u64) -> RedemptionPreview {
    rumi_protocol_backend::vault::get_redemption_preview(amount_e8s)
}

/// Quote a single-collateral redemption against the first currently eligible run.
/// Price age is explicit; submission refreshes and revalidates priority and payout.
#[candid_method(query)]
#[query]
fn get_redemption_quote(amount_e8s: u64) -> Result<RedemptionQuote, RedemptionError> {
    rumi_protocol_backend::vault::get_redemption_quote(amount_e8s)
}

/// Refresh stale candidate prices and return a current queue/offer without
/// approving or pulling icUSD. A fresh queue is preserved when the requested
/// amount itself cannot be quoted.
#[candid_method(update)]
#[update]
async fn prepare_redemption_offer(
    amount_e8s: u64,
) -> Result<PreparedRedemptionOffer, RedemptionOfferRefreshError> {
    rumi_protocol_backend::vault::prepare_redemption_offer(amount_e8s).await
}

/// Return the caller's outstanding icUSD refund claims, including claims held
/// after the bounded automatic retry window. This is visibility only; held
/// claims require manual recovery and are not guaranteed automatic delivery.
#[candid_method(query)]
#[query]
fn get_my_pending_icusd_refunds() -> Vec<PendingIcusdRefundView> {
    let caller = ic_cdk::caller();
    read_state(|s| {
        s.pending_refunds
            .iter()
            .filter(|(_, refund)| pending_refund_visible_to(refund.user, caller))
            .map(|(burn_block_index, refund)| PendingIcusdRefundView {
                burn_block_index: *burn_block_index,
                amount_e8s: refund.amount_e8s,
                retry_count: refund.retry_count,
                held_for_manual_retry: refund.retry_count
                    >= rumi_protocol_backend::MAX_PENDING_RETRIES,
            })
            .collect()
    })
}

#[cfg(test)]
mod pending_icusd_refund_visibility_tests {
    use super::pending_refund_visible_to;
    use candid::Principal;

    #[test]
    fn refund_claims_are_visible_only_to_their_owner() {
        let owner = Principal::from_slice(&[1]);
        let other = Principal::from_slice(&[2]);
        assert!(pending_refund_visible_to(owner, owner));
        assert!(!pending_refund_visible_to(owner, other));
    }
}

/// Redeem against one collateral run with an explicit expected token and strict
/// minimum net payout. The reply says payout is queued, not ledger-delivered.
#[candid_method(update)]
#[update]
async fn redeem_quoted(request: RedeemQuotedRequest) -> Result<RedemptionResult, RedemptionError> {
    validate_call().await.map_err(RedemptionError::from)?;
    validate_mode().map_err(RedemptionError::from)?;
    check_postcondition(rumi_protocol_backend::vault::redeem_quoted(request).await)
}

#[candid_method(update)]
#[update]
async fn open_vault(
    _collateral_amount: u64,
    _collateral_type: Option<Principal>,
) -> Result<OpenVaultSuccess, ProtocolError> {
    Err(ProtocolError::TemporarilyUnavailable(
        "this endpoint is disabled; use open_vault_v2 with a client operation ID".into(),
    ))
}

#[candid_method(update)]
#[update]
async fn open_vault_v2(args: rumi_protocol_backend::vault::OpenVaultV2Args) -> Result<OpenVaultSuccess, ProtocolError> {
    let caller = ic_cdk::api::caller();
    if has_recoverable_vault_operation(caller, args.operation_id) {
        validate_authenticated_not_frozen()?;
    } else {
        validate_call().await?;
    }
    check_postcondition(rumi_protocol_backend::vault::open_vault_v2(args).await)
}

/// Compound open vault + borrow in a single canister call.
/// Allows Oisy / ICRC-112 wallets to batch approve + this call into one popup.
#[candid_method(update)]
#[update]
async fn open_vault_and_borrow(
    _collateral_amount: u64,
    _borrow_amount: u64,
    _collateral_type: Option<Principal>,
) -> Result<OpenVaultSuccess, ProtocolError> {
    Err(ProtocolError::TemporarilyUnavailable(
        "this endpoint is disabled; use open_vault_and_borrow_v2 with a client operation ID".into(),
    ))
}

#[candid_method(update)]
#[update]
async fn open_vault_and_borrow_v2(args: rumi_protocol_backend::vault::OpenVaultAndBorrowV2Args) -> Result<OpenVaultSuccess, ProtocolError> {
    let caller = ic_cdk::api::caller();
    if has_recoverable_vault_operation(caller, args.operation_id) {
        validate_authenticated_not_frozen()?;
    } else {
        validate_call().await?;
        validate_mode()?;
        validate_freshness_for_collateral(args.collateral_type).await?;
    }
    check_postcondition(rumi_protocol_backend::vault::open_vault_and_borrow_v2(args).await)
}

#[candid_method(query)]
#[query]
fn get_vault_operation_status() -> Result<rumi_protocol_backend::state::VaultOperationStatus, ProtocolError> {
    let caller = ic_cdk::api::caller();
    if caller == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    Ok(rumi_protocol_backend::state::read_state(|s| s.vault_operation_status(caller)))
}

#[candid_method(update)]
#[update]
fn ack_vault_operation(arg: rumi_protocol_backend::vault::VaultOperationIdArg) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::api::caller();
    if caller == Principal::anonymous() {
        return Err(ProtocolError::GenericError("anonymous caller cannot ACK a vault operation".into()));
    }
    mutate_state(|s| {
        let add_margin = s.vault_collateral_pull_journals.get(&caller).is_some_and(|j|
            j.operation_id == arg.operation_id && matches!(j.request,
                rumi_protocol_backend::state::VaultCollateralPullRequest::AddMargin { .. }));
        if add_margin {
            rumi_protocol_backend::event::record_vault_add_margin_acknowledged(s, caller, arg.operation_id)
        } else { s.acknowledge_vault_operation(caller, arg.operation_id) }
    }).map_err(ProtocolError::GenericError)
}

/// Cancellation is a synchronous caller-owned sequence fence. Do not acquire
/// GuardPrincipal: the delayed original request can hold it during preflight.
#[candid_method(update)]
#[update]
fn cancel_vault_operation(
    arg: rumi_protocol_backend::vault::VaultOperationCancelArg,
) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::caller();
    if caller == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    check_postcondition(mutate_state(|state| {
        rumi_protocol_backend::event::record_vault_operation_cancelled(
            state,
            caller,
            arg.operation_id,
            arg.request,
        )
    }))
}
/// Positive-only recovery for an ambiguous collateral transfer_from. The
/// ledger-global block index is a candidate; the backend fetches and checks
/// the direct block against the authenticated caller's pinned journal.
#[candid_method(update)]
#[update]
async fn reconcile_vault_collateral_pull_from_block(
    arg: rumi_protocol_backend::vault::VaultOperationIdArg,
    block_index: u64,
) -> Result<(), ProtocolError> {
    validate_authenticated_not_frozen()?;
    check_postcondition(
        rumi_protocol_backend::vault::reconcile_vault_collateral_pull_from_block(
            arg.operation_id,
            block_index,
        )
        .await,
    )
}

#[candid_method(update)]
#[update]
async fn borrow_from_vault(arg: VaultArg) -> Result<SuccessWithFee, ProtocolError> {
    let caller = ic_cdk::api::caller();
    validate_authenticated_not_frozen()?;
    // Exact retries resolve the durable journal and must not be blocked by
    // changed mode/CR/caps or unavailable price refresh after the mint was
    // sent. The internal path still authenticates journal owner and exact
    // amount. Frozen state and anonymous-caller policy remain in force.
    let has_owned_pending_journal = rumi_protocol_backend::state::read_state(|state| {
        has_owned_pending_borrow_in_state(state, caller, arg.vault_id)
    });
    if !has_owned_pending_journal {
        validate_call().await?;
        validate_mode()?;
        // ORACLE-001: refresh this vault's collateral price before a new borrow.
        validate_freshness_for_vault(arg.vault_id).await?;
    }
    check_postcondition(rumi_protocol_backend::vault::borrow_from_vault(arg).await)
}

#[candid_method(update)]
#[update]
async fn repay_to_vault(arg: VaultArg) -> Result<u64, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::vault::repay_to_vault(arg).await)
}

/// Replicated quote only; no debit or vault mutation.
#[candid_method(update)]
#[update]
async fn get_three_usd_repayment_quote(vault_id: u64, max_three_usd_e8s: u64) -> Result<rumi_protocol_backend::three_usd_repayment::ThreeUsdRepaymentQuote, ProtocolError> {
    rumi_protocol_backend::three_usd_repayment::quote(vault_id, max_three_usd_e8s).await
}

#[candid_method(update)]
#[update]
async fn repay_to_vault_with_three_usd(arg: rumi_protocol_backend::three_usd_repayment::ThreeUsdRepaymentArg) -> Result<rumi_protocol_backend::three_usd_repayment::ThreeUsdRepaymentReceipt, ProtocolError> {
    validate_authenticated_not_frozen()?;
    check_postcondition(rumi_protocol_backend::three_usd_repayment::execute(arg).await)
}

#[candid_method(query)]
#[query]
fn get_my_three_usd_repayment() -> Option<rumi_protocol_backend::three_usd_repayment::ThreeUsdRepaymentReceipt> {
    read_state(|s| s.three_usd_repayments.get(&ic_cdk::caller()).map(|j| j.receipt.clone()))
}

#[candid_method(update)]
#[update]
async fn reconcile_three_usd_repayment(operation_id: u64, block_index: candid::Nat) -> Result<rumi_protocol_backend::three_usd_repayment::ThreeUsdRepaymentReceipt, ProtocolError> {
    if ic_cdk::caller() == Principal::anonymous() { return Err(ProtocolError::AnonymousCallerNotAllowed); }
    check_postcondition(rumi_protocol_backend::three_usd_repayment::reconcile(operation_id, block_index).await)
}

/// Repay vault debt using ckUSDT or ckUSDC (1:1 with icUSD)
#[candid_method(update)]
#[update]
async fn repay_to_vault_with_stable(arg: VaultArgWithToken) -> Result<u64, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::vault::repay_to_vault_with_stable(arg).await)
}

#[candid_method(update)]
#[update]
async fn add_margin_to_vault(arg: VaultArg) -> Result<u64, ProtocolError> {
    let _ = arg;
    Err(ProtocolError::TemporarilyUnavailable(
        "this endpoint is disabled; use add_margin_to_vault_v2 with a client operation ID".into(),
    ))
}

#[candid_method(update)]
#[update]
async fn add_margin_to_vault_v2(args: rumi_protocol_backend::vault::AddMarginV2Args) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::api::caller();
    if has_recoverable_vault_operation(caller, args.operation_id) {
        validate_authenticated_not_frozen()?;
    } else {
        validate_call().await?;
    }
    check_postcondition(rumi_protocol_backend::vault::add_margin_to_vault_v2(args).await)
}

// ─── Push-deposit endpoints (Oisy wallet integration) ───

/// Get the deposit account for the caller. The user transfers collateral here,
/// then calls open_vault_with_deposit or add_margin_with_deposit.
#[candid_method(query)]
#[query]
fn get_deposit_account(
    _collateral_type: Option<Principal>,
) -> icrc_ledger_types::icrc1::account::Account {
    let caller = ic_cdk::caller();
    rumi_protocol_backend::management::get_deposit_account_for(&caller)
}

/// Open a vault using funds already deposited to the caller's deposit account.
/// Use this instead of open_vault when the wallet cannot do ICRC-2 approve (e.g., Oisy).
#[candid_method(update)]
#[update]
async fn open_vault_with_deposit(
    borrow_amount: u64,
    collateral_type: Option<Principal>,
) -> Result<OpenVaultSuccess, ProtocolError> {
    let caller = ic_cdk::caller();
    if caller == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    let retry_collateral_type = read_state(|s| {
        s.push_sweep_journals.get(&caller).and_then(|journal| {
            match &journal.request {
                rumi_protocol_backend::state::PushSweepRequest::OpenVault {
                    collateral_type: saved_collateral_type,
                    borrow_amount_raw,
                } if *borrow_amount_raw == borrow_amount
                    && collateral_type.map_or(true, |provided| provided == *saved_collateral_type) =>
                {
                    Some(*saved_collateral_type)
                }
                _ => None,
            }
        })
    });
    let exact_sweep_retry = retry_collateral_type.is_some();
    let allow_initial_borrow = if exact_sweep_retry {
        validate_not_frozen()?;
        if borrow_amount == 0 {
            true
        } else {
            // Settle the proven collateral sweep even when the optional borrow
            // leg is currently inadmissible. The core reports that borrow as
            // deferred after it records the vault credit.
            validate_call().await.is_ok()
                && validate_mode().is_ok()
                && validate_freshness_for_collateral(retry_collateral_type).await.is_ok()
        }
    } else {
        validate_call().await?;
        validate_mode()?;
        // ORACLE-001: refresh the (possibly non-ICP) collateral price before minting.
        validate_freshness_for_collateral(collateral_type).await?;
        true
    };
    check_postcondition(
        rumi_protocol_backend::vault::open_vault_with_deposit(
            borrow_amount,
            collateral_type,
            allow_initial_borrow,
        )
        .await,
    )
}

/// Add margin to a vault using funds already deposited to the caller's deposit account.
/// Use this instead of add_margin_to_vault when the wallet cannot do ICRC-2 approve.
#[candid_method(update)]
#[update]
async fn add_margin_with_deposit(vault_id: u64) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::caller();
    if caller == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    let exact_sweep_retry = read_state(|s| {
        s.push_sweep_journals.get(&caller).is_some_and(|journal| {
            journal.request
                == (rumi_protocol_backend::state::PushSweepRequest::AddMargin { vault_id })
        })
    });
    if exact_sweep_retry {
        validate_not_frozen()?;
    } else {
        validate_call().await?;
    }
    check_postcondition(rumi_protocol_backend::vault::add_margin_with_deposit(vault_id).await)
}

#[candid_method(update)]
#[update]
async fn close_vault(vault_id: u64) -> Result<Option<u64>, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::vault::close_vault(vault_id).await)
}

// Add the new withdraw collateral endpoint
#[candid_method(update)]
#[update]
async fn withdraw_collateral(vault_id: u64) -> Result<u64, ProtocolError> {
    validate_withdrawal_call(vault_id, true).await?;
    check_postcondition(rumi_protocol_backend::vault::withdraw_collateral(vault_id).await)
}

#[candid_method(update)]
#[update]
async fn withdraw_partial_collateral(
    arg: rumi_protocol_backend::vault::VaultArg,
) -> Result<u64, ProtocolError> {
    validate_withdrawal_call(arg.vault_id, true).await?;
    check_postcondition(
        rumi_protocol_backend::vault::withdraw_partial_collateral(arg.vault_id, arg.amount).await,
    )
}

#[candid_method(update)]
#[update]
async fn withdraw_and_close_vault(vault_id: u64) -> Result<Option<u64>, ProtocolError> {
    validate_withdrawal_call(vault_id, false).await?;
    check_postcondition(rumi_protocol_backend::vault::withdraw_and_close_vault(vault_id).await)
}

/// Compound repay + withdraw + close in a single canister call.
/// Saves one Oisy consent screen for users closing borrowed vaults.
#[candid_method(update)]
#[update]
async fn repay_and_close_vault(
    arg: VaultArg,
) -> Result<rumi_protocol_backend::vault::RepayAndCloseSuccess, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::vault::repay_and_close_vault(arg).await)
}

// Add the new liquidate vault endpoint
#[candid_method(update)]
#[update]
async fn liquidate_vault(vault_id: u64) -> Result<SuccessWithFee, ProtocolError> {
    validate_call().await?;
    validate_liquidation_not_frozen()?;
    validate_price_for_liquidation()?;
    validate_freshness_for_vault(vault_id).await?;
    check_postcondition(rumi_protocol_backend::vault::liquidate_vault(vault_id).await)
}

// Add the new partial repay vault endpoint
#[candid_method(update)]
#[update]
async fn partial_repay_to_vault(arg: VaultArg) -> Result<u64, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::vault::partial_repay_to_vault(arg).await)
}

// Partial liquidation with icUSD
#[candid_method(update)]
#[update]
async fn liquidate_vault_partial(arg: VaultArg) -> Result<SuccessWithFee, ProtocolError> {
    validate_call().await?;
    validate_liquidation_not_frozen()?;
    validate_price_for_liquidation()?;
    validate_freshness_for_vault(arg.vault_id).await?;
    check_postcondition(
        rumi_protocol_backend::vault::liquidate_vault_partial(arg.vault_id, arg.amount).await,
    )
}

/// Liquidate a vault using ckUSDT or ckUSDC (1:1 with icUSD)
#[update]
#[candid_method(update)]
async fn liquidate_vault_partial_with_stable(
    arg: VaultArgWithToken,
) -> Result<SuccessWithFee, ProtocolError> {
    validate_call().await?;
    validate_liquidation_not_frozen()?;
    validate_price_for_liquidation()?;
    validate_freshness_for_vault(arg.vault_id).await?;
    check_postcondition(
        rumi_protocol_backend::vault::liquidate_vault_partial_with_stable(
            arg.vault_id,
            arg.amount,
            arg.token_type,
        )
        .await,
    )
}

// Stability Pool Integration - allows stability pool to execute liquidations
#[update]
#[candid_method(update)]
async fn stability_pool_liquidate(
    vault_id: u64,
    max_debt_to_liquidate: u64,
) -> Result<StabilityPoolLiquidationResult, ProtocolError> {
    validate_call().await?;
    validate_liquidation_not_frozen()?;
    validate_price_for_liquidation()?;
    validate_freshness_for_vault(vault_id).await?;
    // Native-XRP collateral is claim-based. THIS path cannot settle an XrpClaim
    // (it would strand the seized XRP and burn SP depositors), so reject
    // native-XRP here. Native-XRP absorption goes through the dedicated flow
    // (stability_pool_preflight_xrp_absorb + stability_pool_liquidate_xrp_vault),
    // and external liquidators through liquidate_vault_partial /
    // partial_liquidate_vault.
    if rumi_protocol_backend::vault::vault_is_native_xrp(vault_id) {
        return Err(ProtocolError::GenericError(
            "Native-XRP collateral is liquidated manually (claim-based), not via the stability pool or bot".to_string(),
        ));
    }
    let caller = ic_cdk::api::caller();

    // Authorization: only the registered stability pool canister can call this
    let is_stability_pool =
        read_state(|s| s.stability_pool_canister.map_or(false, |sp| sp == caller));
    if !is_stability_pool {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered stability pool canister".to_string(),
        ));
    }

    // Get vault info and validate it's liquidatable
    let (vault, collateral_price_usd, liquidatable_debt, collateral_available) = read_state(|s| {
        match s.vault_id_to_vaults.get(&vault_id) {
            Some(vault) => {
                // Per-collateral price lookup
                let price = s
                    .get_collateral_price_decimal(&vault.collateral_type)
                    .ok_or("No price available for this collateral type")?;
                let collateral_price_usd = UsdIcp::from(price);
                let ratio =
                    rumi_protocol_backend::compute_collateral_ratio(vault, collateral_price_usd, s);

                let min_ratio = s.get_min_liquidation_ratio_for(&vault.collateral_type);
                if ratio >= min_ratio {
                    return Err(format!(
                        "Vault #{} is not liquidatable. Current ratio: {:.2}%, minimum: {:.2}%",
                        vault_id,
                        ratio.to_f64() * 100.0,
                        min_ratio.to_f64() * 100.0
                    ));
                }

                // LIQ-0XX: single shared decision point (dust-vault full-close,
                // recovery/partial cap, capped by the SP's requested
                // `max_debt_to_liquidate`, min floor, LIQ-003 round-up) so a
                // dust vault's recommendation isn't silently zero here.
                let actual_liquidatable_debt = s.effective_liquidation_amount(
                    vault,
                    collateral_price_usd,
                    Some(max_debt_to_liquidate.into()),
                );

                // Calculate collateral that will be seized (debt + liquidation bonus)
                let liquidation_bonus = s.get_liquidation_bonus_for(&vault.collateral_type);
                let icp_equivalent = actual_liquidatable_debt / collateral_price_usd;
                let collateral_with_bonus = icp_equivalent * liquidation_bonus;
                let collateral_to_seize =
                    collateral_with_bonus.min(ICP::from(vault.collateral_amount));

                Ok((
                    vault.clone(),
                    collateral_price_usd,
                    actual_liquidatable_debt,
                    collateral_to_seize,
                ))
            }
            None => Err(format!("Vault #{} not found", vault_id)),
        }
    })
    .map_err(|e| ProtocolError::GenericError(e))?;

    if liquidatable_debt == ICUSD::new(0) {
        return Err(ProtocolError::GenericError(
            "No liquidatable debt available".to_string(),
        ));
    }

    // Execute the liquidation using existing logic
    let result =
        rumi_protocol_backend::vault::liquidate_vault_partial(vault_id, liquidatable_debt.to_u64())
            .await?;

    // Return structured result for stability pool
    Ok(StabilityPoolLiquidationResult {
        success: true,
        vault_id,
        liquidated_debt: liquidatable_debt.to_u64(),
        collateral_received: collateral_available.to_u64(),
        collateral_type: vault.collateral_type.to_string(),
        block_index: result.block_index,
        fee: result.fee_amount_paid,
        collateral_price_e8s: collateral_price_usd.to_e8s(),
    })
}

/// Called by the stability pool after it has already burned icUSD (via 3pool atomic burn).
/// Writes down the vault's debt and releases proportional collateral to the caller.
/// Only callable by the registered stability pool canister.
///
/// Wave-8d LIQ-004 Phase 2: `proof` is required. The SP must pass an
/// ICRC-3 burn block index pointing at a real burn on the icUSD ledger;
/// the backend verifies the block matches the expected memo, amount, and
/// `from` account before accepting the writedown.
#[update]
#[candid_method(update)]
async fn stability_pool_liquidate_debt_burned(
    vault_id: u64,
    icusd_burned_e8s: u64,
    proof: rumi_protocol_backend::icrc3_proof::SpWritedownProof,
) -> Result<StabilityPoolLiquidationResult, ProtocolError> {
    validate_call().await?;
    validate_liquidation_not_frozen()?;
    validate_price_for_liquidation()?;
    validate_freshness_for_vault(vault_id).await?;
    // Native-XRP collateral is claim-based. THIS path cannot settle an XrpClaim
    // (it would strand the seized XRP and burn SP depositors), so reject
    // native-XRP here. Native-XRP absorption goes through the dedicated flow
    // (stability_pool_preflight_xrp_absorb + stability_pool_liquidate_xrp_vault),
    // and external liquidators through liquidate_vault_partial /
    // partial_liquidate_vault.
    if rumi_protocol_backend::vault::vault_is_native_xrp(vault_id) {
        return Err(ProtocolError::GenericError(
            "Native-XRP collateral is liquidated manually (claim-based), not via the stability pool or bot".to_string(),
        ));
    }
    let caller = ic_cdk::api::caller();

    let is_stability_pool =
        read_state(|s| s.stability_pool_canister.map_or(false, |sp| sp == caller));
    if !is_stability_pool {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered stability pool canister".to_string(),
        ));
    }

    rumi_protocol_backend::vault::liquidate_vault_debt_already_burned(
        vault_id,
        icusd_burned_e8s,
        caller,
        None,
        None,
        proof,
    )
    .await
}

async fn verify_sp_icusd_burn_proof(
    vault_id: u64,
    icusd_burned_e8s: u64,
    caller: Principal,
    proof: &rumi_protocol_backend::icrc3_proof::SpWritedownProof,
) -> Result<(), ProtocolError> {
    use rumi_protocol_backend::icrc3_proof::{ProofExpectations, SpProofLedger};

    if proof.ledger_kind != SpProofLedger::IcusdBurn {
        return Err(ProtocolError::GenericError(
            "chain SP liquidation requires an icUSD burn proof".to_string(),
        ));
    }
    if read_state(|s| {
        s.consumed_writedown_proofs
            .contains(&(proof.ledger_kind, proof.block_index))
    }) {
        return Err(ProtocolError::GenericError(format!(
            "SP writedown proof replay rejected: ({:?}, block {}) already consumed",
            proof.ledger_kind, proof.block_index
        )));
    }
    let ledger_principal = read_state(|s| s.icusd_ledger_principal);
    if ledger_principal == Principal::anonymous() {
        return Err(ProtocolError::GenericError(
            "icUSD ledger is not configured".to_string(),
        ));
    }

    let expectations = ProofExpectations {
        ledger_kind: proof.ledger_kind,
        expected_amount_e8s: icusd_burned_e8s,
        sp_principal: caller,
        reserves_account: icrc_ledger_types::icrc1::account::Account {
            owner: ic_cdk::id(),
            subaccount: Some(
                rumi_protocol_backend::management::protocol_3usd_reserves_subaccount(),
            ),
        },
        vault_id_memo: vault_id,
    };
    if let Err(err) = rumi_protocol_backend::icrc3_proof::fetch_and_validate_block(
        ledger_principal,
        proof.block_index,
        &expectations,
    )
    .await
    {
        return Err(ProtocolError::GenericError(format!(
            "SP writedown proof verification failed: {}",
            err
        )));
    }
    if proof.vault_id_memo != vault_id {
        return Err(ProtocolError::GenericError(format!(
            "SP writedown proof vault_id_memo {} does not match call vault_id {}",
            proof.vault_id_memo, vault_id
        )));
    }
    Ok(())
}

fn chain_sp_absorb_result_from_stored(
    stored: rumi_protocol_backend::state::StoredChainSpAbsorbResult,
) -> ChainStabilityPoolLiquidationResult {
    ChainStabilityPoolLiquidationResult {
        success: true,
        vault_id: stored.vault_id,
        chain_id: stored.chain_id,
        liquidated_debt_e8s: stored.liquidated_debt_e8s,
        collateral_received_native: stored.collateral_received_native,
        claim_id: stored.claim_id,
        custody_address: stored.custody_address,
        block_index: stored.block_index,
        collateral_price_e8s: stored.collateral_price_e8s,
    }
}

fn stored_chain_sp_absorb_matches_retry(
    stored: &rumi_protocol_backend::state::StoredChainSpAbsorbResult,
    vault_id: u64,
    icusd_burned_e8s: u64,
    caller: Principal,
    proof: &rumi_protocol_backend::icrc3_proof::SpWritedownProof,
) -> bool {
    proof.ledger_kind == rumi_protocol_backend::icrc3_proof::SpProofLedger::IcusdBurn
        && proof.vault_id_memo == vault_id
        && stored.caller == caller
        && stored.vault_id == vault_id
        && stored.icusd_burned_e8s == icusd_burned_e8s
        && stored.block_index == proof.block_index
}

fn record_sp_chain_absorb_result_bounded(
    state: &mut State,
    proof_key: (rumi_protocol_backend::icrc3_proof::SpProofLedger, u64),
    stored: rumi_protocol_backend::state::StoredChainSpAbsorbResult,
) {
    state
        .sp_chain_absorb_results_by_proof
        .insert(proof_key, stored);
    while state.sp_chain_absorb_results_by_proof.len()
        > rumi_protocol_backend::state::MAX_SP_CHAIN_ABSORB_RESULTS_BY_PROOF
    {
        let Some(oldest_key) = state
            .sp_chain_absorb_results_by_proof
            .keys()
            .copied()
            .find(|key| *key != proof_key)
        else {
            break;
        };
        state.sp_chain_absorb_results_by_proof.remove(&oldest_key);
    }
}

/// Called by the stability pool after it has burned IC-native icUSD to absorb a
/// bot-failed foreign-chain vault. This does NOT burn the eSpace icUSD
/// representation; it writes debt -> pending_chain_burn and reserves seized CFX
/// in a `ChainLiqClaimV1` for later SP depositor claims.
#[update]
#[candid_method(update)]
async fn stability_pool_liquidate_chain_vault(
    vault_id: u64,
    icusd_burned_e8s: u64,
    proof: rumi_protocol_backend::icrc3_proof::SpWritedownProof,
) -> Result<ChainStabilityPoolLiquidationResult, ProtocolError> {
    if ic_cdk::caller() == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }

    let caller = ic_cdk::api::caller();
    let is_stability_pool =
        read_state(|s| s.stability_pool_canister.map_or(false, |sp| sp == caller));
    if !is_stability_pool {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered stability pool canister".to_string(),
        ));
    }
    let proof_key = (proof.ledger_kind, proof.block_index);
    if let Some(stored) =
        read_state(|s| s.sp_chain_absorb_results_by_proof.get(&proof_key).cloned())
    {
        if stored_chain_sp_absorb_matches_retry(&stored, vault_id, icusd_burned_e8s, caller, &proof)
        {
            return Ok(chain_sp_absorb_result_from_stored(stored));
        }
        return Err(ProtocolError::GenericError(format!(
            "SP writedown proof replay rejected: ({:?}, block {}) already consumed for a different request",
            proof.ledger_kind, proof.block_index
        )));
    }

    let _guard = rumi_protocol_backend::guard::ChainVaultLiquidationGuard::new(vault_id)?;
    let now = ic_cdk::api::time();
    let preflight =
        read_state(|s| matching_chain_absorb_preflight(s, vault_id, icusd_burned_e8s, caller, now));
    if preflight.is_none() {
        if read_state(|s| s.frozen) {
            return Err(ProtocolError::TemporarilyUnavailable(
                "Protocol is frozen. All operations are suspended pending admin review."
                    .to_string(),
            ));
        }
        validate_liquidation_not_frozen()?;
        if read_state(|s| s.sp_writedown_disabled) {
            return Err(ProtocolError::TemporarilyUnavailable(
                "SP writedown path is disabled by admin".to_string(),
            ));
        }
    }
    let snapshot = match &preflight {
        Some(preflight) => chain_sp_absorb_snapshot_from_preflight(preflight),
        None => read_state(|s| {
            chain_sp_absorb_preflight_snapshot(&s.multi_chain, vault_id, icusd_burned_e8s, now)
        })?,
    };

    verify_sp_icusd_burn_proof(vault_id, icusd_burned_e8s, caller, &proof).await?;

    let stored = mutate_state(|s| {
        if s.consumed_writedown_proofs.contains(&proof_key) {
            return Err(ProtocolError::GenericError(format!(
                "SP writedown proof replay rejected: ({:?}, block {}) already consumed",
                proof.ledger_kind, proof.block_index
            )));
        }
        let absorbed = rumi_protocol_backend::chains::evm::settlement::apply_sp_chain_liquidation_absorb_in_state(
            &mut s.multi_chain,
            snapshot.chain,
            vault_id,
            icusd_burned_e8s as u128,
            snapshot.price_e8,
            snapshot.native_decimals,
            snapshot.liquidation_penalty_bps,
        )
        .map_err(ProtocolError::ChainAdmin)?;
        s.consumed_writedown_proofs.insert(proof_key);
        s.sp_chain_absorb_preflights.remove(&vault_id);
        let stored = rumi_protocol_backend::state::StoredChainSpAbsorbResult {
            caller,
            vault_id,
            chain_id: snapshot.chain,
            icusd_burned_e8s,
            liquidated_debt_e8s: absorbed.actual_burned_e8s,
            collateral_received_native: absorbed.collateral_seized_native,
            claim_id: vault_id,
            custody_address: absorbed.custody_address,
            block_index: proof.block_index,
            collateral_price_e8s: snapshot.price_e8,
        };
        record_sp_chain_absorb_result_bounded(s, proof_key, stored.clone());
        Ok(stored)
    })?;

    rumi_protocol_backend::storage::record_event(&Event::ChainVaultLiquidated {
        chain_id: snapshot.chain,
        vault_id,
        op_id: proof.block_index,
        debt_cleared_e8s: stored.liquidated_debt_e8s,
        collateral_seized_native: stored.collateral_received_native,
        tier: rumi_protocol_backend::chains::vault::LiquidationTier::StabilityPool,
        timestamp: now,
    });
    log!(INFO,
        "[stability_pool_liquidate_chain_vault] chain={:?} vault={} burned_e8s={} collateral_seized_native={} proof_block={}",
        snapshot.chain, vault_id, stored.liquidated_debt_e8s, stored.collateral_received_native, proof.block_index
    );

    Ok(chain_sp_absorb_result_from_stored(stored))
}

/// Called by the stability pool immediately before a fresh IC-native icUSD burn.
/// This lets the backend kill switch and live-debt check reject before the SP
/// spends funds. It is intentionally non-mutating; the post-burn endpoint still
/// performs the same checks before consuming the proof.
#[update]
#[candid_method(update)]
fn stability_pool_preflight_chain_absorb(
    vault_id: u64,
    expected_icusd_burn_e8s: u64,
) -> Result<(), ProtocolError> {
    if ic_cdk::caller() == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    if read_state(|s| s.frozen) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "Protocol is frozen. All operations are suspended pending admin review.".to_string(),
        ));
    }
    validate_liquidation_not_frozen()?;

    let caller = ic_cdk::api::caller();
    let is_stability_pool =
        read_state(|s| s.stability_pool_canister.map_or(false, |sp| sp == caller));
    if !is_stability_pool {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered stability pool canister".to_string(),
        ));
    }
    if read_state(|s| s.sp_writedown_disabled) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "SP writedown path is disabled by admin".to_string(),
        ));
    }

    let now = ic_cdk::api::time();
    let snapshot = read_state(|s| {
        chain_sp_absorb_preflight_snapshot(&s.multi_chain, vault_id, expected_icusd_burn_e8s, now)
    })?;
    mutate_state(|s| {
        s.sp_chain_absorb_preflights.insert(
            vault_id,
            rumi_protocol_backend::state::StoredChainSpAbsorbPreflight {
                caller,
                vault_id,
                icusd_burn_e8s: expected_icusd_burn_e8s,
                chain_id: snapshot.chain,
                price_e8: snapshot.price_e8,
                native_decimals: snapshot.native_decimals,
                liquidation_penalty_bps: snapshot.liquidation_penalty_bps,
                expires_at_ns: now.saturating_add(CHAIN_SP_ABSORB_PREFLIGHT_TTL_NS),
            },
        );
    });
    Ok(())
}

#[update]
#[candid_method(update)]
fn stability_pool_preflight_xrp_absorb(
    vault_id: u64,
    expected_icusd_burn_e8s: u64,
) -> Result<XrpSpAbsorbPreflight, ProtocolError> {
    if ic_cdk::caller() == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    let caller = ic_cdk::api::caller();
    let now = ic_cdk::api::time();
    mutate_state(|s| {
        rumi_protocol_backend::vault::stability_pool_preflight_xrp_absorb_in_state(
            s,
            caller,
            vault_id,
            expected_icusd_burn_e8s,
            now,
        )
    })
}

#[update]
#[candid_method(update)]
fn stability_pool_release_xrp_absorb_preflight(
    vault_id: u64,
    icusd_burn_e8s: u64,
) -> Result<bool, ProtocolError> {
    if ic_cdk::caller() == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    let caller = ic_cdk::api::caller();
    mutate_state(|s| {
        rumi_protocol_backend::vault::stability_pool_release_xrp_absorb_preflight_in_state(
            s,
            caller,
            vault_id,
            icusd_burn_e8s,
        )
    })
}

#[update]
#[candid_method(update)]
async fn stability_pool_liquidate_xrp_vault(
    request: XrpSpAbsorbRequest,
) -> Result<XrpSpAbsorbResult, ProtocolError> {
    if ic_cdk::caller() == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    let caller = ic_cdk::api::caller();
    let is_stability_pool =
        read_state(|s| s.stability_pool_canister.map_or(false, |sp| sp == caller));
    if !is_stability_pool {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered stability pool canister".to_string(),
        ));
    }

    if let Some(replay) = read_state(|s| {
        rumi_protocol_backend::vault::xrp_sp_absorb_cached_replay_result(s, caller, &request)
    }) {
        return replay;
    }

    verify_sp_icusd_burn_proof(
        request.vault_id,
        request.icusd_burned_e8s,
        caller,
        &request.proof,
    )
    .await?;

    let now = ic_cdk::api::time();
    mutate_state(|s| {
        rumi_protocol_backend::vault::stability_pool_liquidate_xrp_vault_in_state(
            s, caller, request, now,
        )
    })
}

/// Retry or reconcile exact compensation for a Stability Pool icUSD burn.
#[update]
#[candid_method(update)]
async fn refund_stability_pool_burn(
    vault_id: u64,
    amount_e8s: u64,
    proof: rumi_protocol_backend::icrc3_proof::SpWritedownProof,
) -> Result<rumi_protocol_backend::sp_burn_refund::SpBurnRefundReceipt, ProtocolError> {
    rumi_protocol_backend::sp_burn_refund::refund_stability_pool_burn(vault_id, amount_e8s, proof)
        .await
}

/// Persist the exact protocol-funded compensation identity for one eligible
/// legacy SP intent. The configured pool and its saved intent determine the
/// ledger, destination, and amount; callers cannot select a funding tuple.
#[update]
#[candid_method(update)]
async fn prepare_legacy_sp_burn_compensation(
    vault_id: u64,
) -> Result<rumi_protocol_backend::state::LegacySpBurnCompensationIdentity, ProtocolError> {
    rumi_protocol_backend::sp_legacy_burn_compensation::prepare(vault_id).await
}

/// Make the one exact protocol mint attempt saved by
/// `prepare_legacy_sp_burn_compensation`. Unresolved outcomes remain held and
/// are never resent under a new identity.
#[update]
#[candid_method(update)]
async fn execute_legacy_sp_burn_compensation(vault_id: u64) -> Result<u64, ProtocolError> {
    rumi_protocol_backend::sp_legacy_burn_compensation::execute(vault_id).await
}

/// Read the exact persisted result for a native-XRP absorb recovery attempt.
#[update]
#[candid_method(update)]
fn stability_pool_xrp_absorb_status(
    request: XrpSpAbsorbRequest,
) -> Result<rumi_protocol_backend::XrpSpAbsorbStatus, ProtocolError> {
    if ic_cdk::caller() == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    let caller = ic_cdk::caller();
    read_state(|state| {
        rumi_protocol_backend::vault::xrp_sp_absorb_status_in_state(state, caller, &request)
    })
}

/// Called by the Stability Pool before it clears a native-XRP payout reminder.
/// Returns true only while the backend still has an outstanding claim for that
/// exact depositor; false means the claim is absent and the SP reminder may be
/// removed.
#[update]
#[candid_method(update)]
fn stability_pool_xrp_claim_outstanding(
    claim_id: u64,
    claimant: Principal,
) -> Result<bool, ProtocolError> {
    if ic_cdk::caller() == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    let caller = ic_cdk::api::caller();
    read_state(|s| {
        rumi_protocol_backend::vault::stability_pool_xrp_claim_outstanding_in_state(
            s, caller, claim_id, claimant,
        )
    })
}

/// Called by the stability pool to enqueue a native CFX payout from a reserved
/// chain-liquidation claim. The SP owns depositor apportionment; the backend owns
/// custody, idempotency, and the settlement queue.
#[update]
#[candid_method(update)]
fn claim_chain_collateral(
    claim_id: u64,
    claimant: Principal,
    owed_wei: u128,
    dest_evm: String,
) -> Result<u64, ProtocolError> {
    if ic_cdk::caller() == Principal::anonymous() {
        return Err(ProtocolError::AnonymousCallerNotAllowed);
    }
    if read_state(|s| s.frozen) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "Protocol is frozen. All operations are suspended pending admin review.".to_string(),
        ));
    }
    validate_liquidation_not_frozen()?;
    if read_state(|s| s.sp_writedown_disabled) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "SP writedown path is disabled by admin".to_string(),
        ));
    }

    let caller = ic_cdk::api::caller();
    let is_stability_pool =
        read_state(|s| s.stability_pool_canister.map_or(false, |sp| sp == caller));
    if !is_stability_pool {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered stability pool canister".to_string(),
        ));
    }
    if !rumi_protocol_backend::chains::evm::tecdsa::is_valid_evm_address(&dest_evm) {
        return Err(ProtocolError::GenericError(
            "invalid EVM address".to_string(),
        ));
    }

    let now = ic_cdk::api::time();
    let op_id = mutate_state(|s| {
        rumi_protocol_backend::chains::evm::settlement::claim_chain_collateral_in_state(
            &mut s.multi_chain,
            claim_id,
            claimant,
            owed_wei,
            dest_evm.clone(),
            now,
            rumi_protocol_backend::chains::evm::tecdsa::is_valid_evm_address,
        )
        .map_err(ProtocolError::ChainAdmin)
    })?;
    log!(
        INFO,
        "[claim_chain_collateral] claim={} claimant={} amount_wei={} op_id={}",
        claim_id,
        claimant,
        owed_wei,
        op_id
    );
    Ok(op_id)
}

/// Called by the stability pool to liquidate a vault using 3USD reserves.
/// The SP must have approved this canister to spend `three_usd_amount_e8s` on `three_usd_ledger`.
/// Validates vault first, then pulls 3USD, then writes down debt and releases collateral.
/// Only callable by the registered stability pool canister.
///
/// Wave-8d LIQ-004 Phase 2: the backend builds the writedown proof
/// internally from the block index returned by `transfer_3usd_to_reserves`.
/// The SP does not pass a proof on this path (the block does not exist
/// until after the backend's own transfer), so the proof argument has been
/// retired from the entry point's surface; vault binding is enforced by
/// `liquidate_vault_debt_already_burned`'s `vault_id_memo == vault_id`
/// assertion. This legacy reserve path does not bind transaction metadata;
/// the default-account P08 V2 path verifies the exact ICRC-2 memo/CAT tuple.
/// Replay defense via
/// `consumed_writedown_proofs` and on-chain account/amount validation
/// remain in force.
#[update]
#[candid_method(update)]
async fn stability_pool_liquidate_with_reserves(
    vault_id: u64,
    icusd_debt_covered_e8s: u64,
    three_usd_amount_e8s: u64,
    three_usd_ledger: Principal,
) -> Result<StabilityPoolLiquidationResult, ProtocolError> {
    validate_call().await?;
    validate_liquidation_not_frozen()?;
    validate_price_for_liquidation()?;
    validate_freshness_for_vault(vault_id).await?;
    // Native-XRP collateral is claim-based. THIS path cannot settle an XrpClaim
    // (it would strand the seized XRP and burn SP depositors), so reject
    // native-XRP here. Native-XRP absorption goes through the dedicated flow
    // (stability_pool_preflight_xrp_absorb + stability_pool_liquidate_xrp_vault),
    // and external liquidators through liquidate_vault_partial /
    // partial_liquidate_vault.
    if rumi_protocol_backend::vault::vault_is_native_xrp(vault_id) {
        return Err(ProtocolError::GenericError(
            "Native-XRP collateral is liquidated manually (claim-based), not via the stability pool or bot".to_string(),
        ));
    }
    let caller = ic_cdk::api::caller();

    let is_stability_pool =
        read_state(|s| s.stability_pool_canister.map_or(false, |sp| sp == caller));
    if !is_stability_pool {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered stability pool canister".to_string(),
        ));
    }
    let Some(_admission_guard) =
        rumi_protocol_backend::management::ThreeUsdReserveIngressAdmissionGuard::try_acquire()
    else {
        return Err(ProtocolError::AlreadyProcessing);
    };
    if read_state(rumi_protocol_backend::management::three_usd_reserve_v1_is_retired) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "V1 3USD reserve ingress is retired or quarantined".into(),
        ));
    }

    // Pre-validate: vault exists, has debt, price available — before pulling any tokens.
    // This prevents pulling 3USD and then failing on a stale/removed vault.
    let liquidation_amount: rumi_protocol_backend::numeric::ICUSD = icusd_debt_covered_e8s.into();
    if liquidation_amount == rumi_protocol_backend::numeric::ICUSD::new(0) {
        return Err(ProtocolError::GenericError(
            "Cannot liquidate zero amount".to_string(),
        ));
    }
    rumi_protocol_backend::management::validate_three_usd_ledger(
        read_state(|s| s.three_pool_canister),
        three_usd_ledger,
    )
    .map_err(ProtocolError::GenericError)?;
    let virtual_price = rumi_protocol_backend::management::three_pool_virtual_price(
        three_usd_ledger,
    )
    .await
    .map_err(|error| {
        ProtocolError::GenericError(format!("Failed to read configured 3pool virtual price: {error}"))
    })?;
    rumi_protocol_backend::management::validate_three_usd_value(
        three_usd_amount_e8s,
        virtual_price,
        icusd_debt_covered_e8s,
    )
    .map_err(ProtocolError::GenericError)?;
    // The query above awaits; ensure governance did not change the configured
    // pool while its status was being read. No await occurs between this check
    // and the transfer_from below.
    if read_state(|s| s.three_pool_canister) != Some(three_usd_ledger) {
        return Err(ProtocolError::GenericError(
            "Configured 3pool changed while validating the 3USD value".to_string(),
        ));
    }
    read_state(|s| match s.vault_id_to_vaults.get(&vault_id) {
        Some(vault) => {
            if let Some(status) = s.get_collateral_status(&vault.collateral_type) {
                if !status.allows_liquidation() {
                    return Err(ProtocolError::GenericError(
                        "Liquidation is not allowed for this collateral type".to_string(),
                    ));
                }
            }
            if s.get_collateral_price_decimal(&vault.collateral_type)
                .is_none()
            {
                return Err(ProtocolError::GenericError(
                    "No price available for collateral. Price feed may be down.".to_string(),
                ));
            }
            let capped = liquidation_amount.min(vault.borrowed_icusd_amount);
            if capped == rumi_protocol_backend::numeric::ICUSD::new(0) {
                return Err(ProtocolError::GenericError(
                    "Cannot liquidate zero amount — vault has no debt".to_string(),
                ));
            }
            // LIQ-0XX: min_icusd_amount applies to the FINAL (debt-capped)
            // amount and is skipped when it closes the vault fully. This
            // path pulls 3USD from the SP based on `icusd_debt_covered_e8s`
            // AFTER this check, so a dust vault (full debt below the floor)
            // must be allowed through here rather than being permanently
            // unreachable via the SP write-down path.
            if capped < s.min_icusd_amount && capped != vault.borrowed_icusd_amount {
                return Err(ProtocolError::AmountTooLow {
                    minimum_amount: s.min_icusd_amount.to_u64(),
                });
            }
            Ok(())
        }
        None => Err(ProtocolError::GenericError(format!(
            "Vault #{} not found",
            vault_id
        ))),
    })?;

    // Preflight the eventual reserve accounting before pulling tokens. The
    // post-await writedown repeats this check because other calls can credit
    // reserves while the transfer/proof requests are in flight.
    read_state(|s| {
        rumi_protocol_backend::management::checked_three_usd_reserves_total(
            s.protocol_3usd_reserves,
            three_usd_amount_e8s,
        )
    })
    .map_err(ProtocolError::GenericError)?;

    // Last admission check after every validation await. The shared guard is
    // held across dispatch and the entire V1 saga, so the V2 toggle cannot
    // retire this path between the check and the ledger call.
    if read_state(rumi_protocol_backend::management::three_usd_reserve_v1_is_retired) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "V1 3USD reserve ingress is retired after V2 cutover".into(),
        ));
    }
    let prior_cutover = read_state(|state| state.three_usd_reserve_v1_cutover.clone());
    // V1 has no durable ingress identity. Commit quarantine before the first
    // ledger-dispatch await so an upgrade or lost reply cannot erase an
    // unresolved old-account transfer from the cutover decision.
    mutate_state(|state| {
        if rumi_protocol_backend::management::three_usd_reserve_v1_is_retired(state) {
            return Err(ProtocolError::TemporarilyUnavailable(
                "V1 3USD reserve ingress is retired or quarantined".into(),
            ));
        }
        state.three_usd_reserve_v1_cutover =
            rumi_protocol_backend::state::ThreeUsdReserveV1Cutover::Quarantined;
        Ok::<_, ProtocolError>(())
    })?;

    // Pull 3USD from the SP into protocol reserves subaccount (ICRC-2 transfer_from).
    // Only runs after validation passes — no tokens move if vault is stale.
    // The block index returned drives the Phase-2 internal proof below.
    let transfer_block_index = rumi_protocol_backend::management::transfer_3usd_to_reserves(
        three_usd_ledger,
        caller,
        three_usd_amount_e8s,
    )
    .await
    .map_err(|e| {
        ProtocolError::GenericError(format!("Failed to pull 3USD from stability pool: {:?}", e))
    })?;

    // Wave-8d LIQ-004 Phase 2: build the writedown proof from the just-
    // produced transfer block. Vault binding is set here at construction
    // time; `liquidate_vault_debt_already_burned` re-asserts
    // `proof.vault_id_memo == vault_id` before any state mutation, and the
    // verifier checks the on-chain block's accounts and amount match.
    let proof = rumi_protocol_backend::icrc3_proof::SpWritedownProof {
        block_index: transfer_block_index,
        ledger_kind: rumi_protocol_backend::icrc3_proof::SpProofLedger::ThreePoolTransfer,
        vault_id_memo: vault_id,
    };

    // 3USD is now in our reserves subaccount, so write down debt and release collateral.
    // Wave-4 ICC-002: if `liquidate_vault_debt_already_burned` returns Err after the
    // pull above succeeded (vault closed mid-flight, paused, debt hit zero, etc.),
    // the 3USD is stranded in our reserves subaccount and the SP's bookkeeping never
    // got a chance to mark it consumed. Refund it so the SP's ledger balance and
    // bookkeeping stay in sync.
    let result = match rumi_protocol_backend::vault::liquidate_vault_debt_already_burned(
        vault_id,
        icusd_debt_covered_e8s,
        caller,
        Some(three_usd_amount_e8s),
        Some(three_usd_ledger),
        proof,
    )
    .await
    {
        Ok(success) => {
            // VER-002 (audit 2026-06-05): the full `three_usd_amount_e8s` was
            // pulled above, but the writedown is capped to the vault's current
            // debt, so `success.liquidated_debt` can be < `icusd_debt_covered_e8s`
            // (e.g. the vault shrank between the SP's read and now). Refund the
            // PROPORTIONAL excess 3USD so only the realized portion leaves the
            // SP. The SP records the same realized portion (floor formula) as
            // consumed, so its tracked aggregate and ledger balance both net to
            // exactly `realized_3usd` with no drift.
            if icusd_debt_covered_e8s > 0 && success.liquidated_debt < icusd_debt_covered_e8s {
                let realized_3usd = (three_usd_amount_e8s as u128)
                    .saturating_mul(success.liquidated_debt as u128)
                    / (icusd_debt_covered_e8s as u128);
                let excess = three_usd_amount_e8s.saturating_sub(realized_3usd as u64);
                if excess > 0 {
                    log!(
                        INFO,
                        "[stability_pool_liquidate_with_reserves] vault #{}: writedown capped \
                         ({} of {} icUSD realized); refunding {} excess 3USD to SP",
                        vault_id,
                        success.liquidated_debt,
                        icusd_debt_covered_e8s,
                        excess
                    );
                    refund_3usd_to_stability_pool(
                        three_usd_ledger,
                        caller,
                        excess,
                        vault_id,
                    )
                    .await;
                }
            }
            Ok(success)
        }
        Err(liq_error) => {
            refund_3usd_to_stability_pool(
                three_usd_ledger,
                caller,
                three_usd_amount_e8s,
                vault_id,
            )
            .await;
            Err(liq_error)
        }
    };
    if result.is_ok() {
        mutate_state(|state| {
            rumi_protocol_backend::management::finish_three_usd_reserve_v1_success(
                state,
                &prior_cutover,
            );
        });
    }
    result
}

/// V2 reserve ingress: the absorb identity and full ICRC-2 tuple are journaled
/// before dispatch. Repeating the same ID resumes that exact operation.
#[update]
#[candid_method(update)]
async fn stability_pool_liquidate_with_reserves_v2(
    vault_id: u64,
    absorb_id: u64,
    icusd_debt_covered_e8s: u64,
    three_usd_amount_e8s: u64,
    three_usd_ledger: Principal,
) -> Result<StabilityPoolLiquidationResult, ProtocolError> {
    use rumi_protocol_backend::state::{
        ThreeUsdReserveIngressKey, ThreeUsdReserveIngressJournal,
        ThreeUsdReserveIngressPhase as Phase, ThreeUsdReserveIngressRequest as Request,
        ThreeUsdReserveIngressTuple as Tuple,
    };
    let caller = ic_cdk::api::caller();
    if caller == Principal::anonymous() || read_state(|s| s.stability_pool_canister) != Some(caller) {
        return Err(ProtocolError::GenericError("Caller is not the registered Stability Pool".into()));
    }
    if absorb_id == 0 {
        return Err(ProtocolError::GenericError("SP absorb ID must be nonzero".into()));
    }
    let key = ThreeUsdReserveIngressKey { stability_pool: caller, vault_id, absorb_id };
    let request = Request { icusd_debt_covered_e8s, three_usd_amount_e8s, ledger: three_usd_ledger };
    let Some(_admission_guard) = rumi_protocol_backend::management::ThreeUsdReserveIngressAdmissionGuard::try_acquire() else {
        return Err(ProtocolError::AlreadyProcessing);
    };
    let Some(_guard) = rumi_protocol_backend::management::ThreeUsdReserveIngressGuard::try_acquire(&key) else {
        return Err(ProtocolError::AlreadyProcessing);
    };
    let journal = mutate_state(|state| -> Result<ThreeUsdReserveIngressJournal, ProtocolError> {
        if let Some(existing) = state.three_usd_reserve_ingress_journals.get(&key) {
            if existing.request != request {
                return Err(ProtocolError::GenericError("SP absorb ID was reused with different arguments".into()));
            }
            return Ok(existing.clone());
        }
        if three_usd_amount_e8s == 0 || icusd_debt_covered_e8s == 0 {
            return Err(ProtocolError::GenericError("3USD amount and debt covered must be nonzero".into()));
        }
        if state.three_usd_reserve_ingress_journals.len()
            >= rumi_protocol_backend::state::MAX_THREE_USD_RESERVE_PAYOUT_JOURNALS
        {
            return Err(ProtocolError::TemporarilyUnavailable(
                "3USD reserve receipt journal capacity is exhausted; no stable pull admitted".into(),
            ));
        }
        let row = ThreeUsdReserveIngressJournal {
            request: request.clone(),
            phase: Phase::AdmissionPending,
            ingress_proof_verified: false,
            refund: None,
            protocol_refund_fee_reserve_e8s: 0,
            non_inclusion_scan: None,
            confirmed_unindexable_block: None,
        };
        state.three_usd_reserve_ingress_journals.insert(key.clone(), row.clone());
        Ok(row)
    })?;

    match &journal.phase {
        Phase::Absorbed { result, .. } => return Ok(result.clone()),
        Phase::PreTransferRejected { reason } => return Err(ProtocolError::GenericError(reason.clone())),
        Phase::FailedAfterTransfer { error, .. } => return Err(ProtocolError::GenericError(error.clone())),
        Phase::NoTransferProven { .. } => return Err(ProtocolError::GenericError(
            "exact ingress tuple was proven absent; refusing to dispatch it again".into(),
        )),
        _ => {}
    }

    // Old snapshots may retain an enabled toggle without any record of an
    // in-flight V1 transfer. Quarantine only fresh admission; existing
    // submitted journals remain eligible for exact receipt/refund recovery.
    if matches!(journal.phase, Phase::AdmissionPending)
        && read_state(rumi_protocol_backend::management::three_usd_reserve_v2_admission_quarantined)
    {
        let reason = "V2 3USD ingress is held by legacy V1 upgrade quarantine".to_string();
        mutate_state(|state| {
            if let Some(row) = state.three_usd_reserve_ingress_journals.get_mut(&key) {
                if matches!(row.phase, Phase::AdmissionPending) {
                    row.phase = Phase::PreTransferRejected { reason: reason.clone() };
                    row.protocol_refund_fee_reserve_e8s = 0;
                }
            }
        });
        return Err(ProtocolError::TemporarilyUnavailable(reason));
    }

    // Persist a typed no-transfer terminal before replying when rollout is
    // disabled. The SP may already have approved this exact intent while a
    // feature toggle changed, so status must remain resolvable after the fee.
    if !read_state(|s| s.three_usd_reserve_ingress_enabled)
        && matches!(journal.phase, Phase::AdmissionPending)
    {
        let reason = "V2 3USD reserve ingress is disabled".to_string();
        mutate_state(|s| {
            if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                if matches!(row.phase, Phase::AdmissionPending) {
                    row.phase = Phase::PreTransferRejected { reason: reason.clone() };
                    row.protocol_refund_fee_reserve_e8s = 0;
                }
            }
        });
        return Err(ProtocolError::TemporarilyUnavailable(reason));
    }

    if let Phase::AdmissionPending = journal.phase {
        let validation = async {
            validate_call().await?;
            validate_liquidation_not_frozen()?;
            validate_price_for_liquidation()?;
            validate_freshness_for_vault(vault_id).await?;
            if rumi_protocol_backend::vault::vault_is_native_xrp(vault_id) {
                return Err(ProtocolError::GenericError("Native-XRP collateral cannot use the 3USD reserve path".into()));
            }
            rumi_protocol_backend::management::validate_three_usd_ledger(
                read_state(|s| s.three_pool_canister), three_usd_ledger,
            ).map_err(ProtocolError::GenericError)?;
            let vp = rumi_protocol_backend::management::three_pool_virtual_price(three_usd_ledger)
                .await.map_err(ProtocolError::GenericError)?;
            rumi_protocol_backend::management::validate_three_usd_value(
                three_usd_amount_e8s, vp, icusd_debt_covered_e8s,
            ).map_err(ProtocolError::GenericError)?;
            if read_state(|s| s.three_pool_canister) != Some(three_usd_ledger) {
                return Err(ProtocolError::GenericError("Configured 3pool changed during validation".into()));
            }
            read_state(|s| {
                let vault = s.vault_id_to_vaults.get(&vault_id)
                    .ok_or_else(|| ProtocolError::GenericError(format!("Vault #{} not found", vault_id)))?;
                if let Some(status) = s.get_collateral_status(&vault.collateral_type) {
                    if !status.allows_liquidation() {
                        return Err(ProtocolError::GenericError("Liquidation is not allowed for this collateral type".into()));
                    }
                }
                if s.get_collateral_price_decimal(&vault.collateral_type).is_none() {
                    return Err(ProtocolError::GenericError("No price available for collateral".into()));
                }
                if vault.borrowed_icusd_amount.to_u64() == 0 {
                    return Err(ProtocolError::GenericError("Vault has no debt".into()));
                }
                Ok(())
            })?;
            Ok::<(), ProtocolError>(())
        }.await;
        if let Err(error) = validation {
            let reason = format!("{error:?}");
            mutate_state(|s| {
                if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                    if matches!(row.phase, Phase::AdmissionPending) {
                        row.phase = Phase::PreTransferRejected { reason: reason.clone() };
                        row.protocol_refund_fee_reserve_e8s = 0;
                    }
                }
            });
            return Err(error);
        }
    }

    // Hold protocol-owned liquidity for the worst-case net credit before any
    // ingress transfer. The amount covers a full principal + ingress-fee
    // refund, while the extra current ledger fee is paid by the protocol.
    // A global admission guard keeps concurrent V2 calls from reserving the
    // same balance during these inter-canister reads.
    let admission = rumi_protocol_backend::management::three_usd_reserve_ingress_journal(&key)
        .ok_or_else(|| ProtocolError::GenericError("3USD ingress journal disappeared before reserve admission".into()))?;
    if matches!(admission.phase, Phase::AdmissionPending)
        && admission.protocol_refund_fee_reserve_e8s == 0
    {
        let fee = match rumi_protocol_backend::management::get_or_refresh_fee(three_usd_ledger).await {
            Ok(fee) => fee,
            Err(error) => {
                let reason = format!("could not verify 3USD ledger fee: {error}");
                mutate_state(|s| {
                    if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                        row.phase = Phase::PreTransferRejected { reason: reason.clone() };
                    }
                });
                return Err(ProtocolError::TemporarilyUnavailable(reason));
            }
        };
        // The current 3pool ledger charges zero. Do not silently turn a future
        // nonzero fee into a protocol subsidy without a separately reviewed
        // funding and receipt policy.
        if fee != 0 {
            let reason = "nonzero 3USD ledger fees are unsupported on the V2 reserve rail".to_string();
            mutate_state(|s| {
                if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                    row.phase = Phase::PreTransferRejected { reason: reason.clone() };
                }
            });
            return Err(ProtocolError::TemporarilyUnavailable(reason));
        }
        let balance = match rumi_protocol_backend::management::get_balance_of(
            icrc_ledger_types::icrc1::account::Account { owner: ic_cdk::id(), subaccount: None },
            three_usd_ledger,
        ).await {
            Ok(balance) => balance,
            Err(error) => {
                let reason = format!("could not verify protocol 3USD refund liquidity: {error}");
                mutate_state(|s| {
                    if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                        row.phase = Phase::PreTransferRejected { reason: reason.clone() };
                    }
                });
                return Err(ProtocolError::TemporarilyUnavailable(reason));
            }
        };
        let liability_totals = read_state(|s| {
            let committed = s.sp_three_usd_reserve_absorb_results_by_proof
                .values()
                .filter(|stored| {
                    stored.ledger == three_usd_ledger
                        && stored.proof.ledger_kind == rumi_protocol_backend::icrc3_proof::SpProofLedger::ThreePoolTransferDefault
                })
                .try_fold(0u128, |sum, stored| {
                    if stored.icusd_debt_covered_e8s == 0
                        || stored.result.liquidated_debt >= stored.icusd_debt_covered_e8s
                    {
                        sum.checked_add(u128::from(stored.three_usd_amount_e8s))
                    } else {
                        u128::from(stored.three_usd_amount_e8s)
                            .checked_mul(u128::from(stored.result.liquidated_debt))
                            .and_then(|value| value.checked_div(u128::from(stored.icusd_debt_covered_e8s)))
                            .and_then(|backing| sum.checked_add(backing))
                    }
                })?;
            let reserved = s.three_usd_reserve_ingress_journals
                .iter()
                .filter(|(other_key, _)| *other_key != &key)
                .try_fold(0u128, |sum, (_, journal)| {
                    sum.checked_add(u128::from(journal.protocol_refund_fee_reserve_e8s))
                })?;
            let borrower = rumi_protocol_backend::three_usd_repayment::default_account_obligation(s, three_usd_ledger)?;
            Some((committed.checked_add(borrower)?, reserved))
        });
        let Some((committed_backing, other_reservations)) = liability_totals else {
            let reason = "3USD backing/refund liability totals overflow; admission held".to_string();
            mutate_state(|s| {
                if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                    row.phase = Phase::PreTransferRejected { reason: reason.clone() };
                    row.protocol_refund_fee_reserve_e8s = 0;
                }
            });
            return Err(ProtocolError::TemporarilyUnavailable(reason));
        };
        if !protocol_refund_buffer_can_be_reserved(
            balance, three_usd_amount_e8s, committed_backing, other_reservations,
            three_usd_amount_e8s,
        ) {
            let reason = "protocol 3USD balance cannot cover proven backing and refund principal".to_string();
            mutate_state(|s| {
                if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                    row.phase = Phase::PreTransferRejected { reason: reason.clone() };
                }
            });
            return Err(ProtocolError::TemporarilyUnavailable(reason));
        }
        mutate_state(|s| {
            if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                if matches!(row.phase, Phase::AdmissionPending) {
                    row.protocol_refund_fee_reserve_e8s = three_usd_amount_e8s;
                }
            }
        });
    }

    let mut current = rumi_protocol_backend::management::three_usd_reserve_ingress_journal(&key)
        .ok_or_else(|| ProtocolError::GenericError("3USD ingress journal disappeared".into()))?;
    if current.confirmed_unindexable_block.is_some() {
        return Err(ProtocolError::TemporarilyUnavailable(
            "3USD transfer was confirmed at an index outside the proof API range; ingress remains held".into(),
        ));
    }
    if matches!(current.phase, Phase::SubmittedOrUnknown { .. })
        && current.non_inclusion_scan.is_some()
    {
        advance_three_usd_ingress_non_inclusion_scan(&key, &current).await?;
        current = rumi_protocol_backend::management::three_usd_reserve_ingress_journal(&key)
            .ok_or_else(|| ProtocolError::GenericError("3USD ingress journal disappeared after scan".into()))?;
        if let Phase::NoTransferProven { .. } = current.phase {
            return Err(ProtocolError::GenericError(
                "exact ingress tuple is terminally proven absent; a new absorb ID is required".into(),
            ));
        }
        if current.non_inclusion_scan.is_some() {
            return Err(ProtocolError::TemporarilyUnavailable(
                "ordered full-prefix scan advanced by one bounded page; retry same absorb ID to continue".into(),
            ));
        }
    }
    let (mut tuple, confirmed_block) = match current.phase {
        Phase::TransferConfirmed { tuple, block_index } | Phase::Absorbed { tuple, block_index, .. } => (tuple, Some(block_index)),
        Phase::SubmittedOrUnknown { tuple } => (tuple, None),
        Phase::AdmissionPending => {
            let ledger_fee_e8s = rumi_protocol_backend::management::get_or_refresh_fee(three_usd_ledger)
                .await.map_err(ProtocolError::GenericError)?;
            let is_sunset = read_state(|s| s.vault_id_to_vaults.get(&vault_id)
                .and_then(|vault| s.get_collateral_config(&vault.collateral_type))
                .is_some_and(|config| config.status == rumi_protocol_backend::state::CollateralStatus::Sunset));
            if is_sunset {
                let reason = "Sunset collateral requires manual liquidation".to_string();
                mutate_state(|s| {
                    if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                        if matches!(row.phase, Phase::AdmissionPending) {
                            row.phase = Phase::PreTransferRejected { reason: reason.clone() };
                            row.protocol_refund_fee_reserve_e8s = 0;
                        }
                    }
                });
                return Err(ProtocolError::GenericError(reason));
            }
            if ledger_fee_e8s != 0 {
                let reason = "3USD ledger fee changed from zero before pinned ingress dispatch".to_string();
                mutate_state(|s| {
                    if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                        if matches!(row.phase, Phase::AdmissionPending) {
                            row.phase = Phase::PreTransferRejected { reason: reason.clone() };
                            row.protocol_refund_fee_reserve_e8s = 0;
                        }
                    }
                });
                return Err(ProtocolError::TemporarilyUnavailable(reason));
            }
            let op_nonce = mutate_state(|s| s.next_op_nonce());
            let memo: [u8; 16] = rumi_protocol_backend::management::nonce_to_memo(op_nonce).0.as_slice()
                .try_into().map_err(|_| ProtocolError::GenericError("invalid operation memo length".into()))?;
            let tuple = Tuple {
                spender_owner: ic_cdk::id(), spender_subaccount: None,
                source: icrc_ledger_types::icrc1::account::Account { owner: caller, subaccount: None },
                destination: icrc_ledger_types::icrc1::account::Account { owner: ic_cdk::id(), subaccount: None },
                amount_e8s: three_usd_amount_e8s, fee_e8s: Some(0), memo,
                ledger_fee_e8s,
                created_at_time_ns: rumi_protocol_backend::management::nonce_to_created_at_time(op_nonce),
                op_nonce, parent_absorb_id: absorb_id,
            };
            mutate_state(|s| {
                if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                    if matches!(row.phase, Phase::AdmissionPending) {
                        row.phase = Phase::SubmittedOrUnknown { tuple: tuple.clone() };
                    }
                }
            });
            (tuple, None)
        }
        _ => return Err(ProtocolError::GenericError("3USD ingress is not dispatchable".into())),
    };
    let block_index = match confirmed_block {
        Some(block) => block,
        None => match rumi_protocol_backend::management::transfer_from_three_usd_ingress_tuple(three_usd_ledger, &tuple).await {
            Ok(block) => {
                let recorded = mutate_state(|s| {
                    let row = s.three_usd_reserve_ingress_journals.get_mut(&key)
                        .ok_or_else(|| "3USD ingress journal disappeared after ledger response".to_string())?;
                    rumi_protocol_backend::state::record_three_usd_ingress_ledger_receipt(
                        row, &current.request, &tuple, block,
                    )
                }).map_err(|reason| ProtocolError::TemporarilyUnavailable(
                    format!("3USD transfer response remains unresolved: {reason}"),
                ))?;
                recorded.ok_or_else(|| ProtocolError::TemporarilyUnavailable(
                    "3USD transfer is confirmed at an index outside the proof API range; ingress remains held".into(),
                ))?
            }
            Err(error) => {
                if matches!(&error, icrc_ledger_types::icrc2::transfer_from::TransferFromError::TooOld) {
                    mutate_state(|state| {
                        if let Some(row) = state.three_usd_reserve_ingress_journals.get_mut(&key) {
                            if row.request == current.request
                                && matches!(&row.phase, Phase::SubmittedOrUnknown { tuple: stored } if stored == &tuple)
                            {
                                row.non_inclusion_scan = Some(rumi_protocol_backend::state::ThreeUsdIngressNonInclusionScan {
                                    tuple: tuple.clone(), ledger: three_usd_ledger,
                                    tip_log_length: None, next_block_index: 0,
                                });
                            }
                        }
                    });
                }
                return Err(ProtocolError::GenericError(format!("3USD transfer outcome is unresolved; retry same absorb ID: {error:?}")));
            },
        },
    };
    let proof = rumi_protocol_backend::icrc3_proof::SpWritedownProof {
        block_index, ledger_kind: rumi_protocol_backend::icrc3_proof::SpProofLedger::ThreePoolTransferDefault,
        vault_id_memo: vault_id,
    };
    let ingress_fee_e8s = rumi_protocol_backend::icrc3_proof::verify_three_usd_reserve_ingress_block(
        three_usd_ledger, block_index, &tuple,
    ).await;
    if let Ok(charged_fee_e8s) = ingress_fee_e8s {
        tuple.ledger_fee_e8s = charged_fee_e8s;
        mutate_state(|s| {
            if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                row.ingress_proof_verified = true;
                match &mut row.phase {
                    Phase::TransferConfirmed { tuple: stored, .. }
                    | Phase::SubmittedOrUnknown { tuple: stored }
                    | Phase::FailedAfterTransfer { tuple: stored, .. } => {
                        stored.ledger_fee_e8s = charged_fee_e8s;
                    }
                    Phase::Absorbed { tuple: stored, .. } => {
                        stored.ledger_fee_e8s = charged_fee_e8s;
                    }
                    _ => {}
                }
            }
                        });
    }
    match rumi_protocol_backend::vault::liquidate_vault_debt_already_burned_v2(
        vault_id, icusd_debt_covered_e8s, caller, three_usd_amount_e8s, three_usd_ledger,
        proof, key.clone(),
    ).await {
        Ok(result) => {
            let proportional_principal_refund = if icusd_debt_covered_e8s == 0 { 0 } else {
                let realized = (three_usd_amount_e8s as u128).saturating_mul(result.liquidated_debt as u128)
                    / icusd_debt_covered_e8s as u128;
                three_usd_amount_e8s.saturating_sub(realized as u64)
            };
            let refund_credit = if proportional_principal_refund > 0 {
                proportional_principal_refund.checked_add(tuple.ledger_fee_e8s)
            } else { Some(0) };
            if refund_credit.is_none() {
                return Err(ProtocolError::GenericError("proportional refund plus verified ingress fee overflows; liability held for reconciliation".into()));
            }
            let refund_credit = refund_credit.unwrap_or_default();
            mutate_state(|s| {
                let needs_refund = s.three_usd_reserve_ingress_journals.get(&key)
                    .is_some_and(|row| row.refund.is_none());
                if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                    row.ingress_proof_verified = true;
                    row.phase = Phase::Absorbed { tuple: tuple.clone(), block_index, result: result.clone() };
                    // Replace the temporary worst-case reservation with the
                    // exact remaining principal refund. The realized portion
                    // is accounted separately as proof-keyed backing.
                    row.protocol_refund_fee_reserve_e8s = refund_credit;
                }
                if refund_credit > 0 && needs_refund {
                    let nonce = s.next_op_nonce();
                    if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                        row.refund = Some(rumi_protocol_backend::state::ThreeUsdReserveIngressRefund {
                            op_nonce: nonce, required_net_credit_e8s: refund_credit, settled_receipt: None,
                        });
                    }
                    s.pending_3usd_refunds.insert(nonce, rumi_protocol_backend::state::PendingThreeUsdRefund {
                        stability_pool: caller, ledger: three_usd_ledger, amount_e8s: refund_credit,
                        vault_id, retry_count: 0, op_nonce: nonce,
                        source: rumi_protocol_backend::state::ThreeUsdRefundSource::DefaultAccount,
                        parent_absorb_id: Some(absorb_id),
                        dispatch_amount_e8s: None,
                        dispatch_fee_e8s: None,
                        dispatch_submitted: false,
                        legacy_dispatch_retryable: false,
                        dispatch_block_index: None,
                        resolution: None,
                    });
                }
            });
            ic_cdk::spawn(rumi_protocol_backend::process_pending_transfer());
            Ok(result)
        }
        Err(error) => {
            let refund_credit = three_usd_amount_e8s.checked_add(tuple.ledger_fee_e8s);
            let nonce = mutate_state(|s| s.next_op_nonce());
            mutate_state(|s| {
                if let Some(row) = s.three_usd_reserve_ingress_journals.get_mut(&key) {
                    row.phase = Phase::FailedAfterTransfer { tuple: tuple.clone(), block_index, error: format!("{error:?}") };
                    row.refund = refund_credit.map(|required_net_credit_e8s|
                        rumi_protocol_backend::state::ThreeUsdReserveIngressRefund {
                            op_nonce: nonce, required_net_credit_e8s, settled_receipt: None,
                        });
                }
                if let Some(amount_e8s) = refund_credit {
                    s.pending_3usd_refunds.insert(nonce, rumi_protocol_backend::state::PendingThreeUsdRefund {
                        stability_pool: caller, ledger: three_usd_ledger, amount_e8s,
                        vault_id, retry_count: 0, op_nonce: nonce,
                        source: rumi_protocol_backend::state::ThreeUsdRefundSource::DefaultAccount,
                        parent_absorb_id: Some(absorb_id),
                        dispatch_amount_e8s: None,
                        dispatch_fee_e8s: None,
                        dispatch_submitted: false,
                        legacy_dispatch_retryable: false,
                        dispatch_block_index: None,
                        resolution: None,
                    });
                }
            });
            ic_cdk::spawn(rumi_protocol_backend::process_pending_transfer());
            Err(error)
        }
    }
}

/// Request-bound no-dispatch fence. Never replace this with a bare Unseen
/// query: delayed original calls must find the same durable terminal row.
#[update]
#[candid_method(update)]
fn retire_stability_pool_liquidate_with_reserves_v2(
    vault_id: u64,
    absorb_id: u64,
    icusd_debt_covered_e8s: u64,
    three_usd_amount_e8s: u64,
    three_usd_ledger: Principal,
) -> Result<rumi_protocol_backend::ThreeUsdReserveIngressV2StatusView, ProtocolError> {
    use rumi_protocol_backend::state::{ThreeUsdReserveIngressKey, ThreeUsdReserveIngressRequest};
    let caller = ic_cdk::api::caller();
    if caller == Principal::anonymous() || read_state(|s| s.stability_pool_canister) != Some(caller) {
        return Err(ProtocolError::GenericError("Caller is not the registered Stability Pool".into()));
    }
    let key = ThreeUsdReserveIngressKey { stability_pool: caller, vault_id, absorb_id };
    let request = ThreeUsdReserveIngressRequest { icusd_debt_covered_e8s, three_usd_amount_e8s, ledger: three_usd_ledger };
    let Some(_admission_guard) = rumi_protocol_backend::management::ThreeUsdReserveIngressAdmissionGuard::try_acquire() else {
        return Err(ProtocolError::AlreadyProcessing);
    };
    let Some(_guard) = rumi_protocol_backend::management::ThreeUsdReserveIngressGuard::try_acquire(&key) else {
        return Err(ProtocolError::AlreadyProcessing);
    };
    mutate_state(|state| rumi_protocol_backend::state::retire_three_usd_reserve_ingress_in_state(state, &key, &request))?;
    Ok(get_stability_pool_liquidate_with_reserves_v2_status(vault_id, absorb_id))
}

#[query]
#[candid_method(query)]
fn get_stability_pool_liquidate_with_reserves_v2_status(
    vault_id: u64,
    absorb_id: u64,
) -> rumi_protocol_backend::ThreeUsdReserveIngressV2StatusView {
    use rumi_protocol_backend::{
        state::{ThreeUsdReserveIngressKey, ThreeUsdReserveIngressPhase as Phase},
        ThreeUsdReserveIngressV2Status as Status, ThreeUsdReserveIngressV2StatusView,
    };
    let caller = ic_cdk::api::caller();
    let key = ThreeUsdReserveIngressKey { stability_pool: caller, vault_id, absorb_id };
    let journal = rumi_protocol_backend::management::three_usd_reserve_ingress_journal(&key);
    let registered = read_state(|s| s.stability_pool_canister == Some(caller));
    let status = if caller == Principal::anonymous() || !registered {
        Status::ReconciliationRequired { reason: "caller is not authorized for this ingress identity".into() }
    } else if let Some(journal) = journal {
        match journal.phase {
            Phase::AdmissionPending => Status::AdmissionPending,
            Phase::PreTransferRejected { reason } => Status::PreTransferRejected { reason },
            Phase::SubmittedOrUnknown { .. } if journal.confirmed_unindexable_block.is_some() =>
                Status::ReconciliationRequired {
                    reason: "configured ledger confirmed the exact ingress at a block index outside the proof API range; no debt was written down".into(),
                },
            Phase::SubmittedOrUnknown { .. } => Status::TransferSubmittedOrUnknown,
            Phase::NoTransferProven { .. } => Status::PreTransferRejected {
                reason: "exact ingress tuple was proven absent from the complete ordered ledger prefix".into(),
            },
            Phase::TransferConfirmed { block_index, .. } => Status::TransferConfirmed { transfer_block_index: block_index },
            Phase::Absorbed { tuple, block_index, result } => {
                if !journal.ingress_proof_verified {
                    Status::ReconciliationRequired { reason: "absorbed ingress lacks its proof-verified fee marker".into() }
                } else {
                    let proof = rumi_protocol_backend::icrc3_proof::SpWritedownProof {
                        block_index, ledger_kind: rumi_protocol_backend::icrc3_proof::SpProofLedger::ThreePoolTransferDefault,
                        vault_id_memo: vault_id,
                    };
                    let committed = read_state(|s| s.sp_three_usd_reserve_absorb_results_by_proof
                        .get(&(proof.ledger_kind, proof.block_index)).cloned());
                    let ingress_tuple_matches = tuple.spender_owner == ic_cdk::id()
                        && tuple.spender_subaccount.is_none()
                        && tuple.source.owner == caller && tuple.source.subaccount.is_none()
                        && tuple.destination.owner == ic_cdk::id() && tuple.destination.subaccount.is_none()
                        && tuple.amount_e8s == journal.request.three_usd_amount_e8s
                        && tuple.parent_absorb_id == absorb_id
                        && tuple.fee_e8s == Some(0)
                        && tuple.ledger_fee_e8s == 0
                        && tuple.memo.as_slice() == rumi_protocol_backend::management::nonce_to_memo(tuple.op_nonce).0.as_slice()
                        && tuple.created_at_time_ns == rumi_protocol_backend::management::nonce_to_created_at_time(tuple.op_nonce);
                    if !ingress_tuple_matches || !committed.is_some_and(|stored|
                        stored.caller == caller && stored.vault_id == vault_id && stored.absorb_id == absorb_id
                            && stored.icusd_debt_covered_e8s == journal.request.icusd_debt_covered_e8s
                            && stored.three_usd_amount_e8s == journal.request.three_usd_amount_e8s
                            && stored.ledger == journal.request.ledger && stored.proof == proof && stored.result == result) {
                        Status::ReconciliationRequired { reason: "absorbed journal does not match its proof-keyed committed result".into() }
                    } else {
                        let expected_refund = if journal.request.icusd_debt_covered_e8s == 0
                            || result.liquidated_debt > journal.request.icusd_debt_covered_e8s {
                            None
                        } else {
                            let realized = (journal.request.three_usd_amount_e8s as u128)
                                .checked_mul(result.liquidated_debt as u128)
                                .map(|v| (v / journal.request.icusd_debt_covered_e8s as u128) as u64);
                            realized.and_then(|amount| journal.request.three_usd_amount_e8s.checked_sub(amount))
                        };
                        match expected_refund {
                            Some(0) => Status::Absorbed {
                                transfer_block_index: block_index,
                                ingress_fee_e8s: tuple.ledger_fee_e8s,
                                result,
                                proportional_refund: None,
                            },
                            Some(expected_principal) => {
                                let required_net_credit = expected_principal.checked_add(tuple.ledger_fee_e8s);
                                match (required_net_credit, journal.refund.as_ref()) {
                                (Some(required_net_credit), Some(refund)) if refund.required_net_credit_e8s == required_net_credit => match refund.settled_receipt.as_ref() {
                                    Some(receipt) if three_usd_reserve_refund_receipt_matches(
                                        ic_cdk::id(), caller, refund.op_nonce, required_net_credit, receipt,
                                    ) && receipt.block_index > block_index => Status::Absorbed {
                                        transfer_block_index: block_index,
                                        ingress_fee_e8s: tuple.ledger_fee_e8s,
                                        result,
                                        proportional_refund: Some(receipt.clone()),
                                    },
                                    Some(_) => Status::ReconciliationRequired { reason: "proportional refund receipt does not match its exact default-source tuple".into() },
                                    None => Status::AbsorbedRefundPending { transfer_block_index: block_index, result, refund_amount_e8s: required_net_credit },
                                },
                                _ => Status::ReconciliationRequired { reason: "absorbed result lacks its exact proportional net-credit refund child".into() },
                                }
                            },
                            None => Status::ReconciliationRequired { reason: "absorbed result has invalid debt/refund arithmetic".into() },
                        }
                    }
                }
            }
            Phase::FailedAfterTransfer { tuple, block_index, error } => {
                failed_three_usd_reserve_refund_status(
                    caller,
                    block_index,
                    error,
                    journal.request.three_usd_amount_e8s.checked_add(tuple.ledger_fee_e8s).unwrap_or(u64::MAX),
                    journal.ingress_proof_verified,
                    tuple.ledger_fee_e8s,
                    ic_cdk::id(),
                    journal.refund.as_ref(),
                )
            }
        }
    } else { Status::Unseen };
    ThreeUsdReserveIngressV2StatusView { stability_pool: caller, vault_id, absorb_id, status }
}

/// Caller-bound lookup for the one backend payout queued by a V2 reserve
/// absorb. This returns a ledger candidate, not an authenticated receipt; the
/// registered Stability Pool must read and verify the exact ledger block.
#[query]
#[candid_method(query)]
fn get_stability_pool_liquidate_with_reserves_v2_payout_candidate(
    vault_id: u64,
    absorb_id: u64,
) -> Option<rumi_protocol_backend::state::ThreeUsdReserveCollateralPayout> {
    let caller = ic_cdk::api::caller();
    if caller == Principal::anonymous() {
        return None;
    }
    read_state(|state| three_usd_reserve_payout_candidate_for_caller(
        state, caller, ic_cdk::api::id(), vault_id, absorb_id,
    ))
}

/// Payout-owner-only lookup for the immutable operation behind a held reserve
/// payout. The persisted reserve key keeps the historical owner able to invoke
/// the existing owner-authorized recovery endpoint after SP registration rotates.
#[query]
#[candid_method(query)]
fn get_stability_pool_liquidate_with_reserves_v2_payout_operation_id(
    vault_id: u64,
    absorb_id: u64,
) -> Option<u128> {
    let caller = ic_cdk::api::caller();
    if caller == Principal::anonymous() {
        return None;
    }
    read_state(|state| three_usd_reserve_payout_operation_id_for_caller(
        state, caller, ic_cdk::api::id(), vault_id, absorb_id,
    ))
}

fn three_usd_reserve_payout_operation_id_for_caller(
    state: &rumi_protocol_backend::state::State,
    caller: Principal,
    backend: Principal,
    vault_id: u64,
    absorb_id: u64,
) -> Option<u128> {
    use rumi_protocol_backend::state::{PendingPayoutKind, ThreeUsdReserveIngressKey};

    if caller == Principal::anonymous() { return None; }
    let key = ThreeUsdReserveIngressKey { stability_pool: caller, vault_id, absorb_id };
    let payout = state.three_usd_reserve_collateral_payouts.get(&key)?;
    let operation_id = payout.operation_id;
    if operation_id == 0
        || payout.op_nonce != operation_id
        || state.three_usd_reserve_payout_operation_keys.get(&operation_id) != Some(&key)
        || payout.collateral_type == Principal::anonymous()
        || payout.ledger == Principal::anonymous()
        || payout.gross_e8s.checked_sub(payout.net_e8s) != Some(payout.expected_fee_e8s)
        || payout.fee_arg_e8s != Some(payout.expected_fee_e8s)
        || payout.memo.as_slice()
            != rumi_protocol_backend::management::nonce_to_memo(payout.op_nonce).0.as_slice()
        || payout.created_at_time_ns
            != rumi_protocol_backend::management::nonce_to_created_at_time(payout.op_nonce)
        || payout.rearmed_attempts.len()
            > rumi_protocol_backend::state::MAX_THREE_USD_RESERVE_PAYOUT_ATTEMPTS
        || payout.source.owner != backend
        || payout.source.subaccount.is_some()
        || payout.destination.owner != caller
        || payout.destination.subaccount.is_some()
    {
        return None;
    }
    if payout.rearmed_attempts.iter().any(|attempt| {
        attempt.op_nonce == 0
            || attempt.op_nonce == payout.op_nonce
            || attempt.fee_arg_e8s != Some(payout.expected_fee_e8s)
            || attempt.memo.as_slice()
                != rumi_protocol_backend::management::nonce_to_memo(attempt.op_nonce).0.as_slice()
            || attempt.created_at_time_ns
                != rumi_protocol_backend::management::nonce_to_created_at_time(attempt.op_nonce)
    }) {
        return None;
    }
    let (_, transfer) = state.get_pending_payout(operation_id)?;
    let current_attempt_is_linked = transfer.op_nonce == payout.op_nonce
        || payout.rearmed_attempts.iter().any(|attempt| attempt.op_nonce == transfer.op_nonce);
    (transfer.operation_id == operation_id
        && transfer.owner == caller
        && transfer.vault_id == vault_id
        && transfer.payout_kind == PendingPayoutKind::Margin
        && transfer.held_for_manual_retry
        && transfer.reconciliation_required
        && !transfer.in_flight
        && current_attempt_is_linked
        && transfer.ledger == Some(payout.ledger)
        && transfer.collateral_type == payout.collateral_type
        && transfer.margin.to_u64() == payout.gross_e8s
        && transfer.transfer_amount_raw == Some(payout.net_e8s))
        .then_some(operation_id)
}

fn three_usd_reserve_payout_candidate_for_caller(
    state: &rumi_protocol_backend::state::State,
    caller: Principal,
    backend: Principal,
    vault_id: u64,
    absorb_id: u64,
) -> Option<rumi_protocol_backend::state::ThreeUsdReserveCollateralPayout> {
    if caller == Principal::anonymous() { return None; }
    let key = rumi_protocol_backend::state::ThreeUsdReserveIngressKey {
        stability_pool: caller, vault_id, absorb_id,
    };
    let mut payout = state.three_usd_reserve_collateral_payouts.get(&key)?.clone();
    let mut candidates = Vec::new();
    if let Some(block_index) = payout.candidate_block_index {
        candidates.push((payout.op_nonce, payout.memo, payout.created_at_time_ns,
            payout.fee_arg_e8s, block_index, payout.observed_fee_e8s));
    }
    candidates.extend(payout.rearmed_attempts.iter().filter_map(|attempt| {
        attempt.candidate_block_index.map(|block_index| (
            attempt.op_nonce, attempt.memo, attempt.created_at_time_ns,
            attempt.fee_arg_e8s, block_index, attempt.observed_fee_e8s,
        ))
    }));
    if candidates.len() != 1
        || payout.operation_id == 0
        || payout.op_nonce != payout.operation_id
        || payout.collateral_type == Principal::anonymous()
        || payout.ledger == Principal::anonymous()
        || payout.gross_e8s.checked_sub(payout.net_e8s) != Some(payout.expected_fee_e8s)
        || payout.fee_arg_e8s != Some(payout.expected_fee_e8s)
        || payout.memo.as_slice()
            != rumi_protocol_backend::management::nonce_to_memo(payout.op_nonce).0.as_slice()
        || payout.created_at_time_ns
            != rumi_protocol_backend::management::nonce_to_created_at_time(payout.op_nonce)
        || payout.rearmed_attempts.len()
            > rumi_protocol_backend::state::MAX_THREE_USD_RESERVE_PAYOUT_ATTEMPTS
        || state.three_usd_reserve_payout_operation_keys.get(&payout.operation_id) != Some(&key)
        || payout.source.owner != backend
        || payout.source.subaccount.is_some()
        || payout.destination.owner != caller
        || payout.destination.subaccount.is_some()
    {
        return None;
    }
    if payout.rearmed_attempts.iter().any(|attempt| {
        attempt.op_nonce == 0
            || attempt.op_nonce == payout.op_nonce
            || attempt.fee_arg_e8s != Some(payout.expected_fee_e8s)
            || attempt.memo.as_slice()
                != rumi_protocol_backend::management::nonce_to_memo(attempt.op_nonce).0.as_slice()
            || attempt.created_at_time_ns
                != rumi_protocol_backend::management::nonce_to_created_at_time(attempt.op_nonce)
    }) {
        return None;
    }
    let (op_nonce, memo, created_at_time_ns, fee_arg_e8s, block_index, observed_fee_e8s) = candidates[0];
    payout.op_nonce = op_nonce;
    payout.memo = memo;
    payout.created_at_time_ns = created_at_time_ns;
    payout.fee_arg_e8s = fee_arg_e8s;
    payout.candidate_block_index = Some(block_index);
    payout.observed_fee_e8s = observed_fee_e8s;
    Some(payout)
}

#[cfg(test)]
mod three_usd_reserve_payout_candidate_tests {
    use super::*;
    use rumi_protocol_backend::state::{
        State, ThreeUsdReserveCollateralPayout, ThreeUsdReserveIngressKey,
    };

    fn p(seed: u8) -> Principal { Principal::self_authenticating([seed; 32]) }

    fn payout(backend: Principal, pool: Principal) -> ThreeUsdReserveCollateralPayout {
        let nonce = 9;
        ThreeUsdReserveCollateralPayout {
            operation_id: nonce,
            op_nonce: nonce,
            collateral_type: p(3),
            ledger: p(3),
            source: icrc_ledger_types::icrc1::account::Account { owner: backend, subaccount: None },
            destination: icrc_ledger_types::icrc1::account::Account { owner: pool, subaccount: None },
            gross_e8s: 110,
            net_e8s: 100,
            expected_fee_e8s: 10,
            memo: rumi_protocol_backend::management::nonce_to_memo(nonce).0.as_slice()
                .try_into().unwrap(),
            created_at_time_ns: rumi_protocol_backend::management::nonce_to_created_at_time(nonce),
            fee_arg_e8s: Some(10),
            candidate_block_index: Some(12),
            observed_fee_e8s: Some(10),
            rearmed_attempts: Vec::new(),
        }
    }

    fn held_transfer(pool: Principal) -> rumi_protocol_backend::state::PendingMarginTransfer {
        use rumi_protocol_backend::state::{PendingMarginTransfer, PendingPayoutKind};
        PendingMarginTransfer {
            vault_id: 5,
            operation_id: 9,
            payout_kind: PendingPayoutKind::Margin,
            owner: pool,
            margin: rumi_protocol_backend::numeric::ICP::new(110),
            collateral_type: p(3),
            retry_count: 0,
            op_nonce: 9,
            ledger: Some(p(3)),
            transfer_amount_raw: Some(100),
            held_for_manual_retry: true,
            reconciliation_required: true,
            in_flight: false,
            too_old_confirmed: false,
            history_start_index: None,
            rearm_schema_version: 1,
            history_scan: None,
            history_candidate_seen: false,
            no_effect_proof: None,
            history_log_length: None,
            history_cursor: 0,
            min_net_collateral_raw: None,
        }
    }

    #[test]
    fn payout_operation_lookup_follows_persisted_owner_after_registration_rotation() {
        let backend = p(1);
        let pool = p(2);
        let key = ThreeUsdReserveIngressKey { stability_pool: pool, vault_id: 5, absorb_id: 6 };
        let mut state = State::default();
        state.stability_pool_canister = Some(pool);
        let mut held = payout(backend, pool);
        held.candidate_block_index = None;
        state.three_usd_reserve_collateral_payouts.insert(key.clone(), held);
        state.three_usd_reserve_payout_operation_keys.insert(9, key.clone());
        state.insert_pending_payout(held_transfer(pool));

        assert_eq!(three_usd_reserve_payout_operation_id_for_caller(&state, pool, backend, 5, 6), Some(9));
        assert_eq!(three_usd_reserve_payout_operation_id_for_caller(&state, p(4), backend, 5, 6), None);
        assert_eq!(three_usd_reserve_payout_operation_id_for_caller(&state, pool, backend, 5, 7), None);

        let new_pool = p(4);
        state.stability_pool_canister = Some(new_pool);
        assert_eq!(three_usd_reserve_payout_operation_id_for_caller(&state, pool, backend, 5, 6), Some(9));
        assert_eq!(three_usd_reserve_payout_operation_id_for_caller(&state, new_pool, backend, 5, 6), None);

        state.three_usd_reserve_payout_operation_keys.insert(9, ThreeUsdReserveIngressKey {
            stability_pool: pool, vault_id: 5, absorb_id: 7,
        });
        assert_eq!(three_usd_reserve_payout_operation_id_for_caller(&state, pool, backend, 5, 6), None);
        state.three_usd_reserve_payout_operation_keys.insert(9, key);

        state.mutate_pending_payout(9, |transfer| transfer.owner = p(4));
        assert_eq!(three_usd_reserve_payout_operation_id_for_caller(&state, pool, backend, 5, 6), None);
    }

    #[test]
    fn original_pool_can_recover_after_registration_rotation_but_new_pool_cannot_reuse_key() {
        let backend = p(1);
        let old_pool = p(2);
        let new_pool = p(4);
        let key = ThreeUsdReserveIngressKey { stability_pool: old_pool, vault_id: 5, absorb_id: 6 };
        let mut state = State::default();
        state.stability_pool_canister = Some(new_pool);
        state.three_usd_reserve_collateral_payouts.insert(key.clone(), payout(backend, old_pool));
        state.three_usd_reserve_payout_operation_keys.insert(9, key);
        assert!(three_usd_reserve_payout_candidate_for_caller(&state, old_pool, backend, 5, 6).is_some());
        assert!(three_usd_reserve_payout_candidate_for_caller(&state, new_pool, backend, 5, 6).is_none());
    }

    #[test]
    fn multiple_candidate_attempts_are_not_exposed_as_one_receipt() {
        let backend = p(1);
        let pool = p(2);
        let key = ThreeUsdReserveIngressKey { stability_pool: pool, vault_id: 5, absorb_id: 6 };
        let mut row = payout(backend, pool);
        row.rearmed_attempts.push(rumi_protocol_backend::state::ThreeUsdReservePayoutAttempt {
            op_nonce: 10,
            memo: rumi_protocol_backend::management::nonce_to_memo(10).0.as_slice()
                .try_into().unwrap(),
            created_at_time_ns: rumi_protocol_backend::management::nonce_to_created_at_time(10),
            fee_arg_e8s: Some(10),
            candidate_block_index: Some(13),
            observed_fee_e8s: None,
        });
        let mut state = State::default();
        state.three_usd_reserve_collateral_payouts.insert(key.clone(), row);
        state.three_usd_reserve_payout_operation_keys.insert(9, key);
        assert!(three_usd_reserve_payout_candidate_for_caller(&state, pool, backend, 5, 6).is_none());
    }
}

const THREE_USD_INGRESS_SCAN_PAGE: u64 = 64;

/// Advance at most one bounded page of an ICRC-3 full-prefix absence proof.
/// The ordered update tip is issued by the backend to the same ledger after
/// the exact transferFrom returned TooOld, so the ledger has processed that
/// earlier request before fixing the scan boundary.
async fn advance_three_usd_ingress_non_inclusion_scan(
    key: &rumi_protocol_backend::state::ThreeUsdReserveIngressKey,
    expected: &rumi_protocol_backend::state::ThreeUsdReserveIngressJournal,
) -> Result<(), ProtocolError> {
    use rumi_protocol_backend::state::ThreeUsdReserveIngressPhase as Phase;
    if expected.confirmed_unindexable_block.is_some() {
        return Err(ProtocolError::TemporarilyUnavailable(
            "a confirmed wide ledger receipt cannot be scanned as absent".into(),
        ));
    }
    let mut scan = expected.non_inclusion_scan.clone().ok_or_else(|| ProtocolError::GenericError(
        "non-inclusion scan was not durably initialized by an exact TooOld response".into(),
    ))?;
    if scan.ledger != expected.request.ledger || scan.tuple != match &expected.phase {
        Phase::SubmittedOrUnknown { tuple } => tuple.clone(),
        _ => return Err(ProtocolError::GenericError("non-inclusion scan phase changed".into())),
    } {
        return Err(ProtocolError::GenericError("non-inclusion scan identity differs from submitted ingress".into()));
    }

    if scan.tip_log_length.is_none() {
        let result: Result<(u64,), _> = ic_cdk::call(scan.ledger, "icrc3_ordered_log_tip", ()).await;
        let (tip,) = result.map_err(|(code, message)| ProtocolError::TemporarilyUnavailable(
            format!("ordered 3pool ledger fence failed ({code:?}): {message}"),
        ))?;
        scan.tip_log_length = Some(tip);
        let persisted = mutate_state(|state| {
            if state.three_pool_canister != Some(scan.ledger) {
                return false;
            }
            let Some(row) = state.three_usd_reserve_ingress_journals.get_mut(key) else { return false; };
            if row.request != expected.request || row.phase != expected.phase
                || row.confirmed_unindexable_block.is_some()
                || row.non_inclusion_scan.as_ref() != expected.non_inclusion_scan.as_ref() { return false; }
            row.non_inclusion_scan = Some(scan.clone());
            true
        });
        if !persisted { return Err(ProtocolError::TemporarilyUnavailable(
            "ingress journal changed while committing ordered ledger fence".into(),
        )); }
    }

    let tip = scan.tip_log_length.expect("tip was just checked");
    if scan.next_block_index > tip {
        return Err(ProtocolError::GenericError("persisted scan cursor exceeds fixed tip".into()));
    }
    if scan.next_block_index == tip {
        mutate_state(|state| {
            if state.three_pool_canister != Some(scan.ledger) { return false; }
            let Some(row) = state.three_usd_reserve_ingress_journals.get_mut(key) else { return false; };
            if row.request != expected.request || row.phase != expected.phase
                || row.confirmed_unindexable_block.is_some()
                || row.non_inclusion_scan.as_ref() != Some(&scan) { return false; }
            row.phase = Phase::NoTransferProven { tuple: scan.tuple.clone(), tip_log_length: tip };
            row.non_inclusion_scan = None;
            row.protocol_refund_fee_reserve_e8s = 0;
            true
        }).then_some(()).ok_or_else(|| ProtocolError::TemporarilyUnavailable(
            "ingress journal changed before no-transfer proof commit".into(),
        ))?;
        return Ok(());
    }
    let start = scan.next_block_index;
    let end = tip.min(start.saturating_add(THREE_USD_INGRESS_SCAN_PAGE));
    let request = vec![icrc_ledger_types::icrc3::blocks::GetBlocksRequest {
        start: candid::Nat::from(start), length: candid::Nat::from(end - start),
    }];
    let result: Result<(icrc_ledger_types::icrc3::blocks::GetBlocksResult,), _> =
        ic_cdk::call(scan.ledger, "icrc3_get_blocks", (request,)).await;
    let (response,) = result.map_err(|(code, message)| ProtocolError::TemporarilyUnavailable(
        format!("3pool history page [{start}, {end}) unavailable ({code:?}): {message}"),
    ))?;
    let found = rumi_protocol_backend::icrc3_proof::validate_three_usd_ingress_scan_page(
        start, end, tip, &response, &scan.tuple,
    ).map_err(ProtocolError::TemporarilyUnavailable)?;
    mutate_state(|state| {
        if state.three_pool_canister != Some(scan.ledger) { return false; }
        let Some(row) = state.three_usd_reserve_ingress_journals.get_mut(key) else { return false; };
        if row.request != expected.request || row.phase != expected.phase
            || row.confirmed_unindexable_block.is_some()
            || row.non_inclusion_scan.as_ref() != Some(&scan) { return false; }
        if let Some(block_index) = found {
            row.phase = Phase::TransferConfirmed { tuple: scan.tuple.clone(), block_index };
            row.ingress_proof_verified = true;
            row.non_inclusion_scan = None;
        } else {
            let mut next = scan.clone();
            next.next_block_index = end;
            row.non_inclusion_scan = Some(next);
        }
        true
    }).then_some(()).ok_or_else(|| ProtocolError::TemporarilyUnavailable(
        "ingress journal changed before scan progress commit".into(),
    ))?;
    Ok(())
}

/// Promote an ingress whose exact ICRC-2 tuple was submitted but whose reply
/// was lost after the ledger's deduplication window. The developer supplies a
/// candidate block index; this endpoint verifies the configured 3pool's ICRC-3
/// receipt against the immutable journal tuple before changing state. Absence
/// from any bounded scan is never evidence that no transfer occurred.
#[update]
#[candid_method(update)]
async fn reconcile_three_usd_reserve_ingress_candidate_block(
    vault_id: u64,
    absorb_id: u64,
    candidate_block_index: u64,
) -> Result<(), ProtocolError> {
    use rumi_protocol_backend::state::{
        confirm_three_usd_ingress_candidate_block, ThreeUsdReserveIngressKey,
        ThreeUsdReserveIngressPhase as Phase,
    };

    let caller = ic_cdk::api::caller();
    let (is_developer, stability_pool, ledger) = read_state(|state| (
        state.developer_principal == caller,
        state.stability_pool_canister,
        state.three_pool_canister,
    ));
    if caller == Principal::anonymous() || !is_developer {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let stability_pool = stability_pool.ok_or_else(|| ProtocolError::TemporarilyUnavailable(
        "registered Stability Pool is not configured".into(),
    ))?;
    let ledger = ledger.ok_or_else(|| ProtocolError::TemporarilyUnavailable(
        "configured 3pool ledger is unavailable".into(),
    ))?;
    let key = ThreeUsdReserveIngressKey { stability_pool, vault_id, absorb_id };
    let Some(_admission_guard) = rumi_protocol_backend::management::ThreeUsdReserveIngressAdmissionGuard::try_acquire() else {
        return Err(ProtocolError::AlreadyProcessing);
    };
    let Some(_guard) = rumi_protocol_backend::management::ThreeUsdReserveIngressGuard::try_acquire(&key) else {
        return Err(ProtocolError::AlreadyProcessing);
    };
    let journal = rumi_protocol_backend::management::three_usd_reserve_ingress_journal(&key)
        .ok_or_else(|| ProtocolError::GenericError("unknown 3USD ingress identity".into()))?;
    if journal.request.ledger != ledger {
        return Err(ProtocolError::GenericError("ingress ledger differs from configured 3pool".into()));
    }
    if journal.confirmed_unindexable_block.is_some() {
        return Err(ProtocolError::TemporarilyUnavailable(
            "confirmed wide ledger receipt cannot be replaced with a u64 candidate".into(),
        ));
    }
    let tuple = match &journal.phase {
        Phase::SubmittedOrUnknown { tuple } => tuple.clone(),
        _ => return Err(ProtocolError::GenericError(
            "candidate block can only reconcile a submitted ambiguous ingress".into(),
        )),
    };

    let actual_fee = rumi_protocol_backend::icrc3_proof::verify_three_usd_reserve_ingress_block(
        ledger, candidate_block_index, &tuple,
    ).await.map_err(|reason| ProtocolError::TemporarilyUnavailable(
        format!("candidate block did not prove the exact ingress tuple: {reason}"),
    ))?;
    if actual_fee != tuple.ledger_fee_e8s || actual_fee != 0 || tuple.fee_e8s != Some(0) {
        return Err(ProtocolError::GenericError(
            "candidate ingress receipt has an unsupported or changed ledger fee".into(),
        ));
    }

    mutate_state(|state| -> Result<(), ProtocolError> {
        if state.stability_pool_canister != Some(stability_pool)
            || state.three_pool_canister != Some(ledger)
            || state.developer_principal != caller
        {
            return Err(ProtocolError::TemporarilyUnavailable(
                "candidate proof configuration changed during verification".into(),
            ));
        }
        let row = state.three_usd_reserve_ingress_journals.get_mut(&key)
            .ok_or_else(|| ProtocolError::GenericError("ingress journal disappeared".into()))?;
        if row.request.ledger != ledger {
            return Err(ProtocolError::GenericError("ingress request changed during verification".into()));
        }
        confirm_three_usd_ingress_candidate_block(
            row, &journal.request, &tuple, candidate_block_index,
        ).map_err(ProtocolError::GenericError)
    })
}

/// Reconcile an old or ambiguous V1 reserve refund using a developer-supplied
/// candidate block. Only a direct response from the row's recorded ledger and
/// an exact historical transfer tuple can clear the durable liability.
#[update]
#[candid_method(update)]
async fn reconcile_legacy_three_usd_refund_candidate_block(
    op_nonce: u128,
    candidate_block_index: u64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    if caller == Principal::anonymous() || read_state(|state| state.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let refund = read_state(|state| state.pending_3usd_refunds.get(&op_nonce).copied())
        .ok_or_else(|| ProtocolError::GenericError("unknown legacy 3USD refund nonce".into()))?;
    if refund.source != rumi_protocol_backend::state::ThreeUsdRefundSource::LegacyHashedReserve
        || refund.resolution.is_some()
    {
        return Err(ProtocolError::GenericError(
            "candidate proof requires an unresolved legacy refund".into(),
        ));
    }
    let block = rumi_protocol_backend::icrc3_proof::fetch_icrc3_block_direct(
        refund.ledger,
        candidate_block_index,
    )
    .await
    .map_err(|reason| ProtocolError::TemporarilyUnavailable(
        format!("candidate is not available directly from the recorded ledger: {reason}"),
    ))?;
    let receipt = rumi_protocol_backend::verify_legacy_three_usd_refund_receipt(
        &refund,
        ic_cdk::id(),
        candidate_block_index,
        Ok(block),
    )
    .map_err(|reason| ProtocolError::TemporarilyUnavailable(
        format!("candidate block does not prove the exact legacy refund: {reason}"),
    ))?;
    mutate_state(|state| {
        rumi_protocol_backend::commit_legacy_three_usd_refund_candidate(
            state,
            op_nonce,
            refund,
            &receipt,
            ic_cdk::api::time(),
            caller,
            ic_cdk::id(),
        )
        .then_some(())
        .ok_or_else(|| ProtocolError::TemporarilyUnavailable(
            "legacy refund changed or developer authorization changed during proof".into(),
        ))
    })
}

/// Reconcile a submitted V2 default-account refund child from one direct ICRC-3
/// candidate block. This endpoint never submits or rearms the transfer.
#[update]
#[candid_method(update)]
async fn reconcile_v2_default_account_three_usd_refund_candidate_block(
    op_nonce: u128,
    candidate_block_index: u64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    if caller == Principal::anonymous() || read_state(|state| state.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let Some(_admission_guard) =
        rumi_protocol_backend::management::ThreeUsdReserveIngressAdmissionGuard::try_acquire()
    else {
        return Err(ProtocolError::AlreadyProcessing);
    };
    let (refund, key, journal) = read_state(|state| {
        let refund = state.pending_3usd_refunds.get(&op_nonce).copied()?;
        let parent_absorb_id = refund.parent_absorb_id?;
        let key = rumi_protocol_backend::state::ThreeUsdReserveIngressKey {
            stability_pool: refund.stability_pool,
            vault_id: refund.vault_id,
            absorb_id: parent_absorb_id,
        };
        let journal = state.three_usd_reserve_ingress_journals.get(&key)?.clone();
        Some((refund, key, journal))
    })
    .ok_or_else(|| {
        ProtocolError::GenericError(
            "unknown V2 default-account refund child or parent journal".into(),
        )
    })?;
    if refund.source != rumi_protocol_backend::state::ThreeUsdRefundSource::DefaultAccount
        || refund.parent_absorb_id != Some(key.absorb_id)
    {
        return Err(ProtocolError::GenericError(
            "candidate proof requires a V2 default-account refund child".into(),
        ));
    }
    let block = rumi_protocol_backend::icrc3_proof::fetch_icrc3_block_direct(
        refund.ledger,
        candidate_block_index,
    )
    .await;
    let receipt = rumi_protocol_backend::verify_v2_default_account_three_usd_refund_candidate(
        &refund,
        ic_cdk::id(),
        candidate_block_index,
        block,
    )
    .map_err(|reason| {
        ProtocolError::TemporarilyUnavailable(format!(
            "candidate block does not prove the exact V2 refund child: {reason}"
        ))
    })?;
    mutate_state(|state| {
        rumi_protocol_backend::commit_v2_default_account_three_usd_refund_candidate(
            state,
            op_nonce,
            refund,
            &key,
            &journal,
            &receipt,
            caller,
            ic_cdk::id(),
        )
        .then_some(())
        .ok_or_else(|| {
            ProtocolError::TemporarilyUnavailable(
                "V2 refund child, parent journal, or developer authorization changed during proof"
                    .into(),
            )
        })
    })
}

/// Resume a capped legacy 3USD refund only when its saved state proves the
/// worker never pinned or submitted a transfer tuple. This changes only the
/// retry counter; old snapshots and ambiguous dispatches require receipt proof.
#[update]
#[candid_method(update)]
fn rearm_unsent_legacy_three_usd_refund(op_nonce: u128) -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    let Some(_admission_guard) =
        rumi_protocol_backend::management::ThreeUsdReserveIngressAdmissionGuard::try_acquire()
    else {
        return Err(ProtocolError::AlreadyProcessing);
    };
    mutate_state(|state| {
        rumi_protocol_backend::management::rearm_unsent_legacy_three_usd_refund(
            state, caller, op_nonce,
        )
        .map_err(|error| ProtocolError::GenericError(error.into()))
    })?;
    ic_cdk::spawn(rumi_protocol_backend::process_pending_transfer());
    Ok(())
}

/// Resume a capped V2 refund only when its journal proves that no transfer
/// remains submitted and no receipt has been recorded. The worker rechecks the
/// current zero-fee ledger policy and the full liability balance before it
/// pins a new attempt; a nonzero fee keeps the obligation held.
#[update]
#[candid_method(update)]
fn rearm_unsent_v2_default_account_refund(op_nonce: u128) -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    let Some(_admission_guard) =
        rumi_protocol_backend::management::ThreeUsdReserveIngressAdmissionGuard::try_acquire()
    else {
        return Err(ProtocolError::AlreadyProcessing);
    };
    mutate_state(|state| {
        rumi_protocol_backend::management::rearm_unsent_v2_default_account_refund(
            state, caller, op_nonce,
        )
        .map_err(|error| ProtocolError::GenericError(error.into()))
    })?;
    ic_cdk::spawn(rumi_protocol_backend::process_pending_transfer());
    Ok(())
}

fn three_usd_reserve_refund_receipt_matches(
    backend: Principal,
    stability_pool: Principal,
    op_nonce: u128,
    required_net_credit_e8s: u64,
    receipt: &rumi_protocol_backend::state::ThreeUsdReserveRefundReceipt,
) -> bool {
    let tuple = &receipt.tuple;
    let expected_memo: [u8; 16] = rumi_protocol_backend::management::nonce_to_memo(op_nonce)
        .0.as_slice().try_into().expect("nonce memo has fixed 16-byte length");
    tuple.source_owner == backend
        && tuple.source_subaccount.is_none()
        && tuple.destination.owner == stability_pool
        && tuple.destination.subaccount.is_none()
        && tuple.amount_e8s == required_net_credit_e8s
        && tuple.amount_e8s > 0
        && tuple.fee_e8s == Some(0)
        && tuple.charged_fee_e8s == 0
        && tuple.memo == expected_memo
        && tuple.created_at_time_ns == rumi_protocol_backend::management::nonce_to_created_at_time(op_nonce)
}

fn failed_three_usd_reserve_refund_status(
    stability_pool: Principal,
    transfer_block_index: u64,
    error: String,
    required_net_credit_e8s: u64,
    ingress_proof_verified: bool,
    ingress_fee_e8s: u64,
    backend: Principal,
    refund: Option<&rumi_protocol_backend::state::ThreeUsdReserveIngressRefund>,
) -> rumi_protocol_backend::ThreeUsdReserveIngressV2Status {
    use rumi_protocol_backend::ThreeUsdReserveIngressV2Status as Status;
    let Some(refund) = refund else {
        return Status::FailedRefundPending {
            transfer_block_index,
            refund_amount_e8s: required_net_credit_e8s,
            error,
        };
    };
    if !ingress_proof_verified {
        return Status::ReconciliationRequired {
            reason: "failed ingress lacks its proof-verified fee marker".into(),
        };
    }
    if refund.required_net_credit_e8s != required_net_credit_e8s {
        return Status::ReconciliationRequired {
            reason: "failed ingress does not have an exact full-refund child".into(),
        };
    }
    match refund.settled_receipt.as_ref() {
        Some(receipt) if three_usd_reserve_refund_receipt_matches(
            backend,
            stability_pool,
            refund.op_nonce,
            required_net_credit_e8s,
            receipt,
        ) && receipt.block_index > transfer_block_index => Status::FailedAfterTransferRefunded {
            transfer_block_index,
            ingress_fee_e8s,
            refund_fee_e8s: receipt.tuple.charged_fee_e8s,
            error,
            refund_receipt: receipt.clone(),
        },
        _ => Status::FailedRefundPending {
            transfer_block_index,
            refund_amount_e8s: refund.required_net_credit_e8s,
            error,
        },
    }
}

#[cfg(test)]
mod three_usd_failed_refund_status_tests {
    use super::failed_three_usd_reserve_refund_status;
    use rumi_protocol_backend::{
        state::{ThreeUsdReserveIngressRefund, ThreeUsdReserveRefundReceipt, ThreeUsdReserveRefundTuple},
        ThreeUsdReserveIngressV2Status as Status,
    };
    use candid::Principal;
    use icrc_ledger_types::icrc1::account::Account;

    #[test]
    fn post_transfer_failure_remains_pending_until_exact_full_refund_receipt() {
        let pool = Principal::from_slice(&[2]);
        let backend = Principal::from_slice(&[1]);
        let nonce = 19;
        let mut refund = ThreeUsdReserveIngressRefund {
            op_nonce: nonce,
            required_net_credit_e8s: 105,
            settled_receipt: None,
        };
        assert!(matches!(
            failed_three_usd_reserve_refund_status(pool, 44, "vault error".into(), 105, true, 5, backend, Some(&refund)),
            Status::FailedRefundPending { refund_amount_e8s: 105, .. }
        ));

        let memo: [u8; 16] = rumi_protocol_backend::management::nonce_to_memo(nonce)
            .0.as_slice().try_into().unwrap();
        refund.settled_receipt = Some(ThreeUsdReserveRefundReceipt {
            block_index: 45,
            tuple: ThreeUsdReserveRefundTuple {
                source_owner: backend,
                source_subaccount: None,
                destination: Account { owner: pool, subaccount: None },
                amount_e8s: 105,
                charged_fee_e8s: 0,
                fee_e8s: Some(0),
                memo,
                created_at_time_ns: rumi_protocol_backend::management::nonce_to_created_at_time(nonce),
            },
        });
        assert!(matches!(
            failed_three_usd_reserve_refund_status(pool, 44, "vault error".into(), 105, false, 5, backend, Some(&refund)),
            Status::ReconciliationRequired { .. }
        ));
        assert!(matches!(
            failed_three_usd_reserve_refund_status(pool, 44, "vault error".into(), 105, true, 5, backend, Some(&refund)),
            Status::FailedAfterTransferRefunded { transfer_block_index: 44, .. }
        ));
        refund.settled_receipt.as_mut().unwrap().tuple.charged_fee_e8s = 1;
        assert!(matches!(
            failed_three_usd_reserve_refund_status(pool, 44, "vault error".into(), 105, true, 5, backend, Some(&refund)),
            Status::FailedRefundPending { .. }
        ));
        refund.settled_receipt.as_mut().unwrap().tuple.charged_fee_e8s = 0;
        let receipt = refund.settled_receipt.as_mut().unwrap();
        receipt.tuple.amount_e8s = 104;
        assert!(matches!(
            failed_three_usd_reserve_refund_status(pool, 44, "vault error".into(), 105, true, 5, backend, Some(&refund)),
            Status::FailedRefundPending { .. }
        ));
    }
}

#[update]
#[candid_method(update)]
fn set_three_usd_reserve_ingress_enabled(enabled: bool) -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    if read_state(|s| s.developer_principal) != caller {
        return Err(ProtocolError::GenericError("Only developer can toggle V2 3USD reserve ingress".into()));
    }
    let Some(_admission_guard) =
        rumi_protocol_backend::management::ThreeUsdReserveIngressAdmissionGuard::try_acquire()
    else {
        return Err(ProtocolError::AlreadyProcessing);
    };
    mutate_state(|s| -> Result<(), ProtocolError> {
        if enabled {
            if s.three_pool_is_registered_as_collateral() {
                return Err(ProtocolError::TemporarilyUnavailable(
                    "configured 3pool ledger is registered as collateral; V2 ingress remains disabled".into(),
                ));
            }
            rumi_protocol_backend::management::commit_three_usd_reserve_v2_activation(s)
                .map_err(|error| ProtocolError::TemporarilyUnavailable(error.into()))?;
        } else {
            s.three_usd_reserve_ingress_enabled = false;
            s.three_usd_reserve_v2_client_ready = false;
        }
        Ok(())
    })?;
    Ok(())
}

#[update]
#[candid_method(update)]
fn reconcile_three_usd_reserve_v1_cutover(evidence_sha256: Vec<u8>) -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    let Some(_admission_guard) =
        rumi_protocol_backend::management::ThreeUsdReserveIngressAdmissionGuard::try_acquire()
    else {
        return Err(ProtocolError::AlreadyProcessing);
    };
    mutate_state(|state| {
        rumi_protocol_backend::management::record_three_usd_reserve_v1_cutover_reconciliation(
            state,
            caller,
            &evidence_sha256,
            ic_cdk::api::time(),
        )
        .map_err(|error| ProtocolError::GenericError(error.into()))
    })
}

#[update]
#[candid_method(update)]
fn acknowledge_three_usd_reserve_v2_client() -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    mutate_state(|s| {
        if caller == Principal::anonymous() || s.stability_pool_canister != Some(caller) {
            return Err(ProtocolError::GenericError("Only the registered Stability Pool can acknowledge V2".into()));
        }
        s.three_usd_reserve_v2_client_ready = true;
        Ok(())
    })
}

#[query]
#[candid_method(query)]
fn get_three_usd_reserve_ingress_enabled() -> bool {
    read_state(|s| s.three_usd_reserve_ingress_enabled)
}

fn protocol_refund_buffer_can_be_reserved(
    default_balance_e8s: u64,
    incoming_principal_e8s: u64,
    committed_backing_e8s: u128,
    other_refund_liabilities_e8s: u128,
    new_refund_reserve_e8s: u64,
) -> bool {
    u128::from(default_balance_e8s) + u128::from(incoming_principal_e8s)
        >= committed_backing_e8s
            .saturating_add(other_refund_liabilities_e8s)
            .saturating_add(u128::from(new_refund_reserve_e8s))
}

/// Refund a previously pulled 3USD amount from the protocol's reserves
/// subaccount back to the stability pool. Used by `stability_pool_liquidate_with_reserves`
/// when the second-stage backend call fails after `transfer_3usd_to_reserves`
/// already moved tokens. Wave-4 ICC-002.
///
/// Persist the full-principal refund before dispatch. The durable worker pins
/// the fee and checks reserve liquidity before transferring, so this entry
/// point never creates an unjournaled ambiguous ledger call.
async fn refund_3usd_to_stability_pool(
    three_usd_ledger: Principal,
    sp_caller: Principal,
    amount_e8s: u64,
    vault_id: u64,
) {
    // Journal the full principal before any refund transfer. The worker pins
    // the fee, reserves protocol-owned fee liquidity, and sends the full
    // principal with fee: Some(fee), so the SP receives exactly the amount that
    // was previously pulled even when the ledger fee is nonzero.
    if amount_e8s == 0 {
        return;
    }
    let refund_nonce = mutate_state(|s| s.next_op_nonce());
    enqueue_pending_3usd_refund(
        three_usd_ledger,
        sp_caller,
        amount_e8s,
        vault_id,
        refund_nonce,
    );
}

/// Persist a stranded 3USD reserve refund so `process_pending_transfer` heals it.
/// Keyed by `op_nonce`, which is reused across retries so the 3USD ledger
/// deduplicates a previously-committed-but-reply-lost transfer.
fn enqueue_pending_3usd_refund(
    three_usd_ledger: Principal,
    sp_caller: Principal,
    amount_e8s: u64,
    vault_id: u64,
    op_nonce: u128,
) {
    let Some(refund) = rumi_protocol_backend::management::new_legacy_three_usd_refund(
        sp_caller,
        three_usd_ledger,
        amount_e8s,
        vault_id,
        op_nonce,
    ) else {
        return;
    };
    mutate_state(|s| {
        s.pending_3usd_refunds.insert(op_nonce, refund);
    });
    // Kick the durable-transfer drain loop so the refund is retried promptly
    // (it self-reschedules every 5s while any queue is non-empty).
    ic_cdk::spawn(rumi_protocol_backend::process_pending_transfer());
}

/// Unresolved 3USD reserve refunds. Settled rows remain durable tombstones in
/// state but are omitted here so monitoring does not report paid liabilities
/// as still owed.
#[derive(candid::CandidType, Clone)]
struct LegacyPendingThreeUsdRefund {
    retry_count: u8,
    vault_id: u64,
    amount_e8s: u64,
    ledger: Principal,
    op_nonce: u128,
    stability_pool: Principal,
}

#[query]
#[candid_method(query)]
fn get_pending_3usd_refunds() -> Vec<LegacyPendingThreeUsdRefund> {
    read_state(|s| s.pending_3usd_refunds.values().filter(|row| row.resolution.is_none()).map(|row| LegacyPendingThreeUsdRefund {
        retry_count: row.retry_count,
        vault_id: row.vault_id,
        amount_e8s: row.amount_e8s,
        ledger: row.ledger,
        op_nonce: row.op_nonce,
        stability_pool: row.stability_pool,
    }).collect())
}

/// Developer-only raw inventory of retained 3USD reserve refund, V2 ingress,
/// proof-result, and payout reconciliation rows. Terminal rows remain visible.
#[candid_method(query)]
#[query]
fn get_three_usd_reserve_inventory_page(
    after: Option<rumi_protocol_backend::three_usd_inventory::ThreeUsdReserveInventoryCursor>,
    limit: u16,
) -> Result<
    rumi_protocol_backend::three_usd_inventory::ThreeUsdReserveInventoryPage,
    ProtocolError,
> {
    rumi_protocol_backend::three_usd_inventory::page(ic_cdk::caller(), after, limit)
        .map_err(ProtocolError::GenericError)
}

/// Net 3USD principal retained in protocol reserves from stability pool liquidations (e8s).
#[query]
#[candid_method(query)]
fn get_protocol_3usd_reserves() -> u64 {
    read_state(|s| s.protocol_3usd_reserves)
}

// Get stability pool configuration
#[query]
#[candid_method(query)]
fn get_stability_pool_config() -> StabilityPoolConfig {
    read_state(|s| {
        StabilityPoolConfig {
            stability_pool_canister: s.stability_pool_canister,
            liquidation_discount: 10, // 10% discount for stability pool
            enabled: s.stability_pool_canister.is_some(),
        }
    })
}

// Add the new partial liquidate vault endpoint
#[candid_method(update)]
#[update]
async fn partial_liquidate_vault(arg: VaultArg) -> Result<SuccessWithFee, ProtocolError> {
    validate_call().await?;
    validate_liquidation_not_frozen()?;
    validate_price_for_liquidation()?;
    validate_freshness_for_vault(arg.vault_id).await?;
    check_postcondition(rumi_protocol_backend::vault::partial_liquidate_vault(arg).await)
}

/// Legacy entry point used by the layout's at-risk banner and the
/// liquidator hot path. Returns the first `MAX_LIQUIDATABLE_LEGACY_PAGE`
/// liquidatable vaults by ascending `vault_id`. New callers should
/// use `get_liquidatable_vaults_page` for full enumeration.
///
/// Audit Wave 9a (DOS-004): bounds reply size and per-call instructions
/// when a price drop pushes many vaults underwater simultaneously.
#[candid_method(query)]
#[query]
fn get_liquidatable_vaults() -> Vec<CandidVault> {
    // Wave 9a (DOS-004) shares `MAX_VAULTS_LEGACY_PAGE` with the other
    // vault enumeration legacy entry points; the cap is the same.
    read_state(|s| {
        // Dummy rate for compute_collateral_ratio parameter (it uses per-collateral price internally)
        let dummy_rate = s.last_icp_rate.unwrap_or(UsdIcp::from(dec!(0.0)));

        s.vault_id_to_vaults
            .values()
            .filter(|vault| {
                if s.has_pending_nicp_claim(vault.vault_id) { return false; }
                let ratio = rumi_protocol_backend::compute_collateral_ratio(vault, dummy_rate, s);
                // Zero ratio means no price available — don't mark as liquidatable
                if ratio == Ratio::from(Decimal::ZERO) {
                    return false;
                }
                ratio < s.get_min_liquidation_ratio_for(&vault.collateral_type)
            })
            .take(MAX_VAULTS_LEGACY_PAGE)
            .cloned()
            .map(|vault| CandidVault::from_state(vault, s))
            .collect::<Vec<CandidVault>>()
    })
}

/// Current point quote for the SP's public fallback. The receiving SP still
/// verifies bindings and obtains a durable backend reservation before payment.
#[candid_method(query)]
#[query]
fn get_stability_pool_liquidation_candidate(
    vault_id: u64,
) -> Option<rumi_protocol_backend::LiquidatableVaultInfo> {
    read_state(|state| rumi_protocol_backend::stability_pool_liquidation_candidate(state, vault_id))
}

/// Paginated enumeration of currently-liquidatable vaults, ordered
/// ascending by `vault_id` starting at `start_id`. `limit` is capped
/// at `MAX_VAULTS_PAGE_LIMIT` (the same cap as `get_vaults_page`).
/// `next_start_id` carries the cursor for the next page, or `None`
/// once the scan has reached the end of the vault map.
///
/// Audit Wave 9a (DOS-004): pairs with `get_vaults_page` to give the
/// liquidations UI bounded-cost paging at any TVL.
#[candid_method(query)]
#[query]
fn get_liquidatable_vaults_page(start_id: u64, limit: u64) -> VaultsPageResponse {
    let limit = limit.min(MAX_VAULTS_PAGE_LIMIT) as usize;

    read_state(|s| {
        let dummy_rate = s.last_icp_rate.unwrap_or(UsdIcp::from(dec!(0.0)));

        let mut vaults = Vec::with_capacity(limit);
        let mut next_start_id: Option<u64> = None;
        for (id, vault) in s.vault_id_to_vaults.range(start_id..) {
            if s.has_pending_nicp_claim(*id) { continue; }
            let ratio = rumi_protocol_backend::compute_collateral_ratio(vault, dummy_rate, s);
            if ratio == Ratio::from(Decimal::ZERO) {
                continue;
            }
            if ratio < s.get_min_liquidation_ratio_for(&vault.collateral_type) {
                if vaults.len() == limit {
                    next_start_id = Some(*id);
                    break;
                }
                vaults.push(CandidVault::from_state(vault.clone(), s));
            }
        }
        VaultsPageResponse {
            vaults,
            next_start_id,
        }
    })
}

/// Legacy bulk vault enumeration. Returns the first
/// `MAX_VAULTS_LEGACY_PAGE` vaults by ascending `vault_id`. New
/// callers should use `get_vaults_page` for full enumeration.
///
/// Audit Wave 9a (DOS-004): the unbounded clone+encode path scaled
/// linearly with `vault_id_to_vaults.len()` — the cap keeps a single
/// call inside the cycle budget at any TVL.
#[candid_method(query)]
#[query]
fn get_all_vaults() -> Vec<CandidVault> {
    read_state(|s| {
        s.vault_id_to_vaults
            .values()
            .take(MAX_VAULTS_LEGACY_PAGE)
            .cloned()
            .map(|vault| CandidVault::from_state(vault, s))
            .collect::<Vec<CandidVault>>()
    })
}

// Liquidity related operations
#[candid_method(update)]
#[update]
async fn provide_liquidity(amount: u64) -> Result<u64, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::liquidity_pool::provide_liquidity(amount).await)
}

#[candid_method(update)]
#[update]
async fn withdraw_liquidity(amount: u64) -> Result<u64, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::liquidity_pool::withdraw_liquidity(amount).await)
}

#[candid_method(update)]
#[update]
async fn withdraw_liquidity_with_id(request_id: u128, amount_e8s: u64) -> Result<u64, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::liquidity_pool::withdraw_liquidity_with_id(request_id, amount_e8s).await)
}

#[candid_method(query)]
#[query]
fn get_my_liquidity_withdrawal_status() -> Option<rumi_protocol_backend::state::LiquidityWithdrawStatus> {
    rumi_protocol_backend::liquidity_pool::my_liquidity_withdrawal_status()
}

#[candid_method(update)]
#[update]
async fn reconcile_liquidity_withdrawal_from_block(request_id: u128, candidate_block_index: u64) -> Result<u64, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::liquidity_pool::reconcile_liquidity_withdrawal_from_block(request_id, candidate_block_index).await)
}

#[candid_method(update)]
#[update]
async fn claim_liquidity_returns() -> Result<u64, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::liquidity_pool::claim_liquidity_returns().await)
}

/// Transform function for HTTPS outcalls (CoinGecko price fetches).
/// Strips response headers so all replicas reach consensus on the same payload.
#[query]
fn coingecko_transform(
    args: ic_cdk::api::management_canister::http_request::TransformArgs,
) -> ic_cdk::api::management_canister::http_request::HttpResponse {
    ic_cdk::api::management_canister::http_request::HttpResponse {
        status: args.response.status,
        headers: vec![], // Strip headers — they vary across replicas
        body: args.response.body,
    }
}

// ─── Native XRP rail (experimental/dormant chains::xrp) — P1 wiring ───────────
// HTTPS-outcall transforms for the rippled JSON-RPC reads/submit. Each delegates
// to the consensus-safe reducer in `chains::xrp::xrp_rpc` (HTTP status pinned, body
// reduced to only the consumed fields) so the rail's outcalls resolve them by
// name. Registered as plain queries, like `coingecko_transform`.

#[query]
fn xrp_transform_account(
    args: ic_cdk::api::management_canister::http_request::TransformArgs,
) -> ic_cdk::api::management_canister::http_request::HttpResponse {
    rumi_protocol_backend::chains::xrp::xrp_rpc::transform_account(args)
}

#[query]
fn xrp_transform_server(
    args: ic_cdk::api::management_canister::http_request::TransformArgs,
) -> ic_cdk::api::management_canister::http_request::HttpResponse {
    rumi_protocol_backend::chains::xrp::xrp_rpc::transform_server(args)
}

#[query]
fn xrp_transform_submit(
    args: ic_cdk::api::management_canister::http_request::TransformArgs,
) -> ic_cdk::api::management_canister::http_request::HttpResponse {
    rumi_protocol_backend::chains::xrp::xrp_rpc::transform_submit(args)
}

#[query]
fn xrp_transform_tx(
    args: ic_cdk::api::management_canister::http_request::TransformArgs,
) -> ic_cdk::api::management_canister::http_request::HttpResponse {
    rumi_protocol_backend::chains::xrp::xrp_rpc::transform_tx(args)
}

// Issued-token (icUSD) lane transforms: strict reducers (status pinned, only the
// consumed fields kept) for trust lines, validated receipts, issuer history and
// server_info coverage. Read-only; no money-moving endpoint is added here.

#[query]
fn xrp_transform_lines(
    args: ic_cdk::api::management_canister::http_request::TransformArgs,
) -> ic_cdk::api::management_canister::http_request::HttpResponse {
    rumi_protocol_backend::chains::xrp::issued_rpc::transform_lines(args)
}

#[query]
fn xrp_transform_issued_tx(
    args: ic_cdk::api::management_canister::http_request::TransformArgs,
) -> ic_cdk::api::management_canister::http_request::HttpResponse {
    rumi_protocol_backend::chains::xrp::issued_rpc::transform_issued_tx(args)
}

#[query]
fn xrp_transform_account_tx(
    args: ic_cdk::api::management_canister::http_request::TransformArgs,
) -> ic_cdk::api::management_canister::http_request::HttpResponse {
    rumi_protocol_backend::chains::xrp::issued_rpc::transform_account_tx(args)
}

#[query]
fn xrp_transform_server_info(
    args: ic_cdk::api::management_canister::http_request::TransformArgs,
) -> ic_cdk::api::management_canister::http_request::HttpResponse {
    rumi_protocol_backend::chains::xrp::issued_rpc::transform_server_info(args)
}

// XRPL build-environment marker. The final Wasm carries a PUBLIC custom section
// `rumi:xrpl-environment` whose value is `production` for every normal build and
// `testnet-fixture` for the default-off `xrpl-testnet-fixture` artifact (the latter
// also exports the `xrpl_fixture_environment_marker` query below). It is a
// `link_section` static (not an `ic-wasm metadata` post-step) so it travels with the
// code and survives `ic-wasm shrink`. `scripts/verify-xrpl-icusd-artifact.sh
// --require-mainnet`, run by the normal backend build, rejects a fixture marker or
// query; the fixture runner requires them.
#[cfg(all(target_arch = "wasm32", not(feature = "xrpl-testnet-fixture")))]
#[used]
#[link_section = "icp:public rumi:xrpl-environment"]
static XRPL_ENVIRONMENT_MARKER: [u8; 10] = *b"production";

#[cfg(all(target_arch = "wasm32", feature = "xrpl-testnet-fixture"))]
#[used]
#[link_section = "icp:public rumi:xrpl-environment"]
static XRPL_ENVIRONMENT_MARKER: [u8; 15] = *b"testnet-fixture";

/// Feature-only (fixture artifact) marker query; absent from every normal build and
/// deliberately not in the Candid file.
#[cfg(feature = "xrpl-testnet-fixture")]
#[query]
fn xrpl_fixture_environment_marker() -> String {
    rumi_protocol_backend::chains::xrp::network::build_environment().to_string()
}

// Issuer-side token-lane transforms (account state, base fee, owner-directory probe).

#[query]
fn xrp_transform_issuer_account(
    args: ic_cdk::api::management_canister::http_request::TransformArgs,
) -> ic_cdk::api::management_canister::http_request::HttpResponse {
    rumi_protocol_backend::chains::xrp::issuer_rpc::transform_issuer_account(args)
}

#[query]
fn xrp_transform_fee(
    args: ic_cdk::api::management_canister::http_request::TransformArgs,
) -> ic_cdk::api::management_canister::http_request::HttpResponse {
    rumi_protocol_backend::chains::xrp::issuer_rpc::transform_fee(args)
}

#[query]
fn xrp_transform_issuer_objects(
    args: ic_cdk::api::management_canister::http_request::TransformArgs,
) -> ic_cdk::api::management_canister::http_request::HttpResponse {
    rumi_protocol_backend::chains::xrp::issuer_rpc::transform_objects(args)
}

// ─── XRPL icUSD lane (Task 3 foundation; DISABLED until configured) ───────────
// User methods reject anonymous callers and are caller-scoped (another principal's
// operation is "not found"). Admin methods are controller-only. Nothing here signs
// arbitrary bytes: the issuer sequencer only signs transactions it built from a
// persisted, owner-authorized operation or the explicit-policy setup steps.

use rumi_protocol_backend::xrpl_icusd::{
    self as xrpl, BorrowToXrplArg, ConfigureXrplIcusdArg, CoverageReport, IssueFromCanonicalArg, IssuerSetupStatus,
    ObserveRepaymentArg, OperationPage, OperationView, PrepareRepaymentArg, PublicXrplIcusdConfig,
    QuarantinedReceiptView, RepaymentIntentView, ResolveClaimArg, SetPausesArg, XrplIcusdError,
};

fn xrpl_require_controller() -> Result<(), XrplIcusdError> {
    if ic_cdk::api::is_controller(&ic_cdk::caller()) {
        Ok(())
    } else {
        Err(XrplIcusdError::Unauthorized)
    }
}

/// Public, key-free configuration of the XRPL icUSD lane.
#[candid_method(query)]
#[query]
fn get_xrpl_icusd_config() -> PublicXrplIcusdConfig {
    xrpl::get_public_config()
}

/// Move canonical icUSD (explicit ICRC-2 allowance, stable-nonce pull) into escrow and
/// issue the same amount on the XRPL to `recipient`. Creates NO debt and NO fee.
#[candid_method(update)]
#[update]
async fn issue_xrpl_from_canonical(
    arg: IssueFromCanonicalArg,
) -> Result<OperationView, XrplIcusdError> {
    xrpl::issue_from_canonical(ic_cdk::caller(), arg).await
}

/// Borrow icUSD against the caller's own native-XRP vault and deliver it as XRPL
/// icUSD to `recipient` (a funded classic account with the exact trust line). Debt
/// is recorded through the normal borrow event only after the canonical escrow mint
/// is proven; delivery then follows as a backed, owner-held claim.
#[candid_method(update)]
#[update]
async fn borrow_to_xrpl(arg: BorrowToXrplArg) -> Result<OperationView, XrplIcusdError> {
    let caller = ic_cdk::caller();
    if caller == Principal::anonymous() {
        return Err(XrplIcusdError::AnonymousCaller);
    }
    validate_authenticated_not_frozen().map_err(xrpl::borrow::map_protocol_error)?;
    // An exact retry of an accepted request resolves the existing operation and
    // must not depend on a fresh price or an unchanged mode.
    let already_accepted = <[u8; 32]>::try_from(arg.request_nonce.as_slice())
        .map(|n| {
            read_state(|s| s.xrpl_icusd.request_nonce_index.contains_key(&(caller, n)))
        })
        .unwrap_or(false);
    if !already_accepted {
        validate_call().await.map_err(xrpl::borrow::map_protocol_error)?;
        validate_mode().map_err(xrpl::borrow::map_protocol_error)?;
        // ORACLE-001: refresh this vault's collateral price before debt increases.
        validate_freshness_for_vault(arg.vault_id)
            .await
            .map_err(xrpl::borrow::map_protocol_error)?;
    }
    xrpl::borrow::borrow_to_xrpl(caller, arg).await
}

/// Owner-scoped: drive one of the caller's operations forward (reconciliation stays
/// available while issuance or settlement is paused).
#[candid_method(update)]
#[update]
async fn resume_xrpl_operation(operation_id: u64) -> Result<OperationView, XrplIcusdError> {
    xrpl::resume_operation(ic_cdk::caller(), operation_id).await
}

/// Owner-scoped claim resolution: take the canonical backing back, or reissue on the
/// XRPL. Refused while a signed issuance for the claim is unresolved.
#[candid_method(update)]
#[update]
async fn resolve_xrpl_claim(arg: ResolveClaimArg) -> Result<OperationView, XrplIcusdError> {
    xrpl::resolve_claim(ic_cdk::caller(), arg).await
}

/// Prepare a repayment of the caller's own XRP-vault debt with XRPL icUSD. Returns the
/// exact `Payment` (to the issuer, with a unique never-reused destination tag) the
/// wallet must sign. Nothing is credited until the backend itself verifies the
/// validated return; `top_up_operation` binds a follow-up payment to a HELD repayment.
#[candid_method(update)]
#[update]
fn prepare_xrpl_repayment(arg: PrepareRepaymentArg) -> Result<RepaymentIntentView, XrplIcusdError> {
    validate_authenticated_not_frozen().map_err(xrpl::borrow::map_protocol_error)?;
    xrpl::repay::prepare_xrpl_repayment(ic_cdk::caller(), arg)
}

/// A wallet-reported transaction hash is a HINT only: the backend re-reads and
/// verifies the transaction itself (the same private consumer as the issuer-history
/// scan, so a return found by both applies once). Owner-only and throttled.
#[candid_method(update)]
#[update]
async fn observe_xrpl_repayment(arg: ObserveRepaymentArg) -> Result<OperationView, XrplIcusdError> {
    xrpl::observer::observe_xrpl_repayment(ic_cdk::caller(), arg).await
}

/// Caller-scoped, paged (at most 50 rows).
#[candid_method(query)]
#[query]
fn get_my_xrpl_operations(cursor: Option<u64>, limit: u32) -> OperationPage {
    xrpl::get_operations(ic_cdk::caller(), cursor, limit)
}

#[candid_method(update)]
#[update]
async fn configure_xrpl_icusd(
    arg: ConfigureXrplIcusdArg,
) -> Result<PublicXrplIcusdConfig, XrplIcusdError> {
    xrpl_require_controller()?;
    xrpl::configure(arg).await
}

#[candid_method(update)]
#[update]
fn set_xrpl_icusd_pauses(arg: SetPausesArg) -> Result<PublicXrplIcusdConfig, XrplIcusdError> {
    xrpl_require_controller()?;
    Ok(xrpl::set_pauses(arg))
}

#[candid_method(update)]
#[update]
async fn verify_xrpl_icusd_minting_account(
) -> Result<icrc_ledger_types::icrc1::account::Account, XrplIcusdError> {
    xrpl_require_controller()?;
    xrpl::verify_minting_account().await
}

#[candid_method(update)]
#[update]
async fn run_xrpl_issuer_setup_step() -> Result<IssuerSetupStatus, XrplIcusdError> {
    xrpl_require_controller()?;
    xrpl::run_issuer_setup_step().await
}

/// Refreshes and returns the coverage report (escrow balance vs liabilities vs the
/// fixed-ledger issuer obligation snapshot).
#[candid_method(update)]
#[update]
async fn get_xrpl_icusd_coverage() -> Result<CoverageReport, XrplIcusdError> {
    xrpl_require_controller()?;
    xrpl::coverage_report().await
}

/// Controller-only: the value-bearing receipts held in quarantine (their value left
/// `O` and is part of `H`; none is credited as debt repayment).
#[candid_method(query)]
#[query]
fn get_xrpl_quarantined_receipts() -> Result<Vec<QuarantinedReceiptView>, XrplIcusdError> {
    xrpl_require_controller()?;
    Ok(read_state(|s| {
        s.xrpl_icusd
            .quarantined_receipts
            .values()
            .map(QuarantinedReceiptView::from)
            .collect()
    }))
}

/// Controller-only: re-read a quarantined transaction through the provider quorum and
/// book its value into the verified sender's refundable aggregate. There is no
/// assertion-only path: the amount comes from the re-verified receipt and must match
/// the quarantine record and the receipt's own issuer-line metadata.
#[candid_method(update)]
#[update]
async fn reconcile_xrpl_quarantined_receipt(
    tx_hash: String,
) -> Result<QuarantinedReceiptView, XrplIcusdError> {
    xrpl_require_controller()?;
    xrpl::observer::reconcile_quarantined_receipt(tx_hash).await
}

/// Controller-only: per-transaction evidence for value held in an overflow bucket
/// (contributions at or above the auto-refund threshold; bounded).
#[candid_method(query)]
#[query]
fn get_xrpl_overflow_evidence() -> Result<Vec<QuarantinedReceiptView>, XrplIcusdError> {
    xrpl_require_controller()?;
    Ok(read_state(|s| {
        s.xrpl_icusd
            .overflow_evidence
            .values()
            .map(xrpl::observer::overflow_view)
            .collect()
    }))
}

/// Controller-only: re-read ONE overflow receipt through the provider quorum and move
/// exactly its amount from the overflow bucket to the verified sender's attributed
/// aggregate (refundable at the threshold). Works once per receipt; there is no
/// assertion-only path.
#[candid_method(update)]
#[update]
async fn reconcile_xrpl_overflow_receipt(
    tx_hash: String,
) -> Result<QuarantinedReceiptView, XrplIcusdError> {
    xrpl_require_controller()?;
    xrpl::observer::reconcile_overflow_receipt(tx_hash).await
}

/// Controller-only: retry a HELD borrow fee-remainder mint (no treasury at the debt
/// commit, or the automatic fresh-nonce budget is exhausted). Refused unless every
/// earlier fee-mint job is proven unexecuted.
#[candid_method(update)]
#[update]
async fn retry_xrpl_fee_mint(operation_id: u64) -> Result<OperationView, XrplIcusdError> {
    xrpl_require_controller()?;
    mutate_state(|s| {
        xrpl::borrow::operator_retry_fee_mint(s, operation_id, ic_cdk::api::time())
    })?;
    xrpl::ensure_xrpl_tick_scheduled();
    let _ = xrpl::run_op_step(operation_id).await;
    read_state(|s| s.xrpl_icusd.op(operation_id).map(xrpl::operation_view))
        .ok_or(XrplIcusdError::NotFound)
}

/// Controller-only: resolve a replay-rebuilt borrow (`NextAction::ReconcileMint`) by
/// supplying the ledger block of its escrow mint. The block is fetched and verified
/// against the reservation terms; without a block the borrow stays surfaced.
#[candid_method(update)]
#[update]
async fn reconcile_xrpl_borrow_mint(
    operation_id: u64,
    block_index: u64,
) -> Result<OperationView, XrplIcusdError> {
    xrpl_require_controller()?;
    xrpl::borrow::reconcile_borrow_mint(operation_id, block_index).await?;
    read_state(|s| s.xrpl_icusd.op(operation_id).map(xrpl::operation_view))
        .ok_or(XrplIcusdError::NotFound)
}

/// Developer-only guard for the experimental XRP observability endpoints below.
fn xrp_require_developer() -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal == caller) {
        Ok(())
    } else {
        Err(ProtocolError::GenericError(
            "Only the developer may call the experimental XRP endpoints".to_string(),
        ))
    }
}

fn xrp_require_production_schnorr_key() -> Result<(), ProtocolError> {
    let configured_key = rumi_protocol_backend::chains::xrp::config::xrp_schnorr_key_name();
    // Same key gate as the collateral guardrails: production `key_1` in every normal
    // build; only the default-off `xrpl-testnet-fixture` artifact accepts `test_key_1`.
    if rumi_protocol_backend::state::xrp_collateral_key_ok(&configured_key) {
        return Ok(());
    }
    let required = rumi_protocol_backend::chains::xrp::network::expected_collateral_key_name();
    let kind = if rumi_protocol_backend::chains::xrp::network::FIXTURE_BUILD {
        "fixture"
    } else {
        "production"
    };
    Err(ProtocolError::GenericError(format!(
        "XRP collateral registration requires {kind} Schnorr key {required} (configured: {configured_key})"
    )))
}

fn validate_xrp_schnorr_key_change(name: &str, has_xrp_state: bool) -> Result<(), ProtocolError> {
    if name != rumi_protocol_backend::chains::xrp::config::XRP_TEST_SCHNORR_KEY_NAME
        && name != rumi_protocol_backend::chains::xrp::config::XRP_PRODUCTION_SCHNORR_KEY_NAME
    {
        return Err(ProtocolError::GenericError(format!(
            "unsupported XRP Schnorr key name '{name}' (expected test_key_1 or key_1)"
        )));
    }
    if has_xrp_state {
        return Err(ProtocolError::GenericError(
            "cannot change the XRP Schnorr key after XRP collateral state exists".to_string(),
        ));
    }
    Ok(())
}

fn xrp_has_key_bound_state() -> bool {
    let xrp_ct = rumi_protocol_backend::state::xrp_collateral_principal();
    read_state(|s| {
        s.collateral_configs.contains_key(&xrp_ct)
            || !s.xrp_pending_deposits.is_empty()
            || !s.xrp_claims.is_empty()
            || s.vault_id_to_vaults
                .values()
                .any(|vault| vault.collateral_type == xrp_ct)
    })
}

#[candid_method(update)]
#[update]
fn set_xrp_schnorr_key_name(name: String) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if !read_state(|s| s.developer_principal == caller) {
        return Err(ProtocolError::GenericError(
            "Only developer can set XRP Schnorr key".to_string(),
        ));
    }
    validate_xrp_schnorr_key_change(&name, xrp_has_key_bound_state())?;
    mutate_state(|s| s.xrp_schnorr_key_name = name.clone());
    log!(
        INFO,
        "[set_xrp_schnorr_key_name] XRP Schnorr key set to {}",
        name
    );
    Ok(())
}

#[candid_method(query)]
#[query]
fn get_xrp_schnorr_key_name() -> String {
    rumi_protocol_backend::chains::xrp::config::xrp_schnorr_key_name()
}

/// P1 observability (developer-gated, no funds touched): derive the protocol's XRP
/// settlement (custody) classic address via threshold Ed25519 and return it, so an
/// operator can see it on XRPL testnet. The chains::xrp module is dormant; this
/// only derives a public address (derivation is free and idempotent).
#[update]
async fn xrp_settlement_address() -> Result<String, ProtocolError> {
    xrp_require_developer()?;
    let path = rumi_protocol_backend::chains::xrp::ted25519::settlement_derivation_path(
        rumi_protocol_backend::chains::xrp::XRP_CHAIN_ID,
    );
    rumi_protocol_backend::chains::xrp::ted25519::derive_xrp_address(path)
        .await
        .map(|(_pubkey, addr)| addr)
        .map_err(|e| ProtocolError::GenericError(format!("xrp settlement derive failed: {e}")))
}

/// P1 observability (developer-gated): derive the per-vault XRP custody address for
/// `(user, nonce)` via threshold Ed25519 — the address a future XRP vault would
/// publish for deposits. No state is written (derivation is idempotent).
#[update]
async fn xrp_custody_address(user: Principal, nonce: u64) -> Result<String, ProtocolError> {
    xrp_require_developer()?;
    let path = rumi_protocol_backend::chains::xrp::ted25519::custody_derivation_path(
        rumi_protocol_backend::chains::xrp::XRP_CHAIN_ID,
        user,
        nonce,
    );
    rumi_protocol_backend::chains::xrp::ted25519::derive_xrp_address(path)
        .await
        .map(|(_pubkey, addr)| addr)
        .map_err(|e| ProtocolError::GenericError(format!("xrp custody derive failed: {e}")))
}

/// P1 observability (developer-gated): read an XRP account's balance in drops from
/// a public rippled node via the rail's consensus-retry-wrapped outcall. Confirms
/// the transform shims above resolve and the outcall path works end to end on
/// testnet. Returns 0 for an unfunded account.
#[update]
async fn xrp_balance(address: String) -> Result<u64, ProtocolError> {
    xrp_require_developer()?;
    let acct = rumi_protocol_backend::chains::xrp::xrp_rpc::fetch_account_info(&address)
        .await
        .map_err(|e| ProtocolError::GenericError(format!("xrp account_info failed: {e}")))?;
    u64::try_from(acct.balance_drops)
        .map_err(|_| ProtocolError::GenericError("xrp balance exceeds u64 drops".to_string()))
}

/// P3 (native-XRP collateral): open a vault in open-then-verify staging and return
/// its XRPL custody address to fund. No collateral credited, no icUSD minted.
/// Errors until native-XRP collateral is registered (P5).
#[update]
async fn open_xrp_vault() -> Result<rumi_protocol_backend::vault::XrpVaultOpenInfo, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::vault::open_xrp_vault().await)
}

/// P3 (native-XRP collateral): verify the deposit to a vault's custody address and
/// credit it as collateral (creating the Vault with zero debt). Owner-only,
/// idempotent. Borrow icUSD afterwards via the normal `borrow_from_vault`.
#[update]
async fn confirm_xrp_deposit(vault_id: u64) -> Result<u64, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::vault::confirm_xrp_deposit(vault_id).await)
}

/// SEC-11: authenticated existing-owner custody address and bounded origin bootstrap.
#[update]
async fn get_xrp_vault_deposit_address(
    vault_id: u64,
    opening_event_index: Option<u64>,
) -> Result<rumi_protocol_backend::xrp_vault_deposit::XrpVaultDepositAddress, ProtocolError> {
    validate_authenticated_not_frozen()?;
    check_postcondition(
        rumi_protocol_backend::xrp_vault_deposit::get_xrp_vault_deposit_address(vault_id, opening_event_index).await,
    )
}

/// SEC-11: credit exactly one validated direct native Payment, never a balance delta.
#[update]
async fn confirm_xrp_vault_topup(
    vault_id: u64,
    tx_hash: String,
    opening_event_index: Option<u64>,
) -> Result<u64, ProtocolError> {
    validate_authenticated_not_frozen()?;
    check_postcondition(
        rumi_protocol_backend::xrp_vault_deposit::confirm_xrp_vault_topup(vault_id, tx_hash, opening_event_index).await,
    )
}

#[query]
fn xrp_transform_deposit_receipt(
    args: ic_cdk::api::management_canister::http_request::TransformArgs,
) -> ic_cdk::api::management_canister::http_request::HttpResponse {
    rumi_protocol_backend::chains::xrp::deposit_rpc::transform(args)
}

/// P4 (native-XRP collateral): settle an XRP collateral claim by signing +
/// submitting a Payment from the source vault's custody address to `destination`
/// (claimant bears the fee). Claimant-only. Returns the local tx hash.
#[update]
async fn settle_xrp_claim(claim_id: u64, destination: String) -> Result<String, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::vault::settle_xrp_claim(claim_id, destination).await)
}

/// XRP-007: settle an XRP collateral claim to a destination that requires an XRPL
/// destination tag. The legacy untagged endpoint remains available for ordinary
/// self-custody addresses.
#[update]
async fn settle_xrp_claim_with_tag(
    claim_id: u64,
    destination: String,
    destination_tag: u32,
) -> Result<String, ProtocolError> {
    validate_call().await?;
    check_postcondition(
        rumi_protocol_backend::vault::settle_xrp_claim_with_tag(
            claim_id,
            destination,
            Some(destination_tag),
        )
        .await,
    )
}

/// SP auto-settlement sweep: settle a depositor's XRP payout claim to the
/// XRPL address they registered when opting into XRP absorption. Caller must
/// be the registered stability pool; the claim must belong to `claimant`;
/// quarantined claims are refused. Delegates to the same settlement machinery
/// as the claimant-facing endpoints (per-custody sequence lock +
/// confirm-before-sign idempotency), so an SP sweep racing a manual settle
/// click cannot double-pay.
#[update]
async fn stability_pool_settle_xrp_claim(
    claim_id: u64,
    claimant: Principal,
    destination: String,
    destination_tag: Option<u32>,
) -> Result<String, ProtocolError> {
    validate_call().await?;
    let caller = ic_cdk::caller();
    read_state(|s| {
        rumi_protocol_backend::vault::validate_sp_settle_xrp_claim_in_state(
            s, caller, claim_id, claimant,
        )
    })?;
    check_postcondition(
        rumi_protocol_backend::vault::settle_xrp_claim_automatically_as(
            claimant,
            claim_id,
            destination,
            destination_tag,
        )
        .await,
    )
}

/// XRP-006: owner cancellation verifies live XRPL state and marks the open as a
/// recoverable tombstone; the original owner/address binding is never deleted.
#[update]
async fn cancel_xrp_pending_open(vault_id: u64) -> Result<(), ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::vault::cancel_xrp_pending_open(vault_id).await)
}

/// Grant a one-time permit for a principal to open one new native-XRP vault.
/// Public permissionless XRP opens remain disabled until a scarce-cost admission
/// design exists.
#[candid_method(update)]
#[update]
async fn grant_xrp_open_permit(principal: Principal) -> Result<bool, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::vault::grant_xrp_open_permit(principal))
}

/// Revoke a principal's unused XRP open permit and any in-flight reservation.
#[candid_method(update)]
#[update]
async fn revoke_xrp_open_permit(principal: Principal) -> Result<bool, ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::vault::revoke_xrp_open_permit(principal))
}

/// Developer readback for the current XRP open permit allowlist.
#[candid_method(query)]
#[query]
fn get_xrp_open_permits() -> Result<Vec<Principal>, ProtocolError> {
    rumi_protocol_backend::vault::get_xrp_open_permits()
}

/// Caller readback for their own one-time XRP open permit.
#[candid_method(query)]
#[query]
fn get_my_xrp_open_permit() -> bool {
    rumi_protocol_backend::vault::get_my_xrp_open_permit()
}

/// XRP-006: developer cleanup marks an abandoned native-XRP open as a durable
/// tombstone. The original custody binding remains confirmable by its owner.
#[update]
async fn sweep_xrp_pending_open(vault_id: u64) -> Result<(), ProtocolError> {
    validate_call().await?;
    check_postcondition(rumi_protocol_backend::vault::sweep_xrp_pending_open(vault_id).await)
}

/// P5 (native-XRP collateral): register XRP as a collateral (developer-gated). XRP
/// has no IC ledger, so decimals (6 / drops) and fee (0) are NOT queried;
/// custody_kind = NativeXrp routes deposits/payouts through the chains::xrp rail +
/// the XrpClaim model. Params: 150% borrow / 133% liquidation / 12% penalty / $100
/// debt ceiling; borrowing-fee + interest inherited from ICP. Calling this is the
/// deliberate act that ACTIVATES the native-XRP rail — do NOT call on mainnet
/// before the security audit.
#[update]
async fn register_xrp_collateral() -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if !read_state(|s| s.developer_principal == caller) {
        return Err(ProtocolError::GenericError(
            "Only the developer can register XRP collateral".to_string(),
        ));
    }
    xrp_require_production_schnorr_key()?;
    let xrp_ct = rumi_protocol_backend::state::xrp_collateral_principal();
    if read_state(|s| s.collateral_configs.contains_key(&xrp_ct)) {
        return Err(ProtocolError::GenericError(
            "XRP collateral already registered".to_string(),
        ));
    }

    // Inherit ICP's borrowing-fee + interest base ("same as ICP"); the dynamic
    // curves are global / inherited (rate_curve = None inside the config builder).
    let (icp_borrowing_fee, icp_interest_apr, recovery_mult) = read_state(|s| {
        let icp_ct = s.icp_collateral_type();
        let icp = s.get_collateral_config(&icp_ct);
        (
            icp.map(|c| c.borrowing_fee).unwrap_or(Ratio::from_f64(0.0)),
            icp.map(|c| c.interest_rate_apr)
                .unwrap_or(Ratio::from_f64(0.0)),
            s.recovery_cr_multiplier,
        )
    });

    let config = rumi_protocol_backend::state::xrp_collateral_config(
        icp_borrowing_fee,
        icp_interest_apr,
        recovery_mult,
    );

    mutate_state(|s| {
        event::record_add_collateral_type(s, xrp_ct, config);
    });
    // Price-fetch timer for XRP (XRC base_asset "XRP"), like any non-ICP collateral.
    rumi_protocol_backend::xrc::register_collateral_price_timer(xrp_ct);
    log!(
        INFO,
        "[register_xrp_collateral] Registered native-XRP collateral {} (150/133/12, 2,500 icUSD ceiling)",
        xrp_ct
    );
    Ok(())
}

/// P5 observability: all native-XRP vaults still awaiting their on-chain deposit
/// (created by `open_xrp_vault`, removed by `confirm_xrp_deposit`). Developer-gated
/// read (returns empty for non-developers) — ops + the e2e harness use it to see
/// the deposit-staging queue. Returns `(reserved_vault_id, pending)` pairs.
#[candid_method(query)]
#[query]
fn get_xrp_pending_deposits() -> Vec<(u64, rumi_protocol_backend::state::XrpPendingDeposit)> {
    let caller = ic_cdk::caller();
    read_state(|s| {
        if s.developer_principal != caller {
            return Vec::new();
        }
        s.xrp_pending_deposits
            .iter()
            .map(|(id, d)| (*id, d.clone()))
            .collect()
    })
}

/// P5 observability: all outstanding native-XRP claims (XRP owed out of a custody
/// address — created on withdraw/close/liquidation, removed once `settle_xrp_claim`
/// confirms the Payment validated). Developer-gated read (empty for non-developers).
/// Ops + the frontend use this to know which claims still need settling.
#[candid_method(query)]
#[query]
fn get_xrp_claims() -> Vec<(u64, rumi_protocol_backend::state::XrpClaim)> {
    let caller = ic_cdk::caller();
    read_state(|s| {
        if s.developer_principal != caller {
            return Vec::new();
        }
        s.xrp_claims
            .iter()
            .map(|(id, c)| (*id, c.clone()))
            .collect()
    })
}

/// F-03 resolution action for a quarantined native-XRP claim. The admin first verifies
/// OFF-ledger (custody `account_info` balance/Sequence + an XRPL explorer) whether the
/// divergent Payment actually delivered to the claimant, then applies one of these.
#[derive(CandidType, Deserialize, Clone, Debug)]
pub enum XrpClaimResolution {
    /// The divergent Payment DID deliver — finalize by removing the claim (no re-pay).
    ConfirmPaid,
    /// The Payment did NOT deliver — clear the quarantine + settlement so the claimant
    /// can retry `settle_xrp_claim` and be paid exactly once.
    ReleaseForRetry,
}

/// F-03 observability: native-XRP claims currently quarantined (a settlement divergence
/// is suspected — resolve via `admin_resolve_xrp_claim`). Developer-gated read.
#[candid_method(query)]
#[query]
fn get_xrp_quarantined_claims() -> Vec<(u64, rumi_protocol_backend::state::XrpClaim)> {
    let caller = ic_cdk::caller();
    read_state(|s| {
        if s.developer_principal != caller {
            return Vec::new();
        }
        s.xrp_claims
            .iter()
            .filter(|(_, c)| c.quarantine_reason.is_some())
            .map(|(id, c)| (*id, c.clone()))
            .collect()
    })
}

/// F-03 defense-in-depth: manually quarantine a native-XRP claim (e.g. ops suspects a
/// divergence the automatic Sequence guard has not yet hit). Developer-gated, idempotent.
#[candid_method(update)]
#[update]
fn admin_quarantine_xrp_claim(claim_id: u64, reason: String) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::GenericError(
            "Only the developer can quarantine XRP claims".to_string(),
        ));
    }
    mutate_state(|s| match s.xrp_claims.get_mut(&claim_id) {
        Some(c) => {
            if c.quarantine_reason.is_none() {
                c.quarantine_reason = Some(if reason.trim().is_empty() {
                    "manually quarantined by admin".to_string()
                } else {
                    reason
                });
            }
            log!(
                INFO,
                "[admin_quarantine_xrp_claim] claim #{} quarantined",
                claim_id
            );
            Ok(())
        }
        None => Err(ProtocolError::GenericError(format!(
            "No such XRP claim #{claim_id}"
        ))),
    })
}

/// F-03: resolve a quarantined native-XRP claim after off-ledger reconciliation.
/// Developer-gated. Errors if the claim is absent or not quarantined, so a resolve can
/// never silently drop a healthy, still-settle-able claim. See `XrpClaimResolution`.
#[candid_method(update)]
#[update]
fn admin_resolve_xrp_claim(
    claim_id: u64,
    resolution: XrpClaimResolution,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::GenericError(
            "Only the developer can resolve XRP claims".to_string(),
        ));
    }
    let confirm_paid = matches!(resolution, XrpClaimResolution::ConfirmPaid);
    mutate_state(|s| {
        rumi_protocol_backend::vault::resolve_quarantined_xrp_claim_snapshot(
            s,
            claim_id,
            confirm_paid,
        )
    })?;
    log!(
        INFO,
        "[admin_resolve_xrp_claim] claim #{} resolved {:?}",
        claim_id,
        resolution
    );
    Ok(())
}

/// P5 (frontend): the caller's OWN native-XRP pending deposits (those whose vault
/// the caller opened). Unlike `get_xrp_pending_deposits` (developer-gated, all
/// users), this is the per-user read the UI uses to show "send XRP to this custody
/// address" for a deposit it is still waiting on. Returns `(reserved_vault_id, pending)`.
#[candid_method(query)]
#[query]
fn get_my_xrp_pending_deposits() -> Vec<(u64, rumi_protocol_backend::state::XrpPendingDeposit)> {
    let caller = ic_cdk::caller();
    read_state(|s| {
        s.xrp_pending_deposits
            .iter()
            .filter(|(_, d)| d.owner == caller)
            .map(|(id, d)| (*id, d.clone()))
            .collect()
    })
}

/// P5 (frontend): the caller's OWN outstanding native-XRP claims (those the caller
/// is the `claimant` of — XRP owed to them from a withdraw/close/liquidation). The UI
/// uses this to list claims the user can `settle_xrp_claim` to an XRPL address.
#[candid_method(query)]
#[query]
fn get_my_xrp_claims() -> Vec<(u64, rumi_protocol_backend::state::XrpClaim)> {
    let caller = ic_cdk::caller();
    read_state(|s| {
        s.xrp_claims
            .iter()
            .filter(|(_, c)| c.claimant == caller)
            .map(|(id, c)| (*id, c.clone()))
            .collect()
    })
}

#[query]
fn http_request(req: HttpRequest) -> HttpResponse {
    use ic_metrics_encoder::MetricsEncoder;
    if ic_cdk::api::data_certificate().is_none() {
        ic_cdk::trap("update call rejected");
    }

    if req.path() == "/metrics" {
        let mut writer = MetricsEncoder::new(vec![], ic_cdk::api::time() as i64 / 1_000_000);

        fn encode_metrics(w: &mut MetricsEncoder<Vec<u8>>) -> std::io::Result<()> {
            read_state(|s| {
                w.gauge_vec("cycle_balance", "Cycle balance of this canister.")?
                    .value(
                        &[("canister", "rumi-protocol")],
                        ic_cdk::api::canister_balance128() as f64,
                    )?;

                w.encode_gauge(
                    "icusd_active_vault_count",
                    s.vault_id_to_vaults.len() as f64,
                    "Count of active vaults in the system.",
                )?;

                w.encode_gauge(
                    "rumi_vault_owners_count",
                    s.principal_to_vault_ids.keys().len() as f64,
                    "Count of owners of active vaults.",
                )?;

                w.encode_gauge(
                    "rumi_total_provided_liquidity_amount",
                    s.total_provided_liquidity_amount().to_u64() as f64,
                    "Provided amount of liquidity.",
                )?;

                w.encode_gauge(
                    "rumi_liquidity_providers_count",
                    s.liquidity_pool.len() as f64,
                    "Count of liquidity providers.",
                )?;

                w.encode_gauge(
                    "rumi_pending_margin_transfer_count",
                    s.pending_margin_transfers.len() as f64,
                    "Pending margin transfers count.",
                )?;

                w.encode_gauge(
                    "rumi_liquidity_providers_rewards",
                    s.total_available_returns().to_u64() as f64,
                    "Available rewards for liquidity providers.",
                )?;

                w.encode_gauge(
                    "rumi_pending_margin_transfers_count",
                    s.pending_margin_transfers.len() as f64,
                    "Pending margin transfers count.",
                )?;

                w.encode_gauge(
                    "rumi_pending_excess_transfers_count",
                    s.pending_excess_transfers.len() as f64,
                    "Pending excess collateral transfers count.",
                )?;

                w.encode_gauge(
                    "rumi_pending_redemption_transfer_count",
                    s.pending_redemption_transfer.len() as f64,
                    "Pending redemption transfers count.",
                )?;

                w.encode_gauge(
                    "rumi_icp_rate",
                    s.last_icp_rate.unwrap_or(UsdIcp::from(dec!(0))).to_f64(),
                    "ICP rate.",
                )?;

                let total_icp_dec = Decimal::from_u64(s.total_icp_margin_amount().0)
                    .expect("failed to construct decimal from u64")
                    / dec!(100_000_000);

                w.encode_gauge(
                    "icp_total_ICP_margin",
                    total_icp_dec.to_f64().unwrap(),
                    "Total ICP Margin.",
                )?;

                let total_tvl = total_icp_dec * s.last_icp_rate.unwrap_or(UsdIcp::from(dec!(0))).0;

                w.encode_gauge("total_tvl", total_tvl.to_f64().unwrap(), "Total TVL.")?;

                let total_borrowed_icusd_amount =
                    Decimal::from_u64(s.total_borrowed_icusd_amount().0)
                        .expect("failed to construct decimal from u64")
                        / dec!(100_000_000);

                w.encode_gauge(
                    "icusd_total_borrowed_amount",
                    total_borrowed_icusd_amount.to_f64().unwrap(),
                    "Total borrowed icusd.",
                )?;

                w.encode_gauge(
                    "total_collateral_ratio",
                    s.total_collateral_ratio.to_f64(),
                    "TCR.",
                )?;

                Ok(())
            })
        }

        match encode_metrics(&mut writer) {
            Ok(()) => HttpResponseBuilder::ok()
                .header("Content-Type", "text/plain; version=0.0.4")
                .with_body_and_content_length(writer.into_inner())
                .build(),
            Err(err) => {
                HttpResponseBuilder::server_error(format!("Failed to encode metrics: {}", err))
                    .build()
            }
        }
    } else if req.path() == "/logs" {
        use rumi_protocol_backend::logs::{Log, Priority};
        use serde_json;
        use std::str::FromStr;

        let max_skip_timestamp = match req.raw_query_param("time") {
            Some(arg) => match u64::from_str(arg) {
                Ok(value) => value,
                Err(_) => {
                    return HttpResponseBuilder::bad_request()
                        .with_body_and_content_length("failed to parse the 'time' parameter")
                        .build()
                }
            },
            None => 0,
        };

        let mut entries: Log = Default::default();

        match req.raw_query_param("priority") {
            Some(priority_str) => match Priority::from_str(priority_str) {
                Ok(priority) => match priority {
                    Priority::Info => entries.push_logs(Priority::Info),
                    Priority::TraceXrc => entries.push_logs(Priority::TraceXrc),
                    Priority::Debug => entries.push_logs(Priority::Debug),
                },
                Err(_) => entries.push_all(),
            },
            None => entries.push_all(),
        }

        entries
            .entries
            .retain(|entry| entry.timestamp >= max_skip_timestamp);
        let mut entries_bytes: Vec<u8> = serde_json::to_string(&entries)
            .unwrap_or_default()
            .into_bytes();

        // Truncate bytes to avoid having more than 2MB response.
        let max_size_bytes: usize = 1_900_000;
        entries_bytes.truncate(max_size_bytes);

        HttpResponseBuilder::ok()
            .header("Content-Type", "application/json; charset=utf-8")
            .with_body_and_content_length(entries_bytes)
            .build()
    } else if req.path() == "/dashboard" {
        use rumi_protocol_backend::dashboard::build_dashboard;

        let dashboard = build_dashboard();
        HttpResponseBuilder::ok()
            .header("Content-Type", "text/html; charset=utf-8")
            .with_body_and_content_length(dashboard)
            .build()
    } else {
        HttpResponseBuilder::not_found().build()
    }
}

#[derive(CandidType, Deserialize, Clone, Debug, PartialEq, Eq)]
struct PendingPayoutPage {
    items: Vec<PendingPayoutView>,
    next_cursor: Option<u128>,
}

#[derive(CandidType, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
enum OperatorPayoutRecoveryStatus {
    HistoryScanInProgress,
    RearmedAndAttempted,
    Settled,
    HeldAmbiguous,
    HeldForManualReview,
    HeldWithoutAbsenceProof,
    HeldUnsupportedOrLegacy,
    NotHeld,
}

#[cfg(test)]
mod operator_payout_recovery_status_tests {
    use super::{
        is_configured_payout_recovery_operator, operator_payout_recovery_status,
        OperatorPayoutRecoveryStatus,
    };
    use candid::Principal;
    use rumi_protocol_backend::numeric::ICP;
    use rumi_protocol_backend::state::{PendingMarginTransfer, PendingPayoutKind};

    fn row() -> PendingMarginTransfer {
        PendingMarginTransfer {
            vault_id: 1,
            operation_id: 2,
            payout_kind: PendingPayoutKind::Margin,
            owner: Principal::from_slice(&[3]),
            margin: ICP::new(100),
            collateral_type: Principal::from_slice(&[4]),
            retry_count: rumi_protocol_backend::MAX_PENDING_RETRIES,
            op_nonce: 5,
            ledger: Some(Principal::from_slice(&[4])),
            transfer_amount_raw: Some(90),
            held_for_manual_retry: true,
            reconciliation_required: false,
            in_flight: false,
            too_old_confirmed: false,
            history_start_index: Some(10),
            rearm_schema_version: 1,
            history_scan: None,
            history_candidate_seen: false,
            no_effect_proof: None,
            history_log_length: None,
            history_cursor: 0,
            min_net_collateral_raw: None,
        }
    }

    #[test]
    fn capped_typed_no_effect_is_explicitly_held_without_resend_or_payment_claim() {
        assert_eq!(
            operator_payout_recovery_status(&row()),
            OperatorPayoutRecoveryStatus::HeldWithoutAbsenceProof,
        );
    }

    #[test]
    fn ambiguous_outcome_stays_held_and_is_not_misreported_as_no_effect() {
        let mut row = row();
        row.reconciliation_required = true;
        assert_eq!(
            operator_payout_recovery_status(&row),
            OperatorPayoutRecoveryStatus::HeldAmbiguous,
        );
    }

    #[test]
    fn operator_endpoint_rejects_non_developer_and_anonymous_callers() {
        let developer = Principal::from_slice(&[9]);
        let pool = Principal::from_slice(&[2]);
        let bot = Principal::from_slice(&[3]);
        let user = Principal::from_slice(&[5]);
        assert!(is_configured_payout_recovery_operator(
            developer, pool, developer, Some(pool), Some(bot),
        ));
        assert!(is_configured_payout_recovery_operator(
            developer, bot, developer, Some(pool), Some(bot),
        ));
        assert!(!is_configured_payout_recovery_operator(
            developer, user, developer, Some(pool), Some(bot),
        ));
        assert!(
            rumi_protocol_backend::payout_history::recovery_actor_authorized(
                user, user, developer, Some(pool), Some(bot),
            ),
            "ordinary owner self-recovery remains available through the owner path"
        );
        assert!(!is_configured_payout_recovery_operator(
            pool, pool, developer, Some(pool), Some(bot),
        ), "the operator endpoint never inherits owner-self authorization");
        assert!(!is_configured_payout_recovery_operator(
            developer, developer, developer, Some(pool), Some(bot),
        ), "developer identity is insufficient when it is not a registered payout owner");
        assert!(!is_configured_payout_recovery_operator(
            Principal::from_slice(&[10]),
            pool,
            developer,
            Some(pool),
            Some(bot),
        ));
        assert!(!is_configured_payout_recovery_operator(
            Principal::anonymous(),
            pool,
            developer,
            Some(pool),
            Some(bot),
        ));
    }

    #[test]
    fn operator_authorization_uses_current_canister_and_developer_configuration() {
        let developer = Principal::from_slice(&[9]);
        let pool = Principal::from_slice(&[2]);
        let bot = Principal::from_slice(&[3]);
        assert!(is_configured_payout_recovery_operator(
            developer, pool, developer, Some(pool), Some(bot),
        ));
        assert!(is_configured_payout_recovery_operator(
            developer, bot, developer, Some(pool), Some(bot),
        ));
        assert!(!is_configured_payout_recovery_operator(
            developer,
            pool,
            developer,
            Some(Principal::from_slice(&[6])),
            Some(bot),
        ), "a changed Stability Pool registration revokes recovery");
        assert!(!is_configured_payout_recovery_operator(
            developer,
            bot,
            developer,
            Some(pool),
            Some(Principal::from_slice(&[6])),
        ), "a changed bot registration revokes recovery");
        assert!(!is_configured_payout_recovery_operator(
            developer,
            pool,
            Principal::from_slice(&[8]),
            Some(pool),
            Some(bot),
        ), "a changed developer registration revokes recovery");
    }
}

fn operator_payout_recovery_status(
    transfer: &rumi_protocol_backend::state::PendingMarginTransfer,
) -> OperatorPayoutRecoveryStatus {
    if transfer.too_old_confirmed {
        OperatorPayoutRecoveryStatus::HistoryScanInProgress
    } else if transfer.reconciliation_required {
        OperatorPayoutRecoveryStatus::HeldAmbiguous
    } else if transfer.held_for_manual_retry
        && transfer.retry_count >= rumi_protocol_backend::MAX_PENDING_RETRIES
    {
        // A retry cap is not proof the ledger did nothing. Keep this liability
        // held and do not assign a new nonce or dispatch another transfer.
        OperatorPayoutRecoveryStatus::HeldWithoutAbsenceProof
    } else if transfer.held_for_manual_retry {
        OperatorPayoutRecoveryStatus::HeldUnsupportedOrLegacy
    } else {
        OperatorPayoutRecoveryStatus::NotHeld
    }
}

fn is_configured_payout_recovery_operator(
    caller: Principal,
    owner: Principal,
    developer: Principal,
    stability_pool: Option<Principal>,
    liquidation_bot: Option<Principal>,
) -> bool {
    rumi_protocol_backend::payout_history::recovery_operator_authorized(
        owner,
        caller,
        developer,
        stability_pool,
        liquidation_bot,
    )
}

#[derive(CandidType, Deserialize, Clone, Debug, PartialEq, Eq)]
struct PendingPayoutView {
    operation_id: u128,
    kind: rumi_protocol_backend::state::PendingPayoutKind,
    amount_gross: ICP,
    amount_net_raw: Option<u64>,
    minimum_net_raw: Option<u64>,
    ledger: Option<Principal>,
    retry_count: u8,
    held_for_manual_retry: bool,
    reconciliation_required: bool,
    too_old_confirmed: bool,
    hold_reason: Option<String>,
    redemption_block_index: Option<u64>,
}

#[candid_method(query)]
#[query]
fn get_pending_payouts(cursor: Option<u128>, limit: Option<u16>) -> PendingPayoutPage {
    let caller = ic_cdk::caller();
    let page_size = limit.unwrap_or(50).clamp(1, 100) as usize;
    // The index is global, while this query is owner-filtered. Bound work to
    // 10x the requested page size and return a continuation cursor even when
    // this bounded slice contains no rows for the caller.
    let scan_limit = page_size.saturating_mul(10).clamp(100, 1_000);
    read_state(|s| {
        let (ids, next_cursor) =
            s.pending_payout_ids_for_owner(caller, cursor, page_size, scan_limit);
        let items = ids
            .into_iter()
            .filter_map(|operation_id| {
                let (kind, transfer) = s.get_pending_payout(operation_id)?;
                let locator = s.pending_payout_index.get(&operation_id)?;
                Some(PendingPayoutView {
                    operation_id,
                    kind,
                    amount_gross: transfer.margin,
                    amount_net_raw: transfer.transfer_amount_raw,
                    minimum_net_raw: transfer.min_net_collateral_raw,
                    ledger: transfer.ledger,
                    retry_count: transfer.retry_count,
                    held_for_manual_retry: transfer.held_for_manual_retry,
                    reconciliation_required: transfer.reconciliation_required,
                    too_old_confirmed: transfer.too_old_confirmed,
                    hold_reason: if !transfer.held_for_manual_retry
                        && !transfer.reconciliation_required
                    {
                        None
                    } else if transfer.too_old_confirmed {
                        Some(if transfer.history_candidate_seen {
                            "Ledger history contains a transfer with the same source, recipient, and amount; identity is ambiguous and the payout remains held".to_string()
                        } else if let Some(scan) = transfer.history_scan {
                            format!("Ledger history reconciliation progress: scanned through block {} of {}", scan.next_index, scan.snapshot_log_length)
                        } else {
                            "Attempt exceeded the ledger replay window; complete ledger-history proof is required before any rearm".to_string()
                        })
                    } else if transfer.reconciliation_required {
                        Some("Payout is held for manual reconciliation and will not be sent automatically".to_string())
                    } else if transfer.ledger.is_none() || transfer.transfer_amount_raw.is_none() {
                        Some("Exact ledger or net amount is not pinned; payout remains held".to_string())
                    } else if transfer.retry_count >= rumi_protocol_backend::MAX_PENDING_RETRIES {
                        Some("Automatic retry limit reached; payout remains held".to_string())
                    } else {
                        Some("Ledger rejected the pinned transfer arguments; manual reconciliation required".to_string())
                    },
                    redemption_block_index: locator.redemption_block_index,
                })
            })
            .collect();
        PendingPayoutPage { items, next_cursor }
    })
}

#[candid_method(update)]
#[update]
async fn recover_pending_payout(operation_id: u128) -> Result<bool, ProtocolError> {
    let caller = ic_cdk::caller();
    let _guard =
        rumi_protocol_backend::guard::GuardPrincipal::new(caller, "recover_pending_payout")?;
    let transfer = read_state(|s| {
        s.get_pending_payout(operation_id)
            .map(|(_, transfer)| transfer)
    });
    let Some(transfer) = transfer else {
        return Err(ProtocolError::GenericError(
            "No pending payout with this operation ID".to_string(),
        ));
    };
    if transfer.owner != caller {
        return Err(ProtocolError::GenericError(
            "Only the payout owner can recover it".to_string(),
        ));
    }
    if let Some(recovered) = rumi_protocol_backend::recover_three_usd_reserve_payout_candidate(
        operation_id,
        caller,
        false,
    )
    .await
    {
        return Ok(recovered);
    }
    if transfer.held_for_manual_retry || transfer.reconciliation_required {
        if !transfer.too_old_confirmed {
            return Err(ProtocolError::GenericError(
                "Payout is held for manual reconciliation; it was not resent".to_string(),
            ));
        }
        match rumi_protocol_backend::payout_history::advance_owner_rearm(
            operation_id,
            caller,
            false,
        )
            .await
            .map_err(ProtocolError::GenericError)?
        {
            rumi_protocol_backend::payout_history::PayoutRearmProgress::Rearmed => {
                rumi_protocol_backend::process_one_pending_payout(operation_id).await;
                return Ok(read_state(|s| s.get_pending_payout(operation_id).is_none()));
            }
            rumi_protocol_backend::payout_history::PayoutRearmProgress::Scanning
            | rumi_protocol_backend::payout_history::PayoutRearmProgress::CandidateHeld
            | rumi_protocol_backend::payout_history::PayoutRearmProgress::UnsupportedHeld => {
                return Ok(false);
            }
        }
    }
    rumi_protocol_backend::process_one_pending_payout(operation_id).await;
    Ok(read_state(|s| s.get_pending_payout(operation_id).is_none()))
}

/// Developer-operated recovery for held payouts whose owner is a canister
/// (such as the Stability Pool) and therefore cannot call the owner endpoint.
/// This does not waive evidence requirements: only a typed TooOld can enter
/// the exact ICRC-3 no-effect scan/rearm flow. Other held rows return an
/// explicit disposition and remain untouched.
#[candid_method(update)]
#[update]
async fn operator_recover_pending_payout(
    operation_id: u128,
) -> Result<OperatorPayoutRecoveryStatus, ProtocolError> {
    let caller = ic_cdk::caller();
    let transfer = read_state(|state| {
        state
            .get_pending_payout(operation_id)
            .map(|(_, transfer)| transfer)
    })
    .ok_or_else(|| {
        ProtocolError::GenericError("No pending payout with this operation ID".into())
    })?;
    let (developer, stability_pool, liquidation_bot) = read_state(|state| {
        (
            state.developer_principal,
            state.stability_pool_canister,
            state.liquidation_bot_principal,
        )
    });
    if !is_configured_payout_recovery_operator(
        caller, transfer.owner, developer, stability_pool, liquidation_bot,
    ) {
        return Err(ProtocolError::GenericError(
            "Only the configured developer may recover a payout owned by the registered Stability Pool or liquidation bot; user-owned rows must use the owner endpoint"
                .into(),
        ));
    }
    if !transfer.held_for_manual_retry && !transfer.reconciliation_required {
        return Ok(OperatorPayoutRecoveryStatus::NotHeld);
    }

    if let Some(recovered) = rumi_protocol_backend::recover_three_usd_reserve_payout_candidate(
        operation_id,
        caller,
        true,
    )
    .await
    {
        return Ok(if recovered {
            OperatorPayoutRecoveryStatus::Settled
        } else {
            OperatorPayoutRecoveryStatus::HeldForManualReview
        });
    }

    if !transfer.too_old_confirmed {
        return Ok(operator_payout_recovery_status(&transfer));
    }
    match rumi_protocol_backend::payout_history::advance_owner_rearm(
        operation_id,
        caller,
        true,
    )
        .await
        .map_err(ProtocolError::GenericError)?
    {
        rumi_protocol_backend::payout_history::PayoutRearmProgress::Rearmed => {
            rumi_protocol_backend::process_one_pending_payout(operation_id).await;
            Ok(if read_state(|state| state.get_pending_payout(operation_id).is_none()) {
                OperatorPayoutRecoveryStatus::Settled
            } else {
                OperatorPayoutRecoveryStatus::RearmedAndAttempted
            })
        }
        rumi_protocol_backend::payout_history::PayoutRearmProgress::Scanning => {
            Ok(OperatorPayoutRecoveryStatus::HistoryScanInProgress)
        }
        rumi_protocol_backend::payout_history::PayoutRearmProgress::CandidateHeld => {
            Ok(OperatorPayoutRecoveryStatus::HeldAmbiguous)
        }
        rumi_protocol_backend::payout_history::PayoutRearmProgress::UnsupportedHeld => {
            Ok(OperatorPayoutRecoveryStatus::HeldUnsupportedOrLegacy)
        }
    }
}

#[candid_method(update)]
#[update]
async fn recover_pending_transfer(vault_id: u64) -> Result<bool, ProtocolError> {
    let caller = ic_cdk::caller();
    let _guard =
        rumi_protocol_backend::guard::GuardPrincipal::new(caller, "recover_pending_transfer")?;
    let operation_ids = read_state(|s| {
        s.pending_payout_index
            .iter()
            .filter_map(|(id, locator)| {
                if locator.vault_id != vault_id
                    || !matches!(
                        locator.kind,
                        rumi_protocol_backend::state::PendingPayoutKind::Margin
                            | rumi_protocol_backend::state::PendingPayoutKind::Excess
                    )
                {
                    return None;
                }
                s.get_pending_payout(*id)
                    .and_then(|(_, transfer)| (transfer.owner == caller).then_some(*id))
            })
            .collect::<Vec<_>>()
    });
    if operation_ids.is_empty() {
        return Err(ProtocolError::GenericError(
            "No pending payout found for this owner and vault".to_string(),
        ));
    }
    let any_held = read_state(|s| {
        operation_ids.iter().any(|operation_id| {
            s.get_pending_payout(*operation_id)
                .map(|(_, transfer)| {
                    transfer.held_for_manual_retry || transfer.reconciliation_required
                })
                .unwrap_or(true)
        })
    });
    if any_held {
        return Err(ProtocolError::GenericError(
            "At least one payout is held for ledger-history reconciliation; none were resent"
                .to_string(),
        ));
    }
    for operation_id in &operation_ids {
        rumi_protocol_backend::process_one_pending_payout(*operation_id).await;
    }
    Ok(read_state(|s| {
        operation_ids
            .iter()
            .all(|id| s.get_pending_payout(*id).is_none())
    }))
}

// Add treasury configuration endpoint (developer only)
#[candid_method(update)]
#[update]
async fn set_treasury_principal(treasury_principal: Principal) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();

    // Only developer can set treasury principal
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set treasury principal".to_string(),
        ));
    }

    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_treasury_principal(s, treasury_principal);
    });

    log!(
        INFO,
        "[set_treasury_principal] Treasury principal set to: {}",
        treasury_principal
    );
    Ok(())
}

#[candid_method(query)]
#[query]
fn get_treasury_principal() -> Option<Principal> {
    read_state(|s| s.treasury_principal)
}

// Add stability pool configuration endpoint (developer only)
#[candid_method(update)]
#[update]
async fn set_stability_pool_principal(
    stability_pool_principal: Principal,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();

    // Only developer can set stability pool principal
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set stability pool principal".to_string(),
        ));
    }

    let Some(_admission_guard) =
        rumi_protocol_backend::management::ThreeUsdReserveIngressAdmissionGuard::try_acquire()
    else {
        return Err(ProtocolError::AlreadyProcessing);
    };
    if read_state(|state| {
        rumi_protocol_backend::management::stability_pool_change_has_v2_obligations(
            state,
            stability_pool_principal,
        )
    }) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "old Stability Pool has unresolved 3USD ingress, refund, or stablecoin-interest obligations".into(),
        ));
    }

    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_stability_pool_principal(
            s,
            stability_pool_principal,
        );
    });

    log!(
        INFO,
        "[set_stability_pool_principal] Stability pool principal set to: {}",
        stability_pool_principal
    );
    Ok(())
}

#[candid_method(query)]
#[query]
fn get_stability_pool_principal() -> Option<Principal> {
    read_state(|s| s.stability_pool_canister)
}

// ---- Liquidation bot admin functions ----

/// Result returned to the bot after a credit-based liquidation.
#[derive(CandidType, Deserialize, Debug)]
pub struct BotLiquidationResult {
    pub vault_id: u64,
    /// Gross collateral removed from the vault and used for claim accounting.
    pub collateral_amount: u64,
    /// Net collateral credited to the bot by the exact outbound transfer.
    /// None means this claim predates fee-conserving transfer journaling.
    pub collateral_received_amount: Option<u64>,
    /// Explicit outbound ledger fee paid by the backend.
    /// None means this claim predates fee-conserving transfer journaling.
    pub collateral_outbound_fee: Option<u64>,
    pub debt_covered: u64,
    pub collateral_price_e8s: u64,
    /// Stable identity of this exact claim; callers must echo it in payment proof.
    pub claim_generation: u64,
    /// ICRC-1 memo required on the ckUSDC payment for this claim.
    pub payment_memo: Vec<u8>,
    /// ICRC-1 memo required when returning collateral for this claim.
    pub collateral_return_memo: Vec<u8>,
    /// ckUSDC ledger pinned to the claim generation.
    pub payment_ledger_principal: Option<Principal>,
}

#[derive(CandidType, Deserialize, Debug, Clone)]
pub struct BotPaymentProof {
    pub vault_id: u64,
    pub claim_generation: u64,
    pub ledger_principal: Principal,
    pub block_index: u64,
    pub amount_e6s: u64,
    pub created_at_time: u64,
}

#[derive(CandidType, Deserialize, Debug, Clone)]
pub struct BotCollateralReturnProofArg {
    pub vault_id: u64,
    pub claim_generation: u64,
    pub block_index: u64,
    pub amount: u64,
    pub created_at_time: u64,
}

// Native ICP ledger ICRC-1 transfers reject memos longer than 32 bytes.
// Keep the domain tag plus two eight-byte claim identifiers within that cap.
const BOT_PAYMENT_MEMO_PREFIX_V1: &[u8] = b"RUMI-BOT-PAYMENT-V1:";
const BOT_RETURN_MEMO_PREFIX_V1: &[u8] = b"RUMI-BOT-RETURN-V1:";
const BOT_PAYMENT_MEMO_PREFIX_V2: &[u8] = b"RUMI-BPAY-V2:";
const BOT_RETURN_MEMO_PREFIX_V2: &[u8] = b"RUMI-BRET-V2:";

fn bot_memo(prefix: &[u8], vault_id: u64, generation: u64) -> Vec<u8> {
    let mut memo = prefix.to_vec();
    memo.extend_from_slice(&vault_id.to_be_bytes());
    memo.extend_from_slice(&generation.to_be_bytes());
    memo
}

fn bot_payment_memo(vault_id: u64, generation: u64) -> Vec<u8> {
    bot_memo(BOT_PAYMENT_MEMO_PREFIX_V2, vault_id, generation)
}

fn bot_collateral_return_memo(vault_id: u64, generation: u64) -> Vec<u8> {
    bot_memo(BOT_RETURN_MEMO_PREFIX_V2, vault_id, generation)
}

fn bot_payment_memo_for_claim(claim: &rumi_protocol_backend::state::BotClaim) -> Vec<u8> {
    match claim.memo_version.as_ref() {
        Some(rumi_protocol_backend::state::BotMemoVersion::V2) => {
            bot_payment_memo(claim.vault_id, claim.generation)
        }
        None => bot_memo(BOT_PAYMENT_MEMO_PREFIX_V1, claim.vault_id, claim.generation),
    }
}

fn bot_collateral_return_memo_for_claim(
    claim: &rumi_protocol_backend::state::BotClaim,
) -> Vec<u8> {
    match claim.memo_version.as_ref() {
        Some(rumi_protocol_backend::state::BotMemoVersion::V2) => {
            bot_collateral_return_memo(claim.vault_id, claim.generation)
        }
        None => bot_memo(BOT_RETURN_MEMO_PREFIX_V1, claim.vault_id, claim.generation),
    }
}

fn bot_liquidation_result_from_claim(
    claim: &rumi_protocol_backend::state::BotClaim,
) -> BotLiquidationResult {
    BotLiquidationResult {
        vault_id: claim.vault_id,
        collateral_amount: claim.collateral_amount,
        collateral_received_amount: claim
            .collateral_transfer
            .as_ref()
            .and_then(|transfer| transfer.net_amount_e8s),
        collateral_outbound_fee: claim
            .collateral_transfer
            .as_ref()
            .and_then(|transfer| transfer.fee_e8s),
        debt_covered: claim.debt_amount,
        collateral_price_e8s: claim.collateral_price_e8s,
        claim_generation: claim.generation,
        payment_memo: bot_payment_memo_for_claim(claim),
        collateral_return_memo: bot_collateral_return_memo_for_claim(claim),
        payment_ledger_principal: claim.payment_ledger_principal,
    }
}

fn bot_claim_outbound_terms(
    claim: &rumi_protocol_backend::state::BotClaim,
) -> Result<(u64, u64), String> {
    let transfer = claim
        .collateral_transfer
        .as_ref()
        .ok_or_else(|| "claim has no persisted collateral transfer tuple".to_string())?;
    let net_amount = transfer.net_amount_e8s.ok_or_else(|| {
        "claim has no persisted outbound net amount; manual reconciliation required".to_string()
    })?;
    let fee = transfer.fee_e8s.ok_or_else(|| {
        "claim has no persisted outbound fee; manual reconciliation required".to_string()
    })?;
    if net_amount.checked_add(fee) != Some(claim.collateral_amount) {
        return Err(
            "persisted outbound net amount plus fee does not equal gross collateral".into(),
        );
    }
    Ok((net_amount, fee))
}

fn bot_outbound_transfer_amount(gross_amount: u64, fee: u64) -> Option<u64> {
    gross_amount.checked_sub(fee).filter(|amount| *amount > 0)
}

fn bot_retry_no_effect_status(
    prior: &rumi_protocol_backend::state::BotCollateralTransferStatus,
) -> rumi_protocol_backend::state::BotCollateralTransferStatus {
    if prior == &rumi_protocol_backend::state::BotCollateralTransferStatus::NoEffect
        || prior
            == &rumi_protocol_backend::state::BotCollateralTransferStatus::FeeMismatchNoEffect
    {
        rumi_protocol_backend::state::BotCollateralTransferStatus::NoEffect
    } else {
        rumi_protocol_backend::state::BotCollateralTransferStatus::Ambiguous
    }
}

fn bot_recorded_no_effect_status(
    prior: &rumi_protocol_backend::state::BotCollateralTransferStatus,
    error: &icrc_ledger_types::icrc1::transfer::TransferError,
    first_dispatch: bool,
    refreshed_tuple: bool,
) -> rumi_protocol_backend::state::BotCollateralTransferStatus {
    use rumi_protocol_backend::state::BotCollateralTransferStatus as Status;

    if matches!(error, icrc_ledger_types::icrc1::transfer::TransferError::BadFee { .. })
        && (first_dispatch
            || refreshed_tuple
            || prior == &Status::NoEffect
            || prior == &Status::FeeMismatchNoEffect)
    {
        Status::FeeMismatchNoEffect
    } else if first_dispatch || refreshed_tuple {
        Status::NoEffect
    } else {
        bot_retry_no_effect_status(prior)
    }
}

fn bot_fee_refresh_allowed(
    claim: &rumi_protocol_backend::state::BotClaim,
    first_dispatch: bool,
) -> bool {
    claim.prior_collateral_transfer.is_none()
        && (claim
            .collateral_transfer
            .as_ref()
            .is_some_and(|transfer| {
                transfer.status
                    == rumi_protocol_backend::state::BotCollateralTransferStatus::FeeMismatchNoEffect
            })
            || (first_dispatch
                && claim.collateral_transfer.as_ref().is_some_and(|transfer| {
                    transfer.status
                        == rumi_protocol_backend::state::BotCollateralTransferStatus::Reserved
                })))
}

fn replace_bot_claim_transfer_after_bad_fee(
    vault_id: u64,
    generation: u64,
    expected_fee: u64,
    first_dispatch: bool,
) -> Result<rumi_protocol_backend::state::BotClaim, String> {
    let now = ic_cdk::api::time();
    mutate_state(|s| {
        let snapshot = s
            .bot_claims
            .get(&vault_id)
            .filter(|claim| claim.generation == generation)
            .cloned()
            .ok_or_else(|| "active bot claim changed before fee tuple refresh".to_string())?;
        if !bot_fee_refresh_allowed(&snapshot, first_dispatch) {
            return Err("outbound fee tuple is not eligible for a safe refresh".into());
        }
        let old_transfer = snapshot
            .collateral_transfer
            .as_ref()
            .cloned()
            .ok_or_else(|| "claim has no persisted outbound transfer tuple".to_string())?;
        if old_transfer.block_index.is_some() {
            return Err("outbound transfer already has a block; fee tuple cannot change".into());
        }
        let old_fee = old_transfer
            .fee_e8s
            .ok_or_else(|| "claim has no persisted outbound fee".to_string())?;
        if expected_fee == old_fee {
            return Err("ledger BadFee reported the already persisted fee".into());
        }
        let net_amount = bot_outbound_transfer_amount(snapshot.collateral_amount, expected_fee)
            .ok_or_else(|| "refreshed ledger fee leaves no positive collateral amount".to_string())?;
        let op_nonce = s.next_op_nonce_at(now);
        let mut prior = old_transfer;
        prior.status = rumi_protocol_backend::state::BotCollateralTransferStatus::FeeMismatchNoEffect;
        let active = s
            .bot_claims
            .get_mut(&vault_id)
            .expect("claim snapshot is still present");
        active.prior_collateral_transfer = Some(prior);
        active.collateral_transfer = Some(rumi_protocol_backend::state::BotCollateralTransfer {
            op_nonce,
            created_at_time: management::nonce_to_created_at_time(op_nonce),
            block_index: None,
            net_amount_e8s: Some(net_amount),
            fee_e8s: Some(expected_fee),
            status: rumi_protocol_backend::state::BotCollateralTransferStatus::Reserved,
        });
        Ok(active.clone())
    })
}

async fn dispatch_bot_claim_transfer(
    mut claim: rumi_protocol_backend::state::BotClaim,
    bot: Principal,
    first_dispatch: bool,
) -> (
    rumi_protocol_backend::state::BotClaim,
    Result<u64, management::DurableTransferError>,
    bool,
) {
    let Some(transfer) = claim.collateral_transfer.as_ref().cloned() else {
        return (
            claim,
            Err(management::DurableTransferError::AmbiguousResponse(
                "claim has no persisted outbound transfer tuple".into(),
            )),
            false,
        );
    };
    let Some(net_amount) = transfer.net_amount_e8s else {
        return (
            claim,
            Err(management::DurableTransferError::AmbiguousResponse(
                "claim has no persisted outbound net amount".into(),
            )),
            false,
        );
    };
    let Some(fee) = transfer.fee_e8s else {
        return (
            claim,
            Err(management::DurableTransferError::AmbiguousResponse(
                "claim has no persisted outbound fee".into(),
            )),
            false,
        );
    };
    let mut result = management::transfer_collateral_with_nonce_and_fee_status(
        net_amount,
        Some(fee),
        bot,
        claim.collateral_type,
        transfer.op_nonce,
    )
    .await;

    let expected_fee = match &result {
        Err(management::DurableTransferError::LedgerNoEffect(
            icrc_ledger_types::icrc1::transfer::TransferError::BadFee { expected_fee },
        )) if bot_fee_refresh_allowed(&claim, first_dispatch) => expected_fee.0.to_u64(),
        _ => None,
    };
    let mut refreshed_tuple = false;
    if let Some(expected_fee) = expected_fee {
        if let Ok(refreshed) = replace_bot_claim_transfer_after_bad_fee(
            claim.vault_id,
            claim.generation,
            expected_fee,
            first_dispatch,
        ) {
            claim = refreshed;
            let refreshed_transfer = claim
                .collateral_transfer
                .as_ref()
                .expect("refreshed claim transfer exists");
            result = management::transfer_collateral_with_nonce_and_fee_status(
                refreshed_transfer.net_amount_e8s.expect("refreshed net amount exists"),
                refreshed_transfer.fee_e8s,
                bot,
                claim.collateral_type,
                refreshed_transfer.op_nonce,
            )
            .await;
            refreshed_tuple = true;
        }
    }
    (claim, result, refreshed_tuple)
}

fn bot_proof_cutover_is_safe(active_claims: usize) -> bool {
    active_claims == 0
}

async fn verify_bot_claim_transfer_receipt(
    claim: &rumi_protocol_backend::state::BotClaim,
    bot: Principal,
    block_index: u64,
) -> Result<(), String> {
    let Some(transfer) = claim.collateral_transfer.as_ref() else {
        return Err("claim has no persisted collateral transfer tuple".into());
    };
    if management::nonce_to_created_at_time(transfer.op_nonce) != transfer.created_at_time {
        return Err("persisted collateral transfer nonce/time mismatch".into());
    }
    let (net_amount, expected_fee) = bot_claim_outbound_terms(claim)?;
    let memo = transfer.op_nonce.to_be_bytes();
    let native_icp_ledger = read_state(|s| s.icp_ledger_principal == claim.collateral_type)
        && rumi_protocol_backend::native_icp_proof::is_native_icp_ledger(claim.collateral_type);
    let actual_fee = if native_icp_ledger {
        let block = rumi_protocol_backend::native_icp_proof::query_block(
            claim.collateral_type,
            block_index,
        )
        .await?;
        rumi_protocol_backend::native_icp_proof::verify_transfer_block(
            &block,
            ic_cdk::id(),
            bot,
            net_amount,
            &memo,
            transfer.created_at_time,
        )?
    } else {
        let block = rumi_protocol_backend::icrc3_proof::fetch_icrc3_block(
            claim.collateral_type,
            block_index,
        )
        .await?;
        rumi_protocol_backend::icrc3_proof::validate_icrc3_transfer_block(
            &block,
            Some(icrc_ledger_types::icrc1::account::Account {
                owner: ic_cdk::id(),
                subaccount: None,
            }),
            icrc_ledger_types::icrc1::account::Account {
                owner: bot,
                subaccount: None,
            },
            net_amount,
            Some(&memo),
            Some(transfer.created_at_time),
        )?;
        block
            .fee
            .ok_or_else(|| "outbound ICRC-3 block is missing its actual charged fee".to_string())?
    };
    if actual_fee != expected_fee {
        return Err("outbound ledger fee differs from the persisted transfer fee".into());
    }
    Ok(())
}

fn bot_payment_replay_status(
    consumed: Option<(u64, u64)>,
    vault_id: u64,
    generation: u64,
) -> Result<bool, String> {
    match consumed {
        None => Ok(false),
        Some(identity) if identity == (vault_id, generation) => Ok(true),
        Some(_) => Err("ckUSDC payment block was already consumed by another claim".into()),
    }
}

fn bot_payment_replay_status_for_ledger(
    scoped: &std::collections::BTreeMap<String, (u64, u64)>,
    legacy: &std::collections::BTreeMap<u64, (u64, u64)>,
    legacy_ledger: Option<Principal>,
    ledger: Principal,
    block_index: u64,
    vault_id: u64,
    generation: u64,
) -> Result<bool, String> {
    let key = bot_payment_replay_key(ledger, block_index);
    if let Some(identity) = scoped.get(&key).copied() {
        return bot_payment_replay_status(Some(identity), vault_id, generation);
    }
    let identity = match legacy.get(&block_index).copied() {
        Some(identity) if legacy_ledger == Some(ledger) => Some(identity),
        Some(_) if legacy_ledger.is_none() => {
            return Err("legacy consumed block has no provable ledger binding".into());
        }
        _ => None,
    };
    bot_payment_replay_status(identity, vault_id, generation)
}

fn bot_payment_replay_key(ledger: Principal, block_index: u64) -> String {
    format!("{}:{block_index}", ledger.to_text())
}

fn bind_legacy_bot_payment_tombstones(
    state: &mut rumi_protocol_backend::state::State,
    pre_upgrade_ckusdc_ledger: Option<Principal>,
) {
    // The legacy tombstones lacked a ledger in their key. Bind them to the
    // exact pre-upgrade configured ledger before upgrade args can rotate it.
    // If it was unset, replay collisions remain fail-closed.
    if !state.consumed_bot_payment_blocks.is_empty()
        && state.legacy_consumed_payment_ledger.is_none()
    {
        state.legacy_consumed_payment_ledger = pre_upgrade_ckusdc_ledger;
    }
}

fn bot_claim_generation_matches(active: u64, proof: u64) -> bool {
    active != 0 && active == proof
}

fn bot_claim_collateral_return_recorded(
    claim: &rumi_protocol_backend::state::BotClaim,
) -> bool {
    claim.collateral_return_proof.is_some()
}

fn bot_payment_ledger_matches(pinned: Option<Principal>, proof: Principal) -> bool {
    pinned == Some(proof)
}

fn bot_payment_meets_claim_minimum(debt_e8s: u64, paid_e6s: u64) -> bool {
    let minimum = debt_e8s / 100 + if debt_e8s % 100 == 0 { 0 } else { 1 };
    paid_e6s >= minimum
}

const BOT_PAYMENT_PROOF_BATCH_MIN: usize = 2;
const BOT_PAYMENT_PROOF_BATCH_MAX: usize = 8;

fn bot_payment_claim_minimum(debt_e8s: u64) -> u64 {
    debt_e8s / 100 + u64::from(debt_e8s % 100 != 0)
}

fn validate_bot_payment_proof_batch_shape(proofs: &[BotPaymentProof]) -> Result<(), String> {
    if !(BOT_PAYMENT_PROOF_BATCH_MIN..=BOT_PAYMENT_PROOF_BATCH_MAX).contains(&proofs.len()) {
        return Err("Payment proof batch must contain between 2 and 8 receipts".into());
    }
    let first = &proofs[0];
    for (index, proof) in proofs.iter().enumerate() {
        if proof.vault_id != first.vault_id
            || proof.claim_generation != first.claim_generation
            || proof.ledger_principal != first.ledger_principal
        {
            return Err("All payment proofs must identify the same claim and ledger".into());
        }
        if proof.amount_e6s == 0 || proof.created_at_time == 0 {
            return Err("Payment proof amount and created_at_time must be nonzero".into());
        }
        if proofs[..index].iter().any(|prior| {
            prior.ledger_principal == proof.ledger_principal
                && prior.block_index == proof.block_index
        }) {
            return Err("Payment proof batch contains a duplicate ledger block".into());
        }
    }
    Ok(())
}

fn bot_payment_proof_batch_total(proofs: &[BotPaymentProof]) -> Result<u64, String> {
    proofs.iter().try_fold(0u64, |total, proof| {
        total
            .checked_add(proof.amount_e6s)
            .ok_or_else(|| "Payment proof batch amount overflow".to_string())
    })
}

fn validate_bot_payment_proof_batch_total(
    proofs: &[BotPaymentProof],
    debt_e8s: u64,
) -> Result<(), String> {
    if bot_payment_proof_batch_total(proofs)? != bot_payment_claim_minimum(debt_e8s) {
        return Err("Payment proof batch total must exactly equal the rounded-up claim debt".into());
    }
    Ok(())
}

fn bot_payment_batch_is_fully_consumed(statuses: &[bool]) -> Result<bool, String> {
    if statuses.is_empty() {
        return Err("Payment proof batch must not be empty".into());
    }
    let consumed = statuses.iter().filter(|status| **status).count();
    if consumed == statuses.len() {
        Ok(true)
    } else if consumed == 0 {
        Ok(false)
    } else {
        Err("Payment proof batch is partially consumed".into())
    }
}

#[cfg(test)]
mod bot_payment_proof_tests {
    use super::*;

    fn sample_payment_proof(block_index: u64, amount_e6s: u64) -> BotPaymentProof {
        BotPaymentProof {
            vault_id: 7,
            claim_generation: 42,
            ledger_principal: Principal::from_slice(&[9]),
            block_index,
            amount_e6s,
            created_at_time: 123,
        }
    }

    #[test]
    fn payment_proof_batches_are_bounded_unique_and_claim_scoped() {
        let valid = vec![sample_payment_proof(10, 40), sample_payment_proof(11, 60)];
        assert!(validate_bot_payment_proof_batch_shape(&valid).is_ok());
        assert!(validate_bot_payment_proof_batch_total(&valid, 10_000).is_ok());
        assert!(validate_bot_payment_proof_batch_shape(&[sample_payment_proof(10, 100)]).is_err());

        let duplicate = vec![sample_payment_proof(10, 40), sample_payment_proof(10, 60)];
        assert!(validate_bot_payment_proof_batch_shape(&duplicate).is_err());

        let mut wrong_generation = sample_payment_proof(11, 60);
        wrong_generation.claim_generation += 1;
        assert!(validate_bot_payment_proof_batch_shape(&[
            sample_payment_proof(10, 40),
            wrong_generation,
        ])
        .is_err());

        let mut wrong_ledger = sample_payment_proof(11, 60);
        wrong_ledger.ledger_principal = Principal::from_slice(&[10]);
        assert!(validate_bot_payment_proof_batch_shape(&[
            sample_payment_proof(10, 40),
            wrong_ledger,
        ])
        .is_err());
    }

    #[test]
    fn payment_proof_batch_amount_must_equal_rounded_up_debt_exactly() {
        let debt_e8s = 10_001;
        let exact = vec![sample_payment_proof(10, 50), sample_payment_proof(11, 51)];
        assert_eq!(bot_payment_claim_minimum(debt_e8s), 101);
        assert!(validate_bot_payment_proof_batch_total(&exact, debt_e8s).is_ok());

        let short = vec![sample_payment_proof(10, 50), sample_payment_proof(11, 50)];
        assert!(validate_bot_payment_proof_batch_total(&short, debt_e8s).is_err());
        let excess = vec![sample_payment_proof(10, 50), sample_payment_proof(11, 52)];
        assert!(validate_bot_payment_proof_batch_total(&excess, debt_e8s).is_err());
        let overflow = vec![
            sample_payment_proof(10, u64::MAX),
            sample_payment_proof(11, 1),
        ];
        assert!(validate_bot_payment_proof_batch_total(&overflow, debt_e8s).is_err());
    }

    #[test]
    fn payment_proof_batch_retry_requires_every_block_consumed() {
        assert_eq!(bot_payment_batch_is_fully_consumed(&[false, false]), Ok(false));
        assert_eq!(bot_payment_batch_is_fully_consumed(&[true, true]), Ok(true));
        assert!(bot_payment_batch_is_fully_consumed(&[true, false]).is_err());
        assert!(bot_payment_batch_is_fully_consumed(&[]).is_err());
    }

    #[test]
    fn bot_audit_query_requires_developer_principal() {
        let developer = Principal::from_slice(&[23]);
        assert!(bot_proof_audit_query_authorized(developer, developer));
        assert!(!bot_proof_audit_query_authorized(
            Principal::anonymous(),
            developer,
        ));
        assert!(!bot_proof_audit_query_authorized(
            Principal::from_slice(&[24]),
            developer,
        ));
    }

    /// Source predecessor 50245136 included these tags in the public Event
    /// enum. Lock the release fence: this build intentionally does not decode
    /// those records as public Events because doing so would re-expand the
    /// Candid variant set and break the paired live interface. Staging logs
    /// containing any such row require an explicit migration before upgrade.
    #[test]
    fn predecessor_only_bot_public_events_are_outside_the_supported_decode_fence() {
        #[derive(serde::Serialize)]
        enum PredecessorBotEvent {
            #[serde(rename = "bot_proof_mode_enabled")]
            ProofModeEnabled,
            #[serde(rename = "bot_claim_generation_reserved")]
            ClaimGenerationReserved { generation: u64 },
            #[serde(rename = "bot_payment_proof_consumed")]
            PaymentProofConsumed {
                ledger_principal: Principal,
                block_index: u64,
                vault_id: u64,
                claim_generation: u64,
            },
        }

        let predecessor_events = [
            PredecessorBotEvent::ProofModeEnabled,
            PredecessorBotEvent::ClaimGenerationReserved { generation: 17 },
            PredecessorBotEvent::PaymentProofConsumed {
                ledger_principal: Principal::from_slice(&[4, 5, 6]),
                block_index: 18,
                vault_id: 19,
                claim_generation: 20,
            },
        ];

        for event in predecessor_events {
            let mut bytes = Vec::new();
            ciborium::ser::into_writer(&event, &mut bytes)
                .expect("encode predecessor public bot event");
            assert!(
                ciborium::de::from_reader::<rumi_protocol_backend::event::Event, _>(
                    bytes.as_slice()
                )
                .is_err(),
                "the public Event decoder must not accept predecessor-only bot tags"
            );
        }
    }

    #[test]
    fn private_bot_audit_query_preserves_scan_cursor_across_payout_entries() {
        use rumi_protocol_backend::event::{BotProofAuditEvent, PendingPayoutEvent};
        use rumi_protocol_backend::storage::PendingPayoutJournalEntry;

        let entries = vec![
            PendingPayoutJournalEntry {
                after_event_count: 4,
                event: PendingPayoutEvent::TooOld {
                    operation_id: 1,
                    attempt_nonce: 1,
                    owner: Principal::anonymous(),
                    timestamp: None,
                },
            },
            PendingPayoutJournalEntry {
                after_event_count: 5,
                event: PendingPayoutEvent::BotProofAudit {
                    event: BotProofAuditEvent::ClaimGenerationReserved { generation: 17 },
                },
            },
            PendingPayoutJournalEntry {
                after_event_count: 6,
                event: PendingPayoutEvent::BotProofAudit {
                    event: BotProofAuditEvent::ProofModeEnabled,
                },
            },
        ];
        let response = bot_proof_audit_page(
            0,
            2,
            entries.len() as u64,
            entries.into_iter().enumerate().map(|(index, entry)| (index as u64, entry)),
        );

        assert_eq!(response.scan_end, 2);
        assert!(!response.exhausted);
        assert_eq!(response.total_journal_entries, 3);
        assert_eq!(response.events.len(), 1);
        assert_eq!(response.events[0].journal_index, 1);
        assert_eq!(response.events[0].after_event_count, 5);
        assert!(matches!(
            response.events[0].event,
            BotProofAuditEvent::ClaimGenerationReserved { generation: 17 }
        ));
    }

    #[test]
    fn private_bot_audit_query_caps_scan_length_and_marks_exhaustion() {
        let response = bot_proof_audit_page(
            0,
            MAX_BOT_PROOF_AUDIT_SCAN_LENGTH + 1,
            MAX_BOT_PROOF_AUDIT_SCAN_LENGTH + 1,
            std::iter::empty(),
        );
        assert_eq!(response.scan_end, MAX_BOT_PROOF_AUDIT_SCAN_LENGTH);
        assert!(!response.exhausted);
    }

    #[test]
    fn adding_bot_audit_keeps_existing_private_payout_cbor_unchanged() {
        #[derive(serde::Serialize)]
        enum LegacyPayoutEvent {
            TooOld {
                operation_id: u128,
                attempt_nonce: u128,
                owner: Principal,
                timestamp: Option<u64>,
            },
        }

        #[derive(serde::Serialize)]
        struct LegacyJournalEntry {
            after_event_count: u64,
            event: LegacyPayoutEvent,
        }

        let owner = Principal::from_slice(&[9, 8, 7]);
        let legacy = LegacyJournalEntry {
            after_event_count: 12,
            event: LegacyPayoutEvent::TooOld {
                operation_id: 21,
                attempt_nonce: 22,
                owner,
                timestamp: Some(23),
            },
        };
        let current = rumi_protocol_backend::storage::PendingPayoutJournalEntry {
            after_event_count: 12,
            event: rumi_protocol_backend::event::PendingPayoutEvent::TooOld {
                operation_id: 21,
                attempt_nonce: 22,
                owner,
                timestamp: Some(23),
            },
        };
        let mut legacy_bytes = Vec::new();
        let mut current_bytes = Vec::new();
        ciborium::ser::into_writer(&legacy, &mut legacy_bytes).expect("encode old payout entry");
        ciborium::ser::into_writer(&current, &mut current_bytes)
            .expect("encode current payout entry");
        assert_eq!(current_bytes, legacy_bytes);
    }

    fn claim_with_outbound_terms(
        gross: u64,
        net: Option<u64>,
        fee: Option<u64>,
    ) -> rumi_protocol_backend::state::BotClaim {
        rumi_protocol_backend::state::BotClaim {
            vault_id: 7,
            generation: 42,
            memo_version: Some(rumi_protocol_backend::state::BotMemoVersion::V2),
            collateral_transfer: Some(rumi_protocol_backend::state::BotCollateralTransfer {
                op_nonce: 1,
                created_at_time: 1,
                block_index: Some(3),
                net_amount_e8s: net,
                fee_e8s: fee,
                status: rumi_protocol_backend::state::BotCollateralTransferStatus::Confirmed,
            }),
            prior_collateral_transfer: None,
            payment_ledger_principal: None,
            collateral_amount: gross,
            debt_amount: 1,
            collateral_type: Principal::from_slice(&[10]),
            claimed_at: 1,
            collateral_price_e8s: 1,
            collateral_return_proof: None,
        }
    }

    #[test]
    fn claim_payment_memo_binds_vault_and_generation() {
        let memo = bot_payment_memo(7, 42);
        assert!(memo.len() <= 32);
        assert!(bot_collateral_return_memo(7, 42).len() <= 32);
        assert_eq!(memo, bot_payment_memo(7, 42));
        assert_ne!(memo, bot_payment_memo(7, 43));
        assert_ne!(memo, bot_payment_memo(8, 42));
    }

    #[test]
    fn pre_v2_claim_keeps_its_original_payment_and_return_memos() {
        let mut claim = claim_with_outbound_terms(100, Some(90), Some(10));
        claim.memo_version = None;
        let old_payment = bot_memo(BOT_PAYMENT_MEMO_PREFIX_V1, 7, 42);
        let old_return = bot_memo(BOT_RETURN_MEMO_PREFIX_V1, 7, 42);
        let result = bot_liquidation_result_from_claim(&claim);
        assert_eq!(result.payment_memo, old_payment);
        assert_eq!(result.collateral_return_memo, old_return);
        assert_eq!(bot_payment_memo_for_claim(&claim), old_payment);
        assert_eq!(bot_collateral_return_memo_for_claim(&claim), old_return);
        assert_ne!(old_payment, bot_payment_memo(7, 42));
        assert_ne!(old_return, bot_collateral_return_memo(7, 42));
    }

    #[test]
    fn short_payment_and_cross_claim_replay_are_rejected() {
        assert!(bot_payment_meets_claim_minimum(100_000_000, 1_000_000));
        assert!(!bot_payment_meets_claim_minimum(100_000_000, 999_999));
        assert!(!bot_payment_meets_claim_minimum(100_000_001, 1_000_000));
        assert!(bot_payment_meets_claim_minimum(100_000_001, 1_000_001));
        assert_eq!(bot_payment_replay_status(None, 7, 42), Ok(false));
        assert_eq!(bot_payment_replay_status(Some((7, 42)), 7, 42), Ok(true));
        assert!(bot_payment_replay_status(Some((7, 42)), 7, 43).is_err());
        assert!(!bot_claim_generation_matches(43, 42));
    }

    #[test]
    fn outbound_terms_require_a_persisted_conserving_gross_fee_tuple() {
        assert_eq!(
            bot_claim_outbound_terms(&claim_with_outbound_terms(
                50_000_000,
                Some(49_990_000),
                Some(10_000),
            )),
            Ok((49_990_000, 10_000))
        );
        assert!(bot_claim_outbound_terms(&claim_with_outbound_terms(100, None, Some(10))).is_err());
        assert!(bot_claim_outbound_terms(&claim_with_outbound_terms(100, Some(90), None)).is_err());
        assert!(bot_claim_outbound_terms(&claim_with_outbound_terms(100, Some(89), Some(10))).is_err());
        assert!(
            bot_claim_outbound_terms(&claim_with_outbound_terms(100, Some(u64::MAX), Some(1))).is_err()
        );
        assert_eq!(
            bot_outbound_transfer_amount(50_000_000, 10_000),
            Some(49_990_000)
        );
        assert_eq!(49_990_000u64.checked_add(10_000), Some(50_000_000));
        assert_eq!(bot_outbound_transfer_amount(10_000, 10_000), None);
    }

    #[test]
    fn replayed_no_effect_never_downgrades_a_maybe_submitted_transfer() {
        use rumi_protocol_backend::state::BotCollateralTransferStatus as Status;

        assert_eq!(bot_retry_no_effect_status(&Status::NoEffect), Status::NoEffect);
        assert_eq!(bot_retry_no_effect_status(&Status::Reserved), Status::Ambiguous);
        assert_eq!(bot_retry_no_effect_status(&Status::Ambiguous), Status::Ambiguous);
        assert_eq!(bot_retry_no_effect_status(&Status::Confirmed), Status::Ambiguous);
        assert_eq!(bot_retry_no_effect_status(&Status::FeeMismatchNoEffect), Status::NoEffect);
    }

    #[test]
    fn bad_fee_refresh_is_bounded_to_a_proven_no_effect_tuple() {
        use rumi_protocol_backend::state::{
            BotCollateralTransferStatus as Status, BotCollateralTransfer,
        };

        let mut claim = claim_with_outbound_terms(50_000_000, Some(49_990_000), Some(10_000));
        let transfer = claim.collateral_transfer.as_mut().unwrap();
        transfer.block_index = None;
        transfer.status = Status::Reserved;
        // Only the claim's synchronous first dispatch may refresh a Reserved
        // tuple: a Reserved retry can represent an earlier ambiguous attempt.
        assert!(bot_fee_refresh_allowed(&claim, true));
        assert!(!bot_fee_refresh_allowed(&claim, false));

        // A generic no-effect such as InsufficientFunds does not qualify. Once
        // a typed BadFee was durably recorded, one retry may use a fresh
        // fee/timestamp tuple. Its prior attempt stays explicitly retained.
        claim.collateral_transfer.as_mut().unwrap().status = Status::NoEffect;
        assert!(!bot_fee_refresh_allowed(&claim, false));
        claim.collateral_transfer.as_mut().unwrap().status = Status::FeeMismatchNoEffect;
        assert!(bot_fee_refresh_allowed(&claim, false));
        claim.prior_collateral_transfer = Some(BotCollateralTransfer {
            op_nonce: 1,
            created_at_time: 1,
            block_index: None,
            net_amount_e8s: Some(49_990_000),
            fee_e8s: Some(10_000),
            status: Status::NoEffect,
        });
        assert!(!bot_fee_refresh_allowed(&claim, false));

        // A BadFee after a potentially submitted tuple never authorizes a new
        // fee or nonce; it remains ambiguous for exact-identity reconciliation.
        claim.prior_collateral_transfer = None;
        claim.collateral_transfer.as_mut().unwrap().status = Status::Ambiguous;
        assert!(!bot_fee_refresh_allowed(&claim, true));
        assert_eq!(bot_retry_no_effect_status(&Status::Ambiguous), Status::Ambiguous);
    }

    #[test]
    fn consumed_payment_indices_are_ledger_scoped() {
        let ledger_a = Principal::from_slice(&[10]);
        let ledger_b = Principal::from_slice(&[11]);
        let mut consumed = std::collections::BTreeMap::new();
        consumed.insert(bot_payment_replay_key(ledger_a, 7), (1, 41));
        consumed.insert(bot_payment_replay_key(ledger_b, 7), (2, 42));
        assert_eq!(bot_payment_replay_status_for_ledger(
            &consumed, &std::collections::BTreeMap::new(), None, ledger_a, 7, 1, 41,
        ), Ok(true));
        assert_eq!(bot_payment_replay_status_for_ledger(
            &consumed, &std::collections::BTreeMap::new(), None, ledger_b, 7, 2, 42,
        ), Ok(true));
        assert!(bot_payment_replay_status_for_ledger(
            &consumed, &std::collections::BTreeMap::new(), None, ledger_a, 7, 2, 42,
        ).is_err());
        let legacy = std::collections::BTreeMap::from([(7, (1, 41))]);
        assert_eq!(bot_payment_replay_status_for_ledger(
            &std::collections::BTreeMap::new(), &legacy, Some(ledger_a), ledger_a, 7, 1, 41,
        ), Ok(true));
        assert_eq!(bot_payment_replay_status_for_ledger(
            &std::collections::BTreeMap::new(), &legacy, Some(ledger_a), ledger_b, 7, 2, 42,
        ), Ok(false));
        assert!(bot_payment_replay_status_for_ledger(
            &std::collections::BTreeMap::new(), &legacy, None, ledger_b, 7, 2, 42,
        ).is_err());
    }

    #[test]
    fn event_replay_tombstone_rejects_old_payment_for_reused_vault_generation() {
        let principal = |seed| Principal::from_slice(&[seed]);
        let ledger = principal(10);
        let init = rumi_protocol_backend::InitArg {
            xrc_principal: principal(20),
            icusd_ledger_principal: principal(21),
            icp_ledger_principal: principal(22),
            fee_e8s: 0,
            developer_principal: principal(23),
            treasury_principal: None,
            stability_pool_principal: None,
            ckusdt_ledger_principal: None,
            ckusdc_ledger_principal: Some(ledger),
        };
        let events = vec![rumi_protocol_backend::event::Event::Init(init)];
        let private_events = [
            rumi_protocol_backend::event::BotProofAuditEvent::ProofModeEnabled,
            rumi_protocol_backend::event::BotProofAuditEvent::ClaimGenerationReserved {
                generation: 41,
            },
            rumi_protocol_backend::event::BotProofAuditEvent::PaymentProofConsumed {
                ledger_principal: ledger,
                block_index: 9001,
                vault_id: 77,
                claim_generation: 41,
            },
            rumi_protocol_backend::event::BotProofAuditEvent::ClaimGenerationReserved {
                generation: 42,
            },
        ]
        .into_iter()
        .map(|event| rumi_protocol_backend::storage::PendingPayoutJournalEntry {
            after_event_count: 1,
            event: rumi_protocol_backend::event::PendingPayoutEvent::BotProofAudit { event },
        });
        let state = rumi_protocol_backend::event::replay_with_pending_payout_events(
            events.into_iter(),
            private_events,
        )
        .expect("event-only upgrade recovery should replay");

        assert!(state.bot_confirm_proof_required);
        assert_eq!(state.bot_claim_generation_counter, 42);
        assert_eq!(
            bot_payment_replay_status_for_ledger(
                &state.consumed_bot_payment_proofs,
                &state.consumed_bot_payment_blocks,
                state.legacy_consumed_payment_ledger,
                ledger,
                9001,
                77,
                41,
            ),
            Ok(true),
        );
        assert!(bot_payment_replay_status_for_ledger(
            &state.consumed_bot_payment_proofs,
            &state.consumed_bot_payment_blocks,
            state.legacy_consumed_payment_ledger,
            ledger,
            9001,
            77,
            42,
        )
        .is_err());
    }

    #[test]
    fn payment_proof_uses_claim_pinned_ledger_after_config_rotation() {
        let claim_ledger = Principal::from_slice(&[10]);
        let rotated_config_ledger = Principal::from_slice(&[11]);
        assert!(bot_payment_ledger_matches(Some(claim_ledger), claim_ledger));
        assert!(!bot_payment_ledger_matches(Some(claim_ledger), rotated_config_ledger));
        assert!(!bot_payment_ledger_matches(None, claim_ledger));
    }

    #[test]
    fn legacy_consumed_blocks_bind_to_pre_upgrade_ledger_only_once() {
        let old_ledger = Principal::from_slice(&[10]);
        let rotated_ledger = Principal::from_slice(&[11]);
        let mut state = rumi_protocol_backend::state::State::default();
        state.consumed_bot_payment_blocks.insert(7, (1, 41));

        bind_legacy_bot_payment_tombstones(&mut state, Some(old_ledger));
        assert_eq!(state.legacy_consumed_payment_ledger, Some(old_ledger));
        // Later upgrades must preserve the original binding, even if current
        // configuration has since rotated to another ledger.
        bind_legacy_bot_payment_tombstones(&mut state, Some(rotated_ledger));
        assert_eq!(state.legacy_consumed_payment_ledger, Some(old_ledger));

        let mut unknown = rumi_protocol_backend::state::State::default();
        unknown.consumed_bot_payment_blocks.insert(7, (1, 41));
        bind_legacy_bot_payment_tombstones(&mut unknown, None);
        assert_eq!(unknown.legacy_consumed_payment_ledger, None);
        assert!(bot_payment_replay_status_for_ledger(
            &unknown.consumed_bot_payment_proofs,
            &unknown.consumed_bot_payment_blocks,
            unknown.legacy_consumed_payment_ledger,
            rotated_ledger,
            7,
            2,
            42,
        ).is_err());
    }

    #[test]
    fn strict_cutover_observes_claim_admitted_before_transfer_await() {
        // Admission journals the claim synchronously, then suspends at the
        // ledger call. The cutover must see that journal and remain closed.
        assert!(bot_proof_cutover_is_safe(0));
        assert!(!bot_proof_cutover_is_safe(1));
    }
}

/// Bot stats exposed to the frontend.
#[derive(CandidType, Deserialize, Debug)]
pub struct BotStatsResponse {
    pub liquidation_bot_principal: Option<Principal>,
    pub budget_total_e8s: u64,
    pub budget_remaining_e8s: u64,
    pub budget_start_timestamp: u64,
    pub total_debt_covered_e8s: u64,
}

#[candid_method(update)]
#[update]
async fn set_liquidation_bot_config(
    bot_principal: Principal,
    monthly_budget_e8s: u64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set liquidation bot config".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_liquidation_bot_principal(s, bot_principal);
        rumi_protocol_backend::event::record_set_bot_budget(
            s,
            monthly_budget_e8s,
            ic_cdk::api::time(),
        );
        // Default to ICP only before the developer has explicitly configured
        // the allowlist. Record the default so replay preserves an explicit
        // empty allowlist set before bot setup.
        if default_bot_allowlist_if_unconfigured(s) {
            let icp_ledger = s.icp_ledger_principal;
            rumi_protocol_backend::event::record_set_bot_allowed_collateral_types(
                s,
                vec![icp_ledger],
            );
        }
    });
    log!(
        INFO,
        "[set_liquidation_bot_config] Bot principal: {}, budget: {} e8s",
        bot_principal,
        monthly_budget_e8s
    );
    Ok(())
}

/// Enable or disable the legacy confirmation fail-closed guard (developer only).
#[candid_method(update)]
#[update]
async fn enable_bot_confirm_proof_requirement() -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if !read_state(|s| s.developer_principal == caller) {
        return Err(ProtocolError::GenericError(
            "Only the developer can change the bot confirmation proof requirement".into(),
        ));
    }
    if !read_state(|s| bot_proof_cutover_is_safe(s.bot_claims.len())) {
        return Err(ProtocolError::GenericError(
            "Cannot require proof while legacy bot claims are active".into(),
        ));
    }
    mutate_state(rumi_protocol_backend::event::record_bot_proof_mode_enabled);
    Ok(())
}

#[candid_method(update)]
#[update]
async fn reset_bot_budget(new_budget_e8s: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can reset bot budget".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_bot_budget(s, new_budget_e8s, ic_cdk::api::time());
    });
    log!(
        INFO,
        "[reset_bot_budget] Budget reset to {} e8s",
        new_budget_e8s
    );
    Ok(())
}

/// Set which collateral types the bot is allowed to liquidate (developer only).
/// Pass an empty vec to disable bot liquidations entirely.
/// The current bot rail only handles native ICP collateral, so the setter must
/// not admit another ledger even when that ledger is registered in the backend.
fn validate_bot_allowed_collateral_types(
    collateral_types: &[Principal],
    icp_ledger: Principal,
) -> Result<(), Principal> {
    collateral_types
        .iter()
        .copied()
        .find(|collateral| *collateral != icp_ledger)
        .map_or(Ok(()), Err)
}

#[candid_method(update)]
#[update]
async fn set_bot_allowed_collateral_types(
    collateral_types: Vec<Principal>,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set bot allowed collateral types".to_string(),
        ));
    }
    let icp_ledger = read_state(|s| s.icp_ledger_principal);
    if let Err(collateral) = validate_bot_allowed_collateral_types(&collateral_types, icp_ledger) {
        return Err(ProtocolError::GenericError(format!(
            "Bot liquidation currently supports only the configured ICP ledger {}; rejected {}",
            icp_ledger, collateral
        )));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_bot_allowed_collateral_types(
            s,
            collateral_types.clone(),
        );
    });
    log!(
        INFO,
        "[set_bot_allowed_collateral_types] Set {} allowed types: {:?}",
        collateral_types.len(),
        collateral_types
    );
    Ok(())
}

#[cfg(test)]
mod bot_allowed_collateral_types_config_tests {
    use super::{
        default_bot_allowlist_if_unconfigured, migrate_legacy_bot_allowlist,
        validate_bot_allowed_collateral_types,
    };
    use candid::Principal;
    use rumi_protocol_backend::state::State;

    #[test]
    fn allowlist_accepts_only_configured_icp_ledger_before_update() {
        let icp = Principal::from_slice(&[1]);
        let other = Principal::from_slice(&[2]);

        assert_eq!(validate_bot_allowed_collateral_types(&[], icp), Ok(()));
        assert_eq!(validate_bot_allowed_collateral_types(&[icp], icp), Ok(()));
        assert_eq!(
            validate_bot_allowed_collateral_types(&[icp, other], icp),
            Err(other),
            "a mixed ICP and non-ICP allowlist must be rejected as a whole"
        );
        assert_eq!(validate_bot_allowed_collateral_types(&[other], icp), Err(other));
    }

    #[test]
    fn upgrade_defaults_legacy_allowlist_but_preserves_explicit_empty_disable() {
        let icp = Principal::from_slice(&[1]);
        let bot = Principal::from_slice(&[3]);

        let mut legacy = State::default();
        legacy.liquidation_bot_principal = Some(bot);
        legacy.icp_ledger_principal = icp;
        let mut legacy_snapshot = serde_json::to_value(&legacy).expect("serialize state");
        legacy_snapshot
            .as_object_mut()
            .expect("state serializes as object")
            .remove("bot_allowed_collateral_types_configured");
        let mut restored_legacy: State =
            serde_json::from_value(legacy_snapshot).expect("legacy snapshot decodes");
        assert!(!restored_legacy.bot_allowed_collateral_types_configured);
        assert!(migrate_legacy_bot_allowlist(&mut restored_legacy));
        assert_eq!(
            restored_legacy.bot_allowed_collateral_types,
            [icp].into_iter().collect()
        );
        assert!(restored_legacy.bot_allowed_collateral_types_configured);

        let mut explicitly_disabled = State::default();
        explicitly_disabled.liquidation_bot_principal = Some(bot);
        explicitly_disabled.icp_ledger_principal = icp;
        explicitly_disabled.bot_allowed_collateral_types_configured = true;
        assert!(!default_bot_allowlist_if_unconfigured(&mut explicitly_disabled));
        assert!(!migrate_legacy_bot_allowlist(&mut explicitly_disabled));
        assert!(explicitly_disabled.bot_allowed_collateral_types.is_empty());
    }
}

#[candid_method(query)]
#[query]
fn get_bot_allowed_collateral_types() -> Vec<Principal> {
    read_state(|s| s.bot_allowed_collateral_types.iter().copied().collect())
}

/// Tolerance (in basis points) added to per-collateral
/// `min_liquidation_ratio` when the bot calls `bot_claim_liquidation`.
/// Closes the scan→claim TOCTOU window. See `set_bot_cr_tolerance_bps`.
#[candid_method(update)]
#[update]
async fn set_bot_cr_tolerance_bps(bps: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set the bot CR tolerance".to_string(),
        ));
    }
    let max = rumi_protocol_backend::MAX_BOT_CR_TOLERANCE_BPS;
    if bps > max {
        return Err(ProtocolError::GenericError(format!(
            "Bot CR tolerance {} bps exceeds maximum {} bps",
            bps, max
        )));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_bot_cr_tolerance_bps(s, bps);
    });
    log!(
        INFO,
        "[set_bot_cr_tolerance_bps] Bot CR tolerance set to: {} bps ({:.2}% above min_liquidation_ratio)",
        bps,
        (bps as f64) / 100.0
    );
    Ok(())
}

#[candid_method(query)]
#[query]
fn get_bot_cr_tolerance_bps() -> u64 {
    read_state(|s| s.bot_cr_tolerance_bps)
}

/// Bot calls this to CLAIM a vault for liquidation (phase 1 of 2).
/// Transfers collateral to the bot and locks the vault (`bot_processing = true`).
/// Vault debt and collateral amounts are NOT modified yet.
/// Bot must call `bot_confirm_liquidation` after successful swap, or
/// `bot_cancel_liquidation` if the swap fails (returns collateral).
#[candid_method(update)]
#[update]
async fn bot_claim_liquidation(vault_id: u64) -> Result<BotLiquidationResult, ProtocolError> {
    validate_call().await?;
    // Native-XRP collateral is claim-based. THIS path cannot settle an XrpClaim
    // (it would strand the seized XRP and burn SP depositors), so reject
    // native-XRP here. Native-XRP absorption goes through the dedicated flow
    // (stability_pool_preflight_xrp_absorb + stability_pool_liquidate_xrp_vault),
    // and external liquidators through liquidate_vault_partial /
    // partial_liquidate_vault.
    if rumi_protocol_backend::vault::vault_is_native_xrp(vault_id) {
        return Err(ProtocolError::GenericError(
            "Native-XRP collateral is liquidated manually (claim-based), not via the stability pool or bot".to_string(),
        ));
    }
    let caller = ic_cdk::api::caller();

    let is_bot = read_state(|s| s.liquidation_bot_principal.map_or(false, |bp| bp == caller));
    if !is_bot {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered liquidation bot canister".to_string(),
        ));
    }

    // BK-001/002: hold the per-vault liquidation lock across the claim so the
    // bot's collateral-seizing claim cannot interleave with an in-flight manual
    // or SP liquidation of the same vault (which would otherwise both seize from
    // the shared collateral pool). The persistent `bot_processing` flag set
    // below covers the longer claim->confirm window; this guard covers the claim
    // message itself. Released on return (incl. continuation-trap via cleanup).
    let _vault_liq_guard = rumi_protocol_backend::guard::VaultLiquidationGuard::new(vault_id)?;

    // A pre-transfer journal is also the admission fence for proof cutover.
    // If the first reply was lost, retry the exact persisted ICRC dedup tuple;
    // never allocate a new transfer or re-claim a different generation.
    if let Some(mut claim) = read_state(|s| s.bot_claims.get(&vault_id).cloned()) {
        if claim.collateral_return_proof.is_some() {
            return Err(ProtocolError::GenericError(
                "Collateral return is already recorded; retry cancellation instead".into(),
            ));
        }
        let Some(transfer) = claim.collateral_transfer.as_ref() else {
            return Err(ProtocolError::GenericError(
                "This legacy claim has no persisted transfer tuple and requires manual reconciliation".into(),
            ));
        };
        let net_amount = transfer.net_amount_e8s.ok_or_else(|| {
            ProtocolError::GenericError(
                "This claim lacks its persisted outbound net amount and requires manual reconciliation".into(),
            )
        })?;
        let fee_e8s = transfer.fee_e8s.ok_or_else(|| {
            ProtocolError::GenericError(
                "This claim lacks its persisted outbound fee and requires manual reconciliation".into(),
            )
        })?;
        if net_amount.checked_add(fee_e8s) != Some(claim.collateral_amount) {
            return Err(ProtocolError::GenericError(
                "Persisted outbound net amount plus fee does not equal gross collateral".into(),
            ));
        }
        if transfer.block_index.is_none() {
            // A persisted Reserved/Ambiguous status may follow an interrupted
            // dispatch whose call committed before the reply was lost. Only a
            // previously recorded typed no-effect result proves the old tuple
            // did not commit; do not downgrade an ambiguous retry on BadFee.
            let prior_status = transfer.status.clone();
            let (updated_claim, result, refreshed_tuple) =
                dispatch_bot_claim_transfer(claim, caller, false).await;
            claim = updated_claim;
            let block = match result {
                Ok(block) => block,
                Err(error) => {
                    let (status, protocol_error) = match error {
                        management::DurableTransferError::LedgerNoEffect(error) => {
                            let status = bot_recorded_no_effect_status(
                                &prior_status,
                                &error,
                                false,
                                refreshed_tuple,
                            );
                            let protocol_error = if status
                                == rumi_protocol_backend::state::BotCollateralTransferStatus::NoEffect
                            {
                                ProtocolError::GenericError(format!("Collateral transfer had definitive no-effect; retry reuses the journaled tuple: {:?}", error))
                            } else {
                                ProtocolError::TemporarilyUnavailable(format!("A retried collateral transfer returned no-effect, but a prior dispatch may have committed; preserve the original tuple for reconciliation: {:?}", error))
                            };
                            (status, protocol_error)
                        }
                        management::DurableTransferError::AmbiguousCall { code, message } => (
                            rumi_protocol_backend::state::BotCollateralTransferStatus::Ambiguous,
                            ProtocolError::TemporarilyUnavailable(format!("Collateral transfer reply is ambiguous; retry reuses the journaled nonce: {:?} {}", code, message)),
                        ),
                        management::DurableTransferError::AmbiguousResponse(message) => (
                            rumi_protocol_backend::state::BotCollateralTransferStatus::Ambiguous,
                            ProtocolError::TemporarilyUnavailable(format!("Collateral transfer may have committed but its receipt cannot be represented: {message}")),
                        ),
                    };
                    mutate_state(|s| {
                        if let Some(active) = s.bot_claims.get_mut(&vault_id) {
                            if active.generation == claim.generation {
                                if let Some(transfer) = active.collateral_transfer.as_mut() {
                                    transfer.status = status;
                                }
                            }
                        }
                    });
                    return Err(protocol_error);
                }
            };
            verify_bot_claim_transfer_receipt(&claim, caller, block)
                .await
                .map_err(|error| ProtocolError::TemporarilyUnavailable(format!(
                    "Claim transfer block was not yet verified; retain the journal and retry: {error}"
                )))?;
            mutate_state(|s| {
                if let Some(active) = s.bot_claims.get_mut(&vault_id) {
                    if active.generation == claim.generation {
                        if let Some(transfer) = active.collateral_transfer.as_mut() {
                            transfer.block_index = Some(block);
                            transfer.status = rumi_protocol_backend::state::BotCollateralTransferStatus::Confirmed;
                        }
                    }
                }
            });
        }
        return Ok(bot_liquidation_result_from_claim(&claim));
    }

    // Fetch the ICP fee before taking the final economic snapshot. This await
    // may interleave with vault updates, so all price, debt, collateral, and
    // eligibility checks are repeated below after it completes. No await is
    // allowed between that final snapshot and durable reservation.
    let fee_ledger = read_state(|s| {
        let vault = s.vault_id_to_vaults.get(&vault_id).ok_or_else(|| {
            ProtocolError::GenericError(format!("Vault #{} not found", vault_id))
        })?;
        if s.has_pending_nicp_claim(vault_id) || vault.bot_processing
            || s.has_unresolved_push_sweep_for_vault(vault_id)
            || s.bot_claims.contains_key(&vault_id)
            || rumi_protocol_backend::xrpl_icusd::xrpl_vault_excluded(&*s, vault_id)
        {
            return Err(ProtocolError::GenericError(format!(
                "Vault #{} is already being processed",
                vault_id
            )));
        }
        if s.get_collateral_config(&vault.collateral_type).is_some_and(|config| {
            config.status == rumi_protocol_backend::state::CollateralStatus::Sunset
        }) {
            return Err(ProtocolError::GenericError(
                "Sunset collateral requires manual liquidation".into(),
            ));
        }
        if !s
            .bot_allowed_collateral_types
            .contains(&vault.collateral_type)
        {
            return Err(ProtocolError::GenericError(format!(
                "Collateral type {} is not in the bot's allowed list.",
                vault.collateral_type
            )));
        }
        if vault.collateral_type != s.icp_ledger_principal {
            return Err(ProtocolError::GenericError(
                "The liquidation bot currently supports ICP collateral only".into(),
            ));
        }
        Ok(vault.collateral_type)
    })?;
    let outbound_fee = management::refresh_fee_cache(fee_ledger)
        .await
        .map_err(ProtocolError::GenericError)?;

    validate_price_for_liquidation()?;
    // ORC-001 (audit 2026-06-09): apply oracle freshness and freeze gates to
    // new admissions. Retries of an already journaled transfer bypass these
    // mutable preflight checks and must reconcile their original tuple.
    validate_liquidation_not_frozen()?;
    validate_freshness_for_vault(vault_id).await?;

    // Get vault info, validate collateral type, compute amounts, check budget
    let (collateral_price_usd, liquidatable_debt, collateral_to_seize, collateral_type) =
        read_state(|s| {
            let vault = s.vault_id_to_vaults.get(&vault_id).ok_or_else(|| {
                ProtocolError::GenericError(format!("Vault #{} not found", vault_id))
            })?;

            if s.has_pending_nicp_claim(vault_id)
                || vault.bot_processing
                || s.has_unresolved_push_sweep_for_vault(vault_id)
                || rumi_protocol_backend::xrpl_icusd::xrpl_vault_excluded(&*s, vault_id)
            {
                return Err(ProtocolError::GenericError(format!(
                    "Vault #{} is already being processed",
                    vault_id
                )));
            }

            if s.get_collateral_config(&vault.collateral_type).is_some_and(|config| {
                config.status == rumi_protocol_backend::state::CollateralStatus::Sunset
            }) {
                return Err(ProtocolError::GenericError(
                    "Sunset collateral requires manual liquidation".into(),
                ));
            }

            // Guard: reject collateral types the bot isn't configured to handle
            if !s
                .bot_allowed_collateral_types
                .contains(&vault.collateral_type)
            {
                return Err(ProtocolError::GenericError(format!(
                    "Collateral type {} is not in the bot's allowed list.",
                    vault.collateral_type
                )));
            }
            // The current liquidation_bot implementation swaps ICP only. An
            // allowlist entry alone does not provide a safe adapter for other
            // collateral ledgers.
            if vault.collateral_type != s.icp_ledger_principal || vault.collateral_type != fee_ledger {
                return Err(ProtocolError::GenericError(
                    "The liquidation bot currently supports ICP collateral only".into(),
                ));
            }

            let price = s
                .get_collateral_price_decimal(&vault.collateral_type)
                .ok_or_else(|| ProtocolError::GenericError("No price available".to_string()))?;
            let collateral_price_usd = UsdIcp::from(price);
            let ratio =
                rumi_protocol_backend::compute_collateral_ratio(vault, collateral_price_usd, s);
            let min_ratio = s.get_min_liquidation_ratio_for(&vault.collateral_type);
            // Apply scan→claim TOCTOU tolerance. The scan in `check_vaults`
            // flagged this vault as below `min_ratio`; an XRC tick between
            // that scan and this call can recompute CR slightly above
            // `min_ratio`. Allowing up to `min_ratio + tolerance` here
            // closes the race without widening the strict threshold the
            // manual liquidation paths enforce. The `actual > 0` guard
            // below catches the Recovery-mode case where `min_ratio +
            // tolerance` exceeds the partial-cap target CR.
            let bot_max_ratio = s.get_bot_claim_max_ratio_for(&vault.collateral_type);

            if ratio >= bot_max_ratio {
                return Err(ProtocolError::GenericError(format!(
                "Vault #{} is not liquidatable (CR {:.2}% >= {:.2}%, base {:.2}% + tolerance {} bps)",
                vault_id,
                ratio.to_f64() * 100.0,
                bot_max_ratio.to_f64() * 100.0,
                min_ratio.to_f64() * 100.0,
                s.bot_cr_tolerance_bps
            )));
            }

            // LIQ-0XX: `recommended_liquidation_amount_for` (dust-vault
            // full-close, recovery/partial cap, min floor, LIQ-003 round-up,
            // native-XRP full-debt) replaces the raw partial cap so a dust
            // vault correctly claims for its full debt instead of falling
            // through to the zero-cap rejection below. A genuinely
            // above-target vault (the TOCTOU tolerance band case in the
            // comment below) still yields 0 here: the min floor inside the
            // helper only applies once the cap itself is nonzero, so it
            // cannot manufacture liquidatability for a vault that isn't
            // actually below its partial-liquidation target.
            let actual = s.recommended_liquidation_amount_for(vault, collateral_price_usd);

            // Defense-in-depth: with the tolerance applied, `ratio` may sit
            // above the partial-cap target CR (`borrow_threshold_ratio`),
            // in which case the recommended amount is 0.
            // Reject explicitly rather than claiming a 0-debt liquidation,
            // which would deduct nothing from the budget and seize 0
            // collateral — pointless work that would still write a noisy
            // BotClaim record.
            if actual.to_u64() == 0 {
                return Err(ProtocolError::GenericError(format!(
                    "Vault #{} has no liquidatable debt at current CR {:.2}% (target CR {:.2}%)",
                    vault_id,
                    ratio.to_f64() * 100.0,
                    s.get_min_collateral_ratio_for(&vault.collateral_type)
                        .to_f64()
                        * 100.0
                )));
            }

            if s.bot_budget_remaining_e8s < actual.to_u64() {
                return Err(ProtocolError::GenericError(format!(
                    "Bot budget insufficient: {} remaining, need {}",
                    s.bot_budget_remaining_e8s,
                    actual.to_u64()
                )));
            }

            let decimals = s
                .get_collateral_config(&vault.collateral_type)
                .map(|c| c.decimals)
                .unwrap_or(8);
            let liq_bonus = s.get_liquidation_bonus_for(&vault.collateral_type);
            let collateral_raw =
                rumi_protocol_backend::numeric::icusd_to_collateral_amount(actual, price, decimals);
            let collateral_to_seize = ICP::from(
                rumi_protocol_backend::numeric::collateral_with_bonus_capped(
                    collateral_raw,
                    liq_bonus,
                    vault.collateral_amount,
                ),
            );

            Ok((
                collateral_price_usd,
                actual,
                collateral_to_seize,
                vault.collateral_type,
            ))
        })?;

    // Query a fresh ledger fee before reserving a durable intent. The claim's
    // gross collateral C is split into net delivered N and explicit fee F so
    // the backend's total ledger debit is exactly C.
    let gross_amount = collateral_to_seize.to_u64();
    let outbound_amount = bot_outbound_transfer_amount(gross_amount, outbound_fee).ok_or_else(|| {
        ProtocolError::GenericError(
            "Collateral claim is too small to cover its outbound ledger fee".into(),
        )
    })?;

    // Journal the generation, budget reservation, vault lock, and exact ICRC
    // dedup tuple synchronously before dispatch. This fences proof-mode
    // admission against a suspended transfer and allows reply-loss retries to
    // reuse the same created_at_time + memo. Any error is retained for safe
    // retry/reconciliation because a call rejection may be ambiguous.
    let now = ic_cdk::api::time();
    let mut claim = mutate_state(|s| {
        if s.liquidation_breaker_tripped {
            return Err(ProtocolError::GenericError(
                "Liquidation breaker became active before claim reservation".into(),
            ));
        }
        let payment_ledger_principal = s.ckusdc_ledger_principal.ok_or_else(|| {
            ProtocolError::GenericError("ckUSDC ledger is not configured".into())
        })?;
        let debt = liquidatable_debt.to_u64();
        let Some(new_budget) = s.bot_budget_remaining_e8s.checked_sub(debt) else {
            return Err(ProtocolError::GenericError(
                "Bot budget changed before claim admission".into(),
            ));
        };
        let generation = s
            .bot_claim_generation_counter
            .checked_add(1)
            .ok_or_else(|| {
                ProtocolError::GenericError("Bot claim generation counter exhausted".into())
            })?;
        let vault = s.vault_id_to_vaults.get(&vault_id).ok_or_else(|| {
            ProtocolError::GenericError(format!("Vault #{} disappeared before admission", vault_id))
        })?;
        if s.has_pending_nicp_claim(vault_id) || vault.bot_processing
            || s.has_unresolved_push_sweep_for_vault(vault_id)
            || s.bot_claims.contains_key(&vault_id)
            || rumi_protocol_backend::xrpl_icusd::xrpl_vault_excluded(&*s, vault_id)
        {
            return Err(ProtocolError::GenericError(format!(
                "Vault #{} already has active liquidation work", vault_id
            )));
        }
        rumi_protocol_backend::event::record_bot_claim_generation_reserved(s, generation);
        let op_nonce = s.next_op_nonce_at(now);
        let created_at_time = management::nonce_to_created_at_time(op_nonce);
        let vault = s.vault_id_to_vaults.get_mut(&vault_id).expect("validated vault");
        vault.bot_processing = true;
        s.bot_budget_remaining_e8s = new_budget;
        let claim = rumi_protocol_backend::state::BotClaim {
            vault_id,
            generation,
            memo_version: Some(rumi_protocol_backend::state::BotMemoVersion::V2),
            collateral_transfer: Some(rumi_protocol_backend::state::BotCollateralTransfer {
                op_nonce,
                created_at_time,
                block_index: None,
                net_amount_e8s: Some(outbound_amount),
                fee_e8s: Some(outbound_fee),
                status: rumi_protocol_backend::state::BotCollateralTransferStatus::Reserved,
            }),
            prior_collateral_transfer: None,
            payment_ledger_principal: Some(payment_ledger_principal),
            collateral_amount: collateral_to_seize.to_u64(),
            debt_amount: debt,
            collateral_type,
            claimed_at: now,
            collateral_price_e8s: collateral_price_usd.to_e8s(),
            collateral_return_proof: None,
        };
        s.bot_claims.insert(vault_id, claim.clone());
        Ok(claim)
    })?;

    let prior_transfer_status = claim
        .collateral_transfer
        .as_ref()
        .expect("new journal exists")
        .status
        .clone();
    let (updated_claim, result, refreshed_tuple) =
        dispatch_bot_claim_transfer(claim, caller, true).await;
    claim = updated_claim;
    let block = match result {
        Ok(block) => block,
        Err(error) => {
            let (status, protocol_error) = match error {
                management::DurableTransferError::LedgerNoEffect(error) => {
                    let status = bot_recorded_no_effect_status(
                        &prior_transfer_status,
                        &error,
                        true,
                        refreshed_tuple,
                    );
                    (
                        status,
                        ProtocolError::GenericError(format!("Collateral transfer had definitive no-effect; claim remains journaled: {:?}", error)),
                    )
                }
                management::DurableTransferError::AmbiguousCall { code, message } => (
                    rumi_protocol_backend::state::BotCollateralTransferStatus::Ambiguous,
                    ProtocolError::TemporarilyUnavailable(format!("Collateral transfer reply is ambiguous; claim remains journaled for exact retry: {:?} {}", code, message)),
                ),
                management::DurableTransferError::AmbiguousResponse(message) => (
                    rumi_protocol_backend::state::BotCollateralTransferStatus::Ambiguous,
                    ProtocolError::TemporarilyUnavailable(format!("Collateral transfer may have committed but its receipt cannot be represented: {message}")),
                ),
            };
            mutate_state(|s| {
                if let Some(active) = s.bot_claims.get_mut(&vault_id) {
                    if active.generation == claim.generation {
                        if let Some(transfer) = active.collateral_transfer.as_mut() {
                            transfer.status = status;
                        }
                    }
                }
            });
            return Err(protocol_error);
        }
    };
    verify_bot_claim_transfer_receipt(&claim, caller, block)
        .await
        .map_err(|error| ProtocolError::TemporarilyUnavailable(format!(
            "Claim transfer block was not yet verified; retain the journal and retry: {error}"
        )))?;
    mutate_state(|s| {
        if let Some(active) = s.bot_claims.get_mut(&vault_id) {
            if active.generation == claim.generation {
                if let Some(transfer) = active.collateral_transfer.as_mut() {
                    transfer.block_index = Some(block);
                    transfer.status = rumi_protocol_backend::state::BotCollateralTransferStatus::Confirmed;
                }
            }
        }
    });

    log!(
        INFO,
        "[bot_claim_liquidation] Claimed vault #{}: debt={}, collateral={}",
        vault_id,
        liquidatable_debt.to_u64(),
        collateral_to_seize.to_u64()
    );

    log!(INFO, "[bot_claim_liquidation] Transferred {} net collateral plus {} fee ({}) to bot for vault #{}, block {}",
        outbound_amount, outbound_fee, collateral_type, vault_id, block);
    Ok(bot_liquidation_result_from_claim(&claim))
}

/// Bot calls this after successfully swapping collateral (phase 2 of 2).
/// Finalizes the liquidation: reduces vault debt and collateral, records event.
#[candid_method(update)]
#[update]
async fn bot_confirm_liquidation(vault_id: u64) -> Result<(), ProtocolError> {
    validate_call().await?;
    let caller = ic_cdk::api::caller();

    let is_bot = read_state(|s| s.liquidation_bot_principal.map_or(false, |bp| bp == caller));
    if !is_bot {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered liquidation bot canister".to_string(),
        ));
    }

    // This compatibility endpoint has no ledger evidence. Never allow a
    // configuration flag (including its legacy default of false) to turn a
    // vault-id-only request into debt settlement. The proof-backed endpoint is
    // the only bot settlement path.
    Err(ProtocolError::GenericError(
        format!(
            "Legacy bot confirmation is disabled for vault #{}; submit an exact ICRC-3 payment proof",
            vault_id
        ),
    ))
}

/// Verify a claim-bound bot payment receipt without changing claim or vault
/// state. Short-payment recovery uses this before dispatching any residual
/// transfer, so an operator-supplied block index cannot authorize funds by
/// itself.
#[candid_method(update)]
#[update]
async fn bot_verify_liquidation_payment_proof(proof: BotPaymentProof) -> Result<(), ProtocolError> {
    validate_call().await?;
    let caller = ic_cdk::api::caller();
    if !read_state(|s| s.liquidation_bot_principal == Some(caller)) {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered liquidation bot canister".into(),
        ));
    }
    let already_consumed = read_state(|s| {
        bot_payment_replay_status_for_ledger(
            &s.consumed_bot_payment_proofs,
            &s.consumed_bot_payment_blocks,
            s.legacy_consumed_payment_ledger,
            proof.ledger_principal,
            proof.block_index,
            proof.vault_id,
            proof.claim_generation,
        )
    })
    .map_err(ProtocolError::GenericError)?;
    if already_consumed {
        return Err(ProtocolError::GenericError(
            "Payment block was already consumed; residual recovery is closed".into(),
        ));
    }
    let claim = read_state(|s| s.bot_claims.get(&proof.vault_id).cloned()).ok_or_else(|| {
        ProtocolError::GenericError(format!("No active claim for vault #{}", proof.vault_id))
    })?;
    if bot_claim_collateral_return_recorded(&claim) {
        return Err(ProtocolError::GenericError(
            "Collateral return is already recorded; payment recovery is closed".into(),
        ));
    }
    if !bot_payment_ledger_matches(claim.payment_ledger_principal, proof.ledger_principal) {
        return Err(ProtocolError::GenericError(
            "Payment ledger does not match the ledger pinned to this claim".into(),
        ));
    }
    if claim
        .collateral_transfer
        .as_ref()
        .and_then(|transfer| transfer.block_index)
        .is_none()
    {
        return Err(ProtocolError::GenericError(
            "Collateral claim transfer has not been reconciled from its exact ledger block".into(),
        ));
    }
    if !bot_claim_generation_matches(claim.generation, proof.claim_generation)
        || proof.amount_e6s == 0
        || proof.created_at_time == 0
    {
        return Err(ProtocolError::GenericError(
            "Payment proof does not identify a positive transfer for the active claim".into(),
        ));
    }
    let memo = bot_payment_memo_for_claim(&claim);
    rumi_protocol_backend::icrc3_proof::verify_icrc3_transfer_block(
        proof.ledger_principal,
        proof.block_index,
        Some(icrc_ledger_types::icrc1::account::Account {
            owner: caller,
            subaccount: None,
        }),
        icrc_ledger_types::icrc1::account::Account {
            owner: ic_cdk::id(),
            subaccount: None,
        },
        proof.amount_e6s,
        Some(&memo),
        Some(proof.created_at_time),
    )
    .await
    .map_err(ProtocolError::GenericError)?;
    // The inter-canister ledger read yields. Recheck claim identity and its
    // pinned ledger after the await so a stale proof cannot pass a concurrent
    // claim transition.
    let claim_still_matches = read_state(|s| {
        s.liquidation_bot_principal == Some(caller)
            && bot_payment_replay_status_for_ledger(
                &s.consumed_bot_payment_proofs,
                &s.consumed_bot_payment_blocks,
                s.legacy_consumed_payment_ledger,
                proof.ledger_principal,
                proof.block_index,
                proof.vault_id,
                proof.claim_generation,
            )
            .is_ok_and(|already_consumed| !already_consumed)
            && s.bot_claims.get(&proof.vault_id).is_some_and(|active| {
                !bot_claim_collateral_return_recorded(active)
                    && bot_claim_generation_matches(active.generation, proof.claim_generation)
                    && bot_payment_ledger_matches(
                        active.payment_ledger_principal,
                        proof.ledger_principal,
                    )
                    && active
                        .collateral_transfer
                        .as_ref()
                        .and_then(|transfer| transfer.block_index)
                        .is_some()
                    && bot_payment_memo_for_claim(active) == memo
            })
    });
    if !claim_still_matches {
        return Err(ProtocolError::GenericError(
            "Active claim changed during payment proof verification".into(),
        ));
    }
    Ok(())
}

/// Confirm a bot liquidation against the exact ckUSDC ICRC-3 transfer block.
/// The claim-specific memo and generation prevent a payment for an older claim
/// on the same vault from authorizing a later claim.
#[candid_method(update)]
#[update]
async fn bot_confirm_liquidation_with_proof(
    proof: BotPaymentProof,
) -> Result<(), ProtocolError> {
    validate_call().await?;
    let caller = ic_cdk::api::caller();
    let is_bot = read_state(|s| s.liquidation_bot_principal == Some(caller));
    if !is_bot {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered liquidation bot canister".into(),
        ));
    }
    if read_state(|s| {
        s.bot_claims
            .get(&proof.vault_id)
            .is_some_and(bot_claim_collateral_return_recorded)
    }) {
        return Err(ProtocolError::GenericError(
            "Collateral return is already recorded; retry cancellation instead".into(),
        ));
    }
    if read_state(|s| bot_payment_replay_status_for_ledger(
        &s.consumed_bot_payment_proofs,
        &s.consumed_bot_payment_blocks,
        s.legacy_consumed_payment_ledger,
        proof.ledger_principal,
        proof.block_index,
        proof.vault_id,
        proof.claim_generation,
    ))
    .map_err(ProtocolError::GenericError)? {
        return Ok(());
    }
    let claim = read_state(|s| s.bot_claims.get(&proof.vault_id).cloned()).ok_or_else(|| {
        ProtocolError::GenericError(format!("No active claim for vault #{}", proof.vault_id))
    })?;
    if !bot_payment_ledger_matches(claim.payment_ledger_principal, proof.ledger_principal) {
        return Err(ProtocolError::GenericError(
            "Payment ledger does not match the ledger pinned to this claim".into(),
        ));
    }
    if claim.collateral_transfer.as_ref().and_then(|transfer| transfer.block_index).is_none() {
        return Err(ProtocolError::GenericError(
            "Collateral claim transfer has not been reconciled from its exact ledger block".into(),
        ));
    }
    let (outbound_net, outbound_fee) =
        bot_claim_outbound_terms(&claim).map_err(ProtocolError::GenericError)?;
    if !bot_claim_generation_matches(claim.generation, proof.claim_generation) {
        return Err(ProtocolError::GenericError(
            "Bot payment proof claim generation does not match the active claim".into(),
        ));
    }
    if !bot_payment_meets_claim_minimum(claim.debt_amount, proof.amount_e6s)
        || proof.created_at_time == 0
    {
        return Err(ProtocolError::GenericError(
            "Bot payment amount is short or created_at_time is missing".into(),
        ));
    }
    let memo = bot_payment_memo_for_claim(&claim);
    // Validate the canonical ICRC-1 tuple. ICRC-3 records tx.ts only when
    // created_at_time was supplied by the transfer caller.
    rumi_protocol_backend::icrc3_proof::verify_icrc3_transfer_block(
        proof.ledger_principal,
        proof.block_index,
        Some(icrc_ledger_types::icrc1::account::Account {
            owner: caller,
            subaccount: None,
        }),
        icrc_ledger_types::icrc1::account::Account {
            owner: ic_cdk::id(),
            subaccount: None,
        },
        proof.amount_e6s,
        Some(&memo),
        Some(proof.created_at_time),
    )
    .await
    .map_err(ProtocolError::GenericError)?;
    mutate_state(|s| {
        let Some(active) = s.bot_claims.get(&proof.vault_id) else {
            return Err("Active bot claim disappeared during proof verification".to_string());
        };
        if !bot_claim_generation_matches(active.generation, proof.claim_generation) {
            return Err("Active bot claim changed during proof verification".to_string());
        }
        if bot_claim_collateral_return_recorded(active) {
            return Err("Collateral return was recorded during payment proof verification".into());
        }
        let Some(vault) = s.vault_id_to_vaults.get(&proof.vault_id) else {
            return Err("Claimed vault disappeared before proof confirmation".to_string());
        };
        let Some(new_debt_e8s) = vault
            .borrowed_icusd_amount
            .to_u64()
            .checked_sub(claim.debt_amount)
        else {
            return Err("Claim debt changed during payment proof verification".to_string());
        };
        let interest_reduction_e8s =
            rumi_protocol_backend::vault::interest_share_for_debt_reduction(
                claim.debt_amount,
                vault.borrowed_icusd_amount.to_u64(),
                vault.accrued_interest.to_u64(),
            );
        let new_accrued_interest_e8s = vault
            .accrued_interest
            .to_u64()
            .saturating_sub(interest_reduction_e8s);
        let Some(new_collateral) = vault.collateral_amount.checked_sub(claim.collateral_amount)
        else {
            return Err("Claim collateral changed during payment proof verification".to_string());
        };
        rumi_protocol_backend::event::record_bot_payment_proof_consumed(
            s,
            proof.ledger_principal,
            proof.block_index,
            proof.vault_id,
            proof.claim_generation,
        );
        let vault = s.vault_id_to_vaults.get_mut(&proof.vault_id).unwrap();
        vault.borrowed_icusd_amount = ICUSD::new(new_debt_e8s);
        vault.accrued_interest = ICUSD::new(new_accrued_interest_e8s);
        vault.collateral_amount = new_collateral;
        vault.bot_processing = false;
        let event = rumi_protocol_backend::event::Event::PartialLiquidateVault {
            vault_id: proof.vault_id,
            liquidator_payment: ICUSD::new(claim.debt_amount),
            icp_to_liquidator: ICP::from(outbound_net),
            liquidator: Some(caller),
            icp_rate: Some(UsdIcp::from(
                Decimal::from(claim.collateral_price_e8s) / dec!(100_000_000),
            )),
            protocol_fee_collateral: None,
            ledger_fee_collateral: Some(outbound_fee),
            timestamp: Some(ic_cdk::api::time()),
            three_usd_reserves_e8s: None,
        };
        rumi_protocol_backend::storage::record_event(&event);
        s.bot_total_debt_covered_e8s += claim.debt_amount;
        s.bot_claims.remove(&proof.vault_id);
        s.cleanup_if_drained(proof.vault_id);
        Ok::<(), String>(())
    }).map_err(ProtocolError::GenericError)?;
    Ok(())
}

/// Settle one active bot liquidation from 2–8 exact ckUSDC payment blocks.
/// Every block is verified before any block is tombstoned or vault accounting
/// changes, and the batch sum must equal the claim's rounded-up debt exactly.
#[candid_method(update)]
#[update]
async fn bot_confirm_liquidation_with_proofs(
    proofs: Vec<BotPaymentProof>,
) -> Result<(), ProtocolError> {
    validate_call().await?;
    let caller = ic_cdk::api::caller();
    if !read_state(|s| s.liquidation_bot_principal == Some(caller)) {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered liquidation bot canister".into(),
        ));
    }
    validate_bot_payment_proof_batch_shape(&proofs).map_err(ProtocolError::GenericError)?;
    let first = &proofs[0];
    if read_state(|s| {
        s.bot_claims
            .get(&first.vault_id)
            .is_some_and(bot_claim_collateral_return_recorded)
    }) {
        return Err(ProtocolError::GenericError(
            "Collateral return is already recorded; retry cancellation instead".into(),
        ));
    }

    // A retry is successful only if every receipt is already tombstoned for
    // this exact claim. A mixed old/new set cannot partially consume a batch.
    let replay_statuses = read_state(|s| {
        proofs
            .iter()
            .map(|proof| {
                bot_payment_replay_status_for_ledger(
                    &s.consumed_bot_payment_proofs,
                    &s.consumed_bot_payment_blocks,
                    s.legacy_consumed_payment_ledger,
                    proof.ledger_principal,
                    proof.block_index,
                    proof.vault_id,
                    proof.claim_generation,
                )
            })
            .collect::<Result<Vec<_>, _>>()
    })
    .map_err(ProtocolError::GenericError)?;
    if bot_payment_batch_is_fully_consumed(&replay_statuses)
        .map_err(ProtocolError::GenericError)?
    {
        return Ok(());
    }

    let claim = read_state(|s| s.bot_claims.get(&first.vault_id).cloned()).ok_or_else(|| {
        ProtocolError::GenericError(format!("No active claim for vault #{}", first.vault_id))
    })?;
    if !bot_payment_ledger_matches(claim.payment_ledger_principal, first.ledger_principal) {
        return Err(ProtocolError::GenericError(
            "Payment ledger does not match the ledger pinned to this claim".into(),
        ));
    }
    if claim.collateral_transfer.as_ref().and_then(|transfer| transfer.block_index).is_none() {
        return Err(ProtocolError::GenericError(
            "Collateral claim transfer has not been reconciled from its exact ledger block".into(),
        ));
    }
    let (outbound_net, outbound_fee) =
        bot_claim_outbound_terms(&claim).map_err(ProtocolError::GenericError)?;
    if !bot_claim_generation_matches(claim.generation, first.claim_generation) {
        return Err(ProtocolError::GenericError(
            "Bot payment proof claim generation does not match the active claim".into(),
        ));
    }
    validate_bot_payment_proof_batch_total(&proofs, claim.debt_amount)
        .map_err(ProtocolError::GenericError)?;

    let memo = bot_payment_memo_for_claim(&claim);
    // Each receipt is checked against the same registered bot sender, backend
    // receiver, claim memo, and pinned ledger before entering the single
    // mutation below. No state is changed if any ICRC-3 lookup or check fails.
    for proof in &proofs {
        rumi_protocol_backend::icrc3_proof::verify_icrc3_transfer_block(
            proof.ledger_principal,
            proof.block_index,
            Some(icrc_ledger_types::icrc1::account::Account {
                owner: caller,
                subaccount: None,
            }),
            icrc_ledger_types::icrc1::account::Account {
                owner: ic_cdk::id(),
                subaccount: None,
            },
            proof.amount_e6s,
            Some(&memo),
            Some(proof.created_at_time),
        )
        .await
        .map_err(ProtocolError::GenericError)?;
    }

    mutate_state(|s| {
        // Inter-canister ICRC-3 calls yield. Recheck replay and the claim after
        // those awaits so concurrent settlement or generation replacement
        // cannot apply this proof set to changed state.
        let commit_replays = proofs
            .iter()
            .map(|proof| {
                bot_payment_replay_status_for_ledger(
        &s.consumed_bot_payment_proofs,
        &s.consumed_bot_payment_blocks,
        s.legacy_consumed_payment_ledger,
        proof.ledger_principal,
        proof.block_index,
        proof.vault_id,
        proof.claim_generation,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        if bot_payment_batch_is_fully_consumed(&commit_replays)? {
            return Ok(());
        }
        let Some(active) = s.bot_claims.get(&first.vault_id) else {
            return Err("Active bot claim disappeared during proof verification".to_string());
        };
        if !bot_claim_generation_matches(active.generation, first.claim_generation)
            || active.debt_amount != claim.debt_amount
            || active.collateral_amount != claim.collateral_amount
            || !bot_payment_ledger_matches(
                active.payment_ledger_principal,
                first.ledger_principal,
            )
            || bot_claim_collateral_return_recorded(active)
        {
            return Err("Active bot claim changed during proof verification".into());
        }
        validate_bot_payment_proof_batch_total(&proofs, active.debt_amount)?;
        let Some(vault) = s.vault_id_to_vaults.get(&first.vault_id) else {
            return Err("Claimed vault disappeared before proof confirmation".into());
        };
        let Some(new_debt_e8s) = vault
            .borrowed_icusd_amount
            .to_u64()
            .checked_sub(claim.debt_amount)
        else {
            return Err("Claim debt changed during payment proof verification".into());
        };
        let interest_reduction_e8s =
            rumi_protocol_backend::vault::interest_share_for_debt_reduction(
                claim.debt_amount,
                vault.borrowed_icusd_amount.to_u64(),
                vault.accrued_interest.to_u64(),
            );
        let new_accrued_interest_e8s = vault
            .accrued_interest
            .to_u64()
            .saturating_sub(interest_reduction_e8s);
        let Some(new_collateral) = vault.collateral_amount.checked_sub(claim.collateral_amount)
        else {
            return Err("Claim collateral changed during payment proof verification".into());
        };
        for proof in &proofs {
            rumi_protocol_backend::event::record_bot_payment_proof_consumed(
                s,
                proof.ledger_principal,
                proof.block_index,
                proof.vault_id,
                proof.claim_generation,
            );
        }
        let vault = s.vault_id_to_vaults.get_mut(&first.vault_id).unwrap();
        vault.borrowed_icusd_amount = ICUSD::new(new_debt_e8s);
        vault.accrued_interest = ICUSD::new(new_accrued_interest_e8s);
        vault.collateral_amount = new_collateral;
        vault.bot_processing = false;
        let event = rumi_protocol_backend::event::Event::PartialLiquidateVault {
            vault_id: first.vault_id,
            liquidator_payment: ICUSD::new(claim.debt_amount),
            icp_to_liquidator: ICP::from(outbound_net),
            liquidator: Some(caller),
            icp_rate: Some(UsdIcp::from(
                Decimal::from(claim.collateral_price_e8s) / dec!(100_000_000),
            )),
            protocol_fee_collateral: None,
            ledger_fee_collateral: Some(outbound_fee),
            timestamp: Some(ic_cdk::api::time()),
            three_usd_reserves_e8s: None,
        };
        rumi_protocol_backend::storage::record_event(&event);
        s.bot_total_debt_covered_e8s += claim.debt_amount;
        s.bot_claims.remove(&first.vault_id);
        s.cleanup_if_drained(first.vault_id);
        Ok::<(), String>(())
    })
    .map_err(ProtocolError::GenericError)?;
    Ok(())
}

/// Persist an exact collateral-return receipt before cancel or timeout cleanup.
/// In strict mode both the explicit cancel and expiry gate require this record.
#[candid_method(update)]
#[update]
async fn bot_record_collateral_return_proof(
    proof: BotCollateralReturnProofArg,
) -> Result<(), ProtocolError> {
    validate_call().await?;
    let caller = ic_cdk::api::caller();
    if !read_state(|s| s.liquidation_bot_principal == Some(caller)) {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered liquidation bot canister".into(),
        ));
    }
    let claim = read_state(|s| s.bot_claims.get(&proof.vault_id).cloned()).ok_or_else(|| {
        ProtocolError::GenericError(format!("No active claim for vault #{}", proof.vault_id))
    })?;
    if claim.collateral_transfer.as_ref().and_then(|transfer| transfer.block_index).is_none() {
        return Err(ProtocolError::GenericError(
            "Collateral claim transfer has not been reconciled from its exact ledger block".into(),
        ));
    }
    bot_claim_outbound_terms(&claim).map_err(ProtocolError::GenericError)?;
    if !bot_claim_generation_matches(claim.generation, proof.claim_generation) {
        return Err(ProtocolError::GenericError(
            "Collateral return proof claim generation does not match the active claim".into(),
        ));
    }
    if proof.amount != claim.collateral_amount {
        return Err(ProtocolError::GenericError(
            "Collateral return proof must show the full gross claim amount credited; return fees are paid separately".into(),
        ));
    }
    if proof.created_at_time == 0 {
        return Err(ProtocolError::GenericError(
            "Collateral return created_at_time does not match the claim".into(),
        ));
    }
    if let Some(existing) = &claim.collateral_return_proof {
        return if (existing.block_index, existing.amount, existing.created_at_time)
            == (proof.block_index, proof.amount, proof.created_at_time)
        {
            Ok(())
        } else {
            Err(ProtocolError::GenericError(
                "A different collateral return proof is already recorded for this claim".into(),
            ))
        };
    }
    let memo = bot_collateral_return_memo_for_claim(&claim);
    let native_icp_ledger = read_state(|s| s.icp_ledger_principal == claim.collateral_type)
        && rumi_protocol_backend::native_icp_proof::is_native_icp_ledger(claim.collateral_type);
    let _actual_fee = if native_icp_ledger {
        let block = rumi_protocol_backend::native_icp_proof::query_block(
            claim.collateral_type,
            proof.block_index,
        )
        .await
        .map_err(ProtocolError::GenericError)?;
        rumi_protocol_backend::native_icp_proof::verify_transfer_block(
            &block,
            caller,
            ic_cdk::id(),
            proof.amount,
            &memo,
            proof.created_at_time,
        )
        .map_err(ProtocolError::GenericError)?
    } else {
        let block = rumi_protocol_backend::icrc3_proof::fetch_icrc3_block(
            claim.collateral_type,
            proof.block_index,
        )
        .await
        .map_err(ProtocolError::GenericError)?;
        rumi_protocol_backend::icrc3_proof::validate_icrc3_transfer_block(
            &block,
            Some(icrc_ledger_types::icrc1::account::Account {
                owner: caller,
                subaccount: None,
            }),
            icrc_ledger_types::icrc1::account::Account {
                owner: ic_cdk::id(),
                subaccount: None,
            },
            proof.amount,
            Some(&memo),
            Some(proof.created_at_time),
        )
        .map_err(ProtocolError::GenericError)?;
        block.fee.ok_or_else(|| {
            "Collateral return block is missing its actual charged fee".to_string()
        })
        .map_err(ProtocolError::GenericError)?
    };
    mutate_state(|s| {
        let Some(active) = s.bot_claims.get_mut(&proof.vault_id) else {
            return Err("Active bot claim disappeared during return proof verification".to_string());
        };
        if !bot_claim_generation_matches(active.generation, proof.claim_generation) {
            return Err("Active bot claim changed during return proof verification".to_string());
        }
        let stored = rumi_protocol_backend::state::BotCollateralReturnProof {
            block_index: proof.block_index,
            amount: proof.amount,
            created_at_time: proof.created_at_time,
        };
        if active.collateral_return_proof.as_ref().is_some_and(|old| old != &stored) {
            return Err("A different collateral return proof is already recorded".to_string());
        }
        active.collateral_return_proof = Some(stored);
        Ok::<(), String>(())
    })
    .map_err(ProtocolError::GenericError)?;
    Ok(())
}

/// Bot calls this when the swap failed and collateral has been returned (cancel phase).
/// Unlocks the vault, restores budget, and clears the claim.
/// The bot MUST transfer the collateral back to the backend canister BEFORE calling this.
#[candid_method(update)]
#[update]
async fn bot_cancel_liquidation(vault_id: u64) -> Result<(), ProtocolError> {
    validate_call().await?;
    let caller = ic_cdk::api::caller();

    let is_bot = read_state(|s| s.liquidation_bot_principal.map_or(false, |bp| bp == caller));
    if !is_bot {
        return Err(ProtocolError::GenericError(
            "Caller is not the registered liquidation bot canister".to_string(),
        ));
    }

    let claim = read_state(|s| s.bot_claims.get(&vault_id).cloned()).ok_or_else(|| {
        ProtocolError::GenericError(format!("No active claim for vault #{}", vault_id))
    })?;

    if claim.collateral_return_proof.is_none() {
        return Err(ProtocolError::GenericError(
            format!(
                "Cancellation for vault #{} requires a verified collateral-return proof bound to this claim generation",
                vault_id
            ),
        ));
    }
    if claim
        .collateral_return_proof
        .as_ref()
        .is_some_and(|proof| proof.amount != claim.collateral_amount)
    {
        return Err(ProtocolError::GenericError(
            "Legacy collateral return proof does not show the full gross claim amount; manual reconciliation required".into(),
        ));
    }
    bot_claim_outbound_terms(&claim).map_err(ProtocolError::GenericError)?;

    mutate_state(|s| {
        let Some(active) = s.bot_claims.get(&vault_id) else {
            return Err("Active bot claim disappeared before cancel".to_string());
        };
        if active.generation != claim.generation {
            return Err("Active bot claim changed before cancel".to_string());
        }
        if active.collateral_return_proof != claim.collateral_return_proof
            || active.collateral_return_proof.is_none()
        {
            return Err("Verified collateral-return proof changed before cancel".to_string());
        }
        if let Some(vault) = s.vault_id_to_vaults.get_mut(&vault_id) {
            vault.bot_processing = false;
        }
        // Restore budget since this liquidation didn't go through
        s.bot_budget_remaining_e8s += claim.debt_amount;
        s.bot_claims.remove(&vault_id);
        Ok::<(), String>(())
    })
    .map_err(ProtocolError::GenericError)?;

    log!(INFO, "[bot_cancel_liquidation] Cancelled claim for vault #{}: collateral={}, debt={} (budget restored)",
        vault_id, claim.collateral_amount, claim.debt_amount);

    Ok(())
}

/// Developer-only: force the bot to claim a vault for liquidation regardless of health ratio.
/// Bypasses CR checks but still uses the two-phase claim pattern.
///
/// Compiled out of the mainnet wasm via `cfg(feature = "test_endpoints")` (audit
/// 2026-04-22-28e9896 Wave 2, AUTH-002). The runtime caller gate below remains
/// for the test build that does enable the feature.
#[cfg(feature = "test_endpoints")]
#[candid_method(update)]
#[update]
async fn dev_force_bot_liquidate(vault_id: u64) -> Result<BotLiquidationResult, ProtocolError> {
    validate_call().await?;
    let caller = ic_cdk::caller();
    let is_authorized = read_state(|s| {
        s.developer_principal == caller
            || s.liquidation_bot_principal.map_or(false, |bp| bp == caller)
    });
    if !is_authorized {
        return Err(ProtocolError::GenericError(
            "Only developer or bot can force bot liquidation".to_string(),
        ));
    }

    let existing_claim = read_state(|s| s.bot_claims.contains_key(&vault_id));
    if existing_claim {
        return Err(ProtocolError::GenericError(format!(
            "Vault #{} already has an active bot claim",
            vault_id
        )));
    }

    // Get vault info — NO CR check, but still check collateral allowlist
    let (collateral_price_usd, debt_to_cover, collateral_to_seize, collateral_type) =
        read_state(|s| {
            let vault = s.vault_id_to_vaults.get(&vault_id).ok_or_else(|| {
                ProtocolError::GenericError(format!("Vault #{} not found", vault_id))
            })?;

            if s.has_pending_nicp_claim(vault_id)
                || vault.bot_processing
                || s.has_unresolved_push_sweep_for_vault(vault_id)
                || rumi_protocol_backend::xrpl_icusd::xrpl_vault_excluded(&*s, vault_id)
            {
                return Err(ProtocolError::GenericError(format!(
                    "Vault #{} is already being processed",
                    vault_id
                )));
            }

            if !s
                .bot_allowed_collateral_types
                .contains(&vault.collateral_type)
            {
                return Err(ProtocolError::GenericError(format!(
                    "Collateral type {} is not in the bot's allowed list.",
                    vault.collateral_type
                )));
            }

            let price = s
                .get_collateral_price_decimal(&vault.collateral_type)
                .ok_or_else(|| ProtocolError::GenericError("No price available".to_string()))?;
            let collateral_price_usd = UsdIcp::from(price);
            let decimals = s
                .get_collateral_config(&vault.collateral_type)
                .map(|c| c.decimals)
                .unwrap_or(8);

            let debt = vault.borrowed_icusd_amount;
            let collateral_raw =
                rumi_protocol_backend::numeric::icusd_to_collateral_amount(debt, price, decimals);
            let liq_bonus = s.get_liquidation_bonus_for(&vault.collateral_type);
            let collateral_to_seize = ICP::from(
                rumi_protocol_backend::numeric::collateral_with_bonus_capped(
                    collateral_raw,
                    liq_bonus,
                    vault.collateral_amount,
                ),
            );

            Ok::<_, ProtocolError>((
                collateral_price_usd,
                debt,
                collateral_to_seize,
                vault.collateral_type,
            ))
        })?;

    let generation = mutate_state(|s| {
        let generation = s.bot_claim_generation_counter.checked_add(1)?;
        rumi_protocol_backend::event::record_bot_claim_generation_reserved(s, generation);
        Some(generation)
    })
    .ok_or_else(|| ProtocolError::GenericError("Bot claim generation counter exhausted".into()))?;

    // Transfer collateral
    match rumi_protocol_backend::management::transfer_collateral(
        collateral_to_seize.to_u64(),
        caller,
        collateral_type,
    )
    .await
    {
        Ok(block) => {
            log!(
                INFO,
                "[dev_force_bot_liquidate] Transferred {} collateral to caller, block {}",
                collateral_to_seize.to_u64(),
                block
            );
        }
        Err(e) => {
            return Err(ProtocolError::GenericError(format!(
                "Collateral transfer failed: {:?}",
                e
            )));
        }
    }

    // Lock vault and record claim (same as bot_claim_liquidation)
    let now = ic_cdk::api::time();
    mutate_state(|s| {
        if let Some(vault) = s.vault_id_to_vaults.get_mut(&vault_id) {
            vault.bot_processing = true;
        }
        s.bot_claims.insert(
            vault_id,
            rumi_protocol_backend::state::BotClaim {
                vault_id,
                generation,
                memo_version: Some(rumi_protocol_backend::state::BotMemoVersion::V2),
                collateral_transfer: None,
                prior_collateral_transfer: None,
                payment_ledger_principal: None,
                collateral_amount: collateral_to_seize.to_u64(),
                debt_amount: debt_to_cover.to_u64(),
                collateral_type,
                claimed_at: now,
                collateral_price_e8s: collateral_price_usd.to_e8s(),
                collateral_return_proof: None,
            },
        );
    });

    log!(
        INFO,
        "[dev_force_bot_liquidate] Force-claimed vault #{}: debt={}, collateral={}",
        vault_id,
        debt_to_cover.to_u64(),
        collateral_to_seize.to_u64()
    );

    let claim_generation = read_state(|s| s.bot_claims.get(&vault_id).map(|c| c.generation))
        .ok_or_else(|| ProtocolError::GenericError("Bot claim disappeared after creation".into()))?;
    Ok(BotLiquidationResult {
        vault_id,
        collateral_amount: collateral_to_seize.to_u64(),
        collateral_received_amount: None,
        collateral_outbound_fee: None,
        debt_covered: debt_to_cover.to_u64(),
        collateral_price_e8s: collateral_price_usd.to_e8s(),
        claim_generation,
        payment_memo: bot_payment_memo(vault_id, claim_generation),
        collateral_return_memo: bot_collateral_return_memo(vault_id, claim_generation),
        payment_ledger_principal: None,
    })
}

/// Developer test: force a PARTIAL bot liquidation, bypassing the CR health check.
/// Uses `recommended_liquidation_amount_for` to determine debt amount (same as
/// bot_claim_liquidation) but skips the requirement that the vault be below
/// the liquidation threshold.
///
/// Compiled out of the mainnet wasm via `cfg(feature = "test_endpoints")` (AUTH-002).
#[cfg(feature = "test_endpoints")]
#[candid_method(update)]
#[update]
async fn dev_force_partial_bot_liquidate(
    vault_id: u64,
) -> Result<BotLiquidationResult, ProtocolError> {
    validate_call().await?;
    let caller = ic_cdk::caller();
    let is_authorized = read_state(|s| {
        s.developer_principal == caller
            || s.liquidation_bot_principal.map_or(false, |bp| bp == caller)
    });
    if !is_authorized {
        return Err(ProtocolError::GenericError(
            "Only developer or bot can force partial bot liquidation".to_string(),
        ));
    }

    let existing_claim = read_state(|s| s.bot_claims.contains_key(&vault_id));
    if existing_claim {
        return Err(ProtocolError::GenericError(format!(
            "Vault #{} already has an active bot claim",
            vault_id
        )));
    }

    // Get vault info — NO CR check, uses partial liquidation cap, checks collateral allowlist
    let (collateral_price_usd, debt_to_cover, collateral_to_seize, collateral_type) =
        read_state(|s| {
            let vault = s.vault_id_to_vaults.get(&vault_id).ok_or_else(|| {
                ProtocolError::GenericError(format!("Vault #{} not found", vault_id))
            })?;

            if s.has_pending_nicp_claim(vault_id)
                || vault.bot_processing
                || s.has_unresolved_push_sweep_for_vault(vault_id)
                || rumi_protocol_backend::xrpl_icusd::xrpl_vault_excluded(&*s, vault_id)
            {
                return Err(ProtocolError::GenericError(format!(
                    "Vault #{} is already being processed",
                    vault_id
                )));
            }

            if !s
                .bot_allowed_collateral_types
                .contains(&vault.collateral_type)
            {
                return Err(ProtocolError::GenericError(format!(
                    "Collateral type {} is not in the bot's allowed list.",
                    vault.collateral_type
                )));
            }

            let price = s
                .get_collateral_price_decimal(&vault.collateral_type)
                .ok_or_else(|| ProtocolError::GenericError("No price available".to_string()))?;
            let collateral_price_usd = UsdIcp::from(price);
            let decimals = s
                .get_collateral_config(&vault.collateral_type)
                .map(|c| c.decimals)
                .unwrap_or(8);

            // LIQ-0XX: recommended amount (dust-vault full-close, recovery/
            // partial cap, min floor, LIQ-003 round-up, native-XRP full-debt)
            // — same as bot_claim_liquidation.
            let actual = s.recommended_liquidation_amount_for(vault, collateral_price_usd);

            let liq_bonus = s.get_liquidation_bonus_for(&vault.collateral_type);
            let collateral_raw =
                rumi_protocol_backend::numeric::icusd_to_collateral_amount(actual, price, decimals);
            let collateral_to_seize = ICP::from(
                rumi_protocol_backend::numeric::collateral_with_bonus_capped(
                    collateral_raw,
                    liq_bonus,
                    vault.collateral_amount,
                ),
            );

            Ok::<_, ProtocolError>((
                collateral_price_usd,
                actual,
                collateral_to_seize,
                vault.collateral_type,
            ))
        })?;

    let generation = mutate_state(|s| {
        let generation = s.bot_claim_generation_counter.checked_add(1)?;
        rumi_protocol_backend::event::record_bot_claim_generation_reserved(s, generation);
        Some(generation)
    })
    .ok_or_else(|| ProtocolError::GenericError("Bot claim generation counter exhausted".into()))?;

    // Transfer collateral
    match rumi_protocol_backend::management::transfer_collateral(
        collateral_to_seize.to_u64(),
        caller,
        collateral_type,
    )
    .await
    {
        Ok(block) => {
            log!(
                INFO,
                "[dev_force_partial_bot_liquidate] Transferred {} collateral to caller, block {}",
                collateral_to_seize.to_u64(),
                block
            );
        }
        Err(e) => {
            return Err(ProtocolError::GenericError(format!(
                "Collateral transfer failed: {:?}",
                e
            )));
        }
    }

    // Lock vault and record claim
    let now = ic_cdk::api::time();
    mutate_state(|s| {
        if let Some(vault) = s.vault_id_to_vaults.get_mut(&vault_id) {
            vault.bot_processing = true;
        }
        s.bot_claims.insert(
            vault_id,
            rumi_protocol_backend::state::BotClaim {
                vault_id,
                generation,
                memo_version: Some(rumi_protocol_backend::state::BotMemoVersion::V2),
                collateral_transfer: None,
                prior_collateral_transfer: None,
                payment_ledger_principal: None,
                collateral_amount: collateral_to_seize.to_u64(),
                debt_amount: debt_to_cover.to_u64(),
                collateral_type,
                claimed_at: now,
                collateral_price_e8s: collateral_price_usd.to_e8s(),
                collateral_return_proof: None,
            },
        );
    });

    log!(
        INFO,
        "[dev_force_partial_bot_liquidate] Force-partial-claimed vault #{}: debt={}, collateral={}",
        vault_id,
        debt_to_cover.to_u64(),
        collateral_to_seize.to_u64()
    );

    let claim_generation = read_state(|s| s.bot_claims.get(&vault_id).map(|c| c.generation))
        .ok_or_else(|| ProtocolError::GenericError("Bot claim disappeared after creation".into()))?;
    Ok(BotLiquidationResult {
        vault_id,
        collateral_amount: collateral_to_seize.to_u64(),
        collateral_received_amount: None,
        collateral_outbound_fee: None,
        debt_covered: debt_to_cover.to_u64(),
        collateral_price_e8s: collateral_price_usd.to_e8s(),
        claim_generation,
        payment_memo: bot_payment_memo(vault_id, claim_generation),
        collateral_return_memo: bot_collateral_return_memo(vault_id, claim_generation),
        payment_ledger_principal: None,
    })
}

/// Developer test: force a vault to be liquidated by the stability pool, bypassing the bot.
/// Calls the stability pool's notify_liquidatable_vaults with just this vault.
///
/// Compiled out of the mainnet wasm via `cfg(feature = "test_endpoints")` (AUTH-002).
#[cfg(feature = "test_endpoints")]
#[candid_method(update)]
#[update]
async fn dev_test_pool_only_liquidation(vault_id: u64) -> Result<String, ProtocolError> {
    validate_call().await?;
    let caller = ic_cdk::caller();
    let is_dev = read_state(|s| s.developer_principal == caller);
    if !is_dev {
        return Err(ProtocolError::GenericError("Developer only".to_string()));
    }

    let pool_canister = read_state(|s| s.stability_pool_canister)
        .ok_or_else(|| ProtocolError::GenericError("No stability pool configured".to_string()))?;

    // Build vault notification (skips CR check — force test)
    let vault_info = read_state(|s| {
        let vault = s
            .vault_id_to_vaults
            .get(&vault_id)
            .ok_or_else(|| ProtocolError::GenericError(format!("Vault #{} not found", vault_id)))?;

        if s.has_pending_nicp_claim(vault_id)
            || vault.bot_processing
            || s.has_unresolved_push_sweep_for_vault(vault_id)
            || rumi_protocol_backend::xrpl_icusd::xrpl_vault_excluded(&*s, vault_id)
        {
            return Err(ProtocolError::GenericError(format!(
                "Vault #{} is locked by bot_processing",
                vault_id
            )));
        }

        let collateral_price_usd = s
            .get_collateral_price_decimal(&vault.collateral_type)
            .map(|p| UsdIcp::from(p))
            .ok_or(ProtocolError::GenericError(
                "No price available".to_string(),
            ))?;
        let price_e8s = collateral_price_usd.to_e8s();
        // LIQ-0XX: matches the production `check_vaults` recommendation path
        // (dust-vault full-close, recovery/partial cap, min floor, LIQ-003
        // round-up, native-XRP full-debt) so this dev/test notification is
        // never a stale zero for a dust vault.
        let optimal_liq = s.recommended_liquidation_amount_for(vault, collateral_price_usd);

        Ok(rumi_protocol_backend::LiquidatableVaultInfo {
            vault_id: vault.vault_id,
            collateral_type: vault.collateral_type,
            debt_amount: vault.borrowed_icusd_amount.to_u64(),
            collateral_amount: vault.collateral_amount,
            recommended_liquidation_amount: optimal_liq.to_u64(),
            collateral_price_e8s: price_e8s,
        })
    })?;

    // Send directly to the stability pool
    let result: Result<(), _> = ic_cdk::call(
        pool_canister,
        "notify_liquidatable_vaults",
        (vec![vault_info],),
    )
    .await;

    match result {
        Ok(()) => {
            log!(
                INFO,
                "[dev_test_pool_only_liquidation] Sent vault #{} to stability pool",
                vault_id
            );
            Ok(format!(
                "Vault #{} sent to stability pool for liquidation",
                vault_id
            ))
        }
        Err((code, msg)) => Err(ProtocolError::GenericError(format!(
            "Stability pool notification failed: {:?} {}",
            code, msg
        ))),
    }
}

/// Developer test: manually set the cached price for any collateral type.
/// Bypasses XRC — useful for testing liquidation flows with synthetic assets.
///
/// Compiled out of the mainnet wasm via `cfg(feature = "test_endpoints")` (AUTH-002).
#[cfg(feature = "test_endpoints")]
#[candid_method(update)]
#[update]
async fn dev_set_collateral_price(
    collateral_type: Principal,
    price_usd: f64,
) -> Result<String, ProtocolError> {
    validate_call().await?;
    let caller = ic_cdk::caller();
    let is_dev = read_state(|s| s.developer_principal == caller);
    if !is_dev {
        return Err(ProtocolError::GenericError("Developer only".to_string()));
    }

    let ts = ic_cdk::api::time();
    let old_price = mutate_state(|s| match s.collateral_configs.get_mut(&collateral_type) {
        Some(config) => {
            let old = config.last_price;
            config.last_price = Some(price_usd);
            config.last_price_timestamp = Some(ts);
            Ok(old)
        }
        None => Err(ProtocolError::GenericError(format!(
            "Collateral type {} not found in configs",
            collateral_type
        ))),
    })?;

    log!(
        INFO,
        "[dev_set_collateral_price] {} price set: {:?} → {}",
        collateral_type,
        old_price,
        price_usd
    );
    Ok(format!(
        "Price for {} set to ${:.6} (was {:?})",
        collateral_type, price_usd, old_price
    ))
}

#[candid_method(query)]
#[query]
fn get_bot_stats() -> BotStatsResponse {
    read_state(|s| BotStatsResponse {
        liquidation_bot_principal: s.liquidation_bot_principal,
        budget_total_e8s: s.bot_budget_total_e8s,
        budget_remaining_e8s: s.bot_budget_remaining_e8s,
        budget_start_timestamp: s.bot_budget_start_timestamp,
        total_debt_covered_e8s: s.bot_total_debt_covered_e8s,
    })
}

/// Vault IDs with an open `BotClaim` on the protocol side.
///
/// Used by the explorer to reconcile the liquidation_bot's
/// `get_stuck_liquidations` (a permanent history log) against the protocol's
/// live claim set. A record can be `TransferFailed`/`ConfirmFailed` in the
/// bot's log forever, but if the matching vault is no longer in `bot_claims`
/// (e.g. resolved by Wave-11 BOT-001 auto-cancel or proof-backed bot confirmation/cancellation),
/// the explorer should not flag it as awaiting admin action.
#[candid_method(query)]
#[query]
fn get_bot_claim_vault_ids() -> Vec<u64> {
    read_state(|s| s.bot_claims.keys().copied().collect())
}

fn reject_unproven_stuck_claim_resolution(
    vault_id: u64,
    apply_debt_reduction: bool,
) -> ProtocolError {
    let action = if apply_debt_reduction {
        "write down debt and collateral without an exact payment proof"
    } else {
        "unlock the vault and restore budget without an exact collateral-return proof"
    };
    ProtocolError::GenericError(format!(
        "Unsafe stuck-claim recovery disabled for vault #{}: cannot {}. Use bot_confirm_liquidation_with_proof with the exact ICRC-3 payment proof to settle, or bot_record_collateral_return_proof followed by bot_cancel_liquidation with the exact collateral-return proof to cancel.",
        vault_id, action
    ))
}

/// Compatibility endpoint retained for older clients. It cannot resolve a claim
/// because the legacy boolean does not prove either payment or collateral return.
#[candid_method(update)]
#[update]
fn admin_resolve_stuck_claim(
    vault_id: u64,
    apply_debt_reduction: bool,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_dev = read_state(|s| s.developer_principal == caller);
    if !is_dev {
        return Err(ProtocolError::GenericError(
            "Unauthorized: developer only".to_string(),
        ));
    }

    Err(reject_unproven_stuck_claim_resolution(
        vault_id,
        apply_debt_reduction,
    ))
}

// ---- Stable token repayment admin functions ----

/// Set the fee rate charged on ckUSDT/ckUSDC repayments (developer only)
/// Rate is a decimal: 0.0002 = 0.02%, max 0.05 = 5%
#[candid_method(update)]
#[update]
async fn set_ckstable_repay_fee(new_rate: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set ckstable repay fee".to_string(),
        ));
    }
    if new_rate < 0.0 || new_rate > 0.05 {
        return Err(ProtocolError::GenericError(
            "Fee rate must be between 0 and 0.05 (5%)".to_string(),
        ));
    }
    let rate = Ratio::from(
        rust_decimal::Decimal::try_from(new_rate)
            .map_err(|_| ProtocolError::GenericError("Invalid fee rate".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_ckstable_repay_fee(s, rate);
    });
    log!(
        INFO,
        "[set_ckstable_repay_fee] Fee rate set to: {}",
        new_rate
    );
    Ok(())
}

/// Get the current ckstable repayment fee rate
#[candid_method(query)]
#[query]
fn get_ckstable_repay_fee() -> f64 {
    read_state(|s| s.ckstable_repay_fee.to_f64())
}

/// Set the minimum icUSD amount for borrow/repay/redemption/liquidation operations (developer only).
/// Amount is in e8s. Must be > 0 and <= 10_000_000_000 (100 icUSD).
#[candid_method(update)]
#[update]
async fn set_min_icusd_amount(new_amount_e8s: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set min icUSD amount".to_string(),
        ));
    }
    if new_amount_e8s == 0 || new_amount_e8s > 10_000_000_000 {
        return Err(ProtocolError::GenericError(
            "Amount must be > 0 and <= 100 icUSD (10_000_000_000 e8s)".to_string(),
        ));
    }
    let amount = ICUSD::new(new_amount_e8s);
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_min_icusd_amount(s, amount);
    });
    log!(
        INFO,
        "[set_min_icusd_amount] Min icUSD amount set to: {} e8s",
        new_amount_e8s
    );
    Ok(())
}

/// Get the current minimum icUSD amount (in e8s)
#[candid_method(query)]
#[query]
fn get_min_icusd_amount() -> u64 {
    read_state(|s| s.min_icusd_amount.to_u64())
}

/// LIQ-0XX: set the global dust-liquidation threshold (developer only).
/// Amount is in e8s, <= 10_000_000_000 (100 icUSD). A vault whose debt is at
/// or below this threshold is always liquidated in full (never partially) —
/// see `State::effective_liquidation_amount`. `0` disables the dust-forces-
/// full-close rule and the dust-threshold extension to the LIQ-003 residual
/// round-up; the per-collateral `min_vault_debt` round-up still applies
/// regardless.
#[candid_method(update)]
#[update]
async fn set_dust_liquidation_threshold(new_amount_e8s: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set the dust liquidation threshold".to_string(),
        ));
    }
    if new_amount_e8s > rumi_protocol_backend::state::MAX_DUST_LIQUIDATION_THRESHOLD_E8S {
        return Err(ProtocolError::GenericError(
            "Amount must be <= 100 icUSD (10_000_000_000 e8s)".to_string(),
        ));
    }
    let amount = ICUSD::new(new_amount_e8s);
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_dust_liquidation_threshold(s, amount);
    });
    log!(
        INFO,
        "[set_dust_liquidation_threshold] Dust liquidation threshold set to: {} e8s",
        new_amount_e8s
    );
    Ok(())
}

/// Get the current dust-liquidation threshold (in e8s)
#[candid_method(query)]
#[query]
fn get_dust_liquidation_threshold() -> u64 {
    read_state(|s| s.dust_liquidation_threshold.to_u64())
}

/// Set the global cap on total icUSD that can be minted (developer only).
/// Amount is in e8s. e.g. 3_000_000_000_000 = 30,000 icUSD.
#[candid_method(update)]
#[update]
async fn set_global_icusd_mint_cap(amount_e8s: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set global icUSD mint cap".to_string(),
        ));
    }
    if amount_e8s == 0 {
        return Err(ProtocolError::GenericError(
            "Amount must be > 0".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_global_icusd_mint_cap(s, amount_e8s);
    });
    log!(
        INFO,
        "[set_global_icusd_mint_cap] Global icUSD mint cap set to: {} e8s ({} icUSD)",
        amount_e8s,
        amount_e8s as f64 / 1e8
    );
    Ok(())
}

/// Get the current global icUSD mint cap (in e8s). u64::MAX = uncapped.
#[candid_method(query)]
#[query]
fn get_global_icusd_mint_cap() -> u64 {
    read_state(|s| s.global_icusd_mint_cap)
}

/// Enable or disable a specific stable token for repayments/liquidations (developer only)
#[candid_method(update)]
#[update]
async fn set_stable_token_enabled(
    token_type: StableTokenType,
    enabled: bool,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can toggle stable token acceptance".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_stable_token_enabled(
            s,
            token_type.clone(),
            enabled,
        );
    });
    log!(
        INFO,
        "[set_stable_token_enabled] {:?} enabled: {}",
        token_type,
        enabled
    );
    Ok(())
}

/// Check if a stable token type is currently enabled
#[candid_method(query)]
#[query]
fn get_stable_token_enabled(token_type: StableTokenType) -> bool {
    read_state(|s| match token_type {
        StableTokenType::CKUSDT => s.ckusdt_enabled,
        StableTokenType::CKUSDC => s.ckusdc_enabled,
    })
}

/// Set the ckUSDT or ckUSDC ledger principal (developer only)
#[candid_method(update)]
#[update]
async fn set_stable_ledger_principal(
    token_type: StableTokenType,
    principal: Principal,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set stable ledger principals".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_stable_ledger_principal(
            s,
            token_type.clone(),
            principal,
        );
    });
    log!(
        INFO,
        "[set_stable_ledger_principal] {:?} set to {}",
        token_type,
        principal
    );
    Ok(())
}

/// Set the liquidation bonus multiplier (developer only)
/// Rate is a decimal: 1.1 = 110% (10% bonus), range 1.0–1.5
#[candid_method(update)]
#[update]
async fn set_liquidation_bonus(new_rate: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set liquidation bonus".to_string(),
        ));
    }
    if new_rate < 1.0 || new_rate > 1.5 {
        return Err(ProtocolError::GenericError(
            "Liquidation bonus must be between 1.0 and 1.5".to_string(),
        ));
    }
    let rate = Ratio::from(
        rust_decimal::Decimal::try_from(new_rate)
            .map_err(|_| ProtocolError::GenericError("Invalid rate".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_liquidation_bonus(s, rate);
    });
    log!(
        INFO,
        "[set_liquidation_bonus] Liquidation bonus set to: {}",
        new_rate
    );
    Ok(())
}

/// Get the current liquidation bonus multiplier
#[candid_method(query)]
#[query]
fn get_liquidation_bonus() -> f64 {
    read_state(|s| s.liquidation_bonus.to_f64())
}

/// Set the redemption priority tier for a collateral type (developer only).
/// Tier 1 = redeemed first, tier 3 = redeemed last.
#[candid_method(update)]
#[update]
fn set_redemption_tier(ledger_canister_id: Principal, tier: u8) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set redemption tier".to_string(),
        ));
    }
    if tier < 1 || tier > 3 {
        return Err(ProtocolError::GenericError(
            "Tier must be 1, 2, or 3".to_string(),
        ));
    }
    mutate_state(
        |s| match s.collateral_configs.get_mut(&ledger_canister_id) {
            Some(config) => {
                config.redemption_tier = tier;
                log!(
                    INFO,
                    "[set_redemption_tier] {} set to tier {}",
                    ledger_canister_id,
                    tier
                );
                Ok(())
            }
            None => Err(ProtocolError::GenericError(format!(
                "No collateral config for {}",
                ledger_canister_id
            ))),
        },
    )
}

/// Get the redemption priority tier for a collateral type.
#[candid_method(query)]
#[query]
fn get_redemption_tier(ledger_canister_id: Principal) -> Result<u8, ProtocolError> {
    read_state(|s| match s.collateral_configs.get(&ledger_canister_id) {
        Some(config) => Ok(config.redemption_tier),
        None => Err(ProtocolError::GenericError(format!(
            "No collateral config for {}",
            ledger_canister_id
        ))),
    })
}

/// Set the borrowing fee rate (developer only)
/// Rate is a decimal: 0.005 = 0.5%, range 0.0–0.10 (10%)
#[candid_method(update)]
#[update]
async fn set_borrowing_fee(new_rate: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set borrowing fee".to_string(),
        ));
    }
    if new_rate < 0.0 || new_rate > 0.10 {
        return Err(ProtocolError::GenericError(
            "Borrowing fee must be between 0 and 0.10 (10%)".to_string(),
        ));
    }
    let rate = Ratio::from(
        rust_decimal::Decimal::try_from(new_rate)
            .map_err(|_| ProtocolError::GenericError("Invalid rate".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_borrowing_fee(s, rate);
    });
    log!(
        INFO,
        "[set_borrowing_fee] Borrowing fee set to: {}",
        new_rate
    );
    Ok(())
}

/// Get the current borrowing fee rate
#[candid_method(query)]
#[query]
fn get_borrowing_fee() -> f64 {
    read_state(|s| s.fee.to_f64())
}

/// Set the redemption fee floor (developer only)
/// Rate is a decimal: 0.005 = 0.5%, range 0.0–0.10
#[candid_method(update)]
#[update]
async fn set_redemption_fee_floor(new_rate: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set redemption fee floor".to_string(),
        ));
    }
    if new_rate < 0.0 || new_rate > 0.10 {
        return Err(ProtocolError::GenericError(
            "Redemption fee floor must be between 0 and 0.10 (10%)".to_string(),
        ));
    }
    let rate = Ratio::from(
        rust_decimal::Decimal::try_from(new_rate)
            .map_err(|_| ProtocolError::GenericError("Invalid rate".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_redemption_fee_floor(s, rate);
    });
    log!(
        INFO,
        "[set_redemption_fee_floor] Redemption fee floor set to: {}",
        new_rate
    );
    Ok(())
}

/// Get the current redemption fee floor
#[candid_method(query)]
#[query]
fn get_redemption_fee_floor() -> f64 {
    read_state(|s| s.redemption_fee_floor.to_f64())
}

/// Set the redemption fee ceiling (developer only)
/// Rate is a decimal: 0.05 = 5%, range 0.0–0.50
#[candid_method(update)]
#[update]
async fn set_redemption_fee_ceiling(new_rate: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set redemption fee ceiling".to_string(),
        ));
    }
    if new_rate < 0.0 || new_rate > 0.50 {
        return Err(ProtocolError::GenericError(
            "Redemption fee ceiling must be between 0 and 0.50 (50%)".to_string(),
        ));
    }
    let rate = Ratio::from(
        rust_decimal::Decimal::try_from(new_rate)
            .map_err(|_| ProtocolError::GenericError("Invalid rate".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_redemption_fee_ceiling(s, rate);
    });
    log!(
        INFO,
        "[set_redemption_fee_ceiling] Redemption fee ceiling set to: {}",
        new_rate
    );
    Ok(())
}

/// Get the current redemption fee ceiling
#[candid_method(query)]
#[query]
fn get_redemption_fee_ceiling() -> f64 {
    read_state(|s| s.redemption_fee_ceiling.to_f64())
}

// ── Reserve redemption admin functions ──────────────────────────────

/// Enable or disable reserve redemptions (developer only)
#[candid_method(update)]
#[update]
async fn set_reserve_redemptions_enabled(enabled: bool) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can toggle reserve redemptions".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_reserve_redemptions_enabled(s, enabled);
    });
    log!(
        INFO,
        "[set_reserve_redemptions_enabled] Reserve redemptions enabled: {}",
        enabled
    );
    Ok(())
}

/// Get whether reserve redemptions are enabled
#[candid_method(query)]
#[query]
fn get_reserve_redemptions_enabled() -> bool {
    read_state(|s| s.reserve_redemptions_enabled)
}

// ── ICPswap routing kill switch (developer only) ────────────────────

/// Enable or disable ICPswap-backed swap routing. When disabled, the frontend
/// skips all ICPswap providers and falls back to Rumi AMM + 3pool only.
#[candid_method(update)]
#[update]
async fn set_icpswap_routing_enabled(enabled: bool) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can toggle ICPswap routing".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_icpswap_routing_enabled(s, enabled);
    });
    log!(
        INFO,
        "[set_icpswap_routing_enabled] ICPswap routing enabled: {}",
        enabled
    );
    Ok(())
}

/// Get whether ICPswap-backed swap routing is enabled.
#[candid_method(query)]
#[query]
fn get_icpswap_routing_enabled() -> bool {
    read_state(|s| s.icpswap_routing_enabled)
}

/// Set the flat fee for reserve redemptions (developer only)
/// Rate is a decimal: 0.003 = 0.3%, range 0.0–0.10
#[candid_method(update)]
#[update]
async fn set_reserve_redemption_fee(new_rate: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set reserve redemption fee".to_string(),
        ));
    }
    if new_rate < 0.0 || new_rate > 0.10 {
        return Err(ProtocolError::GenericError(
            "Reserve redemption fee must be between 0 and 0.10 (10%)".to_string(),
        ));
    }
    let rate = Ratio::from(
        rust_decimal::Decimal::try_from(new_rate)
            .map_err(|_| ProtocolError::GenericError("Invalid rate".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_reserve_redemption_fee(s, rate);
    });
    log!(
        INFO,
        "[set_reserve_redemption_fee] Reserve redemption fee set to: {}",
        new_rate
    );
    Ok(())
}

/// Get the current reserve redemption fee
#[candid_method(query)]
#[query]
fn get_reserve_redemption_fee() -> f64 {
    read_state(|s| s.reserve_redemption_fee.to_f64())
}

// ── Admin safety functions (controller-only) ──────────────────────────────────

fn require_controller() -> Result<(), ProtocolError> {
    controller_authorization(ic_cdk::api::is_controller(&ic_cdk::caller()))
}

/// Manually enter Recovery mode. Automatic mode transitions are suppressed
/// until `exit_recovery_mode` is called.
#[candid_method(update)]
#[update]
fn enter_recovery_mode() -> Result<(), ProtocolError> {
    require_controller()?;
    mutate_state(|s| {
        s.enter_manual_recovery_mode();
        log!(
            INFO,
            "[admin] requested Recovery mode (manual override active; deficit ReadOnly hold preserved if set)"
        );
    });
    Ok(())
}

/// Exit Recovery mode and re-enable automatic mode transitions based on
/// collateral ratio.
#[candid_method(update)]
#[update]
fn exit_recovery_mode() -> Result<(), ProtocolError> {
    require_controller()?;
    mutate_state(|s| {
        rumi_protocol_backend::event::record_deficit_readonly_latch_cleared(s);
        log!(
            INFO,
            "[admin] exited Recovery mode, cleared any deficit ReadOnly cause, and restored automatic mode management"
        );
    });
    Ok(())
}

/// Emergency kill switch — halts ALL state-changing operations.
/// Supersedes mode; even Recovery and GeneralAvailability are irrelevant while frozen.
#[candid_method(update)]
#[update]
fn freeze_protocol() -> Result<(), ProtocolError> {
    require_controller()?;
    mutate_state(|s| {
        s.frozen = true;
        log!(INFO, "[admin] protocol FROZEN — all operations suspended");
    });
    Ok(())
}

/// Lift the freeze. Operations resume under whatever mode is currently active.
#[candid_method(update)]
#[update]
fn unfreeze_protocol() -> Result<(), ProtocolError> {
    require_controller()?;
    mutate_state(|s| {
        s.frozen = false;
        log!(INFO, "[admin] protocol UNFROZEN — operations resumed");
    });
    Ok(())
}

/// Wave-5 LIQ-007: toggle the liquidation kill switch. When true, all
/// liquidation endpoints reject with TemporarilyUnavailable. Independent of
/// `frozen` (which halts everything) and `Mode::ReadOnly` (which auto-latches
/// on TCR < 100% but lets liquidations through). Use during a confirmed oracle
/// outage where liquidating against the cached price would be unsafe.
#[candid_method(update)]
#[update]
fn set_liquidation_frozen(frozen: bool) -> Result<(), ProtocolError> {
    require_controller()?;
    mutate_state(|s| {
        s.liquidation_frozen = frozen;
        log!(INFO, "[admin] liquidation_frozen set to {}", frozen);
    });
    Ok(())
}

/// Wave-5 LIQ-007: read the liquidation kill switch state.
#[candid_method(query)]
#[query]
fn get_liquidation_frozen() -> bool {
    read_state(|s| s.liquidation_frozen)
}

/// Wave-8c LIQ-004: toggle the SP-writedown kill switch. When true, both
/// `stability_pool_liquidate_debt_burned` and
/// `stability_pool_liquidate_with_reserves` reject with
/// TemporarilyUnavailable. Independent of `frozen` (global emergency stop)
/// and `liquidation_frozen` (Wave-5 blanket liquidation halt). Use during a
/// confirmed SP compromise or drift event so user-initiated liquidations
/// stay open.
#[candid_method(update)]
#[update]
fn set_sp_writedown_disabled(disabled: bool) -> Result<(), ProtocolError> {
    require_controller()?;
    mutate_state(|s| {
        s.sp_writedown_disabled = disabled;
        log!(INFO, "[admin] sp_writedown_disabled set to {}", disabled);
    });
    Ok(())
}

/// Wave-8c LIQ-004: read the SP-writedown kill switch state.
#[candid_method(query)]
#[query]
fn get_sp_writedown_disabled() -> bool {
    read_state(|s| s.sp_writedown_disabled)
}

/// Wave-8d LIQ-004: snapshot of the consumed-writedown-proof set, used by
/// ops monitoring (cross-check on-chain reserves vs sum of writedowns) and
/// by the PocketIC fence for the Phase-2 wave. Returned as a Vec rather
/// than a Set so it round-trips cleanly through Candid.
#[candid_method(query)]
#[query]
fn get_consumed_writedown_proofs() -> Vec<(rumi_protocol_backend::icrc3_proof::LegacySpProofLedger, u64)>
{
    use rumi_protocol_backend::icrc3_proof::{LegacySpProofLedger as Legacy, SpProofLedger};
    read_state(|s| s.consumed_writedown_proofs.iter().filter_map(|(kind, block)| {
        let legacy = match kind {
            SpProofLedger::IcusdBurn => Legacy::IcusdBurn,
            SpProofLedger::ThreePoolTransfer => Legacy::ThreePoolTransfer,
            SpProofLedger::ThreePoolTransferDefault => return None,
        };
        Some((legacy, *block))
    }).collect())
}

/// Wave-8b LIQ-002: tune the liquidation-ordering tolerance band. The band is
/// expressed in absolute CR units (e.g., 0.01 = 1% CR = 100 bps). Liquidator
/// endpoints accept a vault only if its CR is within `tolerance` of the
/// lowest-CR vault. Widening to 1.0 effectively disables the gate (all
/// indexed vaults are in band); shrinking to 0 forces strict worst-first
/// ordering. Default is `DEFAULT_LIQUIDATION_ORDERING_TOLERANCE` (1%).
#[candid_method(update)]
#[update]
fn set_liquidation_ordering_tolerance(tolerance_e4: u64) -> Result<(), ProtocolError> {
    require_controller()?;
    // Argument is in basis points (10_000 = 1.0 = 100%). Convert to Decimal
    // by dividing by 10_000. This keeps the wire format integer-only and
    // matches `cr_index_key`'s scaling.
    let tolerance = Ratio::from(Decimal::from(tolerance_e4) / Decimal::from(10_000u64));
    mutate_state(|s| {
        s.set_liquidation_ordering_tolerance(tolerance);
        log!(
            INFO,
            "[admin] liquidation_ordering_tolerance set to {} bps ({})",
            tolerance_e4,
            tolerance.to_f64()
        );
    });
    Ok(())
}

/// Wave-8b LIQ-002: read the current liquidation-ordering tolerance band, in
/// basis points (e.g., 100 = 1% CR = the default).
#[candid_method(query)]
#[query]
fn get_liquidation_ordering_tolerance_bps() -> u64 {
    read_state(|s| {
        (s.liquidation_ordering_tolerance.0 * Decimal::from(10_000u64))
            .to_u64()
            .unwrap_or(0)
    })
}

// ── End admin safety functions ────────────────────────────────────────────────

/// Redeem icUSD for ckStable tokens from reserves. Requests requiring vault
/// spillover are held before the icUSD pull until receipt recovery is supported.
#[candid_method(update)]
#[update]
async fn redeem_reserves(
    amount: u64,
    preferred_token: Option<Principal>,
) -> Result<ReserveRedemptionResult, ProtocolError> {
    validate_call().await?;
    // Wave-9 RED-003: reserve redemption walks the same vault cr-index as
    // redeem_collateral on its spillover branch, so the same ReadOnly gate
    // applies. See main.rs::redeem_collateral for the rationale.
    validate_mode()?;
    rumi_protocol_backend::vault::redeem_reserves(amount, preferred_token).await
}

/// Query available reserve balances
#[candid_method(query)]
#[query]
fn get_reserve_balances() -> Vec<ReserveBalance> {
    // Note: This returns cached/approximate balances.
    // Actual balances require async inter-canister calls via the update version.
    // For now we return the configured ledgers; actual balances fetched by frontend directly.
    let mut balances = Vec::new();
    read_state(|s| {
        if let Some(ledger) = s.ckusdt_ledger_principal {
            balances.push(ReserveBalance {
                ledger,
                balance: 0, // frontend queries ledger directly for live balance
                symbol: "ckUSDT".to_string(),
            });
        }
        if let Some(ledger) = s.ckusdc_ledger_principal {
            balances.push(ReserveBalance {
                ledger,
                balance: 0,
                symbol: "ckUSDC".to_string(),
            });
        }
    });
    balances
}

/// Return the caller's retained reserve-redemption settlement status.
/// Raw ledger tuples and operation nonces remain private to backend state.
#[candid_method(query)]
#[query]
fn get_reserve_redemption_status() -> Option<ReserveRedemptionStatus> {
    reserve_redemption_status_for(ic_cdk::api::caller())
}

/// Controller-only view for release preflight and bounded recovery operations.
#[candid_method(query)]
#[query]
fn admin_get_reserve_redemption_status() -> Result<ReserveRedemptionAdminStatus, ProtocolError> {
    require_controller()?;
    Ok(read_state(reserve_redemption_admin_status_in))
}

/// Retry a refund only after a typed no-effect result, or verify a caller-
/// supplied block against the exact journaled leg and continue the saga.
/// Recovery uses pinned ledger tuples and does not need a fresh oracle price.
#[candid_method(update)]
#[update]
async fn reconcile_reserve_redemption(candidate_block_index: Option<u64>) -> Result<(), ProtocolError> {
    validate_authenticated_not_frozen()?;
    rumi_protocol_backend::vault::reconcile_reserve_redemption(candidate_block_index).await
}

/// Controller-only recovery for one exact retained operation. The protocol
/// freeze remains authoritative; ledger destinations and amounts come only
/// from the persisted journal.
#[candid_method(update)]
#[update]
async fn admin_reconcile_reserve_redemption(
    operation_id: u128,
    candidate_block_index: Option<u64>,
) -> Result<(), ProtocolError> {
    require_controller()?;
    validate_not_frozen()?;
    rumi_protocol_backend::vault::admin_reconcile_reserve_redemption(
        operation_id,
        candidate_block_index,
    )
    .await
}

/// Admin: mint icUSD to a recipient (developer only).
/// Used for refunding stuck icUSD from failed operations.
/// Capped at 1,500 icUSD per call with a 72-hour cooldown between mints.
/// Every use is recorded as an on-chain event with a stated reason.
#[candid_method(update)]
#[update]
async fn admin_mint_icusd(
    amount_e8s: u64,
    to: Principal,
    reason: String,
) -> Result<u64, ProtocolError> {
    const ADMIN_MINT_CAP_E8S: u64 = 150_000_000_000; // 1,500 icUSD
    const ADMIN_MINT_COOLDOWN_NS: u64 = 72 * 3600 * 1_000_000_000; // 72 hours

    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can call admin_mint_icusd".to_string(),
        ));
    }
    if amount_e8s == 0 {
        return Err(ProtocolError::GenericError(
            "Amount must be > 0".to_string(),
        ));
    }
    if amount_e8s > ADMIN_MINT_CAP_E8S {
        return Err(ProtocolError::GenericError(format!(
            "Amount exceeds admin mint cap of {} e8s (1,500 icUSD)",
            ADMIN_MINT_CAP_E8S
        )));
    }

    // Enforce 72-hour cooldown
    let last_mint_time = read_state(|s| s.last_admin_mint_time);
    let now = ic_cdk::api::time();
    if last_mint_time > 0 && now.saturating_sub(last_mint_time) < ADMIN_MINT_COOLDOWN_NS {
        let remaining_ns = ADMIN_MINT_COOLDOWN_NS - (now - last_mint_time);
        let remaining_hours = remaining_ns / (3600 * 1_000_000_000);
        return Err(ProtocolError::GenericError(format!(
            "Admin mint cooldown active. ~{} hours remaining.",
            remaining_hours
        )));
    }

    let amount = rumi_protocol_backend::numeric::ICUSD::from(amount_e8s);
    let block_index = rumi_protocol_backend::management::mint_icusd(amount, to)
        .await
        .map_err(|e| ProtocolError::GenericError(format!("Mint failed: {:?}", e)))?;

    // Update cooldown timestamp
    mutate_state(|s| {
        s.last_admin_mint_time = now;
    });

    // Record on-chain event for transparency
    rumi_protocol_backend::event::record_admin_mint(amount, to, reason.clone(), block_index);

    log!(
        INFO,
        "[admin_mint_icusd] Minted {} e8s icUSD to {} (block {}). Reason: {}",
        amount_e8s,
        to,
        block_index,
        reason
    );
    Ok(block_index)
}

/// Set the recovery CR multiplier (developer only).
/// recovery_cr = borrow_threshold × multiplier.
/// Example: multiplier = 1.0333, borrow_threshold = 1.50 → recovery_cr = 1.55.
#[candid_method(update)]
#[update]
async fn set_recovery_cr_multiplier(new_multiplier: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set recovery CR multiplier".to_string(),
        ));
    }
    if new_multiplier < 1.001 || new_multiplier > 1.5 {
        return Err(ProtocolError::GenericError(
            "Recovery CR multiplier must be between 1.001 (0.1% buffer) and 1.5 (50% buffer)"
                .to_string(),
        ));
    }
    let multiplier = Ratio::from(
        rust_decimal::Decimal::try_from(new_multiplier)
            .map_err(|_| ProtocolError::GenericError("Invalid multiplier value".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_recovery_cr_multiplier(s, multiplier);
    });
    log!(
        INFO,
        "[set_recovery_cr_multiplier] Multiplier set to: {} ({}% buffer)",
        new_multiplier,
        (new_multiplier - 1.0) * 100.0
    );
    Ok(())
}

/// Get the current recovery CR multiplier
#[candid_method(query)]
#[query]
fn get_recovery_cr_multiplier() -> f64 {
    read_state(|s| s.recovery_cr_multiplier.to_f64())
}

/// Set the global liquidation protocol share (fraction of liquidator's bonus profit).
/// Default: 0.03 (3%). Range: 0.0–1.0.
#[candid_method(update)]
#[update]
async fn set_liquidation_protocol_share(new_share: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set liquidation protocol share".to_string(),
        ));
    }
    if !(0.0..=1.0).contains(&new_share) {
        return Err(ProtocolError::GenericError(
            "Liquidation protocol share must be between 0.0 and 1.0".to_string(),
        ));
    }
    let share = Ratio::from(
        rust_decimal::Decimal::try_from(new_share)
            .map_err(|_| ProtocolError::GenericError("Invalid share value".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_liquidation_protocol_share(s, share);
    });
    log!(
        INFO,
        "[set_liquidation_protocol_share] Share set to: {} ({}%)",
        new_share,
        new_share * 100.0
    );
    Ok(())
}

/// Get the global liquidation protocol share.
#[candid_method(query)]
#[query]
fn get_liquidation_protocol_share() -> f64 {
    read_state(|s| s.liquidation_protocol_share.to_f64())
}

/// Wave-8e LIQ-005: tune the per-fee fraction routed to deficit repayment.
/// Default 0.5; bounded [0.0, 1.0]. 0.0 disables repayment; 1.0 routes the
/// entire fee until the deficit is cleared.
#[candid_method(update)]
#[update]
async fn set_deficit_repayment_fraction(new_fraction: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set deficit repayment fraction".to_string(),
        ));
    }
    if !new_fraction.is_finite() || !(0.0..=1.0).contains(&new_fraction) {
        return Err(ProtocolError::GenericError(format!(
            "deficit_repayment_fraction must be in [0.0, 1.0]; got {}",
            new_fraction
        )));
    }
    let fraction = Ratio::from(
        rust_decimal::Decimal::try_from(new_fraction)
            .map_err(|_| ProtocolError::GenericError("Invalid fraction value".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_deficit_repayment_fraction(s, fraction);
    });
    log!(
        INFO,
        "[set_deficit_repayment_fraction] Fraction set to: {} ({}%)",
        new_fraction,
        new_fraction * 100.0
    );
    Ok(())
}

/// Wave-8e LIQ-005: set the deficit-driven ReadOnly auto-latch threshold (e8s).
/// 0 disables the latch. Operator should leave at 0 for the first 24-48h
/// post-deploy and set after observing baseline deficit accrual.
#[candid_method(update)]
#[update]
async fn set_deficit_readonly_threshold_e8s(new_threshold: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set deficit ReadOnly threshold".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_deficit_readonly_threshold_e8s(s, new_threshold);
    });
    log!(
        INFO,
        "[set_deficit_readonly_threshold_e8s] Threshold set to: {} e8s ({})",
        new_threshold,
        if new_threshold == 0 {
            "latch disabled"
        } else {
            "latch armed"
        }
    );
    Ok(())
}

/// Wave-10 LIQ-008: tune the rolling-window length for the mass-liquidation
/// circuit breaker, in nanoseconds. 0 disables the breaker entirely (no
/// recording, no tripping). Admin-only.
#[candid_method(update)]
#[update]
async fn set_breaker_window_ns(new_window_ns: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set breaker window".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_breaker_window_ns(s, new_window_ns);
    });
    log!(
        INFO,
        "[set_breaker_window_ns] Window set to: {} ns ({})",
        new_window_ns,
        if new_window_ns == 0 {
            "breaker disabled"
        } else {
            "breaker armed"
        }
    );
    Ok(())
}

/// Wave-10 LIQ-008: tune the cumulative-debt ceiling for the mass-liquidation
/// circuit breaker, in icUSD e8s. 0 disables tripping (operator should leave
/// at 0 for the first 24-48h post-deploy, then set after observing baseline
/// `windowed_liquidation_total_e8s`). Admin-only.
#[candid_method(update)]
#[update]
async fn set_breaker_window_debt_ceiling_e8s(new_ceiling: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set breaker debt ceiling".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_breaker_window_debt_ceiling_e8s(s, new_ceiling);
    });
    log!(
        INFO,
        "[set_breaker_window_debt_ceiling_e8s] Ceiling set to: {} e8s ({})",
        new_ceiling,
        if new_ceiling == 0 {
            "breaker disabled"
        } else {
            "breaker armed"
        }
    );
    Ok(())
}

/// Wave-9c DOS-005: tune the alert-band width (in bps) used by
/// `check_vaults` to bound the sorted-troves walk on band-only ticks.
/// Default 1000 bps (10% headroom above the worst per-collateral
/// `min_liquidation_ratio`). 0 disables the band (only vaults strictly
/// below the worst floor are visited). Wider values trade cycle savings
/// for safety margin against cross-collateral CR-key drift.
#[candid_method(update)]
#[update]
async fn set_check_vaults_alert_band_bps(new_band_bps: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set check_vaults alert band".to_string(),
        ));
    }
    mutate_state(|s| s.set_check_vaults_alert_band_bps(new_band_bps));
    log!(
        INFO,
        "[set_check_vaults_alert_band_bps] Alert band set to: {} bps ({:.2}% headroom)",
        new_band_bps,
        (new_band_bps as f64) / 100.0
    );
    Ok(())
}

/// Wave-14a CDP-14: tune the XRC source-count floor. Default is 3 (set
/// via `xrc::MIN_XRC_SOURCES`); 0 disables the gate entirely. Used by ops
/// to slacken the requirement if XRC's aggregation degrades industry-
/// wide, or to tighten it when more depth is available.
#[candid_method(update)]
#[update]
async fn set_min_xrc_sources_used(value: u32) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set the XRC source-count floor".to_string(),
        ));
    }
    mutate_state(|s| s.min_xrc_sources_used = value);
    log!(
        INFO,
        "[set_min_xrc_sources_used] XRC source-count floor set to: {} ({})",
        value,
        if value == 0 {
            "gate disabled"
        } else {
            "gate active"
        }
    );
    Ok(())
}

/// Wave-14b CDP-12 follow-up: tune the Timer A (XRC fetch) interval in
/// seconds. Default 300. Re-registers the timer in place; no upgrade
/// required for the change to take effect.
///
/// Trade-offs: lowering this means more XRC calls per minute (~1B cycles
/// each for the ICP/USD pair). Most callers hit the cached price via the
/// PRICE_FRESHNESS_THRESHOLD_NANOS gate anyway, so the timer is mainly a
/// defense-in-depth refresh; 60s would 5x XRC cycle cost. Raising means
/// staler cached prices, which the staleness gate (10 min hard) and the
/// CDP-01 consecutive-failure breaker still bound.
#[candid_method(update)]
#[update]
async fn set_xrc_fetch_interval_secs(secs: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set the XRC fetch interval".to_string(),
        ));
    }
    if secs == 0 {
        return Err(ProtocolError::GenericError(
            "XRC fetch interval must be > 0 (a 0s timer would saturate the canister)".to_string(),
        ));
    }
    mutate_state(|s| s.xrc_fetch_interval_secs = secs);
    register_xrc_fetch_timer();
    log!(
        INFO,
        "[set_xrc_fetch_interval_secs] Timer A interval set to {}s",
        secs
    );
    Ok(())
}

/// Wave-14b CDP-12 follow-up: tune the Timer B (interest accrual +
/// treasury drains) interval in seconds. Default 300. Re-registers in
/// place.
///
/// Trade-offs: cheap in cycles (pure in-memory work + 3 short ICRC calls).
/// Lowering tightens interest precision and treasury drain cadence at
/// negligible cost. Raising makes interest accrual lumpier but doesn't
/// break anything.
#[candid_method(update)]
#[update]
async fn set_interest_treasury_tick_interval_secs(secs: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set the interest/treasury tick interval".to_string(),
        ));
    }
    if secs == 0 {
        return Err(ProtocolError::GenericError(
            "Interest/treasury tick interval must be > 0".to_string(),
        ));
    }
    mutate_state(|s| s.interest_treasury_tick_interval_secs = secs);
    register_interest_treasury_timer();
    log!(
        INFO,
        "[set_interest_treasury_tick_interval_secs] Timer B interval set to {}s",
        secs
    );
    Ok(())
}

/// Wave-14b CDP-12 follow-up: tune the Timer C (vault health sweep +
/// aggregate snapshot refresh) interval in seconds. Default 600.
/// Re-registers in place.
///
/// Trade-offs: this is the liquidation-latency knob. Lowering means
/// liquidations dispatch faster (bot/SP get notified within seconds of
/// a vault becoming unhealthy) at the cost of running the Wave-9c
/// sharded `check_vaults` walk more often. Raising slows liquidation
/// response but is still bounded by the 10-minute oracle staleness gate.
#[candid_method(update)]
#[update]
async fn set_vault_check_tick_interval_secs(secs: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set the vault check tick interval".to_string(),
        ));
    }
    if secs == 0 {
        return Err(ProtocolError::GenericError(
            "Vault check tick interval must be > 0".to_string(),
        ));
    }
    mutate_state(|s| s.vault_check_tick_interval_secs = secs);
    register_vault_check_timer();
    log!(
        INFO,
        "[set_vault_check_tick_interval_secs] Timer C interval set to {}s",
        secs
    );
    Ok(())
}

/// 2026-07-03 cycle-burn optimization: tune the background XRC price-refresh
/// cadence (seconds) for a SINGLE non-ICP collateral. Default (unset) is 300s.
/// Re-registers that collateral's price timer in place; no upgrade required.
///
/// Trade-off: this timer is a background refresh feeding query displays and the
/// liquidation sweep's cached-price read. User mint/withdraw/borrow always force
/// an on-demand XRC fetch when the cache is older than
/// `PRICE_FRESHNESS_THRESHOLD_NANOS` (60s), so RAISING this never affects
/// user-operation pricing. It DOES mean the liquidation sweep for this
/// collateral may act on a price up to `secs` old, so keep debt-bearing,
/// volatile collateral tight (300-900s) and only stretch idle / low-debt
/// collateral. The 10-minute hard oracle-staleness ceiling
/// (`ensure_fresh_price_for`) still fail-closes user ops regardless.
///
/// ICP is rejected: it is driven by its own Timer A, tuned via
/// `set_xrc_fetch_interval_secs`, not the per-collateral price timer.
#[candid_method(update)]
#[update]
async fn set_collateral_price_fetch_interval_secs(
    collateral: Principal,
    secs: u64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set a collateral price fetch interval".to_string(),
        ));
    }
    // Floor at 60s: a sub-minute background refresh defeats the 60s freshness
    // cache and re-burns XRC cycles, and a 0 would busy-loop the timer.
    if secs < 60 {
        return Err(ProtocolError::GenericError(
            "Collateral price fetch interval must be >= 60s".to_string(),
        ));
    }
    // ICP has its own Timer A; it is excluded from the per-collateral price
    // timers in `setup_timers`, so keying it here would have no effect (and
    // implies the caller wants `set_xrc_fetch_interval_secs`).
    let icp = read_state(|s| s.icp_collateral_type());
    if collateral == icp {
        return Err(ProtocolError::GenericError(
            "ICP price cadence is tuned via set_xrc_fetch_interval_secs, not this endpoint"
                .to_string(),
        ));
    }
    // Require a configured collateral so we never register a dangling timer for
    // a principal that has no price source.
    let known = read_state(|s| s.collateral_configs.contains_key(&collateral));
    if !known {
        return Err(ProtocolError::GenericError(format!(
            "Unknown collateral {}",
            collateral
        )));
    }
    mutate_state(|s| {
        s.collateral_price_fetch_interval_secs
            .insert(collateral, secs);
    });
    rumi_protocol_backend::xrc::register_collateral_price_timer(collateral);
    log!(
        INFO,
        "[set_collateral_price_fetch_interval_secs] {} price fetch cadence set to {}s",
        collateral,
        secs
    );
    Ok(())
}

/// 2026-07-03: observability for the per-collateral price-fetch cadence. Returns
/// the EFFECTIVE interval (seconds) for every configured collateral — the
/// per-collateral override where set, else the 300s default. ICP is included for
/// completeness but its background refresh is actually driven by Timer A
/// (`xrc_fetch_interval_secs`), not the per-collateral timer.
#[candid_method(query)]
#[query]
fn get_collateral_price_fetch_intervals() -> Vec<(Principal, u64)> {
    read_state(|s| {
        s.collateral_configs
            .keys()
            .map(|ct| {
                (
                    *ct,
                    rumi_protocol_backend::xrc::effective_collateral_price_fetch_secs(s, ct),
                )
            })
            .collect()
    })
}

/// Phase 1b Task 15: tune the Timer D (Monad outbound settlement fan-out)
/// interval in seconds. Default 300. Re-registers in place.
///
/// Rejects `secs == 0` (belt-and-suspenders with the hard floor in
/// `register_settlement_timer`, which would coerce a 0 to 30 anyway). Lowering
/// makes mint/withdrawal settlement land faster (one op per chain per tick) at
/// the cost of more frequent EVM RPC polling; raising slows settlement
/// throughput. The per-chain re-entrancy guard means a tick that out-runs the
/// interval is simply skipped, so a low interval never stacks concurrent runs.
#[candid_method(update)]
#[update]
async fn set_settlement_tick_interval_secs(secs: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set the settlement tick interval".to_string(),
        ));
    }
    if secs == 0 {
        return Err(ProtocolError::GenericError(
            "Settlement tick interval must be > 0".to_string(),
        ));
    }
    mutate_state(|s| s.settlement_tick_interval_secs = secs);
    register_settlement_timer();
    log!(
        INFO,
        "[set_settlement_tick_interval_secs] Timer D interval set to {}s",
        secs
    );
    Ok(())
}

/// Task 12: tune the foreign-chain interest-harvest interval (seconds). Default
/// ~1 year (effectively OFF). Re-registers the timer in place. Rejects `secs ==
/// 0` (the register fn also floors a 0 to the 1-year default). Developer-gated.
#[candid_method(update)]
#[update]
async fn set_chain_interest_tick_interval_secs(secs: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set the chain interest tick interval".to_string(),
        ));
    }
    if secs == 0 {
        return Err(ProtocolError::GenericError(
            "Chain interest tick interval must be > 0".to_string(),
        ));
    }
    mutate_state(|s| s.chain_interest_tick_interval_secs = secs);
    register_chain_interest_timer();
    log!(
        INFO,
        "[set_chain_interest_tick_interval_secs] interest harvest interval set to {}s",
        secs
    );
    Ok(())
}

/// Task 12: tune the interest-realization dust floor (e8s) — accrued interest
/// below this is not minted (its gas would dwarf the interest). Default 0.01
/// icUSD. Developer-gated.
#[candid_method(update)]
#[update]
async fn set_chain_interest_min_realize_e8s(e8s: u128) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set the chain interest dust floor".to_string(),
        ));
    }
    mutate_state(|s| s.chain_interest_min_realize_e8s = e8s);
    log!(
        INFO,
        "[set_chain_interest_min_realize_e8s] interest dust floor set to {} e8s",
        e8s
    );
    Ok(())
}

/// Whether stable state already contains any known-EVM setup or key-bound
/// artifact. Key rotation is an install-time operation, not a live rail
/// operation: even a Disabled/staged chain has contract and address assumptions
/// tied to the current threshold key.
fn evm_key_rail_has_setup(state: &State) -> bool {
    let known_evm = |chain| rumi_protocol_backend::chains::evm::evm_chain_config(chain).is_some();
    let mc = &state.multi_chain;
    mc.chain_configs.keys().copied().any(known_evm)
        || mc.chain_supplies.keys().copied().any(known_evm)
        || mc.settlement_queues.keys().copied().any(known_evm)
        || mc
            .chain_vaults
            .values()
            .any(|vault| vault.owner_evm.is_some() || known_evm(vault.collateral_chain))
        || mc.chain_contracts.keys().copied().any(known_evm)
        || mc.manual_prices.keys().any(|(chain, _)| known_evm(*chain))
        || mc.last_observed_block.keys().copied().any(known_evm)
        || mc.hot_wallet_balance_e18.keys().copied().any(known_evm)
        || mc.reorg_halted.keys().copied().any(known_evm)
        || mc.reorg_suspect_streak.keys().copied().any(known_evm)
        || !mc.evm_owner_nonces.is_empty()
        || mc
            .manual_price_set_at_ns
            .keys()
            .any(|(chain, _)| known_evm(*chain))
        || mc.reserve_backing_e8s.keys().copied().any(known_evm)
        || mc.reserve_usdc_native.keys().copied().any(known_evm)
        || mc.pending_chain_burn_e8s.keys().copied().any(known_evm)
        || mc
            .chain_liquidation_claims
            .values()
            .any(|claim| known_evm(claim.chain))
        || mc.chain_liquidation_configs.keys().copied().any(known_evm)
        || mc.chain_debt_configs.keys().copied().any(known_evm)
        || mc.chain_bad_debt_e8s.keys().copied().any(known_evm)
        || mc
            .settled_pending_burn_proofs
            .values()
            .any(|proof| known_evm(proof.chain_id))
        || mc
            .settled_reserve_burn_proofs
            .values()
            .any(|proof| known_evm(proof.chain_id))
        || mc
            .chain_bad_debt_circuit_threshold_e8s
            .keys()
            .copied()
            .any(known_evm)
        || mc
            .chain_bad_debt_circuit_tripped_at_ns
            .keys()
            .copied()
            .any(known_evm)
        || mc.awaiting_deposit_cursor.keys().copied().any(known_evm)
        || mc
            .hot_wallet_balance_refreshed_at_ns
            .keys()
            .copied()
            .any(known_evm)
        || state.evm_rpc_principal_override.is_some()
}

fn validate_ecdsa_key_change(
    name: &str,
    current_name: &str,
    rail_has_setup: bool,
) -> Result<bool, ProtocolError> {
    if name != "test_key_1" && name != "key_1" {
        return Err(ProtocolError::ChainAdmin(format!(
            "unsupported ecdsa key name '{name}' (expected test_key_1 or key_1)"
        )));
    }
    if name == current_name {
        return Ok(false);
    }
    if rail_has_setup {
        return Err(ProtocolError::ChainAdmin(
            "cannot change the chains ECDSA key after any EVM rail setup or key-bound state exists; set it on a truly fresh rail before registration, binding, derivation, proofs, settlement, or vault creation".to_string(),
        ));
    }
    Ok(true)
}

fn apply_fresh_ecdsa_key_change_in_state(
    state: &mut State,
    name: &str,
    has_known_cached_address: bool,
) -> Result<bool, ProtocolError> {
    let changed = validate_ecdsa_key_change(
        name,
        &state.chains_ecdsa_key_name,
        evm_key_rail_has_setup(state) || has_known_cached_address,
    )?;
    if !changed {
        return Ok(false);
    }
    state.chains_ecdsa_key_name = name.to_string();
    // Unknown-chain/orphan cache proofs are not authoritative setup, but clear
    // every entry defensively on the only allowed fresh change.
    state.multi_chain.hot_wallet_balance_e18.clear();
    state.multi_chain.hot_wallet_balance_refreshed_at_ns.clear();
    Ok(true)
}

/// Set the production tECDSA key name for the EVM chains rail (developer-gated).
/// Intended for a FRESH production canister: set `key_1` BEFORE registering any
/// chain, so all custody/settlement/treasury addresses derive from the
/// production threshold key. Rejected once any EVM setup or key-bound state
/// exists, even if a staged chain is still Disabled and has no vaults.
/// kvg63 staging keeps the default `test_key_1`.
#[candid_method(update)]
#[update]
fn set_chains_ecdsa_key_name(name: String) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let has_known_cached_address =
        rumi_protocol_backend::chains::evm::tecdsa::has_cached_address_for_known_evm_chain();
    let changed = mutate_state(|state| {
        apply_fresh_ecdsa_key_change_in_state(state, &name, has_known_cached_address)
    })?;
    if !changed {
        return Ok(());
    }
    // De-scaffold pass (2026-08-20): a successful key change invalidates the
    // settlement/interest-treasury/reserve address caches (chains/evm/tecdsa.rs).
    // They are keyed only by ChainId, not by the key name, so a warm entry
    // would otherwise keep returning an address derived from the OLD key.
    // Only reached on the success path: the fresh-rail guard above already
    // rejected a bad name or any known-EVM setup/key-bound state, so a
    // rejected call never clears anything.
    //
    // Security review follow-up (F8): clearing the caches here is defense in
    // depth, not the actual invariant. An async derive that started under
    // the OLD key and is still in flight (suspended at its management-canister
    // await) when this runs would otherwise resume and write a stale address
    // into the cache THIS CALL just cleared. `bump_ecdsa_key_generation()`
    // closes that gap: every `cached_*` fn in tecdsa.rs captures the
    // generation before it starts deriving and discards its result (rather
    // than caching or returning it) if the generation moved on while it was
    // suspended. See tecdsa.rs's "Key-generation guard" section for the full
    // interleaving walkthrough.
    rumi_protocol_backend::chains::evm::tecdsa::clear_address_caches();
    rumi_protocol_backend::chains::evm::tecdsa::bump_ecdsa_key_generation();
    log!(
        INFO,
        "[set_chains_ecdsa_key_name] fresh EVM rail tECDSA key set to {}; address caches and hot-wallet proofs cleared",
        name
    );
    Ok(())
}

/// The current chains EVM tECDSA key name (`test_key_1` | `key_1`). Public read
/// (non-sensitive config; the derived addresses are already public).
#[candid_method(query)]
#[query]
fn get_chains_ecdsa_key_name() -> String {
    read_state(|s| s.chains_ecdsa_key_name.clone())
}

/// Task 12: manually trigger one interest harvest for `chain` (developer-gated),
/// for testing/ops independent of the off-by-default timer. Resolves the
/// interest-treasury address + APR, enqueues an `InterestMint` for every
/// eligible vault, and returns the number enqueued. The settlement worker then
/// mints/confirms them on-chain.
#[candid_method(update)]
#[update]
async fn harvest_chain_interest(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    let now = ic_cdk::api::time();
    harvest_one_chain_interest(chain, now)
        .await
        .map_err(ProtocolError::ChainAdmin)
}

/// Task 12: derive the per-chain interest-treasury (revenue) address — the
/// tECDSA-derived EVM address that receives minted interest, distinct from the
/// settlement (minter) address. Developer-gated (derivation costs cycles + a
/// signing-subnet call). Used by ops + tests to learn where revenue accrues.
#[candid_method(update)]
#[update]
async fn get_chain_interest_treasury_address(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Result<String, ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    rumi_protocol_backend::chains::evm::tecdsa::cached_interest_treasury_address(chain)
        .await
        .map(|(_path, addr)| addr)
        .map_err(|e| ProtocolError::ChainAdmin(format!("derive: {e}")))
}

/// Increment 3: derive the per-chain liquidation-RESERVE address — the
/// tECDSA-derived EVM address bot-liquidation swaps settle USDC into (the PSM
/// sink). Developer-gated. The operator uses this to FIND + FUND the reserve
/// address and to verify books==custody before bridging (spec §4.8/§5.5).
#[candid_method(update)]
#[update]
async fn get_chain_reserve_address(
    chain: rumi_protocol_backend::chains::config::ChainId,
) -> Result<String, ProtocolError> {
    let caller = ic_cdk::caller();
    if read_state(|s| s.developer_principal != caller) {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    rumi_protocol_backend::chains::evm::tecdsa::cached_reserve_address(chain)
        .await
        .map(|(_path, addr)| addr)
        .map_err(|e| ProtocolError::ChainAdmin(format!("derive reserve: {e}")))
}

/// Phase 1b Task 15: tune the Monad inbound observer fan-out interval in
/// seconds. Default 300. Re-registers in place.
///
/// Rejects `secs == 0` (belt-and-suspenders with the hard floor in
/// `register_observer_timer`). Lowering tightens deposit-detection and
/// burn-observation latency at the cost of more frequent EVM RPC polling;
/// raising slows it. Same per-chain re-entrancy-guard skip behavior as the
/// settlement timer.
#[candid_method(update)]
#[update]
async fn set_observer_tick_interval_secs(secs: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set the observer tick interval".to_string(),
        ));
    }
    if secs == 0 {
        return Err(ProtocolError::GenericError(
            "Observer tick interval must be > 0".to_string(),
        ));
    }
    mutate_state(|s| s.observer_tick_interval_secs = secs);
    register_observer_timer();
    log!(
        INFO,
        "[set_observer_tick_interval_secs] Observer interval set to {}s",
        secs
    );
    Ok(())
}

// ─── Solana M1 read-seam endpoints (developer-gated) ─────────────────────────

/// M1 read-seam probe: derive and return the Solana settlement (mint-authority)
/// address. Developer-gated. Exercises threshold Ed25519 on devnet/staging.
#[candid_method(update)]
#[update]
async fn solana_settlement_address() -> Result<String, ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can derive the Solana settlement address".to_string(),
        ));
    }
    use rumi_protocol_backend::chains::solana::{config::SOLANA_CHAIN_ID, ted25519};
    let path = ted25519::settlement_derivation_path(SOLANA_CHAIN_ID);
    let (_pk, addr) = ted25519::derive_solana_address(path)
        .await
        .map_err(ProtocolError::GenericError)?;
    Ok(addr)
}

/// M1 read-seam probe: read a SOL balance (lamports) via the SOL RPC canister.
#[candid_method(update)]
#[update]
async fn solana_get_balance(pubkey: String) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can call solana_get_balance".to_string(),
        ));
    }
    use rumi_protocol_backend::chains::solana::{sol_rpc, ted25519};
    if !ted25519::is_valid_solana_address(&pubkey) {
        return Err(ProtocolError::GenericError(format!(
            "invalid Solana address: {pubkey}"
        )));
    }
    sol_rpc::get_balance(&pubkey)
        .await
        .map_err(ProtocolError::GenericError)
}

/// M1 read-seam probe: read the registered icUSD SPL mint's on-chain supply.
#[candid_method(update)]
#[update]
async fn solana_get_mint_supply() -> Result<u64, ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can call solana_get_mint_supply".to_string(),
        ));
    }
    use rumi_protocol_backend::chains::solana::{config::SOLANA_CHAIN_ID, sol_rpc};
    let mint = read_state(|s| s.multi_chain.chain_contracts.get(&SOLANA_CHAIN_ID).cloned())
        .ok_or_else(|| ProtocolError::GenericError("Solana icUSD mint not set".to_string()))?;
    sol_rpc::get_mint_supply(&mint)
        .await
        .map_err(ProtocolError::GenericError)
}

/// M2 sign-seam probe: build, threshold-Ed25519 sign, and return the legacy wire
/// bytes of a System Transfer from the Solana settlement address to `to` for
/// `lamports`. Developer-gated. Uses a dummy (all-zero) blockhash, so the bytes
/// are NOT broadcastable (sign-validity is what we prove here); the real broadcast
/// path fetches a fresh blockhash and calls `sol_rpc::send_transaction`. The
/// returned bytes are `[compact-u16 sig count][64-byte sig][serialized message]`.
#[candid_method(update)]
#[update]
async fn solana_sign_test_transfer(to: String, lamports: u64) -> Result<Vec<u8>, ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can call solana_sign_test_transfer".to_string(),
        ));
    }
    use rumi_protocol_backend::chains::solana::{config::SOLANA_CHAIN_ID, ted25519, tx};
    use solana_message::Hash;
    use solana_pubkey::Pubkey;

    // Decode the recipient once: this both validates (32-byte base58) and yields
    // the raw bytes. A non-32-byte or non-base58 `to` still returns the same
    // "invalid Solana address" rejection as the prior explicit validity check.
    let to_arr = ted25519::decode_solana_address(&to)
        .map_err(|_| ProtocolError::GenericError(format!("invalid Solana address: {to}")))?;
    let to_pk = Pubkey::new_from_array(to_arr);

    // Derive the settlement (mint-authority) signer address + its path.
    let from_path = ted25519::settlement_derivation_path(SOLANA_CHAIN_ID);
    let (from_pubkey, _from_addr) = ted25519::derive_solana_address(from_path.clone())
        .await
        .map_err(ProtocolError::GenericError)?;

    // Dummy blockhash: sign-validity does not depend on blockhash freshness.
    let blockhash = Hash::new_from_array([0u8; 32]);

    tx::sign_transfer(from_path, &from_pubkey, &to_pk, lamports, blockhash)
        .await
        .map_err(ProtocolError::GenericError)
}

/// M2 durable-nonce bootstrap: idempotently create + initialize the settlement
/// key's durable nonce account on Solana devnet. Developer-gated; the operator
/// runs this once per settlement key. If the nonce account already holds an
/// Initialized durable nonce, this is a no-op (returns Ok). Otherwise it obtains a
/// real recent blockhash, builds the 2-instruction create+initialize transaction,
/// multi-signs it (fee payer + new nonce account, both threshold-Ed25519), and
/// broadcasts it. Subsequent settlement transactions reference the durable nonce
/// so build->sign(slow)->broadcast stays valid across async gaps.
///
/// `blockhash` (playbook #4): `getLatestBlockhash` changes every slot, so the
/// DFINITY sol-rpc canister's multi-provider consensus almost never agrees on it
/// and chronically returns `#Inconsistent` - which the canister-side auto-fetch
/// rejects. So on real devnet/mainnet the operator obtains a fresh finalized
/// blockhash out-of-band (e.g. `solana blockhash`, or a single-provider
/// `getLatestBlockhash`) and passes it here as a 32-byte base58 string; it is fed
/// straight into the create-nonce tx, bypassing the broken consensus fetch. Pass it
/// promptly: blockhashes expire (~60s). The no-arg/`None` path auto-fetches and
/// only works where multi-provider consensus on `getLatestBlockhash` is possible
/// (the PocketIC mock / a consensus-capable environment).
#[candid_method(update)]
#[update]
async fn solana_bootstrap_nonce(blockhash: Option<String>) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can bootstrap the Solana nonce account".to_string(),
        ));
    }
    use rumi_protocol_backend::chains::solana::{config::SOLANA_CHAIN_ID, ted25519, tx};
    use solana_message::Hash;

    // Decode the operator-supplied blockhash if present. A Solana blockhash is a
    // 32-byte base58 value, so `decode_solana_address` is the right decoder; a
    // non-32-byte / non-base58 value is rejected with a clear error rather than
    // being fed into the transaction.
    let blockhash_override = match blockhash {
        Some(bh) => {
            let decoded = ted25519::decode_solana_address(&bh).map_err(|e| {
                ProtocolError::GenericError(format!(
                    "invalid blockhash (must be a 32-byte base58 value): {e}"
                ))
            })?;
            Some(Hash::new_from_array(decoded))
        }
        None => None,
    };

    tx::bootstrap_nonce_account(SOLANA_CHAIN_ID, blockhash_override)
        .await
        .map_err(ProtocolError::GenericError)
}

/// Developer-gated: set the SOL RPC canister principal override (mock/staging).
#[candid_method(update)]
#[update]
async fn set_sol_rpc_principal(p: Principal) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set the SOL RPC principal".to_string(),
        ));
    }
    mutate_state(|s| s.sol_rpc_principal_override = Some(p));
    Ok(())
}

/// Developer-gated (M2 Task 8): enable or disable the Solana observer +
/// settlement workers. While `false` (the default on every existing snapshot),
/// the chain-kind timer dispatch SKIPS the Solana `run_observer` /
/// `run_settlement` even when a Solana chain is registered, so Solana burns no
/// signing-subnet / SOL-RPC cycles until the operator flips this on. Monad chains
/// are unaffected (they always run). Takes effect on the NEXT timer tick (the
/// dispatcher reads the flag each tick); no upgrade or timer re-registration
/// needed.
#[candid_method(update)]
#[update]
async fn set_solana_workers_enabled(enabled: bool) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::ChainAdmin("not developer".into()));
    }
    mutate_state(|s| s.solana_workers_enabled = enabled);
    log!(
        INFO,
        "[set_solana_workers_enabled] Solana workers {}",
        if enabled { "ENABLED" } else { "disabled" }
    );
    Ok(())
}

/// Wave-9c DOS-005: tune the cadence of the safety-belt full sweep that
/// walks every vault in `vault_cr_index` regardless of CR band.
/// Default 12 (one full sweep per hour at the 5-minute XRC cadence).
/// 0 or 1 forces full sweep every tick (revert path that mirrors
/// pre-Wave-9c behavior).
#[candid_method(update)]
#[update]
async fn set_check_vaults_full_sweep_every_n_ticks(new_n: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set check_vaults full-sweep cadence".to_string(),
        ));
    }
    mutate_state(|s| s.set_check_vaults_full_sweep_every_n_ticks(new_n));
    log!(
        INFO,
        "[set_check_vaults_full_sweep_every_n_ticks] Cadence set to: {} ticks ({})",
        new_n,
        if new_n <= 1 {
            "full sweep every tick (Wave-9c effectively disabled)"
        } else {
            "Wave-9c band sharding active"
        }
    );
    Ok(())
}

/// Wave-10 LIQ-008: clear the breaker latch so `check_vaults` resumes
/// auto-publishing on the next tick. Admin-only. Emits `BreakerCleared`
/// with the windowed total at clear time so the audit trail captures
/// what state the operator was looking at when they decided to resume.
#[candid_method(update)]
#[update]
async fn clear_liquidation_breaker() -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can clear the liquidation breaker".to_string(),
        ));
    }
    let now = ic_cdk::api::time();
    let remaining = read_state(|s| s.windowed_liquidation_total(now));
    mutate_state(|s| {
        rumi_protocol_backend::event::record_breaker_cleared(s, remaining);
    });
    log!(
        INFO,
        "[clear_liquidation_breaker] Breaker cleared (windowed total at clear: {} e8s)",
        remaining
    );
    Ok(())
}

/// Set the share of interest revenue sent to the stability pool (0.0–1.0).
/// Remainder goes to protocol treasury. Default: 0.75 (75%).
#[candid_method(update)]
#[update]
async fn set_interest_pool_share(new_share: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set interest pool share".to_string(),
        ));
    }
    if !(0.0..=1.0).contains(&new_share) {
        return Err(ProtocolError::GenericError(
            "Interest pool share must be between 0.0 and 1.0".to_string(),
        ));
    }
    let share = Ratio::from(
        rust_decimal::Decimal::try_from(new_share)
            .map_err(|_| ProtocolError::GenericError("Invalid share value".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_interest_pool_share(s, share);
    });
    log!(
        INFO,
        "[set_interest_pool_share] Set to: {} ({}% to stability pool)",
        new_share,
        new_share * 100.0
    );
    Ok(())
}

/// Get the current interest pool share (fraction of interest going to stability pool).
#[candid_method(query)]
#[query]
fn get_interest_pool_share() -> f64 {
    read_state(|s| s.interest_pool_share.to_f64())
}

// ── Interest split (N-way) configuration ────────────────────────────────

/// Set the N-way interest revenue split. Each recipient is a (destination, bps) pair.
/// Destination: "stability_pool", "treasury", or "three_pool".
/// All bps must sum to exactly 10,000.
#[candid_method(update)]
#[update]
async fn set_interest_split(recipients: Vec<InterestSplitArg>) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set interest split".to_string(),
        ));
    }

    // Validate bps sum
    let total_bps: u64 = recipients.iter().map(|r| r.bps).sum();
    if total_bps != 10_000 {
        return Err(ProtocolError::GenericError(format!(
            "Interest split bps must sum to 10000, got {}",
            total_bps
        )));
    }

    // Validate no zero-bps entries and no duplicate destinations
    let mut seen = std::collections::HashSet::new();
    for r in &recipients {
        if r.bps == 0 {
            return Err(ProtocolError::GenericError(
                "Interest split entries must have bps > 0".to_string(),
            ));
        }
        if !seen.insert(r.destination.clone()) {
            return Err(ProtocolError::GenericError(format!(
                "Duplicate destination: {}",
                r.destination
            )));
        }
    }

    // Convert string destinations to enum
    let split: Vec<rumi_protocol_backend::state::InterestRecipient> = recipients
        .iter()
        .map(|r| {
            let dest = match r.destination.as_str() {
                "stability_pool" => {
                    rumi_protocol_backend::state::InterestDestination::StabilityPool
                }
                "treasury" => rumi_protocol_backend::state::InterestDestination::Treasury,
                "three_pool" => rumi_protocol_backend::state::InterestDestination::ThreePool,
                "amm1" => rumi_protocol_backend::state::InterestDestination::Amm1,
                _ => rumi_protocol_backend::state::InterestDestination::Treasury, // fallback
            };
            rumi_protocol_backend::state::InterestRecipient {
                destination: dest,
                bps: r.bps,
            }
        })
        .collect();

    // Validate destinations are known
    for r in &recipients {
        if !["stability_pool", "treasury", "three_pool", "amm1"].contains(&r.destination.as_str()) {
            return Err(ProtocolError::GenericError(format!(
                "Unknown destination: '{}'. Valid: stability_pool, treasury, three_pool, amm1",
                r.destination
            )));
        }
    }

    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_interest_split(s, split);
    });

    log!(INFO, "[set_interest_split] Updated: {:?}", recipients);
    Ok(())
}

/// Get the current interest split configuration.
#[candid_method(query)]
#[query]
fn get_interest_split() -> Vec<InterestSplitArg> {
    read_state(|s| {
        s.interest_split
            .iter()
            .map(|r| {
                let dest = match &r.destination {
                    rumi_protocol_backend::state::InterestDestination::StabilityPool => {
                        "stability_pool".to_string()
                    }
                    rumi_protocol_backend::state::InterestDestination::Treasury => {
                        "treasury".to_string()
                    }
                    rumi_protocol_backend::state::InterestDestination::ThreePool => {
                        "three_pool".to_string()
                    }
                    rumi_protocol_backend::state::InterestDestination::Amm1 => "amm1".to_string(),
                };
                InterestSplitArg {
                    destination: dest,
                    bps: r.bps,
                }
            })
            .collect()
    })
}

/// Set the interest flush threshold (developer only).
/// Interest is accumulated per collateral type and flushed to pools/treasury
/// when any bucket reaches this threshold. Default is 10_000_000 (0.1 icUSD).
#[candid_method(update)]
#[update]
async fn set_interest_flush_threshold(threshold_e8s: u64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set interest flush threshold".to_string(),
        ));
    }
    if threshold_e8s == 0 {
        return Err(ProtocolError::GenericError(
            "Threshold must be greater than 0".to_string(),
        ));
    }
    mutate_state(|s| {
        s.interest_flush_threshold_e8s = threshold_e8s;
    });
    log!(
        INFO,
        "[set_interest_flush_threshold] Set to {} e8s ({} icUSD)",
        threshold_e8s,
        threshold_e8s as f64 / 100_000_000.0
    );
    Ok(())
}

/// Set the 3pool canister principal for interest donations (developer only).
#[candid_method(update)]
#[update]
async fn set_three_pool_canister(canister_id: Principal) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set 3pool canister".to_string(),
        ));
    }
    let Some(_admission_guard) =
        rumi_protocol_backend::management::ThreeUsdReserveIngressAdmissionGuard::try_acquire()
    else {
        return Err(ProtocolError::AlreadyProcessing);
    };
    if read_state(|state| {
        rumi_protocol_backend::management::three_pool_canister_change_has_old_ledger_obligations(
            state,
            canister_id,
        )
    }) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "old 3pool ledger has unresolved reserve, ingress, or refund obligations".into(),
        ));
    }
    let is_collateral = read_state(|s| s.is_registered_collateral_ledger(canister_id));
    if is_collateral {
        return Err(ProtocolError::GenericError(
            "A registered collateral ledger cannot be configured as 3pool".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_three_pool_canister(s, canister_id);
    });
    log!(INFO, "[set_three_pool_canister] Set to: {}", canister_id);
    Ok(())
}

/// Get the configured 3pool canister principal.
#[candid_method(query)]
#[query]
fn get_three_pool_canister() -> Option<Principal> {
    read_state(|s| s.three_pool_canister)
}

/// Set the AMM1 canister principal for interest donations (developer only).
///
/// `distribute_interest` routes the `Amm1` arm of the N-way interest split to
/// this principal. Rejects `Principal::anonymous()` defensively so a misformed
/// admin call cannot leak interest mints to the anonymous principal.
#[candid_method(update)]
#[update]
async fn set_amm1_canister(canister: Principal) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set AMM1 canister".to_string(),
        ));
    }
    if canister == Principal::anonymous() {
        return Err(ProtocolError::GenericError(
            "AMM1 canister cannot be the anonymous principal".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_amm1_canister(s, canister);
    });
    log!(INFO, "[set_amm1_canister] Set to: {}", canister);
    Ok(())
}

/// Get the configured AMM1 canister principal.
#[candid_method(query)]
#[query]
fn get_amm1_canister() -> Option<Principal> {
    read_state(|s| s.amm1_canister)
}

/// Set the canonical AMM1 pool_id used by `donate_icusd_to_amm1`.
/// Must match the AMM's `make_pool_id(token_a, token_b)` output exactly.
/// Developer-only.
#[candid_method(update)]
#[update]
async fn set_amm1_pool_id(pool_id: String) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set AMM1 pool_id".to_string(),
        ));
    }
    if pool_id.is_empty() || pool_id.len() > 256 {
        return Err(ProtocolError::GenericError(
            "pool_id must be non-empty and <= 256 chars".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_amm1_pool_id(s, pool_id.clone());
    });
    log!(INFO, "[set_amm1_pool_id] Updated: {}", pool_id);
    Ok(())
}

/// Read the configured AMM1 pool_id, if any.
#[candid_method(query)]
#[query]
fn get_amm1_pool_id() -> Option<String> {
    read_state(|s| s.amm1_pool_id.clone())
}

/// Diagnostic: return the count of AMM1 donations pending or held for reconciliation.
#[candid_method(query)]
#[query]
fn get_pending_amm1_donations_count() -> u64 {
    read_state(|s| {
        (s.pending_amm1_donation_operations.len()
            + s.pending_amm1_donations.len()
            + s.held_amm1_donations.len()) as u64
    })
}

#[derive(CandidType, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Amm1DonationInspectionRow {
    notify_nonce: u64,
    amount_e8s: u64,
    status: String,
    ledger: Option<Principal>,
    amm_canister: Option<Principal>,
    pool_id: Option<String>,
    reward_subaccount: Option<Vec<u8>>,
    mint_op_nonce: Option<u128>,
    mint_block_index: Option<u64>,
    reason: Option<String>,
}

#[derive(CandidType, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Amm1DonationInspectionPage {
    items: Vec<Amm1DonationInspectionRow>,
    total: u64,
    next_offset: Option<u64>,
}

fn amm1_donation_inspection_page(
    state: &State,
    offset: u64,
    limit: u16,
) -> Amm1DonationInspectionPage {
    use rumi_protocol_backend::state::{
        Amm1DonationPhase, Amm1DonationReconciliationReason,
    };

    let active = state.pending_amm1_donation_operations.values().map(|operation| {
        let (status, reason) = match &operation.phase {
            Amm1DonationPhase::MintPending => ("mint_pending", None),
            Amm1DonationPhase::NotifyPending => ("notify_pending", None),
            Amm1DonationPhase::ReconciliationRequired => (
                "reconciliation_required",
                operation.reconciliation_reason.as_ref().map(|reason| match reason {
                    Amm1DonationReconciliationReason::LedgerTooOld => {
                        "ledger returned TooOld; commit status is unknown; exact ledger history reconciliation required".into()
                    }
                    Amm1DonationReconciliationReason::DedupWindowElapsedUnknown => {
                        "pinned mint aged beyond automatic retry window; commit status is unknown; exact ledger history reconciliation required".into()
                    }
                }),
            ),
        };
        Amm1DonationInspectionRow {
            notify_nonce: operation.notify_nonce,
            amount_e8s: operation.amount_e8s,
            status: status.into(),
            ledger: Some(operation.ledger),
            amm_canister: Some(operation.amm_canister),
            pool_id: Some(operation.pool_id.clone()),
            reward_subaccount: Some(operation.reward_subaccount.to_vec()),
            mint_op_nonce: Some(operation.mint_op_nonce),
            mint_block_index: operation.mint_block_index,
            reason,
        }
    });
    let legacy = state.pending_amm1_donations.iter().map(|(amount_e8s, nonce)| {
        held_amm1_inspection_row(*amount_e8s, *nonce, "legacy_unmigrated", "legacy row has no pinned mint tuple")
    });
    let held = state.held_amm1_donations.iter().map(|donation| {
        held_amm1_inspection_row(donation.amount_e8s, donation.notify_nonce, "held_for_reconciliation", &donation.reason)
    });
    let total = (state.pending_amm1_donation_operations.len()
        + state.pending_amm1_donations.len()
        + state.held_amm1_donations.len()) as u64;
    let page_size = usize::from(limit.clamp(1, 100));
    let items = active
        .chain(legacy)
        .chain(held)
        .skip(offset.min(total) as usize)
        .take(page_size)
        .collect::<Vec<_>>();
    let next = offset.saturating_add(items.len() as u64);
    Amm1DonationInspectionPage {
        items,
        total,
        next_offset: (next < total).then_some(next),
    }
}

fn is_amm1_donation_inspector(caller: Principal, developer: Principal) -> bool {
    caller != Principal::anonymous() && caller == developer
}

fn held_amm1_inspection_row(
    amount_e8s: u64,
    notify_nonce: u64,
    status: &str,
    reason: &str,
) -> Amm1DonationInspectionRow {
    Amm1DonationInspectionRow {
        notify_nonce,
        amount_e8s,
        status: status.into(),
        ledger: None,
        amm_canister: None,
        pool_id: None,
        reward_subaccount: None,
        mint_op_nonce: None,
        mint_block_index: None,
        reason: Some(reason.into()),
    }
}

/// Developer-only paged inspection of exact active AMM1 tuples and held
/// legacy or aged-unknown obligations. Inspection does not prove ledger
/// absence or authorize a replacement mint nonce.
#[candid_method(query)]
#[query]
fn get_amm1_donation_inspection_page(
    offset: u64,
    limit: Option<u16>,
) -> Result<Amm1DonationInspectionPage, ProtocolError> {
    let caller = ic_cdk::api::caller();
    if !is_amm1_donation_inspector(caller, read_state(|state| state.developer_principal)) {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can inspect AMM1 donation obligations".into(),
        ));
    }
    Ok(read_state(|state| {
        amm1_donation_inspection_page(state, offset, limit.unwrap_or(50))
    }))
}

fn apply_amm1_donation_receipt_reconciliation(
    notify_nonce: u64,
    block_index: u64,
    reconciled_by: Principal,
    expected: &rumi_protocol_backend::state::PendingAmm1Donation,
) -> Result<(), String> {
    use rumi_protocol_backend::state::Amm1DonationPhase;
    rumi_protocol_backend::state::mutate_state(|state| {
        if let Some(receipt) = state.reconciled_amm1_donation_receipts.get(&notify_nonce) {
            return if receipt.block_index == block_index {
                Ok(())
            } else {
                Err("AMM1 donation already reconciled to a different block".into())
            };
        }
        if state.icusd_ledger_principal != expected.ledger {
            return Err("configured icUSD ledger differs from the pinned operation ledger".into());
        }
        let Some(current) = state.pending_amm1_donation_operations.get(&notify_nonce) else {
            return Err("no active pinned AMM1 donation operation exists for this nonce".into());
        };
        if current != expected {
            return Err("AMM1 donation changed while the ledger receipt was being checked".into());
        }
        if current.phase == Amm1DonationPhase::NotifyPending {
            return if current.mint_block_index == Some(block_index) {
                Ok(())
            } else {
                Err("AMM1 donation already has a different accepted mint block".into())
            };
        }
        if !matches!(
            current.phase,
            Amm1DonationPhase::MintPending | Amm1DonationPhase::ReconciliationRequired
        ) {
            return Err("AMM1 donation is not awaiting mint receipt reconciliation".into());
        }
        rumi_protocol_backend::storage::record_pending_payout_event(
            &rumi_protocol_backend::event::PendingPayoutEvent::Amm1DonationReceiptReconciled {
                notify_nonce,
                block_index,
                reconciled_by,
            },
        );
        state.reconciled_amm1_donation_receipts.insert(
            notify_nonce,
            rumi_protocol_backend::state::ReconciledAmm1DonationReceipt {
                block_index,
                reconciled_by,
            },
        );
        let current = state.pending_amm1_donation_operations.get_mut(&notify_nonce).unwrap();
        current.mint_block_index = Some(block_index);
        current.phase = Amm1DonationPhase::NotifyPending;
        current.reconciliation_reason = None;
        Ok(())
    })
}

/// Developer-only recovery using positive exact ICRC-3 mint-block evidence.
/// This method never treats missing history as proof of non-mint and never
/// submits a new mint.
#[candid_method(update)]
#[update]
async fn reconcile_amm1_donation_mint_candidate_block(
    notify_nonce: u64,
    candidate_block_index: u64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::api::caller();
    let developer = read_state(|state| state.developer_principal);
    if !is_amm1_donation_inspector(caller, developer) {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can reconcile AMM1 donation receipts".into(),
        ));
    }
    if let Some(receipt) = read_state(|state| {
        state.reconciled_amm1_donation_receipts.get(&notify_nonce).cloned()
    }) {
        return if receipt.block_index == candidate_block_index {
            Ok(())
        } else {
            Err(ProtocolError::GenericError(
                "AMM1 donation already reconciled to a different block".into(),
            ))
        };
    }
    let Some(operation) = read_state(|state| {
        state.pending_amm1_donation_operations.get(&notify_nonce).cloned()
    }) else {
        return Err(ProtocolError::GenericError(
            "No active pinned AMM1 donation operation exists; legacy rows remain held".into(),
        ));
    };
    if read_state(|state| state.icusd_ledger_principal) != operation.ledger {
        return Err(ProtocolError::GenericError(
            "Configured icUSD ledger differs from the pinned operation ledger".into(),
        ));
    }
    let memo = rumi_protocol_backend::management::nonce_to_memo(operation.mint_op_nonce);
    let expected_account = icrc_ledger_types::icrc1::account::Account {
        owner: operation.amm_canister,
        subaccount: Some(operation.reward_subaccount),
    };
    let block = rumi_protocol_backend::icrc3_proof::fetch_icrc3_block(
        operation.ledger,
        candidate_block_index,
    )
    .await
    .map_err(ProtocolError::GenericError)?;
    rumi_protocol_backend::icrc3_proof::validate_icrc1_mint_block(
        &block,
        expected_account,
        operation.amount_e8s,
        memo.0.as_slice(),
        rumi_protocol_backend::management::nonce_to_created_at_time(operation.mint_op_nonce),
    )
    .map_err(ProtocolError::GenericError)?;
    apply_amm1_donation_receipt_reconciliation(
        notify_nonce,
        candidate_block_index,
        caller,
        &operation,
    )
    .map_err(ProtocolError::GenericError)
}

#[cfg(test)]
mod amm1_donation_inspection_tests {
    use super::*;
    use rumi_protocol_backend::state::{
        Amm1DonationPhase, Amm1DonationReconciliationReason, HeldAmm1Donation,
        PendingAmm1Donation,
    };

    #[test]
    fn inspection_is_developer_only_and_never_anonymous() {
        let developer = Principal::from_slice(&[9]);
        assert!(is_amm1_donation_inspector(developer, developer));
        assert!(!is_amm1_donation_inspector(Principal::anonymous(), Principal::anonymous()));
        assert!(!is_amm1_donation_inspector(Principal::from_slice(&[8]), developer));
    }

    #[test]
    fn inspection_pages_include_exact_active_tuple_and_held_legacy_reason() {
        let mut state = State::default();
        state.pending_amm1_donation_operations.insert(
            10,
            PendingAmm1Donation {
                ledger: Principal::from_slice(&[1]),
                amm_canister: Principal::from_slice(&[2]),
                pool_id: "pinned-pool".into(),
                reward_subaccount: [3; 32],
                amount_e8s: 44,
                mint_op_nonce: 55,
                notify_nonce: 10,
                mint_block_index: None,
                phase: Amm1DonationPhase::ReconciliationRequired,
                reconciliation_reason: Some(Amm1DonationReconciliationReason::LedgerTooOld),
            },
        );
        state.pending_amm1_donations.push_back((66, 11));
        state.held_amm1_donations.push(HeldAmm1Donation {
            amount_e8s: 77,
            notify_nonce: 12,
            reason: "legacy tuple unavailable".into(),
        });

        let first = amm1_donation_inspection_page(&state, 0, 2);
        assert_eq!(first.total, 3);
        assert_eq!(first.items.len(), 2);
        assert_eq!(first.items[0].status, "reconciliation_required");
        assert_eq!(first.items[0].ledger, Some(Principal::from_slice(&[1])));
        assert_eq!(first.items[0].pool_id.as_deref(), Some("pinned-pool"));
        assert_eq!(first.items[0].mint_op_nonce, Some(55));
        assert!(first.items[0].reason.as_deref().unwrap().contains("TooOld"));
        assert_eq!(first.next_offset, Some(2));

        let second = amm1_donation_inspection_page(&state, 2, 2);
        assert_eq!(second.items.len(), 1);
        assert_eq!(second.items[0].status, "held_for_reconciliation");
        assert_eq!(second.items[0].reason.as_deref(), Some("legacy tuple unavailable"));
        assert_eq!(second.next_offset, None);
    }

    #[test]
    fn positive_receipt_transition_is_config_bound_replayable_and_idempotent() {
        use rumi_protocol_backend::state::{mutate_state, read_state, replace_state};
        let ledger = Principal::from_slice(&[41]);
        let caller = Principal::from_slice(&[42]);
        let notify_nonce = 43;
        let operation = PendingAmm1Donation {
            ledger,
            amm_canister: Principal::from_slice(&[44]),
            pool_id: "pinned".into(),
            reward_subaccount: [45; 32],
            amount_e8s: 46,
            mint_op_nonce: 47,
            notify_nonce,
            mint_block_index: None,
            phase: Amm1DonationPhase::ReconciliationRequired,
            reconciliation_reason: Some(Amm1DonationReconciliationReason::LedgerTooOld),
        };
        let mut state = State::default();
        state.icusd_ledger_principal = ledger;
        state.pending_amm1_donation_operations.insert(notify_nonce, operation.clone());
        replace_state(state);

        assert!(apply_amm1_donation_receipt_reconciliation(notify_nonce, 48, caller, &operation).is_ok());
        let advanced = read_state(|s| s.pending_amm1_donation_operations.get(&notify_nonce).unwrap().clone());
        assert_eq!(advanced.phase, Amm1DonationPhase::NotifyPending);
        assert_eq!(advanced.mint_block_index, Some(48));
        assert!(apply_amm1_donation_receipt_reconciliation(notify_nonce, 48, caller, &operation).is_ok());
        assert!(apply_amm1_donation_receipt_reconciliation(notify_nonce, 49, caller, &operation).is_err());

        mutate_state(|s| { s.pending_amm1_donation_operations.remove(&notify_nonce); });
        assert!(apply_amm1_donation_receipt_reconciliation(notify_nonce, 48, caller, &operation).is_ok());
        assert!(apply_amm1_donation_receipt_reconciliation(notify_nonce, 49, caller, &operation).is_err());
        assert_eq!(read_state(|s| s.reconciled_amm1_donation_receipts.get(&notify_nonce).unwrap().reconciled_by), caller);

        mutate_state(|s| { s.icusd_ledger_principal = Principal::from_slice(&[50]); });
        let mut another = operation.clone();
        another.notify_nonce = 51;
        another.ledger = ledger;
        mutate_state(|s| { s.pending_amm1_donation_operations.insert(51, another.clone()); });
        assert!(apply_amm1_donation_receipt_reconciliation(51, 52, caller, &another).is_err());

        let mut legacy_state = State::default();
        legacy_state.icusd_ledger_principal = ledger;
        legacy_state.held_amm1_donations.push(HeldAmm1Donation {
            amount_e8s: 53,
            notify_nonce: 54,
            reason: "legacy tuple unavailable".into(),
        });
        replace_state(legacy_state);
        let mut legacy_operation = operation;
        legacy_operation.notify_nonce = 54;
        assert!(apply_amm1_donation_receipt_reconciliation(
            54,
            55,
            caller,
            &legacy_operation,
        )
        .is_err());
        assert_eq!(read_state(|s| s.held_amm1_donations.len()), 1);
    }
}

/// Lightweight payload for the AMM TVL sampler (the latest cached XRC ICP/USD
/// price in e8s). `u128` instead of `u64` so the candid encodes as `nat`,
/// matching the unbounded TVL math the sampler does in USD.
#[derive(CandidType, Deserialize, Debug, Clone)]
pub struct ProtocolStatusLite {
    pub price_e8s: u128,
}

/// Lightweight query exposing the cached XRC ICP/USD price as `u128` in e8s.
///
/// Used by `rumi_amm`'s TVL sampler so it can compute USD-denominated TVL
/// without re-fetching from XRC. Reads the same `last_icp_rate` field that
/// `get_protocol_status` exposes (just narrower payload). Returns `0` when
/// the price has not been cached yet (e.g. before the first XRC tick).
#[candid_method(query)]
#[query]
fn get_icp_usd_price_e8s() -> ProtocolStatusLite {
    read_state(|s| ProtocolStatusLite {
        price_e8s: s.last_icp_rate.map(|p| p.to_e8s() as u128).unwrap_or(0),
    })
}

// ── RMR (Redemption Margin Ratio) configuration ────────────────────────

/// Get the RMR floor (ratio redeemers receive when system is healthy).
#[candid_method(query)]
#[query]
fn get_rmr_floor() -> f64 {
    read_state(|s| s.rmr_floor.to_f64())
}

/// Get the RMR ceiling (ratio redeemers receive when system is stressed).
#[candid_method(query)]
#[query]
fn get_rmr_ceiling() -> f64 {
    read_state(|s| s.rmr_ceiling.to_f64())
}

/// Get the CR above which the RMR floor applies.
#[candid_method(query)]
#[query]
fn get_rmr_floor_cr() -> f64 {
    read_state(|s| s.rmr_floor_cr.to_f64())
}

/// Get the CR below which the RMR ceiling applies.
#[candid_method(query)]
#[query]
fn get_rmr_ceiling_cr() -> f64 {
    read_state(|s| s.rmr_ceiling_cr.to_f64())
}

/// Set the RMR floor (0.0–1.0). Must be ≤ current rmr_ceiling.
#[candid_method(update)]
#[update]
async fn set_rmr_floor(value: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let (is_dev, ceiling) =
        read_state(|s| (s.developer_principal == caller, s.rmr_ceiling.to_f64()));
    if !is_dev {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set RMR floor".to_string(),
        ));
    }
    if !(0.0..=1.0).contains(&value) {
        return Err(ProtocolError::GenericError(
            "RMR floor must be between 0.0 and 1.0".to_string(),
        ));
    }
    if value > ceiling {
        return Err(ProtocolError::GenericError(format!(
            "RMR floor ({}) must be ≤ RMR ceiling ({})",
            value, ceiling
        )));
    }
    let ratio = Ratio::from(
        rust_decimal::Decimal::try_from(value)
            .map_err(|_| ProtocolError::GenericError("Invalid value".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_rmr_floor(s, ratio);
    });
    log!(
        INFO,
        "[set_rmr_floor] Set to: {} ({}%)",
        value,
        value * 100.0
    );
    Ok(())
}

/// Set the RMR ceiling (0.0–1.0). Must be ≥ current rmr_floor.
#[candid_method(update)]
#[update]
async fn set_rmr_ceiling(value: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let (is_dev, floor) = read_state(|s| (s.developer_principal == caller, s.rmr_floor.to_f64()));
    if !is_dev {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set RMR ceiling".to_string(),
        ));
    }
    if !(0.0..=1.0).contains(&value) {
        return Err(ProtocolError::GenericError(
            "RMR ceiling must be between 0.0 and 1.0".to_string(),
        ));
    }
    if value < floor {
        return Err(ProtocolError::GenericError(format!(
            "RMR ceiling ({}) must be ≥ RMR floor ({})",
            value, floor
        )));
    }
    let ratio = Ratio::from(
        rust_decimal::Decimal::try_from(value)
            .map_err(|_| ProtocolError::GenericError("Invalid value".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_rmr_ceiling(s, ratio);
    });
    log!(
        INFO,
        "[set_rmr_ceiling] Set to: {} ({}%)",
        value,
        value * 100.0
    );
    Ok(())
}

/// Set the CR above which the RMR floor applies (≥ 1.0). Must be ≥ current rmr_ceiling_cr.
#[candid_method(update)]
#[update]
async fn set_rmr_floor_cr(value: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let (is_dev, ceiling_cr) =
        read_state(|s| (s.developer_principal == caller, s.rmr_ceiling_cr.to_f64()));
    if !is_dev {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set RMR floor CR".to_string(),
        ));
    }
    if value < 1.0 {
        return Err(ProtocolError::GenericError(
            "RMR floor CR must be ≥ 1.0".to_string(),
        ));
    }
    if value < ceiling_cr {
        return Err(ProtocolError::GenericError(format!(
            "RMR floor CR ({}) must be ≥ RMR ceiling CR ({})",
            value, ceiling_cr
        )));
    }
    let ratio = Ratio::from(
        rust_decimal::Decimal::try_from(value)
            .map_err(|_| ProtocolError::GenericError("Invalid value".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_rmr_floor_cr(s, ratio);
    });
    log!(
        INFO,
        "[set_rmr_floor_cr] Set to: {} ({}%)",
        value,
        value * 100.0
    );
    Ok(())
}

/// Set the CR below which the RMR ceiling applies (≥ 1.0). Must be ≤ current rmr_floor_cr.
#[candid_method(update)]
#[update]
async fn set_rmr_ceiling_cr(value: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let (is_dev, floor_cr) =
        read_state(|s| (s.developer_principal == caller, s.rmr_floor_cr.to_f64()));
    if !is_dev {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set RMR ceiling CR".to_string(),
        ));
    }
    if value < 1.0 {
        return Err(ProtocolError::GenericError(
            "RMR ceiling CR must be ≥ 1.0".to_string(),
        ));
    }
    if value > floor_cr {
        return Err(ProtocolError::GenericError(format!(
            "RMR ceiling CR ({}) must be ≤ RMR floor CR ({})",
            value, floor_cr
        )));
    }
    let ratio = Ratio::from(
        rust_decimal::Decimal::try_from(value)
            .map_err(|_| ProtocolError::GenericError("Invalid value".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_rmr_ceiling_cr(s, ratio);
    });
    log!(
        INFO,
        "[set_rmr_ceiling_cr] Set to: {} ({}%)",
        value,
        value * 100.0
    );
    Ok(())
}

#[derive(CandidType, Deserialize)]
pub struct TreasuryStats {
    pub treasury_principal: Option<Principal>,
    pub total_accrued_interest_system: u64,
    pub pending_treasury_interest: u64,
    pub pending_treasury_collateral_entries: u64,
    pub liquidation_protocol_share: f64,
    pub pending_interest_for_pools_total: u64,
    pub interest_flush_threshold_e8s: u64,
    /// Wave-9b DOS-007: nanosecond timestamp at which the cached
    /// `total_accrued_interest_system` was last computed.
    pub snapshot_ts_ns: u64,
}

/// Get treasury-related statistics including accrued interest across all vaults.
///
/// Wave-9b DOS-007: `total_accrued_interest_system` is cached with a
/// 5-second TTL on the read path (refreshed in the existing 5-minute
/// XRC tick). Other fields are O(1)/O(small) and read fresh.
#[candid_method(query)]
#[query]
fn get_treasury_stats() -> TreasuryStats {
    let now = ic_cdk::api::time();

    // See `get_protocol_status` for the full caching rationale. Same
    // shape: cache filled by XRC tick, queries read or recompute
    // inline (no write-back from queries).
    let cached = read_state(|s| {
        s.treasury_stats_snapshot.as_ref().and_then(|(ts, snap)| {
            if now.saturating_sub(*ts) < TREASURY_STATS_SNAPSHOT_TTL_NANOS {
                Some((*ts, snap.clone()))
            } else {
                None
            }
        })
    });
    let (snapshot_ts_ns, snapshot) = match cached {
        Some(hit) => hit,
        None => {
            let snap = read_state(|s| s.compute_treasury_stats_snapshot());
            (now, snap)
        }
    };

    read_state(|s| TreasuryStats {
        treasury_principal: s.treasury_principal,
        // Wave-9b DOS-007: heavy field served from cache.
        total_accrued_interest_system: snapshot.total_accrued_interest_system,
        // Live fields below — change on liquidations / harvest, must
        // never be served stale.
        pending_treasury_interest: s.pending_treasury_interest.to_u64(),
        pending_treasury_collateral_entries: s.pending_treasury_collateral.len() as u64,
        liquidation_protocol_share: s.liquidation_protocol_share.to_f64(),
        pending_interest_for_pools_total: s.pending_interest_for_pools.values().sum(),
        interest_flush_threshold_e8s: s.interest_flush_threshold_e8s,
        snapshot_ts_ns,
    })
}

/// Number of minted stability-pool interest payments awaiting acknowledgement
/// from the stability pool. These entries are retried by the periodic treasury
/// tick and are deliberately exposed so production release checks can verify
/// that no notification was stranded during a pool upgrade.
#[candid_method(query)]
#[query]
fn get_pending_stability_pool_interest_notification_count() -> u64 {
    read_state(|s| s.pending_stability_pool_interest_notifications.len() as u64)
}

fn can_inspect_held_interest_notifications(caller: Principal, developer: Principal) -> bool {
    caller != Principal::anonymous() && developer != Principal::anonymous() && caller == developer
}

/// Page durable pool-interest notifications so operators can inspect legacy
/// rows held across the receipt-protocol upgrade. Rows with no
/// `receipt_protocol_version` are never auto-delivered.
#[candid_method(query)]
#[query]
fn get_pending_stability_pool_interest_notifications(
    start_after_mint_block: Option<u64>,
    limit: u64,
) -> Result<
    Vec<rumi_protocol_backend::state::PendingStabilityPoolInterestNotification>,
    ProtocolError,
> {
    let caller = ic_cdk::api::caller();
    if !read_state(|s| can_inspect_held_interest_notifications(caller, s.developer_principal)) {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can inspect held interest notifications".into(),
        ));
    }
    use std::ops::Bound::{Excluded, Included, Unbounded};
    let lower = start_after_mint_block.map_or(Included(0), Excluded);
    Ok(read_state(|s| {
        s.pending_stability_pool_interest_notifications
            .range((lower, Unbounded))
            .take(limit.min(100) as usize)
            .map(|(_, row)| row.clone())
            .collect()
    }))
}

#[cfg(test)]
mod pending_stability_pool_interest_notification_query_tests {
    use super::can_inspect_held_interest_notifications;
    use candid::Principal;

    #[test]
    fn held_interest_rows_are_not_visible_to_anonymous_callers_or_developers() {
        let developer = Principal::from_slice(&[1]);
        assert!(can_inspect_held_interest_notifications(
            developer, developer
        ));
        assert!(!can_inspect_held_interest_notifications(
            Principal::anonymous(),
            developer,
        ));
        assert!(!can_inspect_held_interest_notifications(
            Principal::anonymous(),
            Principal::anonymous(),
        ));
        assert!(!can_inspect_held_interest_notifications(
            Principal::from_slice(&[2]),
            developer,
        ));
    }
}

/// Get the effective recovery target CR (threshold × multiplier)
#[candid_method(query)]
#[query]
fn get_recovery_target_cr() -> f64 {
    read_state(|s| (s.recovery_mode_threshold * s.recovery_cr_multiplier).to_f64())
}

/// Legacy: set the recovery target CR as an absolute value.
/// Kept for Candid backwards compat. Internally converts to multiplier.
#[candid_method(update)]
#[update]
async fn set_recovery_target_cr(new_rate: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set recovery target CR".to_string(),
        ));
    }
    // Convert absolute target to multiplier: multiplier = target / current threshold
    let threshold = read_state(|s| s.recovery_mode_threshold.to_f64());
    if threshold <= 0.0 {
        return Err(ProtocolError::GenericError(
            "Cannot compute multiplier: recovery_mode_threshold is zero".to_string(),
        ));
    }
    let multiplier_val = new_rate / threshold;
    if multiplier_val < 1.001 || multiplier_val > 1.5 {
        return Err(ProtocolError::GenericError(format!(
            "Computed multiplier {} (target {} / threshold {}) is out of range 1.001..1.5",
            multiplier_val, new_rate, threshold
        )));
    }
    let multiplier = Ratio::from(
        rust_decimal::Decimal::try_from(multiplier_val)
            .map_err(|_| ProtocolError::GenericError("Invalid rate".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_recovery_cr_multiplier(s, multiplier);
    });
    log!(
        INFO,
        "[set_recovery_target_cr] (legacy) → multiplier set to: {} ({}% buffer)",
        multiplier_val,
        (multiplier_val - 1.0) * 100.0
    );
    Ok(())
}

/// Set per-collateral recovery mode overrides for borrowing fee and interest rate (developer only).
/// Pass None to clear an override (reverts to normal value during Recovery).
#[candid_method(update)]
#[update]
async fn set_recovery_parameters(
    collateral_type: Principal,
    recovery_borrowing_fee: Option<f64>,
    recovery_interest_rate_apr: Option<f64>,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set recovery parameters".to_string(),
        ));
    }
    // Validate collateral type exists
    let exists = read_state(|s| s.collateral_configs.contains_key(&collateral_type));
    if !exists {
        return Err(ProtocolError::GenericError(
            "Unknown collateral type".to_string(),
        ));
    }
    // Validate fee ranges
    if let Some(fee) = recovery_borrowing_fee {
        if fee < 0.0 || fee > 0.10 {
            return Err(ProtocolError::GenericError(
                "Recovery borrowing fee must be between 0 and 0.10 (10%)".to_string(),
            ));
        }
    }
    if let Some(apr) = recovery_interest_rate_apr {
        if apr < 0.0 || apr > 1.0 {
            return Err(ProtocolError::GenericError(
                "Recovery interest rate APR must be between 0 and 1.0 (100%)".to_string(),
            ));
        }
    }
    let fee_ratio = recovery_borrowing_fee
        .map(|f| Decimal::try_from(f))
        .transpose()
        .map_err(|_| ProtocolError::GenericError("Invalid borrowing fee value".to_string()))?
        .map(Ratio::from);
    let apr_ratio = recovery_interest_rate_apr
        .map(|f| Decimal::try_from(f))
        .transpose()
        .map_err(|_| ProtocolError::GenericError("Invalid interest rate value".to_string()))?
        .map(Ratio::from);
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_recovery_parameters(
            s,
            collateral_type,
            fee_ratio,
            apr_ratio,
        );
    });
    log!(
        INFO,
        "[set_recovery_parameters] collateral={}, recovery_borrowing_fee={:?}, recovery_interest_rate_apr={:?}",
        collateral_type,
        recovery_borrowing_fee,
        recovery_interest_rate_apr
    );
    Ok(())
}

/// Set the base interest rate APR for a specific collateral type (developer only).
/// e.g. 0.02 = 2% APR, 0.005 = 0.5% APR.
#[candid_method(update)]
#[update]
async fn set_interest_rate(
    collateral_type: Principal,
    interest_rate_apr: f64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set interest rates".to_string(),
        ));
    }
    let exists = read_state(|s| s.collateral_configs.contains_key(&collateral_type));
    if !exists {
        return Err(ProtocolError::GenericError(
            "Unknown collateral type".to_string(),
        ));
    }
    rumi_protocol_backend::validate_f64_inclusive("interest_rate_apr", interest_rate_apr, 0.0, 1.0)
        .map_err(ProtocolError::GenericError)?;
    let rate = Ratio::from(
        Decimal::try_from(interest_rate_apr)
            .map_err(|_| ProtocolError::GenericError("Invalid interest rate value".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_interest_rate(s, collateral_type, rate);
    });
    log!(
        INFO,
        "[set_interest_rate] collateral={}, interest_rate_apr={}",
        collateral_type,
        interest_rate_apr
    );
    Ok(())
}

/// Set the borrowing fee for a specific collateral type (developer only).
/// e.g. 0.005 = 0.5%, 0.001 = 0.1%. Range 0.0–0.10.
#[candid_method(update)]
#[update]
async fn set_collateral_borrowing_fee(
    collateral_type: Principal,
    borrowing_fee: f64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set borrowing fees".to_string(),
        ));
    }
    let exists = read_state(|s| s.collateral_configs.contains_key(&collateral_type));
    if !exists {
        return Err(ProtocolError::GenericError(
            "Unknown collateral type".to_string(),
        ));
    }
    rumi_protocol_backend::validate_f64_inclusive("borrowing_fee", borrowing_fee, 0.0, 0.10)
        .map_err(ProtocolError::GenericError)?;
    let fee = Ratio::from(
        Decimal::try_from(borrowing_fee)
            .map_err(|_| ProtocolError::GenericError("Invalid fee value".to_string()))?,
    );
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_collateral_borrowing_fee(s, collateral_type, fee);
    });
    log!(
        INFO,
        "[set_collateral_borrowing_fee] collateral={}, borrowing_fee={}",
        collateral_type,
        borrowing_fee
    );
    Ok(())
}

/// Set rate curve markers for a collateral type or the global default.
/// `collateral_type`: None = update global default curve; Some(principal) = per-asset curve.
/// `markers`: Vec of (cr_level, multiplier) pairs, sorted ascending by cr_level.
#[candid_method(update)]
#[update]
async fn set_rate_curve_markers(
    collateral_type: Option<Principal>,
    markers: Vec<(f64, f64)>,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set rate curve markers".to_string(),
        ));
    }
    if markers.len() < 2 {
        return Err(ProtocolError::GenericError(
            "Rate curve must have at least 2 markers".to_string(),
        ));
    }
    // Validate finite values, sorted ascending, and positive multipliers
    for i in 0..markers.len() {
        if !markers[i].0.is_finite() || !markers[i].1.is_finite() {
            return Err(ProtocolError::GenericError(format!(
                "Marker at index {} must contain finite numbers, got ({}, {})",
                i, markers[i].0, markers[i].1
            )));
        }
        if markers[i].1 <= 0.0 {
            return Err(ProtocolError::GenericError(format!(
                "Multiplier at index {} must be positive",
                i
            )));
        }
        if i > 0 && markers[i].0 <= markers[i - 1].0 {
            return Err(ProtocolError::GenericError(
                "Markers must be sorted ascending by cr_level".to_string(),
            ));
        }
    }
    // Validate collateral type exists if specified
    if let Some(ct) = collateral_type {
        let exists = read_state(|s| s.collateral_configs.contains_key(&ct));
        if !exists {
            return Err(ProtocolError::GenericError(
                "Unknown collateral type".to_string(),
            ));
        }
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_rate_curve_markers(
            s,
            collateral_type,
            markers.clone(),
        );
    });
    log!(
        INFO,
        "[set_rate_curve_markers] collateral={:?}, markers={:?}",
        collateral_type,
        markers
    );
    Ok(())
}

/// Set the recovery rate curve (Layer 2 system-wide multipliers).
/// `markers`: Vec of (SystemThreshold variant name, multiplier) pairs.
#[candid_method(update)]
#[update]
async fn set_recovery_rate_curve(markers: Vec<(String, f64)>) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set recovery rate curve".to_string(),
        ));
    }
    if markers.len() < 2 {
        return Err(ProtocolError::GenericError(
            "Recovery rate curve must have at least 2 markers".to_string(),
        ));
    }
    // Parse and validate threshold names
    use rumi_protocol_backend::state::SystemThreshold;
    let mut parsed: Vec<(SystemThreshold, f64)> = Vec::new();
    for (thresh_str, mult) in &markers {
        if !mult.is_finite() || *mult <= 0.0 {
            return Err(ProtocolError::GenericError(format!(
                "Multiplier for {} must be a finite positive number, got {}",
                thresh_str, mult
            )));
        }
        let threshold = match thresh_str.as_str() {
            "LiquidationRatio" => SystemThreshold::LiquidationRatio,
            "BorrowThreshold" => SystemThreshold::BorrowThreshold,
            "WarningCr" => SystemThreshold::WarningCr,
            "HealthyCr" => SystemThreshold::HealthyCr,
            "TotalCollateralRatio" => SystemThreshold::TotalCollateralRatio,
            _ => return Err(ProtocolError::GenericError(
                format!("Unknown threshold: {}. Valid: LiquidationRatio, BorrowThreshold, WarningCr, HealthyCr, TotalCollateralRatio", thresh_str),
            )),
        };
        parsed.push((threshold, *mult));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_recovery_rate_curve(s, parsed);
    });
    log!(INFO, "[set_recovery_rate_curve] markers={:?}", markers);
    Ok(())
}

/// Set the dynamic borrowing fee curve.
/// Pass None to disable (revert to flat fee).
/// Accepts a JSON-serialized RateCurveV2.
#[candid_method(update)]
#[update]
async fn set_borrowing_fee_curve(curve_json: Option<String>) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set borrowing fee curve".to_string(),
        ));
    }
    let curve: Option<RateCurveV2> = match curve_json {
        None => None,
        Some(json) => {
            let parsed: RateCurveV2 = serde_json::from_str(&json)
                .map_err(|e| ProtocolError::GenericError(format!("Invalid curve JSON: {}", e)))?;
            // INT-003: validate structure and multiplier upper bound. The
            // upper bound prevents a runaway fee from underflowing
            // `amount - fee` in `borrow_from_vault_internal`.
            parsed.validate().map_err(ProtocolError::GenericError)?;
            Some(parsed)
        }
    };
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_borrowing_fee_curve(s, curve);
    });
    log!(
        INFO,
        "[set_borrowing_fee_curve] Updated borrowing fee curve"
    );
    Ok(())
}

/// Set the healthy CR override for a collateral type.
/// `healthy_cr`: None = reset to default (1.5x borrow threshold).
#[candid_method(update)]
#[update]
async fn set_healthy_cr(
    collateral_type: Principal,
    healthy_cr: Option<f64>,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set healthy CR".to_string(),
        ));
    }
    let exists = read_state(|s| s.collateral_configs.contains_key(&collateral_type));
    if !exists {
        return Err(ProtocolError::GenericError(
            "Unknown collateral type".to_string(),
        ));
    }
    // Validate healthy_cr > borrow_threshold if set
    if let Some(cr) = healthy_cr {
        if !cr.is_finite() {
            return Err(ProtocolError::GenericError(format!(
                "healthy_cr ({}) must be a finite number",
                cr
            )));
        }
        let borrow_threshold = read_state(|s| {
            s.collateral_configs
                .get(&collateral_type)
                .map(|c| c.borrow_threshold_ratio.to_f64())
                .unwrap_or(1.5)
        });
        if cr <= borrow_threshold {
            return Err(ProtocolError::GenericError(format!(
                "healthy_cr ({}) must be greater than borrow_threshold_ratio ({})",
                cr, borrow_threshold
            )));
        }
    }
    let ratio = healthy_cr
        .map(|f| Decimal::try_from(f))
        .transpose()
        .map_err(|_| ProtocolError::GenericError("Invalid healthy_cr value".to_string()))?
        .map(Ratio::from);
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_healthy_cr(s, collateral_type, ratio);
    });
    log!(
        INFO,
        "[set_healthy_cr] collateral={}, healthy_cr={:?}",
        collateral_type,
        healthy_cr
    );
    Ok(())
}

/// Query: get the current dynamic interest rate for a specific vault.
#[candid_method(query)]
#[query]
fn get_vault_interest_rate(vault_id: u64) -> Result<f64, ProtocolError> {
    read_state(|s| {
        let vault = s
            .vault_id_to_vaults
            .get(&vault_id)
            .ok_or_else(|| ProtocolError::GenericError(format!("Vault {} not found", vault_id)))?;
        let config = s
            .get_collateral_config(&vault.collateral_type)
            .ok_or_else(|| ProtocolError::GenericError("Unknown collateral type".to_string()))?;
        // Use the same claim valuation as debt accrual. Ordinary vaults retain
        // their existing price availability error and ratio computation.
        let price = config.last_price.ok_or_else(|| {
            ProtocolError::GenericError("No price available for collateral".to_string())
        })?;
        let price_dec = Decimal::from_f64(price).unwrap_or(Decimal::ZERO);
        let vault_value = s.nicp_claim_collateral_value(vault).unwrap_or_else(|| rumi_protocol_backend::numeric::collateral_usd_value(
            vault.collateral_amount,
            price_dec,
            config.decimals,
        ));
        let vault_cr = if vault.borrowed_icusd_amount == ICUSD::new(0) {
            Ratio::from(Decimal::MAX)
        } else {
            vault_value / vault.borrowed_icusd_amount
        };
        Ok(
            s.get_dynamic_interest_rate_for(&vault.collateral_type, vault_cr)
                .to_f64(),
        )
    })
}

// Add guard cleanup method for developers to resolve stuck operations
#[candid_method(update)]
#[update]
async fn clear_stuck_operations(principal_id: Option<Principal>) -> Result<u64, ProtocolError> {
    let caller = ic_cdk::caller();

    // Only developer can clear stuck operations
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can clear stuck operations".to_string(),
        ));
    }

    let cleared_count = mutate_state(|s| {
        use ic_cdk::api::time;
        let current_time = time();
        let mut principals_to_remove: Vec<Principal> = Vec::new();
        let mut count = 0u64;

        if let Some(target_principal) = principal_id {
            // Clear specific principal's guard
            if s.principal_guards.contains(&target_principal) {
                principals_to_remove.push(target_principal);
                if let Some(op_name) = s.operation_names.get(&target_principal) {
                    log!(
                        INFO,
                        "[clear_stuck_operations] Clearing operation '{}' for principal: {}",
                        op_name,
                        target_principal.to_string()
                    );
                }
                count += 1;
            }
        } else {
            // Clear all operations older than 2 minutes
            for principal in s.principal_guards.iter() {
                let mut should_remove = false;

                if let Some(timestamp) = s.principal_guard_timestamps.get(principal) {
                    let age_seconds = (current_time - timestamp) / 1_000_000_000;
                    if age_seconds > 120 {
                        should_remove = true;
                    }
                }

                if should_remove {
                    principals_to_remove.push(*principal);
                    if let Some(op_name) = s.operation_names.get(principal) {
                        log!(INFO,
                            "[clear_stuck_operations] Clearing stale operation '{}' for principal: {}",
                            op_name, principal.to_string()
                        );
                    }
                    count += 1;
                }
            }
        }

        // Remove the identified operations
        for principal in principals_to_remove {
            s.principal_guards.remove(&principal);
            s.principal_guard_timestamps.remove(&principal);
            s.operation_states.remove(&principal);
            s.operation_names.remove(&principal);
        }

        count
    });

    log!(
        INFO,
        "[clear_stuck_operations] Cleared {} stuck operations",
        cleared_count
    );
    Ok(cleared_count)
}

// ---- Multi-collateral admin endpoints ----

/// Exact fixed-point risk values for a predefined ICRC collateral. Public
/// `AddCollateralArg` uses f64 for backwards compatibility, but first-class
/// collateral presets must not turn a fixed-point protocol parameter into a
/// different value through an IEEE-754 round trip.
struct IcrcCollateralRiskParameters {
    liquidation_ratio: Ratio,
    borrow_threshold_ratio: Ratio,
    liquidation_bonus: Ratio,
    borrowing_fee: Ratio,
    interest_rate_apr: Ratio,
    redemption_fee_floor: Ratio,
    redemption_fee_ceiling: Ratio,
    recovery_target_cr: Ratio,
    recovery_borrowing_fee: Option<Ratio>,
    recovery_interest_rate_apr: Option<Ratio>,
    healthy_cr: Option<Ratio>,
    rate_curve: Option<rumi_protocol_backend::state::RateCurve>,
    min_xrc_sources: Option<u32>,
}

#[candid_method(update)]
#[update]
async fn add_collateral_token(
    arg: rumi_protocol_backend::AddCollateralArg,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can add collateral types".to_string(),
        ));
    }

    register_icrc_collateral_token(arg, None).await
}

/// Shared ICRC registration flow. `exact_risk_parameters` is used by curated
/// collateral presets while the public generic endpoint continues to use its
/// backwards-compatible f64 fields.
async fn register_icrc_collateral_token(
    arg: rumi_protocol_backend::AddCollateralArg,
    exact_risk_parameters: Option<IcrcCollateralRiskParameters>,
) -> Result<(), ProtocolError> {
    let is_three_pool = read_state(|s| s.is_configured_three_pool_ledger(arg.ledger_canister_id));
    if is_three_pool {
        return Err(ProtocolError::GenericError(
            "The configured 3pool ledger cannot be registered as collateral".to_string(),
        ));
    }
    // Check it doesn't already exist
    let already_exists = read_state(|s| s.collateral_configs.contains_key(&arg.ledger_canister_id));
    if already_exists {
        return Err(ProtocolError::GenericError(
            "Collateral type already exists".to_string(),
        ));
    }

    // Query icrc1_decimals from the ledger
    let decimals_result: Result<(u8,), _> =
        ic_cdk::call(arg.ledger_canister_id, "icrc1_decimals", ()).await;
    let decimals = match decimals_result {
        Ok((d,)) => d,
        Err((code, msg)) => {
            return Err(ProtocolError::GenericError(format!(
                "Failed to query icrc1_decimals from {}: {:?} {}",
                arg.ledger_canister_id, code, msg
            )));
        }
    };
    // Rumi's price conversion paths support at most 18 decimals (the same
    // bound enforced for XRC price normalization). Reject unsupported ledger
    // metadata before creating a collateral config that could bypass it.
    if decimals > 18 {
        return Err(ProtocolError::GenericError(format!(
            "Unsupported collateral precision: {decimals} decimals (maximum 18)"
        )));
    }

    // Query icrc1_fee from the ledger
    let fee_result: Result<(candid::Nat,), _> =
        ic_cdk::call(arg.ledger_canister_id, "icrc1_fee", ()).await;
    let ledger_fee = match fee_result {
        Ok((f,)) => {
            use num_traits::ToPrimitive;
            f.0.to_u64().unwrap_or(0)
        }
        Err((code, msg)) => {
            return Err(ProtocolError::GenericError(format!(
                "Failed to query icrc1_fee from {}: {:?} {}",
                arg.ledger_canister_id, code, msg
            )));
        }
    };

    // Query icrc1_symbol from the ledger. Best-effort: a failure here must NOT
    // fail the whole registration (decimals/fee already succeeded), so we store
    // `None` and let the consent-message path fall back to a generic label
    // rather than a wrong "ICP". The symbol can be backfilled later via
    // `backfill_collateral_symbols`.
    let symbol_opt: Option<String> = match ic_cdk::call::<(), (String,)>(
        arg.ledger_canister_id,
        "icrc1_symbol",
        (),
    )
    .await
    {
        Ok((s,)) => Some(s),
        Err((code, msg)) => {
            log!(INFO, "[add_collateral_token] WARNING: Failed to query icrc1_symbol from {}: {:?} {} — collateral registered without a symbol (backfill later)", arg.ledger_canister_id, code, msg);
            None
        }
    };

    use rumi_protocol_backend::state::{CollateralConfig, CollateralStatus};

    let risk_parameters = exact_risk_parameters.unwrap_or_else(|| {
        let borrow_threshold_ratio = Ratio::from_f64(arg.borrow_threshold_ratio);
        IcrcCollateralRiskParameters {
            liquidation_ratio: Ratio::from_f64(arg.liquidation_ratio),
            borrow_threshold_ratio,
            liquidation_bonus: Ratio::from_f64(arg.liquidation_bonus),
            borrowing_fee: Ratio::from_f64(arg.borrowing_fee),
            interest_rate_apr: Ratio::from_f64(arg.interest_rate_apr),
            redemption_fee_floor: Ratio::from_f64(arg.redemption_fee_floor.unwrap_or(0.005)),
            redemption_fee_ceiling: Ratio::from_f64(arg.redemption_fee_ceiling.unwrap_or(0.05)),
            recovery_target_cr: borrow_threshold_ratio * read_state(|s| s.recovery_cr_multiplier),
            recovery_borrowing_fee: None,
            recovery_interest_rate_apr: None,
            healthy_cr: None,
            rate_curve: None,
            min_xrc_sources: None,
        }
    });
    rumi_protocol_backend::state::validate_liquidation_risk_order(
        risk_parameters.liquidation_ratio,
        risk_parameters.borrow_threshold_ratio,
        risk_parameters.liquidation_bonus,
    )
    .map_err(ProtocolError::GenericError)?;

    let config = CollateralConfig {
        ledger_canister_id: arg.ledger_canister_id,
        decimals,
        liquidation_ratio: risk_parameters.liquidation_ratio,
        borrow_threshold_ratio: risk_parameters.borrow_threshold_ratio,
        liquidation_bonus: risk_parameters.liquidation_bonus,
        borrowing_fee: risk_parameters.borrowing_fee,
        interest_rate_apr: risk_parameters.interest_rate_apr,
        debt_ceiling: arg.debt_ceiling,
        min_vault_debt: rumi_protocol_backend::numeric::ICUSD::from(arg.min_vault_debt),
        ledger_fee,
        price_source: arg.price_source,
        status: CollateralStatus::Active,
        last_price: None,
        last_price_timestamp: None,
        redemption_fee_floor: risk_parameters.redemption_fee_floor,
        redemption_fee_ceiling: risk_parameters.redemption_fee_ceiling,
        current_base_rate: Ratio::from_f64(0.0),
        last_redemption_time: 0,
        // Curated presets may copy an explicitly governed target; generic
        // registrations derive it from borrow threshold × recovery multiplier.
        recovery_target_cr: risk_parameters.recovery_target_cr,
        min_collateral_deposit: arg.min_collateral_deposit,
        recovery_borrowing_fee: risk_parameters.recovery_borrowing_fee,
        recovery_interest_rate_apr: risk_parameters.recovery_interest_rate_apr,
        display_color: arg.display_color,
        healthy_cr: risk_parameters.healthy_cr,
        rate_curve: risk_parameters.rate_curve,
        redemption_tier: arg.redemption_tier.unwrap_or(1).clamp(1, 3),
        // New collateral types start by inheriting the global XRC source-count
        // floor. Operator can override later via `set_collateral_min_xrc_sources`
        // if the asset has genuinely thin CEX coverage on XRC.
        min_xrc_sources: risk_parameters.min_xrc_sources,
        // P2: collaterals registered via this admin path are ICRC-custodied.
        // Native-XRP collateral (custody_kind = NativeXrp) is registered through a
        // separate path once its deposit flow is wired (spec P5); not settable here.
        custody_kind: None,
        symbol: symbol_opt.clone(),
    };

    // Ledger metadata calls above yield to other canister messages. Recheck
    // immediately before committing so a concurrent 3pool configuration
    // cannot race the initial guard.
    let is_three_pool = read_state(|s| s.is_configured_three_pool_ledger(arg.ledger_canister_id));
    if is_three_pool {
        return Err(ProtocolError::GenericError(
            "The configured 3pool ledger cannot be registered as collateral".to_string(),
        ));
    }

    // All metadata calls above yielded to other messages. Recheck the
    // duplicate invariant at the commit point so two concurrent registrations
    // cannot both pass the initial guard and append duplicate state/events.
    let already_exists = read_state(|s| s.collateral_configs.contains_key(&arg.ledger_canister_id));
    if already_exists {
        return Err(ProtocolError::GenericError(
            "Collateral type already exists".to_string(),
        ));
    }

    mutate_state(|s| {
        event::record_add_collateral_type(s, arg.ledger_canister_id, config);
    });

    // Register a price-fetching timer for the new collateral type.
    // ICP has its own dedicated timer in setup_timers(); other collateral
    // types use the generic fetch_collateral_price.
    // Wave-9d DOS-011: registers via `xrc::register_collateral_price_timer`
    // so the closure gates on `CollateralStatus`. The timer is permanent
    // for the canister lifetime; status changes flip the gate at the next
    // tick with no `clear_timer` / `TimerId` bookkeeping (which would not
    // survive upgrade anyway).
    let ledger_id = arg.ledger_canister_id;
    let is_icp = read_state(|s| s.icp_collateral_type() == ledger_id);
    if !is_icp {
        log!(
            INFO,
            "[add_collateral_token] Registering price timer for collateral {}",
            ledger_id
        );
        rumi_protocol_backend::xrc::register_collateral_price_timer(ledger_id);
    }

    log!(
        INFO,
        "[add_collateral_token] Added collateral type: {} (decimals={})",
        arg.ledger_canister_id,
        decimals
    );

    // Best-effort: register the new collateral on the stability pool so it
    // can accept liquidation proceeds in this token.  If the SP call fails
    // we log a warning but don't fail the overall operation — the admin can
    // always call register_collateral on the SP manually.
    if let Some(sp_canister) = read_state(|s| s.stability_pool_canister) {
        // Reuse the symbol fetched above for the SP registry entry. If it was
        // unavailable, skip SP registration (same behavior as before) — the
        // admin can register on the SP manually once the symbol resolves.
        let symbol = match symbol_opt.clone() {
            Some(s) => s,
            None => {
                log!(INFO, "[add_collateral_token] WARNING: no icrc1_symbol for {} — skipping SP registration", ledger_id);
                return Ok(());
            }
        };

        #[derive(candid::CandidType)]
        struct SpCollateralInfo {
            ledger_id: Principal,
            symbol: String,
            decimals: u8,
            status: SpCollateralStatus,
        }
        #[derive(candid::CandidType)]
        enum SpCollateralStatus {
            Active,
        }
        // Match the Stability Pool's `variant { Ok; Err : StabilityPoolError }`
        // reply without coupling this canister to the pool crate. `IDLValue`
        // accepts every concrete error arm while keeping a successful `Ok`
        // distinguishable from a transport failure.
        #[derive(candid::CandidType, Deserialize)]
        enum SpCollateralRegistrationResult {
            Ok,
            Err(candid::IDLValue),
        }

        let info = SpCollateralInfo {
            ledger_id: ledger_id,
            symbol: symbol.clone(),
            decimals,
            status: SpCollateralStatus::Active,
        };

        match ic_cdk::call::<(SpCollateralInfo,), (SpCollateralRegistrationResult,)>(
            sp_canister,
            "register_collateral",
            (info,),
        )
        .await
        {
            Ok((SpCollateralRegistrationResult::Ok,)) => {
                log!(
                    INFO,
                    "[add_collateral_token] Registered {} ({}) on stability pool {}",
                    symbol,
                    ledger_id,
                    sp_canister
                );
            }
            Ok((SpCollateralRegistrationResult::Err(error),)) => {
                log!(INFO, "[add_collateral_token] WARNING: Stability Pool rejected collateral registration for {} ({}): {:?} — register manually", symbol, ledger_id, error);
            }
            Err((code, msg)) => {
                log!(INFO, "[add_collateral_token] WARNING: Failed to register collateral on SP: {:?} {} — register manually", code, msg);
            }
        }
    }

    Ok(())
}

/// Register mainnet ckDOGE as ordinary ICRC collateral with the established XRP
/// risk envelope. Unlike native XRP, ckDOGE is held entirely on its ICRC ledger,
/// so the generic registration path queries the ledger's live decimals, fee, and
/// symbol and uses standard ICRC-2 custody flows.
///
/// This source endpoint does not itself register ckDOGE anywhere until an
/// authorized developer calls it on an installed canister.
#[candid_method(update)]
#[update]
async fn register_ckdoge_collateral() -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if !read_state(|s| s.developer_principal == caller) {
        return Err(ProtocolError::GenericError(
            "Only the developer can register ckDOGE collateral".to_string(),
        ));
    }

    // Copy XRP's current live risk configuration rather than its source-code
    // defaults. XRP parameters can be changed by governance after registration;
    // this makes "same as XRP" mean the values in state at the moment ckDOGE is
    // registered. Token-specific metadata and custody remain ckDOGE-specific.
    let xrp_collateral_type = rumi_protocol_backend::state::xrp_collateral_principal();
    let xrp_config = read_state(|s| s.get_collateral_config(&xrp_collateral_type).cloned())
        .ok_or_else(|| {
            ProtocolError::GenericError(
                "XRP collateral must be registered before ckDOGE can copy its parameters"
                    .to_string(),
            )
        })?;
    let ckdoge_ledger_canister_id = Principal::from_text("efmc5-wyaaa-aaaar-qb3wa-cai")
        .expect("ckDOGE ledger canister ID must be valid");

    // Reuse the generic ICRC registration path so it remains the single source
    // of truth for ledger metadata, collateral events, price timers, and the
    // best-effort Stability Pool registration.
    register_icrc_collateral_token(
        rumi_protocol_backend::AddCollateralArg {
            ledger_canister_id: ckdoge_ledger_canister_id,
            price_source: rumi_protocol_backend::state::PriceSource::Xrc {
                base_asset: "DOGE".to_string(),
                base_asset_class: rumi_protocol_backend::state::XrcAssetClass::Cryptocurrency,
                quote_asset: "USD".to_string(),
                quote_asset_class: rumi_protocol_backend::state::XrcAssetClass::FiatCurrency,
            },
            liquidation_ratio: xrp_config.liquidation_ratio.to_f64(),
            borrow_threshold_ratio: xrp_config.borrow_threshold_ratio.to_f64(),
            liquidation_bonus: xrp_config.liquidation_bonus.to_f64(),
            borrowing_fee: xrp_config.borrowing_fee.to_f64(),
            debt_ceiling: xrp_config.debt_ceiling,
            min_vault_debt: xrp_config.min_vault_debt.to_u64(),
            interest_rate_apr: xrp_config.interest_rate_apr.to_f64(),
            // ckDOGE has 8 decimals: 100_000_000 koinu = 1 DOGE.
            min_collateral_deposit: 100_000_000,
            display_color: Some("#C2A633".to_string()),
            redemption_fee_floor: Some(xrp_config.redemption_fee_floor.to_f64()),
            redemption_fee_ceiling: Some(xrp_config.redemption_fee_ceiling.to_f64()),
            redemption_tier: Some(xrp_config.redemption_tier),
        },
        Some(IcrcCollateralRiskParameters {
            liquidation_ratio: xrp_config.liquidation_ratio,
            borrow_threshold_ratio: xrp_config.borrow_threshold_ratio,
            liquidation_bonus: xrp_config.liquidation_bonus,
            borrowing_fee: xrp_config.borrowing_fee,
            interest_rate_apr: xrp_config.interest_rate_apr,
            redemption_fee_floor: xrp_config.redemption_fee_floor,
            redemption_fee_ceiling: xrp_config.redemption_fee_ceiling,
            recovery_target_cr: xrp_config.recovery_target_cr,
            recovery_borrowing_fee: xrp_config.recovery_borrowing_fee,
            recovery_interest_rate_apr: xrp_config.recovery_interest_rate_apr,
            healthy_cr: xrp_config.healthy_cr,
            rate_curve: xrp_config.rate_curve,
            min_xrc_sources: xrp_config.min_xrc_sources,
        }),
    )
    .await
}

/// Register mainnet ckSOL as ordinary ICRC collateral. Risk terms are copied
/// from the current live ckETH configuration, while token precision and the
/// XRC pair are ckSOL-specific. Repeated calls are a no-op once the fixed
/// ledger principal is present.
#[candid_method(update)]
#[update]
async fn register_cksol_collateral() -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    if caller == Principal::anonymous() || !read_state(|s| s.developer_principal == caller) {
        return Err(ProtocolError::GenericError(
            "Only the developer can register ckSOL collateral".to_string(),
        ));
    }

    let cksol_ledger = rumi_protocol_backend::cksol::ledger_principal();
    if read_state(|s| s.collateral_configs.contains_key(&cksol_ledger)) {
        return Ok(());
    }

    let cketh_ledger = Principal::from_text("ss2fx-dyaaa-aaaar-qacoq-cai")
        .expect("ckETH ledger principal is valid");
    let cketh = read_state(|s| s.get_collateral_config(&cketh_ledger).cloned())
        .ok_or_else(|| ProtocolError::GenericError("ckETH collateral must be registered before ckSOL".into()))?;
    if cketh.decimals != 18 {
        return Err(ProtocolError::GenericError(format!(
            "ckETH collateral has unexpected precision {} (expected 18)",
            cketh.decimals
        )));
    }
    let min_collateral_deposit = rumi_protocol_backend::cksol::convert_minimum_deposit(
        cketh.min_collateral_deposit,
        cketh.decimals,
        rumi_protocol_backend::cksol::CKSOL_DECIMALS,
    )
    .map_err(ProtocolError::GenericError)?;

    // Use the existing registration path's live ledger metadata handling, but
    // fail closed if the fixed ckSOL ledger ever advertises a different
    // precision than its verified contract.
    let decimals_result: Result<(u8,), _> = ic_cdk::call(cksol_ledger, "icrc1_decimals", ()).await;
    match decimals_result {
        Ok((9,)) => {}
        Ok((decimals,)) => {
            return Err(ProtocolError::GenericError(format!(
                "ckSOL ledger advertises unexpected precision {decimals} (expected 9)"
            )));
        }
        Err((code, message)) => {
            return Err(ProtocolError::GenericError(format!(
                "Failed to query ckSOL decimals: {code:?} {message}"
            )));
        }
    }

    register_icrc_collateral_token(
        rumi_protocol_backend::AddCollateralArg {
            ledger_canister_id: cksol_ledger,
            price_source: rumi_protocol_backend::state::PriceSource::Xrc {
                base_asset: "SOL".to_string(),
                base_asset_class: rumi_protocol_backend::state::XrcAssetClass::Cryptocurrency,
                quote_asset: "USD".to_string(),
                quote_asset_class: rumi_protocol_backend::state::XrcAssetClass::FiatCurrency,
            },
            liquidation_ratio: cketh.liquidation_ratio.to_f64(),
            borrow_threshold_ratio: cketh.borrow_threshold_ratio.to_f64(),
            liquidation_bonus: cketh.liquidation_bonus.to_f64(),
            borrowing_fee: cketh.borrowing_fee.to_f64(),
            debt_ceiling: cketh.debt_ceiling,
            min_vault_debt: cketh.min_vault_debt.to_u64(),
            interest_rate_apr: cketh.interest_rate_apr.to_f64(),
            min_collateral_deposit,
            display_color: Some("#9945FF".to_string()),
            redemption_fee_floor: Some(cketh.redemption_fee_floor.to_f64()),
            redemption_fee_ceiling: Some(cketh.redemption_fee_ceiling.to_f64()),
            redemption_tier: Some(cketh.redemption_tier),
        },
        Some(IcrcCollateralRiskParameters {
            liquidation_ratio: cketh.liquidation_ratio,
            borrow_threshold_ratio: cketh.borrow_threshold_ratio,
            liquidation_bonus: cketh.liquidation_bonus,
            borrowing_fee: cketh.borrowing_fee,
            interest_rate_apr: cketh.interest_rate_apr,
            redemption_fee_floor: cketh.redemption_fee_floor,
            redemption_fee_ceiling: cketh.redemption_fee_ceiling,
            recovery_target_cr: cketh.recovery_target_cr,
            recovery_borrowing_fee: cketh.recovery_borrowing_fee,
            recovery_interest_rate_apr: cketh.recovery_interest_rate_apr,
            healthy_cr: cketh.healthy_cr,
            rate_curve: cketh.rate_curve,
            min_xrc_sources: cketh.min_xrc_sources,
        }),
    )
    .await
}

#[candid_method(update)]
#[update]
fn set_cksol_relay_budget(budget: u64) -> Result<(), String> {
    rumi_protocol_backend::cksol::set_budget(ic_cdk::caller(), budget)
}

#[candid_method(query)]
#[query]
fn get_cksol_relay_budget() -> u64 {
    rumi_protocol_backend::cksol::budget()
}

#[candid_method(query)]
#[candid_method(query)]
#[query]
fn get_cksol_payment_quote() -> rumi_protocol_backend::cksol_paid::CkSolPaymentQuote {
    rumi_protocol_backend::cksol_paid::quote()
}
#[candid_method(query)]
#[query]
fn get_cksol_icp_terms() -> rumi_protocol_backend::cksol_icp_paid::CkSolIcpTerms { rumi_protocol_backend::cksol_icp_paid::terms() }
#[candid_method(query)]
#[query]
fn get_cksol_icp_payment(owner: Principal) -> Option<rumi_protocol_backend::cksol_icp_paid::CkSolIcpPayment> { rumi_protocol_backend::cksol_icp_paid::payment(owner) }
#[candid_method(update)]
#[update]
async fn start_cksol_deposit_with_icp(sequence:u64, max_deposit_e8s:u64, rate_permyriad:u64, rate_timestamp_seconds:u64, ledger_fee_e8s:u64) -> Result<rumi_protocol_backend::cksol_icp_paid::CkSolIcpPayment,String> { rumi_protocol_backend::cksol_icp_paid::start(ic_cdk::caller(),sequence,max_deposit_e8s,rate_permyriad,rate_timestamp_seconds,ledger_fee_e8s).await }
#[candid_method(update)]
#[update]
async fn reconcile_cksol_icp_funding_from_block(sequence: u64, candidate_block_index: u64) -> Result<rumi_protocol_backend::cksol_icp_paid::CkSolIcpPayment, String> {
    rumi_protocol_backend::cksol_icp_paid::reconcile_funding_from_block(ic_cdk::caller(), sequence, candidate_block_index).await
}

#[candid_method(update)]
#[update]
async fn resume_cksol_icp_payment(sequence:u64) -> Result<rumi_protocol_backend::cksol_icp_paid::CkSolIcpPayment,String> { rumi_protocol_backend::cksol_icp_paid::resume(ic_cdk::caller(),sequence).await }
#[candid_method(update)]
#[update]
fn set_cksol_icp_reserve(cycles:u64) -> Result<(),String> { rumi_protocol_backend::cksol_icp_paid::set_reserve(ic_cdk::caller(),cycles) }

#[query]
fn get_cksol_payment(owner: Principal) -> Option<rumi_protocol_backend::cksol_paid::CkSolPayment> {
    rumi_protocol_backend::cksol_paid::payment(owner)
}
#[candid_method(update)]
#[update]
async fn start_cksol_deposit_paid(sequence: u64, max_payment: u64) -> Result<rumi_protocol_backend::cksol_paid::CkSolPayment, String> {
    rumi_protocol_backend::cksol_paid::start_with(ic_cdk::caller(), sequence, max_payment, &rumi_protocol_backend::cksol_paid::IcTransport).await
}
#[candid_method(update)]
#[update]
async fn claim_cksol_cycle_refund(sequence: u64) -> Result<rumi_protocol_backend::cksol_paid::CkSolPayment, String> {
    rumi_protocol_backend::cksol_paid::claim_with(ic_cdk::caller(), sequence, &rumi_protocol_backend::cksol_paid::IcTransport).await
}

#[candid_method(update)]
#[update]
async fn start_cksol_deposit() -> Result<u64, String> {
    rumi_protocol_backend::cksol::start(ic_cdk::caller()).await
}

#[candid_method(query)]
#[query]
fn get_cksol_deposit(owner: Principal) -> Option<rumi_protocol_backend::state::CkSolRelayAttempt> {
    rumi_protocol_backend::cksol::attempt(owner)
}

#[candid_method(update)]
#[update]
async fn clear_cksol_deposit() -> Result<(), String> {
    rumi_protocol_backend::cksol::clear(ic_cdk::caller()).await
}

/// Bind a deposit id observed by an operator to a retained unknown relay
/// attempt. This only changes reconciliation state; it never calls the minter
/// and cannot mint, spend cycles, or choose a different owner/subaccount.
#[candid_method(update)]
#[update]
fn recover_cksol_deposit_id(owner: Principal, deposit_id: u64) -> Result<(), String> {
    rumi_protocol_backend::cksol::bind_observed_id(ic_cdk::caller(), owner, deposit_id)
}

/// One-time (idempotent) admin backfill of `CollateralConfig.symbol` for
/// collaterals registered before that field existed. Wallet consent messages
/// (ICRC-21) name the collateral by this symbol; without it they fall back to a
/// generic label instead of the correct token name. For each ICRC-custodied
/// collateral whose symbol is currently `None`, queries `icrc1_symbol` from its
/// ledger; native-XRP (synthetic ledger key, no real ledger) is set to "XRP"
/// directly. Records an `UpdateCollateralConfig` event per fill so the change is
/// replay-safe. Safe to call repeatedly — already-populated symbols are left
/// untouched, and a ledger that fails to answer is skipped (fill it on a later
/// call). Returns the (collateral_type, symbol) pairs it populated this call.
#[candid_method(update)]
#[update]
async fn backfill_collateral_symbols() -> Result<Vec<(Principal, String)>, ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can backfill collateral symbols".to_string(),
        ));
    }

    // Snapshot the collaterals still missing a symbol: (principal, is_native_xrp).
    let missing: Vec<(Principal, bool)> = read_state(|s| {
        s.collateral_configs
            .iter()
            .filter(|(_, cfg)| cfg.symbol.is_none())
            .map(|(ct, cfg)| (*ct, cfg.is_native_xrp()))
            .collect()
    });

    let mut filled: Vec<(Principal, String)> = Vec::new();
    for (ct, is_native_xrp) in missing {
        // Native-XRP uses a synthetic ledger key — there is no ICRC ledger to
        // query, so its symbol is known statically.
        let symbol = if is_native_xrp {
            "XRP".to_string()
        } else {
            match ic_cdk::call::<(), (String,)>(ct, "icrc1_symbol", ()).await {
                Ok((s,)) => s,
                Err((code, msg)) => {
                    log!(INFO, "[backfill_collateral_symbols] WARNING: icrc1_symbol from {} failed: {:?} {} — leaving unset", ct, code, msg);
                    continue;
                }
            }
        };

        // Re-read fresh under the mutate; only fill if still empty. Idempotent,
        // and safe against a concurrent config edit across the await point.
        let did_fill = mutate_state(|s| match s.collateral_configs.get(&ct) {
            Some(cfg) if cfg.symbol.is_none() => {
                let mut updated = cfg.clone();
                updated.symbol = Some(symbol.clone());
                event::record_update_collateral_config(s, ct, updated);
                true
            }
            _ => false,
        });
        if did_fill {
            filled.push((ct, symbol));
        }
    }

    log!(
        INFO,
        "[backfill_collateral_symbols] filled {} collateral symbol(s)",
        filled.len()
    );
    Ok(filled)
}

#[candid_method(update)]
#[update]
async fn set_collateral_status(
    collateral_type: Principal,
    status: rumi_protocol_backend::state::CollateralStatus,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can change collateral status".to_string(),
        ));
    }

    let exists = read_state(|s| s.collateral_configs.contains_key(&collateral_type));
    if !exists {
        return Err(ProtocolError::GenericError(
            "Collateral type not found".to_string(),
        ));
    }
    if collateral_type == rumi_protocol_backend::state::xrp_collateral_principal()
        && !matches!(
            status,
            rumi_protocol_backend::state::CollateralStatus::Frozen
                | rumi_protocol_backend::state::CollateralStatus::Deprecated
        )
    {
        xrp_require_production_schnorr_key()?;
    }

    mutate_state(|s| {
        event::record_update_collateral_status(s, collateral_type, status);
    });

    log!(
        INFO,
        "[set_collateral_status] Collateral {} status set to {:?}",
        collateral_type,
        status
    );
    Ok(())
}

/// Wave-14a CDP-14 follow-up: set the per-collateral XRC source-count floor
/// override. `None` clears the override and the collateral inherits the
/// global floor (`State.min_xrc_sources_used`, default 3). `Some(0)` is a
/// per-collateral kill switch (matches the global semantics).
///
/// Use case: collaterals whose underlying asset has genuinely thin CEX
/// coverage on XRC (e.g. XAUT, listed on only a handful of exchanges)
/// chronically fall short of the strict floor=3 gate even when XRC is
/// healthy. Dropping the floor to 2 for those specific assets stops the
/// rejection-event flood without weakening the gate for the rest.
#[candid_method(update)]
#[update]
async fn set_collateral_min_xrc_sources(
    collateral_type: Principal,
    min_xrc_sources: Option<u32>,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can change collateral min XRC sources".to_string(),
        ));
    }

    // Sanity guard: anything above ~10 is meaningless given XRC's CEX panel size
    // and would just freeze the collateral's price. Refuse rather than let a typo
    // create a denial-of-service on a specific asset.
    if let Some(n) = min_xrc_sources {
        if n > 10 {
            return Err(ProtocolError::GenericError(format!(
                "min_xrc_sources={} exceeds the practical cap of 10",
                n
            )));
        }
    }

    let exists = read_state(|s| s.collateral_configs.contains_key(&collateral_type));
    if !exists {
        return Err(ProtocolError::GenericError(
            "Collateral type not found".to_string(),
        ));
    }

    mutate_state(|s| {
        event::record_set_collateral_min_xrc_sources(s, collateral_type, min_xrc_sources);
    });

    log!(
        INFO,
        "[set_collateral_min_xrc_sources] Collateral {} min_xrc_sources set to {:?} (None=inherit global)",
        collateral_type,
        min_xrc_sources
    );
    Ok(())
}

#[candid_method(update)]
#[update]
async fn set_collateral_debt_ceiling(
    collateral_type: Principal,
    debt_ceiling: u64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can change debt ceiling".to_string(),
        ));
    }

    let exists = read_state(|s| s.collateral_configs.contains_key(&collateral_type));
    if !exists {
        return Err(ProtocolError::GenericError(
            "Collateral type not found".to_string(),
        ));
    }
    mutate_state(|s| {
        if let Some(config) = s.collateral_configs.get_mut(&collateral_type) {
            config.debt_ceiling = debt_ceiling;
        }
    });

    log!(
        INFO,
        "[set_collateral_debt_ceiling] Collateral {} debt ceiling set to {}",
        collateral_type,
        debt_ceiling
    );
    Ok(())
}

/// Set the LST haircut for a collateral type that uses LstWrapped price source.
/// Haircut is a decimal: 0.07 = 7%, range 0.0–0.50.
#[candid_method(update)]
#[update]
async fn set_lst_haircut(collateral_type: Principal, haircut: f64) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can set LST haircut".to_string(),
        ));
    }

    rumi_protocol_backend::validate_f64_inclusive("haircut", haircut, 0.0, 0.50)
        .map_err(ProtocolError::GenericError)?;

    mutate_state(|s| {
        if let Some(config) = s.collateral_configs.get_mut(&collateral_type) {
            match &mut config.price_source {
                rumi_protocol_backend::state::PriceSource::LstWrapped { haircut: h, .. } => {
                    *h = haircut;
                    log!(
                        INFO,
                        "[set_lst_haircut] Collateral {} haircut set to {}",
                        collateral_type,
                        haircut
                    );
                }
                _ => {
                    log!(
                        INFO,
                        "[set_lst_haircut] Collateral {} is not LstWrapped, ignoring",
                        collateral_type
                    );
                }
            }
        }
    });

    Ok(())
}

/// Set the liquidation ratio for a specific collateral type (developer only).
/// e.g. 1.25 = 125%. Must be strictly less than borrow_threshold_ratio.
#[candid_method(update)]
#[update]
async fn set_collateral_liquidation_ratio(
    collateral_type: Principal,
    liquidation_ratio: f64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set liquidation ratio".to_string(),
        ));
    }
    if !liquidation_ratio.is_finite() || liquidation_ratio <= 1.0 || liquidation_ratio > 5.0 {
        return Err(ProtocolError::GenericError(format!(
            "liquidation_ratio ({}) must be a finite number > 1.0 and ≤ 5.0",
            liquidation_ratio
        )));
    }
    let (borrow_threshold, liquidation_bonus) = read_state(|s| {
        s.collateral_configs
            .get(&collateral_type)
            .map(|c| (c.borrow_threshold_ratio, c.liquidation_bonus))
    })
    .ok_or_else(|| ProtocolError::GenericError("Unknown collateral type".to_string()))?;
    let ratio =
        Ratio::from(Decimal::try_from(liquidation_ratio).map_err(|_| {
            ProtocolError::GenericError("Invalid liquidation_ratio value".to_string())
        })?);
    rumi_protocol_backend::state::validate_liquidation_risk_order(
        ratio,
        borrow_threshold,
        liquidation_bonus,
    )
    .map_err(ProtocolError::GenericError)?;
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_collateral_liquidation_ratio(
            s,
            collateral_type,
            ratio,
        );
    });
    log!(
        INFO,
        "[set_collateral_liquidation_ratio] collateral={}, liquidation_ratio={}",
        collateral_type,
        liquidation_ratio
    );
    Ok(())
}

/// Set the borrow threshold ratio for a specific collateral type (developer only).
/// e.g. 1.55 = 155%. Must be strictly greater than liquidation_ratio
/// and strictly less than healthy_cr if healthy_cr is set.
#[candid_method(update)]
#[update]
async fn set_collateral_borrow_threshold(
    collateral_type: Principal,
    borrow_threshold_ratio: f64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set borrow threshold".to_string(),
        ));
    }
    if !borrow_threshold_ratio.is_finite()
        || borrow_threshold_ratio <= 1.0
        || borrow_threshold_ratio > 5.0
    {
        return Err(ProtocolError::GenericError(format!(
            "borrow_threshold_ratio ({}) must be a finite number > 1.0 and ≤ 5.0",
            borrow_threshold_ratio
        )));
    }
    let (liq_ratio, healthy_cr, liquidation_bonus) = read_state(|s| {
        s.collateral_configs
            .get(&collateral_type)
            .map(|c| {
                (
                    c.liquidation_ratio,
                    c.healthy_cr.map(|r| r.to_f64()),
                    c.liquidation_bonus,
                )
            })
            .unwrap_or((Ratio::default(), None, Ratio::default()))
    });
    let exists = read_state(|s| s.collateral_configs.contains_key(&collateral_type));
    if !exists {
        return Err(ProtocolError::GenericError(
            "Unknown collateral type".to_string(),
        ));
    }
    let ratio = Ratio::from(Decimal::try_from(borrow_threshold_ratio).map_err(|_| {
        ProtocolError::GenericError("Invalid borrow_threshold_ratio value".to_string())
    })?);
    rumi_protocol_backend::state::validate_liquidation_risk_order(
        liq_ratio,
        ratio,
        liquidation_bonus,
    )
    .map_err(ProtocolError::GenericError)?;
    if let Some(hcr) = healthy_cr {
        if borrow_threshold_ratio >= hcr {
            return Err(ProtocolError::GenericError(format!(
                "borrow_threshold_ratio ({}) must be strictly less than healthy_cr ({})",
                borrow_threshold_ratio, hcr
            )));
        }
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_collateral_borrow_threshold(
            s,
            collateral_type,
            ratio,
        );
    });
    log!(
        INFO,
        "[set_collateral_borrow_threshold] collateral={}, borrow_threshold_ratio={}",
        collateral_type,
        borrow_threshold_ratio
    );
    Ok(())
}

/// Set the liquidation bonus for a specific collateral type (developer only).
/// e.g. 1.10 = 10% bonus. Range 1.0–1.5.
#[candid_method(update)]
#[update]
async fn set_collateral_liquidation_bonus(
    collateral_type: Principal,
    liquidation_bonus: f64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set liquidation bonus".to_string(),
        ));
    }
    rumi_protocol_backend::validate_f64_inclusive("liquidation_bonus", liquidation_bonus, 1.0, 1.5)
        .map_err(ProtocolError::GenericError)?;
    let ratio =
        Ratio::from(Decimal::try_from(liquidation_bonus).map_err(|_| {
            ProtocolError::GenericError("Invalid liquidation_bonus value".to_string())
        })?);
    let risk_pair = read_state(|s| {
        s.collateral_configs
            .get(&collateral_type)
            .map(|config| (config.liquidation_ratio, config.borrow_threshold_ratio))
    })
    .ok_or_else(|| ProtocolError::GenericError("Unknown collateral type".to_string()))?;
    rumi_protocol_backend::state::validate_liquidation_risk_order(
        risk_pair.0,
        risk_pair.1,
        ratio,
    )
    .map_err(ProtocolError::GenericError)?;
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_collateral_liquidation_bonus(
            s,
            collateral_type,
            ratio,
        );
    });
    log!(
        INFO,
        "[set_collateral_liquidation_bonus] collateral={}, liquidation_bonus={}",
        collateral_type,
        liquidation_bonus
    );
    Ok(())
}

/// Set the minimum vault debt (dust threshold) for a specific collateral type (developer only).
/// `min_vault_debt` is in icUSD e8s.
#[candid_method(update)]
#[update]
async fn set_collateral_min_vault_debt(
    collateral_type: Principal,
    min_vault_debt: u64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set min vault debt".to_string(),
        ));
    }
    let exists = read_state(|s| s.collateral_configs.contains_key(&collateral_type));
    if !exists {
        return Err(ProtocolError::GenericError(
            "Unknown collateral type".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_collateral_min_vault_debt(
            s,
            collateral_type,
            min_vault_debt,
        );
    });
    log!(
        INFO,
        "[set_collateral_min_vault_debt] collateral={}, min_vault_debt={}",
        collateral_type,
        min_vault_debt
    );
    Ok(())
}

/// Set the ledger fee for a specific collateral type (developer only).
/// `ledger_fee` is in the collateral token's native units.
/// Note: the backend also auto-syncs this from BadFee errors during transfers.
#[candid_method(update)]
#[update]
async fn set_collateral_ledger_fee(
    collateral_type: Principal,
    ledger_fee: u64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set ledger fee".to_string(),
        ));
    }
    let exists = read_state(|s| s.collateral_configs.contains_key(&collateral_type));
    if !exists {
        return Err(ProtocolError::GenericError(
            "Unknown collateral type".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_collateral_ledger_fee(
            s,
            collateral_type,
            ledger_fee,
        );
    });
    log!(
        INFO,
        "[set_collateral_ledger_fee] collateral={}, ledger_fee={}",
        collateral_type,
        ledger_fee
    );
    Ok(())
}

/// Set the redemption fee floor for a specific collateral type (developer only).
/// e.g. 0.005 = 0.5%. Must be ≤ redemption_fee_ceiling.
#[candid_method(update)]
#[update]
async fn set_collateral_redemption_fee_floor(
    collateral_type: Principal,
    redemption_fee_floor: f64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set redemption fee floor".to_string(),
        ));
    }
    rumi_protocol_backend::validate_f64_inclusive(
        "redemption_fee_floor",
        redemption_fee_floor,
        0.0,
        0.10,
    )
    .map_err(ProtocolError::GenericError)?;
    let ceiling = read_state(|s| {
        s.collateral_configs
            .get(&collateral_type)
            .map(|c| c.redemption_fee_ceiling.to_f64())
    });
    let ceiling = match ceiling {
        Some(c) => c,
        None => {
            return Err(ProtocolError::GenericError(
                "Unknown collateral type".to_string(),
            ))
        }
    };
    if redemption_fee_floor > ceiling {
        return Err(ProtocolError::GenericError(format!(
            "redemption_fee_floor ({}) must be ≤ redemption_fee_ceiling ({})",
            redemption_fee_floor, ceiling
        )));
    }
    let ratio = Ratio::from(Decimal::try_from(redemption_fee_floor).map_err(|_| {
        ProtocolError::GenericError("Invalid redemption_fee_floor value".to_string())
    })?);
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_collateral_redemption_fee_floor(
            s,
            collateral_type,
            ratio,
        );
    });
    log!(
        INFO,
        "[set_collateral_redemption_fee_floor] collateral={}, redemption_fee_floor={}",
        collateral_type,
        redemption_fee_floor
    );
    Ok(())
}

/// Set the redemption fee ceiling for a specific collateral type (developer only).
/// e.g. 0.05 = 5%. Must be ≥ redemption_fee_floor. Range 0.0–0.50.
#[candid_method(update)]
#[update]
async fn set_collateral_redemption_fee_ceiling(
    collateral_type: Principal,
    redemption_fee_ceiling: f64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set redemption fee ceiling".to_string(),
        ));
    }
    rumi_protocol_backend::validate_f64_inclusive(
        "redemption_fee_ceiling",
        redemption_fee_ceiling,
        0.0,
        0.50,
    )
    .map_err(ProtocolError::GenericError)?;
    let floor = read_state(|s| {
        s.collateral_configs
            .get(&collateral_type)
            .map(|c| c.redemption_fee_floor.to_f64())
    });
    let floor = match floor {
        Some(f) => f,
        None => {
            return Err(ProtocolError::GenericError(
                "Unknown collateral type".to_string(),
            ))
        }
    };
    if redemption_fee_ceiling < floor {
        return Err(ProtocolError::GenericError(format!(
            "redemption_fee_ceiling ({}) must be ≥ redemption_fee_floor ({})",
            redemption_fee_ceiling, floor
        )));
    }
    let ratio = Ratio::from(Decimal::try_from(redemption_fee_ceiling).map_err(|_| {
        ProtocolError::GenericError("Invalid redemption_fee_ceiling value".to_string())
    })?);
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_collateral_redemption_fee_ceiling(
            s,
            collateral_type,
            ratio,
        );
    });
    log!(
        INFO,
        "[set_collateral_redemption_fee_ceiling] collateral={}, redemption_fee_ceiling={}",
        collateral_type,
        redemption_fee_ceiling
    );
    Ok(())
}

/// Set the minimum collateral deposit for a specific collateral type (developer only).
/// `min_collateral_deposit` is in the collateral token's native units.
#[candid_method(update)]
#[update]
async fn set_collateral_min_deposit(
    collateral_type: Principal,
    min_collateral_deposit: u64,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set min collateral deposit".to_string(),
        ));
    }
    let exists = read_state(|s| s.collateral_configs.contains_key(&collateral_type));
    if !exists {
        return Err(ProtocolError::GenericError(
            "Unknown collateral type".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_collateral_min_deposit(
            s,
            collateral_type,
            min_collateral_deposit,
        );
    });
    log!(
        INFO,
        "[set_collateral_min_deposit] collateral={}, min_collateral_deposit={}",
        collateral_type,
        min_collateral_deposit
    );
    Ok(())
}

/// Set the display color (hex) for a collateral type, used by frontend (developer only).
/// Pass None to clear.
#[candid_method(update)]
#[update]
async fn set_collateral_display_color(
    collateral_type: Principal,
    display_color: Option<String>,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only the developer principal can set display color".to_string(),
        ));
    }
    if let Some(ref c) = display_color {
        if !c.starts_with('#') || (c.len() != 4 && c.len() != 7 && c.len() != 9) {
            return Err(ProtocolError::GenericError(
                "display_color must be a hex color like #RGB, #RRGGBB, or #RRGGBBAA".to_string(),
            ));
        }
    }
    let exists = read_state(|s| s.collateral_configs.contains_key(&collateral_type));
    if !exists {
        return Err(ProtocolError::GenericError(
            "Unknown collateral type".to_string(),
        ));
    }
    mutate_state(|s| {
        rumi_protocol_backend::event::record_set_collateral_display_color(
            s,
            collateral_type,
            display_color.clone(),
        );
    });
    log!(
        INFO,
        "[set_collateral_display_color] collateral={}, display_color={:?}",
        collateral_type,
        display_color
    );
    Ok(())
}

#[candid_method(query)]
#[query]
fn get_collateral_config(
    collateral_type: Principal,
) -> Option<rumi_protocol_backend::state::CollateralConfig> {
    read_state(|s| {
        s.get_collateral_config(&collateral_type)
            .cloned()
            .map(|mut config| {
                // Always compute recovery_target_cr from the formula rather than returning
                // the cached value, which may be stale if the multiplier changed after config creation.
                config.recovery_target_cr =
                    config.borrow_threshold_ratio * s.recovery_cr_multiplier;
                config
            })
    })
}

#[candid_method(query)]
#[query]
fn get_supported_collateral_types(
) -> Vec<(Principal, rumi_protocol_backend::state::CollateralStatus)> {
    read_state(|s| s.supported_collateral_types())
}

/// Returns per-collateral aggregate totals (collateral amount, debt, vault count).
/// O(collateral_types × vaults_per_type) but computed on-canister — returns a tiny response
/// instead of transferring all vault data to the caller.
#[candid_method(query)]
#[query]
fn get_collateral_totals() -> Vec<CollateralTotals> {
    read_state(|s| {
        s.collateral_configs
            .iter()
            // Keep wind-down collateral observable until its final vault is
            // closed, then remove it from the explorer's collateral surface.
            .filter(|(ct, _)| !s.is_retired_sunset_collateral(ct))
            .map(|(ct, config)| {
                let vault_count = s
                    .collateral_to_vault_ids
                    .get(ct)
                    .map(|ids| ids.len() as u64)
                    .unwrap_or(0);
                CollateralTotals {
                    collateral_type: *ct,
                    symbol: config
                        .display_color
                        .as_ref()
                        .map(|_| String::new()) // placeholder — symbol fetched from ledger by frontend
                        .unwrap_or_default(),
                    decimals: config.decimals,
                    total_collateral: s.total_collateral_for(ct),
                    total_debt: s.total_debt_for_collateral(ct).to_u64(),
                    vault_count,
                    price: config.last_price.unwrap_or(0.0),
                }
            })
            .collect()
    })
}

/// Update any per-collateral parameter (developer only).
/// Replaces the entire CollateralConfig for the given collateral type.
/// Use `get_collateral_config` to fetch the current config, modify fields, then pass back.
#[candid_method(update)]
#[update]
async fn update_collateral_config(
    collateral_type: Principal,
    config: rumi_protocol_backend::state::CollateralConfig,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can update collateral config".to_string(),
        ));
    }

    let exists = read_state(|s| s.collateral_configs.contains_key(&collateral_type));
    if !exists {
        return Err(ProtocolError::GenericError(
            "Collateral type not found".to_string(),
        ));
    }

    // Ensure the ledger_canister_id in the config matches the collateral_type key
    if config.ledger_canister_id != collateral_type {
        return Err(ProtocolError::GenericError(
            "ledger_canister_id in config must match collateral_type".to_string(),
        ));
    }
    let configured_xrp_key = read_state(|s| s.xrp_schnorr_key_name.clone());
    rumi_protocol_backend::state::validate_xrp_launch_config_update(
        collateral_type,
        &config,
        &configured_xrp_key,
    )?;

    mutate_state(|s| {
        event::record_update_collateral_config(s, collateral_type, config);
    });

    log!(
        INFO,
        "[update_collateral_config] Updated config for collateral {}",
        collateral_type
    );
    Ok(())
}

/// Admin correction of vault collateral amount (developer only).
/// Used to fix vault state that was inflated/deflated by bugs.
/// Records an on-chain event for full auditability.
#[candid_method(update)]
#[update]
async fn admin_correct_vault_collateral(
    vault_id: u64,
    new_collateral_amount: u64,
    reason: String,
) -> Result<(), ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can correct vault collateral".to_string(),
        ));
    }

    if read_state(|s| s.has_pending_nicp_claim(vault_id)) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "Vault collateral is reserved by a protocol-controlled nICP redemption claim".into(),
        ));
    }
    if read_state(|s| s.xrpl_icusd.vault_has_open_operation(vault_id)) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "Vault has an open XRPL icUSD operation; collateral corrections are refused until it settles".into(),
        ));
    }

    let old_amount = read_state(|s| {
        s.vault_id_to_vaults
            .get(&vault_id)
            .map(|v| v.collateral_amount)
            .ok_or(ProtocolError::GenericError(format!(
                "Vault #{} not found",
                vault_id
            )))
    })?;

    // Safety: only allow downward corrections. Reducing collateral is conservative
    // (protects protocol solvency). Increasing collateral could let someone borrow
    // against phantom value — if collateral was under-reported, the safe fix is for
    // the user to deposit more.
    if new_collateral_amount > old_amount {
        return Err(ProtocolError::GenericError(format!(
            "Admin corrections can only reduce collateral (current: {}, requested: {}). \
                 To increase collateral, the vault owner should deposit more.",
            old_amount, new_collateral_amount
        )));
    }

    mutate_state(|s| {
        event::record_admin_vault_correction(
            s,
            vault_id,
            old_amount,
            new_collateral_amount,
            reason.clone(),
        );
    });

    log!(
        INFO,
        "[admin_correct_vault_collateral] Vault #{}: {} -> {} raw units. Reason: {}",
        vault_id,
        old_amount,
        new_collateral_amount,
        reason
    );
    Ok(())
}

/// Treasury sweeps are held until shared-account liabilities and ambiguous
/// outbound sweep transfers have durable accounting and recovery.
#[update]
async fn admin_sweep_to_treasury(_reason: String) -> Result<u64, ProtocolError> {
    Err(ProtocolError::GenericError(
        "ICP treasury sweep is disabled until shared-account liabilities and ambiguous outbound sweeps are durably accounted".to_string(),
    ))
}

#[cfg(test)]
mod admin_icp_treasury_sweep_gate_tests {
    use super::{admin_sweep_to_treasury, ProtocolError};

    #[test]
    fn admin_sweep_endpoint_is_fail_closed() {
        let result = futures::executor::block_on(admin_sweep_to_treasury("test".into()));

        assert!(matches!(
            result,
            Err(ProtocolError::GenericError(message))
                if message.contains("disabled")
                    && message.contains("shared-account liabilities")
        ));
    }
}

// ── Admin Debt Correction ─────────────────────────────────────────────────

#[derive(CandidType, Deserialize)]
struct VaultDebtCorrection {
    vault_id: u64,
    correct_borrowed_e8s: u64,
    correct_accrued_interest_e8s: u64,
}

/// Admin-only: correct vault debt amounts that were inflated by replay interest drift.
/// Records an auditable event for each correction.
#[update]
#[candid_method(update)]
fn admin_correct_vault_debts(
    corrections: Vec<VaultDebtCorrection>,
) -> Result<String, ProtocolError> {
    let caller = ic_cdk::caller();
    let is_developer = read_state(|s| s.developer_principal == caller);
    if !is_developer {
        return Err(ProtocolError::GenericError(
            "Only developer can correct vault debts".to_string(),
        ));
    }

    if read_state(|s| corrections.iter().any(|c| s.has_pending_nicp_claim(c.vault_id))) {
        return Err(ProtocolError::TemporarilyUnavailable(
            "Debt corrections are disabled for protocol-controlled nICP redemption claims".into(),
        ));
    }

    let now = ic_cdk::api::time();
    let mut results = Vec::new();

    mutate_state(|s| {
        for c in &corrections {
            // XRPL icUSD lane: a vault with an exclusion, accrual freeze or open XRPL
            // operation holds a saved debt/interest snapshot; rewriting its debt here
            // would desynchronise the pending settlement. Refuse.
            if s.xrpl_icusd.vault_has_open_operation(c.vault_id) {
                results.push(format!(
                    "vault#{}: REFUSED (unresolved XRPL icUSD operation)",
                    c.vault_id
                ));
                continue;
            }
            if let Some(vault) = s.vault_id_to_vaults.get_mut(&c.vault_id) {
                let old_borrowed = vault.borrowed_icusd_amount.0;
                let old_accrued = vault.accrued_interest.0;
                vault.borrowed_icusd_amount = ICUSD::new(c.correct_borrowed_e8s);
                vault.accrued_interest = ICUSD::new(c.correct_accrued_interest_e8s);

                rumi_protocol_backend::storage::record_event(&Event::AdminDebtCorrection {
                    vault_id: c.vault_id,
                    old_borrowed,
                    new_borrowed: c.correct_borrowed_e8s,
                    old_accrued,
                    new_accrued: c.correct_accrued_interest_e8s,
                    timestamp: Some(now),
                });

                results.push(format!(
                    "vault#{}: borrowed {}→{}, accrued {}→{}",
                    c.vault_id,
                    old_borrowed,
                    c.correct_borrowed_e8s,
                    old_accrued,
                    c.correct_accrued_interest_e8s
                ));

                // Wave-8b LIQ-002: admin correction changes debt → re-key.
                s.reindex_vault_cr(c.vault_id);
            } else {
                results.push(format!("vault#{}: NOT FOUND", c.vault_id));
            }
        }
    });

    log!(
        INFO,
        "[admin_correct_vault_debts] Applied {} corrections",
        results.len()
    );
    Ok(results.join("\n"))
}

// ICRC-21 Consent Message (delegates to icrc21 module)
#[update]
fn icrc21_canister_call_consent_message(
    request: rumi_protocol_backend::icrc21::ConsentMessageRequest,
) -> rumi_protocol_backend::icrc21::Icrc21ConsentMessageResult {
    rumi_protocol_backend::icrc21::icrc21_canister_call_consent_message(request)
}

// ICRC-28 Trusted Origins
#[query]
fn icrc28_trusted_origins() -> rumi_protocol_backend::icrc21::Icrc28TrustedOriginsResponse {
    rumi_protocol_backend::icrc21::icrc28_trusted_origins()
}

// ICRC-10 Supported Standards
#[query]
fn icrc10_supported_standards() -> Vec<rumi_protocol_backend::icrc21::StandardRecord> {
    rumi_protocol_backend::icrc21::icrc10_supported_standards()
}

// Validates the forward, id-cursored, type-filtered scan that backs
// `get_events_forward_filtered` (the rumi_points ingestion endpoint): window
// bounding, global-index tagging, type filtering, and the resume cursor.
#[test]
fn forward_filtered_scan_windows_filters_and_advances_cursor() {
    use std::collections::HashSet;

    let close = |id: u64| Event::CloseVault {
        vault_id: id,
        block_index: None,
        timestamp: Some(100),
    };
    let evs = vec![close(0), close(1), close(2)];
    let count = evs.len() as u64;
    let close_filter: HashSet<EventTypeFilter> = HashSet::from([EventTypeFilter::CloseVault]);
    let borrow_filter: HashSet<EventTypeFilter> = HashSet::from([EventTypeFilter::Borrow]);

    let ids =
        |r: &ForwardFilteredEventsResponse| r.events.iter().map(|(i, _)| *i).collect::<Vec<_>>();

    // Full scan: all three match, tagged with their global indices, caught up.
    let r =
        scan_events_forward_filtered(evs.clone().into_iter(), 0, 10, count, Some(&close_filter));
    assert_eq!(ids(&r), vec![0, 1, 2]);
    assert_eq!(r.next_start, 3);
    assert!(r.reached_end);

    // Bounded window [0,2): only indices 0,1; not yet caught up.
    let r = scan_events_forward_filtered(evs.clone().into_iter(), 0, 2, count, Some(&close_filter));
    assert_eq!(ids(&r), vec![0, 1]);
    assert_eq!(r.next_start, 2);
    assert!(!r.reached_end);

    // Resume from cursor 2: only index 2, then caught up.
    let r =
        scan_events_forward_filtered(evs.clone().into_iter(), 2, 10, count, Some(&close_filter));
    assert_eq!(ids(&r), vec![2]);
    assert_eq!(r.next_start, 3);
    assert!(r.reached_end);

    // A non-matching filter yields no events but still advances the cursor (so a
    // poller never stalls on a quiet range).
    let r = scan_events_forward_filtered(evs.into_iter(), 0, 10, count, Some(&borrow_filter));
    assert!(r.events.is_empty());
    assert_eq!(r.next_start, 3);
    assert!(r.reached_end);

    // A wasm32 cursor that cannot be represented as usize must not be advanced
    // to the apparent end of a log that could still be larger than usize::MAX.
    #[cfg(target_pointer_width = "32")]
    {
        assert_eq!(bounded_forward_event_cursor(u64::MAX, 0, 0), None);
        assert_eq!(
            bounded_forward_event_cursor(u32::MAX as u64, 1, u64::MAX),
            None
        );
        let r = scan_events_forward_filtered(
            vec![close(0)].into_iter(),
            u32::MAX as u64,
            1,
            u64::MAX,
            Some(&close_filter),
        );
        assert!(r.events.is_empty());
        assert_eq!(r.next_start, u32::MAX as u64);
        assert!(!r.reached_end);
    }
}

#[test]
fn paged_event_matches_preserves_newest_first_pages_with_bounded_storage() {
    let source = || vec![10_u8, 11, 12, 13, 14].into_iter();
    let matches_all = |_: &u8| true;

    let (total, page) = collect_paged_event_matches(source, 0, 2, matches_all);
    assert_eq!(total, 5);
    assert_eq!(page, vec![(4, 14), (3, 13)]);

    let (total, page) = collect_paged_event_matches(source, 2, 2, matches_all);
    assert_eq!(total, 5);
    assert_eq!(page, vec![(2, 12), (1, 11)]);

    let (total, page) = collect_paged_event_matches(source, 4, 2, matches_all);
    assert_eq!(total, 5);
    assert_eq!(page, vec![(0, 10)]);

    let (total, page) = collect_paged_event_matches(source, 6, 2, matches_all);
    assert_eq!(total, 5);
    assert!(page.is_empty());

    let only_even = |value: &u8| *value % 2 == 0;
    let (total, page) = collect_paged_event_matches(source, 0, 2, only_even);
    assert_eq!(total, 3);
    assert_eq!(page, vec![(4, 14), (2, 12)]);

    let (total, page) = collect_paged_event_matches(source, 1, 2, only_even);
    assert_eq!(total, 3);
    assert_eq!(page, vec![(2, 12), (0, 10)]);

    let (total, page) = collect_paged_event_matches(source, 0, 0, matches_all);
    assert_eq!(total, 5);
    assert!(page.is_empty());

    let (total, page) = collect_paged_event_matches(source, u64::MAX, 2, matches_all);
    assert_eq!(total, 5);
    assert!(page.is_empty());

    let large_source = || (0_u32..6_001).into_iter();
    let (total, page) = collect_paged_event_matches(large_source, 5_000, 2, |_: &u32| true);
    assert_eq!(total, 6_001);
    assert_eq!(page, vec![(1_000, 1_000), (999, 999)]);
}

// Proves `evm_vault_params` resolves the native price symbol + min CR per chain
// from the compile-time configs, and that Monad (10143) is behavior-preserving
// (still ("MON", 13_000)) while Conflux (71) mirrors the ICP params ("CFX",
// 13_300). Non-EVM / unknown chains error rather than silently defaulting.
#[cfg(test)]
mod chain_vault_param_tests {
    use super::{evm_vault_params, replace_state, State};

    #[test]
    fn evm_vault_params_resolves_per_chain() {
        use rumi_protocol_backend::chains::config::ChainId;
        replace_state(State::default());
        assert_eq!(
            evm_vault_params(ChainId(10143)).unwrap(),
            ("MON", 13_000, 10_000_000, None)
        ); // Monad preserved
        assert_eq!(
            evm_vault_params(ChainId(71)).unwrap(),
            ("CFX", 15_000, 10_000_000, Some(500 * 100_000_000))
        ); // Conflux: 150% open gate + 500-icUSD ceiling
        assert_eq!(
            evm_vault_params(ChainId(1030)).unwrap(),
            ("CFX", 15_000, 10_000_000, Some(500 * 100_000_000))
        ); // Conflux mainnet mirrors testnet risk params
        assert!(evm_vault_params(ChainId(999)).is_err());
    }

    #[test]
    fn ecdsa_key_change_rules() {
        use super::{apply_fresh_ecdsa_key_change_in_state, State};
        use rumi_protocol_backend::chains::config::{
            ChainConfigV3, ChainId, ChainStatus, GasStrategy,
        };

        // A truly fresh rail may select the production key once.
        let mut fresh = State::default();
        assert_eq!(fresh.chains_ecdsa_key_name, "test_key_1");
        assert!(
            apply_fresh_ecdsa_key_change_in_state(&mut fresh, "key_1", false)
                .expect("fresh key change")
        );
        assert_eq!(fresh.chains_ecdsa_key_name, "key_1");
        // Idempotently setting the already-selected key is not a rotation.
        assert!(
            !apply_fresh_ecdsa_key_change_in_state(&mut fresh, "key_1", false)
                .expect("same-key no-op")
        );

        // An unknown key name is rejected (typo/foot-gun guard).
        assert!(apply_fresh_ecdsa_key_change_in_state(&mut fresh, "bogus_key", false).is_err());

        // A Disabled/staged known EVM chain with zero vaults is already setup.
        // Rotation must reject without changing the key or staged row.
        let mut staged = State::default();
        let chain = ChainId(1030);
        staged.multi_chain.chain_configs.insert(
            chain,
            ChainConfigV3 {
                chain_id: chain,
                display_name: "Conflux mainnet staged".into(),
                rpc_endpoints: vec!["https://a.invalid".into(), "https://b.invalid".into()],
                finality_depth: 400,
                gas_strategy: GasStrategy::EvmEip1559 {
                    max_priority_fee_gwei: 1,
                    max_fee_gwei_ceiling: 200,
                },
                chain_native_decimals: 18,
                registered_at_ns: 1,
                status: ChainStatus::Disabled,
                burn_watch_poll_enabled: false,
                min_quorum_providers: Some(2),
            },
        );
        let before_len = staged.multi_chain.chain_configs.len();
        let error = apply_fresh_ecdsa_key_change_in_state(&mut staged, "key_1", false)
            .expect_err("staged chain must make key immutable");
        assert!(format!("{error:?}").contains("any EVM rail setup"));
        assert_eq!(staged.chains_ecdsa_key_name, "test_key_1");
        assert_eq!(staged.multi_chain.chain_configs.len(), before_len);
        let unchanged = staged
            .multi_chain
            .chain_configs
            .get(&chain)
            .expect("staged row preserved");
        assert_eq!(unchanged.status, ChainStatus::Disabled);
        assert_eq!(unchanged.finality_depth, 400);
        assert_eq!(unchanged.rpc_endpoints.len(), 2);

        // Unknown-chain orphan proofs do not pretend the known EVM rail is
        // configured, but the only allowed fresh change clears them anyway.
        let mut orphaned = State::default();
        let orphan_chain = ChainId(999_999);
        orphaned
            .multi_chain
            .hot_wallet_balance_e18
            .insert(orphan_chain, 123);
        orphaned
            .multi_chain
            .hot_wallet_balance_refreshed_at_ns
            .insert(orphan_chain, 456);
        assert!(
            apply_fresh_ecdsa_key_change_in_state(&mut orphaned, "key_1", false)
                .expect("fresh change clears orphan proof")
        );
        assert!(orphaned.multi_chain.hot_wallet_balance_e18.is_empty());
        assert!(orphaned
            .multi_chain
            .hot_wallet_balance_refreshed_at_ns
            .is_empty());

        // Global multi-chain cursors/dedup state can belong to Solana/XRP and
        // are not themselves bound to the EVM threshold key. They must not
        // prevent an otherwise-fresh EVM rail from selecting its initial key.
        let mut native_only = State::default();
        native_only.chain_vault_id_counter = 17;
        native_only
            .multi_chain
            .processed_burn_keys
            .entry(42)
            .or_default()
            .insert("native-chain-proof".into());
        native_only
            .multi_chain
            .settled_settlement_burn_logs
            .insert("native-chain-burn".into());
        assert!(
            apply_fresh_ecdsa_key_change_in_state(&mut native_only, "key_1", false)
                .expect("unrelated native-chain state is not EVM setup")
        );
    }

    #[test]
    fn xrp_schnorr_key_change_rules() {
        use super::validate_xrp_schnorr_key_change;
        assert!(validate_xrp_schnorr_key_change("key_1", false).is_ok());
        assert!(validate_xrp_schnorr_key_change("test_key_1", false).is_ok());
        assert!(validate_xrp_schnorr_key_change("bogus_key", false).is_err());
        assert!(validate_xrp_schnorr_key_change("key_1", true).is_err());
    }
}

/// Pins the EIP-712 domain-binding prerequisite for `open_chain_vault_evm`.
/// `verify_intent_ctx` resolves the bound
/// `chain_contracts` entry BEFORE it ever calls `eip712::verify_intent` (the
/// contract address is the EIP-712 domain separator, so it has to be resolved
/// first), so an unbound chain rejects with "no contract set" on ANY
/// signature. Passing this prerequisite is not sufficient for Conflux mainnet:
/// the authoritative bounded public-risk predicate is enforced before nonce
/// consumption and again after the custody-derivation await.
#[cfg(test)]
mod evm_open_public_gate_tests {
    use super::{
        enforce_evm_withdrawal_floor, enforce_evm_withdrawal_remainder_floor,
        ensure_evm_open_admission, replace_state, verify_intent_ctx, State,
    };
    use rumi_protocol_backend::chains::config::{ChainConfigV3, ChainId, ChainStatus, GasStrategy};
    use rumi_protocol_backend::chains::evm::eip712::{IntentAction, VaultIntent};

    const CFX_MAINNET: ChainId = ChainId(1030);

    fn registered_chain_config() -> ChainConfigV3 {
        ChainConfigV3 {
            chain_id: CFX_MAINNET,
            display_name: "Conflux mainnet".to_string(),
            rpc_endpoints: vec!["https://evm.confluxrpc.com".to_string()],
            finality_depth: 400,
            gas_strategy: GasStrategy::EvmEip1559 {
                max_priority_fee_gwei: 1,
                max_fee_gwei_ceiling: 100,
            },
            chain_native_decimals: 18,
            registered_at_ns: 0,
            status: ChainStatus::Registered,
            burn_watch_poll_enabled: false,
            min_quorum_providers: None,
        }
    }

    fn dummy_open_intent() -> VaultIntent {
        VaultIntent {
            action: IntentAction::Open.as_u8(),
            chain_id: CFX_MAINNET.0 as u64,
            owner: "0x000000000000000000000000000000000000c0de".to_string(),
            vault_id: 0,
            collateral_wei: 1_000_000_000_000_000_000,
            debt_e8s: 100_000_000,
            recipient: "0x000000000000000000000000000000000000c0de".to_string(),
            nonce: 0,
            deadline_secs: u64::MAX,
        }
    }

    #[test]
    fn public_evm_open_is_default_off_before_signature_or_state_work() {
        let error = ensure_evm_open_admission().expect_err("admission remains held");
        assert!(format!("{error:?}").contains("disabled pending bounded admission"));
    }

    #[test]
    fn evm_withdrawal_floor_reserves_configured_intrinsic_gas() {
        let mut state = State::default();
        state
            .multi_chain
            .chain_configs
            .insert(CFX_MAINNET, registered_chain_config());
        let reserve = 21_000u128 * 100 * 1_000_000_000;
        assert!(enforce_evm_withdrawal_floor(&state, CFX_MAINNET, reserve).is_err());
        assert!(enforce_evm_withdrawal_floor(&state, CFX_MAINNET, reserve + 1).is_ok());
        assert!(enforce_evm_withdrawal_floor(&state, CFX_MAINNET, 0).is_err());
    }

    #[test]
    fn partial_evm_withdrawal_cannot_leave_unspendable_gas_dust() {
        let mut state = State::default();
        state
            .multi_chain
            .chain_configs
            .insert(CFX_MAINNET, registered_chain_config());
        let reserve = 21_000u128 * 100 * 1_000_000_000;
        let balance = reserve * 3;
        assert!(enforce_evm_withdrawal_remainder_floor(
            &state,
            CFX_MAINNET,
            balance,
            balance - reserve,
        )
        .is_err());
        assert!(enforce_evm_withdrawal_remainder_floor(
            &state,
            CFX_MAINNET,
            balance,
            balance - reserve - 1,
        )
        .is_ok());
        assert!(enforce_evm_withdrawal_remainder_floor(
            &state,
            CFX_MAINNET,
            balance,
            balance,
        )
        .is_ok());
    }

    /// The core pin: chain registered + a fresh manual price present, but NO
    /// `set_chain_contract` binding, still rejects with the contract-specific
    /// error. It does so WITHOUT needing a validly-signed intent (garbage
    /// signature bytes), because the contract lookup happens strictly before
    /// signature verification.
    #[test]
    fn open_rejects_when_no_contract_bound_even_with_registered_chain_and_fresh_price() {
        let mut state = State::default();
        state
            .multi_chain
            .chain_configs
            .insert(CFX_MAINNET, registered_chain_config());
        // A price IS present (loose "any price" gate, no liquidation config row
        // yet to enforce freshness), proving price presence alone is not the
        // gate either.
        state
            .multi_chain
            .set_manual_price(CFX_MAINNET, "CFX".to_string(), 8_000_000, 1_000);
        replace_state(state);

        let err = verify_intent_ctx(
            &dummy_open_intent(),
            b"not-a-real-signature",
            IntentAction::Open,
        )
        .expect_err("must reject with no chain_contracts entry");
        let msg = format!("{err:?}");
        assert!(
            msg.contains("no contract set"),
            "expected the contract-binding rejection, got: {msg}"
        );
    }

    // A second test proving that binding the contract clears this specific
    // gate (and only fails downstream on signature verification) would need
    // `ic_cdk::api::time()`, which traps outside a real canister. That
    // half of the ordering claim is left to the PocketIC suites (e.g.
    // `conflux_espace_happy_path_pic`, which opens a vault end to end against
    // a bound contract with a real signature).
}

#[cfg(test)]
mod chain_sp_absorb_entry_tests {
    use super::{
        chain_collateral_sentinel, chain_liquidatable_vaults_in_state,
        chain_sp_absorb_preflight_snapshot, chain_sp_absorb_snapshot,
        matching_chain_absorb_preflight, record_sp_chain_absorb_result_bounded,
        stored_chain_sp_absorb_matches_retry,
    };
    use candid::Principal;
    use rumi_protocol_backend::chains::config::{ChainConfigV3, ChainId, ChainStatus, GasStrategy};
    use rumi_protocol_backend::chains::liquidation_config::{ChainLiquidationConfigV1, DexKind};
    use rumi_protocol_backend::chains::monad::chain_vault::{ChainVaultStatus, ChainVaultV1};
    use rumi_protocol_backend::chains::multi_chain_state::MultiChainState;
    use rumi_protocol_backend::icrc3_proof::{SpProofLedger, SpWritedownProof};
    use rumi_protocol_backend::state::{
        StoredChainSpAbsorbPreflight, StoredChainSpAbsorbResult,
        MAX_SP_CHAIN_ABSORB_RESULTS_BY_PROOF,
    };

    const CFX: ChainId = ChainId(71);

    fn cfg() -> ChainLiquidationConfigV1 {
        ChainLiquidationConfigV1 {
            dex: DexKind::UniswapV2,
            router: "0xrouter".into(),
            factory: "0xfactory".into(),
            pair: "0xpair".into(),
            collateral_token: "0xcollateral".into(),
            settle_stable_token: "0xstable".into(),
            slippage_cap_bps: 100,
            restore_target_cr_e4: 15_500,
            enabled: true,
            max_swap_value_e8s: 1_000 * 100_000_000,
            max_price_age_ns: 1_000,
            max_dex_oracle_divergence_bps: 100,
            fee_bps: 25,
            settle_stable_decimals: 18,
            deadline_secs: 180,
        }
    }

    fn configured_state() -> MultiChainState {
        let mut s = MultiChainState::default();
        s.chain_configs.insert(
            CFX,
            ChainConfigV3 {
                chain_id: CFX,
                display_name: "Conflux eSpace".into(),
                rpc_endpoints: vec![],
                finality_depth: 12,
                gas_strategy: GasStrategy::EvmEip1559 {
                    max_priority_fee_gwei: 1,
                    max_fee_gwei_ceiling: 100,
                },
                chain_native_decimals: 18,
                registered_at_ns: 0,
                status: ChainStatus::Registered,
                burn_watch_poll_enabled: false,
                min_quorum_providers: None,
            },
        );
        s.chain_liquidation_configs.insert(CFX, cfg());
        s.chain_vaults.insert(
            7,
            ChainVaultV1 {
                vault_id: 7,
                owner: Principal::anonymous(),
                collateral_chain: CFX,
                custody_address: "0x00000000000000000000000000000000000000c7".into(),
                collateral_amount_native: 1_000_000_000_000_000_000_000,
                debt_e8s: 100 * 100_000_000,
                mint_recipient: "0x00000000000000000000000000000000000000d7".into(),
                pending_mint_e8s: 0,
                status: ChainVaultStatus::Open,
                opened_at_ns: 0,
                owner_evm: None,
                last_interest_accrual_ns: 0,
                pending_interest_mint_e8s: 0,
                pending_liquidation: None,
            },
        );
        s.sp_attempted_chain_vaults.insert(7);
        s
    }

    fn stored_absorb_result(caller: Principal) -> StoredChainSpAbsorbResult {
        StoredChainSpAbsorbResult {
            caller,
            vault_id: 77,
            chain_id: CFX,
            icusd_burned_e8s: 100_00000000,
            liquidated_debt_e8s: 100_00000000,
            collateral_received_native: 10_000_000_000_000_000_000u128,
            claim_id: 77,
            custody_address: "0xcustody".into(),
            block_index: 44,
            collateral_price_e8s: 5_000_000,
        }
    }

    fn stored_absorb_result_for(caller: Principal, vault_id: u64) -> StoredChainSpAbsorbResult {
        StoredChainSpAbsorbResult {
            caller,
            vault_id,
            chain_id: CFX,
            icusd_burned_e8s: 100_00000000,
            liquidated_debt_e8s: 100_00000000,
            collateral_received_native: 10_000_000_000_000_000_000u128,
            claim_id: vault_id,
            custody_address: "0xcustody".into(),
            block_index: vault_id,
            collateral_price_e8s: 5_000_000,
        }
    }

    fn proof(block_index: u64, vault_id_memo: u64, ledger_kind: SpProofLedger) -> SpWritedownProof {
        SpWritedownProof {
            block_index,
            ledger_kind,
            vault_id_memo,
        }
    }

    #[test]
    fn stored_chain_sp_absorb_retry_match_requires_same_burn_proof_shape() {
        let caller = Principal::from_slice(&[3u8; 29]);
        let stored = stored_absorb_result(caller);
        let exact = proof(44, 77, SpProofLedger::IcusdBurn);

        assert!(stored_chain_sp_absorb_matches_retry(
            &stored,
            77,
            100_00000000,
            caller,
            &exact,
        ));
        assert!(!stored_chain_sp_absorb_matches_retry(
            &stored,
            78,
            100_00000000,
            caller,
            &proof(44, 78, SpProofLedger::IcusdBurn),
        ));
        assert!(!stored_chain_sp_absorb_matches_retry(
            &stored,
            77,
            99_99999999,
            caller,
            &exact,
        ));
        assert!(!stored_chain_sp_absorb_matches_retry(
            &stored,
            77,
            100_00000000,
            Principal::from_slice(&[4u8; 29]),
            &exact,
        ));
        assert!(!stored_chain_sp_absorb_matches_retry(
            &stored,
            77,
            100_00000000,
            caller,
            &proof(44, 77, SpProofLedger::ThreePoolTransfer),
        ));
        assert!(!stored_chain_sp_absorb_matches_retry(
            &stored,
            77,
            100_00000000,
            caller,
            &proof(45, 77, SpProofLedger::IcusdBurn),
        ));
    }

    #[test]
    fn backend_sp_chain_absorb_result_cache_is_bounded() {
        let caller = Principal::from_slice(&[3u8; 29]);
        let mut state = rumi_protocol_backend::state::State::default();

        for block_index in 0..(MAX_SP_CHAIN_ABSORB_RESULTS_BY_PROOF as u64 + 5) {
            record_sp_chain_absorb_result_bounded(
                &mut state,
                (SpProofLedger::IcusdBurn, block_index),
                stored_absorb_result_for(caller, block_index),
            );
        }

        assert_eq!(
            state.sp_chain_absorb_results_by_proof.len(),
            MAX_SP_CHAIN_ABSORB_RESULTS_BY_PROOF,
        );
        assert!(!state
            .sp_chain_absorb_results_by_proof
            .contains_key(&(SpProofLedger::IcusdBurn, 0)));
        assert!(state.sp_chain_absorb_results_by_proof.contains_key(&(
            SpProofLedger::IcusdBurn,
            MAX_SP_CHAIN_ABSORB_RESULTS_BY_PROOF as u64 + 4
        )));
    }

    #[test]
    fn backend_sp_chain_absorb_result_cache_keeps_just_recorded_old_proof() {
        let caller = Principal::from_slice(&[3u8; 29]);
        let mut state = rumi_protocol_backend::state::State::default();

        for block_index in 1..=(MAX_SP_CHAIN_ABSORB_RESULTS_BY_PROOF as u64) {
            record_sp_chain_absorb_result_bounded(
                &mut state,
                (SpProofLedger::IcusdBurn, block_index),
                stored_absorb_result_for(caller, block_index),
            );
        }

        record_sp_chain_absorb_result_bounded(
            &mut state,
            (SpProofLedger::IcusdBurn, 0),
            stored_absorb_result_for(caller, 0),
        );

        assert_eq!(
            state.sp_chain_absorb_results_by_proof.len(),
            MAX_SP_CHAIN_ABSORB_RESULTS_BY_PROOF,
        );
        assert!(
            state
                .sp_chain_absorb_results_by_proof
                .contains_key(&(SpProofLedger::IcusdBurn, 0)),
            "lost-reply retry must remain possible for the proof just accepted",
        );
        assert!(
            !state
                .sp_chain_absorb_results_by_proof
                .contains_key(&(SpProofLedger::IcusdBurn, 1)),
            "one older non-current entry should be evicted to preserve the new result",
        );
    }

    #[test]
    fn chain_sp_absorb_preflight_reservation_requires_exact_unexpired_match() {
        let caller = Principal::from_slice(&[3u8; 29]);
        let other = Principal::from_slice(&[4u8; 29]);
        let mut state = rumi_protocol_backend::state::State::default();
        state.sp_chain_absorb_preflights.insert(
            7,
            StoredChainSpAbsorbPreflight {
                caller,
                vault_id: 7,
                icusd_burn_e8s: 100_00000000,
                chain_id: CFX,
                price_e8: 1_000_000,
                native_decimals: 18,
                liquidation_penalty_bps: 1_200,
                expires_at_ns: 10_000,
            },
        );

        assert!(matching_chain_absorb_preflight(&state, 7, 100_00000000, caller, 9_999).is_some());
        assert!(matching_chain_absorb_preflight(&state, 7, 99_99999999, caller, 9_999).is_none());
        assert!(matching_chain_absorb_preflight(&state, 7, 100_00000000, other, 9_999).is_none());
        assert!(matching_chain_absorb_preflight(&state, 7, 100_00000000, caller, 10_001).is_none());
    }

    #[test]
    fn chain_sp_absorb_snapshot_rejects_halted_chain_rails() {
        let mut s = configured_state();
        s.set_manual_price(CFX, "CFX".into(), 50_000_000, 500);

        s.invariant_halted = true;
        let err = chain_sp_absorb_snapshot(&s, 7, 600).unwrap_err();
        assert!(
            format!("{err:?}")
                .to_ascii_lowercase()
                .contains("invariant"),
            "unexpected error: {err:?}"
        );

        s.invariant_halted = false;
        s.reorg_halted.insert(CFX, true);
        let err = chain_sp_absorb_snapshot(&s, 7, 600).unwrap_err();
        assert!(
            format!("{err:?}").contains("reorg"),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn chain_sp_absorb_snapshot_requires_fresh_chain_manual_price() {
        let mut s = configured_state();

        let err = chain_sp_absorb_snapshot(&s, 7, 600).unwrap_err();
        assert!(
            format!("{err:?}").contains("price"),
            "unexpected error: {err:?}"
        );

        s.set_manual_price(CFX, "CFX".into(), 50_000_000, 1);
        let err = chain_sp_absorb_snapshot(&s, 7, 1_100_000).unwrap_err();
        assert!(
            format!("{err:?}").contains("price"),
            "unexpected error: {err:?}"
        );

        s.set_manual_price(CFX, "CFX".into(), 1_000_000, 500);
        let ok = chain_sp_absorb_snapshot(&s, 7, 600).expect("fresh price accepted");
        assert_eq!(ok.chain, CFX);
        assert_eq!(ok.price_e8, 1_000_000);
        assert_eq!(ok.native_decimals, 18);
        assert_eq!(ok.liquidation_penalty_bps, 1_200);
    }

    #[test]
    fn chain_sp_absorb_preflight_rejects_stale_burn_amount() {
        let mut s = configured_state();
        s.set_manual_price(CFX, "CFX".into(), 1_000_000, 500);

        assert!(chain_sp_absorb_preflight_snapshot(&s, 7, 100 * 100_000_000, 600).is_ok());

        let err = chain_sp_absorb_preflight_snapshot(&s, 7, 99 * 100_000_000, 600)
            .expect_err("stale expected burn should be rejected");
        assert!(
            format!("{err:?}").contains("does not match live debt"),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn chain_sp_absorb_preflight_rejects_recovered_healthy_vault() {
        let mut s = configured_state();
        s.set_manual_price(CFX, "CFX".into(), 50_000_000, 500);

        let err = chain_sp_absorb_preflight_snapshot(&s, 7, 100 * 100_000_000, 600)
            .expect_err("healthy recovered vault should not absorb through SP");
        assert!(
            format!("{err:?}").contains("no longer liquidatable"),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn chain_liquidatable_discovery_marks_bot_failed_and_sentinel() {
        let mut s = configured_state();
        s.set_manual_price(CFX, "CFX".into(), 1_000_000, 500);
        let mut never_tried = s.chain_vaults.get(&7).unwrap().clone();
        never_tried.vault_id = 8;
        never_tried.owner = Principal::from_slice(&[8u8; 29]);
        never_tried.custody_address = "0x00000000000000000000000000000000000000c8".into();
        s.chain_vaults.insert(8, never_tried);

        let rows = chain_liquidatable_vaults_in_state(&s, CFX, 600);
        assert_eq!(rows.len(), 2);
        let attempted = rows.iter().find(|r| r.vault_id == 7).unwrap();
        assert!(attempted.sp_attempted);
        assert_eq!(
            attempted.chain_collateral_sentinel,
            chain_collateral_sentinel(CFX)
        );
        let fresh = rows.iter().find(|r| r.vault_id == 8).unwrap();
        assert!(!fresh.sp_attempted);
        assert_eq!(
            fresh.chain_collateral_sentinel,
            chain_collateral_sentinel(CFX)
        );
    }
}

// Checks the real candid interface against the one declared in the did file
#[test]
fn check_candid_interface_compatibility() {
    use candid_parser::utils::{service_compatible, service_equal, CandidSource};

    // Focused frozen contract excerpt from the live Candid snapshot captured
    // 2026-09-28 (SHA-256 ff10422bbf586345322affbaf5508b48f04c425fb3b9ffd7af3d8275d8e45b91).
    // Keep this small old service projection independent of the generated
    // current .did so new quote methods cannot mask a legacy result-type break.
    const LEGACY_REDEMPTION_SERVICE: &str = r#"
type ProtocolError = variant {
  GenericError : text;
  TemporarilyUnavailable : text;
  TransferError : TransferError;
  AlreadyProcessing;
  NotLowestCR;
  SupplyInvariantHalted;
  EvmAuth : text;
  AnonymousCallerNotAllowed;
  ChainAdmin : text;
  AmountTooLow : record { minimum_amount : nat64 };
  TransferFromError : record { TransferFromError; nat64 };
  CallerNotOwner;
};
type TransferError = variant {
  GenericError : record { message : text; error_code : nat };
  TemporarilyUnavailable;
  BadBurn : record { min_burn_amount : nat };
  Duplicate : record { duplicate_of : nat };
  BadFee : record { expected_fee : nat };
  CreatedInFuture : record { ledger_time : nat64 };
  TooOld;
  InsufficientFunds : record { balance : nat };
};
type TransferFromError = variant {
  GenericError : record { message : text; error_code : nat };
  TemporarilyUnavailable;
  InsufficientAllowance : record { allowance : nat };
  BadBurn : record { min_burn_amount : nat };
  Duplicate : record { duplicate_of : nat };
  BadFee : record { expected_fee : nat };
  CreatedInFuture : record { ledger_time : nat64 };
  TooOld;
  InsufficientFunds : record { balance : nat };
};
type SuccessWithFee = record {
  block_index : nat64;
  debt_liquidated_e8s : opt nat64;
  fee_amount_paid : nat64;
  stable_pulled_e6s : opt nat64;
  collateral_amount_received : opt nat64;
  xrp_claim_id : opt nat64;
};
type ReserveRedemptionResult = record {
  icusd_block_index : nat64;
  stable_token_used : principal;
  vault_spillover_amount : nat64;
  fee_amount : nat64;
  stable_amount_sent : nat64;
};
type Result_4 = variant { Ok : SuccessWithFee; Err : ProtocolError };
type Result_17 = variant { Ok : ReserveRedemptionResult; Err : ProtocolError };
service : {
  redeem_collateral : (principal, nat64) -> (Result_4);
  redeem_icp : (nat64) -> (Result_4);
  redeem_reserves : (nat64, opt principal) -> (Result_17);
}
"#;

    fn source_to_str(source: &CandidSource) -> String {
        match source {
            CandidSource::File(f) => std::fs::read_to_string(f).unwrap_or_else(|_| "".to_string()),
            CandidSource::Text(t) => t.to_string(),
        }
    }

    fn check_service_compatible(
        new_name: &str,
        new: CandidSource,
        old_name: &str,
        old: CandidSource,
    ) {
        let new_str = source_to_str(&new);
        let old_str = source_to_str(&old);
        match service_equal(new, old) {
            Ok(_) => {}
            Err(e) => {
                eprintln!(
                    "{} is not compatible with {}!\n\n\
            {}:\n\
            {}\n\n\
            {}:\n\
            {}\n",
                    new_name, old_name, new_name, new_str, old_name, old_str
                );
                panic!("{:?}", e);
            }
        }
    }

    // The export is generated at the end of this file so it sees every
    // #[candid_method], including ones declared after this test.
    let new_interface = __export_service();
    service_compatible(
        CandidSource::Text(&new_interface),
        CandidSource::Text(LEGACY_REDEMPTION_SERVICE),
    )
    .expect("current canister must remain compatible with the frozen live redemption service");

    // The anonymous launch projection may report the defensively-distinct
    // endpoint COUNT, but must never expose configured URLs: operator-supplied
    // RPC URLs may carry API keys or query credentials. Keep this structural
    // assertion next to the source-generated Candid contract so a future DTO
    // edit cannot accidentally make those URLs public.
    let launch_status_start = new_interface
        .find("type ChainPublicLaunchStatus = record {")
        .expect("ChainPublicLaunchStatus must be present in exported Candid");
    let launch_status_tail = &new_interface[launch_status_start..];
    let launch_status_end = launch_status_tail
        .find("};")
        .expect("ChainPublicLaunchStatus record must terminate");
    let launch_status_candid = &launch_status_tail[..launch_status_end];
    assert!(
        !launch_status_candid.contains("rpc_endpoints"),
        "anonymous ChainPublicLaunchStatus must not expose configured RPC URLs"
    );
    assert!(
        !launch_status_candid.lines().any(|line| {
            (line.contains("rpc_") || line.contains("endpoint")) && line.contains("text")
        }),
        "anonymous ChainPublicLaunchStatus must not expose any RPC/endpoint text field"
    );

    let endpoint_digest_start = new_interface
        .find("type ChainRpcEndpointSetDigestV1 = record {")
        .expect("ChainRpcEndpointSetDigestV1 must be present in exported Candid");
    let endpoint_digest_tail = &new_interface[endpoint_digest_start..];
    let endpoint_digest_end = endpoint_digest_tail
        .find("};")
        .expect("ChainRpcEndpointSetDigestV1 record must terminate");
    let endpoint_digest_candid = &endpoint_digest_tail[..endpoint_digest_end];
    assert!(
        !endpoint_digest_candid.contains("rpc_endpoints")
            && !endpoint_digest_candid.contains("url"),
        "RPC endpoint digest projection must never expose configured URL text"
    );
    let endpoint_digest_method = new_interface
        .lines()
        .find(|line| line.contains("get_chain_rpc_endpoint_set_digest :"))
        .expect("RPC endpoint digest method must be present");
    assert!(
        endpoint_digest_method.trim_end().ends_with(");")
            && !endpoint_digest_method.contains(" query;"),
        "RPC endpoint digest surface must remain a replicated update method"
    );
    for forbidden_scan_field in [
        "current_debt_e8s",
        "current_debt_including_pending_e8s",
        "global_internal_",
        "global_processed_burn_key_count",
        "active_settlement_op",
    ] {
        assert!(
            !launch_status_candid.contains(forbidden_scan_field),
            "ChainPublicLaunchStatus must stay fixed-work; found scan-backed field {forbidden_scan_field}"
        );
    }
    assert!(
        new_interface.contains("list_chain_vaults_page :")
            && new_interface.contains("opt nat64, nat16"),
        "bounded chain-vault cursor page must be present in public Candid"
    );

    // Allow regenerating the .did from the live source: `RUMI_REGEN_DID=1
    // cargo test ... check_candid_interface_compatibility`. Skips the equality
    // assertion and writes the canonical interface back to the file instead.
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let did_path = std::env::var_os("RUMI_REGEN_DID_PATH")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| manifest_dir.join("rumi_protocol_backend.did"));
    if std::env::var("RUMI_REGEN_DID").is_ok() {
        std::fs::write(&did_path, &new_interface).expect("failed to write .did");
        eprintln!("Regenerated {}", did_path.display());
        return;
    }

    check_service_compatible(
        "actual Rumi Protocol candid interface",
        CandidSource::Text(&new_interface),
        "declared candid interface in rumi_protocol_backend.did file",
        CandidSource::File(did_path.as_path()),
    );
}

#[cfg(test)]
mod inc12_liquidation_config_tests {
    use super::{
        validate_chain_liquidation_config_inputs_in_state, validate_liquidation_factory_pair_match,
        State,
    };
    use rumi_protocol_backend::chains::config::{ChainConfigV3, ChainId, ChainStatus, GasStrategy};
    use rumi_protocol_backend::chains::liquidation_config::{ChainLiquidationConfigV1, DexKind};

    fn cfg() -> ChainLiquidationConfigV1 {
        ChainLiquidationConfigV1 {
            dex: DexKind::UniswapV2,
            router: "0x1111111111111111111111111111111111111111".into(),
            factory: "0x2222222222222222222222222222222222222222".into(),
            pair: "0x3333333333333333333333333333333333333333".into(),
            collateral_token: "0x4444444444444444444444444444444444444444".into(),
            settle_stable_token: "0x5555555555555555555555555555555555555555".into(),
            slippage_cap_bps: 250,
            restore_target_cr_e4: 15_500,
            enabled: true,
            max_swap_value_e8s: 2_000 * 100_000_000,
            max_price_age_ns: 1_800_000_000_000,
            max_dex_oracle_divergence_bps: 500,
            fee_bps: 25,
            settle_stable_decimals: 18,
            deadline_secs: 180,
        }
    }

    fn state_with_status(status: ChainStatus) -> State {
        let mut state = State::default();
        let chain = ChainId(1030);
        state.multi_chain.chain_configs.insert(
            chain,
            ChainConfigV3 {
                chain_id: chain,
                display_name: "ConfluxESpaceMainnet".into(),
                rpc_endpoints: vec![
                    "https://provider-a.invalid".into(),
                    "https://provider-b.invalid".into(),
                ],
                finality_depth: 400,
                gas_strategy: GasStrategy::EvmEip1559 {
                    max_priority_fee_gwei: 1,
                    max_fee_gwei_ceiling: 200,
                },
                chain_native_decimals: 18,
                registered_at_ns: 1,
                status,
                burn_watch_poll_enabled: true,
                min_quorum_providers: Some(2),
            },
        );
        state
    }

    #[test]
    fn factory_pair_match_accepts_case_normalized_pair() {
        assert!(validate_liquidation_factory_pair_match(
            &cfg(),
            "0X3333333333333333333333333333333333333333"
        )
        .is_ok());
    }

    #[test]
    fn factory_pair_match_rejects_different_pair() {
        let err = validate_liquidation_factory_pair_match(
            &cfg(),
            "0x9999999999999999999999999999999999999999",
        )
        .expect_err("mismatched factory pair rejects");
        assert!(format!("{err:?}").contains("expected pinned pair"));
    }

    #[test]
    fn factory_pair_match_rejects_zero_factory_pair() {
        let err = validate_liquidation_factory_pair_match(
            &cfg(),
            "0x0000000000000000000000000000000000000000",
        )
        .expect_err("zero factory pair rejects");
        assert!(format!("{err:?}").contains("invalid factory pair"));
    }

    #[test]
    fn enabled_liquidation_config_can_be_staged_while_chain_is_disabled() {
        let state = state_with_status(ChainStatus::Disabled);
        assert!(
            validate_chain_liquidation_config_inputs_in_state(&state, ChainId(1030), &cfg())
                .is_ok()
        );
    }

    #[test]
    fn liquidation_config_rejects_unknown_chain_without_mutation() {
        let state = State::default();
        let before = state.multi_chain.chain_liquidation_configs.clone();
        let error =
            validate_chain_liquidation_config_inputs_in_state(&state, ChainId(1030), &cfg())
                .expect_err("known compile-time chain without a registered row is unknown");
        assert!(format!("{error:?}").contains("unknown chain 1030"));
        assert_eq!(state.multi_chain.chain_liquidation_configs, before);
    }

    #[test]
    fn liquidation_config_rejects_invalid_penalty_budget_without_mutation() {
        let state = state_with_status(ChainStatus::Disabled);
        let before = state.multi_chain.chain_liquidation_configs.clone();
        let mut invalid = cfg();
        invalid.slippage_cap_bps = 1_000;
        invalid.max_dex_oracle_divergence_bps = 500;
        let error =
            validate_chain_liquidation_config_inputs_in_state(&state, ChainId(1030), &invalid)
                .expect_err("penalty budget must be strictly below configured penalty");
        assert!(format!("{error:?}").contains("penalty cushion"));
        assert_eq!(state.multi_chain.chain_liquidation_configs, before);
    }
}

/// De-scaffold pass (2026-08-20): the legacy freeform-proof-string
/// reconciliation endpoints (`settle_pending_chain_burn`, `settle_reserve_burn`)
/// are hard-disabled in favor of the receipt-verified `_with_proof` variants.
/// These are plain unit tests (no PocketIC / caller identity needed) because
/// the disabled bodies no longer read `ic_cdk::caller()` at all: they refuse
/// unconditionally, for every caller, before touching state. A PocketIC-level
/// test proving the SAME refusal through the real candid boundary as the
/// developer principal lives in
/// `tests/chains_legacy_reconciliation_disabled_pic.rs`.
#[cfg(test)]
mod legacy_reconciliation_hard_disabled_tests {
    use super::{settle_pending_chain_burn, settle_reserve_burn, ProtocolError};
    use rumi_protocol_backend::chains::config::ChainId;

    #[test]
    fn settle_pending_chain_burn_always_refuses() {
        let err = settle_pending_chain_burn(ChainId(1030), 100, "any proof".to_string())
            .expect_err("legacy endpoint must refuse");
        match err {
            ProtocolError::ChainAdmin(msg) => {
                assert!(msg.contains("disabled"), "msg={msg}");
                assert!(
                    msg.contains("settle_pending_chain_burn_with_proof"),
                    "msg should point at the replacement: msg={msg}"
                );
            }
            other => panic!("expected ChainAdmin, got {other:?}"),
        }
    }

    #[test]
    fn settle_reserve_burn_always_refuses() {
        let err = settle_reserve_burn(ChainId(1030), 100, "any proof".to_string())
            .expect_err("legacy endpoint must refuse");
        match err {
            ProtocolError::ChainAdmin(msg) => {
                assert!(msg.contains("disabled"), "msg={msg}");
                assert!(
                    msg.contains("settle_reserve_burn_with_proof"),
                    "msg should point at the replacement: msg={msg}"
                );
            }
            other => panic!("expected ChainAdmin, got {other:?}"),
        }
    }

    #[test]
    fn settle_pending_chain_burn_refuses_regardless_of_amount_or_proof_shape() {
        // Zero amount, empty proof, huge amount, garbage proof: every input
        // hits the same unconditional refusal (there is no longer any
        // validation branch to exercise).
        assert!(settle_pending_chain_burn(ChainId(71), 0, String::new()).is_err());
        assert!(settle_pending_chain_burn(ChainId(71), u128::MAX, "x".repeat(9999)).is_err());
    }

    #[test]
    fn settle_reserve_burn_refuses_regardless_of_amount_or_proof_shape() {
        assert!(settle_reserve_burn(ChainId(71), 0, String::new()).is_err());
        assert!(settle_reserve_burn(ChainId(71), u128::MAX, "x".repeat(9999)).is_err());
    }
}

/// De-scaffold pass (2026-08-20): the additive `get_evm_rpc_principal` query.
#[cfg(test)]
mod get_evm_rpc_principal_tests {
    use super::{get_evm_rpc_principal, replace_state, State};
    use rumi_protocol_backend::chains::evm::evm_rpc::default_evm_rpc_principal;

    #[test]
    fn reports_default_when_no_override_set() {
        replace_state(State::default());
        let info = get_evm_rpc_principal();
        assert_eq!(info.effective, default_evm_rpc_principal());
        assert!(!info.overridden);
    }

    #[test]
    fn reports_override_and_flags_it() {
        use candid::Principal;
        replace_state(State::default());
        let mock = Principal::from_slice(&[9; 29]);
        super::mutate_state(|s| s.evm_rpc_principal_override = Some(mock));
        let info = get_evm_rpc_principal();
        assert_eq!(info.effective, mock);
        assert!(info.overridden);
    }
}

#[cfg(test)]
mod set_evm_rpc_principal_tests {
    use super::apply_fresh_evm_rpc_principal_change_in_state;
    use candid::Principal;
    use rumi_protocol_backend::chains::config::{ChainConfigV3, ChainId, ChainStatus, GasStrategy};
    use rumi_protocol_backend::chains::evm::evm_rpc::default_evm_rpc_principal;
    use rumi_protocol_backend::state::State;

    #[test]
    fn fresh_override_is_one_time_idempotent_and_clears_orphan_proofs() {
        let mut state = State::default();
        let mock = Principal::from_slice(&[9; 29]);
        let orphan = ChainId(999_999);
        state.multi_chain.hot_wallet_balance_e18.insert(orphan, 123);
        state
            .multi_chain
            .hot_wallet_balance_refreshed_at_ns
            .insert(orphan, 456);

        assert!(
            apply_fresh_evm_rpc_principal_change_in_state(&mut state, mock)
                .expect("fresh override")
        );
        assert_eq!(state.evm_rpc_principal_override, Some(mock));
        assert!(state.multi_chain.hot_wallet_balance_e18.is_empty());
        assert!(state
            .multi_chain
            .hot_wallet_balance_refreshed_at_ns
            .is_empty());
        assert!(
            !apply_fresh_evm_rpc_principal_change_in_state(&mut state, mock)
                .expect("same-principal no-op")
        );
        assert!(apply_fresh_evm_rpc_principal_change_in_state(
            &mut state,
            default_evm_rpc_principal()
        )
        .is_err());
        assert_eq!(state.evm_rpc_principal_override, Some(mock));
    }

    #[test]
    fn disabled_staged_evm_chain_rejects_override_without_mutation() {
        let mut state = State::default();
        let chain = ChainId(1030);
        state.multi_chain.chain_configs.insert(
            chain,
            ChainConfigV3 {
                chain_id: chain,
                display_name: "Conflux mainnet staged".into(),
                rpc_endpoints: vec!["https://a.invalid".into(), "https://b.invalid".into()],
                finality_depth: 400,
                gas_strategy: GasStrategy::EvmEip1559 {
                    max_priority_fee_gwei: 1,
                    max_fee_gwei_ceiling: 200,
                },
                chain_native_decimals: 18,
                registered_at_ns: 1,
                status: ChainStatus::Disabled,
                burn_watch_poll_enabled: false,
                min_quorum_providers: Some(2),
            },
        );
        let mock = Principal::from_slice(&[9; 29]);
        let error = apply_fresh_evm_rpc_principal_change_in_state(&mut state, mock)
            .expect_err("staged EVM config makes RPC principal immutable");
        assert!(format!("{error:?}").contains("any EVM rail setup"));
        assert_eq!(state.evm_rpc_principal_override, None);
        assert_eq!(
            rumi_protocol_backend::chains::evm::evm_rpc::evm_rpc_principal_in_state(&state),
            default_evm_rpc_principal()
        );
        assert_eq!(
            state.multi_chain.chain_configs.get(&chain).unwrap().status,
            ChainStatus::Disabled
        );
    }
}

#[cfg(test)]
mod inc6_settlement_proof_context_tests {
    use super::{
        chain_finality_depth_or_default, settlement_proof_context, settlement_proof_ids_from_state,
        SettlementProofKind,
    };
    use rumi_protocol_backend::chains::config::{ChainConfigV3, ChainId, ChainStatus, GasStrategy};
    use rumi_protocol_backend::chains::liquidation_config::{ChainLiquidationConfigV1, DexKind};
    use rumi_protocol_backend::chains::multi_chain_state::SettlementProofRecord;
    use rumi_protocol_backend::state::State;

    const CFX: ChainId = ChainId(1030);

    fn chain_config() -> ChainConfigV3 {
        ChainConfigV3 {
            chain_id: CFX,
            display_name: "ConfluxESpace".into(),
            rpc_endpoints: vec!["https://evm.confluxrpc.com".into()],
            finality_depth: 12,
            gas_strategy: GasStrategy::EvmEip1559 {
                max_priority_fee_gwei: 1,
                max_fee_gwei_ceiling: 200,
            },
            chain_native_decimals: 18,
            registered_at_ns: 1,
            status: ChainStatus::Registered,
            burn_watch_poll_enabled: true,
            min_quorum_providers: Some(2),
        }
    }

    fn liquidation_config() -> ChainLiquidationConfigV1 {
        ChainLiquidationConfigV1 {
            dex: DexKind::UniswapV2,
            router: "0x1111111111111111111111111111111111111111".into(),
            factory: "0x2222222222222222222222222222222222222222".into(),
            pair: "0x3333333333333333333333333333333333333333".into(),
            collateral_token: "0x4444444444444444444444444444444444444444".into(),
            settle_stable_token: "0x5555555555555555555555555555555555555555".into(),
            slippage_cap_bps: 250,
            restore_target_cr_e4: 15_500,
            enabled: true,
            max_swap_value_e8s: 1_000_000_000,
            max_price_age_ns: 1_800_000_000_000,
            max_dex_oracle_divergence_bps: 500,
            fee_bps: 25,
            settle_stable_decimals: 18,
            deadline_secs: 180,
        }
    }

    #[test]
    fn settlement_proof_context_rejects_missing_chain_before_rpc() {
        let s = State::default();
        let err = settlement_proof_context(&s, CFX, SettlementProofKind::Pending)
            .expect_err("missing chain rejects");
        assert!(format!("{err:?}").contains("unknown chain"));
    }

    #[test]
    fn settlement_proof_context_rejects_missing_icusd_contract_before_rpc() {
        let mut s = State::default();
        s.multi_chain.chain_configs.insert(CFX, chain_config());

        let err = settlement_proof_context(&s, CFX, SettlementProofKind::Pending)
            .expect_err("missing contract rejects");
        assert!(format!("{err:?}").contains("no icUSD contract"));
    }

    #[test]
    fn settlement_proof_context_rejects_missing_reserve_config_before_rpc() {
        let mut s = State::default();
        s.multi_chain.chain_configs.insert(CFX, chain_config());
        s.multi_chain
            .chain_contracts
            .insert(CFX, "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into());

        let err = settlement_proof_context(&s, CFX, SettlementProofKind::Reserve)
            .expect_err("missing reserve config rejects");
        assert!(format!("{err:?}").contains("no chain liquidation config"));
    }

    #[test]
    fn settlement_proof_context_returns_contract_finality_and_reserve_token() {
        let mut s = State::default();
        s.multi_chain.chain_configs.insert(CFX, chain_config());
        s.multi_chain
            .chain_contracts
            .insert(CFX, "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into());
        s.multi_chain
            .chain_liquidation_configs
            .insert(CFX, liquidation_config());

        assert_eq!(chain_finality_depth_or_default(&s, CFX), 12);
        let pending =
            settlement_proof_context(&s, CFX, SettlementProofKind::Pending).expect("pending ctx");
        assert_eq!(
            pending.contract,
            "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        );
        assert_eq!(pending.finality_depth, 12);
        assert!(pending.settle_stable_token.is_none());
        assert!(pending.settle_stable_decimals.is_none());

        let reserve =
            settlement_proof_context(&s, CFX, SettlementProofKind::Reserve).expect("reserve ctx");
        assert_eq!(
            reserve.settle_stable_token.as_deref(),
            Some("0x5555555555555555555555555555555555555555")
        );
        assert_eq!(reserve.settle_stable_decimals, Some(18));
    }

    #[test]
    fn settlement_proof_ids_are_sorted_and_domain_separated() {
        let mut s = State::default();
        let pending_a = SettlementProofRecord {
            proof_id: "pending:a".into(),
            chain_id: CFX,
            tx_hash: "0xa".into(),
            log_index: 1,
            amount_e8s: 10,
            block_number: 11,
            recorded_at_ns: 12,
        };
        let pending_b = SettlementProofRecord {
            proof_id: "pending:b".into(),
            chain_id: CFX,
            tx_hash: "0xb".into(),
            log_index: 2,
            amount_e8s: 20,
            block_number: 21,
            recorded_at_ns: 22,
        };
        let reserve = SettlementProofRecord {
            proof_id: "reserve:a".into(),
            chain_id: CFX,
            tx_hash: "0xc".into(),
            log_index: 3,
            amount_e8s: 30,
            block_number: 31,
            recorded_at_ns: 32,
        };
        s.multi_chain
            .settled_pending_burn_proofs
            .insert(pending_b.proof_id.clone(), pending_b);
        s.multi_chain
            .settled_pending_burn_proofs
            .insert(pending_a.proof_id.clone(), pending_a);
        s.multi_chain
            .settled_reserve_burn_proofs
            .insert(reserve.proof_id.clone(), reserve);

        let ids = settlement_proof_ids_from_state(&s);
        assert_eq!(ids.pending, vec!["pending:a", "pending:b"]);
        assert_eq!(ids.reserve, vec!["reserve:a"]);
    }
}

#[cfg(test)]
mod borrow_recovery_gate_tests {
    use super::has_owned_pending_borrow_in_state;
    use candid::Principal;
    use rumi_protocol_backend::state::{
        BorrowMintJournal, BorrowMintPhase, BorrowMintTuple, State,
    };

    #[test]
    fn only_the_journal_owner_skips_fresh_borrow_market_gates() {
        let owner = Principal::from_text("aaaaa-aa").unwrap();
        let other = Principal::from_text("2vxsx-fae").unwrap();
        let mut state = State::default();
        state.pending_borrow_mints.insert(
            77,
            BorrowMintJournal {
                vault_id: 77,
                owner,
                collateral_type: Principal::anonymous(),
                borrowed_amount_e8s: 50_000_001,
                fee_amount_e8s: 0,
                tuple: BorrowMintTuple {
                    ledger: Principal::anonymous(),
                    destination: owner,
                    amount_e8s: 50_000_001,
                    memo: [1; 16],
                    created_at_time_ns: 10,
                    op_nonce: 20,
                },
                phase: BorrowMintPhase::SubmittedOrUnknown,
                history_floor: None,
                absence_scan: None,
                dispatch_attempt_count: None,
                typed_too_old: false,
            },
        );

        assert!(has_owned_pending_borrow_in_state(&state, owner, 77));
        assert!(!has_owned_pending_borrow_in_state(&state, other, 77));
        assert!(!has_owned_pending_borrow_in_state(&state, owner, 78));
    }
}

#[cfg(test)]
mod reserve_redemption_status_tests {
    use super::{
        controller_authorization, reserve_redemption_admin_status_in,
        reserve_redemption_status_in, ProtocolError,
    };
    use candid::Principal;
    use icrc_ledger_types::icrc1::account::Account;
    use rumi_protocol_backend::state::{
        ReserveRedemptionJournal, ReserveRedemptionPhase, State,
    };

    #[test]
    fn reserve_redemption_status_is_visible_only_to_its_caller() {
        let owner = Principal::from_slice(&[31]);
        let stranger = Principal::from_slice(&[32]);
        let ledger = Principal::from_slice(&[33]);
        let protocol = Principal::from_slice(&[34]);
        let mut state = State::default();
        state.reserve_redemption_journals.insert(
            99,
            ReserveRedemptionJournal {
                operation_id: 99,
                caller: owner,
                icusd_amount_e8s: 10_000,
                fee_icusd_e8s: 0,
                fee_stable_e6s: 0,
                raw_dust_refund_e8s: 0,
                pull_ledger: ledger,
                pull_from: Account { owner, subaccount: None },
                pull_to: Account { owner: protocol, subaccount: None },
                pull_amount_e8s: 10_000,
                pull_fee_e8s: None,
                pull_memo: 99u128.to_be_bytes().to_vec(),
                pull_created_at_time_ns: 1,
                pull_op_nonce: 99,
                payout_ledger: ledger,
                payout_from_subaccount: None,
                payout_to: Account { owner, subaccount: None },
                payout_amount_e6s: 100,
                payout_fee_e6s: None,
                payout_memo: 100u128.to_be_bytes().to_vec(),
                payout_created_at_time_ns: 1,
                payout_op_nonce: 100,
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
                pull_block_index: Some(7),
                payout_block_index: None,
                phase: ReserveRedemptionPhase::PayoutAmbiguous,
            },
        );

        let visible = reserve_redemption_status_in(&state, owner).unwrap();
        assert_eq!(visible.phase, "payout_ambiguous");
        assert_eq!(visible.pull_block_index, Some(7));
        assert_eq!(visible.stable_amount_e6s, 100);
        assert!(reserve_redemption_status_in(&state, stranger).is_none());
        let admin = reserve_redemption_admin_status_in(&state);
        assert_eq!(admin.journal_count, 1);
        assert_eq!(admin.operation_id, Some(99));
        assert_eq!(admin.phase.as_deref(), Some("payout_ambiguous"));
        assert_eq!(admin.unresolved_leg.as_ref().map(|leg| leg.leg.as_str()), Some("payout"));
    }

    #[test]
    fn admin_status_reports_presence_even_when_the_journal_cardinality_is_invalid() {
        let mut state = State::default();
        let empty = reserve_redemption_admin_status_in(&state);
        assert_eq!(empty.journal_count, 0);
        assert_eq!(empty.operation_id, None);
        assert_eq!(empty.phase, None);

        // Two rows are invalid under the state invariant, but release
        // preflight must still see that downgrade-sensitive state is present.
        state.reserve_redemption_journals.insert(1, test_journal(1));
        state.reserve_redemption_journals.insert(2, test_journal(2));
        let multiple = reserve_redemption_admin_status_in(&state);
        assert_eq!(multiple.journal_count, 2);
        assert_eq!(multiple.operation_id, None);
        assert_eq!(multiple.phase, None);
        assert_eq!(multiple.unresolved_leg, None);
    }

    #[test]
    fn controller_gate_rejects_non_controllers() {
        assert!(matches!(controller_authorization(false), Err(ProtocolError::CallerNotOwner)));
        assert!(controller_authorization(true).is_ok());
    }

    #[test]
    fn unresolved_leg_hint_selects_only_the_current_phase_tuple() {
        use rumi_protocol_backend::state::ReserveRedemptionPhase as P;

        let mut row = test_journal(99);
        row.payout_memo = vec![8, 9];
        row.payout_created_at_time_ns = 88;
        row.treasury_ledger = Some(Principal::from_slice(&[35]));
        row.treasury_to = Some(Account { owner: Principal::from_slice(&[36]), subaccount: None });
        row.treasury_amount_e6s = Some(37);
        row.treasury_memo = Some(vec![3, 7]);
        row.treasury_created_at_time_ns = Some(38);
        row.refund_ledger = Some(Principal::from_slice(&[39]));
        row.refund_amount_e8s = Some(40);
        row.refund_memo = Some(vec![4, 0]);
        row.refund_created_at_time_ns = Some(41);

        row.phase = P::PullSubmitted;
        let hint = super::reserve_redemption_unresolved_leg_hint(&row).unwrap();
        assert_eq!(hint.leg, "pull");
        assert_eq!(hint.ledger, row.pull_ledger);
        assert_eq!(hint.from, row.pull_from);
        assert_eq!(hint.to, row.pull_to);
        assert_eq!(hint.amount, row.pull_amount_e8s);
        assert_eq!(hint.memo, row.pull_memo);
        assert_eq!(hint.created_at_time_ns, row.pull_created_at_time_ns);
        assert_eq!(hint.spender, Some(Account { owner: row.pull_to.owner, subaccount: None }));

        for phase in [P::PayoutSubmitted, P::PayoutAmbiguous] {
            row.phase = phase;
            let hint = super::reserve_redemption_unresolved_leg_hint(&row).unwrap();
            assert_eq!(hint.leg, "payout");
            assert_eq!(hint.ledger, row.payout_ledger);
            assert_eq!(hint.from, Account { owner: row.pull_to.owner, subaccount: row.payout_from_subaccount });
            assert_eq!(hint.to, row.payout_to);
            assert_eq!(hint.amount, row.payout_amount_e6s);
            assert_eq!(hint.memo, row.payout_memo);
            assert_eq!(hint.created_at_time_ns, row.payout_created_at_time_ns);
            assert_eq!(hint.spender, None);
        }

        for phase in [P::TreasuryFeeSubmitted, P::TreasuryFeeAmbiguous] {
            row.phase = phase;
            let hint = super::reserve_redemption_unresolved_leg_hint(&row).unwrap();
            assert_eq!(hint.leg, "treasury_fee");
            assert_eq!(hint.ledger, row.treasury_ledger.unwrap());
            assert_eq!(hint.from, Account { owner: row.pull_to.owner, subaccount: None });
            assert_eq!(hint.to, row.treasury_to.clone().unwrap());
            assert_eq!(hint.amount, row.treasury_amount_e6s.unwrap());
            assert_eq!(hint.memo, row.treasury_memo.clone().unwrap());
            assert_eq!(hint.created_at_time_ns, row.treasury_created_at_time_ns.unwrap());
            assert_eq!(hint.spender, None);
        }

        for phase in [P::RefundSubmitted, P::RefundRetrySubmitted] {
            row.phase = phase;
            let hint = super::reserve_redemption_unresolved_leg_hint(&row).unwrap();
            assert_eq!(hint.leg, "refund");
            assert_eq!(hint.ledger, row.refund_ledger.unwrap());
            assert_eq!(hint.from, Account { owner: row.pull_to.owner, subaccount: None });
            assert_eq!(hint.to, Account { owner: row.caller, subaccount: None });
            assert_eq!(hint.amount, row.refund_amount_e8s.unwrap());
            assert_eq!(hint.memo, row.refund_memo.clone().unwrap());
            assert_eq!(hint.created_at_time_ns, row.refund_created_at_time_ns.unwrap());
            assert_eq!(hint.spender, None);
        }

        for phase in [P::PullSettled, P::PayoutNoEffect, P::PayoutSettled, P::TreasuryFeeNoEffect, P::RefundNoEffect] {
            row.phase = phase;
            assert!(super::reserve_redemption_unresolved_leg_hint(&row).is_none());
        }
    }

    fn test_journal(operation_id: u128) -> ReserveRedemptionJournal {
        let owner = Principal::from_slice(&[31]);
        let ledger = Principal::from_slice(&[33]);
        let protocol = Principal::from_slice(&[34]);
        ReserveRedemptionJournal {
            operation_id,
            caller: owner,
            icusd_amount_e8s: 10_000,
            fee_icusd_e8s: 0,
            fee_stable_e6s: 0,
            raw_dust_refund_e8s: 0,
            pull_ledger: ledger,
            pull_from: Account { owner, subaccount: None },
            pull_to: Account { owner: protocol, subaccount: None },
            pull_amount_e8s: 10_000,
            pull_fee_e8s: None,
            pull_memo: operation_id.to_be_bytes().to_vec(),
            pull_created_at_time_ns: 1,
            pull_op_nonce: operation_id,
            payout_ledger: ledger,
            payout_from_subaccount: None,
            payout_to: Account { owner, subaccount: None },
            payout_amount_e6s: 100,
            payout_fee_e6s: None,
            payout_memo: operation_id.to_be_bytes().to_vec(),
            payout_created_at_time_ns: 1,
            payout_op_nonce: operation_id,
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
            pull_block_index: Some(7),
            payout_block_index: None,
            phase: ReserveRedemptionPhase::PayoutAmbiguous,
        }
    }
}

/// Reconcile only a held legacy tuple after a positive sealed receiver credit.
#[candid_method(update)]
#[update]
async fn reconcile_held_sp_interest_receipt(
    notification: rumi_protocol_backend::state::PendingStabilityPoolInterestNotification,
    manifest_hash: Vec<u8>,
) -> Result<bool, ProtocolError> {
    let caller=ic_cdk::api::caller();
    if !read_state(|s|can_inspect_held_interest_notifications(caller,s.developer_principal)) { return Err(ProtocolError::GenericError("Only developer may reconcile a held interest receipt".into())); }
    rumi_protocol_backend::treasury::reconcile_held_sp_interest_receipt(caller,notification,manifest_hash).await
}

/// Durable ordinary Stability Pool liquidation rail. The four wrappers are
/// intentionally isolated from the compatibility endpoints above so existing
/// clients keep their current Candid surface while the SP migrates to the
/// request-ID protocol.
#[candid_method(update)]
#[update]
async fn stability_pool_prepare_liquidation(
    request: rumi_protocol_backend::sp_liquidation::SpLiquidationRequest,
) -> Result<rumi_protocol_backend::sp_liquidation::SpLiquidationReceipt, ProtocolError> {
    rumi_protocol_backend::sp_liquidation::validate_caller()?;
    // Replay an already accepted request before freeze/oracle/freshness gates.
    // A lost prepare reply must not strand the durable reservation when the
    // protocol changes state before the SP retries the same immutable tuple.
    if let Some(receipt) = rumi_protocol_backend::sp_liquidation::replay_existing_prepare(&request)? {
        return Ok(receipt);
    }
    validate_call().await?;
    validate_liquidation_not_frozen()?;
    validate_price_for_liquidation()?;
    validate_freshness_for_vault(request.vault_id).await?;
    rumi_protocol_backend::sp_liquidation::prepare(request).await
}

#[candid_method(update)]
#[update]
async fn stability_pool_execute_liquidation(
    request_id: Vec<u8>,
) -> Result<rumi_protocol_backend::sp_liquidation::SpLiquidationReceipt, ProtocolError> {
    rumi_protocol_backend::sp_liquidation::validate_caller()?;
    validate_call().await?;
    validate_liquidation_not_frozen()?;
    rumi_protocol_backend::sp_liquidation::execute(request_id).await
}

/// Read-only incident diagnostic. Pin the vault in the implementation, not
/// a caller argument, and use the existing configured developer/operator gate.
#[candid_method(query)]
#[query]
fn get_vault215_sp_liquidation_diagnostic() -> Result<
    Vec<rumi_protocol_backend::sp_liquidation::Vault215SpLiquidationDiagnostic>,
    ProtocolError,
> {
    let caller = ic_cdk::api::caller();
    read_state(|state| {
        rumi_protocol_backend::sp_liquidation::vault215_diagnostic_for_operator(
            caller,
            state.developer_principal,
            &state.sp_liquidation_journals,
        )
    })
}

#[candid_method(query)]
#[query]
fn stability_pool_liquidation_status(
    request_id: Vec<u8>,
) -> Result<rumi_protocol_backend::sp_liquidation::SpLiquidationReceipt, ProtocolError> {
    rumi_protocol_backend::sp_liquidation::status(request_id)
}

#[candid_method(update)]
#[update]
fn stability_pool_cancel_liquidation(
    request_id: Vec<u8>,
) -> Result<rumi_protocol_backend::sp_liquidation::SpLiquidationReceipt, ProtocolError> {
    rumi_protocol_backend::sp_liquidation::cancel(request_id)
}

/// Bind an absent prepare retirement to every immutable request field and
/// its frozen payment ledger; no mutable admission gates run during recovery.
#[candid_method(update)]
#[update]
fn stability_pool_cancel_liquidation_bound(
    request: rumi_protocol_backend::sp_liquidation::SpLiquidationRequest,
    payment_ledger: Principal,
) -> Result<rumi_protocol_backend::sp_liquidation::SpLiquidationReceipt, ProtocolError> {
    rumi_protocol_backend::sp_liquidation::cancel_bound(request, payment_ledger)
}

/// Recovery-only wrapper: it deliberately skips the normal mode/oracle gate
/// because a positive proof for an already-dispatched immutable tuple must
/// remain usable after a freeze, price change, upgrade, or archive transition.
#[candid_method(update)]
#[update]
async fn stability_pool_reconcile_liquidation_payment(
    request_id: Vec<u8>,
    candidate_block_index: u64,
) -> Result<rumi_protocol_backend::sp_liquidation::SpLiquidationReceipt, ProtocolError> {
    rumi_protocol_backend::sp_liquidation::reconcile_payment(request_id, candidate_block_index).await
}

/// Recovery-only wrapper for the exact protocol-fee collateral transfer.
#[candid_method(update)]
#[update]
async fn stability_pool_reconcile_liquidation_protocol_fee(
    request_id: Vec<u8>,
    candidate_block_index: u64,
) -> Result<rumi_protocol_backend::sp_liquidation::SpLiquidationReceipt, ProtocolError> {
    rumi_protocol_backend::sp_liquidation::reconcile_protocol_fee(request_id, candidate_block_index).await
}

/// Recovery-only wrapper for the exact SP collateral payout. This can reattach
/// a generic worker's settled operation when its pending row has already been
/// removed, but only after the full frozen payout tuple proves the block.
#[candid_method(update)]
#[update]
async fn stability_pool_reconcile_liquidation_payout(
    request_id: Vec<u8>,
    candidate_block_index: u64,
) -> Result<rumi_protocol_backend::sp_liquidation::SpLiquidationReceipt, ProtocolError> {
    rumi_protocol_backend::sp_liquidation::reconcile_payout(request_id, candidate_block_index).await
}

#[candid_method(query)]
#[query]
fn get_nicp_redemption_claim() -> Option<rumi_protocol_backend::nicp_redemption::NicpRedemptionClaim> {
    rumi_protocol_backend::nicp_redemption::current()
}

#[candid_method(update)]
#[update]
async fn prepare_vault51_nicp_redemption(
    arg: rumi_protocol_backend::nicp_redemption::PrepareNicpRedemption,
) -> Result<rumi_protocol_backend::nicp_redemption::NicpRedemptionClaim, String> {
    rumi_protocol_backend::nicp_redemption::prepare(arg).await
}

#[candid_method(update)]
#[update]
async fn advance_vault51_nicp_redemption(
) -> Result<rumi_protocol_backend::nicp_redemption::NicpRedemptionClaim, String> {
    rumi_protocol_backend::nicp_redemption::advance().await
}

#[candid_method(update)]
#[update]
async fn refresh_vault51_redemption_claim() -> Result<rumi_protocol_backend::nicp_redemption::NicpRedemptionClaim, String> {
    rumi_protocol_backend::nicp_redemption::refresh_owner().await
}

#[candid_method(update)]
#[update]
async fn withdraw_vault51_settled_icp() -> Result<rumi_protocol_backend::nicp_redemption::NicpRedemptionClaim, String> {
    rumi_protocol_backend::nicp_redemption::withdraw_owner().await
}

#[candid_method(update)]
#[update]
async fn reconcile_vault51_icp_payout(block_index: u64) -> Result<rumi_protocol_backend::nicp_redemption::NicpRedemptionClaim, String> {
    rumi_protocol_backend::nicp_redemption::reconcile_owner_payout(block_index).await
}

/// Developer-only visibility into ledger receipts whose block indexes cannot
/// be represented by Rumi's historical `u64` event schemas. The presence of
/// any row intentionally holds all generic ICRC dispatches. There is no clear
/// endpoint: reconciliation requires an operation-specific source upgrade so
/// a confirmed transfer can never be discarded or retried as if it had no
/// effect.
#[candid_method(query)]
#[query]
fn get_unsupported_icrc_receipts(
) -> Result<Vec<rumi_protocol_backend::state::UnsupportedIcrcReceipt>, String> {
    let caller = ic_cdk::caller();
    if caller == Principal::anonymous()
        || !read_state(|state| state.developer_principal == caller)
    {
        return Err("Unauthorized: developer only".to_string());
    }

    Ok(read_state(|state| {
        state
            .unsupported_icrc_receipts
            .values()
            .cloned()
            .collect()
    }))
}

#[candid_method(update)]
#[update]
async fn reconcile_vault51_collateral_adoption(block_index: u64) -> Result<rumi_protocol_backend::nicp_redemption::NicpRedemptionClaim, String> {
    rumi_protocol_backend::nicp_redemption::adoption::reconcile(block_index).await
}

// Keep last: export_service! only collects #[candid_method]s declared above it.
#[cfg(test)]
candid::export_service!();
