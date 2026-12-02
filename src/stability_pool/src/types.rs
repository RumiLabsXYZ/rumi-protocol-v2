use candid::{CandidType, Deserialize, Nat, Principal};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

pub const BOB_COLLATERAL_PRINCIPAL: &str = "7pail-xaaaa-aaaas-aabmq-cai";
pub const EXE_COLLATERAL_PRINCIPAL: &str = "rh2pm-ryaaa-aaaan-qeniq-cai";
pub const CKDOGE_COLLATERAL_PRINCIPAL: &str = "efmc5-wyaaa-aaaar-qb3wa-cai";

pub fn bob_collateral() -> Principal {
    Principal::from_text(BOB_COLLATERAL_PRINCIPAL)
        .expect("BOB collateral principal is a valid principal")
}

pub fn exe_collateral() -> Principal {
    Principal::from_text(EXE_COLLATERAL_PRINCIPAL)
        .expect("EXE collateral principal is a valid principal")
}

pub fn ckdoge_collateral() -> Principal {
    Principal::from_text(CKDOGE_COLLATERAL_PRINCIPAL)
        .expect("ckDOGE collateral principal is a valid principal")
}

/// Collateral types in one-way wind-down: existing positions may exit via
/// `opt_out_collateral`, but neither a new nor a former participant may
/// create fresh liquidation exposure to them. Add to this set (not the call
/// sites) when another collateral is sunset.
pub fn sunset_collaterals() -> BTreeSet<Principal> {
    BTreeSet::from([bob_collateral(), exe_collateral(), ckdoge_collateral()])
}

// ──────────────────────────────────────────────────────────────
// Registry types (dynamic, admin-configurable)
// ──────────────────────────────────────────────────────────────

/// Configuration for an accepted stablecoin deposit token.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StablecoinConfig {
    pub ledger_id: Principal,
    pub symbol: String,
    pub decimals: u8,
    /// Higher priority = consumed first during liquidations.
    /// e.g. ckstables = 2, icUSD = 1.
    pub priority: u8,
    /// false = no new deposits accepted, existing balances still withdrawable/consumable.
    pub is_active: bool,
    /// ICRC-1 transfer/approve fee in native token units.
    /// Used to deduct approve fees from tracked balances so accounting stays accurate.
    #[serde(default)]
    pub transfer_fee: Option<u64>,
    /// True if this token is an LP token requiring special liquidation handling.
    #[serde(default)]
    pub is_lp_token: Option<bool>,
    /// Pool canister to call for LP token burn operations (e.g., 3pool canister).
    #[serde(default)]
    pub underlying_pool: Option<Principal>,
}

/// Per-stablecoin reconciliation of the pool's tracked aggregate against its
/// live on-ledger balance. `validate_pool_state` only checks internal
/// book-vs-book consistency and never touches the ledger, so a physical
/// outflow that isn't mirrored in the books (a stranded refund, an
/// under-booked liquidation fee) stays invisible until a withdrawal trips the
/// `InsufficientPoolBalance` guard. This surfaces that drift directly.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerReconciliationEntry {
    pub ledger: Principal,
    pub symbol: String,
    /// `total_stablecoin_balances[ledger]` — what the books say depositors are owed.
    pub recorded_e8s: u64,
    /// Live `icrc1_balance_of(pool)` on that ledger.
    pub live_e8s: u64,
    /// `live_e8s - recorded_e8s`. Negative = shortfall (books above ledger →
    /// withdrawals for non-sole holders will be blocked). Positive = surplus (safe).
    pub delta_e8s: i64,
    /// `live_e8s >= recorded_e8s`. False means a shortfall needs remediation.
    pub healthy: bool,
}

/// Subset of backend CollateralConfig needed by the pool.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollateralInfo {
    pub ledger_id: Principal,
    pub symbol: String,
    pub decimals: u8,
    pub status: CollateralStatus,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CollateralStatus {
    Active,
    Paused,
    Frozen,
    Sunset,
    Deprecated,
}

// ──────────────────────────────────────────────────────────────
// Depositor types
// ──────────────────────────────────────────────────────────────

/// Per-user position in the stability pool.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DepositPosition {
    /// Stablecoin balances keyed by ledger principal, in native decimals.
    pub stablecoin_balances: BTreeMap<Principal, u64>,
    /// Claimable collateral gains keyed by collateral ledger principal.
    pub collateral_gains: BTreeMap<Principal, u64>,
    /// Collateral types this user has opted out of.
    pub opted_out_collateral: BTreeSet<Principal>,
    /// Chain collateral sentinels this user has explicitly opted into.
    /// Chain-native collateral is default-out; normal collateral remains
    /// default-in via `opted_out_collateral`.
    #[serde(default)]
    pub opted_in_chain_collateral: Option<BTreeSet<Principal>>,
    /// First deposit timestamp (nanos).
    pub deposit_timestamp: u64,
    /// Lifetime claimed gains per collateral type.
    pub total_claimed_gains: BTreeMap<Principal, u64>,
    /// Lifetime interest earned by this depositor (e8s, for display).
    /// `Option` is required for Candid backward-compatible stable memory upgrades.
    #[serde(default)]
    pub total_interest_earned_e8s: Option<u64>,
    /// Claimable native-chain collateral keyed by deterministic chain sentinel,
    /// in native base units (wei for CFX). `Option` is required for Candid
    /// backward-compatible stable memory upgrades.
    #[serde(default)]
    pub cfx_claims: Option<BTreeMap<Principal, u128>>,
    /// Payout destinations for native/off-IC collateral types keyed by synthetic
    /// collateral principal. XRP uses this as its opt-in marker: no address means
    /// the depositor does not absorb or earn from XRP liquidations.
    #[serde(default)]
    pub native_payout_addresses: Option<BTreeMap<Principal, String>>,
    /// Optional XRP Ledger destination tags keyed by native collateral principal.
    /// Stored separately from `native_payout_addresses` so the original address-
    /// only field remains wire-compatible for older clients.
    #[serde(default)]
    pub native_payout_destination_tags: Option<BTreeMap<Principal, u32>>,
    /// Pending native-XRP payout reminders keyed by backend XrpClaim id. These
    /// are UI retry/cleanup records only; backend claim custody remains
    /// authoritative.
    #[serde(default)]
    pub pending_native_xrp_payouts: Option<BTreeMap<u64, NativeXrpPendingPayout>>,
}

