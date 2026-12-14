//! Stable-memory storage backend for rumi_analytics.
//!
//! This module owns the `MemoryManager` and every `StableCell`, `StableLog`,
//! and `StableBTreeMap` the canister persists across upgrades.
//!
//! The MemoryId map is reserved in full from day one (even slots not yet used)
//! so that future phases never have to renumber. See
//! `docs/plans/2026-04-07-rumi-analytics-design.md` for the full layout.
//!
//! Invariant: no module other than `storage` imports `ic_stable_structures`.
//! All persistent reads and writes go through accessor functions defined here.

use candid::{CandidType, Decode, Encode, Principal};
use ic_stable_structures::{
    memory_manager::{MemoryId, MemoryManager, VirtualMemory},
    storable::{Bound, Storable},
    DefaultMemoryImpl, StableCell,
};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cell::RefCell;

pub type Memory = VirtualMemory<DefaultMemoryImpl>;

// --- Memory IDs ---
// Slot reservation map (must match docs/plans/2026-04-07-rumi-analytics-design.md):
//   0       SlimState (StableCell)
//   1-7     cursor cells (StableCell<u64>) - one per source stream
//   8       3pool v2 swap cursor (added 2026-05-02 with v2-tailing fix)
//   9       3pool v2 liquidity cursor (added 2026-05-02 with v2-tailing fix)
//   10-25   daily snapshot logs (paired idx/data, StableLog)
//   26-29   reserved
//   30-33   fast (5min) snapshot logs
//   34-37   reserved
//   38-41   hourly snapshot logs
//   42-43   reserved
//   44-51   per-event mirror logs
//   52-55   reserved
//   56-57   BalanceTracker maps (StableBTreeMap)
//   58-59   FirstSeen maps (StableBTreeMap)
//   60-62   AMM liquidity log + legacy positional cursor
//   63      AddMargin source-event dedupe index (StableBTreeMap)
//   64      AMM liquidity monotonic event-ID cursor

pub const MEM_SLIM_STATE: MemoryId = MemoryId::new(0);

// Cursors (Phase 4+)
pub const MEM_CURSOR_BACKEND_EVENTS: MemoryId = MemoryId::new(1);
pub const MEM_CURSOR_3POOL_SWAPS: MemoryId = MemoryId::new(2);
pub const MEM_CURSOR_3POOL_LIQUIDITY: MemoryId = MemoryId::new(3);
pub const MEM_CURSOR_3POOL_BLOCKS: MemoryId = MemoryId::new(4);
pub const MEM_CURSOR_AMM_SWAPS: MemoryId = MemoryId::new(5);
pub const MEM_CURSOR_STABILITY_EVENTS: MemoryId = MemoryId::new(6);
pub const MEM_CURSOR_ICUSD_BLOCKS: MemoryId = MemoryId::new(7);
// v2 cursors live alongside v1 cursors so the v1 logs (frozen at the
// dynamic-fee migration cutoff) and the v2 logs (live writes) are tailed
// independently — each maintains its own next-index-to-fetch.
pub const MEM_CURSOR_3POOL_SWAPS_V2: MemoryId = MemoryId::new(8);
pub const MEM_CURSOR_3POOL_LIQUIDITY_V2: MemoryId = MemoryId::new(9);

// Daily snapshot logs
pub const MEM_DAILY_TVL_IDX: MemoryId = MemoryId::new(10);
pub const MEM_DAILY_TVL_DATA: MemoryId = MemoryId::new(11);
pub const MEM_DAILY_VAULTS_IDX: MemoryId = MemoryId::new(12);
pub const MEM_DAILY_VAULTS_DATA: MemoryId = MemoryId::new(13);
pub const MEM_DAILY_HOLDERS_ICUSD_IDX: MemoryId = MemoryId::new(14);
pub const MEM_DAILY_HOLDERS_ICUSD_DATA: MemoryId = MemoryId::new(15);
pub const MEM_DAILY_HOLDERS_3USD_IDX: MemoryId = MemoryId::new(16);
pub const MEM_DAILY_HOLDERS_3USD_DATA: MemoryId = MemoryId::new(17);
pub const MEM_DAILY_LIQUIDATIONS_IDX: MemoryId = MemoryId::new(18);
pub const MEM_DAILY_LIQUIDATIONS_DATA: MemoryId = MemoryId::new(19);
pub const MEM_DAILY_SWAPS_IDX: MemoryId = MemoryId::new(20);
pub const MEM_DAILY_SWAPS_DATA: MemoryId = MemoryId::new(21);
pub const MEM_DAILY_FEES_IDX: MemoryId = MemoryId::new(22);
pub const MEM_DAILY_FEES_DATA: MemoryId = MemoryId::new(23);
pub const MEM_DAILY_STABILITY_IDX: MemoryId = MemoryId::new(24);
pub const MEM_DAILY_STABILITY_DATA: MemoryId = MemoryId::new(25);

// Fast (5min) snapshot logs
pub const MEM_FAST_PRICES_IDX: MemoryId = MemoryId::new(30);
pub const MEM_FAST_PRICES_DATA: MemoryId = MemoryId::new(31);
pub const MEM_FAST_3POOL_IDX: MemoryId = MemoryId::new(32);
pub const MEM_FAST_3POOL_DATA: MemoryId = MemoryId::new(33);

// Hourly snapshot logs
pub const MEM_HOURLY_CYCLES_IDX: MemoryId = MemoryId::new(38);
pub const MEM_HOURLY_CYCLES_DATA: MemoryId = MemoryId::new(39);
pub const MEM_HOURLY_FEE_CURVE_IDX: MemoryId = MemoryId::new(40);
pub const MEM_HOURLY_FEE_CURVE_DATA: MemoryId = MemoryId::new(41);

// Per-event mirror logs
pub const MEM_EVT_LIQUIDATIONS_IDX: MemoryId = MemoryId::new(44);
pub const MEM_EVT_LIQUIDATIONS_DATA: MemoryId = MemoryId::new(45);
pub const MEM_EVT_SWAPS_IDX: MemoryId = MemoryId::new(46);
pub const MEM_EVT_SWAPS_DATA: MemoryId = MemoryId::new(47);
pub const MEM_EVT_LIQUIDITY_IDX: MemoryId = MemoryId::new(48);
pub const MEM_EVT_LIQUIDITY_DATA: MemoryId = MemoryId::new(49);
pub const MEM_EVT_VAULTS_IDX: MemoryId = MemoryId::new(50);
pub const MEM_EVT_VAULTS_DATA: MemoryId = MemoryId::new(51);
pub const MEM_EVT_STABILITY_IDX: MemoryId = MemoryId::new(52);
pub const MEM_EVT_STABILITY_DATA: MemoryId = MemoryId::new(53);
pub const MEM_EVT_ADMIN_IDX: MemoryId = MemoryId::new(54);
pub const MEM_EVT_ADMIN_DATA: MemoryId = MemoryId::new(55);

// BalanceTracker maps (Phase 4)
pub const MEM_BAL_ICUSD: MemoryId = MemoryId::new(56);
pub const MEM_BAL_3USD: MemoryId = MemoryId::new(57);
pub const MEM_FIRSTSEEN_ICUSD: MemoryId = MemoryId::new(58);
pub const MEM_FIRSTSEEN_3USD: MemoryId = MemoryId::new(59);

// AMM liquidity event mirror + cursor (added 2026-04-30 with vault_equity work).
pub const MEM_EVT_AMM_LIQUIDITY_IDX: MemoryId = MemoryId::new(60);
pub const MEM_EVT_AMM_LIQUIDITY_DATA: MemoryId = MemoryId::new(61);
/// Retired positional cursor. Its stable-memory slot must remain reserved so
/// existing canisters keep the original memory layout.
#[allow(dead_code)]
pub const MEM_CURSOR_AMM_LIQUIDITY: MemoryId = MemoryId::new(62);
pub const MEM_ADD_MARGIN_EVENT_IDS: MemoryId = MemoryId::new(63);
pub const MEM_CURSOR_AMM_LIQUIDITY_ID: MemoryId = MemoryId::new(64);