impl DepositPosition {
    pub fn new(timestamp: u64) -> Self {
        // Sunset collaterals (BOB, EXE, ...). Existing depositors retain their
        // current exposure until they opt out, while every new position is
        // default-out of each one.
        Self {
            stablecoin_balances: BTreeMap::new(),
            collateral_gains: BTreeMap::new(),
            opted_out_collateral: sunset_collaterals(),
            opted_in_chain_collateral: Some(BTreeSet::new()),
            deposit_timestamp: timestamp,
            total_claimed_gains: BTreeMap::new(),
            total_interest_earned_e8s: Some(0),
            cfx_claims: Some(BTreeMap::new()),
            native_payout_addresses: Some(BTreeMap::new()),
            native_payout_destination_tags: Some(BTreeMap::new()),
            pending_native_xrp_payouts: Some(BTreeMap::new()),
        }
    }

    /// Total stablecoin value in e8s (USD-equivalent).
    /// Converts each token to e8s using its decimal config.
    /// LP tokens are valued using their virtual price instead of 1:1 normalization.
    pub fn total_usd_value(
        &self,
        stablecoin_registry: &BTreeMap<Principal, StablecoinConfig>,
        virtual_prices: &BTreeMap<Principal, u128>,
    ) -> u64 {
        self.stablecoin_balances
            .iter()
            .map(|(ledger, &amount)| match stablecoin_registry.get(ledger) {
                Some(config) if config.is_lp_token.unwrap_or(false) => virtual_prices
                    .get(ledger)
                    .map(|&vp| lp_to_usd_e8s(amount, vp))
                    .unwrap_or(0),
                Some(config) => normalize_to_e8s(amount, config.decimals),
                None => 0,
            })
            .sum()
    }

    /// icUSD-only stablecoin value in e8s.
    /// Identifies the icUSD ledger by symbol from the registry. Returns 0 if
    /// no icUSD ledger is registered or the depositor holds no icUSD.
    /// icUSD is 8 decimals, so the raw balance is the e8s value directly.
    pub fn icusd_value(&self, stablecoin_registry: &BTreeMap<Principal, StablecoinConfig>) -> u64 {
        let icusd_ledger = stablecoin_registry
            .iter()
            .find(|(_, c)| c.symbol == "icUSD")
            .map(|(id, _)| *id);

        match icusd_ledger {
            Some(ledger) => self.stablecoin_balances.get(&ledger).copied().unwrap_or(0),
            None => 0,
        }
    }

    /// Whether this user is opted in for a given collateral type.
    pub fn is_opted_in(&self, collateral_type: &Principal) -> bool {
        !self.opted_out_collateral.contains(collateral_type)
    }

    /// Whether this user has explicitly opted in for a chain-native sentinel.
    pub fn is_opted_in_for_chain(&self, sentinel: &Principal) -> bool {
        self.opted_in_chain_collateral
            .as_ref()
            .map(|s| s.contains(sentinel))
            .unwrap_or(false)
    }

    /// Whether the position is entirely empty (no balances, no gains).
    pub fn is_empty(&self) -> bool {
        self.stablecoin_balances.values().all(|&v| v == 0)
            && self.collateral_gains.values().all(|&v| v == 0)
            && self
                .cfx_claims
                .as_ref()
                .map(|m| m.values().all(|&v| v == 0))
                .unwrap_or(true)
            && self
                .pending_native_xrp_payouts
                .as_ref()
                .map(|m| m.is_empty())
                .unwrap_or(true)
    }
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeXrpPendingPayout {
    pub claim_id: u64,
    pub collateral_type: Principal,
    pub vault_id: u64,
    pub drops: u64,
    pub payout_address: String,
    pub destination_tag: Option<u32>,
    pub created_at_ns: u64,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeXrpPayoutAllocation {
    pub claimant: Principal,
    pub payout_address: String,
    pub destination_tag: Option<u32>,
    pub drops: u64,
}

pub type XrpSpAbsorbPreflight = rumi_protocol_backend::XrpSpAbsorbPreflight;
pub type XrpSpPayoutAllocation = rumi_protocol_backend::XrpSpPayoutAllocation;
pub type XrpSpAbsorbRequest = rumi_protocol_backend::XrpSpAbsorbRequest;
pub type XrpSpPayoutClaim = rumi_protocol_backend::XrpSpPayoutClaim;
pub type XrpSpAbsorbResult = rumi_protocol_backend::XrpSpAbsorbResult;

#[derive(CandidType, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeXrpAbsorbIntentStatus {
    Prepared,
    Burned,
    BackendAccepted,
    LocalApplied,
    BackendRejected,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeXrpAbsorbIntent {
    pub vault_id: u64,
    pub collateral_type: Principal,
    pub icusd_ledger: Principal,
    pub icusd_minting_account: icrc_ledger_types::icrc1::account::Account,
    pub icusd_to_burn_e8s: u64,
    pub stables_consumed: BTreeMap<Principal, u64>,
    pub collateral_received_drops: u64,
    pub collateral_price_e8s: u64,
    pub allocations: Vec<XrpSpPayoutAllocation>,
    /// Membership used for stablecoin debits. Balances remain locked while an
    /// intent is pending; preferences may change only after this is frozen.
    /// Legacy intents are snapshotted before their first preference change.
    #[serde(default)]
    pub eligible_depositors: Option<Vec<Principal>>,
    pub burn_created_at_time_ns: u64,
    /// `None` on legacy snapshots means the ledger-call dispatch outcome is
    /// unknown and must remain held. New intents start at `Some(false)`.
    #[serde(default)]
    pub burn_attempted: Option<bool>,
    pub status: NativeXrpAbsorbIntentStatus,
    pub burn_proof: Option<rumi_protocol_backend::icrc3_proof::SpWritedownProof>,
    pub backend_result: Option<XrpSpAbsorbResult>,
    pub last_error: Option<String>,
    pub created_at_ns: u64,
    pub updated_at_ns: u64,
}

impl From<NativeXrpPayoutAllocation> for XrpSpPayoutAllocation {
    fn from(allocation: NativeXrpPayoutAllocation) -> Self {
        Self {
            claimant: allocation.claimant,
            payout_address: allocation.payout_address,
            destination_tag: allocation.destination_tag,
            drops: allocation.drops,
        }
    }
}

/// Convert a token amount from its native decimals to e8s (8 decimal places).
/// Uses saturating arithmetic to prevent overflow on large amounts.
pub fn normalize_to_e8s(amount: u64, decimals: u8) -> u64 {
    match decimals.cmp(&8) {
        std::cmp::Ordering::Equal => amount,
        std::cmp::Ordering::Less => amount.saturating_mul(10u64.pow((8 - decimals) as u32)),
        std::cmp::Ordering::Greater => amount / 10u64.pow((decimals - 8) as u32),
    }
}

/// Inverse of `normalize_to_e8s`: convert an e8s (8-decimal) amount back to a
/// token's native decimals. SP-101 uses this to express the backend's realized
/// icUSD-denominated debt (always e8s) in the drawn stable token's native units
/// (e.g. ckUSDT/ckUSDC at 6 decimals).
pub fn denormalize_from_e8s(amount_e8s: u64, decimals: u8) -> u64 {
    match decimals.cmp(&8) {
        std::cmp::Ordering::Equal => amount_e8s,
        std::cmp::Ordering::Less => amount_e8s / 10u64.pow((8 - decimals) as u32),
        std::cmp::Ordering::Greater => amount_e8s.saturating_mul(10u64.pow((decimals - 8) as u32)),
    }
}

/// Convert a 3USD (LP token) amount to its USD value in e8s using virtual price.
/// `virtual_price` is scaled by 1e18, LP token has 8 decimals.
/// Result: amount_e8s = lp_amount * virtual_price / 1e18
pub fn lp_to_usd_e8s(lp_amount: u64, virtual_price: u128) -> u64 {
    (lp_amount as u128 * virtual_price / 1_000_000_000_000_000_000u128) as u64
}

/// Convert a USD e8s amount to the equivalent 3USD LP token amount.
pub fn usd_e8s_to_lp(usd_e8s: u64, virtual_price: u128) -> u64 {
    if virtual_price == 0 {
        return 0;
    }
    (usd_e8s as u128 * 1_000_000_000_000_000_000u128 / virtual_price) as u64
}

/// Convert an e8s amount to a token's native decimals.
/// Uses saturating arithmetic to prevent overflow on large amounts.
pub fn normalize_from_e8s(amount_e8s: u64, decimals: u8) -> u64 {
    match decimals.cmp(&8) {
        std::cmp::Ordering::Equal => amount_e8s,
        std::cmp::Ordering::Less => amount_e8s / 10u64.pow((8 - decimals) as u32),
        std::cmp::Ordering::Greater => amount_e8s.saturating_mul(10u64.pow((decimals - 8) as u32)),
    }
}

// ──────────────────────────────────────────────────────────────
// Liquidation types
// ──────────────────────────────────────────────────────────────

/// Info pushed from backend to pool when vaults become liquidatable.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiquidatableVaultInfo {
    pub vault_id: u64,
    pub collateral_type: Principal,
    pub debt_amount: u64,       // icUSD e8s
    pub collateral_amount: u64, // native decimals
    /// Recommended partial liquidation amount (e8s). Sent by backend, 0 if unknown.
    #[serde(default)]
    pub recommended_liquidation_amount: u64,
    /// Collateral price in e8s (USD). Sent by backend, 0 if unknown.
    #[serde(default)]
    pub collateral_price_e8s: u64,
}

/// Result of a single liquidation attempt.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiquidationResult {
    pub vault_id: u64,
    pub stables_consumed: BTreeMap<Principal, u64>, // ledger -> amount consumed (native decimals)
    pub collateral_gained: u64,                     // native decimals of collateral received
    pub collateral_type: Principal,
    pub success: bool,
    pub error_message: Option<String>,
    /// False is an authoritative pre-dispatch refusal. None retains the
    /// historical backend one-shot acknowledgement for older routes.
    #[serde(default)]
    pub admitted: Option<bool>,
}