// --- SlimState ---
// Bounded residual heap state. Written to MemoryId 0 via StableCell. Holds
// only small fixed-size values; never any unbounded collections.
//
// Cursors are deliberately NOT in here: they live in their own StableCells
// (MemoryIds 1-7) so cursor advancement is atomic with the StableLog write
// that uses it.

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct SlimState {
    /// Admin principal authorized to call mutating endpoints.
    pub admin: Principal,
    /// Source canister IDs (configurable so we can wire test fixtures).
    pub sources: SourceCanisterIds,
    /// Cached circulating supply for /api/supply, refreshed by the staggered
    /// pull schedule (300s per source by default).
    /// `None` until the first successful refresh after canister start.
    pub circulating_supply_icusd_e8s: Option<u128>,
    pub circulating_supply_3usd_e8s: Option<u128>,
    /// Last successful daily snapshot timestamp (ns).
    pub last_daily_snapshot_ns: u64,
    /// Per-source error counters incremented on inter-canister call failures.
    pub error_counters: ErrorCounters,
    // Phase 4: Cursor metadata (persisted across upgrades)
    pub cursor_last_success: Option<std::collections::HashMap<u8, u64>>,
    pub cursor_last_error: Option<std::collections::HashMap<u8, String>>,
    pub cursor_source_counts: Option<std::collections::HashMap<u8, u64>>,
    // Phase 4: Backfill flags
    pub backfill_active_icusd: Option<bool>,
    pub backfill_active_3usd: Option<bool>,
    // Phase 4: Pull cycle tracking
    pub last_pull_cycle_ns: Option<u64>,
    /// Per-collateral-token decimal counts, sourced from `get_collateral_totals`
    /// each fast-collector cycle. Used by USD-pricing helpers for tokens whose
    /// native decimals differ from 8 (ckETH=18, ckUSDT=6, etc). `None` until
    /// the first successful fast-collector run after upgrade.
    #[serde(default)]
    pub collateral_decimals: Option<std::collections::HashMap<Principal, u8>>,
    /// Highest backend event id processed by the AddMarginToVault one-shot
    /// backfill. The original tailer dropped those events on the floor, so a
    /// post-fix upgrade needs to walk the historical log to surface them as
    /// CollateralDeposited analytics rows. `Some(n)` means events 0..n have
    /// been swept; resume from `n` on the next admin call. `None` means the
    /// backfill has not run yet on this canister.
    #[serde(default)]
    pub add_margin_backfill_cursor: Option<u64>,
    /// Bounded migration cursor for rebuilding the AddMargin dedupe index
    /// from existing vault-event rows after an upgrade.
    #[serde(default)]
    pub add_margin_dedupe_index_cursor: Option<u64>,
    /// Whether the existing vault-event log has been indexed for AddMargin.
    #[serde(default)]
    pub add_margin_dedupe_index_ready: Option<bool>,
    /// Latest AMM pool composition (reserves + LP supply + token pair),
    /// refreshed every fast-collector cycle. Used by `address_value` to
    /// price each LP position as `(lp_shares / total_lp_shares) ×
    /// (reserve_a × price_a + reserve_b × price_b)`. Heap-only because
    /// queries can't make inter-canister calls — the cache is wiped on
    /// upgrade and re-populated on the first fast tick (which the post_
    /// upgrade hook fires immediately, see timers.rs). `None` until the
    /// first successful AMM `get_pools` after upgrade.
    #[serde(default)]
    pub amm_pools: Option<Vec<AmmPoolSnapshot>>,
    /// Wave-9d DOS-010: per-source `next_pull_at_ns` deadlines for the
    /// staggered pull cycle. Source ids match `pull_schedule::SOURCE_ID_*`
    /// (tailers reuse their `cursors::CURSOR_ID_*` value). Persisted so
    /// staggering offsets survive upgrade. `None` on legacy snapshots →
    /// re-seeded on `post_upgrade`.
    #[serde(default)]
    pub source_next_pull_ns: Option<std::collections::HashMap<u8, u64>>,
    /// Cycle-burn tuning (2026-07-02): admin override for the per-source pull
    /// window, in seconds. `None` → use `pull_schedule::PULL_CYCLE_PERIOD_NS`
    /// (300s). Set via `set_pull_schedule` so cadence can be retuned without a
    /// redeploy; persisted so the choice survives upgrade.
    #[serde(default)]
    pub pull_period_secs_override: Option<u64>,
    /// Admin override for the schedule-walker tick, in seconds. `None` → use
    /// `pull_schedule::PULL_CYCLE_TICK_SECS` (30s). Persisted across upgrade.
    #[serde(default)]
    pub pull_tick_secs_override: Option<u64>,
    /// Schedule-layout version of the persisted `source_next_pull_ns`. `None`
    /// on snapshots predating the 300s window. When it trails
    /// `pull_schedule::CURRENT_SCHEDULE_LAYOUT`, `setup_timers` re-spreads the
    /// schedule once (so old 60s-window deadlines don't leave every source
    /// firing in a single post-upgrade burst) and bumps it.
    #[serde(default)]
    pub schedule_layout_version: Option<u32>,
    /// One-time cutover from the pre-recovery AMM liquidity event namespace
    /// to the current monotonic event-ID namespace.  The AMM's historical
    /// recovery reset event IDs to zero, so neither the legacy positional
    /// cursor nor the last mirrored source ID can seed the new generation.
    ///
    /// `cursor` and `target` make the cutover resumable in bounded pages.
    /// `complete` permanently prevents legacy cursor values from being
    /// consulted again after the current generation has been enumerated.
    #[serde(default)]
    pub amm_liquidity_generation_cutover_cursor: Option<u64>,
    #[serde(default)]
    pub amm_liquidity_generation_cutover_target: Option<u64>,
    #[serde(default)]
    pub amm_liquidity_generation_cutover_complete: Option<bool>,
    /// ICRC-1 accounts on the production icUSD ledger that escrow icUSD for a
    /// bridged token on another chain (BB-58). Their balances are subtracted
    /// from `icrc1_total_supply` when refreshing the circulating supply.
    /// `None` (or empty) means no subtraction, today's behavior. Set only by
    /// the admin method `admin_set_bridge_escrow_accounts`. Candid `Decode!`
    /// does not honor `serde(default)`, so this stays an `opt`: a snapshot
    /// written before the field existed decodes it as `None`.
    #[serde(default)]
    pub bridge_escrow_accounts: Option<Vec<icrc_ledger_types::icrc1::account::Account>>,
}

/// Snapshot of one AMM pool's composition for portfolio LP valuation.
#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct AmmPoolSnapshot {
    pub pool_id: String,
    pub token_a: Principal,
    pub token_b: Principal,
    pub reserve_a: u128,
    pub reserve_b: u128,
    pub total_lp_shares: u128,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct SourceCanisterIds {
    pub backend: Principal,
    pub icusd_ledger: Principal,
    pub three_pool: Principal,
    pub stability_pool: Principal,
    pub amm: Principal,
}

#[derive(CandidType, Clone, Debug, Default, Serialize, Deserialize)]
pub struct ErrorCounters {
    pub backend: u64,
    pub icusd_ledger: u64,
    pub three_pool: u64,
    pub stability_pool: u64,
    pub amm: u64,
}

impl Default for SlimState {
    fn default() -> Self {
        Self {
            admin: Principal::anonymous(),
            sources: SourceCanisterIds {
                backend: Principal::anonymous(),
                icusd_ledger: Principal::anonymous(),
                three_pool: Principal::anonymous(),
                stability_pool: Principal::anonymous(),
                amm: Principal::anonymous(),
            },
            circulating_supply_icusd_e8s: None,
            circulating_supply_3usd_e8s: None,
            last_daily_snapshot_ns: 0,
            error_counters: ErrorCounters::default(),
            cursor_last_success: None,
            cursor_last_error: None,
            cursor_source_counts: None,
            backfill_active_icusd: None,
            backfill_active_3usd: None,
            last_pull_cycle_ns: None,
            collateral_decimals: None,
            add_margin_backfill_cursor: None,
            add_margin_dedupe_index_cursor: None,
            add_margin_dedupe_index_ready: None,
            amm_pools: None,
            source_next_pull_ns: None,
            pull_period_secs_override: None,
            pull_tick_secs_override: None,
            schedule_layout_version: None,
            amm_liquidity_generation_cutover_cursor: None,
            amm_liquidity_generation_cutover_target: None,
            amm_liquidity_generation_cutover_complete: None,
            bridge_escrow_accounts: None,
        }
    }
}

impl Storable for SlimState {
    fn to_bytes(&self) -> Cow<'_, [u8]> {
        Cow::Owned(Encode!(self).expect("SlimState encode"))
    }
    fn from_bytes(bytes: Cow<'_, [u8]>) -> Self {
        Decode!(bytes.as_ref(), Self).expect("SlimState decode")
    }
    const BOUND: Bound = Bound::Unbounded;
}

// --- DailyTvlRow ---
// First snapshot row type. Subsequent phases add more row types in their own
// modules.

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct DailyTvlRow {
    pub timestamp_ns: u64,
    pub total_icp_collateral_e8s: u128,
    pub total_icusd_supply_e8s: u128,
    pub system_collateral_ratio_bps: u32,
    // Phase 3 additions (Option for backward compat with existing rows)
    pub stability_pool_deposits_e8s: Option<u64>,
    pub three_pool_reserve_0_e8s: Option<u128>,
    pub three_pool_reserve_1_e8s: Option<u128>,
    pub three_pool_reserve_2_e8s: Option<u128>,
    pub three_pool_virtual_price_e18: Option<u128>,
    pub three_pool_lp_supply_e8s: Option<u128>,
    // AMM1 (3USD/ICP) additions (trailing optionals; Candid decodes missing rows
    // as None, matching the "Phase 3 additions" backward-compat pattern above).
    pub amm_tvl_usd_e8s: Option<u128>,
    pub amm_rewards_e8s: Option<u128>,
}

impl Storable for DailyTvlRow {
    fn to_bytes(&self) -> Cow<'_, [u8]> {
        Cow::Owned(Encode!(self).expect("DailyTvlRow encode"))
    }
    fn from_bytes(bytes: Cow<'_, [u8]>) -> Self {
        Decode!(bytes.as_ref(), Self).expect("DailyTvlRow decode")
    }
    const BOUND: Bound = Bound::Unbounded;
}