/// Mirror of the backend's `ChainLiquidatableVault` Candid record. Kept local
/// because the backend exports that type from its canister binary, not its lib.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainLiquidatableVaultInfo {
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

/// Mirror of the backend's `ChainStabilityPoolLiquidationResult`.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainSpAbsorbResult {
    pub success: bool,
    pub vault_id: u64,
    pub chain_id: rumi_protocol_backend::chains::config::ChainId,
    pub icusd_burned_e8s: u64,
    pub liquidated_debt_e8s: u128,
    pub collateral_received_native: u128,
    pub claim_id: u64,
    pub custody_address: String,
    pub block_index: u64,
    pub collateral_price_e8s: u64,
}

#[derive(CandidType, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChainSpAbsorbIntentStatus {
    Prepared,
    /// A burn may have been dispatched. Inspect `burn_proof` before treating
    /// this as a confirmed ledger burn; proofless Burned intents are held for
    /// reconciliation and are never dispatched again automatically.
    Burned,
    BackendAccepted,
    LocalApplied,
    BackendRejected,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainSpAbsorbCandidate {
    pub vault: ChainLiquidatableVaultInfo,
    pub icusd_to_burn_e8s: u64,
    pub pending_status: Option<ChainSpAbsorbIntentStatus>,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainSpAbsorbIntent {
    pub vault_id: u64,
    pub chain_id: rumi_protocol_backend::chains::config::ChainId,
    pub chain_sentinel: Principal,
    pub icusd_ledger: Principal,
    pub icusd_minting_account: icrc_ledger_types::icrc1::account::Account,
    pub icusd_to_burn_e8s: u64,
    pub stables_consumed: BTreeMap<Principal, u64>,
    pub burn_created_at_time_ns: u64,
    pub status: ChainSpAbsorbIntentStatus,
    pub burn_proof: Option<rumi_protocol_backend::icrc3_proof::SpWritedownProof>,
    /// Full ledger receipt retained when Nat cannot be represented by the
    /// backend's u64 proof index. `None` for intents created before this field.
    #[serde(default)]
    pub burn_receipt_nat: Option<Nat>,
    /// True only for Prepared rows restored from a pre-containment snapshot:
    /// the prior version may have dispatched a burn before losing its callback.
    #[serde(default)]
    pub legacy_ambiguous_burn: Option<bool>,
    pub backend_result: Option<ChainStabilityPoolLiquidationResult>,
    pub last_error: Option<String>,
    pub created_at_ns: u64,
    pub updated_at_ns: u64,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainSpAbsorbCompletion {
    pub vault_id: u64,
    pub result: ChainSpAbsorbResult,
    pub completed_at_ns: u64,
}

/// Exact protocol-minted compensation identity for one legacy ambiguous
/// chain burn. The row is persisted in the pool before the backend is allowed
/// to fund it. A positive compensation receipt quarantines the original burn
/// intent without asserting whether that earlier burn happened.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyChainBurnCompensation {
    pub vault_id: u64,
    pub original_intent: ChainSpAbsorbIntent,
    pub ledger: Principal,
    pub source: icrc_ledger_types::icrc1::account::Account,
    pub destination: icrc_ledger_types::icrc1::account::Account,
    pub amount_e8s: u64,
    pub memo: Vec<u8>,
    pub created_at_time_ns: u64,
    /// Index is set only after the exact direct ICRC-3 block is validated.
    pub compensation_block_index: Option<u64>,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyChainBurnCompensationPage {
    pub items: Vec<LegacyChainBurnCompensation>,
    pub next_cursor: Option<u64>,
}

pub const MAX_LEGACY_CHAIN_BURN_COMPENSATION_PAGE: u16 = 50;

/// Exact backend request tuple for a 3USD reserve absorb. The SP persists this
/// before dispatch so an inter-canister timeout retries with the same
/// idempotency key and arguments, even if the next liquidation scan changes.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreeUsdReserveAbsorbIntent {
    pub absorb_id: u64,
    pub vault_id: u64,
    pub debt_e8s: u64,
    pub amount: u64,
    pub ledger: Principal,
    /// Immutable settlement metadata captured before dispatch. Missing values
    /// in pre-migration stable state remain zero/anonymous and are never
    /// reconstructed from a later liquidatable-vault scan.
    #[serde(default)]
    pub collateral_type: Option<Principal>,
    /// Immutable collateral ledger snapshot; legacy rows without it remain held.
    #[serde(default)]
    pub collateral_ledger: Option<Principal>,
    #[serde(default)]
    pub collateral_price_e8s: Option<u64>,
}

pub const MAX_THREE_USD_ABSORB_INVENTORY_PAGE: u16 = 100;
pub const MAX_COMPLETED_THREE_USD_ABSORBS: usize = 10_000;

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThreeUsdAbsorbInventoryCursor {
    AfterPendingVaultId(u64),
    AfterCompletedAbsorbId(u64),
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThreeUsdAbsorbInventoryEntry {
    Pending(ThreeUsdReserveAbsorbIntent),
    CompletedAbsorbId(u64),
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreeUsdAbsorbInventoryPage {
    pub entries: Vec<ThreeUsdAbsorbInventoryEntry>,
    pub next_cursor: Option<ThreeUsdAbsorbInventoryCursor>,
    pub pending_count: u64,
    pub completed_id_count: u64,
    pub completed_id_retention_limit: u64,
    pub completed_rows_retain_ids_only: bool,
}

pub fn inventory_admin_authorized(caller: Principal, authorized_admins: &[Principal]) -> bool {
    caller != Principal::anonymous() && authorized_admins.contains(&caller)
}

#[cfg(test)]
mod inventory_auth_tests {
    use super::inventory_admin_authorized;
    use candid::Principal;

    #[test]
    fn inventory_auth_rejects_anonymous_and_unconfigured_callers() {
        let admin = Principal::from_slice(&[1]);
        assert!(inventory_admin_authorized(admin, &[admin]));
        assert!(!inventory_admin_authorized(Principal::anonymous(), &[admin]));
        assert!(!inventory_admin_authorized(Principal::from_slice(&[2]), &[admin]));
    }
}

pub const MIN_CHAIN_ABSORB_AUTO_INTERVAL_SECONDS: u64 = 60;
pub const DEFAULT_CHAIN_ABSORB_AUTO_INTERVAL_SECONDS: u64 = 300;
pub const DEFAULT_CHAIN_ABSORB_AUTO_MAX_SCAN_PER_CHAIN: u64 = 1;
pub const MAX_CHAIN_ABSORB_AUTO_SCAN_PER_CHAIN: u64 = 500;

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainAbsorbAutoConfig {
    pub enabled: bool,
    pub interval_seconds: u64,
    pub max_scan_per_chain: u64,
}

impl Default for ChainAbsorbAutoConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_seconds: DEFAULT_CHAIN_ABSORB_AUTO_INTERVAL_SECONDS,
            max_scan_per_chain: DEFAULT_CHAIN_ABSORB_AUTO_MAX_SCAN_PER_CHAIN,
        }
    }
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainAbsorbAutoTickRecord {
    pub started_at_ns: u64,
    pub completed_at_ns: u64,
    pub attempted_vault_id: Option<u64>,
    pub candidates_scanned: u64,
    pub absorbed: Option<ChainSpAbsorbResult>,
    pub error: Option<String>,
    pub skipped_reason: Option<String>,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainAbsorbAutoStatus {
    pub config: ChainAbsorbAutoConfig,
    pub tick_in_flight: bool,
    pub last_tick: Option<ChainAbsorbAutoTickRecord>,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainClaimSource {
    pub claim_id: u64,
    pub remaining_native: u128,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CfxClaimPayoutRecoveryKey {
    pub chain_sentinel: Principal,
    pub op_id: u64,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CfxClaimPayoutRecovery {
    pub chain_sentinel: Principal,
    pub op_id: u64,
    pub claim_id: u64,
    pub claimant: Principal,
    pub amount_wei: u128,
    pub reason: String,
    pub failed_at_ns: u64,
}

impl CfxClaimPayoutRecovery {
    pub fn key(&self) -> CfxClaimPayoutRecoveryKey {
        CfxClaimPayoutRecoveryKey {
            chain_sentinel: self.chain_sentinel,
            op_id: self.op_id,
        }
    }
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CfxClaimPayoutRecoveryRecord {
    pub key: CfxClaimPayoutRecoveryKey,
    pub claim_id: u64,
    pub claimant: Principal,
    pub amount_wei: u128,
    pub reason: String,
    pub failed_at_ns: u64,
    pub recovered_at_ns: u64,
}

/// Audit trail record for a completed liquidation.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolLiquidationRecord {
    pub vault_id: u64,
    pub timestamp: u64,
    pub stables_consumed: BTreeMap<Principal, u64>,
    pub collateral_gained: u64,
    pub collateral_type: Principal,
    pub depositors_count: u64,
    /// USD price of the collateral at liquidation time (e8s), for future ROI calculations.
    /// `Option` is required for Candid backward-compatible stable memory upgrades.
    #[serde(default)]
    pub collateral_price_e8s: Option<u64>,
}

/// Tokens the pool still owes a user after a failed `deposit_as_3usd` refund,
/// recoverable via `claim_pending_refund` instead of being silently stranded
/// (audit IC-S-001). Mirrors rumi_3pool's `ThreePoolPendingClaim` pattern.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRefund {
    pub id: u64,
    pub user: Principal,
    pub token_ledger: Principal,
    /// Gross amount still held by the pool (native decimals). The payout
    /// sends this minus the ledger transfer fee.
    pub amount: u64,
    pub reason: String,
    pub created_at: u64,
}

/// Exact ICRC-1 payout identity retained while a pending refund transfer is
/// unresolved. This state is separate from `PendingRefund` so the existing
/// public query record remains wire-compatible.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingOutboundPayout {
    pub gross_amount: u64,
    pub transfer_amount: u64,
    pub transfer_fee: u64,
    pub recipient: icrc_ledger_types::icrc1::account::Account,
    pub from_subaccount: Option<[u8; 32]>,
    pub transfer_memo: Vec<u8>,
    pub transfer_created_at_time_ns: u64,
    #[serde(default)]
    pub dispatch_in_flight: bool,
    #[serde(default)]
    pub ambiguous_seen: bool,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub dispatch_generation: u64,
    #[serde(default)]
    pub reconciliation_attempts: u64,
    #[serde(default)]
    pub last_reconciliation_at_ns: Option<u64>,
    #[serde(default)]
    pub candidate_block_index: Option<u64>,
    #[serde(default)]
    pub candidate_block_index_raw: Option<String>,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletedOutboundPayout {
    pub payout: PendingOutboundPayout,
    pub block_index: u64,
    pub completed_at_ns: u64,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletedOutboundPayoutStatus {
    pub ledger: Principal,
    pub gross_amount: u64,
    pub transfer_amount: u64,
    pub transfer_fee: u64,
    pub recipient: icrc_ledger_types::icrc1::account::Account,
    pub from_subaccount: Option<Vec<u8>>,
    pub transfer_memo: Vec<u8>,
    pub transfer_created_at_time_ns: u64,
    pub block_index: u64,
    pub completed_at_ns: u64,
}

/// Bounded caller-scoped page over the permanent collateral-claim journal.
/// `next_cursor` is exclusive and should be passed back as `after_timestamp`.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletedOutboundPayoutPage {
    pub items: Vec<CompletedOutboundPayoutStatus>,
    pub next_cursor: Option<u64>,
    pub has_more: bool,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingOutboundPayoutStatus {
    pub ledger: Principal,
    pub gross_amount: u64,
    pub transfer_amount: u64,
    pub transfer_fee: u64,
    pub recipient: icrc_ledger_types::icrc1::account::Account,
    pub from_subaccount: Option<Vec<u8>>,
    pub transfer_memo: Vec<u8>,
    pub transfer_created_at_time_ns: u64,
    pub dispatch_in_flight: bool,
    pub ambiguous_seen: bool,
    pub last_error: Option<String>,
    pub reconciliation_attempts: u64,
    pub last_reconciliation_at_ns: Option<u64>,
    pub candidate_block_index: Option<u64>,
    pub candidate_block_index_raw: Option<String>,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingRefundPayoutAttempt {
    pub refund_id: u64,
    pub token_ledger: Principal,
    pub from: icrc_ledger_types::icrc1::account::Account,
    pub to: icrc_ledger_types::icrc1::account::Account,
    /// Net amount sent to `to`; `fee` is charged separately by ICRC-1.
    pub amount: u64,
    pub fee: u64,
    pub memo: Vec<u8>,
    pub created_at_time_ns: u64,
    /// First global block index that could contain this transfer.
    pub history_start_index: u64,
    /// Set and persisted immediately before dispatching this tuple. A tuple
    /// that was never dispatched needs no history reconciliation; once set,
    /// every retry must refresh ICRC-3 history before creating a new tuple.
    #[serde(default)]
    pub dispatch_started: bool,
    /// Cursor and pinned tip for an upgrade-safe, bounded ICRC-3 scan.
    #[serde(default)]
    pub history_next_index: Option<u64>,
    #[serde(default)]
    pub history_tip: Option<u64>,
    /// A returned block index still requires exact ICRC-3 verification.
    #[serde(default)]
    pub expected_block_index: Option<u64>,
    #[serde(default)]
    pub last_error: Option<String>,
}

/// Public outcome for the caller-scoped, idempotent ICRC-2 deposit endpoint.
/// `Pending` is durable and requires the caller to retry the same sequence and
/// payload; it never authorizes a new sequence or a balance-delta inference.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DepositIntentResult {
    Completed {
        intent_seq: u64,
        token_ledger: Principal,
        amount: u64,
        block_index: u64,
    },
    NoEffect {
        intent_seq: u64,
        token_ledger: Principal,
        amount: u64,
        reason: String,
    },
    Pending {
        intent_seq: u64,
        token_ledger: Principal,
        amount: u64,
        phase: DepositIntentPhase,
        reason: Option<String>,
    },
}

#[derive(CandidType, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DepositIntentPhase {
    Prepared,
    Dispatching,
    Reconciling,
    ReceiptVerification,
}

/// Authoritative update response from `get_deposit_intent`. A missing retained
/// row is represented by `intent: None`; callers must consult the watermark and
/// must not infer a no-effect result from retention pruning.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DepositIntentStatus {
    pub high_watermark: u64,
    pub next_seq: Option<u64>,
    pub intent: Option<DepositIntentResult>,
    /// Current caller-wide unresolved intent, even when the requested seq is
    /// different. Lets another device discover which seq it must reconcile.
    pub active_intent: Option<DepositIntentResult>,
}

/// Immutable transfer identity plus bounded ICRC-3 reconciliation progress.
/// All fields needed to reconstruct the ICRC-2 call are persisted before the
/// first outbound ledger call.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DepositIntent {
    pub caller: Principal,
    pub intent_seq: u64,
    pub token_ledger: Principal,
    pub amount: u64,
    pub from: icrc_ledger_types::icrc1::account::Account,
    pub to: icrc_ledger_types::icrc1::account::Account,
    pub memo: Vec<u8>,
    pub created_at_time_ns: u64,
    /// First global ledger block that could contain this transfer.
    #[serde(default)]
    pub history_start_index: Option<u64>,
    /// Durable cursor and pinned log tip for bounded recovery scans.
    #[serde(default)]
    pub history_next_index: Option<u64>,
    #[serde(default)]
    pub history_tip: Option<u64>,
    /// A returned ledger index still requires exact ICRC-3 verification.
    #[serde(default)]
    pub expected_block_index: Option<u64>,
    #[serde(default)]
    pub dispatch_started: bool,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletedDepositIntent {
    pub caller: Principal,
    pub intent_seq: u64,
    pub token_ledger: Principal,
    pub amount: u64,
    pub result: DepositIntentResult,
}

/// A durable, batched forward of interest that could not be allocated because
/// no icUSD depositor was eligible for its source collateral.  The transfer
/// timestamp and memo are persisted before the first ledger call so a retry
/// resolves as ICRC-003 `Duplicate` instead of sending treasury twice.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnallocatedInterestForwardBatch {
    pub id: u64,
    /// Backend icUSD mint blocks included in this transfer.  These are the
    /// idempotency receipts supplied by the backend's v2 notification.
    pub source_mint_blocks: Vec<u64>,
    pub token_ledger: Principal,
    /// None is a durable pre-configuration receipt during the rolling
    /// upgrade; it is assigned only by an SP admin before any transfer starts.
    pub treasury: Option<Principal>,
    pub gross_amount: u64,
    pub fee: Option<u64>,
    pub transfer_created_at_ns: Option<u64>,
    pub transfer_block_index: Option<u64>,
    pub treasury_recorded: bool,
    pub created_at_ns: u64,
    pub last_error: Option<String>,
}

// ──────────────────────────────────────────────────────────────
// Init / Config / API types
// ──────────────────────────────────────────────────────────────

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StabilityPoolInitArgs {
    pub protocol_canister_id: Principal,
    pub authorized_admins: Vec<Principal>,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolConfiguration {
    pub min_deposit_e8s: u64,
    pub max_liquidations_per_batch: u64,
    pub emergency_pause: bool,
    pub authorized_admins: Vec<Principal>,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StabilityPoolStatus {
    pub total_deposits_e8s: u64,
    pub total_depositors: u64,
    pub total_liquidations_executed: u64,
    pub stablecoin_balances: BTreeMap<Principal, u64>,
    pub collateral_gains: BTreeMap<Principal, u64>,
    pub stablecoin_registry: Vec<StablecoinConfig>,
    pub collateral_registry: Vec<CollateralInfo>,
    pub emergency_paused: bool,
    pub total_interest_received_e8s: u64,
    /// Per-collateral eligible icUSD (e8s): for each collateral type, the total
    /// icUSD deposited by users who are opted in to that collateral.
    /// Used by the frontend to compute per-collateral APR.
    pub eligible_icusd_per_collateral: Vec<(Principal, u64)>,
    /// Per-collateral total USD-equivalent capacity (e8s), across every
    /// accepted stablecoin held by depositors opted in to that collateral.
    /// This is intentionally separate from the icUSD-only APY denominator.
    /// Optional so a frontend deployed before this canister upgrade can still
    /// decode an older response.
    pub eligible_usd_per_collateral: Option<Vec<(Principal, u64)>>,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserStabilityPosition {
    pub stablecoin_balances: BTreeMap<Principal, u64>,
    pub collateral_gains: BTreeMap<Principal, u64>,
    pub cfx_claims: Option<BTreeMap<Principal, u128>>,
    pub opted_out_collateral: Vec<Principal>,
    /// Exact collateral types for which this position currently earns borrower
    /// interest. This includes native/chain default-out rules that cannot be
    /// reconstructed from `opted_out_collateral` alone.
    /// Optional for canister/frontend rollout compatibility.
    pub eligible_interest_collateral: Option<Vec<Principal>>,
    /// `Option` (candid `opt`) so a frontend built with this declaration can
    /// still decode a `get_user_position` response from an older SP canister
    /// that predates native collateral (the field simply decodes to `None`).
    /// A required field here silently breaks position decoding whenever the
    /// frontend is deployed ahead of the canister.
    pub native_payout_addresses: Option<BTreeMap<Principal, String>>,
    pub native_payout_destination_tags: Option<BTreeMap<Principal, u32>>,
    pub deposit_timestamp: u64,
    pub total_claimed_gains: BTreeMap<Principal, u64>,
    pub total_usd_value_e8s: u64,
    pub total_interest_earned_e8s: u64,
}

// ──────────────────────────────────────────────────────────────
// Error types
// ──────────────────────────────────────────────────────────────

#[derive(CandidType, Debug, Clone, Deserialize)]
pub enum StabilityPoolError {
    InsufficientBalance {
        token: Principal,
        required: u64,
        available: u64,
    },
    AmountTooLow {
        minimum_e8s: u64,
    },
    NoPositionFound,
    InsufficientPoolBalance,
    Unauthorized,
    TokenNotAccepted {
        ledger: Principal,
    },
    TokenNotActive {
        ledger: Principal,
    },
    CollateralNotFound {
        ledger: Principal,
    },
    LedgerTransferFailed {
        reason: String,
    },
    InterCanisterCallFailed {
        target: String,
        method: String,
    },
    LiquidationFailed {
        vault_id: u64,
        reason: String,
    },
    EmergencyPaused,
    SystemBusy,
    AlreadyOptedOut {
        collateral: Principal,
    },
    AlreadyOptedIn {
        collateral: Principal,
    },
    PayoutAddressRequired {
        collateral: Principal,
    },
    InvalidPayoutAddress {
        reason: String,
    },
    XrpClaimStillOutstanding {
        claim_id: u64,
    },
    XrpClaimStatusCheckFailed {
        reason: String,
    },
    RefundClaimNotFound,
}

/// Errors returned only by the durable deposit-intent endpoint. Keeping these
/// separate preserves the wire shape of `StabilityPoolError`, which is shared
/// by the Stability Pool's existing public methods.
#[derive(CandidType, Debug, Clone, Deserialize)]
pub enum DepositIntentError {
    InsufficientBalance {
        token: Principal,
        required: u64,
        available: u64,
    },
    AmountTooLow {
        minimum_e8s: u64,
    },
    NoPositionFound,
    InsufficientPoolBalance,
    Unauthorized,
    TokenNotAccepted {
        ledger: Principal,
    },
    TokenNotActive {
        ledger: Principal,
    },
    CollateralNotFound {
        ledger: Principal,
    },
    LedgerTransferFailed {
        reason: String,
    },
    InterCanisterCallFailed {
        target: String,
        method: String,
    },
    LiquidationFailed {
        vault_id: u64,
        reason: String,
    },
    EmergencyPaused,
    SystemBusy,
    DepositIntentSequenceMismatch {
        expected_seq: u64,
    },
    DepositIntentSequenceExhausted,
    DepositIntentPayloadMismatch,
    DepositIntentCapacityReached,
    DepositIntentUnresolved {
        active_seq: u64,
    },
    AlreadyOptedOut {
        collateral: Principal,
    },
    AlreadyOptedIn {
        collateral: Principal,
    },
    PayoutAddressRequired {
        collateral: Principal,
    },
    InvalidPayoutAddress {
        reason: String,
    },
    XrpClaimStillOutstanding {
        claim_id: u64,
    },
    XrpClaimStatusCheckFailed {
        reason: String,
    },
    RefundClaimNotFound,
}

impl From<StabilityPoolError> for DepositIntentError {
    fn from(error: StabilityPoolError) -> Self {
        match error {
            StabilityPoolError::InsufficientBalance { token, required, available } => {
                Self::InsufficientBalance { token, required, available }
            }
            StabilityPoolError::AmountTooLow { minimum_e8s } => Self::AmountTooLow { minimum_e8s },
            StabilityPoolError::NoPositionFound => Self::NoPositionFound,
            StabilityPoolError::InsufficientPoolBalance => Self::InsufficientPoolBalance,
            StabilityPoolError::Unauthorized => Self::Unauthorized,
            StabilityPoolError::TokenNotAccepted { ledger } => Self::TokenNotAccepted { ledger },
            StabilityPoolError::TokenNotActive { ledger } => Self::TokenNotActive { ledger },
            StabilityPoolError::CollateralNotFound { ledger } => Self::CollateralNotFound { ledger },
            StabilityPoolError::LedgerTransferFailed { reason } => Self::LedgerTransferFailed { reason },
            StabilityPoolError::InterCanisterCallFailed { target, method } => {
                Self::InterCanisterCallFailed { target, method }
            }
            StabilityPoolError::LiquidationFailed { vault_id, reason } => {
                Self::LiquidationFailed { vault_id, reason }
            }
            StabilityPoolError::EmergencyPaused => Self::EmergencyPaused,
            StabilityPoolError::SystemBusy => Self::SystemBusy,
            StabilityPoolError::AlreadyOptedOut { collateral } => Self::AlreadyOptedOut { collateral },
            StabilityPoolError::AlreadyOptedIn { collateral } => Self::AlreadyOptedIn { collateral },
            StabilityPoolError::PayoutAddressRequired { collateral } => Self::PayoutAddressRequired { collateral },
            StabilityPoolError::InvalidPayoutAddress { reason } => Self::InvalidPayoutAddress { reason },
            StabilityPoolError::XrpClaimStillOutstanding { claim_id } => Self::XrpClaimStillOutstanding { claim_id },
            StabilityPoolError::XrpClaimStatusCheckFailed { reason } => Self::XrpClaimStatusCheckFailed { reason },
            StabilityPoolError::RefundClaimNotFound => Self::RefundClaimNotFound,
        }
    }
}

// ──────────────────────────────────────────────────────────────
// ICRC-21: Canister Call Consent Messages
// ──────────────────────────────────────────────────────────────

#[derive(CandidType, Deserialize, Clone, Debug)]
pub struct Icrc21ConsentMessageRequest {
    pub method: String,
    pub arg: Vec<u8>,
    pub user_preferences: Icrc21ConsentMessageSpec,
}

/// Per the ICRC-21 spec, `user_preferences` is a `consent_message_spec`
/// containing nested metadata + an optional device_spec.
#[derive(CandidType, Deserialize, Clone, Debug)]
pub struct Icrc21ConsentMessageSpec {
    pub metadata: Icrc21ConsentMessageMetadata,
    pub device_spec: Option<Icrc21DeviceSpec>,
}

#[derive(CandidType, Deserialize, Clone, Debug)]
pub enum Icrc21DeviceSpec {
    GenericDisplay,
    LineDisplay {
        characters_per_line: u16,
        lines_per_page: u16,
    },
}

#[derive(CandidType, Deserialize, Clone, Debug)]
pub struct Icrc21ConsentMessageMetadata {
    pub language: String,
    pub utc_offset_minutes: Option<i16>,
}

#[derive(CandidType, Serialize, Clone, Debug)]
pub enum Icrc21ConsentMessageResponse {
    #[serde(rename = "Ok")]
    Ok(Icrc21ConsentInfo),
    #[serde(rename = "Err")]
    Err(Icrc21Error),
}

#[derive(CandidType, Serialize, Clone, Debug)]
pub struct Icrc21ConsentInfo {
    pub consent_message: Icrc21ConsentMessage,
    pub metadata: Icrc21ConsentMessageResponseMetadata,
}

#[derive(CandidType, Serialize, Clone, Debug)]
pub struct Icrc21ConsentMessageResponseMetadata {
    pub language: String,
    pub utc_offset_minutes: Option<i16>,
}

#[derive(CandidType, Serialize, Clone, Debug)]
pub enum Icrc21ConsentMessage {
    GenericDisplayMessage(String),
    LineDisplayMessage { pages: Vec<Icrc21LineDisplayPage> },
}

#[derive(CandidType, Serialize, Clone, Debug)]
pub struct Icrc21LineDisplayPage {
    pub lines: Vec<Icrc21LineDisplayLine>,
}

#[derive(CandidType, Serialize, Clone, Debug)]
pub struct Icrc21LineDisplayLine {
    pub line: String,
}

#[derive(CandidType, Serialize, Clone, Debug)]
pub enum Icrc21Error {
    UnsupportedCanisterCall(Icrc21ErrorInfo),
    ConsentMessageUnavailable(Icrc21ErrorInfo),
    GenericError {
        error_code: Nat,
        description: String,
    },
}

#[derive(CandidType, Serialize, Clone, Debug)]
pub struct Icrc21ErrorInfo {
    pub description: String,
}

// ──────────────────────────────────────────────────────────────
// ICRC-10: Supported Standards
// ──────────────────────────────────────────────────────────────

#[derive(CandidType, Serialize, Clone, Debug)]
pub struct Icrc10SupportedStandard {
    pub name: String,
    pub url: String,
}

// ──────────────────────────────────────────────────────────────
// 3Pool Interop Types (for virtual price queries and deposits)
// ──────────────────────────────────────────────────────────────

/// Minimal subset of the 3pool's PoolStatus for virtual price queries.
/// Fields we don't need are omitted — Candid deserialization skips unknown fields.
#[derive(CandidType, Clone, Debug, Deserialize)]
pub struct ThreePoolStatus {
    pub virtual_price: u128,
    pub tokens: Vec<ThreePoolTokenInfo>,
}

#[derive(CandidType, Clone, Debug, Deserialize)]
pub struct ThreePoolTokenInfo {
    pub ledger_id: Principal,
    pub symbol: String,
    pub decimals: u8,
}

/// Remote 3pool error (for deserialization only).
#[derive(CandidType, Clone, Debug, Deserialize)]
pub enum ThreePoolErrorRemote {
    InsufficientOutput {
        expected_min: u128,
        actual: u128,
    },
    InsufficientLiquidity,
    InvalidCoinIndex,
    ZeroAmount,
    PoolEmpty,
    SlippageExceeded,
    TransferFailed {
        token: String,
        reason: String,
    },
    Unauthorized,
    MathOverflow,
    InvariantNotConverged,
    PoolPaused,
    NotAuthorizedBurnCaller,
    BurnSlippageExceeded {
        max_bps: u16,
        actual_bps: u16,
    },
    InsufficientPoolBalance {
        token: String,
        required: u128,
        available: u128,
    },
    InsufficientLpBalance {
        required: u128,
        available: u128,
    },
    BurnFailed {
        token: String,
        reason: String,
    },
    /// Audit fence B-01 (Wave 14a): rumi_3pool returns this when another
    /// concurrent operation holds the pool lock. The SP `add_liquidity`
    /// path will refund the user and surface a transient call failure.
    PoolLocked,
}

// ──────────────────────────────────────────────────────────────
// Pool Events (audit trail for deposits, withdrawals, claims, interest)
// ──────────────────────────────────────────────────────────────

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct PoolEvent {
    pub id: u64,
    pub timestamp: u64,
    pub caller: Principal,
    pub event_type: PoolEventType,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub enum PoolEventType {
    Deposit {
        token_ledger: Principal,
        amount: u64,
    },
    Withdraw {
        token_ledger: Principal,
        amount: u64,
    },
    ClaimCollateral {
        collateral_ledger: Principal,
        amount: u64,
    },
    DepositAs3USD {
        token_ledger: Principal,
        amount_in: u64,
        lp_minted: u64,
    },
    InterestReceived {
        token_ledger: Principal,
        amount: u64,
    },
    // ─── Collateral Opt-in/Opt-out ───
    OptOutCollateral {
        collateral_type: Principal,
    },
    OptInCollateral {
        collateral_type: Principal,
    },
    // ─── Liquidation Events ───
    LiquidationNotification {
        vault_count: u64,
    },
    LiquidationExecuted {
        vault_id: u64,
        stables_consumed_e8s: u64,
        collateral_gained: u64,
        collateral_type: Principal,
        success: bool,
    },
    // ─── Admin: Registry ───
    StablecoinRegistered {
        ledger: Principal,
        symbol: String,
    },
    CollateralRegistered {
        ledger: Principal,
        symbol: String,
    },
    // ─── Admin: Configuration ───
    ConfigurationUpdated,
    EmergencyPauseActivated,
    OperationsResumed,
    // ─── Admin: Balance Corrections ───
    BalanceCorrected {
        user: Principal,
        token_ledger: Principal,
        new_amount: u64,
    },
    CollateralGainCorrected {
        user: Principal,
        collateral_ledger: Principal,
        new_amount: u64,
    },
}

/// Arguments for the 3pool's authorized redeem-and-burn operation.
#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct AuthorizedRedeemAndBurnArgs {
    pub token_ledger: Principal,
    pub token_amount: u128,
    pub lp_amount: u128,
    pub max_slippage_bps: u16,
}

/// Result of a successful 3pool redeem-and-burn operation.
#[derive(CandidType, Clone, Debug, Deserialize)]
pub struct RedeemAndBurnResult {
    pub token_amount_burned: u128,
    pub lp_amount_burned: u128,
    pub burn_block_index: u64,
}

#[cfg(test)]
mod icusd_value_tests {
    use super::*;
    use candid::Principal;
    use std::collections::BTreeMap;

    fn config(
        ledger: Principal,
        symbol: &str,
        decimals: u8,
        priority: u8,
        is_lp: bool,
    ) -> StablecoinConfig {
        StablecoinConfig {
            ledger_id: ledger,
            symbol: symbol.to_string(),
            decimals,
            priority,
            is_active: true,
            transfer_fee: None,
            is_lp_token: if is_lp { Some(true) } else { None },
            underlying_pool: None,
        }
    }

    #[test]
    fn icusd_value_returns_only_icusd_balance() {
        let icusd = Principal::from_text("t6bor-paaaa-aaaap-qrd5q-cai").unwrap();
        let ckusdc = Principal::from_text("xevnm-gaaaa-aaaar-qafnq-cai").unwrap();
        let three_usd = Principal::from_text("fohh4-yyaaa-aaaap-qtkpa-cai").unwrap();

        let mut registry = BTreeMap::new();
        registry.insert(icusd, config(icusd, "icUSD", 8, 1, false));
        registry.insert(ckusdc, config(ckusdc, "ckUSDC", 6, 1, false));
        registry.insert(three_usd, config(three_usd, "3USD", 8, 1, true));

        let mut pos = DepositPosition::new(0);
        pos.stablecoin_balances.insert(icusd, 100_00_000_000); // 100 icUSD (e8s)
        pos.stablecoin_balances.insert(ckusdc, 200_000_000); // 200 ckUSDC (e6s)
        pos.stablecoin_balances.insert(three_usd, 50_00_000_000); // 50 3USD (e8s)

        let v = pos.icusd_value(&registry);
        assert_eq!(
            v, 100_00_000_000,
            "should return only the icUSD balance in e8s"
        );
    }

    #[test]
    fn new_depositor_is_opted_out_of_sunset_bob_liquidations() {
        let bob = bob_collateral();
        let position = DepositPosition::new(0);

        assert!(position.opted_out_collateral.contains(&bob));
        assert!(!position.is_opted_in(&bob));
    }

    #[test]
    fn new_depositor_is_opted_out_of_sunset_exe_liquidations() {
        let exe = exe_collateral();
        let position = DepositPosition::new(0);

        assert!(position.opted_out_collateral.contains(&exe));
        assert!(!position.is_opted_in(&exe));
    }

    #[test]
    fn new_depositor_is_opted_out_of_sunset_ckdoge_liquidations() {
        let ckdoge = ckdoge_collateral();
        let position = DepositPosition::new(0);

        assert!(position.opted_out_collateral.contains(&ckdoge));
        assert!(!position.is_opted_in(&ckdoge));
    }

    #[test]
    fn icusd_value_zero_when_no_icusd_balance() {
        let icusd = Principal::from_text("t6bor-paaaa-aaaap-qrd5q-cai").unwrap();
        let ckusdc = Principal::from_text("xevnm-gaaaa-aaaar-qafnq-cai").unwrap();

        let mut registry = BTreeMap::new();
        registry.insert(icusd, config(icusd, "icUSD", 8, 1, false));
        registry.insert(ckusdc, config(ckusdc, "ckUSDC", 6, 1, false));

        let mut pos = DepositPosition::new(0);
        pos.stablecoin_balances.insert(ckusdc, 500_000_000);

        assert_eq!(pos.icusd_value(&registry), 0);
    }

    #[test]
    fn icusd_value_zero_when_registry_has_no_icusd() {
        let icusd = Principal::from_text("t6bor-paaaa-aaaap-qrd5q-cai").unwrap();
        let registry: BTreeMap<Principal, StablecoinConfig> = BTreeMap::new();

        let mut pos = DepositPosition::new(0);
        pos.stablecoin_balances.insert(icusd, 100_00_000_000);

        assert_eq!(
            pos.icusd_value(&registry),
            0,
            "registry without icUSD config means we can't identify which ledger is icUSD"
        );
    }
}

#[cfg(test)]
mod three_pool_error_compatibility_tests {
    use super::ThreePoolErrorRemote;

    #[test]
    fn still_decodes_successful_three_pool_mint() {
        let bytes = candid::encode_one::<Result<u128, ThreePoolErrorRemote>>(Ok(123_456)).unwrap();
        let decoded: Result<u128, ThreePoolErrorRemote> = candid::decode_one(&bytes).unwrap();
        assert!(matches!(decoded, Ok(123_456)));
    }
}