// --- CollateralStats, DailyVaultSnapshotRow, DailyStabilityRow ---

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct CollateralStats {
    pub collateral_type: Principal,
    pub vault_count: u32,
    pub total_collateral_e8s: u64,
    pub total_debt_e8s: u64,
    pub min_cr_bps: u32,
    pub max_cr_bps: u32,
    pub median_cr_bps: u32,
    pub price_usd_e8s: u64,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct DailyVaultSnapshotRow {
    pub timestamp_ns: u64,
    pub total_vault_count: u32,
    pub total_collateral_usd_e8s: u64,
    pub total_debt_e8s: u64,
    pub median_cr_bps: u32,
    pub collaterals: Vec<CollateralStats>,
}

impl Storable for DailyVaultSnapshotRow {
    fn to_bytes(&self) -> Cow<'_, [u8]> {
        Cow::Owned(Encode!(self).expect("DailyVaultSnapshotRow encode"))
    }
    fn from_bytes(bytes: Cow<'_, [u8]>) -> Self {
        Decode!(bytes.as_ref(), Self).expect("DailyVaultSnapshotRow decode")
    }
    const BOUND: Bound = Bound::Unbounded;
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct DailyStabilityRow {
    pub timestamp_ns: u64,
    pub total_deposits_e8s: u64,
    pub total_depositors: u64,
    pub total_liquidations_executed: u64,
    pub total_interest_received_e8s: u64,
    pub stablecoin_balances: Vec<(Principal, u64)>,
    pub collateral_gains: Vec<(Principal, u64)>,
}

impl Storable for DailyStabilityRow {
    fn to_bytes(&self) -> Cow<'_, [u8]> {
        Cow::Owned(Encode!(self).expect("DailyStabilityRow encode"))
    }
    fn from_bytes(bytes: Cow<'_, [u8]>) -> Self {
        Decode!(bytes.as_ref(), Self).expect("DailyStabilityRow decode")
    }
    const BOUND: Bound = Bound::Unbounded;
}

// --- Memory manager and instantiated structures ---

thread_local! {
    static MEMORY_MANAGER: RefCell<MemoryManager<DefaultMemoryImpl>> =
        RefCell::new(MemoryManager::init(DefaultMemoryImpl::default()));

    static SLIM_CELL: RefCell<StableCell<SlimState, Memory>> = RefCell::new({
        let mem = MEMORY_MANAGER.with(|m| m.borrow().get(MEM_SLIM_STATE));
        StableCell::init(mem, SlimState::default())
            .expect("init SlimState cell")
    });

    static DAILY_TVL_LOG: RefCell<ic_stable_structures::StableLog<DailyTvlRow, Memory, Memory>> =
        RefCell::new({
            let idx = MEMORY_MANAGER.with(|m| m.borrow().get(MEM_DAILY_TVL_IDX));
            let data = MEMORY_MANAGER.with(|m| m.borrow().get(MEM_DAILY_TVL_DATA));
            ic_stable_structures::StableLog::init(idx, data)
                .expect("init DAILY_TVL log")
        });

    static DAILY_VAULTS_LOG: RefCell<ic_stable_structures::StableLog<DailyVaultSnapshotRow, Memory, Memory>> =
        RefCell::new({
            let idx = MEMORY_MANAGER.with(|m| m.borrow().get(MEM_DAILY_VAULTS_IDX));
            let data = MEMORY_MANAGER.with(|m| m.borrow().get(MEM_DAILY_VAULTS_DATA));
            ic_stable_structures::StableLog::init(idx, data)
                .expect("init DAILY_VAULTS log")
        });

    static DAILY_STABILITY_LOG: RefCell<ic_stable_structures::StableLog<DailyStabilityRow, Memory, Memory>> =
        RefCell::new({
            let idx = MEMORY_MANAGER.with(|m| m.borrow().get(MEM_DAILY_STABILITY_IDX));
            let data = MEMORY_MANAGER.with(|m| m.borrow().get(MEM_DAILY_STABILITY_DATA));
            ic_stable_structures::StableLog::init(idx, data)
                .expect("init DAILY_STABILITY log")
        });
}

// --- Public accessors ---

pub fn get_slim() -> SlimState {
    SLIM_CELL.with(|c| c.borrow().get().clone())
}

pub fn set_slim(s: SlimState) {
    SLIM_CELL.with(|c| {
        c.borrow_mut().set(s).expect("set SlimState cell");
    });
}

#[allow(dead_code)]
pub fn mutate_slim<F: FnOnce(&mut SlimState)>(f: F) {
    let mut s = get_slim();
    f(&mut s);
    set_slim(s);
}

pub mod daily_tvl {
    use super::*;

    pub fn push(row: DailyTvlRow) {
        DAILY_TVL_LOG.with(|log| {
            log.borrow_mut().append(&row).expect("append DAILY_TVL");
        });
    }

    pub fn len() -> u64 {
        DAILY_TVL_LOG.with(|log| log.borrow().len())
    }

    pub fn get(index: u64) -> Option<DailyTvlRow> {
        DAILY_TVL_LOG.with(|log| log.borrow().get(index))
    }

    /// Iterate rows whose `timestamp_ns` falls in `[from_ts, to_ts)`, returning
    /// at most `limit` rows starting at the row whose timestamp is `>= from_ts`.
    ///
    /// **Phase 1 simplification (deviation from spec)**: this uses a linear
    /// scan instead of the binary search the spec calls for. Phase 1 ships
    /// with at most ~30 daily rows in the log; linear scan is O(n) over a
    /// trivially small n. Binary search is added in a later phase once any
    /// historical log grows past ~10k rows. Documenting the deviation here
    /// so the next phase has an obvious place to fix it.
    pub fn range(from_ts: u64, to_ts: u64, limit: usize) -> Vec<DailyTvlRow> {
        let mut out = Vec::new();
        DAILY_TVL_LOG.with(|log| {
            let log = log.borrow();
            let n = log.len();
            for i in 0..n {
                if let Some(row) = log.get(i) {
                    if row.timestamp_ns >= to_ts {
                        break;
                    }
                    if row.timestamp_ns >= from_ts {
                        out.push(row);
                        if out.len() >= limit {
                            break;
                        }
                    }
                }
            }
        });
        out
    }
}

pub mod daily_vaults {
    use super::*;

    pub fn push(row: DailyVaultSnapshotRow) {
        DAILY_VAULTS_LOG.with(|log| {
            log.borrow_mut().append(&row).expect("append DAILY_VAULTS");
        });
    }

    pub fn len() -> u64 {
        DAILY_VAULTS_LOG.with(|log| log.borrow().len())
    }

    pub fn get(index: u64) -> Option<DailyVaultSnapshotRow> {
        DAILY_VAULTS_LOG.with(|log| log.borrow().get(index))
    }

    pub fn range(from_ts: u64, to_ts: u64, limit: usize) -> Vec<DailyVaultSnapshotRow> {
        let mut out = Vec::new();
        DAILY_VAULTS_LOG.with(|log| {
            let log = log.borrow();
            let n = log.len();
            for i in 0..n {
                if let Some(row) = log.get(i) {
                    if row.timestamp_ns >= to_ts {
                        break;
                    }
                    if row.timestamp_ns >= from_ts {
                        out.push(row);
                        if out.len() >= limit {
                            break;
                        }
                    }
                }
            }
        });
        out
    }
}

#[allow(dead_code)]
pub mod daily_stability {
    use super::*;

    pub fn push(row: DailyStabilityRow) {
        DAILY_STABILITY_LOG.with(|log| {
            log.borrow_mut()
                .append(&row)
                .expect("append DAILY_STABILITY");
        });
    }

    pub fn len() -> u64 {
        DAILY_STABILITY_LOG.with(|log| log.borrow().len())
    }

    pub fn get(index: u64) -> Option<DailyStabilityRow> {
        DAILY_STABILITY_LOG.with(|log| log.borrow().get(index))
    }

    pub fn range(from_ts: u64, to_ts: u64, limit: usize) -> Vec<DailyStabilityRow> {
        let mut out = Vec::new();
        DAILY_STABILITY_LOG.with(|log| {
            let log = log.borrow();
            let n = log.len();
            for i in 0..n {
                if let Some(row) = log.get(i) {
                    if row.timestamp_ns >= to_ts {
                        break;
                    }
                    if row.timestamp_ns >= from_ts {
                        out.push(row);
                        if out.len() >= limit {
                            break;
                        }
                    }
                }
            }
        });
        out
    }
}

pub mod balance_tracker;
pub mod cursors;
pub mod events;
pub mod fast;
pub mod holders;
pub mod hourly;
pub mod rollups;

/// Get a virtual memory from the shared MemoryManager. Used by submodules.
pub(crate) fn get_memory(id: MemoryId) -> Memory {
    MEMORY_MANAGER.with(|m| m.borrow().get(id))
}

#[cfg(test)]
mod slim_state_upgrade_tests {
    use super::*;

    /// `SlimState` as persisted BEFORE the 2026-07-02 cycle-burn tuning added
    /// `pull_period_secs_override`, `pull_tick_secs_override`, and
    /// `schedule_layout_version`. A live mainnet blob has exactly this shape.
    /// The current `SlimState` must decode it without a trap (the UPG-002
    /// state-wipe class), with the three new `opt` fields defaulting to `None`.
    #[derive(CandidType, Serialize, Deserialize)]
    struct SlimStateLegacy {
        admin: Principal,
        sources: SourceCanisterIds,
        circulating_supply_icusd_e8s: Option<u128>,
        circulating_supply_3usd_e8s: Option<u128>,
        last_daily_snapshot_ns: u64,
        error_counters: ErrorCounters,
        cursor_last_success: Option<std::collections::HashMap<u8, u64>>,
        cursor_last_error: Option<std::collections::HashMap<u8, String>>,
        cursor_source_counts: Option<std::collections::HashMap<u8, u64>>,
        backfill_active_icusd: Option<bool>,
        backfill_active_3usd: Option<bool>,
        last_pull_cycle_ns: Option<u64>,
        collateral_decimals: Option<std::collections::HashMap<Principal, u8>>,
        add_margin_backfill_cursor: Option<u64>,
        amm_pools: Option<Vec<AmmPoolSnapshot>>,
        source_next_pull_ns: Option<std::collections::HashMap<u8, u64>>,
    }

    #[test]
    fn decodes_legacy_slim_state_without_new_schedule_fields() {
        let mut counts = std::collections::HashMap::new();
        counts.insert(1u8, 42u64);
        let mut sched = std::collections::HashMap::new();
        sched.insert(0u8, 1_000u64);

        let legacy = SlimStateLegacy {
            admin: Principal::from_slice(&[7]),
            sources: SourceCanisterIds {
                backend: Principal::from_slice(&[2]),
                icusd_ledger: Principal::from_slice(&[3]),
                three_pool: Principal::from_slice(&[4]),
                stability_pool: Principal::from_slice(&[5]),
                amm: Principal::from_slice(&[6]),
            },
            circulating_supply_icusd_e8s: Some(123),
            circulating_supply_3usd_e8s: None,
            last_daily_snapshot_ns: 999,
            error_counters: ErrorCounters {
                backend: 1,
                ..Default::default()
            },
            cursor_last_success: Some(counts.clone()),
            cursor_last_error: None,
            cursor_source_counts: Some(counts),
            backfill_active_icusd: Some(false),
            backfill_active_3usd: None,
            last_pull_cycle_ns: Some(555),
            collateral_decimals: None,
            add_margin_backfill_cursor: Some(10),
            amm_pools: None,
            source_next_pull_ns: Some(sched.clone()),
        };

        let bytes = Encode!(&legacy).expect("encode legacy SlimState");
        let decoded: SlimState = Decode!(&bytes, SlimState)
            .expect("decode legacy SlimState as current schema (no UPG-002 wipe)");

        // Pre-existing fields survive verbatim.
        assert_eq!(decoded.admin, Principal::from_slice(&[7]));
        assert_eq!(decoded.sources.backend, Principal::from_slice(&[2]));
        assert_eq!(decoded.circulating_supply_icusd_e8s, Some(123));
        assert_eq!(decoded.last_daily_snapshot_ns, 999);
        assert_eq!(decoded.error_counters.backend, 1);
        assert_eq!(decoded.add_margin_backfill_cursor, Some(10));
        assert_eq!(decoded.source_next_pull_ns, Some(sched));

        // New fields default to None — the safe "use compiled-in defaults" state.
        assert_eq!(decoded.pull_period_secs_override, None);
        assert_eq!(decoded.pull_tick_secs_override, None);
        assert_eq!(decoded.schedule_layout_version, None);
        assert_eq!(decoded.add_margin_dedupe_index_cursor, None);
        assert_eq!(decoded.add_margin_dedupe_index_ready, None);
        assert_eq!(decoded.amm_liquidity_generation_cutover_cursor, None);
        assert_eq!(decoded.amm_liquidity_generation_cutover_target, None);
        assert_eq!(decoded.amm_liquidity_generation_cutover_complete, None);
        assert_eq!(decoded.bridge_escrow_accounts, None);
    }

    /// `SlimState` as persisted by the build that preceded BB-58: every field
    /// except `bridge_escrow_accounts`. A live snapshot has exactly this shape
    /// once that build has run, so the BB-58 build must decode it (no UPG-002
    /// wipe) with the escrow list as `None` and the cached supply untouched.
    #[derive(CandidType, Serialize, Deserialize)]
    struct SlimStatePreBridgeEscrow {
        admin: Principal,
        sources: SourceCanisterIds,
        circulating_supply_icusd_e8s: Option<u128>,
        circulating_supply_3usd_e8s: Option<u128>,
        last_daily_snapshot_ns: u64,
        error_counters: ErrorCounters,
        cursor_last_success: Option<std::collections::HashMap<u8, u64>>,
        cursor_last_error: Option<std::collections::HashMap<u8, String>>,
        cursor_source_counts: Option<std::collections::HashMap<u8, u64>>,
        backfill_active_icusd: Option<bool>,
        backfill_active_3usd: Option<bool>,
        last_pull_cycle_ns: Option<u64>,
        collateral_decimals: Option<std::collections::HashMap<Principal, u8>>,
        add_margin_backfill_cursor: Option<u64>,
        add_margin_dedupe_index_cursor: Option<u64>,
        add_margin_dedupe_index_ready: Option<bool>,
        amm_pools: Option<Vec<AmmPoolSnapshot>>,
        source_next_pull_ns: Option<std::collections::HashMap<u8, u64>>,
        pull_period_secs_override: Option<u64>,
        pull_tick_secs_override: Option<u64>,
        schedule_layout_version: Option<u32>,
        amm_liquidity_generation_cutover_cursor: Option<u64>,
        amm_liquidity_generation_cutover_target: Option<u64>,
        amm_liquidity_generation_cutover_complete: Option<bool>,
    }

    #[test]
    fn decodes_pre_bridge_escrow_slim_state_with_none_escrow_list() {
        let legacy = SlimStatePreBridgeEscrow {
            admin: Principal::from_slice(&[7]),
            sources: SourceCanisterIds {
                backend: Principal::from_slice(&[2]),
                icusd_ledger: Principal::from_slice(&[3]),
                three_pool: Principal::from_slice(&[4]),
                stability_pool: Principal::from_slice(&[5]),
                amm: Principal::from_slice(&[6]),
            },
            circulating_supply_icusd_e8s: Some(123),
            circulating_supply_3usd_e8s: Some(456),
            last_daily_snapshot_ns: 999,
            error_counters: ErrorCounters::default(),
            cursor_last_success: None,
            cursor_last_error: None,
            cursor_source_counts: None,
            backfill_active_icusd: None,
            backfill_active_3usd: None,
            last_pull_cycle_ns: Some(555),
            collateral_decimals: None,
            add_margin_backfill_cursor: Some(10),
            add_margin_dedupe_index_cursor: Some(11),
            add_margin_dedupe_index_ready: Some(true),
            amm_pools: None,
            source_next_pull_ns: None,
            pull_period_secs_override: Some(300),
            pull_tick_secs_override: Some(30),
            schedule_layout_version: Some(2),
            amm_liquidity_generation_cutover_cursor: Some(5),
            amm_liquidity_generation_cutover_target: Some(8),
            amm_liquidity_generation_cutover_complete: Some(false),
        };

        let bytes = Encode!(&legacy).expect("encode pre-BB-58 SlimState");
        let decoded: SlimState = Decode!(&bytes, SlimState)
            .expect("decode pre-BB-58 SlimState as current schema (no UPG-002 wipe)");

        assert_eq!(decoded.admin, Principal::from_slice(&[7]));
        assert_eq!(decoded.circulating_supply_icusd_e8s, Some(123));
        assert_eq!(decoded.circulating_supply_3usd_e8s, Some(456));
        assert_eq!(decoded.pull_period_secs_override, Some(300));
        assert_eq!(decoded.schedule_layout_version, Some(2));
        assert_eq!(decoded.add_margin_dedupe_index_cursor, Some(11));
        assert_eq!(decoded.add_margin_dedupe_index_ready, Some(true));
        assert_eq!(decoded.amm_liquidity_generation_cutover_cursor, Some(5));
        assert_eq!(decoded.amm_liquidity_generation_cutover_target, Some(8));
        assert_eq!(
            decoded.amm_liquidity_generation_cutover_complete,
            Some(false)
        );
        assert_eq!(decoded.bridge_escrow_accounts, None);
    }

    #[test]
    fn bridge_escrow_accounts_round_trip_through_the_storable_encoding() {
        use icrc_ledger_types::icrc1::account::Account;
        let mut sub = [0u8; 32];
        sub[0] = 9;
        let accounts = vec![
            Account {
                owner: Principal::from_slice(&[1]),
                subaccount: None,
            },
            Account {
                owner: Principal::from_slice(&[2]),
                subaccount: Some(sub),
            },
        ];
        let mut s = SlimState::default();
        s.bridge_escrow_accounts = Some(accounts.clone());

        let bytes = <SlimState as Storable>::to_bytes(&s);
        let decoded = <SlimState as Storable>::from_bytes(bytes);

        assert_eq!(decoded.bridge_escrow_accounts, Some(accounts));
        // The decoded subaccount is byte-exact, not just ledger-equivalent.
        assert_eq!(
            decoded.bridge_escrow_accounts.unwrap()[1].subaccount,
            Some(sub)
        );
    }

    #[test]
    fn current_slim_state_round_trips_with_new_fields_set() {
        let mut s = SlimState::default();
        s.pull_period_secs_override = Some(600);
        s.pull_tick_secs_override = Some(20);
        s.schedule_layout_version = Some(2);
        s.add_margin_dedupe_index_cursor = Some(123);
        s.add_margin_dedupe_index_ready = Some(true);
        s.amm_liquidity_generation_cutover_cursor = Some(5);
        s.amm_liquidity_generation_cutover_target = Some(5);
        s.amm_liquidity_generation_cutover_complete = Some(true);

        let bytes = <SlimState as Storable>::to_bytes(&s);
        let decoded = <SlimState as Storable>::from_bytes(bytes);

        assert_eq!(decoded.pull_period_secs_override, Some(600));
        assert_eq!(decoded.pull_tick_secs_override, Some(20));
        assert_eq!(decoded.schedule_layout_version, Some(2));
        assert_eq!(decoded.add_margin_dedupe_index_cursor, Some(123));
        assert_eq!(decoded.add_margin_dedupe_index_ready, Some(true));
        assert_eq!(decoded.amm_liquidity_generation_cutover_cursor, Some(5));
        assert_eq!(decoded.amm_liquidity_generation_cutover_target, Some(5));
        assert_eq!(
            decoded.amm_liquidity_generation_cutover_complete,
            Some(true)
        );
    }
}
