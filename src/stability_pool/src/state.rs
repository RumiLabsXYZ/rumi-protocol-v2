use candid::{CandidType, Decode, Nat, Principal};
use ic_canister_log::log;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use crate::logs::INFO;
use crate::types::*;

pub const ICUSD_TRANSFER_FEE_E8S: u64 = 100_000;
pub const CK_STABLE_TRANSFER_FEE_E6: u64 = 10_000;
pub const THREE_USD_TRANSFER_FEE: u64 = 0;

/// Permanent source-mint receipt capacity. Receipts are never pruned; at
/// capacity new notifications fail closed and remain pending at the backend.
/// This is a monitored operating limit, not an unreachable bound: at one
/// accepted source every five minutes it represents about 9.5 years, and
/// multiple routes consume capacity faster.
pub const MAX_INTEREST_MINT_RECEIPTS: usize = 1_000_000;
pub const INTEREST_MINT_RECEIPT_WARNING_THRESHOLD: usize = MAX_INTEREST_MINT_RECEIPTS * 80 / 100;
/// Retained as a legacy compatibility cache; old Wasm does not preserve the
/// new permanent replay semantics, so rollout is forward-only after V2 receipts.
pub const MAX_PROCESSED_INTEREST_MINT_BLOCKS: usize = 10_000;
/// Maximum lifetime source receipts retained for unallocated-interest forwards.
/// At capacity, new receipts remain pending at the backend for reconciliation.
pub const MAX_UNALLOCATED_INTEREST_MINT_RECEIPTS: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterestMintReceiptStatus {
    New,
    Duplicate,
    PendingForward(u64),
    LegacyUnknown,
    PayloadConflict,
    CapacityReached,
    OutsideReplayWindow,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterestMintReceiptPayload {
    pub token_ledger: Principal,
    pub amount: u64,
    pub collateral_type: Option<Principal>,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InterestMintReceiptDisposition {
    Distributed,
    ForwardPending(u64),
    Forwarded(u64),
    LegacyUnknown,
    LegacyUnknownForward(u64),
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterestMintReceipt {
    pub payload: Option<InterestMintReceiptPayload>,
    pub disposition: InterestMintReceiptDisposition,
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyInterestMintReceiptFloor {
    pub through: Option<u64>,
}

/// Upgrade-safe progress for proving an archived ICRC-2 deposit receipt.
/// The caller key is kept in `deposit_intent_archive_proofs`; all other fields
/// bind the cursor to one immutable intent and one candidate block.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DepositIntentArchiveProofProgress {
    pub token_ledger: Principal,
    pub intent_seq: u64,
    pub transfer_digest: [u8; 32],
    /// Receipt proves one exact candidate; HistorySegment authenticates a
    /// contiguous archive prefix during no-index history reconciliation.
    pub history_segment: bool,
    pub segment_start_index: u64,
    pub pinned_history_tip: Option<u64>,
    pub exact_match: Option<(u64, [u8; 32])>,
    pub possible_mismatch: bool,
    pub multiple_exact_matches: bool,
    pub latest_verified_block_index: u64,
    pub next_block_index: u64,
    pub prior_block_hash: [u8; 32],
}

#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterestMintReceiptCapacity {
    pub retained: Option<u64>,
    pub legacy_unknown: Option<u64>,
    pub capacity: u64,
    pub warning_threshold: u64,
    pub warning: bool,
    pub accepts_new: bool,
    pub admission_blocked_reason: Option<String>,
    pub legacy_floor: Option<u64>,
}

pub fn known_stablecoin_transfer_fee(symbol: &str, decimals: u8) -> Option<u64> {
    match (symbol, decimals) {
        ("icUSD", 8) => Some(ICUSD_TRANSFER_FEE_E8S),
        ("ckUSDT" | "ckUSDC", 6) => Some(CK_STABLE_TRANSFER_FEE_E6),
        ("3USD", _) => Some(THREE_USD_TRANSFER_FEE),
        _ => None,
    }
}

fn normalize_known_stablecoin_transfer_fee(config: &mut StablecoinConfig) -> bool {
    let Some(known_fee) = known_stablecoin_transfer_fee(&config.symbol, config.decimals) else {
        return false;
    };
    let corrected_fee = config.transfer_fee.unwrap_or(0).max(known_fee);
    if config.transfer_fee == Some(corrected_fee) {
        return false;
    }
    config.transfer_fee = Some(corrected_fee);
    true
}

/// Maximum number of liquidation records retained in memory.
/// Older entries are dropped when this limit is exceeded.
const MAX_LIQUIDATION_HISTORY: usize = 1_000;

/// Deterministic Principal key for chain-native collateral. This is a metadata
/// key, never an ICRC ledger canister. Must match the backend discovery helper.
pub fn chain_collateral_sentinel(chain_id: u32) -> Principal {
    let mut bytes = [0u8; 29];
    let prefix = b"rumi-chain-collateral";
    bytes[..prefix.len()].copy_from_slice(prefix);
    bytes[24..28].copy_from_slice(&chain_id.to_le_bytes());
    bytes[28] = 0x7f;
    Principal::from_slice(&bytes)
}

/// Fully validated, allocation-bounded plan for one generic chain absorb.
/// Planning is read-only; commit performs no fallible arithmetic or lookup.
#[derive(Clone, Debug)]
pub(crate) struct ChainLiquidationGainsPlan {
    vault_id: u64,
    chain_sentinel: Principal,
    debits: BTreeMap<Principal, BTreeMap<Principal, u64>>,
    aggregate_after: BTreeMap<Principal, u64>,
    claim_credits: BTreeMap<Principal, u128>,
    collateral_native: u128,
    next_liquidations_executed: u64,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct StabilityPoolState {
    // Depositor positions
    pub deposits: BTreeMap<Principal, DepositPosition>,

    // Aggregate stablecoin balances per token
    pub total_stablecoin_balances: BTreeMap<Principal, u64>,

    // Registries
    pub stablecoin_registry: BTreeMap<Principal, StablecoinConfig>,
    pub collateral_registry: BTreeMap<Principal, CollateralInfo>,
    /// Deterministic chain-native collateral sentinel principals. `Option` keeps
    /// Candid stable memory upgrade-compatible when decoding old snapshots.
    #[serde(default)]
    pub chain_collateral_sentinels: Option<BTreeSet<Principal>>,
    /// Backend chain-liquidity claims available to pay SP depositor CFX claims,
    /// keyed by chain sentinel. `Option` keeps Candid stable memory upgrades safe.
    #[serde(default)]
    pub chain_claim_sources: Option<BTreeMap<Principal, Vec<ChainClaimSource>>>,
    /// Retry journal for chain-vault SP absorbs that may have burned icUSD but
    /// not yet finalized local depositor accounting.
    #[serde(default)]
    pub pending_chain_absorbs: Option<BTreeMap<u64, ChainSpAbsorbIntent>>,
    /// Protocol-funded compensation attempts for legacy ambiguous chain burns.
    /// Each exact mint identity is admitted before the backend can dispatch it.
    #[serde(default)]
    pub pending_legacy_chain_burn_compensations:
        Option<BTreeMap<u64, LegacyChainBurnCompensation>>,
    /// Original ambiguous intents retained after exact compensation. These
    /// rows do not represent backend debt settlement or prove the old burn's
    /// outcome, and are excluded from active pool-operation guards.
    #[serde(default)]
    pub quarantined_legacy_chain_burns: Option<BTreeMap<u64, LegacyChainBurnCompensation>>,
    /// Local idempotency record for completed chain-vault SP absorbs.
    #[serde(default)]
    pub completed_chain_absorbs: Option<BTreeMap<u64, ChainSpAbsorbCompletion>>,
    /// Retry journal for native-XRP SP absorbs that may have burned icUSD but
    /// not yet finalized local depositor payout reminders.
    #[serde(default)]
    pub pending_native_xrp_absorbs: Option<BTreeMap<u64, NativeXrpAbsorbIntent>>,
    /// Disabled-by-default automatic chain absorb scheduler configuration.
    #[serde(default)]
    pub chain_absorb_auto_config: Option<ChainAbsorbAutoConfig>,
    /// Latest automatic chain absorb tick, retained as bounded operator status.
    #[serde(default)]
    pub chain_absorb_auto_last_tick: Option<ChainAbsorbAutoTickRecord>,
    /// Durable idempotency journal for backend-confirmed failed CFX claim payout
    /// recovery. Without this, retrying the backend callback would double-credit
    /// both the depositor claim and the backend claim source.
    #[serde(default)]
    pub completed_cfx_claim_payout_recoveries:
        Option<BTreeMap<CfxClaimPayoutRecoveryKey, CfxClaimPayoutRecoveryRecord>>,
    /// Compact idempotency watermark for recovery records evicted from
    /// `completed_cfx_claim_payout_recoveries`. A replay with an op_id at or
    /// below the per-sentinel floor is treated as already recovered.
    #[serde(default)]
    pub completed_cfx_claim_payout_recovery_floor: Option<BTreeMap<Principal, u64>>,

    // Canister references
    pub protocol_canister_id: Principal,

    // Admin / operational
    pub configuration: PoolConfiguration,
    pub liquidation_history: Vec<PoolLiquidationRecord>,
    /// Legacy heap-style liquidation markers restored from a predecessor
    /// snapshot. New code no longer writes this set: the pool-wide RAII guard
    /// owns runtime exclusion, while the durable per-rail journals own retry.
    /// `post_upgrade` consumes every restored entry exactly once.
    pub in_flight_liquidations: BTreeSet<u64>,
    /// Restored liquidation markers that could not be matched to a durable
    /// ordinary, 3USD, native-XRP, or chain absorb journal. Their external
    /// effect is unknown, so the affected vault remains fail-closed until an
    /// authorized operator reconciles the books and explicitly releases it.
    #[serde(default)]
    pub legacy_ambiguous_liquidation_vaults: Option<BTreeSet<u64>>,
    /// Durable identity for 3USD reserve absorbs. The row is written before
    /// the backend call so an ambiguous reply retries the same backend request.
    #[serde(default)]
    pub pending_three_usd_absorbs: Option<BTreeMap<u64, ThreeUsdReserveAbsorbIntent>>,
    #[serde(default)]
    pub next_three_usd_absorb_id: Option<u64>,
    /// Durable round-robin cursor for bounded terminal-intent recovery.
    #[serde(default)]
    pub three_usd_absorb_recovery_cursor: Option<u64>,
    #[serde(default)]
    pub completed_three_usd_absorbs: Option<BTreeSet<u64>>,
    /// Durable request-ID journal for ordinary icUSD/ckUSDC/ckUSDT
    /// liquidations. The row is admitted before backend preparation or any
    /// approval await and retains every immutable tuple needed for retry.
    #[serde(default)]
    pub pending_ordinary_liquidations:
        Option<BTreeMap<[u8; 32], crate::ordinary_liquidation::OrdinaryLiquidationIntent>>,
    /// Completion tombstones prevent a late callback or upgrade recovery from
    /// debiting or crediting the same ordinary request twice.
    #[serde(default)]
    pub completed_ordinary_liquidations:
        Option<BTreeMap<[u8; 32], crate::ordinary_liquidation::OrdinaryLiquidationTombstone>>,
    #[serde(default)]
    pub next_ordinary_liquidation_nonce: Option<u64>,
    #[serde(default)]
    pub ordinary_liquidation_vault_index: Option<BTreeMap<u64, [u8; 32]>>,
    #[serde(default)]
    pub ordinary_liquidation_recovery_cursor: Option<[u8; 32]>,
    pub total_liquidations_executed: u64,
    pub pool_creation_timestamp: u64,
    /// Lifetime interest revenue received from backend (e8s).
    /// `Option` is required for Candid backward-compatible stable memory upgrades.
    #[serde(default)]
    pub total_interest_received_e8s: Option<u64>,
    /// DEPRECATED: Circuit breaker was removed — liquidations now skip failed tokens without
    /// suspending them. Field retained for upgrade compatibility (serde default).
    #[serde(default)]
    pub token_consecutive_failures: Option<BTreeMap<Principal, u32>>,
    /// Cached virtual price for LP tokens (fetched from 3pool periodically).
    /// Keyed by LP token ledger principal. Scaled by 1e18.
    #[serde(default)]
    pub cached_virtual_prices: Option<BTreeMap<Principal, u128>>,
    /// Backend canister to receive 3USD as fallback protocol reserves.
    #[serde(default)]
    pub protocol_reserve_address: Option<Principal>,
    /// Admin-configured treasury destination for interest minted to the pool
    /// while no icUSD depositor is eligible. This is distinct from the 3USD
    /// protocol reserve address above.
    #[serde(default)]
    pub interest_treasury: Option<Principal>,
    /// Durable receipts for unallocated interest forwards.  A receipt is
    /// created before any ledger await so an ambiguous response can be retried
    /// with identical ICRC-003 fields.
    #[serde(default)]
    pub unallocated_interest_forward_batches:
        Option<BTreeMap<u64, UnallocatedInterestForwardBatch>>,
    #[serde(default)]
    pub next_unallocated_interest_forward_batch_id: Option<u64>,
    /// O(log n) source mint receipt lookup for forward batches. Missing means
    /// an old/oversized snapshot could not be indexed and must fail closed.
    #[serde(default)]
    pub unallocated_interest_mint_index: Option<BTreeMap<u64, u64>>,
    pub is_initialized: bool,
    /// Event log for deposits, withdrawals, claims, interest.
    /// `Option` for backward-compatible upgrade (deserializes as None from old state).
    #[serde(default)]
    pub pool_events: Option<Vec<PoolEvent>>,
    #[serde(default)]
    pub next_event_id: Option<u64>,
    /// Failed `deposit_as_3usd` refunds awaiting recovery via
    /// `claim_pending_refund`, keyed by refund id (audit IC-S-001).
    /// `Option` is required for Candid backward-compatible stable memory upgrades.
    #[serde(default)]
    pub pending_refunds: Option<BTreeMap<u64, PendingRefund>>,
    #[serde(default)]
    pub next_pending_refund_id: Option<u64>,
    /// Durable exact ledger transfer tuples for refund claims that have not
    /// yet been reconciled to an ICRC-3 receipt.
    #[serde(default)]
    pub pending_refund_attempts: Option<BTreeMap<u64, PendingRefundPayoutAttempt>>,
    /// Refund rows created before any payout dispatch. Only these rows may
    /// create their first exact transfer attempt; legacy attemptless rows are
    /// held for evidence-based reconciliation.
    #[serde(default)]
    pub pending_refund_attempt_initialization: Option<BTreeSet<u64>>,
    /// Exact collateral claim transfer tuples held until a definite receipt or
    /// a first-attempt no-effect response. Missing on old snapshots is initialized empty.
    #[serde(default)]
    pub pending_outbound_payouts: Option<BTreeMap<(Principal, Principal), PendingOutboundPayout>>,
    /// Stablecoin withdrawals already debited from depositor books. Exact
    /// transfer tuples remain held until paid or an authoritative first-attempt
    /// no-effect response. Separate from collateral-claim accounting.
    #[serde(default)]
    pub pending_withdrawals: Option<BTreeMap<(Principal, Principal), PendingOutboundPayout>>,
    /// Monotonic ICRC-1 created_at_time allocator shared by collateral claims.
    #[serde(default)]
    pub last_outbound_payout_created_at_ns: Option<u64>,
    /// Bounded settled-payout receipts retain original caller/ledger attribution.
    #[serde(default)]
    pub completed_outbound_payouts:
        Option<BTreeMap<(Principal, Principal, u64), CompletedOutboundPayout>>,
    /// Monotonic ICRC-2 `created_at_time` allocator for deposit pulls.
    #[serde(default)]
    pub last_deposit_transfer_created_at: Option<u64>,
    /// Durable caller-scoped FE-SP-001 sequence high-watermarks. Retained even
    /// after old terminal response rows are evicted.
    #[serde(default)]
    pub deposit_intent_high_watermarks: Option<BTreeMap<Principal, u64>>,
    /// At most one unresolved immutable ICRC-2 deposit tuple per caller.
    #[serde(default)]
    pub pending_deposit_intents: Option<BTreeMap<Principal, DepositIntent>>,
    /// Bounded terminal response window keyed by `(caller, intent_seq)`.
    #[serde(default)]
    pub completed_deposit_intents: Option<BTreeMap<(Principal, u64), CompletedDepositIntent>>,
    /// Bounded hash-chain cursors for archived exact deposit receipts.
    #[serde(default)]
    pub deposit_intent_archive_proofs:
        Option<BTreeMap<Principal, DepositIntentArchiveProofProgress>>,
    /// Recent source-ledger mint blocks already allocated to eligible SP depositors.
    #[serde(default)]
    pub processed_interest_mint_blocks: Option<BTreeSet<u64>>,
    /// Highest processed mint block used to bound replay protection memory.
    #[serde(default)]
    pub processed_interest_mint_block_high_watermark: Option<u64>,
    /// Immutable boundary for history the old rolling replay set may have evicted.
    #[serde(default)]
    pub legacy_interest_mint_receipt_floor: Option<LegacyInterestMintReceiptFloor>,
    /// Retained sealed packet allocations, cursor and positive per-source audit.
    #[serde(default)]
    pub interest_recovery: Option<crate::interest_recovery::RecoveryProgress>,
    /// Hold all unrelated mutations immediately after this scoped repair upgrade.
    #[serde(default)]
    pub interest_recovery_bootstrap_hold: Option<bool>,
    /// Durable caller/sequence keyed conversion sagas.  Terminal rows are
    /// retained as permanent tombstones so a late callback can never allocate
    /// a second escrow or spend a completed pool intent.
    #[serde(default)]
    pub conversion_intents:
        Option<BTreeMap<(Principal, u64), crate::conversion::ConversionIntent>>,
    /// Permanent per-caller conversion sequence floors.  The map is never
    /// rolled back when a transfer is proven to have had no effect.
    #[serde(default)]
    pub conversion_high_watermarks: Option<BTreeMap<Principal, u64>>,
}

impl Default for StabilityPoolState {
    fn default() -> Self {
        Self {
            deposits: BTreeMap::new(),
            total_stablecoin_balances: BTreeMap::new(),
            stablecoin_registry: BTreeMap::new(),
            collateral_registry: BTreeMap::new(),
            chain_collateral_sentinels: Some(BTreeSet::new()),
            chain_claim_sources: Some(BTreeMap::new()),
            pending_chain_absorbs: Some(BTreeMap::new()),
            pending_legacy_chain_burn_compensations: Some(BTreeMap::new()),
            quarantined_legacy_chain_burns: Some(BTreeMap::new()),
            completed_chain_absorbs: Some(BTreeMap::new()),
            pending_native_xrp_absorbs: Some(BTreeMap::new()),
            chain_absorb_auto_config: Some(ChainAbsorbAutoConfig::default()),
            chain_absorb_auto_last_tick: None,
            completed_cfx_claim_payout_recoveries: Some(BTreeMap::new()),
            completed_cfx_claim_payout_recovery_floor: Some(BTreeMap::new()),
            protocol_canister_id: Principal::anonymous(),
            configuration: PoolConfiguration {
                min_deposit_e8s: 1_000_000, // 0.01 USD
                max_liquidations_per_batch: 10,
                emergency_pause: false,
                authorized_admins: Vec::new(),
            },
            liquidation_history: Vec::new(),
            in_flight_liquidations: BTreeSet::new(),
            legacy_ambiguous_liquidation_vaults: Some(BTreeSet::new()),
            pending_three_usd_absorbs: Some(BTreeMap::new()),
            next_three_usd_absorb_id: Some(1),
            three_usd_absorb_recovery_cursor: None,
            completed_three_usd_absorbs: Some(BTreeSet::new()),
            pending_ordinary_liquidations: Some(BTreeMap::new()),
            completed_ordinary_liquidations: Some(BTreeMap::new()),
            next_ordinary_liquidation_nonce: Some(1),
            ordinary_liquidation_vault_index: Some(BTreeMap::new()),
            ordinary_liquidation_recovery_cursor: None,
            total_liquidations_executed: 0,
            pool_creation_timestamp: 0,
            total_interest_received_e8s: Some(0),
            token_consecutive_failures: Some(BTreeMap::new()),
            cached_virtual_prices: Some(BTreeMap::new()),
            protocol_reserve_address: None,
            interest_treasury: None,
            unallocated_interest_forward_batches: Some(BTreeMap::new()),
            next_unallocated_interest_forward_batch_id: Some(0),
            unallocated_interest_mint_index: Some(BTreeMap::new()),
            is_initialized: false,
            pool_events: Some(Vec::new()),
            next_event_id: Some(0),
            pending_refunds: Some(BTreeMap::new()),
            next_pending_refund_id: Some(0),
            pending_refund_attempts: Some(BTreeMap::new()),
            pending_refund_attempt_initialization: Some(BTreeSet::new()),
            last_deposit_transfer_created_at: None,
            pending_outbound_payouts: Some(BTreeMap::new()),
            pending_withdrawals: Some(BTreeMap::new()),
            last_outbound_payout_created_at_ns: None,
            completed_outbound_payouts: Some(BTreeMap::new()),
            deposit_intent_high_watermarks: Some(BTreeMap::new()),
            pending_deposit_intents: Some(BTreeMap::new()),
            completed_deposit_intents: Some(BTreeMap::new()),
            deposit_intent_archive_proofs: Some(BTreeMap::new()),
            processed_interest_mint_blocks: Some(BTreeSet::new()),
            processed_interest_mint_block_high_watermark: None,
            legacy_interest_mint_receipt_floor: Some(LegacyInterestMintReceiptFloor { through: None }),
            interest_recovery: None,
            interest_recovery_bootstrap_hold: None,
            conversion_intents: Some(BTreeMap::new()),
            conversion_high_watermarks: Some(BTreeMap::new()),
        }
    }
}

/// Maximum pool events retained in memory.
const MAX_POOL_EVENTS: usize = 10_000;

/// Maximum outstanding pending refunds (audit IC-S-001). A record is only
/// created when a refund transfer fails after the user's tokens were pulled,
/// which is not caller-controllable, so this is a memory-safety bound rather
/// than an anti-DoS one (mirrors rumi_3pool's MAX_PENDING_CLAIMS).
pub const MAX_PENDING_REFUNDS: usize = 10_000;
pub const MAX_PENDING_OUTBOUND_PAYOUTS: usize = 10_000;
/// Heap compatibility cache only. The authoritative receipt journal is the
/// append-only stable map in `receipt_store`; old exact receipts are never
/// evicted from that map.
pub const MAX_RECENT_OUTBOUND_PAYOUTS: usize = 100;
pub const MAX_PENDING_CHAIN_ABSORBS: usize = 1_000;
pub const MAX_PENDING_NATIVE_XRP_ABSORBS: usize = 1_000;
pub const MAX_PENDING_ORDINARY_LIQUIDATIONS: usize = 2_048;
pub const MAX_COMPLETED_ORDINARY_LIQUIDATIONS: usize = 10_000;
pub const MAX_COMPLETED_CHAIN_ABSORBS: usize = 10_000;
pub const MAX_COMPLETED_CFX_CLAIM_PAYOUT_RECOVERIES: usize = 10_000;
pub const MAX_COMPLETED_DEPOSIT_INTENTS: usize = 10_000;
/// Permanent sequence floors are retained for every caller that has completed
/// a deposit; cap distinct caller identities rather than evicting replay guards.
pub const MAX_DEPOSIT_INTENT_CALLERS: usize = 100_000;
/// Bound durable ambiguity rows created before an external transfer resolves.
pub const MAX_PENDING_DEPOSIT_INTENTS: usize = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepositIntentReserveError {
    Active(u64),
    SequenceMismatch(u64),
    SequenceExhausted,
    CapacityReached,
}
pub const MAX_XRP_SP_PAYOUT_ALLOCATIONS: usize = 500;

impl StabilityPoolState {
    /// Allocate a strictly increasing ICRC-1 created_at_time value.
    pub fn allocate_outbound_payout_timestamp(
        &mut self,
        now_ns: u64,
    ) -> Result<u64, StabilityPoolError> {
        let timestamp = match self.last_outbound_payout_created_at_ns {
            Some(last) if now_ns <= last => last.checked_add(1),
            _ => Some(now_ns),
        }
        .ok_or_else(|| StabilityPoolError::LedgerTransferFailed {
            reason: "outbound payout timestamp allocator exhausted".into(),
        })?;
        self.last_outbound_payout_created_at_ns = Some(timestamp);
        Ok(timestamp)
    }

    pub fn initialize_pending_outbound_payouts(&mut self) {
        if self.pending_outbound_payouts.is_none() {
            self.pending_outbound_payouts = Some(BTreeMap::new());
        }
        if self.completed_outbound_payouts.is_none() {
            self.completed_outbound_payouts = Some(BTreeMap::new());
        }
    }

    pub fn pending_outbound_payout(
        &self,
        caller: &Principal,
        ledger: &Principal,
    ) -> Option<PendingOutboundPayout> {
        self.pending_outbound_payouts
            .as_ref()?
            .get(&(*caller, *ledger))
            .cloned()
    }

    pub fn pending_outbound_payouts_for(
        &self,
        caller: &Principal,
    ) -> Vec<PendingOutboundPayoutStatus> {
        self.pending_outbound_payouts
            .as_ref()
            .into_iter()
            .flat_map(|payouts| {
                payouts.iter().filter_map(move |((owner, ledger), payout)| {
                    (*owner == *caller).then(|| PendingOutboundPayoutStatus {
                        ledger: *ledger,
                        gross_amount: payout.gross_amount,
                        transfer_amount: payout.transfer_amount,
                        transfer_fee: payout.transfer_fee,
                        recipient: payout.recipient,
                        from_subaccount: payout
                            .from_subaccount
                            .map(|subaccount| subaccount.to_vec()),
                        transfer_memo: payout.transfer_memo.clone(),
                        transfer_created_at_time_ns: payout.transfer_created_at_time_ns,
                        dispatch_in_flight: payout.dispatch_in_flight,
                        ambiguous_seen: payout.ambiguous_seen,
                        last_error: payout.last_error.clone(),
                        reconciliation_attempts: payout.reconciliation_attempts,
                        last_reconciliation_at_ns: payout.last_reconciliation_at_ns,
                        candidate_block_index: payout.candidate_block_index,
                        candidate_block_index_raw: payout.candidate_block_index_raw.clone(),
                    })
                })
            })
            .collect()
    }

    pub fn completed_outbound_payouts_for(
        &self,
        caller: &Principal,
    ) -> Vec<CompletedOutboundPayoutStatus> {
        self.completed_outbound_payouts
            .as_ref()
            .into_iter()
            .flat_map(|payouts| {
                payouts
                    .iter()
                    .filter_map(move |((owner, ledger, _), completed)| {
                        (*owner == *caller).then(|| CompletedOutboundPayoutStatus {
                            ledger: *ledger,
                            gross_amount: completed.payout.gross_amount,
                            transfer_amount: completed.payout.transfer_amount,
                            transfer_fee: completed.payout.transfer_fee,
                            recipient: completed.payout.recipient,
                            from_subaccount: completed
                                .payout
                                .from_subaccount
                                .map(|subaccount| subaccount.to_vec()),
                            transfer_memo: completed.payout.transfer_memo.clone(),
                            transfer_created_at_time_ns: completed
                                .payout
                                .transfer_created_at_time_ns,
                            block_index: completed.block_index,
                            completed_at_ns: completed.completed_at_ns,
                        })
                    })
            })
            .collect()
    }

    pub fn begin_outbound_payout_retry(
        &mut self,
        caller: Principal,
        ledger: Principal,
    ) -> Result<PendingOutboundPayout, StabilityPoolError> {
        let payout = self
            .pending_outbound_payouts
            .as_mut()
            .ok_or(StabilityPoolError::SystemBusy)?
            .get_mut(&(caller, ledger))
            .ok_or(StabilityPoolError::SystemBusy)?;
        if payout.dispatch_in_flight {
            return Err(StabilityPoolError::SystemBusy);
        }
        payout.dispatch_generation = payout.dispatch_generation.checked_add(1)
            .ok_or_else(|| StabilityPoolError::LedgerTransferFailed {
                reason: "payout dispatch generation exhausted; payout remains held".into(),
            })?;
        payout.dispatch_in_flight = true;
        Ok(payout.clone())
    }

    pub fn begin_outbound_payout_reconciliation(
        &mut self,
        caller: Principal,
        ledger: Principal,
        now_ns: u64,
    ) -> Result<PendingOutboundPayout, StabilityPoolError> {
        const RECONCILIATION_COOLDOWN_NS: u64 = 30 * 1_000_000_000;
        let payout = self.pending_outbound_payouts.as_mut()
            .ok_or(StabilityPoolError::SystemBusy)?
            .get_mut(&(caller, ledger))
            .ok_or(StabilityPoolError::SystemBusy)?;
        if payout.dispatch_in_flight || !payout.ambiguous_seen {
            return Err(StabilityPoolError::SystemBusy);
        }
        if payout.last_reconciliation_at_ns.is_some_and(|last| {
            now_ns.saturating_sub(last) < RECONCILIATION_COOLDOWN_NS
        }) {
            return Err(StabilityPoolError::LedgerTransferFailed {
                reason: "candidate-block reconciliation is rate-limited; payout remains held".into(),
            });
        }
        payout.dispatch_generation = payout.dispatch_generation.checked_add(1)
            .ok_or_else(|| StabilityPoolError::LedgerTransferFailed {
                reason: "payout dispatch generation exhausted; payout remains held".into(),
            })?;
        payout.reconciliation_attempts = payout.reconciliation_attempts.saturating_add(1);
        payout.last_reconciliation_at_ns = Some(now_ns);
        payout.dispatch_in_flight = true;
        Ok(payout.clone())
    }

    pub fn prepare_collateral_payout(
        &mut self,
        caller: Principal,
        ledger: Principal,
        fee: u64,
        recipient: icrc_ledger_types::icrc1::account::Account,
        created_at_time_ns: u64,
        memo: Vec<u8>,
    ) -> Result<Option<PendingOutboundPayout>, StabilityPoolError> {
        let payouts = self
            .pending_outbound_payouts
            .as_ref()
            .ok_or(StabilityPoolError::SystemBusy)?;
        self.completed_outbound_payouts
            .as_ref()
            .ok_or(StabilityPoolError::SystemBusy)?;
        if payouts.contains_key(&(caller, ledger)) {
            return Err(StabilityPoolError::SystemBusy);
        }
        let gross_amount = self
            .deposits
            .get(&caller)
            .and_then(|position| position.collateral_gains.get(&ledger).copied())
            .unwrap_or(0);
        if gross_amount == 0 || gross_amount <= fee {
            return Ok(None);
        }
        if payouts.contains_key(&(caller, ledger))
            || payouts.len() >= MAX_PENDING_OUTBOUND_PAYOUTS
        {
            return Err(StabilityPoolError::LedgerTransferFailed {
                reason: "pending payout capacity is exhausted; gains unchanged".into(),
            });
        }
        let total_claimed = self.deposits.get(&caller)
            .and_then(|position| position.total_claimed_gains.get(&ledger).copied())
            .unwrap_or(0);
        if total_claimed.checked_add(gross_amount).is_none() {
            return Err(StabilityPoolError::LedgerTransferFailed {
                reason: "lifetime claimed-gains counter would overflow; payout gains unchanged".into(),
            });
        }
        let payout = PendingOutboundPayout {
            gross_amount,
            transfer_amount: gross_amount - fee,
            transfer_fee: fee,
            recipient,
            from_subaccount: None,
            transfer_memo: memo,
            transfer_created_at_time_ns: created_at_time_ns,
            dispatch_in_flight: true,
            ambiguous_seen: false,
            last_error: None,
            dispatch_generation: 1,
            reconciliation_attempts: 0,
            last_reconciliation_at_ns: None,
            candidate_block_index: None,
            candidate_block_index_raw: None,
        };
        let position = self
            .deposits
            .get_mut(&caller)
            .ok_or(StabilityPoolError::SystemBusy)?;
        let saved = position
            .collateral_gains
            .get_mut(&ledger)
            .ok_or(StabilityPoolError::SystemBusy)?;
        if *saved != gross_amount {
            return Err(StabilityPoolError::SystemBusy);
        }
        position.collateral_gains.remove(&ledger);
        self.pending_outbound_payouts
            .as_mut()
            .ok_or(StabilityPoolError::SystemBusy)?
            .insert((caller, ledger), payout.clone());
        Ok(Some(payout))
    }

    pub fn reconcile_pending_outbound_payouts_after_upgrade(&mut self) {
        if let Some(payouts) = self.pending_outbound_payouts.as_mut() {
            for payout in payouts.values_mut() {
                if payout.dispatch_in_flight {
                    payout.dispatch_in_flight = false;
                    payout.ambiguous_seen = true;
                    payout.last_error =
                        Some("dispatch interrupted by upgrade; outcome unknown".into());
                }
            }
        }
    }

    fn outbound_payout_tuple_matches(
        saved: &PendingOutboundPayout,
        expected: &PendingOutboundPayout,
    ) -> bool {
        saved.gross_amount == expected.gross_amount
            && saved.transfer_amount == expected.transfer_amount
            && saved.transfer_fee == expected.transfer_fee
            && saved.recipient == expected.recipient
            && saved.from_subaccount == expected.from_subaccount
            && saved.transfer_memo == expected.transfer_memo
            && saved.transfer_created_at_time_ns == expected.transfer_created_at_time_ns
    }

    pub fn record_outbound_payout_candidate(
        &mut self,
        caller: Principal,
        ledger: Principal,
        expected: &PendingOutboundPayout,
        candidate_index: Option<u64>,
        candidate_raw: String,
    ) -> bool {
        let Some(payout) = self.pending_outbound_payouts.as_mut()
            .and_then(|payouts| payouts.get_mut(&(caller, ledger))) else { return false; };
        if !payout.dispatch_in_flight
            || payout.dispatch_generation != expected.dispatch_generation
            || !Self::outbound_payout_tuple_matches(payout, expected)
        {
            return false;
        }
        if payout.candidate_block_index_raw.as_ref().is_some_and(|saved| saved != &candidate_raw) {
            payout.last_error = Some("ledger returned conflicting candidate block indices; payout remains held".into());
            return false;
        }
        payout.candidate_block_index = candidate_index;
        payout.candidate_block_index_raw = Some(candidate_raw);
        true
    }

    pub fn mark_outbound_payout_ambiguous(
        &mut self,
        caller: Principal,
        ledger: Principal,
        expected: &PendingOutboundPayout,
        reason: String,
    ) -> bool {
        if let Some(payout) = self
            .pending_outbound_payouts
            .as_mut()
            .and_then(|payouts| payouts.get_mut(&(caller, ledger)))
        {
            if !payout.dispatch_in_flight
            || payout.dispatch_generation != expected.dispatch_generation
            || !Self::outbound_payout_tuple_matches(payout, expected)
            {
                return false;
            }
            payout.dispatch_in_flight = false;
            payout.ambiguous_seen = true;
            payout.last_error = Some(reason);
            return true;
        }
        false
    }

    pub fn complete_outbound_payout(
        &mut self,
        caller: Principal,
        ledger: Principal,
        expected: &PendingOutboundPayout,
        block_index: u64,
        now_ns: u64,
    ) -> bool {
        self.complete_outbound_payout_record(
            caller,
            ledger,
            expected,
            block_index,
            now_ns,
        )
        .is_some()
    }

    /// Complete accounting and return the exact receipt independently of the
    /// bounded compatibility cache, which may evict this key during trimming.
    pub fn complete_outbound_payout_record(
        &mut self,
        caller: Principal,
        ledger: Principal,
        expected: &PendingOutboundPayout,
        block_index: u64,
        now_ns: u64,
    ) -> Option<CompletedOutboundPayout> {
        let Some(payouts) = self.pending_outbound_payouts.as_ref() else {
            return None;
        };
        let Some(saved) = payouts.get(&(caller, ledger)) else {
            return None;
        };
        if !saved.dispatch_in_flight
            || saved.dispatch_generation != expected.dispatch_generation
            || !Self::outbound_payout_tuple_matches(saved, expected)
        {
            return None;
        }
        let current_total = self.deposits
            .get(&caller)
            .and_then(|position| position.total_claimed_gains.get(&ledger).copied())
            .unwrap_or(0);
        let Some(next_total) = current_total.checked_add(expected.gross_amount) else {
            return None;
        };
        let key = (caller, ledger, expected.transfer_created_at_time_ns);
        let Some(completed) = self.completed_outbound_payouts.as_mut() else {
            return None;
        };
        let payout = {
            let Some(payouts) = self.pending_outbound_payouts.as_mut() else {
                return None;
            };
            let Some(payout) = payouts.remove(&(caller, ledger)) else {
                return None;
            };
            payout
        };
        let receipt = CompletedOutboundPayout {
            payout: payout.clone(),
            block_index,
            completed_at_ns: now_ns,
        };
        completed.insert(key, receipt.clone());
        while completed.len() > MAX_RECENT_OUTBOUND_PAYOUTS {
            let Some(oldest_key) = completed.keys().next().copied() else {
                break;
            };
            completed.remove(&oldest_key);
        }
        let position = self
            .deposits
            .entry(caller)
            .or_insert_with(|| DepositPosition::new(now_ns));
        position.total_claimed_gains.insert(ledger, next_total);
        self.push_event_at(
            caller,
            PoolEventType::ClaimCollateral {
                collateral_ledger: ledger,
                amount: payout.transfer_amount,
            },
            now_ns,
        );
        Some(receipt)
    }

    pub fn reject_outbound_payout_without_effect(
        &mut self,
        caller: Principal,
        ledger: Principal,
        expected: &PendingOutboundPayout,
        reason: String,
        now_ns: u64,
    ) -> Result<bool, StabilityPoolError> {
        let payouts = self
            .pending_outbound_payouts
            .as_mut()
            .ok_or(StabilityPoolError::SystemBusy)?;
        let Some(payout) = payouts.get(&(caller, ledger)).cloned() else {
            return Ok(false);
        };
        if !payout.dispatch_in_flight
            || payout.dispatch_generation != expected.dispatch_generation
            || !Self::outbound_payout_tuple_matches(&payout, expected)
        {
            return Ok(false);
        }
        if payout.ambiguous_seen {
            if let Some(saved) = payouts.get_mut(&(caller, ledger)) {
                saved.dispatch_in_flight = false;
                saved.last_error = Some(format!("typed rejection after prior ambiguity: {reason}"));
            }
            return Ok(false);
        }
        let prior = self
            .deposits
            .get(&caller)
            .and_then(|position| position.collateral_gains.get(&ledger).copied())
            .unwrap_or(0);
        let Some(restored) = prior.checked_add(payout.gross_amount) else {
            if let Some(saved) = payouts.get_mut(&(caller, ledger)) {
                saved.dispatch_in_flight = false;
                saved.last_error = Some("definitive rejection received but gain restoration overflowed; payout retained".into());
            }
            return Ok(false);
        };
        payouts.remove(&(caller, ledger));
        let position = self
            .deposits
            .entry(caller)
            .or_insert_with(|| DepositPosition::new(now_ns));
        position.collateral_gains.insert(ledger, restored);
        Ok(true)
    }

    pub fn deposit_intent_status(
        &self,
        caller: Principal,
        intent_seq: u64,
    ) -> DepositIntentStatus {
        let high_watermark = self
            .deposit_intent_high_watermarks
            .as_ref()
            .and_then(|watermarks| watermarks.get(&caller).copied())
            .unwrap_or(0);
        let active_intent = self
            .pending_deposit_intents
            .as_ref()
            .and_then(|pending| pending.get(&caller))
            .map(|pending| DepositIntentResult::Pending {
                intent_seq: pending.intent_seq,
                token_ledger: pending.token_ledger,
                amount: pending.amount,
                phase: if pending.expected_block_index.is_some() {
                    DepositIntentPhase::ReceiptVerification
                } else if pending.dispatch_started {
                    if pending.last_error.is_none() {
                        DepositIntentPhase::Dispatching
                    } else {
                        DepositIntentPhase::Reconciling
                    }
                } else {
                    DepositIntentPhase::Prepared
                },
                reason: pending.last_error.clone(),
            });
        let intent = active_intent
            .as_ref()
            .filter(|active| match active {
                DepositIntentResult::Pending { intent_seq: active_seq, .. } => *active_seq == intent_seq,
                _ => false,
            })
            .cloned()
            .or_else(|| {
                self.completed_deposit_intents
                    .as_ref()
                    .and_then(|completed| completed.get(&(caller, intent_seq)))
                    .map(|completed| completed.result.clone())
            });
        DepositIntentStatus {
            high_watermark,
            next_seq: if active_intent.is_some() {
                None
            } else {
                high_watermark.checked_add(1)
            },
            intent,
            active_intent,
        }
    }

    pub fn pending_deposit_intent(&self, caller: Principal) -> Option<DepositIntent> {
        self.pending_deposit_intents
            .as_ref()
            .and_then(|pending| pending.get(&caller).cloned())
    }

    pub fn completed_deposit_intent(
        &self,
        caller: Principal,
        intent_seq: u64,
    ) -> Option<CompletedDepositIntent> {
        self.completed_deposit_intents
            .as_ref()
            .and_then(|completed| completed.get(&(caller, intent_seq)).cloned())
    }

    pub fn deposit_intent_archive_proof(
        &self,
        caller: Principal,
    ) -> Option<DepositIntentArchiveProofProgress> {
        self.deposit_intent_archive_proofs
            .as_ref()
            .and_then(|proofs| proofs.get(&caller).cloned())
    }

    pub fn save_deposit_intent_archive_proof(
        &mut self,
        caller: Principal,
        progress: DepositIntentArchiveProofProgress,
    ) -> bool {
        let Some(intent) = self
            .pending_deposit_intents
            .as_ref()
            .and_then(|pending| pending.get(&caller))
        else {
            return false;
        };
        if intent.intent_seq != progress.intent_seq
            || intent.token_ledger != progress.token_ledger
            || (progress.history_segment
                && (intent.expected_block_index.is_some()
                    || intent.history_next_index != Some(progress.segment_start_index)
                    || intent.history_tip != progress.pinned_history_tip))
            || (!progress.history_segment
                && intent.expected_block_index != Some(progress.segment_start_index))
            || progress.latest_verified_block_index.checked_add(1)
                != Some(progress.next_block_index)
        {
            return false;
        }
        self.deposit_intent_archive_proofs
            .get_or_insert_with(BTreeMap::new)
            .insert(caller, progress);
        true
    }

    pub fn remove_deposit_intent_archive_proof(&mut self, caller: Principal) {
        if let Some(proofs) = self.deposit_intent_archive_proofs.as_mut() {
            proofs.remove(&caller);
        }
    }

    /// Reserve the caller's next sequence and exact ledger tuple atomically.
    /// No ledger call may occur before this succeeds.
    pub fn reserve_deposit_intent(
        &mut self,
        intent: DepositIntent,
    ) -> Result<(), DepositIntentReserveError> {
        if let Some(active) = self
            .pending_deposit_intents
            .as_ref()
            .and_then(|pending| pending.get(&intent.caller))
        {
            return Err(DepositIntentReserveError::Active(active.intent_seq));
        }
        let watermarks = self
            .deposit_intent_high_watermarks
            .get_or_insert_with(BTreeMap::new);
        let caller_has_watermark = watermarks.contains_key(&intent.caller);
        let expected = watermarks
            .get(&intent.caller)
            .copied()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(DepositIntentReserveError::SequenceExhausted)?;
        if intent.intent_seq != expected {
            return Err(DepositIntentReserveError::SequenceMismatch(expected));
        }
        let pending = self
            .pending_deposit_intents
            .get_or_insert_with(BTreeMap::new);
        if (!caller_has_watermark && watermarks.len() >= MAX_DEPOSIT_INTENT_CALLERS)
            || pending.len() >= MAX_PENDING_DEPOSIT_INTENTS
        {
            return Err(DepositIntentReserveError::CapacityReached);
        }
        watermarks.insert(intent.caller, intent.intent_seq);
        pending.insert(intent.caller, intent);
        Ok(())
    }

    /// Release a confirmed no-effect sequence so its caller can safely retry
    /// that same sequence. The full-history absence proof and ledger no-effect
    /// response are checked by the caller before this transition.
    pub fn release_deposit_intent_no_effect(
        &mut self,
        caller: Principal,
        intent_seq: u64,
    ) -> bool {
        let Some(pending) = self
            .pending_deposit_intents
            .as_ref()
            .and_then(|pending| pending.get(&caller))
        else {
            return false;
        };
        if pending.intent_seq != intent_seq {
            return false;
        }
        // Never let a stale no-effect callback lower a replay floor that has
        // since advanced (for example after a future state-machine change).
        if self
            .deposit_intent_high_watermarks
            .as_ref()
            .and_then(|watermarks| watermarks.get(&caller))
            .copied()
            != Some(intent_seq)
        {
            return false;
        }
        self.pending_deposit_intents
            .as_mut()
            .expect("pending intent existed")
            .remove(&caller);
        self.remove_deposit_intent_archive_proof(caller);
        let previous_seq = intent_seq.saturating_sub(1);
        let watermarks = self
            .deposit_intent_high_watermarks
            .get_or_insert_with(BTreeMap::new);
        if previous_seq == 0 {
            watermarks.remove(&caller);
        } else {
            watermarks.insert(caller, previous_seq);
        }
        true
    }

    /// Update reconciliation metadata without changing the immutable transfer
    /// identity stored for this caller and sequence.
    pub fn update_deposit_intent(&mut self, intent: DepositIntent) -> bool {
        let Some(pending) = self.pending_deposit_intents.as_mut() else {
            return false;
        };
        let Some(current) = pending.get(&intent.caller) else {
            return false;
        };
        if current.intent_seq != intent.intent_seq
            || current.token_ledger != intent.token_ledger
            || current.amount != intent.amount
            || current.from != intent.from
            || current.to != intent.to
            || current.memo != intent.memo
            || current.created_at_time_ns != intent.created_at_time_ns
        {
            return false;
        }
        pending.insert(intent.caller, intent);
        true
    }

    /// Complete an intent and credit exactly once, in one state transition.
    pub fn finalize_deposit_intent(
        &mut self,
        caller: Principal,
        intent_seq: u64,
        result: DepositIntentResult,
        now_ns: u64,
    ) -> bool {
        let Some(intent) = self
            .pending_deposit_intents
            .as_ref()
            .and_then(|pending| pending.get(&caller).cloned())
        else {
            return false;
        };
        if intent.intent_seq != intent_seq {
            return false;
        }
        let identity_matches = match &result {
            DepositIntentResult::Completed { intent_seq: seq, token_ledger, amount, .. }
            | DepositIntentResult::NoEffect { intent_seq: seq, token_ledger, amount, .. } => {
                *seq == intent.intent_seq
                    && *token_ledger == intent.token_ledger
                    && *amount == intent.amount
            }
            DepositIntentResult::Pending { .. } => false,
        };
        if !identity_matches {
            return false;
        }
        if matches!(&result, DepositIntentResult::Completed { .. }) {
            self.add_deposit_at(caller, intent.token_ledger, intent.amount, now_ns);
            self.push_event_at(
                caller,
                PoolEventType::Deposit {
                    token_ledger: intent.token_ledger,
                    amount: intent.amount,
                },
                now_ns,
            );
        }
        self.pending_deposit_intents
            .as_mut()
            .expect("pending map was present")
            .remove(&caller);
        self.remove_deposit_intent_archive_proof(caller);
        let completed = self
            .completed_deposit_intents
            .get_or_insert_with(BTreeMap::new);
        completed.insert(
            (caller, intent_seq),
            CompletedDepositIntent {
                caller,
                intent_seq,
                token_ledger: intent.token_ledger,
                amount: intent.amount,
                result,
            },
        );
        while completed.len() > MAX_COMPLETED_DEPOSIT_INTENTS {
            let Some(oldest) = completed.keys().next().copied() else {
                break;
            };
            completed.remove(&oldest);
        }
        true
    }

    /// Reserve a unique timestamp for a new ICRC-2 deposit pull.
    pub fn reserve_deposit_transfer_timestamp(&mut self, now_ns: u64) -> Result<u64, ()> {
        let timestamp = match self.last_deposit_transfer_created_at {
            Some(last) if now_ns <= last => last.checked_add(1).ok_or(())?,
            _ => now_ns,
        };
        self.last_deposit_transfer_created_at = Some(timestamp);
        Ok(timestamp)
    }

    pub fn initialize(&mut self, args: StabilityPoolInitArgs) {
        self.protocol_canister_id = args.protocol_canister_id;
        self.configuration.authorized_admins = args.authorized_admins;
        self.pool_creation_timestamp = ic_cdk::api::time();
        self.is_initialized = true;
    }

    /// Append a pool event. Trims oldest events if over capacity.
    pub fn push_event(&mut self, caller: Principal, event_type: PoolEventType) {
        self.push_event_at(caller, event_type, ic_cdk::api::time());
    }

    /// `push_event` with an explicit timestamp, for the pure state functions
    /// that already thread a `now_ns` through so they stay testable off-canister
    /// (`ic_cdk::api::time()` is unavailable outside the IC runtime).
    pub fn push_event_at(&mut self, caller: Principal, event_type: PoolEventType, now_ns: u64) {
        let id = self.next_event_id.unwrap_or(0);
        self.next_event_id = Some(id + 1);

        let events = self.pool_events.get_or_insert_with(Vec::new);
        events.push(PoolEvent {
            id,
            timestamp: now_ns,
            caller,
            event_type,
        });

        // Trim oldest events when over capacity
        if events.len() > MAX_POOL_EVENTS {
            let excess = events.len() - MAX_POOL_EVENTS;
            events.drain(..excess);
        }
    }

    pub fn pool_events(&self) -> &[PoolEvent] {
        match &self.pool_events {
            Some(v) => v,
            None => &[],
        }
    }

    pub fn pool_event_count(&self) -> u64 {
        self.pool_events
            .as_ref()
            .map(|v| v.len() as u64)
            .unwrap_or(0)
    }

    /// Queue a no-recipient interest mint for treasury forwarding.  Receipts
    /// with the same ledger/destination aggregate while no transfer has been
    /// attempted; this lets fee dust accumulate instead of becoming stranded.
    /// A repeated backend notification returns its original batch id.
    pub fn queue_unallocated_interest_forward(
        &mut self,
        source_mint_block: u64,
        token_ledger: Principal,
        amount: u64,
    ) -> Result<u64, StabilityPoolError> {
        self.queue_unallocated_interest_forward_at(
            source_mint_block,
            token_ledger,
            amount,
            ic_cdk::api::time(),
        )
    }

    pub fn queue_unallocated_interest_forward_at(
        &mut self,
        source_mint_block: u64,
        token_ledger: Principal,
        amount: u64,
        now: u64,
    ) -> Result<u64, StabilityPoolError> {
        self.queue_unallocated_interest_forward_at_with_admission(
            source_mint_block, token_ledger, amount, now, |_, _| Ok(()),
        )
    }

    pub(crate) fn queue_unallocated_interest_forward_at_with_admission<F>(
        &mut self,
        source_mint_block: u64,
        token_ledger: Principal,
        amount: u64,
        now: u64,
        admit: F,
    ) -> Result<u64, StabilityPoolError>
    where
        F: FnOnce(&StabilityPoolState, u64) -> Result<(), StabilityPoolError>,
    {
        let index = self
            .unallocated_interest_mint_index
            .as_ref()
            .ok_or(StabilityPoolError::SystemBusy)?;
        if let Some(existing) = index.get(&source_mint_block) {
            return Ok(*existing);
        }
        if index.len() >= MAX_UNALLOCATED_INTEREST_MINT_RECEIPTS {
            return Err(StabilityPoolError::SystemBusy);
        }
        let treasury = self.interest_treasury;
        let batches = self.unallocated_interest_forward_batches.as_ref();
        // The lifetime receipt index caps historical source IDs at the same
        // bound, so this coalescing search can never walk unbounded history.
        if batches.is_some_and(|batches| batches.len() > MAX_UNALLOCATED_INTEREST_MINT_RECEIPTS) {
            return Err(StabilityPoolError::SystemBusy);
        }
        let coalesced_id = if let Some((id, _batch)) = batches
            .into_iter().flat_map(|batches| batches.iter())
            .take(MAX_UNALLOCATED_INTEREST_MINT_RECEIPTS)
            .find(|(_, batch)| {
            batch.token_ledger == token_ledger
                && batch.treasury == treasury
                && batch.transfer_block_index.is_none()
                // A fee-bearing batch that has not crossed the fee threshold
                // has made no ledger call; keep accumulating that dust.
                && (batch.fee.is_none() || batch.gross_amount <= batch.fee.unwrap_or(0))
                && batch.source_mint_blocks.len() < 1_000
            })
        {
            Some(*id)
        } else { None };
        if let Some(id) = coalesced_id {
            admit(self, id)?;
            let batch = self.unallocated_interest_forward_batches.as_mut().and_then(|b| b.get_mut(&id)).expect("preflighted batch");
            batch.source_mint_blocks.push(source_mint_block);
            batch.gross_amount = batch.gross_amount.saturating_add(amount);
            self.unallocated_interest_mint_index.as_mut().expect("checked receipt index above").insert(source_mint_block, id);
            return Ok(id);
        }
        let id = self.next_unallocated_interest_forward_batch_id.unwrap_or(0);
        if id == u64::MAX { return Err(StabilityPoolError::SystemBusy); }
        admit(self, id)?;
        self.next_unallocated_interest_forward_batch_id = Some(id + 1);
        self.unallocated_interest_forward_batches.get_or_insert_with(BTreeMap::new).insert(
            id,
            UnallocatedInterestForwardBatch {
                id,
                source_mint_blocks: vec![source_mint_block],
                token_ledger,
                treasury,
                gross_amount: amount,
                fee: None,
                transfer_created_at_ns: None,
                transfer_block_index: None,
                treasury_recorded: false,
                created_at_ns: now,
                last_error: None,
            },
        );
        self.unallocated_interest_mint_index
            .as_mut()
            .expect("checked receipt index above")
            .insert(source_mint_block, id);
        Ok(id)
    }

    /// Rebuilds the new source-receipt index once after upgrading a snapshot
    /// written before the index existed. Work is bounded by the maximum index
    /// capacity; oversized history disables new receipt acceptance safely.
    pub fn initialize_unallocated_interest_mint_index(&mut self) {
        if self.unallocated_interest_mint_index.is_some() {
            return;
        }
        let mut index = BTreeMap::new();
        if let Some(batches) = &self.unallocated_interest_forward_batches {
            if batches.len() > MAX_UNALLOCATED_INTEREST_MINT_RECEIPTS {
                self.unallocated_interest_mint_index = None;
                return;
            }
            for (batch_id, batch) in batches {
                for source_mint_block in &batch.source_mint_blocks {
                    index.insert(*source_mint_block, *batch_id);
                    if index.len() > MAX_UNALLOCATED_INTEREST_MINT_RECEIPTS {
                        self.unallocated_interest_mint_index = None;
                        return;
                    }
                }
            }
        }
        self.unallocated_interest_mint_index = Some(index);
    }

    pub fn unallocated_interest_forward_batch(
        &self,
        id: u64,
    ) -> Option<UnallocatedInterestForwardBatch> {
        self.unallocated_interest_forward_batches
            .as_ref()
            .and_then(|batches| batches.get(&id).cloned())
    }

    pub fn pending_unallocated_interest_forwards(&self) -> Vec<UnallocatedInterestForwardBatch> {
        self.unallocated_interest_forward_batches
            .as_ref()
            .map(|batches| {
                batches
                    .values()
                    .filter(|batch| !batch.treasury_recorded)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn prepare_unallocated_interest_forward(
        &mut self,
        id: u64,
        fee: u64,
    ) -> Result<UnallocatedInterestForwardBatch, StabilityPoolError> {
        self.prepare_unallocated_interest_forward_at(id, fee, ic_cdk::api::time())
    }

    pub fn prepare_unallocated_interest_forward_at(
        &mut self,
        id: u64,
        fee: u64,
        now: u64,
    ) -> Result<UnallocatedInterestForwardBatch, StabilityPoolError> {
        let batch = self
            .unallocated_interest_forward_batches
            .as_mut()
            .and_then(|batches| batches.get_mut(&id))
            .ok_or(StabilityPoolError::RefundClaimNotFound)?;
        if batch.transfer_block_index.is_none() && batch.fee.is_none() {
            batch.fee = Some(fee);
            batch.transfer_created_at_ns = Some(now);
        }
        Ok(batch.clone())
    }

    pub fn update_unallocated_interest_forward_fee(&mut self, id: u64, fee: u64) {
        if let Some(batch) = self
            .unallocated_interest_forward_batches
            .as_mut()
            .and_then(|batches| batches.get_mut(&id))
        {
            if batch.transfer_block_index.is_none() {
                batch.fee = Some(fee);
                batch.last_error = None;
            }
        }
    }

    pub fn mark_unallocated_interest_forward_transferred(&mut self, id: u64, block_index: u64) {
        if let Some(batch) = self
            .unallocated_interest_forward_batches
            .as_mut()
            .and_then(|batches| batches.get_mut(&id))
        {
            batch.transfer_block_index = Some(block_index);
            batch.last_error = None;
        }
    }

    pub fn mark_unallocated_interest_forward_recorded(&mut self, id: u64) {
        if let Some(batch) = self
            .unallocated_interest_forward_batches
            .as_mut()
            .and_then(|batches| batches.get_mut(&id))
        {
            batch.treasury_recorded = true;
            batch.last_error = None;
        }
    }

    pub fn record_unallocated_interest_forward_error(&mut self, id: u64, error: String) {
        if let Some(batch) = self
            .unallocated_interest_forward_batches
            .as_mut()
            .and_then(|batches| batches.get_mut(&id))
        {
            batch.last_error = Some(error);
        }
    }

    /// Assign a treasury only to receipts that have not begun a transfer. A
    /// destination change after a receipt is on the ledger is forbidden.
    pub fn set_interest_treasury(
        &mut self,
        treasury: Option<Principal>,
    ) -> Result<(), StabilityPoolError> {
        let has_started = self
            .unallocated_interest_forward_batches
            .as_ref()
            .map(|batches| {
                batches.values().any(|batch| {
                    !batch.treasury_recorded
                        && batch.treasury.is_some()
                        && batch.treasury != treasury
                })
            })
            .unwrap_or(false);
        if has_started {
            return Err(StabilityPoolError::LedgerTransferFailed {
                reason: "cannot change interest treasury while a forward is pending".to_string(),
            });
        }
        self.interest_treasury = treasury;
        if let Some(treasury) = treasury {
            if let Some(batches) = self.unallocated_interest_forward_batches.as_mut() {
                for batch in batches.values_mut() {
                    if !batch.treasury_recorded && batch.transfer_block_index.is_none() {
                        batch.treasury = Some(treasury);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn is_admin(&self, caller: &Principal) -> bool {
        self.configuration.authorized_admins.contains(caller)
    }

    // ─── Stablecoin Registry ───

    pub fn register_stablecoin(&mut self, config: StablecoinConfig) {
        let mut config = config;
        normalize_known_stablecoin_transfer_fee(&mut config);
        self.total_stablecoin_balances
            .entry(config.ledger_id)
            .or_insert(0);
        self.stablecoin_registry.insert(config.ledger_id, config);
    }

    pub fn normalize_registered_stablecoin_transfer_fees(&mut self) -> usize {
        let mut corrected = 0;
        for config in self.stablecoin_registry.values_mut() {
            if normalize_known_stablecoin_transfer_fee(config) {
                corrected += 1;
            }
        }
        corrected
    }

    pub fn get_stablecoin_config(&self, ledger: &Principal) -> Option<&StablecoinConfig> {
        self.stablecoin_registry.get(ledger)
    }

    pub fn is_accepted_stablecoin(&self, ledger: &Principal) -> bool {
        self.stablecoin_registry
            .get(ledger)
            .map(|c| c.is_active)
            .unwrap_or(false)
    }

    /// Get cached virtual prices (empty if None for upgrade compat).
    pub fn virtual_prices(&self) -> &BTreeMap<Principal, u128> {
        static EMPTY: std::sync::LazyLock<BTreeMap<Principal, u128>> =
            std::sync::LazyLock::new(BTreeMap::new);
        self.cached_virtual_prices.as_ref().unwrap_or(&EMPTY)
    }

    // ─── Collateral Registry ───

    /// Keep the ledger metadata for historical payouts. Never rewrite deposit
    /// preferences or receipts used to settle already accepted liquidations.
    pub fn retire_ckdoge(&mut self) {
        if let Some(info) = self.collateral_registry.get_mut(&ckdoge_collateral()) {
            info.status = CollateralStatus::Deprecated;
        }
    }

    pub fn register_collateral(&mut self, info: CollateralInfo) {
        self.collateral_registry.insert(info.ledger_id, info);
    }

    pub fn register_chain_collateral_sentinel(&mut self, sentinel: Principal) {
        self.chain_collateral_sentinels
            .get_or_insert_with(BTreeSet::new)
            .insert(sentinel);
    }

    pub fn register_chain_collateral(
        &mut self,
        chain_id: u32,
        symbol: String,
        decimals: u8,
    ) -> Result<Principal, StabilityPoolError> {
        let sentinel = chain_collateral_sentinel(chain_id);
        self.register_collateral(CollateralInfo {
            ledger_id: sentinel,
            symbol,
            decimals,
            status: CollateralStatus::Active,
        });
        self.register_chain_collateral_sentinel(sentinel);
        Ok(sentinel)
    }

    pub fn is_chain_collateral_sentinel(&self, collateral_type: &Principal) -> bool {
        self.chain_collateral_sentinels
            .as_ref()
            .map(|s| s.contains(collateral_type))
            .unwrap_or(false)
    }

    /// Native/off-IC collateral cannot be paid out by an ICRC ledger transfer.
    /// Today XRP is the only such collateral in the SP registry. It is opt-in by
    /// stored payout address rather than opt-out by default.
    pub fn collateral_requires_payout_address(&self, collateral_type: &Principal) -> bool {
        // Gate strictly on the native-XRP synthetic principal identity. XRP is
        // registered in the SP under `xrp_collateral_principal()`, so this is
        // exact. A symbol heuristic ("XRP") would misclassify any future
        // chain-registered collateral that happens to carry the XRP symbol
        // (e.g. bridged XRP on an EVM sidechain): it would route a CFX-style
        // sentinel opt-in through the payout-address branch and silently break
        // that depositor's absorption. Identity-only avoids that hazard.
        *collateral_type == rumi_protocol_backend::state::xrp_collateral_principal()
    }

    pub fn native_payout_address(
        &self,
        user: &Principal,
        collateral_type: &Principal,
    ) -> Option<String> {
        self.deposits
            .get(user)
            .and_then(|pos| pos.native_payout_addresses.as_ref())
            .and_then(|addresses| addresses.get(collateral_type).cloned())
    }

    pub fn native_payout_destination_tag(
        &self,
        user: &Principal,
        collateral_type: &Principal,
    ) -> Option<u32> {
        self.deposits
            .get(user)
            .and_then(|pos| pos.native_payout_destination_tags.as_ref())
            .and_then(|tags| tags.get(collateral_type).copied())
    }

    pub fn ensure_icrc_claimable_collateral(
        &self,
        collateral_type: &Principal,
    ) -> Result<(), StabilityPoolError> {
        if self.collateral_requires_payout_address(collateral_type) {
            return Err(StabilityPoolError::PayoutAddressRequired {
                collateral: *collateral_type,
            });
        }
        Ok(())
    }

    pub fn get_claimable_icrc_collateral_gains(
        &self,
        user: &Principal,
    ) -> BTreeMap<Principal, u64> {
        self.get_collateral_gains(user)
            .into_iter()
            .filter(|(collateral, amount)| {
                *amount > 0 && self.ensure_icrc_claimable_collateral(collateral).is_ok()
            })
            .collect()
    }

    /// Unified opt-in check across all collateral models:
    /// - XRP-style native collateral opts in by storing a payout address.
    /// - CFX-style chain collateral opts in via the sentinel set.
    /// - Normal ICP collateral is opt-out by default.
    fn position_opted_in_for(&self, pos: &DepositPosition, collateral_type: &Principal) -> bool {
        if self.collateral_requires_payout_address(collateral_type) {
            return pos
                .native_payout_addresses
                .as_ref()
                .map(|addresses| addresses.contains_key(collateral_type))
                .unwrap_or(false);
        }
        if self.is_chain_collateral_sentinel(collateral_type) {
            return pos.is_opted_in_for_chain(collateral_type);
        }
        pos.is_opted_in(collateral_type)
    }

    // ─── Deposits ───

    pub fn add_deposit(&mut self, user: Principal, token_ledger: Principal, amount: u64) {
        self.add_deposit_at(user, token_ledger, amount, ic_cdk::api::time());
    }

    /// Add a deposit using an explicit timestamp, so state transitions remain
    /// usable by tests and other off-canister callers.
    pub fn add_deposit_at(
        &mut self,
        user: Principal,
        token_ledger: Principal,
        amount: u64,
        now_ns: u64,
    ) {
        let position = self
            .deposits
            .entry(user)
            .or_insert_with(|| DepositPosition::new(now_ns));
        *position
            .stablecoin_balances
            .entry(token_ledger)
            .or_insert(0) += amount;
        *self
            .total_stablecoin_balances
            .entry(token_ledger)
            .or_insert(0) += amount;
    }

    /// Distribute icUSD interest revenue to eligible icUSD-holding depositors.
    /// Called by the backend after minting interest to the pool canister.
    ///
    /// Interest is distributed pro-rata based on each depositor's **icUSD balance
    /// only** (computed via `DepositPosition::icusd_value`). Depositors who hold
    /// only 3USD, ckUSDC, or ckUSDT do not earn from this stream (they still
    /// absorb liquidations pro-rata via the separate `compute_token_draw` path,
    /// but the protocol's borrowing-interest yield goes to icUSD holders only).
    ///
    /// When `collateral_type` is provided, depositors who have opted out of that
    /// collateral are excluded from the distribution (they should not earn
    /// interest from vaults backed by collateral they've opted out of).
    ///
    /// If no eligible depositor holds icUSD when this is called, the function
    /// records no credit. The mint remains in the canister's ICRC-1 balance and
    /// requires an explicit operator reconciliation policy; assigning it to a
    /// later depositor would create an unjustified windfall.
    pub fn distribute_interest_revenue(
        &mut self,
        token_ledger: Principal,
        amount: u64,
        collateral_type: Option<Principal>,
    ) {
        if amount == 0 {
            return;
        }

        let decimals = self
            .stablecoin_registry
            .get(&token_ledger)
            .map(|c| c.decimals)
            .unwrap_or(8);

        // Only icUSD-denominated balances earn the interest stream.
        // 3USD, ckUSDC, ckUSDT depositors still participate in liquidations
        // pro-rata but no longer earn the interest distribution.
        let holders: Vec<(Principal, u64)> = self
            .deposits
            .iter()
            .filter_map(|(p, pos)| {
                let icusd_value = pos.icusd_value(&self.stablecoin_registry);
                if icusd_value == 0 {
                    return None;
                }
                // If we know the collateral source, skip opted-out depositors
                if let Some(ct) = &collateral_type {
                    if !self.position_opted_in_for(pos, ct) {
                        return None;
                    }
                }
                Some((*p, icusd_value))
            })
            .collect();

        let eligible_total: u64 = holders.iter().map(|(_, b)| *b).sum();
        if eligible_total == 0 {
            log!(
                INFO,
                "WARN distribute_interest_revenue: {} of token {} received but no eligible icUSD depositor exists; explicit reconciliation required",
                amount,
                token_ledger,
            );
            return;
        }

        let mut distributed: u64 = 0;
        let mut first_eligible: Option<Principal> = None;

        for (principal, balance) in &holders {
            if first_eligible.is_none() {
                first_eligible = Some(*principal);
            }
            let credit = (amount as u128 * *balance as u128 / eligible_total as u128) as u64;
            if credit > 0 {
                if let Some(pos) = self.deposits.get_mut(principal) {
                    *pos.stablecoin_balances.entry(token_ledger).or_insert(0) += credit;
                    *pos.total_interest_earned_e8s.get_or_insert(0) +=
                        normalize_to_e8s(credit, decimals);
                }
                distributed += credit;
            }
        }

        // Assign rounding dust to first eligible depositor
        let dust = amount.saturating_sub(distributed);
        if dust > 0 {
            if let Some(first) = first_eligible {
                if let Some(pos) = self.deposits.get_mut(&first) {
                    *pos.stablecoin_balances.entry(token_ledger).or_insert(0) += dust;
                    *pos.total_interest_earned_e8s.get_or_insert(0) +=
                        normalize_to_e8s(dust, decimals);
                }
            }
        }

        // Update aggregate totals
        *self
            .total_stablecoin_balances
            .entry(token_ledger)
            .or_insert(0) += amount;
        *self.total_interest_received_e8s.get_or_insert(0) += normalize_to_e8s(amount, decimals);
    }

    /// True when at least one icUSD depositor is eligible for interest from the
    /// supplied source collateral. This is intentionally the same predicate as
    /// `distribute_interest_revenue`, so an unallocated payment is routed to
    /// treasury only when no payout recipient exists at receipt time.
    pub fn has_eligible_interest_recipient(&self, collateral_type: Option<&Principal>) -> bool {
        self.deposits.values().any(|pos| {
            pos.icusd_value(&self.stablecoin_registry) > 0
                && collateral_type
                    .map(|ct| self.position_opted_in_for(pos, ct))
                    .unwrap_or(true)
        })
    }

    /// Maintains the legacy rolling cache for compatibility only. New replay
    /// decisions are made exclusively from the permanent stable receipt map.
    pub fn record_interest_mint_legacy_cache(&mut self, source_mint_block: u64) {
        let blocks = self
            .processed_interest_mint_blocks
            .get_or_insert_with(BTreeSet::new);
        blocks.insert(source_mint_block);
        let high = self
            .processed_interest_mint_block_high_watermark
            .map_or(source_mint_block, |previous| {
                previous.max(source_mint_block)
            });
        self.processed_interest_mint_block_high_watermark = Some(high);
        let floor = high.saturating_sub(MAX_PROCESSED_INTEREST_MINT_BLOCKS as u64 - 1);
        while blocks.first().is_some_and(|oldest| *oldest < floor) {
            if let Some(oldest) = blocks.first().copied() {
                blocks.remove(&oldest);
            }
        }
    }

    pub fn legacy_interest_mint_receipt_rows(&self) -> (Option<u64>, Vec<(u64, InterestMintReceipt)>) {
        let mut floor = self.processed_interest_mint_block_high_watermark;
        if let Some(blocks) = &self.processed_interest_mint_blocks { floor = blocks.iter().copied().chain(floor).max(); }
        let mut rows = Vec::new();
        if let Some(blocks) = &self.processed_interest_mint_blocks {
            for block in blocks { rows.push((*block, InterestMintReceipt { payload: None, disposition: InterestMintReceiptDisposition::LegacyUnknown })); }
        }
        if let Some(batches) = &self.unallocated_interest_forward_batches {
            for (batch_id, batch) in batches {
                for block in &batch.source_mint_blocks {
                    floor = Some(floor.map_or(*block, |old: u64| old.max(*block)));
                    rows.push((*block, InterestMintReceipt { payload: None, disposition: InterestMintReceiptDisposition::LegacyUnknownForward(*batch_id) }));
                }
            }
        }
        if let Some(index) = &self.unallocated_interest_mint_index {
            for (block, batch_id) in index {
                floor = Some(floor.map_or(*block, |old: u64| old.max(*block)));
                rows.push((*block, InterestMintReceipt { payload: None, disposition: InterestMintReceiptDisposition::LegacyUnknownForward(*batch_id) }));
            }
        }
        (floor, rows)
    }

    pub fn set_legacy_interest_mint_receipt_floor(&mut self, through: Option<u64>) {
        self.legacy_interest_mint_receipt_floor = Some(LegacyInterestMintReceiptFloor { through });
    }

    pub fn process_withdrawal(
        &mut self,
        user: Principal,
        token_ledger: Principal,
        amount: u64,
    ) -> Result<(), StabilityPoolError> {
        let position = self
            .deposits
            .get_mut(&user)
            .ok_or(StabilityPoolError::NoPositionFound)?;

        let balance = position
            .stablecoin_balances
            .get(&token_ledger)
            .copied()
            .unwrap_or(0);
        if balance < amount {
            return Err(StabilityPoolError::InsufficientBalance {
                token: token_ledger,
                required: amount,
                available: balance,
            });
        }

        // Safe subtraction: unwrap is justified for per-user balance (we just checked it exists
        // with balance >= amount above), but use saturating_sub for aggregate to be defensive.
        *position.stablecoin_balances.get_mut(&token_ledger).unwrap() -= amount;
        if let Some(total) = self.total_stablecoin_balances.get_mut(&token_ledger) {
            *total = total.saturating_sub(amount);
        }

        // Clean up zero balances
        if position.stablecoin_balances.get(&token_ledger) == Some(&0) {
            position.stablecoin_balances.remove(&token_ledger);
        }
        if position.is_empty() {
            self.deposits.remove(&user);
        }
        Ok(())
    }

    /// Proportionally debit a token balance across all depositors who hold it.
    ///
    /// **Not used by the liquidation flow.** The SP-001 fix (audit 2026-04-22-28e9896)
    /// removed this helper from `execute_single_liquidation`'s orchestration because
    /// it caused a double-deduction against `process_liquidation_gains_at`.
    ///
    /// Retained as an emergency operator tool for scenarios where token balances
    /// have been destroyed outside of a normal liquidation flow (e.g., a ledger
    /// migration quirk or an external reconciliation). `correct_balance` is the
    /// per-depositor-targeted analogue for surgical corrections.
    pub fn deduct_burned_lp_from_balances(&mut self, token_ledger: Principal, burned_amount: u64) {
        let total = self
            .total_stablecoin_balances
            .get(&token_ledger)
            .copied()
            .unwrap_or(0);
        if total == 0 || burned_amount == 0 {
            return;
        }
        let actual_deduct = burned_amount.min(total);

        // Distribute proportionally across depositors
        let depositors: Vec<(Principal, u64)> = self
            .deposits
            .iter()
            .filter_map(|(p, pos)| {
                let bal = pos
                    .stablecoin_balances
                    .get(&token_ledger)
                    .copied()
                    .unwrap_or(0);
                if bal > 0 {
                    Some((*p, bal))
                } else {
                    None
                }
            })
            .collect();

        let mut total_deducted = 0u64;
        for (principal, user_bal) in &depositors {
            let user_share = (*user_bal as u128 * actual_deduct as u128 / total as u128) as u64;
            let user_share = user_share.min(*user_bal);
            if let Some(pos) = self.deposits.get_mut(principal) {
                if let Some(bal) = pos.stablecoin_balances.get_mut(&token_ledger) {
                    *bal = bal.saturating_sub(user_share);
                }
            }
            total_deducted += user_share;
        }

        // Assign rounding dust to largest holder to prevent aggregate/individual drift
        let dust = actual_deduct.saturating_sub(total_deducted);
        if dust > 0 {
            if let Some(largest_p) = depositors
                .iter()
                .max_by_key(|(_, bal)| *bal)
                .map(|(p, _)| *p)
            {
                if let Some(pos) = self.deposits.get_mut(&largest_p) {
                    if let Some(bal) = pos.stablecoin_balances.get_mut(&token_ledger) {
                        *bal = bal.saturating_sub(dust);
                    }
                }
                total_deducted += dust;
            }
        }

        if let Some(agg) = self.total_stablecoin_balances.get_mut(&token_ledger) {
            *agg = agg.saturating_sub(total_deducted);
        }
    }

    /// Inverse of `deduct_burned_lp_from_balances`: proportionally credit a token
    /// balance back to depositors.
    ///
    /// **Not used by the liquidation flow.** After the SP-001 fix removed the
    /// pre-deduct pattern, there are no rollback sites that need this function.
    /// Retained as the symmetric operator tool alongside `deduct_burned_lp_from_balances`.
    pub fn credit_tokens_to_pool(&mut self, token_ledger: Principal, amount: u64) {
        if amount == 0 {
            return;
        }
        // Add back to aggregate
        *self
            .total_stablecoin_balances
            .entry(token_ledger)
            .or_insert(0) += amount;

        // Distribute proportionally across depositors who hold this token
        let holders: Vec<(Principal, u64)> = self
            .deposits
            .iter()
            .filter_map(|(p, pos)| {
                let bal = pos
                    .stablecoin_balances
                    .get(&token_ledger)
                    .copied()
                    .unwrap_or(0);
                if bal > 0 {
                    Some((*p, bal))
                } else {
                    None
                }
            })
            .collect();

        if holders.is_empty() {
            // Edge case: no holders, credit to first depositor
            if let Some((first_p, _)) = self.deposits.iter().next() {
                let first_p = *first_p;
                if let Some(pos) = self.deposits.get_mut(&first_p) {
                    *pos.stablecoin_balances.entry(token_ledger).or_insert(0) += amount;
                }
            }
            return;
        }

        let holder_total: u64 = holders.iter().map(|(_, b)| *b).sum();
        let mut credited = 0u64;
        for (principal, bal) in &holders {
            let share = (amount as u128 * *bal as u128 / holder_total as u128) as u64;
            if let Some(pos) = self.deposits.get_mut(principal) {
                *pos.stablecoin_balances.entry(token_ledger).or_insert(0) += share;
            }
            credited += share;
        }

        // Assign dust to first holder
        let dust = amount.saturating_sub(credited);
        if dust > 0 {
            if let Some((first_p, _)) = holders.first() {
                if let Some(pos) = self.deposits.get_mut(first_p) {
                    *pos.stablecoin_balances.entry(token_ledger).or_insert(0) += dust;
                }
            }
        }
    }

    // ─── Collateral Gains ───

    pub fn get_collateral_gains(&self, user: &Principal) -> BTreeMap<Principal, u64> {
        self.deposits
            .get(user)
            .map(|p| p.collateral_gains.clone())
            .unwrap_or_default()
    }

    pub fn mark_gains_claimed(
        &mut self,
        user: &Principal,
        collateral_ledger: &Principal,
        amount: u64,
    ) {
        if let Some(position) = self.deposits.get_mut(user) {
            if let Some(gains) = position.collateral_gains.get_mut(collateral_ledger) {
                *gains = gains.saturating_sub(amount);
                if *gains == 0 {
                    position.collateral_gains.remove(collateral_ledger);
                }
            }
            *position
                .total_claimed_gains
                .entry(*collateral_ledger)
                .or_insert(0) += amount;
        }
    }

    pub fn mark_cfx_claimed(&mut self, user: &Principal, chain_sentinel: &Principal, amount: u128) {
        if let Some(position) = self.deposits.get_mut(user) {
            if let Some(claims) = position.cfx_claims.as_mut() {
                if let Some(gains) = claims.get_mut(chain_sentinel) {
                    *gains = gains.saturating_sub(amount);
                    if *gains == 0 {
                        claims.remove(chain_sentinel);
                    }
                }
            }
        }
    }

    pub fn record_chain_claim_source(
        &mut self,
        vault_id: u64,
        chain_sentinel: Principal,
        claim_id: u64,
        amount_native: u128,
    ) -> Result<(), StabilityPoolError> {
        if amount_native == 0 {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id,
                reason: "invalid zero backend chain claim source".to_string(),
            });
        }
        self.ensure_chain_claim_source_available(vault_id, chain_sentinel, claim_id)?;
        self.chain_claim_sources.get_or_insert_with(BTreeMap::new)
            .entry(chain_sentinel).or_default()
            .push(ChainClaimSource { claim_id, remaining_native: amount_native });
        Ok(())
    }

    pub(crate) fn ensure_chain_claim_source_available(
        &self,
        vault_id: u64,
        chain_sentinel: Principal,
        claim_id: u64,
    ) -> Result<(), StabilityPoolError> {
        let duplicate = self
            .chain_claim_sources
            .as_ref()
            .and_then(|sources| sources.get(&chain_sentinel))
            .is_some_and(|sources| sources.iter().any(|source| source.claim_id == claim_id));
        if duplicate {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id,
                reason: "duplicate backend chain claim source".to_string(),
            });
        }
        Ok(())
    }

    /// Restore a consumed backend source and the matching depositor claim as
    /// one checked operation. Existing sources are incremented; absent sources
    /// are recreated for rollback/recovery. Both additions are preflighted.
    pub fn restore_chain_claim_and_depositor_claim(
        &mut self,
        vault_id: u64,
        chain_sentinel: Principal,
        claim_id: u64,
        claimant: Principal,
        amount_native: u128,
    ) -> Result<(), StabilityPoolError> {
        let fail = |reason: &str| StabilityPoolError::LiquidationFailed {
            vault_id,
            reason: reason.to_string(),
        };
        if amount_native == 0 || !self.is_chain_collateral_sentinel(&chain_sentinel) {
            return Err(fail("invalid CFX claim source restore"));
        }
        let matching: Vec<(usize, u128)> = self.chain_claim_sources.as_ref()
            .and_then(|sources| sources.get(&chain_sentinel))
            .map(|sources| sources.iter().enumerate()
                .filter(|(_, source)| source.claim_id == claim_id)
                .map(|(index, source)| (index, source.remaining_native))
                .collect())
            .unwrap_or_default();
        if matching.len() > 1 {
            return Err(fail("duplicate CFX claim sources already exist"));
        }
        let restored_source_amount = matching.first()
            .map(|(_, remaining)| remaining.checked_add(amount_native))
            .unwrap_or(Some(amount_native))
            .ok_or_else(|| fail("CFX claim source restore overflow"))?;
        let current_claim = self.deposits.get(&claimant)
            .and_then(|position| position.cfx_claims.as_ref())
            .and_then(|claims| claims.get(&chain_sentinel)).copied().unwrap_or(0);
        let restored_claim = current_claim.checked_add(amount_native)
            .ok_or_else(|| fail("depositor CFX claim restore overflow"))?;

        // All validation and checked arithmetic is complete before either side
        // of the source/claim pair changes.
        let sources = self.chain_claim_sources.get_or_insert_with(BTreeMap::new)
            .entry(chain_sentinel).or_default();
        if let Some((index, _)) = matching.first() {
            sources[*index].remaining_native = restored_source_amount;
        } else {
            sources.push(ChainClaimSource {
                claim_id,
                remaining_native: restored_source_amount,
            });
        }
        self.deposits.entry(claimant).or_insert_with(|| DepositPosition::new(0))
            .cfx_claims.get_or_insert_with(BTreeMap::new)
            .insert(chain_sentinel, restored_claim);
        Ok(())
    }

    pub fn pending_chain_absorb_count(&self) -> usize {
        self.pending_chain_absorbs
            .as_ref()
            .map(|m| m.len())
            .unwrap_or(0)
    }

    pub fn has_pending_chain_absorbs(&self) -> bool {
        self.pending_chain_absorb_count() > 0
    }

    pub fn pending_native_xrp_absorb_count(&self) -> usize {
        self.pending_native_xrp_absorbs
            .as_ref()
            .map(|m| m.len())
            .unwrap_or(0)
    }

    pub fn has_pending_native_xrp_absorbs(&self) -> bool {
        self.pending_native_xrp_absorb_count() > 0
    }

    pub fn has_pending_pool_absorbs(&self) -> bool {
        self.has_pending_chain_absorbs()
            || self.has_pending_native_xrp_absorbs()
            || self.pending_three_usd_absorb_count() > 0
            || self.has_pending_ordinary_liquidations()
    }

    pub fn pending_three_usd_absorb_count(&self) -> usize {
        self.pending_three_usd_absorbs
            .as_ref()
            .map_or(0, BTreeMap::len)
    }

    /// Bounded keyset inventory of pending intents followed by completed IDs.
    /// Completed absorb result details are not stored by this canister.
    pub fn three_usd_absorb_inventory_page(
        &self,
        after: Option<ThreeUsdAbsorbInventoryCursor>,
        limit: u16,
    ) -> ThreeUsdAbsorbInventoryPage {
        use std::ops::Bound::{Excluded, Unbounded};
        let limit = limit.clamp(1, MAX_THREE_USD_ABSORB_INVENTORY_PAGE);
        let target = usize::from(limit) + 1;
        let mut entries = Vec::with_capacity(target);
        let pending = self.pending_three_usd_absorbs.as_ref();
        let completed = self.completed_three_usd_absorbs.as_ref();
        let completed_stage = matches!(
            after,
            Some(ThreeUsdAbsorbInventoryCursor::AfterCompletedAbsorbId(_))
        );

        if !completed_stage {
            let after_vault = match &after {
                Some(ThreeUsdAbsorbInventoryCursor::AfterPendingVaultId(id)) => Some(id),
                _ => None,
            };
            if let Some(rows) = pending {
                let iter: Box<dyn Iterator<Item = (&u64, &ThreeUsdReserveAbsorbIntent)>> =
                    match after_vault {
                        Some(id) => Box::new(rows.range((Excluded(id), Unbounded))),
                        None => Box::new(rows.iter()),
                    };
                entries.extend(
                    iter.take(target)
                        .map(|(_, row)| ThreeUsdAbsorbInventoryEntry::Pending(row.clone())),
                );
            }
        }

        if entries.len() < target {
            let after_absorb = match &after {
                Some(ThreeUsdAbsorbInventoryCursor::AfterCompletedAbsorbId(id)) => Some(id),
                _ => None,
            };
            if let Some(ids) = completed {
                let iter: Box<dyn Iterator<Item = &u64>> = match after_absorb {
                    Some(id) => Box::new(ids.range((Excluded(id), Unbounded))),
                    None => Box::new(ids.iter()),
                };
                entries.extend(
                    iter.take(target - entries.len())
                        .map(|id| ThreeUsdAbsorbInventoryEntry::CompletedAbsorbId(*id)),
                );
            }
        }

        let has_more = entries.len() > usize::from(limit);
        entries.truncate(usize::from(limit));
        let next_cursor = if has_more {
            entries.last().map(|entry| match entry {
                ThreeUsdAbsorbInventoryEntry::Pending(intent) => {
                    ThreeUsdAbsorbInventoryCursor::AfterPendingVaultId(intent.vault_id)
                }
                ThreeUsdAbsorbInventoryEntry::CompletedAbsorbId(id) => {
                    ThreeUsdAbsorbInventoryCursor::AfterCompletedAbsorbId(*id)
                }
            })
        } else {
            None
        };
        ThreeUsdAbsorbInventoryPage {
            entries,
            next_cursor,
            pending_count: pending.map_or(0, |rows| rows.len() as u64),
            completed_id_count: completed.map_or(0, |ids| ids.len() as u64),
            completed_id_retention_limit: MAX_COMPLETED_THREE_USD_ABSORBS as u64,
            completed_rows_retain_ids_only: true,
        }
    }

    /// Return a fair bounded page of pending 3USD intents and persist the next
    /// round-robin position so a held low-key prefix cannot starve later rows.
    pub fn take_pending_three_usd_absorb_page(
        &mut self,
        limit: usize,
    ) -> Vec<ThreeUsdReserveAbsorbIntent> {
        let Some(rows) = self.pending_three_usd_absorbs.as_ref() else {
            self.three_usd_absorb_recovery_cursor = None;
            return Vec::new();
        };
        if rows.is_empty() || limit == 0 {
            return Vec::new();
        }
        let cursor = self.three_usd_absorb_recovery_cursor;
        let mut selected: Vec<_> = rows
            .iter()
            .filter(|(vault_id, _)| cursor.is_none_or(|last| **vault_id > last))
            .take(limit)
            .map(|(vault_id, intent)| (*vault_id, intent.clone()))
            .collect();
        if selected.len() < limit {
            let remaining = limit - selected.len();
            selected.extend(
                rows.iter()
                    .take(remaining)
                    .map(|(vault_id, intent)| (*vault_id, intent.clone())),
            );
        }
        self.three_usd_absorb_recovery_cursor = selected.last().map(|(vault_id, _)| *vault_id);
        selected.into_iter().map(|(_, intent)| intent).collect()
    }

    pub fn get_pending_three_usd_absorb(
        &self,
        vault_id: u64,
    ) -> Option<ThreeUsdReserveAbsorbIntent> {
        self.pending_three_usd_absorbs
            .as_ref()
            .and_then(|pending| pending.get(&vault_id))
            .cloned()
    }

    /// Saved requests from a populated snapshot stay recoverable, but a
    /// pre-dispatch pull may use the uncommitted 3USD books only when this is
    /// the sole pending request.
    pub fn is_unique_pending_three_usd_absorb(&self, intent: &ThreeUsdReserveAbsorbIntent) -> bool {
        self.pending_three_usd_absorbs.as_ref().is_some_and(|pending| {
            pending.len() == 1 && pending.get(&intent.vault_id) == Some(intent)
        })
    }

    /// Reuse an existing request for this vault or reserve a monotonic id for
    /// the exact tuple that will be sent to the backend. Existing rows win so
    /// ambiguous backend replies cannot be retried with freshly calculated
    /// amount/debt arguments.
    pub fn prepare_three_usd_absorb(
        &mut self,
        vault_id: u64,
        debt_e8s: u64,
        amount: u64,
        ledger: Principal,
        collateral_type: Principal,
        collateral_price_e8s: u64,
    ) -> Result<ThreeUsdReserveAbsorbIntent, StabilityPoolError> {
        if let Some(existing) = self.get_pending_three_usd_absorb(vault_id) {
            return Ok(existing);
        }
        // Depositor balances are not reserved until a saved absorb settles.
        // A second vault must not draw against the same unchanged 3USD books
        // while the first pull or collateral payout is unresolved. Recovery of
        // the original vault keeps its immutable request above.
        if self.pending_three_usd_absorb_count() > 0 {
            return Err(StabilityPoolError::SystemBusy);
        }

        let absorb_id = self.next_three_usd_absorb_id.unwrap_or(1);
        let next_id = absorb_id
            .checked_add(1)
            .ok_or(StabilityPoolError::SystemBusy)?;
        let collateral_ledger = self.collateral_registry.get(&collateral_type).map(|info| info.ledger_id);
        let intent = ThreeUsdReserveAbsorbIntent {
            absorb_id,
            vault_id,
            debt_e8s,
            amount,
            ledger,
            collateral_type: Some(collateral_type),
            collateral_ledger,
            collateral_price_e8s: Some(collateral_price_e8s),
        };
        self.pending_three_usd_absorbs
            .get_or_insert_with(BTreeMap::new)
            .insert(vault_id, intent.clone());
        self.next_three_usd_absorb_id = Some(next_id);
        Ok(intent)
    }

    pub fn clear_pending_three_usd_absorb(&mut self, vault_id: u64) {
        if let Some(pending) = self.pending_three_usd_absorbs.as_mut() {
            pending.remove(&vault_id);
        }
    }

    pub fn complete_three_usd_absorb(&mut self, vault_id: u64, absorb_id: u64) {
        let matches_pending = self
            .get_pending_three_usd_absorb(vault_id)
            .is_some_and(|intent| intent.absorb_id == absorb_id);
        if !matches_pending {
            return;
        }
        self.clear_pending_three_usd_absorb(vault_id);
        let completed = self
            .completed_three_usd_absorbs
            .get_or_insert_with(BTreeSet::new);
        completed.insert(absorb_id);
        while completed.len() > MAX_COMPLETED_THREE_USD_ABSORBS {
            if let Some(oldest) = completed.iter().next().copied() {
                completed.remove(&oldest);
            }
        }
    }

    pub fn pending_ordinary_liquidation_count(&self) -> usize {
        self.pending_ordinary_liquidations
            .as_ref()
            .map_or(0, BTreeMap::len)
    }

    pub fn has_pending_ordinary_liquidations(&self) -> bool {
        self.pending_ordinary_liquidation_count() > 0
    }

    pub fn get_pending_ordinary_liquidation(
        &self,
        request_id: &[u8; 32],
    ) -> Option<crate::ordinary_liquidation::OrdinaryLiquidationIntent> {
        self.pending_ordinary_liquidations
            .as_ref()
            .and_then(|pending| pending.get(request_id))
            .cloned()
    }

    pub fn get_completed_ordinary_liquidation(
        &self,
        request_id: &[u8; 32],
    ) -> Option<crate::ordinary_liquidation::OrdinaryLiquidationTombstone> {
        self.completed_ordinary_liquidations
            .as_ref()
            .and_then(|completed| completed.get(request_id))
            .cloned()
    }

    pub fn get_pending_ordinary_liquidation_for_vault(
        &self,
        vault_id: u64,
    ) -> Option<crate::ordinary_liquidation::OrdinaryLiquidationIntent> {
        let request_id = self
            .ordinary_liquidation_vault_index
            .as_ref()
            .and_then(|index| index.get(&vault_id).copied());
        request_id
            .and_then(|request_id| self.get_pending_ordinary_liquidation(&request_id))
            .or_else(|| {
                self.pending_ordinary_liquidations
                    .as_ref()
                    .and_then(|pending| pending.values().find(|intent| intent.vault_id == vault_id))
                    .cloned()
            })
    }

    pub fn allocate_ordinary_request_id(&mut self, vault_id: u64) -> Result<[u8; 32], StabilityPoolError> {
        let mut nonce = self.next_ordinary_liquidation_nonce.unwrap_or(1);
        loop {
            let request_id = crate::ordinary_liquidation::ordinary_request_id(vault_id, nonce);
            let occupied = self
                .pending_ordinary_liquidations
                .as_ref()
                .is_some_and(|pending| pending.contains_key(&request_id))
                || self
                    .completed_ordinary_liquidations
                    .as_ref()
                    .is_some_and(|completed| completed.contains_key(&request_id));
            let next = nonce.checked_add(1).ok_or(StabilityPoolError::SystemBusy)?;
            self.next_ordinary_liquidation_nonce = Some(next);
            if !occupied {
                return Ok(request_id);
            }
            nonce = next;
        }
    }

    pub fn admit_ordinary_liquidation(
        &mut self,
        intent: crate::ordinary_liquidation::OrdinaryLiquidationIntent,
    ) -> Result<crate::ordinary_liquidation::OrdinaryLiquidationIntent, StabilityPoolError> {
        if let Some(existing) = self.get_pending_ordinary_liquidation(&intent.request_id) {
            let same_identity = existing.vault_id == intent.vault_id
                && existing.collateral_type == intent.collateral_type
                && existing.payment == intent.payment
                && existing.stable_ledger == intent.stable_ledger
                && existing.stable_decimals == intent.stable_decimals
                && existing.requested_debt_e8s == intent.requested_debt_e8s
                && existing.max_gross_raw == intent.max_gross_raw
                && existing.participant_snapshot == intent.participant_snapshot;
            return if same_identity {
                Ok(existing)
            } else {
                Err(StabilityPoolError::SystemBusy)
            };
        }
        if self.get_completed_ordinary_liquidation(&intent.request_id).is_some()
            || self.pending_ordinary_liquidation_count() > 0
            || self.has_pending_chain_absorbs()
            || self.has_pending_native_xrp_absorbs()
            || self.pending_three_usd_absorb_count() > 0
        {
            return Err(StabilityPoolError::SystemBusy);
        }
        if self.pending_ordinary_liquidation_count() >= MAX_PENDING_ORDINARY_LIQUIDATIONS {
            return Err(StabilityPoolError::SystemBusy);
        }
        self.pending_ordinary_liquidations
            .get_or_insert_with(BTreeMap::new)
            .insert(intent.request_id, intent.clone());
        self.ordinary_liquidation_vault_index
            .get_or_insert_with(BTreeMap::new)
            .insert(intent.vault_id, intent.request_id);
        Ok(intent)
    }

    pub fn update_ordinary_liquidation<F>(
        &mut self,
        request_id: [u8; 32],
        expected_phase: Option<crate::ordinary_liquidation::OrdinaryLiquidationPhase>,
        update: F,
    ) -> Result<crate::ordinary_liquidation::OrdinaryLiquidationIntent, StabilityPoolError>
    where
        F: FnOnce(&mut crate::ordinary_liquidation::OrdinaryLiquidationIntent),
    {
        self.update_ordinary_liquidation_at(request_id, expected_phase, ic_cdk::api::time(), update)
    }

    pub fn update_ordinary_liquidation_at<F>(
        &mut self,
        request_id: [u8; 32],
        expected_phase: Option<crate::ordinary_liquidation::OrdinaryLiquidationPhase>,
        now_ns: u64,
        update: F,
    ) -> Result<crate::ordinary_liquidation::OrdinaryLiquidationIntent, StabilityPoolError>
    where
        F: FnOnce(&mut crate::ordinary_liquidation::OrdinaryLiquidationIntent),
    {
        let current = self
            .get_pending_ordinary_liquidation(&request_id)
            .ok_or(StabilityPoolError::SystemBusy)?;
        if expected_phase.is_some_and(|phase| current.phase != phase) {
            return Err(StabilityPoolError::SystemBusy);
        }
        let mut next = current;
        update(&mut next);
        next.updated_at_ns = now_ns;
        self.pending_ordinary_liquidations
            .get_or_insert_with(BTreeMap::new)
            .insert(request_id, next.clone());
        Ok(next)
    }

    pub fn clear_pending_ordinary_liquidation(&mut self, request_id: &[u8; 32]) -> bool {
        let Some(intent) = self
            .pending_ordinary_liquidations
            .as_mut()
            .and_then(|pending| pending.remove(request_id))
        else {
            return false;
        };
        if let Some(index) = self.ordinary_liquidation_vault_index.as_mut() {
            if index.get(&intent.vault_id) == Some(request_id) {
                index.remove(&intent.vault_id);
            }
        }
        true
    }

    pub fn complete_ordinary_liquidation_no_effect(
        &mut self,
        request_id: [u8; 32],
        phase: crate::ordinary_liquidation::OrdinaryLiquidationPhase,
        error_message: String,
        timestamp: u64,
    ) -> Result<LiquidationResult, StabilityPoolError> {
        if let Some(done) = self.get_completed_ordinary_liquidation(&request_id) {
            return Ok(done.result);
        }
        let intent = self
            .get_pending_ordinary_liquidation(&request_id)
            .ok_or(StabilityPoolError::SystemBusy)?;
        if !matches!(
            phase,
            crate::ordinary_liquidation::OrdinaryLiquidationPhase::PaymentNoEffect
                | crate::ordinary_liquidation::OrdinaryLiquidationPhase::Cancelled
        ) {
            return Err(StabilityPoolError::SystemBusy);
        }
        // An approval is an external ledger operation in its own right.  If
        // the later backend pull is authoritatively proven to have had no
        // effect, the approval fee still left the pool canister and must be
        // apportioned exactly once.  Cancellation before approval has no
        // physical outflow and therefore keeps this at zero.
        let approval_fee = if phase
            == crate::ordinary_liquidation::OrdinaryLiquidationPhase::PaymentNoEffect
            && intent.approval_block_index.is_some()
        {
            intent.approval.as_ref().map(|approval| approval.fee_raw).unwrap_or(0)
        } else {
            0
        };
        let debit_allocations = if approval_fee > 0 {
            crate::ordinary_liquidation::allocate_exact_debit(
                &intent.participant_snapshot,
                approval_fee,
            )
            .map_err(|_| StabilityPoolError::SystemBusy)?
        } else {
            Vec::new()
        };
        if approval_fee > 0 {
            for allocation in &debit_allocations {
                let Some(position) = self.deposits.get(&allocation.owner) else {
                    return Err(StabilityPoolError::SystemBusy);
                };
                if position
                    .stablecoin_balances
                    .get(&intent.stable_ledger)
                    .copied()
                    .unwrap_or(0)
                    < allocation.debit_raw
                {
                    return Err(StabilityPoolError::SystemBusy);
                }
            }
            let aggregate = self
                .total_stablecoin_balances
                .get(&intent.stable_ledger)
                .copied()
                .ok_or(StabilityPoolError::SystemBusy)?;
            let next_aggregate = aggregate
                .checked_sub(approval_fee)
                .ok_or(StabilityPoolError::SystemBusy)?;
            for allocation in &debit_allocations {
                let position = self.deposits.get_mut(&allocation.owner).unwrap();
                let balance = position
                    .stablecoin_balances
                    .get_mut(&intent.stable_ledger)
                    .unwrap();
                *balance -= allocation.debit_raw;
                if *balance == 0 {
                    position.stablecoin_balances.remove(&intent.stable_ledger);
                }
            }
            self.total_stablecoin_balances
                .insert(intent.stable_ledger, next_aggregate);
        }
        let stables_consumed = if approval_fee > 0 {
            BTreeMap::from([(intent.stable_ledger, approval_fee)])
        } else {
            BTreeMap::new()
        };
        let result = LiquidationResult {
            vault_id: intent.vault_id,
            stables_consumed: stables_consumed.clone(),
            collateral_gained: 0,
            collateral_type: intent.collateral_type,
            success: false,
            error_message: Some(error_message),
            // The durable request was admitted internally, but no backend
            // payment can remain possible once this terminal no-effect or
            // cancellation tombstone is written. Callers may therefore make
            // a fresh safe attempt.
            admitted: Some(false),
        };
        if approval_fee > 0 {
            let collateral_price_e8s = intent.quote.as_ref().map(|quote| quote.collateral_price_e8s);
            self.record_liquidation_in_history(PoolLiquidationRecord {
                vault_id: intent.vault_id,
                timestamp,
                stables_consumed,
                collateral_gained: 0,
                collateral_type: intent.collateral_type,
                depositors_count: debit_allocations.len() as u64,
                collateral_price_e8s,
            });
        }
        self.clear_pending_ordinary_liquidation(&request_id);
        self.completed_ordinary_liquidations
            .get_or_insert_with(BTreeMap::new)
            .insert(
                request_id,
                crate::ordinary_liquidation::OrdinaryLiquidationTombstone {
                    request_id,
                    vault_id: intent.vault_id,
                    payment: intent.payment,
                    stable_ledger: intent.stable_ledger,
                    collateral_type: intent.collateral_type,
                    terminal_phase: phase,
                    quote: intent.quote.clone(),
                    result: result.clone(),
                    completed_at_ns: timestamp,
                },
            );
        while self
            .completed_ordinary_liquidations
            .as_ref()
            .map_or(0, BTreeMap::len)
            > MAX_COMPLETED_ORDINARY_LIQUIDATIONS
        {
            if let Some(oldest) = self
                .completed_ordinary_liquidations
                .as_ref()
                .and_then(|completed| completed.keys().next().copied())
            {
                self.completed_ordinary_liquidations
                    .as_mut()
                    .unwrap()
                    .remove(&oldest);
            }
        }
        Ok(result)
    }

    pub fn cancel_ordinary_liquidation(
        &mut self,
        request_id: [u8; 32],
        timestamp: u64,
    ) -> Result<LiquidationResult, StabilityPoolError> {
        if let Some(done) = self.get_completed_ordinary_liquidation(&request_id) {
            return Ok(done.result);
        }
        let intent = self
            .get_pending_ordinary_liquidation(&request_id)
            .ok_or(StabilityPoolError::SystemBusy)?;
        if !matches!(
            intent.phase,
            crate::ordinary_liquidation::OrdinaryLiquidationPhase::Prepared
                | crate::ordinary_liquidation::OrdinaryLiquidationPhase::BackendPrepared
                | crate::ordinary_liquidation::OrdinaryLiquidationPhase::CancellationSubmitted
        ) {
            return Err(StabilityPoolError::SystemBusy);
        }
        self.complete_ordinary_liquidation_no_effect(
            request_id,
            crate::ordinary_liquidation::OrdinaryLiquidationPhase::Cancelled,
            "ordinary liquidation cancelled before approval dispatch".into(),
            timestamp,
        )
    }

    pub fn take_pending_ordinary_liquidation_page(
        &mut self,
        limit: usize,
    ) -> Vec<crate::ordinary_liquidation::OrdinaryLiquidationIntent> {
        let Some(rows) = self.pending_ordinary_liquidations.as_ref() else {
            self.ordinary_liquidation_recovery_cursor = None;
            return Vec::new();
        };
        if rows.is_empty() || limit == 0 {
            return Vec::new();
        }
        let cursor = self.ordinary_liquidation_recovery_cursor;
        let mut selected: Vec<_> = rows
            .iter()
            .filter(|(request_id, _)| cursor.is_none_or(|last| **request_id > last))
            .take(limit)
            .map(|(request_id, intent)| (*request_id, intent.clone()))
            .collect();
        if selected.len() < limit {
            let remaining = limit - selected.len();
            selected.extend(
                rows.iter()
                    .take(remaining)
                    .map(|(request_id, intent)| (*request_id, intent.clone())),
            );
        }
        self.ordinary_liquidation_recovery_cursor = selected.last().map(|(request_id, _)| *request_id);
        selected.into_iter().map(|(_, intent)| intent).collect()
    }

    /// Apply one verified payout atomically. The frozen participant snapshot
    /// determines the exact debit/gain weights; current balances may only be
    /// larger due to interest earned while the request was pending.
    pub fn settle_ordinary_liquidation(
        &mut self,
        request_id: [u8; 32],
        collateral_gained: u64,
        timestamp: u64,
    ) -> Result<LiquidationResult, StabilityPoolError> {
        if let Some(done) = self.get_completed_ordinary_liquidation(&request_id) {
            return Ok(done.result);
        }
        let intent = self
            .get_pending_ordinary_liquidation(&request_id)
            .ok_or(StabilityPoolError::SystemBusy)?;
        let quote = intent.quote.clone().ok_or(StabilityPoolError::SystemBusy)?;
        if quote.payout_net_raw != Some(collateral_gained) {
            return Err(StabilityPoolError::SystemBusy);
        }
        let debit = crate::ordinary_liquidation::exact_stable_debit(
            quote.principal_raw,
            quote.surcharge_raw,
            quote.pull_fee_raw,
            intent.approval.as_ref().map(|approval| approval.fee_raw).unwrap_or(0),
            intent.revoke_fee_raw,
        )
        .ok_or(StabilityPoolError::SystemBusy)?;
        let debit_allocations = crate::ordinary_liquidation::allocate_exact_debit(
            &intent.participant_snapshot,
            debit,
        )
        .map_err(|_| StabilityPoolError::SystemBusy)?;
        let gain_allocations = crate::ordinary_liquidation::allocate_exact_gain(
            &debit_allocations,
            collateral_gained,
        )
        .map_err(|_| StabilityPoolError::SystemBusy)?;

        for allocation in &debit_allocations {
            let Some(position) = self.deposits.get(&allocation.owner) else {
                return Err(StabilityPoolError::SystemBusy);
            };
            if position
                .stablecoin_balances
                .get(&intent.stable_ledger)
                .copied()
                .unwrap_or(0)
                < allocation.debit_raw
            {
                return Err(StabilityPoolError::SystemBusy);
            }
        }
        for allocation in &gain_allocations {
            let Some(position) = self.deposits.get(&allocation.owner) else {
                return Err(StabilityPoolError::SystemBusy);
            };
            let current = position
                .collateral_gains
                .get(&intent.collateral_type)
                .copied()
                .unwrap_or(0);
            current
                .checked_add(allocation.gain_raw)
                .ok_or(StabilityPoolError::SystemBusy)?;
        }
        self.total_liquidations_executed
            .checked_add(1)
            .ok_or(StabilityPoolError::SystemBusy)?;
        let aggregate = self
            .total_stablecoin_balances
            .get(&intent.stable_ledger)
            .copied()
            .ok_or(StabilityPoolError::SystemBusy)?;
        let next_aggregate = aggregate
            .checked_sub(debit)
            .ok_or(StabilityPoolError::SystemBusy)?;
        self.total_liquidations_executed += 1;

        for allocation in &debit_allocations {
            let position = self.deposits.get_mut(&allocation.owner).unwrap();
            let balance = position
                .stablecoin_balances
                .get_mut(&intent.stable_ledger)
                .unwrap();
            *balance -= allocation.debit_raw;
            if *balance == 0 {
                position.stablecoin_balances.remove(&intent.stable_ledger);
            }
        }
        self.total_stablecoin_balances
            .insert(intent.stable_ledger, next_aggregate);
        for allocation in &gain_allocations {
            let position = self.deposits.get_mut(&allocation.owner).unwrap();
            let current = position
                .collateral_gains
                .get(&intent.collateral_type)
                .copied()
                .unwrap_or(0);
            position.collateral_gains.insert(
                intent.collateral_type,
                current
                    .checked_add(allocation.gain_raw)
                    .ok_or(StabilityPoolError::SystemBusy)?,
            );
        }
        let stables_consumed = BTreeMap::from([(intent.stable_ledger, debit)]);
        let result = LiquidationResult {
            vault_id: intent.vault_id,
            stables_consumed: stables_consumed.clone(),
            collateral_gained,
            collateral_type: intent.collateral_type,
            success: true,
            error_message: None,
            admitted: Some(true),
        };
        self.record_liquidation_in_history(PoolLiquidationRecord {
            vault_id: intent.vault_id,
            timestamp,
            stables_consumed,
            collateral_gained,
            collateral_type: intent.collateral_type,
            depositors_count: gain_allocations.len() as u64,
            collateral_price_e8s: Some(quote.collateral_price_e8s),
        });
        self.deposits.retain(|_, position| !position.is_empty());
        self.pending_ordinary_liquidations
            .as_mut()
            .and_then(|pending| pending.remove(&request_id));
        if let Some(index) = self.ordinary_liquidation_vault_index.as_mut() {
            index.remove(&intent.vault_id);
        }
        self.completed_ordinary_liquidations
            .get_or_insert_with(BTreeMap::new)
            .insert(
                request_id,
                crate::ordinary_liquidation::OrdinaryLiquidationTombstone {
                    request_id,
                    vault_id: intent.vault_id,
                    payment: intent.payment,
                    stable_ledger: intent.stable_ledger,
                    collateral_type: intent.collateral_type,
                    terminal_phase: crate::ordinary_liquidation::OrdinaryLiquidationPhase::Completed,
                    quote: intent.quote.clone(),
                    result: result.clone(),
                    completed_at_ns: timestamp,
                },
            );
        while self
            .completed_ordinary_liquidations
            .as_ref()
            .map_or(0, BTreeMap::len)
            > MAX_COMPLETED_ORDINARY_LIQUIDATIONS
        {
            if let Some(oldest) = self
                .completed_ordinary_liquidations
                .as_ref()
                .and_then(|completed| completed.keys().next().copied())
            {
                self.completed_ordinary_liquidations
                    .as_mut()
                    .unwrap()
                    .remove(&oldest);
            }
        }
        Ok(result)
    }

    pub fn pending_chain_absorb_status(&self, vault_id: u64) -> Option<ChainSpAbsorbIntentStatus> {
        self.pending_chain_absorbs
            .as_ref()
            .and_then(|m| m.get(&vault_id))
            .map(|intent| intent.status)
    }

    pub fn pending_chain_absorbs(&self) -> Vec<ChainSpAbsorbIntent> {
        self.pending_chain_absorbs
            .as_ref()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }

    /// Hold Prepared intents restored by an upgrade from a version that did
    /// not persist a pre-dispatch marker. Such a row could have been burned
    /// before its callback was lost, so it must never be dispatched again.
    /// This runs only from post_upgrade; newly created same-version Prepared
    /// intents remain eligible for their first burn attempt.
    pub fn hold_legacy_prepared_chain_absorbs(&mut self, now_ns: u64) -> usize {
        let Some(pending) = self.pending_chain_absorbs.as_mut() else {
            return 0;
        };
        let mut held = 0;
        for intent in pending.values_mut() {
            if intent.status != ChainSpAbsorbIntentStatus::Prepared
                || intent.burn_proof.is_some()
                || intent.backend_result.is_some()
                || intent.legacy_ambiguous_burn == Some(true)
            {
                continue;
            }
            intent.status = ChainSpAbsorbIntentStatus::Burned;
            intent.legacy_ambiguous_burn = Some(true);
            intent.last_error = Some(
                "legacy Prepared chain absorb held after upgrade: prior icUSD burn outcome is ambiguous"
                    .to_string(),
            );
            intent.updated_at_ns = now_ns;
            held += 1;
        }
        held
    }

    pub fn completed_chain_absorbs(&self, limit: usize) -> Vec<ChainSpAbsorbCompletion> {
        self.completed_chain_absorbs
            .as_ref()
            .map(|m| m.values().rev().take(limit).cloned().collect())
            .unwrap_or_default()
    }

    pub fn get_pending_chain_absorb(&self, vault_id: u64) -> Option<ChainSpAbsorbIntent> {
        self.pending_chain_absorbs
            .as_ref()
            .and_then(|m| m.get(&vault_id).cloned())
    }

    pub fn put_pending_chain_absorb(
        &mut self,
        intent: ChainSpAbsorbIntent,
    ) -> Result<(), StabilityPoolError> {
        let pending = self.pending_chain_absorbs.get_or_insert_with(BTreeMap::new);
        if !pending.contains_key(&intent.vault_id) && pending.len() >= MAX_PENDING_CHAIN_ABSORBS {
            return Err(StabilityPoolError::SystemBusy);
        }
        pending.insert(intent.vault_id, intent);
        Ok(())
    }

    pub fn take_pending_chain_absorb(&mut self, vault_id: u64) -> Option<ChainSpAbsorbIntent> {
        self.pending_chain_absorbs
            .as_mut()
            .and_then(|m| m.remove(&vault_id))
    }

    pub fn pending_legacy_chain_burn_compensation(
        &self,
        vault_id: u64,
    ) -> Option<LegacyChainBurnCompensation> {
        self.pending_legacy_chain_burn_compensations
            .as_ref()
            .and_then(|rows| rows.get(&vault_id).cloned())
    }

    pub fn quarantined_legacy_chain_burn(
        &self,
        vault_id: u64,
    ) -> Option<LegacyChainBurnCompensation> {
        self.quarantined_legacy_chain_burns
            .as_ref()
            .and_then(|rows| rows.get(&vault_id).cloned())
    }

    pub fn put_legacy_chain_burn_compensation(
        &mut self,
        row: LegacyChainBurnCompensation,
    ) -> Result<(), StabilityPoolError> {
        if self.get_pending_chain_absorb(row.vault_id).as_ref() != Some(&row.original_intent)
            || row.original_intent.legacy_ambiguous_burn != Some(true)
            || row.original_intent.burn_proof.is_some()
            || row.compensation_block_index.is_some()
        {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id: row.vault_id,
                reason: "legacy compensation no longer matches an unresolved proofless intent".into(),
            });
        }
        let rows = self
            .pending_legacy_chain_burn_compensations
            .get_or_insert_with(BTreeMap::new);
        if let Some(existing) = rows.get(&row.vault_id) {
            return if existing == &row {
                Ok(())
            } else {
                Err(StabilityPoolError::LiquidationFailed {
                    vault_id: row.vault_id,
                    reason: "legacy chain burn compensation identity conflicts with saved row".into(),
                })
            };
        }
        if rows.len() >= MAX_PENDING_CHAIN_ABSORBS {
            return Err(StabilityPoolError::SystemBusy);
        }
        rows.insert(row.vault_id, row);
        Ok(())
    }

    /// Atomically remove the original active chain intent and move its full
    /// immutable record beside the positive compensation receipt. No backend
    /// accounting, depositor credit, or burn-outcome assertion is performed.
    pub fn quarantine_legacy_chain_burn_after_compensation(
        &mut self,
        expected: &LegacyChainBurnCompensation,
    ) -> Result<(), StabilityPoolError> {
        if expected.compensation_block_index.is_none() {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id: expected.vault_id,
                reason: "compensation cannot be quarantined without an exact positive receipt".into(),
            });
        }
        let mut expected_without_receipt = expected.clone();
        expected_without_receipt.compensation_block_index = None;
        let current = self
            .pending_legacy_chain_burn_compensations
            .as_ref()
            .and_then(|rows| rows.get(&expected.vault_id));
        if current != Some(&expected_without_receipt)
            || self.get_pending_chain_absorb(expected.vault_id).as_ref()
                != Some(&expected.original_intent)
            || self
                .quarantined_legacy_chain_burn(expected.vault_id)
                .is_some()
        {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id: expected.vault_id,
                reason: "legacy chain burn or compensation changed before quarantine".into(),
            });
        }
        if self
            .quarantined_legacy_chain_burns
            .as_ref()
            .is_some_and(|rows| rows.len() >= MAX_PENDING_CHAIN_ABSORBS)
        {
            return Err(StabilityPoolError::SystemBusy);
        }
        self.pending_legacy_chain_burn_compensations
            .as_mut()
            .expect("validated pending compensation map")
            .remove(&expected.vault_id);
        self.pending_chain_absorbs
            .as_mut()
            .expect("chain absorb map initialized")
            .remove(&expected.vault_id);
        self.legacy_ambiguous_liquidation_vaults
            .get_or_insert_with(BTreeSet::new)
            .remove(&expected.vault_id);
        self.quarantined_legacy_chain_burns
            .get_or_insert_with(BTreeMap::new)
            .insert(expected.vault_id, expected.clone());
        Ok(())
    }

    pub fn complete_legacy_chain_burn_compensation(
        &mut self,
        expected: &LegacyChainBurnCompensation,
        block_index: u64,
    ) -> Result<(), StabilityPoolError> {
        let current = self
            .pending_legacy_chain_burn_compensations
            .as_ref()
            .and_then(|rows| rows.get(&expected.vault_id))
            .ok_or_else(|| StabilityPoolError::LiquidationFailed {
                vault_id: expected.vault_id,
                reason: "pending legacy compensation disappeared after receipt verification".into(),
            })?;
        if current != expected || current.compensation_block_index.is_some() {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id: expected.vault_id,
                reason: "legacy compensation identity changed after receipt verification".into(),
            });
        }
        let mut completed = expected.clone();
        completed.compensation_block_index = Some(block_index);
        self.quarantine_legacy_chain_burn_after_compensation(&completed)
    }

    pub fn record_quarantined_legacy_chain_burn_proof(
        &mut self,
        vault_id: u64,
        expected: &ChainSpAbsorbIntent,
        proof: rumi_protocol_backend::icrc3_proof::SpWritedownProof,
    ) -> Result<(), StabilityPoolError> {
        let row = self
            .quarantined_legacy_chain_burns
            .as_mut()
            .and_then(|rows| rows.get_mut(&vault_id))
            .ok_or_else(|| StabilityPoolError::LiquidationFailed {
                vault_id,
                reason: "no quarantined legacy chain burn exists".into(),
            })?;
        if row.original_intent != *expected
            || row.original_intent.burn_proof.is_some()
            || row.original_intent.legacy_ambiguous_burn != Some(true)
            || proof.ledger_kind
                != rumi_protocol_backend::icrc3_proof::SpProofLedger::IcusdBurn
            || proof.vault_id_memo != vault_id
        {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id,
                reason: "quarantined original intent changed or burn proof conflicts".into(),
            });
        }
        row.original_intent.burn_receipt_nat = Some(Nat::from(proof.block_index));
        row.original_intent.burn_proof = Some(proof);
        Ok(())
    }

    pub fn legacy_chain_burn_compensation_page(
        &self,
        after_vault_id: Option<u64>,
        limit: u16,
    ) -> Result<LegacyChainBurnCompensationPage, StabilityPoolError> {
        if limit == 0 {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id: 0,
                reason: "page limit must be greater than zero".into(),
            });
        }
        let limit = usize::from(limit.min(MAX_LEGACY_CHAIN_BURN_COMPENSATION_PAGE));
        let mut all: BTreeMap<u64, LegacyChainBurnCompensation> = self
            .pending_legacy_chain_burn_compensations
            .as_ref()
            .into_iter()
            .flat_map(|rows| rows.iter())
            .map(|(&id, row)| (id, row.clone()))
            .collect();
        if let Some(rows) = &self.quarantined_legacy_chain_burns {
            all.extend(rows.iter().map(|(&id, row)| (id, row.clone())));
        }
        let start = after_vault_id.map_or(
            std::ops::Bound::Unbounded,
            std::ops::Bound::Excluded,
        );
        let mut rows = all.range((start, std::ops::Bound::Unbounded));
        let items: Vec<_> = rows.by_ref().take(limit).map(|(_, row)| row.clone()).collect();
        let next_cursor = if rows.next().is_some() {
            items.last().map(|row| row.vault_id)
        } else {
            None
        };
        Ok(LegacyChainBurnCompensationPage { items, next_cursor })
    }

    pub fn pending_native_xrp_absorbs(&self) -> Vec<NativeXrpAbsorbIntent> {
        self.pending_native_xrp_absorbs
            .as_ref()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }

    pub fn get_pending_native_xrp_absorb(&self, vault_id: u64) -> Option<NativeXrpAbsorbIntent> {
        self.pending_native_xrp_absorbs
            .as_ref()
            .and_then(|m| m.get(&vault_id).cloned())
    }

    pub fn put_pending_native_xrp_absorb(
        &mut self,
        intent: NativeXrpAbsorbIntent,
    ) -> Result<(), StabilityPoolError> {
        let pending = self
            .pending_native_xrp_absorbs
            .get_or_insert_with(BTreeMap::new);
        if !pending.contains_key(&intent.vault_id)
            && pending.len() >= MAX_PENDING_NATIVE_XRP_ABSORBS
        {
            return Err(StabilityPoolError::SystemBusy);
        }
        pending.insert(intent.vault_id, intent);
        Ok(())
    }

    pub fn take_pending_native_xrp_absorb(
        &mut self,
        vault_id: u64,
    ) -> Option<NativeXrpAbsorbIntent> {
        self.pending_native_xrp_absorbs
            .as_mut()
            .and_then(|m| m.remove(&vault_id))
    }

    pub fn record_completed_chain_absorb(&mut self, completion: ChainSpAbsorbCompletion) {
        let completed = self
            .completed_chain_absorbs
            .get_or_insert_with(BTreeMap::new);
        completed.insert(completion.vault_id, completion);
        while completed.len() > MAX_COMPLETED_CHAIN_ABSORBS {
            let Some(oldest_vault_id) = completed.keys().next().copied() else {
                break;
            };
            completed.remove(&oldest_vault_id);
        }
    }

    pub fn completed_chain_absorb(&self, vault_id: u64) -> Option<ChainSpAbsorbCompletion> {
        self.completed_chain_absorbs
            .as_ref()
            .and_then(|m| m.get(&vault_id).cloned())
    }

    pub fn completed_cfx_claim_payout_recovery(
        &self,
        key: &CfxClaimPayoutRecoveryKey,
    ) -> Option<CfxClaimPayoutRecoveryRecord> {
        self.completed_cfx_claim_payout_recoveries
            .as_ref()
            .and_then(|m| m.get(key).cloned())
    }

    pub fn completed_cfx_claim_payout_recovery_was_evicted(
        &self,
        key: &CfxClaimPayoutRecoveryKey,
    ) -> bool {
        self.completed_cfx_claim_payout_recovery_floor
            .as_ref()
            .and_then(|m| m.get(&key.chain_sentinel))
            .map(|floor| key.op_id <= *floor)
            .unwrap_or(false)
    }

    pub fn record_completed_cfx_claim_payout_recovery(
        &mut self,
        record: CfxClaimPayoutRecoveryRecord,
    ) {
        let completed = self
            .completed_cfx_claim_payout_recoveries
            .get_or_insert_with(BTreeMap::new);
        completed.insert(record.key.clone(), record);
        while completed.len() > MAX_COMPLETED_CFX_CLAIM_PAYOUT_RECOVERIES {
            let Some(oldest_key) = completed
                .iter()
                .min_by_key(|(key, record)| (record.recovered_at_ns, (*key).clone()))
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(evicted) = completed.remove(&oldest_key) {
                let floors = self
                    .completed_cfx_claim_payout_recovery_floor
                    .get_or_insert_with(BTreeMap::new);
                let floor = floors.entry(evicted.key.chain_sentinel).or_insert(0);
                *floor = (*floor).max(evicted.key.op_id);
            }
        }
    }

    pub fn chain_absorb_auto_config(&self) -> ChainAbsorbAutoConfig {
        self.chain_absorb_auto_config.clone().unwrap_or_default()
    }

    pub fn set_chain_absorb_auto_config(
        &mut self,
        mut config: ChainAbsorbAutoConfig,
    ) -> Result<(), StabilityPoolError> {
        if config.interval_seconds < MIN_CHAIN_ABSORB_AUTO_INTERVAL_SECONDS {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id: 0,
                reason: format!(
                    "chain absorb auto interval must be at least {} seconds",
                    MIN_CHAIN_ABSORB_AUTO_INTERVAL_SECONDS
                ),
            });
        }
        if config.max_scan_per_chain == 0 {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id: 0,
                reason: "chain absorb auto max_scan_per_chain must be greater than 0".to_string(),
            });
        }
        config.max_scan_per_chain = config
            .max_scan_per_chain
            .min(MAX_CHAIN_ABSORB_AUTO_SCAN_PER_CHAIN);
        self.chain_absorb_auto_config = Some(config);
        Ok(())
    }

    pub fn chain_absorb_auto_last_tick(&self) -> Option<ChainAbsorbAutoTickRecord> {
        self.chain_absorb_auto_last_tick.clone()
    }

    pub fn record_chain_absorb_auto_tick(&mut self, tick: ChainAbsorbAutoTickRecord) {
        self.chain_absorb_auto_last_tick = Some(tick);
    }

    pub fn chain_absorb_auto_due(&self, now_ns: u64) -> bool {
        let config = self.chain_absorb_auto_config();
        if !config.enabled {
            return false;
        }
        let Some(last) = &self.chain_absorb_auto_last_tick else {
            return true;
        };
        let elapsed_ns = now_ns.saturating_sub(last.completed_at_ns);
        elapsed_ns >= config.interval_seconds.saturating_mul(1_000_000_000)
    }

    // ─── Opt-in / Opt-out ───

    pub fn opt_out_collateral(
        &mut self,
        user: &Principal,
        collateral_type: Principal,
    ) -> Result<(), StabilityPoolError> {
        if self.collateral_requires_payout_address(&collateral_type) {
            let position = self
                .deposits
                .get_mut(user)
                .ok_or(StabilityPoolError::NoPositionFound)?;
            let removed = position
                .native_payout_addresses
                .as_mut()
                .and_then(|addresses| addresses.remove(&collateral_type));
            if removed.is_none() {
                return Err(StabilityPoolError::AlreadyOptedOut {
                    collateral: collateral_type,
                });
            }
            if let Some(tags) = position.native_payout_destination_tags.as_mut() {
                tags.remove(&collateral_type);
            }
            return Ok(());
        }
        if self.is_chain_collateral_sentinel(&collateral_type) {
            return self.opt_out_cfx(user, collateral_type);
        }
        // A position is opted in by default, so retaining arbitrary opt-out
        // keys lets any depositor grow the upgrade-encoded state without
        // bound. Only admin-registered collateral and the fixed legacy sunset
        // set are meaningful here. Legacy sunset participants must still be
        // able to leave even when that collateral is no longer registered.
        if !self.collateral_registry.contains_key(&collateral_type)
            && !sunset_collaterals().contains(&collateral_type)
        {
            return Err(StabilityPoolError::CollateralNotFound {
                ledger: collateral_type,
            });
        }
        let position = self
            .deposits
            .get_mut(user)
            .ok_or(StabilityPoolError::NoPositionFound)?;
        if !position.opted_out_collateral.insert(collateral_type) {
            return Err(StabilityPoolError::AlreadyOptedOut {
                collateral: collateral_type,
            });
        }
        Ok(())
    }

    pub fn opt_in_collateral(
        &mut self,
        user: &Principal,
        collateral_type: Principal,
    ) -> Result<(), StabilityPoolError> {
        // Sunset collaterals (BOB, EXE, ckDOGE, ...) are in wind-down. Existing
        // receiving positions may leave through `opt_out_collateral`, but
        // neither a new nor former participant may create fresh exposure.
        if sunset_collaterals().contains(&collateral_type) {
            return Err(StabilityPoolError::TokenNotActive {
                ledger: collateral_type,
            });
        }
        if self.collateral_requires_payout_address(&collateral_type) {
            return Err(StabilityPoolError::PayoutAddressRequired {
                collateral: collateral_type,
            });
        }
        if self.is_chain_collateral_sentinel(&collateral_type) {
            return self.opt_in_cfx(user, collateral_type);
        }
        let position = self
            .deposits
            .get_mut(user)
            .ok_or(StabilityPoolError::NoPositionFound)?;
        if !position.opted_out_collateral.remove(&collateral_type) {
            return Err(StabilityPoolError::AlreadyOptedIn {
                collateral: collateral_type,
            });
        }
        Ok(())
    }

    pub fn opt_in_cfx(
        &mut self,
        user: &Principal,
        sentinel: Principal,
    ) -> Result<(), StabilityPoolError> {
        if !self.is_chain_collateral_sentinel(&sentinel) {
            return Err(StabilityPoolError::CollateralNotFound { ledger: sentinel });
        }
        let position = self
            .deposits
            .get_mut(user)
            .ok_or(StabilityPoolError::NoPositionFound)?;
        let opted_in = position
            .opted_in_chain_collateral
            .get_or_insert_with(BTreeSet::new);
        if !opted_in.insert(sentinel) {
            return Err(StabilityPoolError::AlreadyOptedIn {
                collateral: sentinel,
            });
        }
        Ok(())
    }

    pub fn opt_out_cfx(
        &mut self,
        user: &Principal,
        sentinel: Principal,
    ) -> Result<(), StabilityPoolError> {
        if !self.is_chain_collateral_sentinel(&sentinel) {
            return Err(StabilityPoolError::CollateralNotFound { ledger: sentinel });
        }
        let position = self
            .deposits
            .get_mut(user)
            .ok_or(StabilityPoolError::NoPositionFound)?;
        let removed = position
            .opted_in_chain_collateral
            .as_mut()
            .is_some_and(|opted_in| opted_in.remove(&sentinel));
        if !removed {
            return Err(StabilityPoolError::AlreadyOptedOut {
                collateral: sentinel,
            });
        }
        Ok(())
    }

    pub fn opt_in_native_collateral(
        &mut self,
        user: &Principal,
        collateral_type: Principal,
        payout_address: String,
    ) -> Result<(), StabilityPoolError> {
        self.opt_in_native_collateral_with_tag(user, collateral_type, payout_address, None)
    }

    pub fn opt_in_native_collateral_with_tag(
        &mut self,
        user: &Principal,
        collateral_type: Principal,
        payout_address: String,
        destination_tag: Option<u32>,
    ) -> Result<(), StabilityPoolError> {
        if !self.collateral_requires_payout_address(&collateral_type) {
            return self.opt_in_collateral(user, collateral_type);
        }

        let address = payout_address.trim().to_string();
        rumi_protocol_backend::chains::xrp::address::account_id_from_classic_address(&address)
            .map_err(|reason| StabilityPoolError::InvalidPayoutAddress { reason })?;

        let position = self
            .deposits
            .get_mut(user)
            .ok_or(StabilityPoolError::NoPositionFound)?;
        position.opted_out_collateral.remove(&collateral_type);
        position
            .native_payout_addresses
            .get_or_insert_with(BTreeMap::new)
            .insert(collateral_type, address);
        let tags = position
            .native_payout_destination_tags
            .get_or_insert_with(BTreeMap::new);
        match destination_tag {
            Some(tag) => {
                tags.insert(collateral_type, tag);
            }
            None => {
                tags.remove(&collateral_type);
            }
        }
        Ok(())
    }

    pub(crate) fn native_xrp_eligible_depositors(
        &self, collateral: &Principal, consumed: &BTreeMap<Principal, u64>,
    ) -> Vec<Principal> {
        let mut principals: Vec<_> = self.deposits.iter()
            .filter(|(_, position)| self.position_opted_in_for(position, collateral))
            .filter(|(_, position)| consumed.keys().any(|ledger|
                position.stablecoin_balances.get(ledger).copied().unwrap_or(0) > 0))
            .map(|(principal, _)| *principal).collect();
        principals.sort_by(|a, b| a.as_slice().cmp(b.as_slice()));
        principals
    }

    /// Called synchronously before changing a future native payout preference.
    /// The original global mutation guard has kept legacy intent membership
    /// unchanged. Do not reconstruct it after applying the preference edit.
    pub(crate) fn freeze_pending_native_xrp_membership(&mut self) -> Result<(), StabilityPoolError> {
        let mut snapshots = Vec::new();
        for intent in self.pending_native_xrp_absorbs.as_ref().into_iter().flat_map(|m| m.values()) {
            if intent.eligible_depositors.is_some() { continue; }
            let members = self.native_xrp_eligible_depositors(&intent.collateral_type, &intent.stables_consumed);
            if members.is_empty() || intent.allocations.iter().any(|a| !members.contains(&a.claimant)) {
                return Err(StabilityPoolError::SystemBusy);
            }
            snapshots.push((intent.vault_id, members));
        }
        for (id, members) in snapshots {
            self.pending_native_xrp_absorbs.as_mut().unwrap().get_mut(&id).unwrap()
                .eligible_depositors = Some(members);
        }
        Ok(())
    }

    pub fn build_native_xrp_payout_allocations(
        &self,
        collateral_type: Principal,
        stables_consumed: &BTreeMap<Principal, u64>,
        collateral_received_drops: u64,
    ) -> Result<Vec<NativeXrpPayoutAllocation>, StabilityPoolError> {
        if !self.collateral_requires_payout_address(&collateral_type) {
            return Err(StabilityPoolError::PayoutAddressRequired {
                collateral: collateral_type,
            });
        }
        if collateral_received_drops == 0 {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id: 0,
                reason: "native XRP allocation has zero drops".to_string(),
            });
        }

        let mut eligible_principals: Vec<Principal> = self
            .deposits
            .iter()
            .filter(|(_, pos)| self.position_opted_in_for(pos, &collateral_type))
            .filter(|(_, pos)| {
                stables_consumed
                    .keys()
                    .any(|token| pos.stablecoin_balances.get(token).copied().unwrap_or(0) > 0)
            })
            .map(|(principal, _)| *principal)
            .collect();
        eligible_principals.sort_by(|a, b| a.as_slice().cmp(b.as_slice()));
        if eligible_principals.is_empty() {
            return Err(StabilityPoolError::InsufficientPoolBalance);
        }

        let mut per_token_opted_in_totals: BTreeMap<Principal, u64> = BTreeMap::new();
        for token_ledger in stables_consumed.keys() {
            let total: u64 = eligible_principals
                .iter()
                .filter_map(|principal| self.deposits.get(principal))
                .map(|pos| {
                    pos.stablecoin_balances
                        .get(token_ledger)
                        .copied()
                        .unwrap_or(0)
                })
                .sum();
            per_token_opted_in_totals.insert(*token_ledger, total);
        }

        let vps = self.virtual_prices().clone();
        let registry_snapshot: BTreeMap<Principal, (u8, bool)> = stables_consumed
            .keys()
            .filter_map(|ledger| {
                self.stablecoin_registry
                    .get(ledger)
                    .map(|c| (*ledger, (c.decimals, c.is_lp_token.unwrap_or(false))))
            })
            .collect();
        let total_consumed_e8s: u64 = stables_consumed
            .iter()
            .try_fold(0u64, |total, (ledger, &amount)| {
                let (decimals, is_lp) =
                    registry_snapshot.get(ledger).copied().unwrap_or((8, false));
                let value = if is_lp {
                    vps.get(ledger)
                        .map(|&vp| lp_to_usd_e8s(amount, vp))
                        .unwrap_or(0)
                } else {
                    normalize_to_e8s(amount, decimals)
                };
                total
                    .checked_add(value)
                    .ok_or(StabilityPoolError::SystemBusy)
            })?;
        if total_consumed_e8s == 0 {
            return Err(StabilityPoolError::InsufficientPoolBalance);
        }

        struct Candidate {
            allocation: NativeXrpPayoutAllocation,
            consumed_e8s: u64,
        }

        let mut candidates: Vec<Candidate> = Vec::new();
        for principal in eligible_principals {
            let Some(position) = self.deposits.get(&principal) else {
                continue;
            };
            let payout_address = position
                .native_payout_addresses
                .as_ref()
                .and_then(|addresses| addresses.get(&collateral_type))
                .cloned()
                .unwrap_or_default();
            if payout_address.trim().is_empty() {
                return Err(StabilityPoolError::PayoutAddressRequired {
                    collateral: collateral_type,
                });
            }

            let mut user_consumed_e8s: u64 = 0;
            for (token_ledger, &total_consumed) in stables_consumed {
                let total_opted_in = per_token_opted_in_totals
                    .get(token_ledger)
                    .copied()
                    .unwrap_or(0);
                if total_opted_in == 0 {
                    continue;
                }
                let user_balance = position
                    .stablecoin_balances
                    .get(token_ledger)
                    .copied()
                    .unwrap_or(0);
                if user_balance == 0 {
                    continue;
                }

                let user_share_native =
                    (total_consumed as u128 * user_balance as u128 / total_opted_in as u128) as u64;
                let user_share_native = user_share_native.min(user_balance);
                let (decimals, is_lp) = registry_snapshot
                    .get(token_ledger)
                    .copied()
                    .unwrap_or((8, false));
                let share_e8s = if is_lp {
                    vps.get(token_ledger)
                        .map(|&vp| lp_to_usd_e8s(user_share_native, vp))
                        .unwrap_or(0)
                } else {
                    normalize_to_e8s(user_share_native, decimals)
                };
                user_consumed_e8s = user_consumed_e8s.saturating_add(share_e8s);
            }

            candidates.push(Candidate {
                allocation: NativeXrpPayoutAllocation {
                    claimant: principal,
                    payout_address,
                    destination_tag: position
                        .native_payout_destination_tags
                        .as_ref()
                        .and_then(|tags| tags.get(&collateral_type).copied()),
                    drops: 0,
                },
                consumed_e8s: user_consumed_e8s,
            });
        }
        if candidates.is_empty() {
            return Err(StabilityPoolError::InsufficientPoolBalance);
        }

        let consumed_floor_total: u64 = candidates
            .iter()
            .map(|candidate| candidate.consumed_e8s)
            .sum();
        let consumed_dust = total_consumed_e8s.saturating_sub(consumed_floor_total);
        if consumed_dust > 0 {
            candidates[0].consumed_e8s = candidates[0].consumed_e8s.saturating_add(consumed_dust);
        }

        let mut allocations = Vec::new();
        let mut total_allocated: u64 = 0;
        for candidate in &candidates {
            let drops = (collateral_received_drops as u128 * candidate.consumed_e8s as u128
                / total_consumed_e8s as u128) as u64;
            if drops > 0 {
                let mut allocation = candidate.allocation.clone();
                allocation.drops = drops;
                total_allocated = total_allocated.saturating_add(drops);
                allocations.push(allocation);
            }
        }

        let dust = collateral_received_drops.saturating_sub(total_allocated);
        if dust > 0 {
            if let Some(first) = allocations.first_mut() {
                first.drops = first.drops.saturating_add(dust);
            } else if let Some(candidate) = candidates.first() {
                let mut allocation = candidate.allocation.clone();
                allocation.drops = dust;
                allocations.push(allocation);
            }
        }

        if allocations.len() > MAX_XRP_SP_PAYOUT_ALLOCATIONS {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id: 0,
                reason: format!(
                    "native XRP payout fanout {} exceeds max {}",
                    allocations.len(),
                    MAX_XRP_SP_PAYOUT_ALLOCATIONS
                ),
            });
        }
        Ok(allocations)
    }

    // ─── Pending Refunds (audit IC-S-001) ───

    /// Persist a refund obligation without evicting an existing row. Queue
    /// capacity is reserved before external value movement; if that admission
    /// invariant is ever violated after a transfer, preserve the new row even
    /// if the map temporarily exceeds its cap. IDs wrap only when needed to
    /// avoid overwriting an existing row after an exhausted/corrupt cursor.
    pub fn record_pending_refund(
        &mut self,
        user: Principal,
        token_ledger: Principal,
        amount: u64,
        reason: String,
        now: u64,
    ) -> u64 {
        let refunds = self.pending_refunds.get_or_insert_with(BTreeMap::new);
        let mut id = self.next_pending_refund_id.unwrap_or(0);
        while refunds.contains_key(&id) {
            id = id.wrapping_add(1);
        }
        self.next_pending_refund_id = Some(id.wrapping_add(1));
        refunds.insert(
            id,
            PendingRefund {
                id,
                user,
                token_ledger,
                amount,
                reason,
                created_at: now,
            },
        );
        self.pending_refund_attempt_initialization
            .get_or_insert_with(BTreeSet::new)
            .insert(id);
        id
    }

    /// Legacy helper retained for tests/migrations. Production payout claims
    /// must keep the obligation in `pending_refunds` until exact ICRC-3 proof.
    pub fn take_pending_refund(&mut self, id: u64) -> Option<PendingRefund> {
        self.pending_refunds.as_mut().and_then(|m| m.remove(&id))
    }

    pub fn put_pending_refund(&mut self, refund: PendingRefund) {
        self.pending_refunds
            .get_or_insert_with(BTreeMap::new)
            .insert(refund.id, refund);
    }

    pub fn pending_refund_attempt(&self, id: u64) -> Option<PendingRefundPayoutAttempt> {
        self.pending_refund_attempts
            .as_ref()
            .and_then(|attempts| attempts.get(&id).cloned())
    }

    pub fn put_pending_refund_attempt(&mut self, attempt: PendingRefundPayoutAttempt) {
        self.pending_refund_attempts
            .get_or_insert_with(BTreeMap::new)
            .insert(attempt.refund_id, attempt.clone());
        self.pending_refund_attempt_initialization
            .get_or_insert_with(BTreeSet::new)
            .remove(&attempt.refund_id);
    }

    pub fn pending_refund_attempt_initializable(&self, id: u64) -> bool {
        self.pending_refund_attempt_initialization
            .as_ref()
            .is_some_and(|ids| ids.contains(&id))
    }

    pub fn update_pending_refund_attempt(&mut self, attempt: PendingRefundPayoutAttempt) -> bool {
        let Some(current) = self
            .pending_refund_attempts
            .as_mut()
            .and_then(|attempts| attempts.get_mut(&attempt.refund_id))
        else {
            return false;
        };
        *current = attempt;
        true
    }

    /// Discharge a refund only when the exact persisted transfer attempt is
    /// still present and its ledger receipt has been verified by the caller.
    pub fn finalize_pending_refund_payout(
        &mut self,
        refund_id: u64,
        verified_attempt: &PendingRefundPayoutAttempt,
    ) -> bool {
        if verified_attempt.refund_id != refund_id
            || self.pending_refund_attempt(refund_id).as_ref() != Some(verified_attempt)
            || self
                .pending_refunds
                .as_ref()
                .is_none_or(|refunds| !refunds.contains_key(&refund_id))
        {
            return false;
        }
        self.pending_refunds
            .as_mut()
            .expect("checked refund map above")
            .remove(&refund_id);
        self.pending_refund_attempts
            .as_mut()
            .expect("verified attempt map above")
            .remove(&refund_id);
        self.pending_refund_attempt_initialization
            .get_or_insert_with(BTreeSet::new)
            .remove(&refund_id);
        true
    }

    pub fn pending_refunds_for(&self, user: &Principal) -> Vec<PendingRefund> {
        self.pending_refunds
            .as_ref()
            .map(|m| m.values().filter(|r| r.user == *user).cloned().collect())
            .unwrap_or_default()
    }

    pub fn record_native_xrp_pending_payout(
        &mut self,
        user: Principal,
        payout: NativeXrpPendingPayout,
    ) -> Result<(), StabilityPoolError> {
        let position = self
            .deposits
            .get_mut(&user)
            .ok_or(StabilityPoolError::NoPositionFound)?;
        position
            .pending_native_xrp_payouts
            .get_or_insert_with(BTreeMap::new)
            .insert(payout.claim_id, payout);
        Ok(())
    }

    /// Every user's pending native-XRP payouts, ordered by claim id (claim ids
    /// are allocated monotonically, so this is also oldest-first). Drives the
    /// auto-settlement sweep.
    pub fn all_native_xrp_pending_payouts(&self) -> Vec<(Principal, NativeXrpPendingPayout)> {
        let mut all: Vec<(Principal, NativeXrpPendingPayout)> = self
            .deposits
            .iter()
            .flat_map(|(user, pos)| {
                pos.pending_native_xrp_payouts
                    .iter()
                    .flat_map(|payouts| payouts.values())
                    .map(|p| (*user, p.clone()))
            })
            .collect();
        all.sort_by_key(|(_, p)| p.claim_id);
        all
    }

    pub fn native_xrp_pending_payouts_for(&self, user: &Principal) -> Vec<NativeXrpPendingPayout> {
        self.deposits
            .get(user)
            .and_then(|pos| pos.pending_native_xrp_payouts.as_ref())
            .map(|payouts| payouts.values().cloned().collect())
            .unwrap_or_default()
    }

    pub fn native_xrp_pending_payout_for(
        &self,
        user: &Principal,
        claim_id: u64,
    ) -> Option<NativeXrpPendingPayout> {
        self.deposits
            .get(user)
            .and_then(|pos| pos.pending_native_xrp_payouts.as_ref())
            .and_then(|payouts| payouts.get(&claim_id))
            .cloned()
    }

    pub fn ack_native_xrp_payout_settled(
        &mut self,
        user: &Principal,
        claim_id: u64,
    ) -> Result<(), StabilityPoolError> {
        let removed = self
            .deposits
            .get_mut(user)
            .and_then(|pos| pos.pending_native_xrp_payouts.as_mut())
            .and_then(|payouts| payouts.remove(&claim_id));
        if removed.is_none() {
            return Err(StabilityPoolError::RefundClaimNotFound);
        }
        Ok(())
    }

    // ─── Effective Pool Computation ───

    /// Fresh capacity must exclude retired ledgers, even for a zero-sized query.
    /// Recovery of pending liquidations still uses the original participant set.
    pub fn has_pool_capacity(&self, collateral_type: &Principal, debt_amount_e8s: u64) -> bool {
        *collateral_type != ckdoge_collateral()
            && self.effective_pool_for_collateral(collateral_type) >= debt_amount_e8s
    }

    /// Compute total opted-in stablecoin value (e8s) for a given collateral type.
    pub fn effective_pool_for_collateral(&self, collateral_type: &Principal) -> u64 {
        let vps = self.virtual_prices();
        self.deposits
            .values()
            .filter(|pos| self.position_opted_in_for(pos, collateral_type))
            .map(|pos| pos.total_usd_value(&self.stablecoin_registry, vps))
            .sum()
    }

    pub fn icusd_ledger(&self) -> Option<Principal> {
        self.stablecoin_registry
            .iter()
            .find(|(_, config)| config.symbol == "icUSD")
            .map(|(ledger, _)| *ledger)
    }

    /// Compute opted-in icUSD coverage only. Chain-native liquidations use
    /// this instead of the mixed-token draw so Inc 4 burns only IC-native icUSD.
    pub fn effective_icusd_pool_for_collateral(&self, collateral_type: &Principal) -> u64 {
        self.deposits
            .values()
            .filter(|pos| self.position_opted_in_for(pos, collateral_type))
            .map(|pos| pos.icusd_value(&self.stablecoin_registry))
            .sum()
    }

    // ─── Liquidation Processing ───

    /// Compute the stablecoin draw for a liquidation of a given debt amount (e8s).
    /// Returns a map of token_ledger -> amount to consume (in native decimals).
    ///
    /// For small debts (< 1 icUSD / 100_000_000 e8s), uses a single token — whichever
    /// has the highest balance — to avoid splitting into amounts too small for the backend.
    /// For larger debts, follows priority ordering with proportional splits.
    pub fn compute_token_draw(
        &self,
        debt_e8s: u64,
        collateral_type: &Principal,
    ) -> BTreeMap<Principal, u64> {
        let vps = self.virtual_prices();

        // Gather all available tokens with their e8s-equivalent balances
        // Tuple: (ledger, available_native, decimals, is_lp, available_e8s)
        let mut all_tokens: Vec<(Principal, u64, u8, bool, u64)> = Vec::new();

        for (ledger, config) in &self.stablecoin_registry {
            let available_native: u64 = self
                .deposits
                .values()
                .filter(|pos| self.position_opted_in_for(pos, collateral_type))
                .map(|pos| pos.stablecoin_balances.get(ledger).copied().unwrap_or(0))
                .sum();
            if available_native > 0 {
                let is_lp = config.is_lp_token.unwrap_or(false);
                let available_e8s = if is_lp {
                    vps.get(ledger)
                        .map(|&vp| lp_to_usd_e8s(available_native, vp))
                        .unwrap_or(0)
                } else {
                    normalize_to_e8s(available_native, config.decimals)
                };
                if available_e8s > 0 {
                    all_tokens.push((
                        *ledger,
                        available_native,
                        config.decimals,
                        is_lp,
                        available_e8s,
                    ));
                }
            }
        }

        if all_tokens.is_empty() {
            return BTreeMap::new();
        }

        // Small debt optimization: use the single token with the highest balance.
        // This avoids splitting into amounts that all fall below the backend minimum.
        const SMALL_DEBT_THRESHOLD: u64 = 100_000_000; // 1 icUSD
        if debt_e8s < SMALL_DEBT_THRESHOLD {
            let best = all_tokens
                .iter()
                .max_by_key(|(_, _, _, _, e8s)| *e8s)
                .unwrap(); // safe: all_tokens is non-empty

            let (ledger, available_native, decimals, is_lp, available_e8s) = *best;
            let draw_e8s = debt_e8s.min(available_e8s);
            let draw_native = if is_lp {
                vps.get(&ledger)
                    .map(|&vp| usd_e8s_to_lp(draw_e8s, vp))
                    .unwrap_or(0)
            } else {
                normalize_from_e8s(draw_e8s, decimals)
            };

            let mut result = BTreeMap::new();
            if draw_native > 0 {
                result.insert(ledger, draw_native.min(available_native));
            }
            return result;
        }

        // Normal path: priority-based proportional draw
        let mut result = BTreeMap::new();
        let mut remaining_e8s = debt_e8s;

        // Group by priority
        let mut priority_buckets: BTreeMap<u8, Vec<(Principal, u64, u8, bool)>> = BTreeMap::new();
        for (ledger, config) in &self.stablecoin_registry {
            let available_native: u64 = self
                .deposits
                .values()
                .filter(|pos| self.position_opted_in_for(pos, collateral_type))
                .map(|pos| pos.stablecoin_balances.get(ledger).copied().unwrap_or(0))
                .sum();
            if available_native > 0 {
                let is_lp = config.is_lp_token.unwrap_or(false);
                priority_buckets.entry(config.priority).or_default().push((
                    *ledger,
                    available_native,
                    config.decimals,
                    is_lp,
                ));
            }
        }

        // Process from highest priority first
        let mut priorities: Vec<u8> = priority_buckets.keys().copied().collect();
        priorities.sort_by(|a, b| b.cmp(a)); // descending

        for priority in priorities {
            if remaining_e8s == 0 {
                break;
            }
            let tokens = priority_buckets.get(&priority).unwrap();

            let total_available_e8s: u64 = tokens
                .iter()
                .map(|(ledger, amount, decimals, is_lp)| {
                    if *is_lp {
                        vps.get(ledger)
                            .map(|&vp| lp_to_usd_e8s(*amount, vp))
                            .unwrap_or(0)
                    } else {
                        normalize_to_e8s(*amount, *decimals)
                    }
                })
                .sum();

            if total_available_e8s == 0 {
                continue;
            }

            let draw_e8s = remaining_e8s.min(total_available_e8s);

            for (ledger, available_native, decimals, is_lp) in tokens {
                let token_available_e8s = if *is_lp {
                    vps.get(ledger)
                        .map(|&vp| lp_to_usd_e8s(*available_native, vp))
                        .unwrap_or(0)
                } else {
                    normalize_to_e8s(*available_native, *decimals)
                };
                if token_available_e8s == 0 {
                    continue;
                }
                let token_draw_e8s = (draw_e8s as u128 * token_available_e8s as u128
                    / total_available_e8s as u128) as u64;
                let token_draw_native = if *is_lp {
                    vps.get(ledger)
                        .map(|&vp| usd_e8s_to_lp(token_draw_e8s, vp))
                        .unwrap_or(0)
                } else {
                    normalize_from_e8s(token_draw_e8s, *decimals)
                };
                if token_draw_native > 0 {
                    result.insert(*ledger, token_draw_native.min(*available_native));
                }
            }

            remaining_e8s -= draw_e8s;
        }

        result
    }

    /// Compute a draw using only the configured 3USD LP ledger. The backend
    /// defines the configured 3pool principal as the 3USD ledger, so require
    /// exact 3USD LP row. The backend remains authoritative for checking that
    /// row's ledger against its configured 3pool principal before pulling.
    pub fn compute_three_usd_token_draw(
        &self,
        debt_e8s: u64,
        collateral_type: &Principal,
    ) -> Option<(Principal, u64, u64)> {
        let mut candidates = self.stablecoin_registry.iter().filter(|(ledger, config)| {
            config.ledger_id == **ledger
                && config.symbol == "3USD"
                && config.is_lp_token == Some(true)
                && config.decimals == 8
                && config.is_active
        });
        let (ledger, _) = candidates.next()?;
        if candidates.next().is_some() || debt_e8s == 0 {
            return None;
        }

        let ledger = *ledger;
        let virtual_price = self
            .virtual_prices()
            .get(&ledger)
            .copied()
            .filter(|price| *price > 0)?;
        let available_native = self
            .deposits
            .values()
            .filter(|position| self.position_opted_in_for(position, collateral_type))
            .try_fold(0u64, |sum, position| {
                sum.checked_add(position.stablecoin_balances.get(&ledger).copied().unwrap_or(0))
            })?;
        if available_native == 0 {
            return None;
        }
        let available_value = u64::try_from(u128::from(available_native)
            .checked_mul(virtual_price)?
            .checked_div(1_000_000_000_000_000_000)?)
            .ok()?;
        let target_value = debt_e8s.min(available_value);
        let numerator = u128::from(target_value)
            .checked_mul(1_000_000_000_000_000_000)?;
        // Floor the LP amount so the pool never consumes more value than the
        // debt target. The covered debt is then recomputed from these exact LP
        // units and may be slightly smaller due to integer rounding.
        let amount_floor = u64::try_from(numerator.checked_div(virtual_price)?)
            .ok()?;
        let amount = amount_floor.min(available_native);
        let covered_debt_e8s = u64::try_from(u128::from(amount)
            .checked_mul(virtual_price)?
            .checked_div(1_000_000_000_000_000_000)?)
            .ok()?
            .min(debt_e8s);
        (amount > 0 && covered_debt_e8s > 0).then_some((ledger, amount, covered_debt_e8s))
    }

    /// Compute an Inc 4 chain-vault draw. Returns at most one token, icUSD, in
    /// e8s. ckStables and 3USD are intentionally excluded from this path.
    pub fn compute_icusd_chain_draw(
        &self,
        debt_e8s: u64,
        chain_sentinel: &Principal,
    ) -> BTreeMap<Principal, u64> {
        let mut result = BTreeMap::new();
        if debt_e8s == 0 || !self.is_chain_collateral_sentinel(chain_sentinel) {
            return result;
        }
        let Some(icusd_ledger) = self.icusd_ledger() else {
            return result;
        };
        let draw_e8s = debt_e8s.min(self.effective_icusd_pool_for_collateral(chain_sentinel));
        if draw_e8s > 0 {
            result.insert(icusd_ledger, draw_e8s);
        }
        result
    }

    /// After a successful liquidation, reduce depositor balances and distribute collateral gains.
    /// `stables_consumed` is a map of token_ledger -> total amount consumed (native decimals).
    /// `collateral_gained` is the collateral received by the pool (native decimals).
    /// Only opted-in depositors for `collateral_type` participate.
    pub fn process_liquidation_gains(
        &mut self,
        vault_id: u64,
        collateral_type: Principal,
        stables_consumed: &BTreeMap<Principal, u64>,
        collateral_gained: u64,
        collateral_price_e8s: u64,
    ) -> Result<(), StabilityPoolError> {
        self.process_liquidation_gains_at(
            vault_id,
            collateral_type,
            stables_consumed,
            collateral_gained,
            collateral_price_e8s,
            ic_cdk::api::time(),
        )
    }

    /// Guarded recovery precondition for generic liquidation settlement. The
    /// processor below intentionally no-ops for native collateral or zero
    /// eligible consumed value; callers handling a durable terminal identity
    /// must detect those cases before they clear that identity.
    pub fn can_process_liquidation_gains(
        &self,
        collateral_type: &Principal,
        stables_consumed: &BTreeMap<Principal, u64>,
    ) -> bool {
        if self.collateral_requires_payout_address(collateral_type)
            || !self.collateral_registry.contains_key(collateral_type)
            || stables_consumed.is_empty()
        {
            return false;
        }
        let opted_in_has_balance = self.deposits.iter().any(|(_, position)| {
            self.position_opted_in_for(position, collateral_type)
                && stables_consumed.iter().any(|(ledger, _)| {
                    position
                        .stablecoin_balances
                        .get(ledger)
                        .copied()
                        .unwrap_or(0)
                        > 0
                })
        });
        if !opted_in_has_balance {
            return false;
        }
        let virtual_prices = self.virtual_prices();
        stables_consumed
            .iter()
            .try_fold(0u64, |total, (ledger, amount)| {
            let Some(config) = self.stablecoin_registry.get(ledger) else {
                return None;
            };
            let value = if config.is_lp_token.unwrap_or(false) {
                let price = virtual_prices.get(ledger).copied()?;
                lp_to_usd_e8s(*amount, price)
            } else {
                normalize_to_e8s(*amount, config.decimals)
            };
            total.checked_add(value)
            })
            .is_some_and(|value| value > 0)
    }

    pub fn process_chain_liquidation_gains(
        &mut self,
        vault_id: u64,
        chain_sentinel: Principal,
        stables_consumed: &BTreeMap<Principal, u64>,
        cfx_gained_native: u128,
        collateral_price_e8s: u64,
    ) -> Result<(), StabilityPoolError> {
        self.process_chain_liquidation_gains_at(
            vault_id,
            chain_sentinel,
            stables_consumed,
            cfx_gained_native,
            collateral_price_e8s,
            ic_cdk::api::time(),
        )
    }

    /// Append an audit record for a completed liquidation and advance
    /// `total_liquidations_executed`.
    ///
    /// Every path that absorbs a vault must go through this, so the counter and
    /// `liquidation_history` can never disagree. They previously did: the
    /// native-XRP and chain-collateral paths bumped the counter inline but
    /// never pushed a record, so a real absorb advanced the count while leaving
    /// the Earn page's history list unchanged.
    fn record_liquidation_in_history(&mut self, record: PoolLiquidationRecord) {
        let next_count = self
            .total_liquidations_executed
            .checked_add(1)
            .expect("total liquidation counter exhausted");
        self.liquidation_history.push(record);
        self.total_liquidations_executed = next_count;

        // Cap history to prevent unbounded memory growth
        if self.liquidation_history.len() > MAX_LIQUIDATION_HISTORY {
            let excess = self.liquidation_history.len() - MAX_LIQUIDATION_HISTORY;
            self.liquidation_history.drain(..excess);
        }
    }

    pub fn process_native_xrp_absorb_success_at(
        &mut self,
        vault_id: u64,
        collateral_type: Principal,
        stables_consumed: &BTreeMap<Principal, u64>,
        collateral_received_drops: u64,
        payout_claims: &[XrpSpPayoutClaim],
        timestamp: u64,
    ) -> Result<(), StabilityPoolError> {
        self.process_native_xrp_absorb_success_with_membership_at(vault_id, collateral_type,
            stables_consumed, collateral_received_drops, payout_claims, timestamp, None)
    }

    pub(crate) fn process_native_xrp_absorb_success_with_membership_at(
        &mut self,
        vault_id: u64,
        collateral_type: Principal,
        stables_consumed: &BTreeMap<Principal, u64>,
        collateral_received_drops: u64,
        payout_claims: &[XrpSpPayoutClaim],
        timestamp: u64,
        eligible_depositors: Option<&[Principal]>,
    ) -> Result<(), StabilityPoolError> {
        if !self.collateral_requires_payout_address(&collateral_type) {
            return Err(StabilityPoolError::PayoutAddressRequired {
                collateral: collateral_type,
            });
        }
        if collateral_received_drops == 0 || payout_claims.is_empty() {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id,
                reason: "native XRP absorb has no payout allocations".to_string(),
            });
        }
        if payout_claims.len() > MAX_XRP_SP_PAYOUT_ALLOCATIONS {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id,
                reason: format!(
                    "native XRP payout fanout {} exceeds max {}",
                    payout_claims.len(),
                    MAX_XRP_SP_PAYOUT_ALLOCATIONS
                ),
            });
        }

        let mut payout_sum = 0u64;
        let mut seen_claim_ids = BTreeSet::new();
        let mut seen_claimants = BTreeSet::new();
        for claim in payout_claims {
            if claim.drops == 0 || claim.payout_address.trim().is_empty() {
                return Err(StabilityPoolError::LiquidationFailed {
                    vault_id,
                    reason: "native XRP payout claim has invalid amount or address".to_string(),
                });
            }
            if !seen_claim_ids.insert(claim.claim_id) || !seen_claimants.insert(claim.claimant) {
                return Err(StabilityPoolError::LiquidationFailed {
                    vault_id,
                    reason: "native XRP payout claims contain duplicate ids or claimants"
                        .to_string(),
                });
            }
            let opted_in = eligible_depositors.map(|members| members.contains(&claim.claimant))
                .unwrap_or_else(|| self.deposits.get(&claim.claimant)
                    .is_some_and(|pos| self.position_opted_in_for(pos, &collateral_type)));
            if !opted_in {
                return Err(StabilityPoolError::LiquidationFailed {
                    vault_id,
                    reason: "backend returned native XRP payout for non-opted-in depositor"
                        .to_string(),
                });
            }
            payout_sum = payout_sum.checked_add(claim.drops).ok_or_else(|| {
                StabilityPoolError::LiquidationFailed {
                    vault_id,
                    reason: "native XRP payout sum overflowed".to_string(),
                }
            })?;

            // Backend claim ids are global identities. Never overwrite an
            // older unpaid reminder if a stale or replayed backend result
            // reuses one.
            if self.deposits.values().any(|position| {
                position
                    .pending_native_xrp_payouts
                    .as_ref()
                    .is_some_and(|payouts| payouts.contains_key(&claim.claim_id))
            }) {
                return Err(StabilityPoolError::LiquidationFailed {
                    vault_id,
                    reason: "backend reused an existing native XRP payout claim id".to_string(),
                });
            }
        }
        if payout_sum != collateral_received_drops {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id,
                reason: "backend native XRP payout sum does not match preflight collateral"
                    .to_string(),
            });
        }

        let opted_in_principals = eligible_depositors.map(|members| members.to_vec())
            .unwrap_or_else(|| self.native_xrp_eligible_depositors(&collateral_type, stables_consumed));
        // Saved membership is an exact set, never an instruction to debit a
        // missing depositor or debit one twice.
        let unique: BTreeSet<_> = opted_in_principals.iter().copied().collect();
        if unique.len() != opted_in_principals.len() || unique.iter().any(|p| !self.deposits.contains_key(p)) {
            return Err(StabilityPoolError::SystemBusy);
        }
        if opted_in_principals.is_empty() {
            return Err(StabilityPoolError::InsufficientPoolBalance);
        }

        // Build the complete stablecoin-debit plan before touching any state.
        // A prior version debited floor shares first and only discovered an
        // uncovered remainder afterward, returning Err with partially-mutated
        // depositor balances. This plan makes every rejection atomic.
        let mut planned_deductions: BTreeMap<Principal, BTreeMap<Principal, u64>> =
            BTreeMap::new();
        for (token_ledger, &total_consumed) in stables_consumed {
            if total_consumed == 0 {
                continue;
            }

            let aggregate = self
                .total_stablecoin_balances
                .get(token_ledger)
                .copied()
                .unwrap_or(0);
            let position_total = self.deposits.values().try_fold(0u64, |sum, position| {
                sum.checked_add(
                    position
                        .stablecoin_balances
                        .get(token_ledger)
                        .copied()
                        .unwrap_or(0),
                )
            });
            if position_total != Some(aggregate) || aggregate < total_consumed {
                return Err(StabilityPoolError::LiquidationFailed {
                    vault_id,
                    reason: "native XRP absorb exceeds tracked stablecoin backing".to_string(),
                });
            }

            let opted_in_total = opted_in_principals.iter().try_fold(0u64, |sum, principal| {
                sum.checked_add(
                    self.deposits
                        .get(principal)
                        .and_then(|position| position.stablecoin_balances.get(token_ledger))
                        .copied()
                        .unwrap_or(0),
                )
            });
            let Some(opted_in_total) = opted_in_total else {
                return Err(StabilityPoolError::LiquidationFailed {
                    vault_id,
                    reason: "native XRP opted-in balance sum overflowed".to_string(),
                });
            };
            if opted_in_total < total_consumed {
                return Err(StabilityPoolError::LiquidationFailed {
                    vault_id,
                    reason: "native XRP absorb exceeds opted-in stablecoin backing".to_string(),
                });
            }

            let mut token_plan = BTreeMap::new();
            let mut planned_total = 0u64;
            for principal in &opted_in_principals {
                let balance = self
                    .deposits
                    .get(principal)
                    .and_then(|position| position.stablecoin_balances.get(token_ledger))
                    .copied()
                    .unwrap_or(0);
                if balance == 0 {
                    continue;
                }
                let share = u64::try_from(
                    u128::from(total_consumed) * u128::from(balance)
                        / u128::from(opted_in_total),
                )
                .map_err(|_| StabilityPoolError::LiquidationFailed {
                    vault_id,
                    reason: "native XRP stablecoin share overflowed".to_string(),
                })?;
                if share > 0 {
                    token_plan.insert(*principal, share);
                    planned_total = planned_total.checked_add(share).ok_or_else(|| {
                        StabilityPoolError::LiquidationFailed {
                            vault_id,
                            reason: "native XRP stablecoin debit sum overflowed".to_string(),
                        }
                    })?;
                }
            }

            let mut remainder = total_consumed.checked_sub(planned_total).ok_or_else(|| {
                StabilityPoolError::LiquidationFailed {
                    vault_id,
                    reason: "native XRP stablecoin debit exceeds burn".to_string(),
                }
            })?;
            for principal in &opted_in_principals {
                if remainder == 0 {
                    break;
                }
                let balance = self
                    .deposits
                    .get(principal)
                    .and_then(|position| position.stablecoin_balances.get(token_ledger))
                    .copied()
                    .unwrap_or(0);
                let already_planned = token_plan.get(principal).copied().unwrap_or(0);
                let available = balance.saturating_sub(already_planned);
                let extra = remainder.min(available);
                if extra > 0 {
                    *token_plan.entry(*principal).or_insert(0) += extra;
                    remainder -= extra;
                }
            }
            if remainder != 0 {
                return Err(StabilityPoolError::LiquidationFailed {
                    vault_id,
                    reason: "native XRP absorb could not plan the full stablecoin debit"
                        .to_string(),
                });
            }
            planned_deductions.insert(*token_ledger, token_plan);
        }

        let vps = self.virtual_prices().clone();
        let registry_snapshot: BTreeMap<Principal, (u8, bool)> = stables_consumed
            .keys()
            .filter_map(|ledger| {
                self.stablecoin_registry
                    .get(ledger)
                    .map(|c| (*ledger, (c.decimals, c.is_lp_token.unwrap_or(false))))
            })
            .collect();
        let total_consumed_e8s = stables_consumed
            .iter()
            .try_fold(0u64, |total, (ledger, &amount)| {
                let (decimals, is_lp) =
                    registry_snapshot.get(ledger).copied().unwrap_or((8, false));
                let value = if is_lp {
                    vps.get(ledger)
                        .map(|&vp| lp_to_usd_e8s(amount, vp))
                        .unwrap_or(0)
                } else {
                    normalize_to_e8s(amount, decimals)
                };
                total.checked_add(value)
            })
            .ok_or_else(|| StabilityPoolError::LiquidationFailed {
                vault_id,
                reason: "native XRP consumed stablecoin value overflowed".to_string(),
            })?;
        if total_consumed_e8s == 0 {
            return Err(StabilityPoolError::InsufficientPoolBalance);
        }
        if self.total_liquidations_executed == u64::MAX {
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id,
                reason: "total liquidation counter exhausted".to_string(),
            });
        }

        // Every fallible validation is complete. Apply the staged debit plan
        // and exact aggregate reductions without another possible Err.
        for (token_ledger, token_plan) in &planned_deductions {
            for (principal, debit) in token_plan {
                let position = self
                    .deposits
                    .get_mut(principal)
                    .expect("native XRP debit plan principal was prevalidated");
                let balance = position
                    .stablecoin_balances
                    .get_mut(token_ledger)
                    .expect("native XRP debit plan balance was prevalidated");
                *balance -= *debit;
            }
            let aggregate = self
                .total_stablecoin_balances
                .get_mut(token_ledger)
                .expect("native XRP aggregate was prevalidated");
            *aggregate -= stables_consumed[token_ledger];
        }

        for claim in payout_claims {
            let position = self
                .deposits
                .get_mut(&claim.claimant)
                .expect("native XRP payout claimant was prevalidated");
            let replaced = position
                .pending_native_xrp_payouts
                .get_or_insert_with(BTreeMap::new)
                .insert(
                    claim.claim_id,
                    NativeXrpPendingPayout {
                        claim_id: claim.claim_id,
                        collateral_type,
                        vault_id,
                        drops: claim.drops,
                        payout_address: claim.payout_address.clone(),
                        destination_tag: claim.destination_tag,
                        created_at_ns: timestamp,
                    },
                );
            debug_assert!(replaced.is_none(), "prevalidated XRP claim id was replaced");
        }

        // `collateral_gained` is the seized amount in drops (XRP is 6-decimal);
        // consumers must format it with the collateral's own decimals.
        // `collateral_price_e8s` is None: the pool never sees an XRP price on
        // this path (the backend does the sizing), and the field is optional
        // precisely so records can omit it.
        self.record_liquidation_in_history(PoolLiquidationRecord {
            vault_id,
            timestamp,
            stables_consumed: stables_consumed.clone(),
            collateral_gained: collateral_received_drops,
            collateral_type,
            depositors_count: payout_claims.len() as u64,
            collateral_price_e8s: None,
        });
        self.deposits.retain(|_, pos| !pos.is_empty());
        debug_assert!(
            self.validate_state().is_ok(),
            "stability pool aggregate/per-depositor invariant violated after \
             process_native_xrp_absorb_success_at"
        );
        Ok(())
    }

    /// Exact 3USD reserve promotion. Floors are assigned proportionally, then
    /// any stable debit remainder is charged in stable principal order to
    /// opted-in depositors with remaining balance. Collateral rounding dust is
    /// assigned to the first participant, preserving exact totals.
    pub fn process_three_usd_reserve_gains_exact_at(
        &mut self,
        vault_id: u64,
        ledger: Principal,
        collateral_type: Principal,
        realized_3usd_e8s: u64,
        collateral_gained: u64,
        collateral_price_e8s: u64,
        timestamp: u64,
    ) -> Result<(), StabilityPoolError> {
        if realized_3usd_e8s == 0 || collateral_gained == 0 || collateral_price_e8s == 0 {
            return Err(StabilityPoolError::InsufficientPoolBalance);
        }
        if !self
            .stablecoin_registry
            .get(&ledger)
            .is_some_and(|config| config.is_lp_token == Some(true) && config.decimals == 8)
        {
            return Err(StabilityPoolError::TokenNotActive { ledger });
        }
        let virtual_price = self
            .virtual_prices()
            .get(&ledger)
            .copied()
            .filter(|price| *price > 0)
            .ok_or(StabilityPoolError::InsufficientPoolBalance)?;
        let mut participants: Vec<(Principal, u64)> = self
            .deposits
            .iter()
            .filter(|(_, position)| self.position_opted_in_for(position, &collateral_type))
            .filter_map(|(owner, position)| {
                let balance = position
                    .stablecoin_balances
                    .get(&ledger)
                    .copied()
                    .unwrap_or(0);
                (balance > 0).then_some((*owner, balance))
            })
            .collect();
        participants.sort_by(|a, b| a.0.as_slice().cmp(b.0.as_slice()));
        let available = participants
            .iter()
            .try_fold(0u64, |sum, (_, balance)| sum.checked_add(*balance))
            .ok_or(StabilityPoolError::SystemBusy)?;
        if available < realized_3usd_e8s {
            return Err(StabilityPoolError::InsufficientPoolBalance);
        }
        let total_value_e8s = lp_to_usd_e8s(realized_3usd_e8s, virtual_price);
        if total_value_e8s == 0 {
            return Err(StabilityPoolError::InsufficientPoolBalance);
        }
        let mut deductions = Vec::with_capacity(participants.len());
        let mut allocated = 0u64;
        for (owner, balance) in &participants {
            let share = (realized_3usd_e8s as u128 * *balance as u128 / available as u128) as u64;
            allocated = allocated
                .checked_add(share)
                .ok_or(StabilityPoolError::SystemBusy)?;
            deductions.push((*owner, share));
        }
        let mut remainder = realized_3usd_e8s
            .checked_sub(allocated)
            .ok_or(StabilityPoolError::SystemBusy)?;
        for (owner, share) in &mut deductions {
            if remainder == 0 {
                break;
            }
            let capacity = participants
                .iter()
                .find(|(candidate, _)| candidate == owner)
                .map(|(_, balance)| balance.saturating_sub(*share))
                .unwrap_or(0);
            let extra = capacity.min(remainder);
            *share = share
                .checked_add(extra)
                .ok_or(StabilityPoolError::SystemBusy)?;
            remainder -= extra;
        }
        if remainder != 0 {
            return Err(StabilityPoolError::InsufficientPoolBalance);
        }
        let mut gain_allocations = Vec::with_capacity(deductions.len());
        let mut distributed = 0u64;
        for (owner, amount) in &deductions {
            let gain = (collateral_gained as u128 * *amount as u128
                / realized_3usd_e8s as u128) as u64;
            distributed = distributed
                .checked_add(gain)
                .ok_or(StabilityPoolError::SystemBusy)?;
            gain_allocations.push((*owner, *amount, gain));
        }
        let gain_dust = collateral_gained
            .checked_sub(distributed)
            .ok_or(StabilityPoolError::SystemBusy)?;
        if let Some((_, _, first_gain)) = gain_allocations.first_mut() {
            *first_gain = first_gain
                .checked_add(gain_dust)
                .ok_or(StabilityPoolError::SystemBusy)?;
        } else {
            return Err(StabilityPoolError::InsufficientPoolBalance);
        }
        for (owner, amount, gain) in &gain_allocations {
            let position = self
                .deposits
                .get_mut(owner)
                .ok_or(StabilityPoolError::SystemBusy)?;
            let balance = position
                .stablecoin_balances
                .get_mut(&ledger)
                .ok_or(StabilityPoolError::SystemBusy)?;
            *balance = balance
                .checked_sub(*amount)
                .ok_or(StabilityPoolError::SystemBusy)?;
            if *balance == 0 {
                position.stablecoin_balances.remove(&ledger);
            }
            if *gain > 0 {
                let current_gain = position
                    .collateral_gains
                    .get(&collateral_type)
                    .copied()
                    .unwrap_or(0);
                position.collateral_gains.insert(
                    collateral_type,
                    current_gain
                        .checked_add(*gain)
                        .ok_or(StabilityPoolError::SystemBusy)?,
                );
            }
        }
        let aggregate = self
            .total_stablecoin_balances
            .get_mut(&ledger)
            .ok_or(StabilityPoolError::SystemBusy)?;
        *aggregate = aggregate
            .checked_sub(realized_3usd_e8s)
            .ok_or(StabilityPoolError::SystemBusy)?;
        self.record_liquidation_in_history(PoolLiquidationRecord {
            vault_id,
            timestamp,
            stables_consumed: BTreeMap::from([(ledger, realized_3usd_e8s)]),
            collateral_gained,
            collateral_type,
            depositors_count: gain_allocations.len() as u64,
            collateral_price_e8s: Some(collateral_price_e8s),
        });
        self.deposits.retain(|_, position| !position.is_empty());
        self.validate_state()
            .map_err(|_| StabilityPoolError::SystemBusy)?;
        Ok(())
    }

    /// Core liquidation gain processing logic with explicit timestamp (testable without IC runtime).
    pub fn process_liquidation_gains_at(
        &mut self,
        vault_id: u64,
        collateral_type: Principal,
        stables_consumed: &BTreeMap<Principal, u64>,
        collateral_gained: u64,
        collateral_price_e8s: u64,
        timestamp: u64,
    ) -> Result<(), StabilityPoolError> {
        if self.collateral_requires_payout_address(&collateral_type) {
            log!(
                INFO,
                "Rejecting generic liquidation gain processing for native collateral {} on vault {}; \
                 native XRP requires backend XrpClaim-backed pending payout records",
                collateral_type,
                vault_id
            );
            return Err(StabilityPoolError::LiquidationFailed {
                vault_id,
                reason: "generic liquidation settlement cannot credit native collateral".into(),
            });
        }
        self.validate_state()
            .map_err(|_| StabilityPoolError::SystemBusy)?;
        self.total_liquidations_executed
            .checked_add(1)
            .ok_or(StabilityPoolError::SystemBusy)?;

        // Phase 1: Compute each opted-in depositor's share of the consumed stables (in e8s)
        let opted_in_principals: Vec<Principal> = self
            .deposits
            .iter()
            .filter(|(_, pos)| self.position_opted_in_for(pos, &collateral_type))
            .map(|(p, _)| *p)
            .collect();

        // Plan each token debit before mutating. The shared ordinary-liquidation
        // allocator assigns the proportional floor remainder in principal order,
        // so depositor debits sum exactly to the ledger amount consumed.
        let mut exact_debits: BTreeMap<(Principal, Principal), u64> = BTreeMap::new();
        for (token_ledger, consumed) in stables_consumed {
            if *consumed == 0 {
                continue;
            }
            let participants: Vec<_> = opted_in_principals
                .iter()
                .map(|principal| crate::ordinary_liquidation::ParticipantBalance {
                    owner: *principal,
                    balance_raw: self
                        .deposits
                        .get(principal)
                        .and_then(|position| position.stablecoin_balances.get(token_ledger))
                        .copied()
                        .unwrap_or(0),
                    opted_in: true,
                })
                .collect();
            let allocations = crate::ordinary_liquidation::allocate_exact_debit(
                &participants,
                *consumed,
            )
            .map_err(|error| StabilityPoolError::LiquidationFailed {
                vault_id,
                reason: format!("exact stable debit allocation failed: {error:?}"),
            })?;
            for allocation in allocations {
                exact_debits.insert((allocation.owner, *token_ledger), allocation.debit_raw);
            }
        }

        // Phase 2: Compute total e8s consumed to determine collateral distribution shares.
        // LP tokens are valued at virtual price, not face value.
        // Clone virtual prices and registry info upfront to avoid borrow conflicts with Phase 3.
        let vps = self.virtual_prices().clone();
        let registry_snapshot: BTreeMap<Principal, (u8, bool)> = stables_consumed
            .keys()
            .filter_map(|ledger| {
                self.stablecoin_registry
                    .get(ledger)
                    .map(|c| (*ledger, (c.decimals, c.is_lp_token.unwrap_or(false))))
            })
            .collect();
        let total_consumed_e8s: u64 = stables_consumed
            .iter()
            .map(|(ledger, &amount)| {
                let (decimals, is_lp) =
                    registry_snapshot.get(ledger).copied().unwrap_or((8, false));
                if is_lp {
                    vps.get(ledger)
                        .map(|&vp| lp_to_usd_e8s(amount, vp))
                        .unwrap_or(0)
                } else {
                    normalize_to_e8s(amount, decimals)
                }
            })
            .sum();

        if total_consumed_e8s == 0 {
            return Ok(());
        }

        // Phase 3: For each opted-in depositor, reduce their token balances and add collateral gains.
        // Track actual deductions per token to avoid rounding drift between aggregate and individual totals.
        let mut actual_deductions_per_token: BTreeMap<Principal, u64> = BTreeMap::new();
        let mut total_collateral_distributed: u64 = 0;

        for principal in &opted_in_principals {
            let mut user_consumed_e8s: u64 = 0;

            if let Some(position) = self.deposits.get_mut(principal) {
                for token_ledger in stables_consumed.keys() {
                    let user_balance = position
                        .stablecoin_balances
                        .get(token_ledger)
                        .copied()
                        .unwrap_or(0);
                    if user_balance == 0 {
                        continue;
                    }

                    let user_share_native = exact_debits
                        .get(&(*principal, *token_ledger))
                        .copied()
                        .unwrap_or(0);

                    // Reduce balance
                    if let Some(bal) = position.stablecoin_balances.get_mut(token_ledger) {
                        *bal = bal
                            .checked_sub(user_share_native)
                            .ok_or(StabilityPoolError::SystemBusy)?;
                    }

                    // Track actual deduction for aggregate update
                    let deducted = actual_deductions_per_token
                        .entry(*token_ledger)
                        .or_insert(0);
                    *deducted = deducted
                        .checked_add(user_share_native)
                        .ok_or(StabilityPoolError::SystemBusy)?;

                    // Track consumed value in e8s for collateral distribution.
                    // LP tokens valued at virtual price, not face value.
                    let (decimals, is_lp) = registry_snapshot
                        .get(token_ledger)
                        .copied()
                        .unwrap_or((8, false));
                    let share_e8s = if is_lp {
                        vps.get(token_ledger)
                            .map(|&vp| lp_to_usd_e8s(user_share_native, vp))
                            .unwrap_or(0)
                    } else {
                        normalize_to_e8s(user_share_native, decimals)
                    };
                    user_consumed_e8s = user_consumed_e8s
                        .checked_add(share_e8s)
                        .ok_or(StabilityPoolError::SystemBusy)?;
                }

                // Distribute collateral proportional to e8s consumed
                if user_consumed_e8s > 0 {
                    let user_collateral = (collateral_gained as u128 * user_consumed_e8s as u128
                        / total_consumed_e8s as u128)
                        as u64;
                    let gain = position
                        .collateral_gains
                        .entry(collateral_type)
                        .or_insert(0);
                    *gain = gain
                        .checked_add(user_collateral)
                        .ok_or(StabilityPoolError::SystemBusy)?;
                    total_collateral_distributed = total_collateral_distributed
                        .checked_add(user_collateral)
                        .ok_or(StabilityPoolError::SystemBusy)?;
                }
            }
        }

        // Phase 3b: Assign collateral rounding dust to first opted-in depositor
        let collateral_dust = collateral_gained.saturating_sub(total_collateral_distributed);
        if collateral_dust > 0 {
            if let Some(first) = opted_in_principals.first() {
                if let Some(pos) = self.deposits.get_mut(first) {
                    let gain = pos.collateral_gains.entry(collateral_type).or_insert(0);
                    *gain = gain
                        .checked_add(collateral_dust)
                        .ok_or(StabilityPoolError::SystemBusy)?;
                }
            }
        }

        // Phase 4: Update aggregate totals using ACTUAL deductions (not stables_consumed)
        // to prevent rounding dust drift that would cause validate_state() to fail.
        for (token_ledger, &actual_deducted) in &actual_deductions_per_token {
            if let Some(total) = self.total_stablecoin_balances.get_mut(token_ledger) {
                *total = total
                    .checked_sub(actual_deducted)
                    .ok_or(StabilityPoolError::SystemBusy)?;
            }
        }

        // Phase 5: Record in history
        self.record_liquidation_in_history(PoolLiquidationRecord {
            vault_id,
            timestamp,
            stables_consumed: stables_consumed.clone(),
            collateral_gained,
            collateral_type,
            depositors_count: opted_in_principals.len() as u64,
            collateral_price_e8s: Some(collateral_price_e8s),
        });

        // Phase 6: Clean up empty positions
        self.deposits.retain(|_, pos| !pos.is_empty());

        // SP-001 regression fence: per-depositor balances must sum to the
        // aggregate total after the full gains pass. Violations indicate a
        // double-deduction or divergent-update bug (debug builds only — the
        // field-level assertions above are already proportional-sound).
        self.validate_state()
            .map_err(|_| StabilityPoolError::SystemBusy)?;
        Ok(())
    }

    /// Build the complete chain-liquidation debit and claim plan without
    /// mutating state. Integer remainders are assigned in principal order.
    pub(crate) fn plan_chain_liquidation_gains_at(
        &self,
        vault_id: u64,
        chain_sentinel: Principal,
        stables_consumed: &BTreeMap<Principal, u64>,
        cfx_gained_native: u128,
    ) -> Result<ChainLiquidationGainsPlan, StabilityPoolError> {
        let fail = |reason: &str| StabilityPoolError::LiquidationFailed {
            vault_id,
            reason: reason.to_string(),
        };
        if !self.is_chain_collateral_sentinel(&chain_sentinel)
            || cfx_gained_native == 0
            || stables_consumed.is_empty()
            || stables_consumed.values().any(|amount| *amount == 0)
        {
            return Err(fail("invalid chain collateral absorb accounting input"));
        }
        let opted_in: Vec<Principal> = self
            .deposits
            .iter()
            .filter(|(_, position)| position.is_opted_in_for_chain(&chain_sentinel))
            .map(|(principal, _)| *principal)
            .collect();
        if opted_in.is_empty() {
            return Err(StabilityPoolError::InsufficientPoolBalance);
        }

        let mut debits: BTreeMap<Principal, BTreeMap<Principal, u64>> = BTreeMap::new();
        let mut aggregate_after = BTreeMap::new();
        let mut owner_value_e8s: BTreeMap<Principal, u64> = BTreeMap::new();
        let vps = self.virtual_prices();
        let mut total_value_e8s = 0u64;

        for (ledger, &amount) in stables_consumed {
            let aggregate = self.total_stablecoin_balances.get(ledger).copied().unwrap_or(0);
            let all_positions = self.deposits.values().try_fold(0u64, |sum, position| {
                sum.checked_add(position.stablecoin_balances.get(ledger).copied().unwrap_or(0))
            });
            if all_positions != Some(aggregate) || aggregate < amount {
                return Err(fail("chain absorb stablecoin aggregate does not cover the full burn"));
            }
            let opted_total = opted_in.iter().try_fold(0u64, |sum, principal| {
                sum.checked_add(
                    self.deposits
                        .get(principal)
                        .and_then(|position| position.stablecoin_balances.get(ledger))
                        .copied()
                        .unwrap_or(0),
                )
            }).ok_or_else(|| fail("chain opted-in stablecoin total overflow"))?;
            if opted_total < amount {
                return Err(fail("chain absorb exceeds opted-in stablecoin backing"));
            }

            let mut ledger_debits = BTreeMap::new();
            let mut planned = 0u64;
            for principal in &opted_in {
                let balance = self.deposits[principal]
                    .stablecoin_balances.get(ledger).copied().unwrap_or(0);
                if balance == 0 { continue; }
                let share = u64::try_from(u128::from(amount) * u128::from(balance)
                    / u128::from(opted_total))
                    .map_err(|_| fail("chain stablecoin share overflow"))?;
                if share > 0 {
                    ledger_debits.insert(*principal, share);
                    planned = planned.checked_add(share)
                        .ok_or_else(|| fail("chain stablecoin debit sum overflow"))?;
                }
            }
            let mut remainder = amount.checked_sub(planned)
                .ok_or_else(|| fail("chain proportional debit exceeded burn"))?;
            for principal in &opted_in {
                if remainder == 0 { break; }
                let balance = self.deposits[principal]
                    .stablecoin_balances.get(ledger).copied().unwrap_or(0);
                let assigned = ledger_debits.get(principal).copied().unwrap_or(0);
                let available = balance.checked_sub(assigned)
                    .ok_or_else(|| fail("chain debit exceeds owner balance"))?;
                let extra = remainder.min(available);
                if extra > 0 {
                    ledger_debits.insert(*principal, assigned.checked_add(extra)
                        .ok_or_else(|| fail("chain owner debit overflow"))?);
                    remainder -= extra;
                }
            }
            if remainder != 0 || ledger_debits.values().try_fold(0u64, |sum, debit| sum.checked_add(*debit)) != Some(amount) {
                return Err(fail("chain absorb could not plan the exact stablecoin debit"));
            }
            aggregate_after.insert(*ledger, aggregate.checked_sub(amount)
                .ok_or_else(|| fail("chain aggregate underflow"))?);

            let (decimals, is_lp) = self.stablecoin_registry.get(ledger)
                .map(|config| (config.decimals, config.is_lp_token.unwrap_or(false)))
                .unwrap_or((8, false));
            let total_value = if is_lp {
                vps.get(ledger).map(|vp| lp_to_usd_e8s(amount, *vp)).unwrap_or(0)
            } else { normalize_to_e8s(amount, decimals) };
            total_value_e8s = total_value_e8s.checked_add(total_value)
                .ok_or_else(|| fail("chain consumed stablecoin value overflow"))?;
            for (principal, debit) in &ledger_debits {
                let value = if is_lp {
                    vps.get(ledger).map(|vp| lp_to_usd_e8s(*debit, *vp)).unwrap_or(0)
                } else { normalize_to_e8s(*debit, decimals) };
                let owner_total = owner_value_e8s.entry(*principal).or_insert(0);
                *owner_total = owner_total.checked_add(value)
                    .ok_or_else(|| fail("chain owner consumed value overflow"))?;
            }
            debits.insert(*ledger, ledger_debits);
        }
        if total_value_e8s == 0 {
            return Err(StabilityPoolError::InsufficientPoolBalance);
        }
        let owner_weight = owner_value_e8s.values().try_fold(0u64, |sum, value| sum.checked_add(*value))
            .ok_or_else(|| fail("chain owner value total overflow"))?;
        if owner_weight == 0 {
            return Err(StabilityPoolError::InsufficientPoolBalance);
        }

        let mut claim_credits = BTreeMap::new();
        let mut claims_planned = 0u128;
        for (principal, &weight) in &owner_value_e8s {
            if weight == 0 { continue; }
            let quotient = cfx_gained_native / u128::from(owner_weight);
            let remainder = cfx_gained_native % u128::from(owner_weight);
            let base = quotient.checked_mul(u128::from(weight))
                .ok_or_else(|| fail("chain native claim multiplication overflow"))?;
            let fraction = remainder.checked_mul(u128::from(weight))
                .ok_or_else(|| fail("chain native claim remainder overflow"))?
                / u128::from(owner_weight);
            let credit = base.checked_add(fraction)
                .ok_or_else(|| fail("chain native claim credit overflow"))?;
            claims_planned = claims_planned.checked_add(credit)
                .ok_or_else(|| fail("chain native claim total overflow"))?;
            if credit > 0 {
                let current = self.deposits[principal].cfx_claims.as_ref()
                    .and_then(|claims| claims.get(&chain_sentinel)).copied().unwrap_or(0);
                current.checked_add(credit)
                    .ok_or_else(|| fail("chain depositor native claim overflow"))?;
                claim_credits.insert(*principal, credit);
            }
        }
        let dust = cfx_gained_native.checked_sub(claims_planned)
            .ok_or_else(|| fail("chain native claims exceed collateral"))?;
        if dust > 0 {
            let first = owner_value_e8s.iter().find(|(_, weight)| **weight > 0)
                .map(|(principal, _)| *principal)
                .ok_or_else(|| fail("chain collateral has no eligible claimant"))?;
            let current = self.deposits[&first].cfx_claims.as_ref()
                .and_then(|claims| claims.get(&chain_sentinel)).copied().unwrap_or(0);
            let prior_credit = claim_credits.get(&first).copied().unwrap_or(0);
            current.checked_add(prior_credit)
                .and_then(|value| value.checked_add(dust))
                .ok_or_else(|| fail("chain dust claim overflow"))?;
            claim_credits.insert(first, prior_credit.checked_add(dust)
                .ok_or_else(|| fail("chain dust credit overflow"))?);
        }
        let next_liquidations_executed = self.total_liquidations_executed.checked_add(1)
            .ok_or_else(|| fail("total liquidation counter exhausted"))?;

        Ok(ChainLiquidationGainsPlan {
            vault_id,
            chain_sentinel,
            debits,
            aggregate_after,
            claim_credits,
            collateral_native: cfx_gained_native,
            next_liquidations_executed,
        })
    }

    /// Commit a fully checked plan and its unique backend source. Every
    /// fallible check runs before the first write.
    pub(crate) fn commit_chain_absorb_gains(
        &mut self,
        plan: ChainLiquidationGainsPlan,
        claim_source: Option<(u64, u128)>,
    ) -> Result<(), StabilityPoolError> {
        let fail = |reason: &str| StabilityPoolError::LiquidationFailed {
            vault_id: plan.vault_id,
            reason: reason.to_string(),
        };
        if let Some((claim_id, claim_amount_native)) = claim_source {
            if claim_amount_native == 0 || claim_amount_native != plan.collateral_native {
                return Err(fail("backend chain claim amount differs from planned collateral"));
            }
        }
        for (ledger, owners) in &plan.debits {
            let amount = owners.values().try_fold(0u64, |sum, debit| sum.checked_add(*debit))
                .ok_or_else(|| fail("planned chain debit sum overflow"))?;
            let aggregate = self.total_stablecoin_balances.get(ledger).copied().unwrap_or(0);
            if aggregate.checked_sub(amount) != plan.aggregate_after.get(ledger).copied() {
                return Err(fail("chain aggregate changed after accounting was planned"));
            }
            for (principal, debit) in owners {
                let balance = self.deposits.get(principal)
                    .and_then(|position| position.stablecoin_balances.get(ledger)).copied().unwrap_or(0);
                if balance < *debit {
                    return Err(fail("chain depositor balance changed after accounting was planned"));
                }
            }
        }
        let planned_claim_total = plan.claim_credits.values().try_fold(0u128, |sum, credit| sum.checked_add(*credit))
            .ok_or_else(|| fail("planned chain claim total overflow"))?;
        if planned_claim_total != plan.collateral_native {
            return Err(fail("planned owner claims do not equal confirmed collateral"));
        }
        for (principal, credit) in &plan.claim_credits {
            let current = self.deposits.get(principal)
                .and_then(|position| position.cfx_claims.as_ref())
                .and_then(|claims| claims.get(&plan.chain_sentinel)).copied().unwrap_or(0);
            current.checked_add(*credit)
                .ok_or_else(|| fail("chain depositor claim changed or overflowed after planning"))?;
        }
        if self.total_liquidations_executed.checked_add(1)
            != Some(plan.next_liquidations_executed)
        {
            return Err(fail("liquidation counter changed after accounting was planned"));
        }

        // This checked insert is the first mutation. It validates amount and
        // uniqueness before writing; no fallible work follows it.
        if let Some((claim_id, claim_amount_native)) = claim_source {
            self.record_chain_claim_source(plan.vault_id, plan.chain_sentinel, claim_id, claim_amount_native)?;
        }
        for (ledger, owners) in plan.debits {
            for (principal, debit) in owners {
                *self.deposits.get_mut(&principal).unwrap().stablecoin_balances.get_mut(&ledger).unwrap() -= debit;
            }
            self.total_stablecoin_balances.insert(ledger, plan.aggregate_after[&ledger]);
        }
        for (principal, credit) in plan.claim_credits {
            let claim = self.deposits.get_mut(&principal).unwrap().cfx_claims
                .get_or_insert_with(BTreeMap::new).entry(plan.chain_sentinel).or_insert(0);
            *claim += credit;
        }
        self.total_liquidations_executed = plan.next_liquidations_executed;
        Ok(())
    }

    pub fn process_chain_liquidation_gains_at(
        &mut self,
        vault_id: u64,
        chain_sentinel: Principal,
        stables_consumed: &BTreeMap<Principal, u64>,
        cfx_gained_native: u128,
        _collateral_price_e8s: u64,
        _timestamp: u64,
    ) -> Result<(), StabilityPoolError> {
        let plan = self.plan_chain_liquidation_gains_at(
            vault_id, chain_sentinel, stables_consumed, cfx_gained_native,
        )?;
        self.commit_chain_absorb_gains(plan, None)
    }

    // ─── Query Helpers ───

    pub fn get_pool_status(&self) -> StabilityPoolStatus {
        let vps = self.virtual_prices();
        let total_e8s: u64 = self
            .total_stablecoin_balances
            .iter()
            .map(|(ledger, &amount)| {
                let config = self.stablecoin_registry.get(ledger);
                if config
                    .map(|c| c.is_lp_token.unwrap_or(false))
                    .unwrap_or(false)
                {
                    vps.get(ledger)
                        .map(|&vp| lp_to_usd_e8s(amount, vp))
                        .unwrap_or(0)
                } else {
                    let decimals = config.map(|c| c.decimals).unwrap_or(8);
                    normalize_to_e8s(amount, decimals)
                }
            })
            .sum();

        let total_collateral_gains: BTreeMap<Principal, u64> = {
            let mut gains = BTreeMap::new();
            for record in &self.liquidation_history {
                *gains.entry(record.collateral_type).or_insert(0) += record.collateral_gained;
            }
            gains
        };

        StabilityPoolStatus {
            total_deposits_e8s: total_e8s,
            total_depositors: self.deposits.len() as u64,
            total_liquidations_executed: self.total_liquidations_executed,
            stablecoin_balances: self.total_stablecoin_balances.clone(),
            collateral_gains: total_collateral_gains,
            stablecoin_registry: self.stablecoin_registry.values().cloned().collect(),
            collateral_registry: self.collateral_registry.values().cloned().collect(),
            emergency_paused: self.configuration.emergency_pause,
            total_interest_received_e8s: self.total_interest_received_e8s.unwrap_or(0),
            eligible_icusd_per_collateral: self.eligible_icusd_per_collateral(),
            eligible_usd_per_collateral: Some(self.eligible_usd_per_collateral()),
        }
    }

    /// For each collateral type, compute the total icUSD balance (e8s) held by
    /// depositors who are opted in to that collateral type.
    ///
    /// This is the denominator for the borrowing-interest APY. Interest is
    /// distributed only to icUSD balances; including 3USD or ck-stable
    /// deposits here would understate the APY without changing payouts.
    fn eligible_icusd_per_collateral(&self) -> Vec<(Principal, u64)> {
        self.collateral_registry
            .keys()
            .filter(|ct| **ct != ckdoge_collateral())
            .map(|ct| {
                let eligible: u64 = self
                    .deposits
                    .values()
                    .filter(|pos| self.position_opted_in_for(pos, ct))
                    .map(|pos| pos.icusd_value(&self.stablecoin_registry))
                    .sum();
                (*ct, eligible)
            })
            .collect()
    }

    /// Per-collateral liquidation capacity across every accepted stablecoin.
    /// This must remain distinct from the icUSD-only interest denominator.
    fn eligible_usd_per_collateral(&self) -> Vec<(Principal, u64)> {
        let virtual_prices = self.virtual_prices();
        self.collateral_registry
            .keys()
            .filter(|ct| **ct != ckdoge_collateral())
            .map(|ct| {
                let eligible: u64 = self
                    .deposits
                    .values()
                    .filter(|pos| self.position_opted_in_for(pos, ct))
                    .map(|pos| pos.total_usd_value(&self.stablecoin_registry, &virtual_prices))
                    .sum();
                (*ct, eligible)
            })
            .collect()
    }

    pub fn get_user_position(&self, user: &Principal) -> Option<UserStabilityPosition> {
        self.deposits.get(user).map(|pos| UserStabilityPosition {
            stablecoin_balances: pos.stablecoin_balances.clone(),
            collateral_gains: pos.collateral_gains.clone(),
            cfx_claims: pos.cfx_claims.clone(),
            opted_out_collateral: pos.opted_out_collateral.iter().cloned().collect(),
            eligible_interest_collateral: Some(
                self.collateral_registry
                    .keys()
                    .filter(|collateral| **collateral != ckdoge_collateral()
                        && self.position_opted_in_for(pos, collateral))
                    .copied()
                    .collect(),
            ),
            native_payout_addresses: Some(pos.native_payout_addresses.clone().unwrap_or_default()),
            native_payout_destination_tags: Some(
                pos.native_payout_destination_tags
                    .clone()
                    .unwrap_or_default(),
            ),
            deposit_timestamp: pos.deposit_timestamp,
            total_claimed_gains: pos.total_claimed_gains.clone(),
            total_usd_value_e8s: pos
                .total_usd_value(&self.stablecoin_registry, self.virtual_prices()),
            total_interest_earned_e8s: pos.total_interest_earned_e8s.unwrap_or(0),
        })
    }

    // ─── Fee Accounting ───

    /// Deduct an exact backend-verified ledger fee and allocate proportional
    /// shares, assigning floor-rounding remainder deterministically so depositor
    /// balances and the aggregate both fall by the full fee.
    pub fn deduct_exact_fee_from_pool(
        &mut self,
        token_ledger: Principal,
        fee: u64,
    ) -> Result<(), StabilityPoolError> {
        if fee == 0 {
            return Ok(());
        }
        let total = self
            .total_stablecoin_balances
            .get(&token_ledger)
            .copied()
            .unwrap_or(0);
        if total < fee {
            return Err(StabilityPoolError::SystemBusy);
        }

        let mut allocations = Vec::new();
        let mut position_total = 0u128;
        let mut deducted = 0u64;
        for (principal, position) in &self.deposits {
            let balance = position
                .stablecoin_balances
                .get(&token_ledger)
                .copied()
                .unwrap_or(0);
            position_total = position_total
                .checked_add(balance as u128)
                .ok_or(StabilityPoolError::SystemBusy)?;
            if balance == 0 {
                continue;
            }
            let share = ((fee as u128 * balance as u128) / total as u128) as u64;
            deducted = deducted
                .checked_add(share)
                .ok_or(StabilityPoolError::SystemBusy)?;
            allocations.push((*principal, balance, share));
        }
        if position_total != total as u128 || deducted > fee {
            return Err(StabilityPoolError::SystemBusy);
        }

        let mut remainder = fee - deducted;
        for (_, balance, share) in allocations.iter_mut() {
            if remainder == 0 {
                break;
            }
            if *share < *balance {
                *share += 1;
                remainder -= 1;
            }
        }
        if remainder != 0 {
            return Err(StabilityPoolError::SystemBusy);
        }

        for (principal, _, share) in allocations {
            if let Some(position) = self.deposits.get_mut(&principal) {
                if let Some(balance) = position.stablecoin_balances.get_mut(&token_ledger) {
                    *balance -= share;
                    if *balance == 0 {
                        position.stablecoin_balances.remove(&token_ledger);
                    }
                }
            }
        }
        if let Some(aggregate) = self.total_stablecoin_balances.get_mut(&token_ledger) {
            *aggregate -= fee;
        }
        Ok(())
    }

    // ─── Admin Balance Correction ───

    /// Set a depositor's balance for a specific token to `correct_amount`,
    /// adjusting the aggregate total accordingly.  Used to fix phantom balances
    /// that exist in state but not on the actual ledger.
    pub fn correct_balance(
        &mut self,
        user: Principal,
        token_ledger: Principal,
        correct_amount: u64,
    ) -> String {
        let old_amount = self
            .deposits
            .get(&user)
            .and_then(|pos| pos.stablecoin_balances.get(&token_ledger).copied())
            .unwrap_or(0);

        if old_amount == correct_amount {
            return format!(
                "No change needed: user {} balance for {} is already {}",
                user, token_ledger, correct_amount
            );
        }

        let diff = old_amount as i128 - correct_amount as i128;

        if let Some(pos) = self.deposits.get_mut(&user) {
            if correct_amount == 0 {
                pos.stablecoin_balances.remove(&token_ledger);
            } else {
                pos.stablecoin_balances.insert(token_ledger, correct_amount);
            }
            if pos.is_empty() {
                self.deposits.remove(&user);
            }
        }

        // Adjust aggregate total
        if let Some(total) = self.total_stablecoin_balances.get_mut(&token_ledger) {
            if diff > 0 {
                *total = total.saturating_sub(diff as u64);
            } else {
                *total = total.saturating_add((-diff) as u64);
            }
        }

        format!(
            "Corrected {} balance for {}: {} -> {}",
            token_ledger, user, old_amount, correct_amount
        )
    }

    /// Set a depositor's collateral gain for a specific collateral type to `correct_amount`.
    /// Used to fix drift between tracked gains and actual ledger balance (e.g., transfer fee dust).
    pub fn correct_collateral_gain(
        &mut self,
        user: Principal,
        collateral_ledger: Principal,
        correct_amount: u64,
    ) -> String {
        let old_amount = self
            .deposits
            .get(&user)
            .and_then(|pos| pos.collateral_gains.get(&collateral_ledger).copied())
            .unwrap_or(0);

        if old_amount == correct_amount {
            return format!(
                "No change needed: user {} gain for {} is already {}",
                user, collateral_ledger, correct_amount
            );
        }

        if let Some(pos) = self.deposits.get_mut(&user) {
            if correct_amount == 0 {
                pos.collateral_gains.remove(&collateral_ledger);
            } else {
                pos.collateral_gains
                    .insert(collateral_ledger, correct_amount);
            }
        }

        format!(
            "Corrected {} collateral gain for {}: {} -> {}",
            collateral_ledger, user, old_amount, correct_amount
        )
    }

    // ─── State Validation ───

    pub fn validate_state(&self) -> Result<(), String> {
        for (ledger, &tracked_total) in &self.total_stablecoin_balances {
            let computed_total: u64 = self
                .deposits
                .values()
                .map(|pos| pos.stablecoin_balances.get(ledger).copied().unwrap_or(0))
                .sum();
            if computed_total != tracked_total {
                return Err(format!(
                    "Stablecoin total mismatch for {}: tracked={}, computed={}",
                    ledger, tracked_total, computed_total
                ));
            }
        }
        Ok(())
    }

    /// Whether a durable journal can resume the exact economic operation for
    /// this vault after an upgrade. A restored runtime marker that has no such
    /// journal must never be interpreted as proof that the call had no effect.
    pub fn has_durable_liquidation_intent_for_vault(&self, vault_id: u64) -> bool {
        self.get_pending_ordinary_liquidation_for_vault(vault_id)
            .is_some()
            || self.get_pending_three_usd_absorb(vault_id).is_some()
            || self.get_pending_native_xrp_absorb(vault_id).is_some()
            || self.get_pending_chain_absorb(vault_id).is_some()
    }

    pub fn is_legacy_liquidation_quarantined(&self, vault_id: u64) -> bool {
        self.legacy_ambiguous_liquidation_vaults
            .as_ref()
            .is_some_and(|vaults| vaults.contains(&vault_id))
    }

    pub fn has_legacy_ambiguous_liquidation_quarantine(&self) -> bool {
        self.legacy_ambiguous_liquidation_vaults
            .as_ref()
            .is_some_and(|vaults| !vaults.is_empty())
    }

    pub fn legacy_ambiguous_liquidation_vaults(&self) -> Vec<u64> {
        self.legacy_ambiguous_liquidation_vaults
            .as_ref()
            .map(|vaults| vaults.iter().copied().collect())
            .unwrap_or_default()
    }

    /// Classify every predecessor runtime marker before timers restart.
    /// Journal-backed operations retain their durable row and become eligible
    /// for their existing exact-identity recovery path. Unmatched operations
    /// are moved to an explicit durable quarantine instead of being cleared or
    /// retried on an unproved assumption.
    pub fn reconcile_legacy_in_flight_liquidations_after_upgrade(
        &mut self,
    ) -> (usize, usize) {
        let restored = std::mem::take(&mut self.in_flight_liquidations);
        let mut recoverable = 0usize;
        let mut ambiguous = 0usize;
        for vault_id in restored {
            if self.has_durable_liquidation_intent_for_vault(vault_id) {
                recoverable += 1;
            } else {
                self.legacy_ambiguous_liquidation_vaults
                    .get_or_insert_with(BTreeSet::new)
                    .insert(vault_id);
                ambiguous += 1;
            }
        }
        (recoverable, ambiguous)
    }

    /// Release only the quarantine marker. The caller-facing admin endpoint
    /// requires an emergency pause and no concurrent pool operation; any
    /// necessary balance correction must be completed separately first.
    pub fn release_legacy_liquidation_quarantine(&mut self, vault_id: u64) -> bool {
        self.legacy_ambiguous_liquidation_vaults
            .as_mut()
            .is_some_and(|vaults| vaults.remove(&vault_id))
    }
}

// ─── Thread-local state + accessors ───

thread_local! {
    static STATE: RefCell<StabilityPoolState> = RefCell::new(StabilityPoolState::default());
}

pub fn mutate_state<F, R>(f: F) -> R
where
    F: FnOnce(&mut StabilityPoolState) -> R,
{
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn read_state<F, R>(f: F) -> R
where
    F: FnOnce(&StabilityPoolState) -> R,
{
    STATE.with(|s| f(&s.borrow()))
}

pub fn replace_state(state: StabilityPoolState) {
    STATE.with(|s| {
        *s.borrow_mut() = state;
    });
}

/// Serialize state into the MemoryManager-backed snapshot cell (called from
/// pre_upgrade). Legacy offset-zero snapshots are read and migrated by
/// `load_from_stable_memory` before the manager is initialized.
pub fn save_to_stable_memory() {
    STATE.with(|s| crate::receipt_store::save_snapshot(&s.borrow()));
}

/// Pre-IC-S-001 snapshot of `StabilityPoolState` (before the `pending_refunds`
/// and `next_pending_refund_id` fields). The new fields are `opt`, so the
/// current decoder already accepts old bytes; this snapshot is the mandated
/// versioned fallback (UPG-001 chain) in case that ever changes.
#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct StabilityPoolStateV1 {
    pub deposits: BTreeMap<Principal, DepositPosition>,
    pub total_stablecoin_balances: BTreeMap<Principal, u64>,
    pub stablecoin_registry: BTreeMap<Principal, StablecoinConfig>,
    pub collateral_registry: BTreeMap<Principal, CollateralInfo>,
    pub protocol_canister_id: Principal,
    pub configuration: PoolConfiguration,
    pub liquidation_history: Vec<PoolLiquidationRecord>,
    pub in_flight_liquidations: BTreeSet<u64>,
    pub total_liquidations_executed: u64,
    pub pool_creation_timestamp: u64,
    #[serde(default)]
    pub total_interest_received_e8s: Option<u64>,
    #[serde(default)]
    pub token_consecutive_failures: Option<BTreeMap<Principal, u32>>,
    #[serde(default)]
    pub cached_virtual_prices: Option<BTreeMap<Principal, u128>>,
    #[serde(default)]
    pub protocol_reserve_address: Option<Principal>,
    pub is_initialized: bool,
    #[serde(default)]
    pub pool_events: Option<Vec<PoolEvent>>,
    #[serde(default)]
    pub next_event_id: Option<u64>,
}

impl From<StabilityPoolStateV1> for StabilityPoolState {
    fn from(v1: StabilityPoolStateV1) -> Self {
        Self {
            deposits: v1.deposits,
            total_stablecoin_balances: v1.total_stablecoin_balances,
            stablecoin_registry: v1.stablecoin_registry,
            collateral_registry: v1.collateral_registry,
            chain_collateral_sentinels: Some(BTreeSet::new()),
            chain_claim_sources: Some(BTreeMap::new()),
            pending_chain_absorbs: Some(BTreeMap::new()),
            pending_legacy_chain_burn_compensations: Some(BTreeMap::new()),
            quarantined_legacy_chain_burns: Some(BTreeMap::new()),
            completed_chain_absorbs: Some(BTreeMap::new()),
            pending_native_xrp_absorbs: Some(BTreeMap::new()),
            chain_absorb_auto_config: Some(ChainAbsorbAutoConfig::default()),
            chain_absorb_auto_last_tick: None,
            completed_cfx_claim_payout_recoveries: Some(BTreeMap::new()),
            completed_cfx_claim_payout_recovery_floor: Some(BTreeMap::new()),
            protocol_canister_id: v1.protocol_canister_id,
            configuration: v1.configuration,
            liquidation_history: v1.liquidation_history,
            in_flight_liquidations: v1.in_flight_liquidations,
            legacy_ambiguous_liquidation_vaults: Some(BTreeSet::new()),
            pending_three_usd_absorbs: Some(BTreeMap::new()),
            next_three_usd_absorb_id: Some(1),
            three_usd_absorb_recovery_cursor: None,
            completed_three_usd_absorbs: Some(BTreeSet::new()),
            pending_ordinary_liquidations: Some(BTreeMap::new()),
            completed_ordinary_liquidations: Some(BTreeMap::new()),
            next_ordinary_liquidation_nonce: Some(1),
            ordinary_liquidation_vault_index: Some(BTreeMap::new()),
            ordinary_liquidation_recovery_cursor: None,
            total_liquidations_executed: v1.total_liquidations_executed,
            pool_creation_timestamp: v1.pool_creation_timestamp,
            total_interest_received_e8s: v1.total_interest_received_e8s,
            token_consecutive_failures: v1.token_consecutive_failures,
            cached_virtual_prices: v1.cached_virtual_prices,
            protocol_reserve_address: v1.protocol_reserve_address,
            interest_treasury: None,
            unallocated_interest_forward_batches: Some(BTreeMap::new()),
            next_unallocated_interest_forward_batch_id: Some(0),
            unallocated_interest_mint_index: Some(BTreeMap::new()),
            is_initialized: v1.is_initialized,
            pool_events: v1.pool_events,
            next_event_id: v1.next_event_id,
            pending_refunds: Some(BTreeMap::new()),
            next_pending_refund_id: Some(0),
            pending_refund_attempts: Some(BTreeMap::new()),
            pending_refund_attempt_initialization: Some(BTreeSet::new()),
            last_deposit_transfer_created_at: None,
            pending_outbound_payouts: Some(BTreeMap::new()),
            pending_withdrawals: Some(BTreeMap::new()),
            last_outbound_payout_created_at_ns: None,
            completed_outbound_payouts: Some(BTreeMap::new()),
            deposit_intent_high_watermarks: Some(BTreeMap::new()),
            pending_deposit_intents: Some(BTreeMap::new()),
            completed_deposit_intents: Some(BTreeMap::new()),
            deposit_intent_archive_proofs: Some(BTreeMap::new()),
            processed_interest_mint_blocks: Some(BTreeSet::new()),
            processed_interest_mint_block_high_watermark: None,
            legacy_interest_mint_receipt_floor: Some(LegacyInterestMintReceiptFloor { through: None }),
            interest_recovery: None,
            interest_recovery_bootstrap_hold: None,
            conversion_intents: Some(BTreeMap::new()),
            conversion_high_watermarks: Some(BTreeMap::new()),
        }
    }
}

/// Try to deserialize a stability pool state snapshot, walking known schema
/// versions in order. Returns `None` if no version successfully decodes.
///
/// Adding a new schema (UPG-001 multi-version fallback): when a non-additive
/// change ships, copy the current `StabilityPoolState` definition as
/// `StabilityPoolStateVN` (with the appropriate `From<StabilityPoolStateVN>
/// for StabilityPoolState` conversion) and add a fallback branch below before
/// the existing ones. Keep at least the previous 2 to 3 versions.
pub fn try_decode_state(bytes: &[u8]) -> Option<StabilityPoolState> {
    // v-current.
    if let Ok(state) = Decode!(bytes, StabilityPoolState) {
        return Some(state);
    }
    // v1: pre-IC-S-001 (no pending_refunds / next_pending_refund_id).
    if let Ok(prev) = Decode!(bytes, StabilityPoolStateV1) {
        return Some(prev.into());
    }
    None
}

/// Restore state from stable memory (called from post_upgrade).
///
/// UPG-001 fix: rather than trapping on decode failure (which bricks the
/// canister until a hotfix wasm with a compatible decoder is shipped), walk
/// the known-version fallback chain via `try_decode_state`. If every known
/// version fails, TRAP (audit 2026-06-05, UPG-101).
///
/// The previous behavior wiped to empty state, which ZEROES every depositor's
/// position — the most destructive possible outcome for a stability pool and
/// exactly the 2026-05-18 silent-state-wipe incident class. Trapping instead
/// keeps the canister on its old wasm with stable memory intact, so an operator
/// can ship a wasm with a matching `StabilityPoolStateVN` snapshot and recover
/// every position. This matches the backend (UPG-001) and the other satellites,
/// which all trap-not-wipe on an undecodable snapshot.
pub fn load_from_stable_memory() {
    // Decode a bounded raw-offset candidate before accepting any MGR prefix:
    // the legacy length word can itself begin with those three bytes.
    let existing_layout = crate::receipt_store::inspect_existing_layout();
    let mut state = match existing_layout {
        crate::receipt_store::ExistingStableLayout::Empty => {
            crate::receipt_store::init_layout();
            let state = read_state(|state| state.clone());
            crate::receipt_store::save_snapshot(&state);
            // V2 migration (including the permanent interest receipt map) is
            // finalized by post_upgrade only after its bounded migration succeeds.
            crate::receipt_store::set_layout_version(1);
            return;
        }
        crate::receipt_store::ExistingStableLayout::MemoryManager => {
            crate::receipt_store::init_layout();
            let version = crate::receipt_store::layout_version();
            if version != 1 && version != crate::receipt_store::LAYOUT_VERSION {
                ic_cdk::trap(&format!(
                    "unsupported SP stable-memory layout version {version}"
                ));
            }
            let mut state = crate::receipt_store::load_snapshot().unwrap_or_else(|| {
                ic_cdk::trap("SP MemoryManager layout is missing its state snapshot")
            });
            if let Err(reason) = crate::receipt_store::validate_compatibility_cache(&mut state) {
                ic_cdk::trap(&reason);
            }
            replace_state(state);
            return;
        }
        crate::receipt_store::ExistingStableLayout::Legacy(state) => {
            // Decode the complete raw snapshot first, then remove only its
            // legacy length prefix before MemoryManager claims offset zero.
            // Any later trap rolls the whole upgrade back under IC semantics.
            crate::receipt_store::clear_legacy_header_before_manager_init();
            state
        }
        crate::receipt_store::ExistingStableLayout::Invalid(preview) => {
            let preview_len = preview.len();
            let preview_hex: String = preview
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            log!(
                INFO,
                "CRITICAL UPG-001/UPG-101: SP raw stable snapshot failed all known schema decoders and did not have a valid MemoryManager header. \
                 first_{}_bytes_hex={}. Trapping before initializing MemoryManager so the predecessor bytes remain intact.",
                preview_len,
                preview_hex
            );
            ic_cdk::trap(
                "stability_pool post_upgrade: stable memory is neither a decodable predecessor snapshot nor a valid MemoryManager layout; refusing to overwrite it",
            );
        }
    };

    crate::receipt_store::init_layout();

    if let Err(reason) = crate::receipt_store::migrate_legacy_state(&mut state) {
        ic_cdk::trap(&format!(
            "SP legacy receipt migration rejected a duplicate owner/timestamp key: {reason}"
        ));
    }

    // Marker is written last. A trap anywhere before here rolls the entire
    // upgrade back to the raw predecessor blob under IC upgrade atomicity.
    crate::receipt_store::save_snapshot(&state);
    crate::receipt_store::set_layout_version(1);
    replace_state(state);
}

// ──────────────────────────────────────────────────────────────
// Unit tests
// ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use candid::Encode;

    fn deposit_intent_for_test(caller: Principal, seq: u64, amount: u64) -> DepositIntent {
        let ledger = Principal::from_slice(&[70]);
        DepositIntent {
            caller,
            intent_seq: seq,
            token_ledger: ledger,
            amount,
            from: icrc_ledger_types::icrc1::account::Account {
                owner: caller,
                subaccount: None,
            },
            to: icrc_ledger_types::icrc1::account::Account {
                owner: Principal::from_slice(&[71]),
                subaccount: None,
            },
            memo: [b"RSPDI001".as_slice(), caller.as_slice(), &seq.to_be_bytes()].concat(),
            created_at_time_ns: 100 + seq,
            history_start_index: Some(3),
            history_next_index: Some(3),
            history_tip: Some(3),
            expected_block_index: None,
            dispatch_started: false,
            last_error: None,
        }
    }

    fn ordinary_intent_for_test(
        request_id: [u8; 32],
        vault_id: u64,
    ) -> crate::ordinary_liquidation::OrdinaryLiquidationIntent {
        let owner = Principal::from_slice(&[72]);
        crate::ordinary_liquidation::OrdinaryLiquidationIntent {
            request_id,
            vault_id,
            collateral_type: Principal::from_slice(&[73]),
            payment: rumi_protocol_backend::state::SpLiquidationPayment::Icusd,
            stable_ledger: Principal::from_slice(&[74]),
            stable_decimals: 8,
            requested_debt_e8s: 100,
            max_gross_raw: 100,
            participant_snapshot: vec![crate::ordinary_liquidation::ParticipantBalance {
                owner,
                balance_raw: 100,
                opted_in: true,
            }],
            quote: None,
            approval: None,
            approval_attempted: false,
            approval_block_index: None,
            revoke_fee_raw: 0,
            backend_attempted: false,
            phase: crate::ordinary_liquidation::OrdinaryLiquidationPhase::Prepared,
            last_error: None,
            created_at_ns: 1,
            updated_at_ns: 1,
        }
    }

    #[test]
    fn ordinary_admission_and_completion_tombstone_are_idempotent() {
        let request_id = crate::ordinary_liquidation::ordinary_request_id(88, 1);
        let intent = ordinary_intent_for_test(request_id, 88);
        let mut state = StabilityPoolState::default();
        assert_eq!(state.admit_ordinary_liquidation(intent.clone()).unwrap(), intent.clone());
        assert_eq!(state.get_pending_ordinary_liquidation_for_vault(88), Some(intent));

        let first = state
            .complete_ordinary_liquidation_no_effect(
                request_id,
                crate::ordinary_liquidation::OrdinaryLiquidationPhase::Cancelled,
                "cancelled before dispatch".into(),
                9,
            )
            .unwrap();
        assert!(state.get_pending_ordinary_liquidation(&request_id).is_none());
        assert_eq!(state.get_completed_ordinary_liquidation(&request_id).unwrap().result, first);
        let replay = state
            .complete_ordinary_liquidation_no_effect(
                request_id,
                crate::ordinary_liquidation::OrdinaryLiquidationPhase::Cancelled,
                "different late callback".into(),
                10,
            )
            .unwrap();
        assert_eq!(replay, first);
    }

    #[test]
    fn deposit_intent_reservation_is_monotonic_caller_scoped_and_upgrade_safe() {
        let caller = Principal::from_slice(&[41]);
        let other = Principal::from_slice(&[42]);
        let mut state = StabilityPoolState::default();
        let first = deposit_intent_for_test(caller, 1, 500);
        assert_eq!(state.reserve_deposit_intent(first.clone()), Ok(()));

        // A second tab cannot reserve another sequence while the first is held.
        assert_eq!(
            state.reserve_deposit_intent(deposit_intent_for_test(caller, 2, 500)),
            Err(DepositIntentReserveError::Active(1))
        );
        assert_eq!(state.reserve_deposit_intent(deposit_intent_for_test(other, 1, 500)), Ok(()));

        let bytes = Encode!(&state).expect("encode unresolved deposit intents");
        let restored = try_decode_state(&bytes).expect("decode unresolved deposit intents");
        assert_eq!(restored.pending_deposit_intent(caller), Some(first));
        assert_eq!(restored.deposit_intent_status(caller, 1).high_watermark, 1);
        assert_eq!(restored.deposit_intent_status(caller, 1).next_seq, None);
        assert!(matches!(
            restored.deposit_intent_status(caller, 1).active_intent,
            Some(DepositIntentResult::Pending { intent_seq: 1, .. })
        ));
    }

    #[test]
    fn deposit_intent_archive_proof_cursor_survives_stable_round_trip() {
        let caller = Principal::from_slice(&[45]);
        let mut state = StabilityPoolState::default();
        let mut intent = deposit_intent_for_test(caller, 1, 500);
        state.reserve_deposit_intent(intent.clone()).unwrap();
        intent.history_tip = Some(20);
        assert!(state.update_deposit_intent(intent.clone()));
        let progress = DepositIntentArchiveProofProgress {
            token_ledger: intent.token_ledger,
            intent_seq: intent.intent_seq,
            transfer_digest: [9; 32],
            history_segment: true,
            segment_start_index: 3,
            pinned_history_tip: Some(20),
            exact_match: Some((5, [8; 32])),
            possible_mismatch: false,
            multiple_exact_matches: false,
            latest_verified_block_index: 7,
            next_block_index: 8,
            prior_block_hash: [7; 32],
        };
        assert!(state.save_deposit_intent_archive_proof(caller, progress.clone()));

        let bytes = Encode!(&state).expect("encode archived receipt proof cursor");
        let restored = try_decode_state(&bytes).expect("decode archived receipt proof cursor");
        assert_eq!(restored.deposit_intent_archive_proof(caller), Some(progress));
        assert_eq!(restored.pending_deposit_intent(caller), Some(intent));
    }

    #[test]
    fn deposit_intent_completion_credits_once_and_terminal_replay_returns_receipt() {
        let caller = Principal::from_slice(&[43]);
        let mut state = StabilityPoolState::default();
        let intent = deposit_intent_for_test(caller, 1, 500);
        state.reserve_deposit_intent(intent.clone()).unwrap();
        let completed = DepositIntentResult::Completed {
            intent_seq: 1,
            token_ledger: intent.token_ledger,
            amount: intent.amount,
            block_index: 19,
        };
        assert!(state.finalize_deposit_intent(caller, 1, completed.clone(), 777));
        assert!(!state.finalize_deposit_intent(caller, 1, completed.clone(), 778));
        assert_eq!(
            state.deposits[&caller].stablecoin_balances[&intent.token_ledger],
            intent.amount
        );
        assert_eq!(state.total_stablecoin_balances[&intent.token_ledger], intent.amount);
        let status = state.deposit_intent_status(caller, 1);
        assert_eq!(status.intent, Some(completed.clone()));
        assert_eq!(status.active_intent, None);
        assert_eq!(status.next_seq, Some(2));
        assert!(state.validate_state().is_ok());
    }

    #[test]
    fn deposit_intent_confirmed_no_effect_releases_sequence_without_credit() {
        let caller = Principal::from_slice(&[45]);
        let mut state = StabilityPoolState::default();
        let intent = deposit_intent_for_test(caller, 1, 500);
        state.reserve_deposit_intent(intent.clone()).unwrap();
        assert!(state.release_deposit_intent_no_effect(caller, 1));
        assert!(!state.deposits.contains_key(&caller));
        let status = state.deposit_intent_status(caller, 1);
        assert_eq!(status.intent, None);
        assert_eq!(status.high_watermark, 0);
        assert_eq!(status.next_seq, Some(1));
        assert!(state.reserve_deposit_intent(deposit_intent_for_test(caller, 1, 600)).is_ok());
    }

    #[test]
    fn stale_no_effect_cannot_clear_a_pending_intent_or_lower_its_replay_floor() {
        let caller = Principal::from_slice(&[47]);
        let mut state = StabilityPoolState::default();
        state
            .reserve_deposit_intent(deposit_intent_for_test(caller, 1, 500))
            .unwrap();
        state
            .deposit_intent_high_watermarks
            .as_mut()
            .unwrap()
            .insert(caller, 2);
        assert!(!state.release_deposit_intent_no_effect(caller, 1));
        assert_eq!(state.pending_deposit_intent(caller).unwrap().intent_seq, 1);
        assert_eq!(state.deposit_intent_status(caller, 1).high_watermark, 2);
    }

    #[test]
    fn no_effect_after_success_preserves_the_prior_successful_sequence_floor() {
        let caller = Principal::from_slice(&[48]);
        let mut state = StabilityPoolState::default();
        let first = deposit_intent_for_test(caller, 1, 500);
        state.reserve_deposit_intent(first.clone()).unwrap();
        let receipt = DepositIntentResult::Completed {
            intent_seq: 1,
            token_ledger: first.token_ledger,
            amount: first.amount,
            block_index: 31,
        };
        assert!(state.finalize_deposit_intent(caller, 1, receipt, 777));
        state
            .reserve_deposit_intent(deposit_intent_for_test(caller, 2, 500))
            .unwrap();
        assert!(state.release_deposit_intent_no_effect(caller, 2));
        let status = state.deposit_intent_status(caller, 2);
        assert_eq!(status.high_watermark, 1);
        assert_eq!(status.next_seq, Some(2));
        assert!(state.completed_deposit_intent(caller, 1).is_some());
    }

    #[test]
    fn deposit_intent_capacity_bounds_permanent_and_pending_admission() {
        let mut state = StabilityPoolState::default();
        let caller = Principal::from_slice(&[46]);
        let mut intent = deposit_intent_for_test(caller, 1, 500);
        state
            .deposit_intent_high_watermarks
            .as_mut()
            .unwrap()
            .extend((0..MAX_DEPOSIT_INTENT_CALLERS).map(|n| {
                let mut bytes = [0u8; 29];
                bytes[..8].copy_from_slice(&(n as u64).to_be_bytes());
                (Principal::from_slice(&bytes), 1)
            }));
        let encoded_watermarks = Encode!(state.deposit_intent_high_watermarks.as_ref().unwrap())
            .expect("encode capped caller watermarks");
        // Includes the Candid header/type table and 29-byte principals.
        assert_eq!(encoded_watermarks.len(), 3_900_018);
        assert_eq!(
            state.reserve_deposit_intent(intent.clone()),
            Err(DepositIntentReserveError::CapacityReached)
        );

        state.deposit_intent_high_watermarks = Some(BTreeMap::new());
        state.pending_deposit_intents = Some(BTreeMap::new());
        state.pending_deposit_intents.as_mut().unwrap().extend(
            (0..MAX_PENDING_DEPOSIT_INTENTS).map(|n| {
                let bytes = n.to_be_bytes();
                let principal = Principal::from_slice(&bytes);
                (principal, deposit_intent_for_test(principal, 1, 1))
            }),
        );
        // Use an unrelated caller so only the global pending bound rejects it.
        intent.caller = Principal::from_slice(&[250, 251]);
        assert_eq!(
            state.reserve_deposit_intent(intent),
            Err(DepositIntentReserveError::CapacityReached)
        );
    }

    #[test]
    fn pruned_intent_status_keeps_watermark_without_claiming_no_effect() {
        let caller = Principal::from_slice(&[44]);
        let mut state = StabilityPoolState::default();
        state
            .deposit_intent_high_watermarks
            .as_mut()
            .unwrap()
            .insert(caller, 9);
        let status = state.deposit_intent_status(caller, 9);
        assert_eq!(status.high_watermark, 9);
        assert_eq!(status.next_seq, Some(10));
        assert_eq!(status.intent, None);
        assert_eq!(status.active_intent, None);
    }

    #[test]
    fn deposit_transfer_timestamps_are_unique_within_a_round_and_persisted() {
        let mut state = StabilityPoolState::default();
        assert_eq!(state.reserve_deposit_transfer_timestamp(10).unwrap(), 10);
        assert_eq!(state.reserve_deposit_transfer_timestamp(10).unwrap(), 11);
        assert_eq!(state.reserve_deposit_transfer_timestamp(9).unwrap(), 12);
        assert_eq!(state.last_deposit_transfer_created_at, Some(12));
        assert_eq!(state.reserve_deposit_transfer_timestamp(13).unwrap(), 13);
        state.last_deposit_transfer_created_at = Some(u64::MAX);
        assert!(state.reserve_deposit_transfer_timestamp(u64::MAX).is_err());
    }
    #[test]
    fn outbound_claim_same_key_serializes_and_first_rejection_restores_new_gains() {
        let caller = Principal::from_slice(&[31]);
        let ledger = Principal::from_slice(&[41]);
        let recipient = icrc_ledger_types::icrc1::account::Account {
            owner: caller,
            subaccount: None,
        };
        let mut state = StabilityPoolState::default();
        let mut position = DepositPosition::new(1);
        position.collateral_gains.insert(ledger, 5_000_000);
        state.deposits.insert(caller, position);

        let payout = state
            .prepare_collateral_payout(caller, ledger, 1_000_000, recipient, 10, vec![7, 8, 9])
            .unwrap()
            .unwrap();
        assert_eq!(payout.gross_amount, 5_000_000);
        assert_eq!(payout.transfer_amount, 4_000_000);
        assert_eq!(payout.transfer_fee, 1_000_000);
        assert!(matches!(
            state.begin_outbound_payout_retry(caller, ledger),
            Err(StabilityPoolError::SystemBusy)
        ));

        // A second call that completed its own fee lookup cannot reserve or pay the same gains.
        assert!(matches!(
            state.prepare_collateral_payout(caller, ledger, 1_000_000, recipient, 11, vec![1],),
            Err(StabilityPoolError::SystemBusy)
        ));

        // Preserve gains accrued after reservation when the first dispatch is definitively rejected.
        state
            .deposits
            .get_mut(&caller)
            .unwrap()
            .collateral_gains
            .insert(ledger, 300_000);
        assert!(state
            .reject_outbound_payout_without_effect(caller, ledger, &payout, "BadFee".into(), 12,)
            .unwrap());
        let position = state.deposits.get(&caller).unwrap();
        assert_eq!(position.collateral_gains.get(&ledger), Some(&5_300_000));
        assert_eq!(position.total_claimed_gains.get(&ledger), None);
        assert!(state.pending_outbound_payouts_for(&caller).is_empty());
        assert!(state.completed_outbound_payouts_for(&caller).is_empty());
        assert!(state.pool_events().is_empty());
    }

    #[test]
    fn reconciliation_lease_cooldown_and_generation_block_late_callbacks() {
        let caller = Principal::from_slice(&[33]);
        let ledger = Principal::from_slice(&[43]);
        let recipient = icrc_ledger_types::icrc1::account::Account { owner: caller, subaccount: None };
        let mut state = StabilityPoolState::default();
        let mut position = DepositPosition::new(1);
        position.collateral_gains.insert(ledger, 2_000_000);
        state.deposits.insert(caller, position);
        let payout = state.prepare_collateral_payout(caller, ledger, 1_000_000, recipient, 30, vec![9]).unwrap().unwrap();
        assert!(state.mark_outbound_payout_ambiguous(caller, ledger, &payout, "lost reply".into()));

        let first = state.begin_outbound_payout_reconciliation(caller, ledger, 100).unwrap();
        assert!(state.record_outbound_payout_candidate(caller, ledger, &first, Some(7), "7".into()));
        let status = state.pending_outbound_payouts_for(&caller);
        assert_eq!(status[0].candidate_block_index, Some(7));
        assert_eq!(status[0].candidate_block_index_raw.as_deref(), Some("7"));
        assert!(matches!(state.begin_outbound_payout_reconciliation(caller, ledger, 101), Err(StabilityPoolError::SystemBusy)));
        assert!(state.mark_outbound_payout_ambiguous(caller, ledger, &first, "wrong candidate block".into()));
        assert!(matches!(state.begin_outbound_payout_reconciliation(caller, ledger, 101), Err(StabilityPoolError::LedgerTransferFailed { .. })));

        let second = state.begin_outbound_payout_reconciliation(caller, ledger, 100 + 30_000_000_000).unwrap();
        assert_ne!(first.dispatch_generation, second.dispatch_generation);
        assert!(!state.complete_outbound_payout(caller, ledger, &first, 7, 200));
        assert!(state.pending_outbound_payout(&caller, &ledger).is_some());

        state.reconcile_pending_outbound_payouts_after_upgrade();
        let after_upgrade = state.begin_outbound_payout_retry(caller, ledger).unwrap();
        assert_ne!(second.dispatch_generation, after_upgrade.dispatch_generation);
        assert!(!state.complete_outbound_payout(caller, ledger, &second, 7, 300));
        assert!(state.pending_outbound_payout(&caller, &ledger).is_some());
    }

    #[test]
    fn completed_receipts_do_not_block_new_pending_claims() {
        let owner = Principal::from_slice(&[35]);
        let ledger = Principal::from_slice(&[45]);
        let other_owner = Principal::from_slice(&[36]);
        let other_ledger = Principal::from_slice(&[46]);
        let recipient = icrc_ledger_types::icrc1::account::Account { owner, subaccount: None };
        let mut state = StabilityPoolState::default();
        let template = PendingOutboundPayout {
            gross_amount: 2, transfer_amount: 1, transfer_fee: 1, recipient,
            from_subaccount: None, transfer_memo: vec![1], transfer_created_at_time_ns: 1,
            dispatch_in_flight: false, ambiguous_seen: false, last_error: None,
            dispatch_generation: 1, reconciliation_attempts: 0,
            last_reconciliation_at_ns: None, candidate_block_index: None,
            candidate_block_index_raw: None,
        };
        let completed = state.completed_outbound_payouts.as_mut().unwrap();
        for index in 0..(MAX_RECENT_OUTBOUND_PAYOUTS as u64 + 1) {
            let mut payout = template.clone();
            payout.transfer_created_at_time_ns = index;
            completed.insert((owner, ledger, index), CompletedOutboundPayout {
                payout, block_index: index, completed_at_ns: index,
            });
        }
        for (user, token) in [(owner, ledger), (other_owner, other_ledger)] {
            let mut position = DepositPosition::new(1);
            position.collateral_gains.insert(token, 2);
            state.deposits.insert(user, position);
        }
        assert!(state.prepare_collateral_payout(owner, ledger, 1, recipient, 20_000, vec![2]).unwrap().is_some());
        assert_eq!(state.completed_outbound_payouts.as_ref().unwrap().len(), MAX_RECENT_OUTBOUND_PAYOUTS + 1);
        assert_eq!(state.pending_outbound_payouts.as_ref().unwrap().len(), 1);
        state.reconcile_pending_outbound_payouts_after_upgrade();
        assert!(state.prepare_collateral_payout(other_owner, other_ledger, 1,
                icrc_ledger_types::icrc1::account::Account { owner: other_owner, subaccount: None },
                20_001, vec![3]).unwrap().is_some());
        assert_eq!(state.deposits.get(&other_owner).unwrap().collateral_gains.get(&other_ledger), None);
        assert_eq!(state.pending_outbound_payouts.as_ref().unwrap().get(&(other_owner, other_ledger)).unwrap().gross_amount, 2);
        assert_eq!(state.pending_outbound_payouts.as_ref().unwrap().len(), 2);
    }

    #[test]
    fn claimed_gains_counter_overflow_fails_before_reservation() {
        let caller = Principal::from_slice(&[34]);
        let ledger = Principal::from_slice(&[44]);
        let recipient = icrc_ledger_types::icrc1::account::Account { owner: caller, subaccount: None };
        let mut state = StabilityPoolState::default();
        let mut position = DepositPosition::new(1);
        position.collateral_gains.insert(ledger, 2);
        position.total_claimed_gains.insert(ledger, u64::MAX);
        state.deposits.insert(caller, position);
        assert!(matches!(state.prepare_collateral_payout(caller, ledger, 1, recipient, 40, vec![]), Err(StabilityPoolError::LedgerTransferFailed { .. })));
        assert_eq!(state.deposits.get(&caller).unwrap().collateral_gains.get(&ledger), Some(&2));
        assert!(state.pending_outbound_payout(&caller, &ledger).is_none());
    }

    #[test]
    fn ambiguous_claim_retry_keeps_tuple_and_only_one_completion_receipt() {
        let caller = Principal::from_slice(&[32]);
        let ledger = Principal::from_slice(&[42]);
        let recipient = icrc_ledger_types::icrc1::account::Account {
            owner: caller,
            subaccount: None,
        };
        let mut state = StabilityPoolState::default();
        let mut position = DepositPosition::new(1);
        position.collateral_gains.insert(ledger, 2_000_000);
        state.deposits.insert(caller, position);

        let payout = state
            .prepare_collateral_payout(caller, ledger, 1_000_000, recipient, 20, vec![4, 5])
            .unwrap()
            .unwrap();
        assert!(state.mark_outbound_payout_ambiguous(
            caller,
            ledger,
            &payout,
            "transport timeout".into(),
        ));
        // Simulate newer collateral gain accounting while the old payout is held.
        state
            .deposits
            .get_mut(&caller)
            .unwrap()
            .collateral_gains
            .insert(ledger, 250_000);

        let retry = state.begin_outbound_payout_retry(caller, ledger).unwrap();
        assert_eq!(retry.gross_amount, payout.gross_amount);
        assert_eq!(retry.transfer_amount, payout.transfer_amount);
        assert_eq!(retry.transfer_fee, payout.transfer_fee);
        assert_eq!(retry.transfer_memo, payout.transfer_memo);
        assert_eq!(
            retry.transfer_created_at_time_ns,
            payout.transfer_created_at_time_ns
        );
        assert!(!state
            .reject_outbound_payout_without_effect(caller, ledger, &retry, "BadFee".into(), 21,)
            .unwrap());
        let held = state.pending_outbound_payout(&caller, &ledger).unwrap();
        assert!(held.ambiguous_seen);
        assert!(!held.dispatch_in_flight);
        assert_eq!(
            state
                .deposits
                .get(&caller)
                .unwrap()
                .collateral_gains
                .get(&ledger),
            Some(&250_000)
        );
        assert_eq!(
            state
                .deposits
                .get(&caller)
                .unwrap()
                .total_claimed_gains
                .get(&ledger),
            None
        );
        assert!(state.pool_events().is_empty());

        let retry = state.begin_outbound_payout_retry(caller, ledger).unwrap();
        let mut wrong = retry.clone();
        wrong.transfer_amount += 1;
        assert!(!state.complete_outbound_payout(caller, ledger, &wrong, 7, 22));
        assert!(state.pending_outbound_payout(&caller, &ledger).is_some());
        assert!(state.complete_outbound_payout(caller, ledger, &retry, 7, 23));
        assert!(!state.complete_outbound_payout(caller, ledger, &retry, 7, 24));
        let position = state.deposits.get(&caller).unwrap();
        assert_eq!(position.collateral_gains.get(&ledger), Some(&250_000));
        assert_eq!(position.total_claimed_gains.get(&ledger), Some(&2_000_000));
        assert_eq!(state.pool_events().len(), 1);
        assert_eq!(state.completed_outbound_payouts_for(&caller).len(), 1);
        assert_eq!(
            state.completed_outbound_payouts_for(&caller)[0].ledger,
            ledger
        );
        assert_eq!(
            state.completed_outbound_payouts_for(&caller)[0].transfer_created_at_time_ns,
            20
        );
    }

    #[test]
    fn interrupted_pending_claim_survives_snapshot_upgrade_with_exact_tuple() {
        let caller = Principal::from_slice(&[38]);
        let ledger = Principal::from_slice(&[48]);
        let recipient = icrc_ledger_types::icrc1::account::Account {
            owner: caller,
            subaccount: None,
        };
        let mut before_upgrade = StabilityPoolState::default();
        let mut position = DepositPosition::new(1);
        position.collateral_gains.insert(ledger, 2_000_000);
        before_upgrade.deposits.insert(caller, position);
        let payout = before_upgrade
            .prepare_collateral_payout(caller, ledger, 1_000_000, recipient, 88, vec![6, 7, 8])
            .unwrap()
            .unwrap();

        // The snapshot is taken while the dispatch is in flight, as it is
        // when an upgrade begins during the ledger await.
        let bytes = Encode!(&before_upgrade).unwrap();
        let mut after_upgrade = try_decode_state(&bytes).expect("decode pending payout snapshot");
        after_upgrade.reconcile_pending_outbound_payouts_after_upgrade();
        let held = after_upgrade
            .pending_outbound_payout(&caller, &ledger)
            .expect("pending payout survives upgrade");
        assert!(!held.dispatch_in_flight);
        assert!(held.ambiguous_seen);
        assert_eq!(held.gross_amount, payout.gross_amount);
        assert_eq!(held.transfer_amount, payout.transfer_amount);
        assert_eq!(held.transfer_fee, payout.transfer_fee);
        assert_eq!(held.recipient, payout.recipient);
        assert_eq!(held.from_subaccount, payout.from_subaccount);
        assert_eq!(held.transfer_memo, payout.transfer_memo);
        assert_eq!(held.transfer_created_at_time_ns, payout.transfer_created_at_time_ns);

        let retry = after_upgrade.begin_outbound_payout_retry(caller, ledger).unwrap();
        assert_eq!(retry.gross_amount, payout.gross_amount);
        assert_eq!(retry.transfer_amount, payout.transfer_amount);
        assert_eq!(retry.transfer_fee, payout.transfer_fee);
        assert_eq!(retry.recipient, payout.recipient);
        assert_eq!(retry.from_subaccount, payout.from_subaccount);
        assert_eq!(retry.transfer_memo, payout.transfer_memo);
        assert_eq!(retry.transfer_created_at_time_ns, payout.transfer_created_at_time_ns);
    }

    use std::collections::BTreeMap;

    // Deterministic test principals
    fn user_a() -> Principal {
        Principal::from_slice(&[1])
    }
    fn user_b() -> Principal {
        Principal::from_slice(&[2])
    }
    fn user_c() -> Principal {
        Principal::from_slice(&[3])
    }
    fn icusd_ledger() -> Principal {
        Principal::from_slice(&[10])
    }
    fn ckusdt_ledger() -> Principal {
        Principal::from_slice(&[11])
    }
    fn ckusdc_ledger() -> Principal {
        Principal::from_slice(&[12])
    }
    fn icp_ledger() -> Principal {
        Principal::from_slice(&[20])
    }
    fn ckbtc_ledger() -> Principal {
        Principal::from_slice(&[21])
    }
    fn cfx_sentinel() -> Principal {
        Principal::from_slice(&[30])
    }
    fn xrp_ledger() -> Principal {
        rumi_protocol_backend::state::xrp_collateral_principal()
    }
    fn valid_xrp_address() -> String {
        "rUn84CUYbNjRoTQ6mSW7BVJPSVJNLb1QLo".to_string()
    }

    /// Build a test state with:
    /// - icUSD (8 decimals, priority 1)
    /// - ckUSDT (6 decimals, priority 2)
    /// - ckUSDC (6 decimals, priority 2)
    /// - ICP collateral (8 decimals, Active)
    /// - ckBTC collateral (8 decimals, Active)
    fn test_state() -> StabilityPoolState {
        let mut state = StabilityPoolState::default();

        state.register_stablecoin(StablecoinConfig {
            ledger_id: icusd_ledger(),
            symbol: "icUSD".to_string(),
            decimals: 8,
            priority: 1,
            is_active: true,
            transfer_fee: Some(100_000),
            is_lp_token: None,
            underlying_pool: None,
        });
        state.register_stablecoin(StablecoinConfig {
            ledger_id: ckusdt_ledger(),
            symbol: "ckUSDT".to_string(),
            decimals: 6,
            priority: 2,
            is_active: true,
            transfer_fee: Some(10_000),
            is_lp_token: None,
            underlying_pool: None,
        });
        state.register_stablecoin(StablecoinConfig {
            ledger_id: ckusdc_ledger(),
            symbol: "ckUSDC".to_string(),
            decimals: 6,
            priority: 2,
            is_active: true,
            transfer_fee: Some(10_000),
            is_lp_token: None,
            underlying_pool: None,
        });

        state.register_collateral(CollateralInfo {
            ledger_id: icp_ledger(),
            symbol: "ICP".to_string(),
            decimals: 8,
            status: CollateralStatus::Active,
        });
        state.register_collateral(CollateralInfo {
            ledger_id: ckbtc_ledger(),
            symbol: "ckBTC".to_string(),
            decimals: 8,
            status: CollateralStatus::Active,
        });
        state.register_collateral(CollateralInfo {
            ledger_id: xrp_ledger(),
            symbol: "XRP".to_string(),
            decimals: 6,
            status: CollateralStatus::Active,
        });

        state
    }

    #[test]
    fn test_known_stablecoin_fee_normalization_repairs_legacy_ckstable_values() {
        let mut state = StabilityPoolState::default();

        state.register_stablecoin(StablecoinConfig {
            ledger_id: ckusdc_ledger(),
            symbol: "ckUSDC".to_string(),
            decimals: 6,
            priority: 2,
            is_active: true,
            transfer_fee: Some(10),
            is_lp_token: None,
            underlying_pool: None,
        });
        state.register_stablecoin(StablecoinConfig {
            ledger_id: ckusdt_ledger(),
            symbol: "ckUSDT".to_string(),
            decimals: 6,
            priority: 2,
            is_active: true,
            transfer_fee: None,
            is_lp_token: None,
            underlying_pool: None,
        });
        state.register_stablecoin(StablecoinConfig {
            ledger_id: Principal::from_slice(&[13]),
            symbol: "3USD".to_string(),
            decimals: 8,
            priority: 0,
            is_active: true,
            transfer_fee: None,
            is_lp_token: Some(true),
            underlying_pool: None,
        });

        assert_eq!(
            state
                .stablecoin_registry
                .get(&ckusdc_ledger())
                .and_then(|c| c.transfer_fee),
            Some(10_000)
        );
        assert_eq!(
            state
                .stablecoin_registry
                .get(&ckusdt_ledger())
                .and_then(|c| c.transfer_fee),
            Some(10_000)
        );
        assert_eq!(
            state
                .stablecoin_registry
                .get(&Principal::from_slice(&[13]))
                .and_then(|c| c.transfer_fee),
            Some(0)
        );
    }

    /// Helper: directly add a deposit without ic_cdk::api::time().
    fn add_deposit_direct(
        state: &mut StabilityPoolState,
        user: Principal,
        token: Principal,
        amount: u64,
    ) {
        let position = state
            .deposits
            .entry(user)
            .or_insert_with(|| DepositPosition::new(0));
        *position.stablecoin_balances.entry(token).or_insert(0) += amount;
        *state.total_stablecoin_balances.entry(token).or_insert(0) += amount;
    }

    #[test]
    fn exact_pool_fee_deduction_assigns_rounding_remainder() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), three_usd_ledger(), 5);
        add_deposit_direct(&mut state, user_b(), three_usd_ledger(), 5);

        state
            .deduct_exact_fee_from_pool(three_usd_ledger(), 1)
            .expect("exact fee is allocated across depositor balances");

        assert_eq!(
            state.deposits[&user_a()].stablecoin_balances[&three_usd_ledger()],
            4
        );
        assert_eq!(
            state.deposits[&user_b()].stablecoin_balances[&three_usd_ledger()],
            5
        );
        assert_eq!(state.total_stablecoin_balances[&three_usd_ledger()], 9);

        assert!(state
            .deduct_exact_fee_from_pool(three_usd_ledger(), 10)
            .is_err());
        assert_eq!(state.total_stablecoin_balances[&three_usd_ledger()], 9);
    }

    #[test]
    fn ingress_and_refund_fees_conserve_the_exact_pool_balance() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), three_usd_ledger(), 5);
        add_deposit_direct(&mut state, user_b(), three_usd_ledger(), 5);
        let ingress_fee: u64 = 2;
        let refund_fee: u64 = 3;

        state
            .deduct_exact_fee_from_pool(
                three_usd_ledger(),
                ingress_fee.checked_add(refund_fee).unwrap(),
            )
            .expect("both verified transfer fees reduce the tracked pool exactly");

        assert_eq!(
            state.total_stablecoin_balances[&three_usd_ledger()],
            10 - ingress_fee - refund_fee
        );
        let depositor_total: u64 = state
            .deposits
            .values()
            .map(|position| {
                position
                    .stablecoin_balances
                    .get(&three_usd_ledger())
                    .copied()
                    .unwrap_or_default()
            })
            .sum();
        assert_eq!(
            depositor_total,
            state.total_stablecoin_balances[&three_usd_ledger()]
        );
    }

    #[test]
    fn two_ledger_fees_consume_exact_dust_across_small_positions() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 1);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 1);
        add_deposit_direct(&mut state, user_c(), icusd_ledger(), 1);

        state
            .deduct_exact_fee_from_pool(icusd_ledger(), 1)
            .expect("approval fee must be charged exactly");
        state
            .deduct_exact_fee_from_pool(icusd_ledger(), 1)
            .expect("transfer-from fee must be charged exactly");

        let depositor_total: u64 = state
            .deposits
            .values()
            .map(|position| {
                position
                    .stablecoin_balances
                    .get(&icusd_ledger())
                    .copied()
                    .unwrap_or(0)
            })
            .sum();
        assert_eq!(depositor_total, 1);
        assert_eq!(state.total_stablecoin_balances[&icusd_ledger()], 1);
        assert!(state.validate_state().is_ok());

        let before = state.clone();
        assert!(state
            .deduct_exact_fee_from_pool(icusd_ledger(), 2)
            .is_err());
        assert_eq!(state.deposits, before.deposits);
        assert_eq!(
            state.total_stablecoin_balances,
            before.total_stablecoin_balances
        );
    }

    // ─── Test: Deposit and Withdrawal ───

    #[test]
    fn test_deposit_and_withdrawal() {
        let mut state = test_state();

        // Add deposits for user_a
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_000_000); // 1 icUSD
        add_deposit_direct(&mut state, user_a(), ckusdt_ledger(), 2_000_000); // 2 ckUSDT

        // Verify balances
        let pos = state.deposits.get(&user_a()).unwrap();
        assert_eq!(
            pos.stablecoin_balances.get(&icusd_ledger()),
            Some(&100_000_000)
        );
        assert_eq!(
            pos.stablecoin_balances.get(&ckusdt_ledger()),
            Some(&2_000_000)
        );

        // Verify aggregate totals
        assert_eq!(
            state.total_stablecoin_balances.get(&icusd_ledger()),
            Some(&100_000_000)
        );
        assert_eq!(
            state.total_stablecoin_balances.get(&ckusdt_ledger()),
            Some(&2_000_000)
        );

        // Partial withdrawal
        state
            .process_withdrawal(user_a(), icusd_ledger(), 30_000_000)
            .unwrap();
        let pos = state.deposits.get(&user_a()).unwrap();
        assert_eq!(
            pos.stablecoin_balances.get(&icusd_ledger()),
            Some(&70_000_000)
        );
        assert_eq!(
            state.total_stablecoin_balances.get(&icusd_ledger()),
            Some(&70_000_000)
        );

        // Full withdrawal of ckUSDT -- zero-balance entry should be cleaned up
        state
            .process_withdrawal(user_a(), ckusdt_ledger(), 2_000_000)
            .unwrap();
        let pos = state.deposits.get(&user_a()).unwrap();
        assert_eq!(pos.stablecoin_balances.get(&ckusdt_ledger()), None);

        // Full withdrawal of remaining icUSD -- empty position should be removed
        state
            .process_withdrawal(user_a(), icusd_ledger(), 70_000_000)
            .unwrap();
        assert!(
            state.deposits.get(&user_a()).is_none(),
            "Empty position should be removed"
        );

        // Attempt to withdraw from nonexistent position
        let err = state
            .process_withdrawal(user_a(), icusd_ledger(), 1)
            .unwrap_err();
        assert!(matches!(err, StabilityPoolError::NoPositionFound));
    }

    #[test]
    fn test_withdrawal_insufficient_balance() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 50_000_000);

        let err = state
            .process_withdrawal(user_a(), icusd_ledger(), 100_000_000)
            .unwrap_err();
        match err {
            StabilityPoolError::InsufficientBalance {
                token,
                required,
                available,
            } => {
                assert_eq!(token, icusd_ledger());
                assert_eq!(required, 100_000_000);
                assert_eq!(available, 50_000_000);
            }
            _ => panic!("Expected InsufficientBalance error"),
        }
    }

    // ─── Test: Token Draw — Single Priority ───

    #[test]
    fn test_token_draw_single_priority() {
        let mut state = test_state();

        // Only ckstables at priority 2: 60 ckUSDT + 40 ckUSDC = 100 USD total
        add_deposit_direct(&mut state, user_a(), ckusdt_ledger(), 60_000_000); // 60 ckUSDT (6 dec)
        add_deposit_direct(&mut state, user_b(), ckusdc_ledger(), 40_000_000); // 40 ckUSDC (6 dec)

        // Draw 50 USD (50_00000000 e8s) worth
        let draw = state.compute_token_draw(50_00000000, &icp_ledger());

        // Proportional: ckUSDT has 60% of the pool, ckUSDC has 40%
        // ckUSDT draw: 50 * 60/100 = 30 USD = 30_000_000 native (6 dec)
        // ckUSDC draw: 50 * 40/100 = 20 USD = 20_000_000 native (6 dec)
        let usdt_draw = draw.get(&ckusdt_ledger()).copied().unwrap_or(0);
        let usdc_draw = draw.get(&ckusdc_ledger()).copied().unwrap_or(0);

        assert_eq!(usdt_draw, 30_000_000, "ckUSDT should contribute 30 USD");
        assert_eq!(usdc_draw, 20_000_000, "ckUSDC should contribute 20 USD");
    }

    // ─── Test: Token Draw — Mixed Priorities ───

    #[test]
    fn test_token_draw_mixed_priorities() {
        let mut state = test_state();

        // ckUSDT (priority 2): 100 USD
        // icUSD (priority 1): 200 USD
        add_deposit_direct(&mut state, user_a(), ckusdt_ledger(), 100_000_000); // 100 ckUSDT
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 200_00000000); // 200 icUSD

        // Draw 80 USD -- should come entirely from ckUSDT (higher priority)
        let draw = state.compute_token_draw(80_00000000, &icp_ledger());

        let usdt_draw = draw.get(&ckusdt_ledger()).copied().unwrap_or(0);
        let icusd_draw = draw.get(&icusd_ledger()).copied().unwrap_or(0);

        assert_eq!(
            usdt_draw, 80_000_000,
            "All 80 USD should come from ckUSDT (priority 2)"
        );
        assert_eq!(icusd_draw, 0, "icUSD (priority 1) should not be touched");
    }

    // ─── Test: Token Draw — Insufficient ckStables ───

    #[test]
    fn test_token_draw_insufficient_ckstables() {
        let mut state = test_state();

        // ckUSDT (priority 2): 30 USD
        // ckUSDC (priority 2): 20 USD
        // icUSD (priority 1): 200 USD
        add_deposit_direct(&mut state, user_a(), ckusdt_ledger(), 30_000_000); // 30 ckUSDT
        add_deposit_direct(&mut state, user_a(), ckusdc_ledger(), 20_000_000); // 20 ckUSDC
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 200_00000000); // 200 icUSD

        // Draw 80 USD -- ckstables can only cover 50, remainder from icUSD
        let draw = state.compute_token_draw(80_00000000, &icp_ledger());

        let usdt_draw = draw.get(&ckusdt_ledger()).copied().unwrap_or(0);
        let usdc_draw = draw.get(&ckusdc_ledger()).copied().unwrap_or(0);
        let icusd_draw = draw.get(&icusd_ledger()).copied().unwrap_or(0);

        // ckstables (priority 2) consumed first: 30 ckUSDT + 20 ckUSDC = 50 USD
        assert_eq!(usdt_draw, 30_000_000, "All ckUSDT consumed");
        assert_eq!(usdc_draw, 20_000_000, "All ckUSDC consumed");

        // Remaining 30 USD comes from icUSD (priority 1)
        assert_eq!(icusd_draw, 30_00000000, "icUSD covers remaining 30 USD");
    }

    // ─── Test: Liquidation Gains Distribution ───

    #[test]
    fn test_liquidation_gains_distribution() {
        let mut state = test_state();

        // 3 depositors with different icUSD balances:
        // user_a: 50 USD, user_b: 30 USD, user_c: 20 USD = 100 USD total
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 50_00000000);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 30_00000000);
        add_deposit_direct(&mut state, user_c(), icusd_ledger(), 20_00000000);

        // Liquidation: 10 USD of debt absorbed, 5 ICP collateral gained
        let mut stables_consumed = BTreeMap::new();
        stables_consumed.insert(icusd_ledger(), 10_00000000); // 10 icUSD consumed

        state.process_liquidation_gains_at(
            1, // vault_id
            icp_ledger(),
            &stables_consumed,
            5_00000000,    // 5 ICP
            7_50000000,    // collateral price $7.50
            1_000_000_000, // timestamp
        ).unwrap();

        // Check proportional reduction of icUSD balances:
        // user_a consumed: 10 * (50/100) = 5 icUSD -> remaining: 45
        // user_b consumed: 10 * (30/100) = 3 icUSD -> remaining: 27
        // user_c consumed: 10 * (20/100) = 2 icUSD -> remaining: 18
        let pos_a = state.deposits.get(&user_a()).unwrap();
        let pos_b = state.deposits.get(&user_b()).unwrap();
        let pos_c = state.deposits.get(&user_c()).unwrap();

        assert_eq!(
            pos_a
                .stablecoin_balances
                .get(&icusd_ledger())
                .copied()
                .unwrap_or(0),
            45_00000000
        );
        assert_eq!(
            pos_b
                .stablecoin_balances
                .get(&icusd_ledger())
                .copied()
                .unwrap_or(0),
            27_00000000
        );
        assert_eq!(
            pos_c
                .stablecoin_balances
                .get(&icusd_ledger())
                .copied()
                .unwrap_or(0),
            18_00000000
        );

        // Check proportional collateral gains:
        // user_a gain: 5 ICP * (5/10) = 2.5 ICP = 2_50000000
        // user_b gain: 5 ICP * (3/10) = 1.5 ICP = 1_50000000
        // user_c gain: 5 ICP * (2/10) = 1.0 ICP = 1_00000000
        assert_eq!(
            pos_a
                .collateral_gains
                .get(&icp_ledger())
                .copied()
                .unwrap_or(0),
            2_50000000
        );
        assert_eq!(
            pos_b
                .collateral_gains
                .get(&icp_ledger())
                .copied()
                .unwrap_or(0),
            1_50000000
        );
        assert_eq!(
            pos_c
                .collateral_gains
                .get(&icp_ledger())
                .copied()
                .unwrap_or(0),
            1_00000000
        );

        // Verify aggregate total was reduced
        assert_eq!(
            state
                .total_stablecoin_balances
                .get(&icusd_ledger())
                .copied()
                .unwrap_or(0),
            90_00000000, // 100 - 10 = 90
        );

        // Verify liquidation history recorded
        assert_eq!(state.liquidation_history.len(), 1);
        assert_eq!(state.liquidation_history[0].vault_id, 1);
        assert_eq!(state.liquidation_history[0].depositors_count, 3);
        assert_eq!(state.total_liquidations_executed, 1);
    }

    // ─── Test: Opt-out Filtering ───

    #[test]
    fn test_opt_out_filtering() {
        let mut state = test_state();

        // user_a: 60 icUSD, user_b: 40 icUSD
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 60_00000000);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 40_00000000);

        // user_b opts out of ICP collateral
        state.opt_out_collateral(&user_b(), icp_ledger()).unwrap();

        // Effective pool for ICP should only include user_a
        let effective = state.effective_pool_for_collateral(&icp_ledger());
        assert_eq!(
            effective, 60_00000000,
            "Only user_a's 60 icUSD should be in effective pool"
        );

        // Effective pool for ckBTC should include both (user_b only opted out of ICP)
        let effective_btc = state.effective_pool_for_collateral(&ckbtc_ledger());
        assert_eq!(
            effective_btc, 100_00000000,
            "Both users should be in ckBTC pool"
        );

        // Token draw for ICP should only draw from user_a's balance
        let draw = state.compute_token_draw(30_00000000, &icp_ledger());
        assert_eq!(draw.get(&icusd_ledger()).copied().unwrap_or(0), 30_00000000);

        // Liquidation gains: only user_a participates for ICP
        let mut stables_consumed = BTreeMap::new();
        stables_consumed.insert(icusd_ledger(), 20_00000000);

        state.process_liquidation_gains_at(
            2,
            icp_ledger(),
            &stables_consumed,
            10_00000000,
            7_50000000,
            2_000_000_000,
        ).unwrap();

        // user_a should lose all 20 icUSD (only opted-in depositor)
        let pos_a = state.deposits.get(&user_a()).unwrap();
        assert_eq!(
            pos_a
                .stablecoin_balances
                .get(&icusd_ledger())
                .copied()
                .unwrap_or(0),
            40_00000000
        );
        assert_eq!(
            pos_a
                .collateral_gains
                .get(&icp_ledger())
                .copied()
                .unwrap_or(0),
            10_00000000
        );

        // user_b should be completely untouched
        let pos_b = state.deposits.get(&user_b()).unwrap();
        assert_eq!(
            pos_b
                .stablecoin_balances
                .get(&icusd_ledger())
                .copied()
                .unwrap_or(0),
            40_00000000
        );
        assert_eq!(
            pos_b
                .collateral_gains
                .get(&icp_ledger())
                .copied()
                .unwrap_or(0),
            0
        );
    }

    #[test]
    fn test_opt_out_duplicate_errors() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);

        // First opt-out succeeds
        state.opt_out_collateral(&user_a(), icp_ledger()).unwrap();

        // Second opt-out of same collateral should fail
        let err = state
            .opt_out_collateral(&user_a(), icp_ledger())
            .unwrap_err();
        assert!(matches!(err, StabilityPoolError::AlreadyOptedOut { .. }));

        // Opt back in
        state.opt_in_collateral(&user_a(), icp_ledger()).unwrap();

        // Double opt-in should fail
        let err = state
            .opt_in_collateral(&user_a(), icp_ledger())
            .unwrap_err();
        assert!(matches!(err, StabilityPoolError::AlreadyOptedIn { .. }));
    }

    #[test]
    fn opt_out_rejects_unregistered_collateral_without_growing_state() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);
        let unknown = Principal::self_authenticating(b"unregistered collateral");
        let before = state.deposits[&user_a()].opted_out_collateral.clone();

        let err = state
            .opt_out_collateral(&user_a(), unknown)
            .unwrap_err();

        assert!(
            matches!(err, StabilityPoolError::CollateralNotFound { ledger } if ledger == unknown)
        );
        assert_eq!(state.deposits[&user_a()].opted_out_collateral, before);
    }

    #[test]
    fn failed_native_and_chain_opt_outs_do_not_initialize_legacy_fields() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);
        state.register_chain_collateral_sentinel(cfx_sentinel());
        let position = state.deposits.get_mut(&user_a()).unwrap();
        position.native_payout_addresses = None;
        position.native_payout_destination_tags = None;
        position.opted_in_chain_collateral = None;

        let xrp_error = state
            .opt_out_collateral(&user_a(), xrp_ledger())
            .unwrap_err();
        assert!(matches!(
            xrp_error,
            StabilityPoolError::AlreadyOptedOut { collateral } if collateral == xrp_ledger()
        ));
        assert!(state.deposits[&user_a()].native_payout_addresses.is_none());
        assert!(state.deposits[&user_a()]
            .native_payout_destination_tags
            .is_none());

        let chain_error = state
            .opt_out_collateral(&user_a(), cfx_sentinel())
            .unwrap_err();
        assert!(matches!(
            chain_error,
            StabilityPoolError::AlreadyOptedOut { collateral } if collateral == cfx_sentinel()
        ));
        assert!(state.deposits[&user_a()]
            .opted_in_chain_collateral
            .is_none());
    }

    #[test]
    fn legacy_bob_participant_can_exit_but_cannot_reenter() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);
        let bob = crate::types::bob_collateral();

        state
            .deposits
            .get_mut(&user_a())
            .unwrap()
            .opted_out_collateral
            .remove(&bob);
        assert_eq!(state.effective_pool_for_collateral(&bob), 10_00000000);

        state.opt_out_collateral(&user_a(), bob).unwrap();
        assert_eq!(state.effective_pool_for_collateral(&bob), 0);

        let err = state.opt_in_collateral(&user_a(), bob).unwrap_err();
        assert!(matches!(err, StabilityPoolError::TokenNotActive { ledger } if ledger == bob));
    }

    #[test]
    fn legacy_exe_participant_can_exit_but_cannot_reenter() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);
        let exe = crate::types::exe_collateral();

        state
            .deposits
            .get_mut(&user_a())
            .unwrap()
            .opted_out_collateral
            .remove(&exe);
        assert_eq!(state.effective_pool_for_collateral(&exe), 10_00000000);

        state.opt_out_collateral(&user_a(), exe).unwrap();
        assert_eq!(state.effective_pool_for_collateral(&exe), 0);

        let err = state.opt_in_collateral(&user_a(), exe).unwrap_err();
        assert!(matches!(err, StabilityPoolError::TokenNotActive { ledger } if ledger == exe));
    }

    #[test]
    fn retired_ckdoge_keeps_legacy_claims_without_advertising_capacity() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);
        let ckdoge = crate::types::ckdoge_collateral();

        state
            .deposits
            .get_mut(&user_a())
            .unwrap()
            .opted_out_collateral
            .remove(&ckdoge);
        state.register_collateral(CollateralInfo {
            ledger_id: ckdoge,
            symbol: "ckDOGE".into(),
            decimals: 8,
            status: CollateralStatus::Active,
        });
        state.deposits.get_mut(&user_a()).unwrap().collateral_gains.insert(ckdoge, 123);
        state.retire_ckdoge();
        state.retire_ckdoge();
        assert_eq!(state.collateral_registry[&ckdoge].status, CollateralStatus::Deprecated);
        assert!(!state.has_pool_capacity(&ckdoge, 0));
        assert!(!state.has_pool_capacity(&ckdoge, 1));
        assert!(state.has_pool_capacity(&icp_ledger(), 10_00000000));
        assert_eq!(state.effective_pool_for_collateral(&ckdoge), 10_00000000);
        let status = state.get_pool_status();
        assert!(!status.eligible_icusd_per_collateral.iter().any(|(id, _)| *id == ckdoge));
        assert!(!status.eligible_usd_per_collateral.unwrap().iter().any(|(id, _)| *id == ckdoge));
        let position = state.get_user_position(&user_a()).unwrap();
        assert!(!position.eligible_interest_collateral.unwrap().contains(&ckdoge));
        assert_eq!(state.get_claimable_icrc_collateral_gains(&user_a())[&ckdoge], 123);

        state.opt_out_collateral(&user_a(), ckdoge).unwrap();
        assert_eq!(state.effective_pool_for_collateral(&ckdoge), 0);

        let err = state.opt_in_collateral(&user_a(), ckdoge).unwrap_err();
        assert!(matches!(err, StabilityPoolError::TokenNotActive { ledger } if ledger == ckdoge));
    }

    #[test]
    fn non_bob_collateral_opt_out_and_reentry_are_unchanged() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);

        state.opt_out_collateral(&user_a(), icp_ledger()).unwrap();
        state.opt_in_collateral(&user_a(), icp_ledger()).unwrap();

        assert!(state.deposits[&user_a()].is_opted_in(&icp_ledger()));
    }

    #[test]
    fn test_opt_no_position_errors() {
        let mut state = test_state();

        // Opt-out on nonexistent position
        let err = state
            .opt_out_collateral(&user_a(), icp_ledger())
            .unwrap_err();
        assert!(matches!(err, StabilityPoolError::NoPositionFound));

        // Opt-in on nonexistent position
        let err = state
            .opt_in_collateral(&user_a(), icp_ledger())
            .unwrap_err();
        assert!(matches!(err, StabilityPoolError::NoPositionFound));
    }

    #[test]
    fn xrp_requires_payout_address_before_participating() {
        let mut state = test_state();

        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 50_00000000);

        assert_eq!(
            state.effective_pool_for_collateral(&xrp_ledger()),
            0,
            "XRP must be opt-in only; default depositors cannot absorb XRP liquidations"
        );
        assert!(
            state
                .compute_token_draw(10_00000000, &xrp_ledger())
                .is_empty(),
            "XRP liquidations must not draw from users without a payout address"
        );

        let err = state
            .opt_in_collateral(&user_a(), xrp_ledger())
            .unwrap_err();
        assert!(matches!(
            err,
            StabilityPoolError::PayoutAddressRequired { .. }
        ));

        state
            .opt_in_native_collateral(&user_a(), xrp_ledger(), valid_xrp_address())
            .unwrap();

        assert_eq!(
            state.native_payout_address(&user_a(), &xrp_ledger()),
            Some(valid_xrp_address()),
        );
        assert_eq!(
            state.effective_pool_for_collateral(&xrp_ledger()),
            100_00000000,
            "only the depositor with an XRP payout address is eligible"
        );

        let draw = state.compute_token_draw(25_00000000, &xrp_ledger());
        assert_eq!(draw.get(&icusd_ledger()).copied().unwrap_or(0), 25_00000000);
    }

    #[test]
    fn opt_in_native_collateral_with_tag_stores_address_and_tag() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);

        state
            .opt_in_native_collateral_with_tag(
                &user_a(),
                xrp_ledger(),
                valid_xrp_address(),
                Some(4_294_967_295),
            )
            .unwrap();

        assert_eq!(
            state.native_payout_address(&user_a(), &xrp_ledger()),
            Some(valid_xrp_address()),
        );
        assert_eq!(
            state.native_payout_destination_tag(&user_a(), &xrp_ledger()),
            Some(4_294_967_295),
        );
    }

    #[test]
    fn opt_in_native_collateral_address_only_wrapper_clears_tag() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);

        state
            .opt_in_native_collateral_with_tag(
                &user_a(),
                xrp_ledger(),
                valid_xrp_address(),
                Some(777),
            )
            .unwrap();
        state
            .opt_in_native_collateral(&user_a(), xrp_ledger(), valid_xrp_address())
            .unwrap();

        assert_eq!(
            state.native_payout_address(&user_a(), &xrp_ledger()),
            Some(valid_xrp_address()),
        );
        assert_eq!(
            state.native_payout_destination_tag(&user_a(), &xrp_ledger()),
            None,
            "the legacy address-only wrapper must not leave a stale destination tag",
        );
    }

    #[test]
    fn get_user_position_exposes_native_payout_destination_tags() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);

        state
            .opt_in_native_collateral_with_tag(
                &user_a(),
                xrp_ledger(),
                valid_xrp_address(),
                Some(123_456),
            )
            .unwrap();

        let position = state.get_user_position(&user_a()).unwrap();
        assert_eq!(
            position
                .native_payout_destination_tags
                .unwrap_or_default()
                .get(&xrp_ledger())
                .copied(),
            Some(123_456),
        );
    }

    #[test]
    fn xrp_sp_absorb_does_not_credit_icrc_collateral_gains() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);
        state
            .opt_in_native_collateral_with_tag(
                &user_a(),
                xrp_ledger(),
                valid_xrp_address(),
                Some(99),
            )
            .unwrap();

        let mut consumed = BTreeMap::new();
        consumed.insert(icusd_ledger(), 20_00000000);
        let rejected = state.process_liquidation_gains_at(
            144,
            xrp_ledger(),
            &consumed,
            5_000_000,
            50_00000000,
            3_000_000_000,
        );
        assert!(matches!(
            rejected,
            Err(StabilityPoolError::LiquidationFailed { .. })
        ));

        let pos_a = state.deposits.get(&user_a()).unwrap();
        assert_eq!(
            pos_a
                .stablecoin_balances
                .get(&icusd_ledger())
                .copied()
                .unwrap_or(0),
            100_00000000,
            "unsafe generic XRP absorption must not deduct SP balances",
        );
        assert_eq!(
            pos_a
                .collateral_gains
                .get(&xrp_ledger())
                .copied()
                .unwrap_or(0),
            0,
            "native XRP must never enter ICRC collateral_gains",
        );
    }

    #[test]
    fn xrp_interest_only_goes_to_address_opted_depositors() {
        let mut state = test_state();

        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 50_00000000);

        state.distribute_interest_revenue(icusd_ledger(), 9_00000000, Some(xrp_ledger()));
        assert_eq!(
            state
                .deposits
                .get(&user_a())
                .unwrap()
                .stablecoin_balances
                .get(&icusd_ledger())
                .copied()
                .unwrap_or(0),
            100_00000000,
            "XRP interest must not be distributed until a depositor provides a payout address"
        );
        assert_eq!(
            state
                .deposits
                .get(&user_b())
                .unwrap()
                .stablecoin_balances
                .get(&icusd_ledger())
                .copied()
                .unwrap_or(0),
            50_00000000,
        );

        state
            .opt_in_native_collateral(&user_a(), xrp_ledger(), valid_xrp_address())
            .unwrap();
        state.distribute_interest_revenue(icusd_ledger(), 9_00000000, Some(xrp_ledger()));

        let pos_a = state.deposits.get(&user_a()).unwrap();
        let pos_b = state.deposits.get(&user_b()).unwrap();
        assert_eq!(
            pos_a
                .stablecoin_balances
                .get(&icusd_ledger())
                .copied()
                .unwrap_or(0),
            109_00000000
        );
        assert_eq!(
            pos_b
                .stablecoin_balances
                .get(&icusd_ledger())
                .copied()
                .unwrap_or(0),
            50_00000000
        );
        assert_eq!(pos_a.total_interest_earned_e8s.unwrap_or(0), 9_00000000);
        assert_eq!(pos_b.total_interest_earned_e8s.unwrap_or(0), 0);
    }

    #[test]
    fn xrp_opt_in_rejects_invalid_payout_address() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);

        let err = state
            .opt_in_native_collateral(&user_a(), xrp_ledger(), "not-an-xrpl-address".to_string())
            .unwrap_err();
        assert!(matches!(
            err,
            StabilityPoolError::InvalidPayoutAddress { .. }
        ));
        assert_eq!(state.native_payout_address(&user_a(), &xrp_ledger()), None);
        assert_eq!(state.effective_pool_for_collateral(&xrp_ledger()), 0);
    }

    #[test]
    fn xrp_opt_out_clears_payout_address_and_tag() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);

        state
            .opt_in_native_collateral_with_tag(
                &user_a(),
                xrp_ledger(),
                valid_xrp_address(),
                Some(321),
            )
            .unwrap();
        state.opt_out_collateral(&user_a(), xrp_ledger()).unwrap();

        assert_eq!(state.native_payout_address(&user_a(), &xrp_ledger()), None);
        assert_eq!(
            state.native_payout_destination_tag(&user_a(), &xrp_ledger()),
            None,
        );
        assert_eq!(state.effective_pool_for_collateral(&xrp_ledger()), 0);
    }

    #[test]
    fn claim_collateral_rejects_native_xrp_before_ledger_call() {
        let state = test_state();
        let err = state
            .ensure_icrc_claimable_collateral(&xrp_ledger())
            .unwrap_err();
        assert!(matches!(
            err,
            StabilityPoolError::PayoutAddressRequired { collateral }
                if collateral == xrp_ledger()
        ));
    }

    #[test]
    fn claim_all_collateral_skips_native_xrp() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);
        let position = state.deposits.get_mut(&user_a()).unwrap();
        position.collateral_gains.insert(icp_ledger(), 500);
        position.collateral_gains.insert(xrp_ledger(), 700);

        let claimable = state.get_claimable_icrc_collateral_gains(&user_a());
        assert_eq!(claimable.get(&icp_ledger()).copied(), Some(500));
        assert!(
            !claimable.contains_key(&xrp_ledger()),
            "claim_all_collateral must skip native XRP instead of routing it through ICRC",
        );
    }

    #[test]
    fn allocation_builder_rejects_over_500_native_xrp_payouts_before_burn() {
        let mut state = test_state();
        for i in 0..501u16 {
            let principal = Principal::from_slice(&i.to_be_bytes());
            add_deposit_direct(&mut state, principal, icusd_ledger(), 1_00000000);
            state
                .opt_in_native_collateral_with_tag(
                    &principal,
                    xrp_ledger(),
                    valid_xrp_address(),
                    None,
                )
                .unwrap();
        }
        let before_total = state
            .total_stablecoin_balances
            .get(&icusd_ledger())
            .copied();
        let mut consumed = BTreeMap::new();
        consumed.insert(icusd_ledger(), 501_00000000);

        let err = state
            .build_native_xrp_payout_allocations(xrp_ledger(), &consumed, 501)
            .unwrap_err();

        assert!(matches!(err, StabilityPoolError::LiquidationFailed { .. }));
        assert_eq!(
            state
                .total_stablecoin_balances
                .get(&icusd_ledger())
                .copied(),
            before_total,
            "allocation fanout rejection must happen before any burn/accounting mutation",
        );
    }

    #[test]
    fn allocation_builder_assigns_dust_to_first_sorted_eligible_depositor() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 1);
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 1);
        state
            .opt_in_native_collateral_with_tag(
                &user_b(),
                xrp_ledger(),
                valid_xrp_address(),
                Some(2),
            )
            .unwrap();
        state
            .opt_in_native_collateral_with_tag(
                &user_a(),
                xrp_ledger(),
                valid_xrp_address(),
                Some(1),
            )
            .unwrap();
        let mut consumed = BTreeMap::new();
        consumed.insert(icusd_ledger(), 2);

        let allocations = state
            .build_native_xrp_payout_allocations(xrp_ledger(), &consumed, 1)
            .unwrap();

        assert_eq!(allocations.len(), 1);
        assert_eq!(allocations[0].claimant, user_a());
        assert_eq!(allocations[0].drops, 1);
        assert_eq!(allocations[0].destination_tag, Some(1));
    }

    #[test]
    fn native_xrp_preferences_preserve_legacy_membership_including_zero_drop_recipients() {
        let mut state = test_state();
        for user in [user_a(), user_b(), user_c()] {
            add_deposit_direct(&mut state, user, icusd_ledger(), 1);
        }
        for (user, tag) in [(user_a(), 1), (user_b(), 2)] {
            state.opt_in_native_collateral_with_tag(&user, xrp_ledger(), valid_xrp_address(), Some(tag)).unwrap();
        }
        let consumed = BTreeMap::from([(icusd_ledger(), 2)]);
        let allocations: Vec<XrpSpPayoutAllocation> = state.build_native_xrp_payout_allocations(xrp_ledger(), &consumed, 1)
            .unwrap().into_iter().map(Into::into).collect();
        assert_eq!(allocations.len(), 1, "rounding omits a payout but never its burn share");
        let plan = crate::liquidation::NativeXrpAbsorbPlan {
            vault_id: 9001, collateral_type: xrp_ledger(), icusd_ledger: icusd_ledger(),
            icusd_minting_account: icrc_ledger_types::icrc1::account::Account { owner: user_c(), subaccount: None },
            icusd_to_burn_e8s: 2, stables_consumed: consumed.clone(), collateral_received_drops: 1,
            collateral_price_e8s: 1, allocations: allocations.clone(),
        };
        let mut intent = crate::liquidation::prepare_or_reuse_native_xrp_absorb_intent_in_state(&mut state, &plan, 1).unwrap();
        intent.eligible_depositors = None; // actual pre-upgrade intent shape
        state.put_pending_native_xrp_absorb(intent).unwrap();
        state.freeze_pending_native_xrp_membership().unwrap();
        state.opt_in_native_collateral_with_tag(&user_a(), xrp_ledger(), valid_xrp_address(), Some(9)).unwrap();
        state.opt_out_collateral(&user_b(), xrp_ledger()).unwrap();
        state.opt_in_native_collateral_with_tag(&user_c(), xrp_ledger(), valid_xrp_address(), Some(3)).unwrap();
        state.freeze_pending_native_xrp_membership().unwrap(); // never re-snapshot edited preferences
        // Exercise the actual stable-state codec after edits and before finalization.
        let mut snapshot = Vec::new();
        ciborium::ser::into_writer(&state, &mut snapshot).unwrap();
        let mut state: StabilityPoolState = ciborium::de::from_reader(snapshot.as_slice()).unwrap();
        let retained = state.get_pending_native_xrp_absorb(9001).unwrap();
        assert_eq!(retained.allocations, allocations);
        assert_eq!(retained.eligible_depositors.as_ref().unwrap(), &vec![user_a(), user_b()]);
        let fresh = state.build_native_xrp_payout_allocations(xrp_ledger(), &consumed, 2).unwrap();
        assert!(fresh.iter().all(|a| a.claimant != user_b()));
        assert_eq!(fresh.iter().find(|a| a.claimant == user_a()).unwrap().destination_tag, Some(9));
        let claims = vec![XrpSpPayoutClaim { claimant: user_a(), claim_id: 333,
            payout_address: allocations[0].payout_address.clone(), destination_tag: Some(1), drops: 1 }];
        state.process_native_xrp_absorb_success_with_membership_at(9001, xrp_ledger(), &consumed, 1,
            &claims, 2, retained.eligible_depositors.as_deref()).unwrap();
        assert_eq!(state.deposits[&user_a()].stablecoin_balances[&icusd_ledger()], 0);
        assert_eq!(state.deposits.get(&user_b())
            .and_then(|position| position.stablecoin_balances.get(&icusd_ledger()))
            .copied().unwrap_or(0), 0);
        assert_eq!(state.deposits[&user_c()].stablecoin_balances[&icusd_ledger()], 1);
        assert_eq!(state.native_xrp_pending_payouts_for(&user_a())[0].destination_tag, Some(1));
        assert_eq!(state.native_payout_destination_tag(&user_a(), &xrp_ledger()), Some(9));
    }

    #[test]
    fn native_xrp_absorb_deducts_full_burned_amount_when_shares_round_down() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 1);
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 1);
        state
            .opt_in_native_collateral_with_tag(
                &user_b(),
                xrp_ledger(),
                valid_xrp_address(),
                Some(2),
            )
            .unwrap();
        state
            .opt_in_native_collateral_with_tag(
                &user_a(),
                xrp_ledger(),
                valid_xrp_address(),
                Some(1),
            )
            .unwrap();
        let mut consumed = BTreeMap::new();
        consumed.insert(icusd_ledger(), 1);
        let payout_claims = vec![XrpSpPayoutClaim {
            claimant: user_a(),
            claim_id: 77,
            payout_address: valid_xrp_address(),
            destination_tag: Some(1),
            drops: 1,
        }];

        state
            .process_native_xrp_absorb_success_at(
                42,
                xrp_ledger(),
                &consumed,
                1,
                &payout_claims,
                123,
            )
            .unwrap();

        assert_eq!(
            state
                .deposits
                .get(&user_a())
                .and_then(|pos| pos.stablecoin_balances.get(&icusd_ledger()).copied()),
            Some(0),
        );
        assert_eq!(
            state
                .deposits
                .get(&user_b())
                .and_then(|pos| pos.stablecoin_balances.get(&icusd_ledger()).copied()),
            Some(1),
        );
        assert_eq!(
            state
                .total_stablecoin_balances
                .get(&icusd_ledger())
                .copied(),
            Some(1),
            "aggregate SP balance must drop by the full burned icUSD amount",
        );
        assert_eq!(state.native_xrp_pending_payouts_for(&user_a()).len(), 1);
    }

    #[test]
    fn native_xrp_absorb_overdraw_rejection_is_atomic() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 1);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 1);
        state
            .opt_in_native_collateral_with_tag(
                &user_a(),
                xrp_ledger(),
                valid_xrp_address(),
                Some(1),
            )
            .unwrap();
        state
            .opt_in_native_collateral_with_tag(
                &user_b(),
                xrp_ledger(),
                valid_xrp_address(),
                Some(2),
            )
            .unwrap();

        let deposits_before = state.deposits.clone();
        let totals_before = state.total_stablecoin_balances.clone();
        let history_before = state.liquidation_history.clone();
        let counter_before = state.total_liquidations_executed;

        let mut consumed = BTreeMap::new();
        consumed.insert(icusd_ledger(), 3);
        let payout_claims = vec![XrpSpPayoutClaim {
            claimant: user_a(),
            claim_id: 78,
            payout_address: valid_xrp_address(),
            destination_tag: Some(1),
            drops: 1,
        }];

        let err = state
            .process_native_xrp_absorb_success_at(
                43,
                xrp_ledger(),
                &consumed,
                1,
                &payout_claims,
                124,
            )
            .unwrap_err();

        assert!(matches!(err, StabilityPoolError::LiquidationFailed { .. }));
        assert_eq!(state.deposits, deposits_before);
        assert_eq!(state.total_stablecoin_balances, totals_before);
        assert_eq!(state.liquidation_history, history_before);
        assert_eq!(state.total_liquidations_executed, counter_before);
        assert!(state.native_xrp_pending_payouts_for(&user_a()).is_empty());
    }

    #[test]
    fn native_xrp_absorb_rejects_reused_claim_id_without_mutation() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 2);
        state
            .opt_in_native_collateral_with_tag(
                &user_a(),
                xrp_ledger(),
                valid_xrp_address(),
                Some(1),
            )
            .unwrap();
        state
            .record_native_xrp_pending_payout(
                user_a(),
                NativeXrpPendingPayout {
                    claim_id: 79,
                    collateral_type: xrp_ledger(),
                    vault_id: 41,
                    drops: 1,
                    payout_address: valid_xrp_address(),
                    destination_tag: Some(1),
                    created_at_ns: 122,
                },
            )
            .unwrap();

        let deposits_before = state.deposits.clone();
        let totals_before = state.total_stablecoin_balances.clone();
        let history_before = state.liquidation_history.clone();
        let counter_before = state.total_liquidations_executed;

        let mut consumed = BTreeMap::new();
        consumed.insert(icusd_ledger(), 1);
        let payout_claims = vec![XrpSpPayoutClaim {
            claimant: user_a(),
            claim_id: 79,
            payout_address: valid_xrp_address(),
            destination_tag: Some(1),
            drops: 1,
        }];

        let err = state
            .process_native_xrp_absorb_success_at(
                44,
                xrp_ledger(),
                &consumed,
                1,
                &payout_claims,
                125,
            )
            .unwrap_err();

        assert!(matches!(err, StabilityPoolError::LiquidationFailed { .. }));
        assert_eq!(state.deposits, deposits_before);
        assert_eq!(state.total_stablecoin_balances, totals_before);
        assert_eq!(state.liquidation_history, history_before);
        assert_eq!(state.total_liquidations_executed, counter_before);
    }

    #[test]
    fn native_xrp_absorb_counter_exhaustion_rejects_before_mutation() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 1);
        state
            .opt_in_native_collateral_with_tag(
                &user_a(),
                xrp_ledger(),
                valid_xrp_address(),
                Some(1),
            )
            .unwrap();
        state.total_liquidations_executed = u64::MAX;

        let deposits_before = state.deposits.clone();
        let totals_before = state.total_stablecoin_balances.clone();
        let history_before = state.liquidation_history.clone();

        let mut consumed = BTreeMap::new();
        consumed.insert(icusd_ledger(), 1);
        let payout_claims = vec![XrpSpPayoutClaim {
            claimant: user_a(),
            claim_id: 80,
            payout_address: valid_xrp_address(),
            destination_tag: Some(1),
            drops: 1,
        }];

        let err = state
            .process_native_xrp_absorb_success_at(
                45,
                xrp_ledger(),
                &consumed,
                1,
                &payout_claims,
                126,
            )
            .unwrap_err();

        assert!(matches!(err, StabilityPoolError::LiquidationFailed { .. }));
        assert_eq!(state.deposits, deposits_before);
        assert_eq!(state.total_stablecoin_balances, totals_before);
        assert_eq!(state.liquidation_history, history_before);
        assert_eq!(state.total_liquidations_executed, u64::MAX);
    }

    #[test]
    #[ignore = "KNOWN GAP: PoolLiquidationRecord.collateral_gained is u64, which cannot hold \
                18-decimal wei (u64 max is only ~18.4 CFX). Fixing this needs a record-shape \
                decision (widen the field, or normalize to e8s and teach every consumer that \
                chain rows mean something different) — see the test body."]
    fn chain_absorb_appends_a_liquidation_history_record() {
        // Same defect the native-XRP path had: `process_chain_liquidation_gains_at`
        // advances `total_liquidations_executed` without pushing a
        // `PoolLiquidationRecord`, so a chain absorb inflates the count while
        // leaving the Earn page's history list unchanged.
        //
        // Deliberately NOT fixed alongside XRP, because it cannot be fixed
        // honestly with the current record shape. Chain claims are `u128` wei
        // (`DepositPosition::cfx_claims`) while `collateral_gained` is `u64`:
        // 2^64-1 wei is ~18.4 CFX, so any realistic absorb saturates. Writing a
        // saturated value would put a silently wrong number in the UI, which is
        // worse than the current absence. Normalizing to e8s would make the same
        // field mean different things per collateral — exactly the kind of
        // implicit contract that produced this class of bug.
        //
        // Low urgency: chain liquidation is disabled-by-default and staging-only.
        // Un-ignore this once the record shape is settled.
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 1_00000000);
        state.opt_in_cfx(&user_a(), cfx_sentinel()).unwrap();
        let mut stables_consumed = BTreeMap::new();
        stables_consumed.insert(icusd_ledger(), 1_00000000);

        let history_before = state.liquidation_history.len();
        state.process_chain_liquidation_gains_at(
            99,
            cfx_sentinel(),
            &stables_consumed,
            20_000 * 1_000_000_000_000_000_000u128,
            5_000_000,
            123,
        ).expect("chain liquidation accounting");

        assert_eq!(
            state.liquidation_history.len(),
            history_before + 1,
            "chain absorb must append a history record, in lockstep with the counter"
        );
        let record = state.liquidation_history.last().expect("history record");
        assert_eq!(record.vault_id, 99);
        assert_eq!(record.collateral_type, cfx_sentinel());
    }

    #[test]
    fn native_xrp_absorb_appends_a_liquidation_history_record() {
        // The XRP absorb path bumps `total_liquidations_executed` but used to
        // skip `liquidation_history` entirely (only the generic ICRC path wrote
        // records). Live consequence: the Earn page's Liquidation History
        // showed no row for a real XRP absorb while the counter climbed, so the
        // count and the list disagreed. The record must be written by the same
        // call that bumps the counter.
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_000_000);
        state
            .opt_in_native_collateral_with_tag(&user_a(), xrp_ledger(), valid_xrp_address(), None)
            .unwrap();
        let mut consumed = BTreeMap::new();
        consumed.insert(icusd_ledger(), 60_000_000);
        let payout_claims = vec![XrpSpPayoutClaim {
            claimant: user_a(),
            claim_id: 9,
            payout_address: valid_xrp_address(),
            destination_tag: None,
            drops: 1_796_552,
        }];

        let history_before = state.liquidation_history.len();
        let counter_before = state.total_liquidations_executed;

        state
            .process_native_xrp_absorb_success_at(
                195,
                xrp_ledger(),
                &consumed,
                1_796_552,
                &payout_claims,
                4_242,
            )
            .unwrap();

        assert_eq!(
            state.total_liquidations_executed,
            counter_before + 1,
            "counter must still advance"
        );
        assert_eq!(
            state.liquidation_history.len(),
            history_before + 1,
            "history must advance in lockstep with the counter"
        );
        let record = state.liquidation_history.last().expect("history record");
        assert_eq!(record.vault_id, 195);
        assert_eq!(record.collateral_type, xrp_ledger());
        assert_eq!(
            record.collateral_gained, 1_796_552,
            "collateral_gained is the seized drops"
        );
        assert_eq!(record.stables_consumed, consumed);
        assert_eq!(
            record.depositors_count, 1,
            "depositors_count is the number of payout claimants"
        );
        assert_eq!(record.timestamp, 4_242);
    }

    #[test]
    fn liquidation_history_counter_overflow_traps_before_mutation() {
        let mut state = test_state();
        state.total_liquidations_executed = u64::MAX;
        let history_before = state.liquidation_history.clone();
        let record = PoolLiquidationRecord {
            vault_id: 196,
            timestamp: 4_243,
            stables_consumed: BTreeMap::new(),
            collateral_gained: 1,
            collateral_type: xrp_ledger(),
            depositors_count: 1,
            collateral_price_e8s: None,
        };

        let trapped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            state.record_liquidation_in_history(record);
        }));

        assert!(trapped.is_err());
        assert_eq!(state.total_liquidations_executed, u64::MAX);
        assert_eq!(state.liquidation_history, history_before);
    }

    #[test]
    fn pending_native_xrp_payout_storage_and_ack_are_caller_scoped() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 10_00000000);
        let payout = NativeXrpPendingPayout {
            claim_id: 42,
            collateral_type: xrp_ledger(),
            vault_id: 144,
            drops: 123_456,
            payout_address: valid_xrp_address(),
            destination_tag: Some(55),
            created_at_ns: 999,
        };

        state
            .record_native_xrp_pending_payout(user_a(), payout.clone())
            .unwrap();

        assert_eq!(
            state.native_xrp_pending_payouts_for(&user_a()),
            vec![payout.clone()],
        );
        assert_eq!(
            state.native_xrp_pending_payout_for(&user_a(), 42),
            Some(payout.clone()),
        );
        assert_eq!(state.native_xrp_pending_payout_for(&user_b(), 42), None);
        assert!(state.native_xrp_pending_payouts_for(&user_b()).is_empty());
        assert!(matches!(
            state.ack_native_xrp_payout_settled(&user_b(), 42),
            Err(StabilityPoolError::RefundClaimNotFound)
        ));
        assert_eq!(
            state.native_xrp_pending_payouts_for(&user_a()).len(),
            1,
            "wrong caller must not remove another user's pending XRP payout",
        );

        state.ack_native_xrp_payout_settled(&user_a(), 42).unwrap();
        assert!(state.native_xrp_pending_payouts_for(&user_a()).is_empty());
    }

    #[test]
    fn chain_sentinel_named_xrp_routes_to_chain_optin_not_payout_address() {
        // Regression (review MEDIUM-1): a chain-registered collateral that happens
        // to carry the "XRP" symbol must NOT be treated as native XRP. It must use
        // the CFX-style sentinel opt-in, not the payout-address branch. Gating
        // `collateral_requires_payout_address` on principal identity (not symbol)
        // preserves this so a CFX-style opt-in depositor keeps absorbing it.
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 10_00000000);

        let sentinel = state
            .register_chain_collateral(9999, "XRP".to_string(), 6)
            .unwrap();
        assert_ne!(sentinel, xrp_ledger());
        assert!(!state.collateral_requires_payout_address(&sentinel));

        // Opts in via the chain (CFX) path; the payout-address endpoint is wrong here.
        state.opt_in_cfx(&user_a(), sentinel).unwrap();
        let pos = state.deposits.get(&user_a()).unwrap();
        assert!(state.position_opted_in_for(pos, &sentinel));
        assert_eq!(state.native_payout_address(&user_a(), &sentinel), None);
    }

    // ─── Test: Normalize E8s Conversions ───

    #[test]
    fn test_normalize_e8s_conversions() {
        // 8-decimal token (e.g. icUSD, ICP): identity
        assert_eq!(normalize_to_e8s(100_000_000, 8), 100_000_000);
        assert_eq!(normalize_from_e8s(100_000_000, 8), 100_000_000);

        // 6-decimal token (e.g. ckUSDT, ckUSDC): multiply/divide by 100
        // 1.0 ckUSDT (1_000_000 native) = 1_00000000 e8s
        assert_eq!(normalize_to_e8s(1_000_000, 6), 100_000_000);
        assert_eq!(normalize_from_e8s(100_000_000, 6), 1_000_000);

        // 50.5 ckUSDT = 50_500_000 native -> 5_050_000_000 e8s
        assert_eq!(normalize_to_e8s(50_500_000, 6), 5_050_000_000);
        assert_eq!(normalize_from_e8s(5_050_000_000, 6), 50_500_000);

        // Edge case: zero
        assert_eq!(normalize_to_e8s(0, 6), 0);
        assert_eq!(normalize_to_e8s(0, 8), 0);
        assert_eq!(normalize_from_e8s(0, 6), 0);
        assert_eq!(normalize_from_e8s(0, 8), 0);

        // Edge case: 1 unit of 6-decimal token
        assert_eq!(normalize_to_e8s(1, 6), 100); // 0.000001 USD = 0.00000100 e8s
        assert_eq!(normalize_from_e8s(100, 6), 1);

        // Round-trip for 6-decimal
        let original = 12_345_678u64;
        assert_eq!(
            normalize_from_e8s(normalize_to_e8s(original, 6), 6),
            original
        );

        // Round-trip for 8-decimal
        let original = 98_765_432u64;
        assert_eq!(
            normalize_from_e8s(normalize_to_e8s(original, 8), 8),
            original
        );

        // Hypothetical 12-decimal token (greater than 8): e.g. 1.0 = 1_000_000_000_000
        // normalize_to_e8s: divide by 10^4 = 10_000
        assert_eq!(normalize_to_e8s(1_000_000_000_000, 12), 100_000_000);
        assert_eq!(normalize_from_e8s(100_000_000, 12), 1_000_000_000_000);

        // Truncation: 12-decimal with sub-e8s precision (loses fractional)
        // 5_000 units at 12 decimals = 5_000 / 10_000 = 0 e8s (truncated)
        assert_eq!(normalize_to_e8s(5_000, 12), 0);
    }

    // ─── Test: State Validation ───

    #[test]
    fn test_state_validation() {
        let mut state = test_state();

        // Valid state: consistent totals
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 50_00000000);
        assert!(state.validate_state().is_ok());

        // Corrupt the tracked total to create a mismatch
        *state
            .total_stablecoin_balances
            .get_mut(&icusd_ledger())
            .unwrap() = 999;
        let err = state.validate_state();
        assert!(err.is_err());
        let msg = err.unwrap_err();
        assert!(
            msg.contains("mismatch"),
            "Error should mention mismatch: {}",
            msg
        );
        assert!(
            msg.contains("tracked=999"),
            "Error should show tracked value: {}",
            msg
        );

        // Fix the corruption
        *state
            .total_stablecoin_balances
            .get_mut(&icusd_ledger())
            .unwrap() = 150_00000000;
        assert!(state.validate_state().is_ok());
    }

    #[test]
    fn test_state_validation_empty_state() {
        let state = test_state();
        // Empty state with zero totals should pass
        assert!(state.validate_state().is_ok());
    }

    #[test]
    fn legacy_in_flight_migration_releases_journaled_and_quarantines_ambiguous() {
        let mut state = test_state();
        let journaled_vault = 4_101;
        let ambiguous_vault = 4_102;
        state
            .prepare_three_usd_absorb(
                journaled_vault,
                100_000_000,
                50_000_000,
                ckusdc_ledger(),
                icp_ledger(),
                700_000_000,
            )
            .expect("journaled legacy vault");
        state.in_flight_liquidations =
            BTreeSet::from([journaled_vault, ambiguous_vault]);

        assert_eq!(
            state.reconcile_legacy_in_flight_liquidations_after_upgrade(),
            (1, 1)
        );
        assert!(state.in_flight_liquidations.is_empty());
        assert!(!state.is_legacy_liquidation_quarantined(journaled_vault));
        assert!(state.is_legacy_liquidation_quarantined(ambiguous_vault));
        assert!(state.has_legacy_ambiguous_liquidation_quarantine());
        assert!(state.has_durable_liquidation_intent_for_vault(journaled_vault));

        let bytes = Encode!(&state).expect("encode migrated liquidation state");
        let mut restored = Decode!(&bytes, StabilityPoolState)
            .expect("quarantine survives stable-state round trip");
        assert!(restored.is_legacy_liquidation_quarantined(ambiguous_vault));
        assert!(restored.release_legacy_liquidation_quarantine(ambiguous_vault));
        assert!(!restored.is_legacy_liquidation_quarantined(ambiguous_vault));
        assert!(!restored.has_legacy_ambiguous_liquidation_quarantine());
        assert!(!restored.release_legacy_liquidation_quarantine(ambiguous_vault));
    }

    #[test]
    fn unallocated_interest_receipt_deduplicates_and_batches_fee_dust() {
        let mut state = test_state();
        state.interest_treasury = Some(Principal::from_slice(&[91]));
        let first = state
            .queue_unallocated_interest_forward_at(44, icusd_ledger(), 50, 1)
            .expect("first receipt queues");
        let duplicate = state
            .queue_unallocated_interest_forward_at(44, icusd_ledger(), 50, 2)
            .expect("duplicate receipt is idempotent");
        assert_eq!(duplicate, first);

        // Simulate a 100-unit fee: the first receipt remains durable dust.
        let dust = state
            .prepare_unallocated_interest_forward_at(first, 100, 3)
            .expect("fee persists before any transfer await");
        assert_eq!(dust.gross_amount, 50);
        assert_eq!(dust.fee, Some(100));
        let same_batch = state
            .queue_unallocated_interest_forward_at(45, icusd_ledger(), 75, 4)
            .expect("a later receipt carries dust over the fee threshold");
        assert_eq!(same_batch, first);
        let combined = state
            .unallocated_interest_forward_batch(first)
            .expect("batch remains durable");
        assert_eq!(combined.gross_amount, 125);
        assert_eq!(combined.source_mint_blocks, vec![44, 45]);
    }

    #[test]
    fn prior_pending_refund_schema_decodes_rows_without_attempt_identity() {
        let mut current = StabilityPoolState::default();
        current
            .register_chain_collateral(1030, "CFX".to_string(), 18)
            .unwrap();
        let legacy_refund_id = current.record_pending_refund(
            user_a(),
            icusd_ledger(),
            1_000_000,
            "pre-attempt-journal pending refund".to_string(),
            100,
        );

        #[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
        struct PreInc9State {
            deposits: BTreeMap<Principal, DepositPosition>,
            total_stablecoin_balances: BTreeMap<Principal, u64>,
            stablecoin_registry: BTreeMap<Principal, StablecoinConfig>,
            collateral_registry: BTreeMap<Principal, CollateralInfo>,
            chain_collateral_sentinels: Option<BTreeSet<Principal>>,
            chain_claim_sources: Option<BTreeMap<Principal, Vec<ChainClaimSource>>>,
            pending_chain_absorbs: Option<BTreeMap<u64, ChainSpAbsorbIntent>>,
            completed_chain_absorbs: Option<BTreeMap<u64, ChainSpAbsorbCompletion>>,
            protocol_canister_id: Principal,
            configuration: PoolConfiguration,
            liquidation_history: Vec<PoolLiquidationRecord>,
            in_flight_liquidations: BTreeSet<u64>,
            total_liquidations_executed: u64,
            pool_creation_timestamp: u64,
            total_interest_received_e8s: Option<u64>,
            token_consecutive_failures: Option<BTreeMap<Principal, u32>>,
            cached_virtual_prices: Option<BTreeMap<Principal, u128>>,
            protocol_reserve_address: Option<Principal>,
            is_initialized: bool,
            pool_events: Option<Vec<PoolEvent>>,
            next_event_id: Option<u64>,
            pending_refunds: Option<BTreeMap<u64, PendingRefund>>,
            next_pending_refund_id: Option<u64>,
        }

        let old = PreInc9State {
            deposits: current.deposits.clone(),
            total_stablecoin_balances: current.total_stablecoin_balances.clone(),
            stablecoin_registry: current.stablecoin_registry.clone(),
            collateral_registry: current.collateral_registry.clone(),
            chain_collateral_sentinels: current.chain_collateral_sentinels.clone(),
            chain_claim_sources: current.chain_claim_sources.clone(),
            pending_chain_absorbs: current.pending_chain_absorbs.clone(),
            completed_chain_absorbs: current.completed_chain_absorbs.clone(),
            protocol_canister_id: current.protocol_canister_id,
            configuration: current.configuration.clone(),
            liquidation_history: current.liquidation_history.clone(),
            in_flight_liquidations: current.in_flight_liquidations.clone(),
            total_liquidations_executed: current.total_liquidations_executed,
            pool_creation_timestamp: current.pool_creation_timestamp,
            total_interest_received_e8s: current.total_interest_received_e8s,
            token_consecutive_failures: current.token_consecutive_failures.clone(),
            cached_virtual_prices: current.cached_virtual_prices.clone(),
            protocol_reserve_address: current.protocol_reserve_address,
            is_initialized: current.is_initialized,
            pool_events: current.pool_events.clone(),
            next_event_id: current.next_event_id,
            pending_refunds: current.pending_refunds.clone(),
            next_pending_refund_id: current.next_pending_refund_id,
        };

        let bytes = Encode!(&old).unwrap();
        let decoded = Decode!(&bytes, StabilityPoolState).unwrap();
        let config = decoded.chain_absorb_auto_config();

        assert!(!config.enabled);
        assert_eq!(
            config.interval_seconds,
            DEFAULT_CHAIN_ABSORB_AUTO_INTERVAL_SECONDS
        );
        assert_eq!(
            config.max_scan_per_chain,
            DEFAULT_CHAIN_ABSORB_AUTO_MAX_SCAN_PER_CHAIN
        );
        assert!(decoded.chain_absorb_auto_last_tick().is_none());
        assert_eq!(decoded.pending_refunds_for(&user_a()).len(), 1);
        assert!(decoded.pending_refund_attempt(legacy_refund_id).is_none());
        assert!(
            !decoded.pending_refund_attempt_initializable(legacy_refund_id),
            "previous schema rows lack the proof that first dispatch never occurred",
        );
    }

    #[test]
    fn three_usd_absorb_reuses_pending_identity_until_terminal_status() {
        let mut state = StabilityPoolState::default();
        let ledger = Principal::from_slice(&[77]);
        let original = state
            .prepare_three_usd_absorb(
                42,
                500_000_000,
                510_000_000,
                ledger,
                Principal::from_slice(&[79]),
                100_000_000,
            )
            .expect("first request is persisted");

        // A generic backend error may follow a successful pull, so leaving the
        // row untouched must make a later scan reuse the original tuple.
        let retry = state
            .prepare_three_usd_absorb(
                42,
                300_000_000,
                305_000_000,
                ledger,
                Principal::from_slice(&[80]),
                99_000_000,
            )
            .expect("pending request is reused after an unresolved result");

        assert_eq!(retry, original);
        assert_eq!(state.pending_three_usd_absorb_count(), 1);
        assert!(state.has_pending_pool_absorbs());

        let encoded = Encode!(&state).expect("persist pending absorb identity");
        let mut restored = try_decode_state(&encoded).expect("restore pending absorb identity");
        let after_upgrade = restored
            .prepare_three_usd_absorb(
                42,
                1,
                2,
                Principal::from_slice(&[78]),
                Principal::from_slice(&[79]),
                1,
            )
            .expect("upgrade retains pending request across retry");
        assert_eq!(after_upgrade, original);
    }

    #[test]
    fn three_usd_absorb_holds_a_second_vault_until_the_first_is_terminal() {
        let mut state = StabilityPoolState::default();
        let ledger = Principal::from_slice(&[77]);
        let collateral = Principal::from_slice(&[79]);
        let first = state
            .prepare_three_usd_absorb(
                42,
                500_000_000,
                510_000_000,
                ledger,
                collateral,
                100_000_000,
            )
            .expect("first vault creates the durable admission fence");
        let next_id = state.next_three_usd_absorb_id;
        assert!(state.is_unique_pending_three_usd_absorb(&first));

        assert!(matches!(
            state.prepare_three_usd_absorb(
                43,
                100_000_000,
                101_000_000,
                ledger,
                collateral,
                100_000_000
            ),
            Err(StabilityPoolError::SystemBusy),
        ));
        assert_eq!(state.pending_three_usd_absorb_count(), 1);
        assert_eq!(state.next_three_usd_absorb_id, next_id);
        assert_eq!(state.get_pending_three_usd_absorb(42), Some(first.clone()));

        state.complete_three_usd_absorb(42, first.absorb_id);
        assert!(state
            .prepare_three_usd_absorb(
                43,
                100_000_000,
                101_000_000,
                ledger,
                collateral,
                100_000_000,
            )
            .is_ok());
    }

    #[test]
    fn three_usd_recovery_page_rotates_past_held_prefix() {
        let mut state = StabilityPoolState::default();
        let first = state
            .prepare_three_usd_absorb(
                1,
                100,
                100,
                Principal::from_slice(&[77]),
                Principal::from_slice(&[78]),
                100_000_000,
            )
            .unwrap();
        // Populated predecessor state may contain several pending requests.
        // New admission is serialized, but recovery still pages every saved row.
        for vault_id in 2..=9 {
            let mut legacy = first.clone();
            legacy.vault_id = vault_id;
            legacy.absorb_id = vault_id;
            state.pending_three_usd_absorbs.as_mut().unwrap().insert(vault_id, legacy);
        }
        assert!(!state.is_unique_pending_three_usd_absorb(&first));
        assert!(!state.is_unique_pending_three_usd_absorb(
            state.pending_three_usd_absorbs.as_ref().unwrap().get(&2).unwrap()
        ));
        let first = state.take_pending_three_usd_absorb_page(8);
        assert_eq!(
            first
                .iter()
                .map(|intent| intent.vault_id)
                .collect::<Vec<_>>(),
            (1..=8).collect::<Vec<_>>()
        );
        // Simulate a held prefix: the durable cursor advances regardless of
        // backend status, so the next timer tick must inspect the ninth row.
        let second = state.take_pending_three_usd_absorb_page(8);
        assert_eq!(
            second
                .iter()
                .map(|intent| intent.vault_id)
                .collect::<Vec<_>>(),
            vec![9, 1, 2, 3, 4, 5, 6, 7]
        );
    }

    #[test]
    fn old_three_usd_intent_candid_decodes_with_missing_recovery_metadata() {
        #[derive(CandidType)]
        struct ThreeUsdReserveAbsorbIntentV1 {
            absorb_id: u64,
            vault_id: u64,
            debt_e8s: u64,
            amount: u64,
            ledger: Principal,
        }
        let old = ThreeUsdReserveAbsorbIntentV1 {
            absorb_id: 5,
            vault_id: 42,
            debt_e8s: 500,
            amount: 1_000,
            ledger: Principal::from_slice(&[77]),
        };
        let bytes = Encode!(&old).unwrap();
        let restored = Decode!(&bytes, ThreeUsdReserveAbsorbIntent).unwrap();
        assert_eq!(restored.absorb_id, 5);
        assert_eq!(restored.collateral_type, None);
        assert_eq!(restored.collateral_price_e8s, None);
    }

    #[test]
    fn chain_absorb_auto_config_validation_rejects_saturating_timer_values() {
        let mut state = StabilityPoolState::default();
        let too_fast = ChainAbsorbAutoConfig {
            enabled: true,
            interval_seconds: MIN_CHAIN_ABSORB_AUTO_INTERVAL_SECONDS - 1,
            max_scan_per_chain: 1,
        };
        assert!(matches!(
            state.set_chain_absorb_auto_config(too_fast),
            Err(StabilityPoolError::LiquidationFailed { .. })
        ));

        let no_scan = ChainAbsorbAutoConfig {
            enabled: true,
            interval_seconds: DEFAULT_CHAIN_ABSORB_AUTO_INTERVAL_SECONDS,
            max_scan_per_chain: 0,
        };
        assert!(matches!(
            state.set_chain_absorb_auto_config(no_scan),
            Err(StabilityPoolError::LiquidationFailed { .. })
        ));

        let accepted = ChainAbsorbAutoConfig {
            enabled: true,
            interval_seconds: MIN_CHAIN_ABSORB_AUTO_INTERVAL_SECONDS,
            max_scan_per_chain: 500,
        };
        state
            .set_chain_absorb_auto_config(accepted.clone())
            .unwrap();
        assert_eq!(state.chain_absorb_auto_config(), accepted);
    }

    #[test]
    fn chain_absorb_auto_due_requires_enabled_and_elapsed_interval() {
        let mut state = StabilityPoolState::default();
        assert!(!state.chain_absorb_auto_due(1_000_000_000_000));

        state
            .set_chain_absorb_auto_config(ChainAbsorbAutoConfig {
                enabled: true,
                interval_seconds: 300,
                max_scan_per_chain: 1,
            })
            .unwrap();
        assert!(state.chain_absorb_auto_due(1_000_000_000_000));

        state.record_chain_absorb_auto_tick(ChainAbsorbAutoTickRecord {
            started_at_ns: 1_000_000_000_000,
            completed_at_ns: 1_001_000_000_000,
            attempted_vault_id: None,
            candidates_scanned: 0,
            absorbed: None,
            error: None,
            skipped_reason: Some("no eligible candidates".to_string()),
        });

        assert!(!state.chain_absorb_auto_due(1_100_000_000_000));
        assert!(state.chain_absorb_auto_due(1_301_000_000_000));
    }

    // ─── Test: DepositPosition helpers ───

    #[test]
    fn test_deposit_position_total_usd_value() {
        let state = test_state();

        let mut pos = DepositPosition::new(0);
        // 10 icUSD (8 dec) + 5 ckUSDT (6 dec) = 15 USD in e8s
        pos.stablecoin_balances.insert(icusd_ledger(), 10_00000000);
        pos.stablecoin_balances.insert(ckusdt_ledger(), 5_000_000);

        let total = pos.total_usd_value(&state.stablecoin_registry, state.virtual_prices());
        assert_eq!(total, 15_00000000, "10 icUSD + 5 ckUSDT = 15 USD in e8s");
    }

    #[test]
    fn test_deposit_position_is_empty() {
        let mut pos = DepositPosition::new(0);
        assert!(pos.is_empty());

        pos.stablecoin_balances.insert(icusd_ledger(), 100);
        assert!(!pos.is_empty());

        // Zero balance present but value is 0
        pos.stablecoin_balances.insert(icusd_ledger(), 0);
        assert!(pos.is_empty());

        // Has collateral gains -> not empty
        pos.collateral_gains.insert(icp_ledger(), 100);
        assert!(!pos.is_empty());

        pos.collateral_gains.clear();
        pos.cfx_claims
            .get_or_insert_with(BTreeMap::new)
            .insert(cfx_sentinel(), 1_000_000_000_000_000_000);
        assert!(
            !pos.is_empty(),
            "u128 CFX claims must prevent position cleanup"
        );
    }

    // ─── Test: Mark gains claimed ───

    #[test]
    fn test_mark_gains_claimed() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);

        // Manually add collateral gains
        state
            .deposits
            .get_mut(&user_a())
            .unwrap()
            .collateral_gains
            .insert(icp_ledger(), 5_00000000);

        // Partially claim
        state.mark_gains_claimed(&user_a(), &icp_ledger(), 2_00000000);
        let pos = state.deposits.get(&user_a()).unwrap();
        assert_eq!(
            pos.collateral_gains
                .get(&icp_ledger())
                .copied()
                .unwrap_or(0),
            3_00000000
        );
        assert_eq!(
            pos.total_claimed_gains
                .get(&icp_ledger())
                .copied()
                .unwrap_or(0),
            2_00000000
        );

        // Claim the rest
        state.mark_gains_claimed(&user_a(), &icp_ledger(), 3_00000000);
        let pos = state.deposits.get(&user_a()).unwrap();
        assert_eq!(
            pos.collateral_gains.get(&icp_ledger()),
            None,
            "Zero gains should be cleaned up"
        );
        assert_eq!(
            pos.total_claimed_gains
                .get(&icp_ledger())
                .copied()
                .unwrap_or(0),
            5_00000000
        );
    }

    // ─── Test: Effective pool computation ───

    #[test]
    fn test_effective_pool_for_collateral() {
        let mut state = test_state();

        // user_a: 50 icUSD + 20 ckUSDT = 70 USD
        // user_b: 30 icUSD = 30 USD
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 50_00000000);
        add_deposit_direct(&mut state, user_a(), ckusdt_ledger(), 20_000_000); // 20 ckUSDT (6 dec)
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 30_00000000);

        // All opted in -> total = 100 USD e8s
        assert_eq!(
            state.effective_pool_for_collateral(&icp_ledger()),
            100_00000000
        );

        // user_a opts out of ICP -> only user_b remains
        state.opt_out_collateral(&user_a(), icp_ledger()).unwrap();
        assert_eq!(
            state.effective_pool_for_collateral(&icp_ledger()),
            30_00000000
        );

        // ckBTC effective pool still has everyone
        assert_eq!(
            state.effective_pool_for_collateral(&ckbtc_ledger()),
            100_00000000
        );
    }

    #[test]
    fn cfx_sentinel_requires_explicit_opt_in_without_breaking_default_collateral() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 50_00000000);
        state.register_chain_collateral_sentinel(cfx_sentinel());

        assert_eq!(
            state.effective_pool_for_collateral(&icp_ledger()),
            150_00000000,
            "non-chain collateral stays default-in",
        );
        assert_eq!(
            state.effective_pool_for_collateral(&cfx_sentinel()),
            0,
            "chain sentinel starts default-out",
        );
        assert!(state
            .compute_token_draw(10_00000000, &cfx_sentinel())
            .is_empty());

        state
            .opt_in_cfx(&user_a(), cfx_sentinel())
            .expect("user A opts into CFX");
        assert_eq!(
            state.effective_pool_for_collateral(&cfx_sentinel()),
            100_00000000
        );
        let draw = state.compute_token_draw(10_00000000, &cfx_sentinel());
        assert_eq!(draw.get(&icusd_ledger()).copied(), Some(10_00000000));

        state
            .opt_out_cfx(&user_a(), cfx_sentinel())
            .expect("user A opts back out");
        assert_eq!(state.effective_pool_for_collateral(&cfx_sentinel()), 0);
    }

    #[test]
    fn chain_collateral_sentinel_registration_is_stable_and_validation_safe() {
        let mut state = test_state();
        let sentinel = chain_collateral_sentinel(1030);
        assert_eq!(sentinel, chain_collateral_sentinel(1030));
        assert_ne!(sentinel, chain_collateral_sentinel(71));
        assert_ne!(sentinel, icusd_ledger());
        assert_ne!(sentinel, icp_ledger());

        let registered = state
            .register_chain_collateral(1030, "CFX".to_string(), 18)
            .expect("register CFX sentinel");
        assert_eq!(registered, sentinel);
        assert!(state.is_chain_collateral_sentinel(&sentinel));
        let info = state
            .collateral_registry
            .get(&sentinel)
            .expect("sentinel registered as collateral");
        assert_eq!(info.symbol, "CFX");
        assert_eq!(info.decimals, 18);
        assert!(matches!(info.status, CollateralStatus::Active));
        assert_eq!(state.effective_pool_for_collateral(&sentinel), 0);
        assert!(
            state.validate_state().is_ok(),
            "sentinel is metadata, not a ledger aggregate"
        );
    }

    #[test]
    fn chain_liquidation_gains_credit_u128_cfx_claims_with_dust() {
        const E18: u128 = 1_000_000_000_000_000_000;
        let mut state = test_state();
        state.register_chain_collateral_sentinel(cfx_sentinel());
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 1_00000000);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 1_00000000);
        state.opt_in_cfx(&user_a(), cfx_sentinel()).unwrap();
        state.opt_in_cfx(&user_b(), cfx_sentinel()).unwrap();
        let mut stables_consumed = BTreeMap::new();
        stables_consumed.insert(icusd_ledger(), 2_00000000);

        state.process_chain_liquidation_gains_at(
            99,
            cfx_sentinel(),
            &stables_consumed,
            20_000 * E18 + 1,
            5_000_000,
            123,
        ).expect("chain liquidation accounting");

        let claim_a = state
            .deposits
            .get(&user_a())
            .unwrap()
            .cfx_claims
            .as_ref()
            .unwrap()
            .get(&cfx_sentinel())
            .copied()
            .unwrap_or(0);
        let claim_b = state
            .deposits
            .get(&user_b())
            .unwrap()
            .cfx_claims
            .as_ref()
            .unwrap()
            .get(&cfx_sentinel())
            .copied()
            .unwrap_or(0);
        assert_eq!(
            claim_a,
            10_000 * E18 + 1,
            "first opted-in depositor receives wei dust"
        );
        assert_eq!(claim_b, 10_000 * E18);
        assert!(
            claim_a > u64::MAX as u128,
            "CFX claim must not truncate to u64"
        );
        assert_eq!(
            state
                .total_stablecoin_balances
                .get(&icusd_ledger())
                .copied(),
            Some(0)
        );
        assert!(
            state.deposits.contains_key(&user_a()),
            "CFX claim keeps drained position alive"
        );

        state.mark_cfx_claimed(&user_a(), &cfx_sentinel(), 3 * E18);
        let after_partial = state
            .deposits
            .get(&user_a())
            .unwrap()
            .cfx_claims
            .as_ref()
            .unwrap()
            .get(&cfx_sentinel())
            .copied()
            .unwrap_or(0);
        assert_eq!(after_partial, 9_997 * E18 + 1);
        state.mark_cfx_claimed(&user_a(), &cfx_sentinel(), 9_997 * E18 + 1);
        assert!(state
            .deposits
            .get(&user_a())
            .unwrap()
            .cfx_claims
            .as_ref()
            .unwrap()
            .get(&cfx_sentinel())
            .is_none());
    }

    #[test]
    fn chain_absorb_debits_non_divisible_burn_exactly() {
        let mut state = test_state();
        state.register_chain_collateral_sentinel(cfx_sentinel());
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 4);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 7);
        add_deposit_direct(&mut state, user_c(), icusd_ledger(), 3);
        for principal in [user_a(), user_b(), user_c()] {
            state.opt_in_cfx(&principal, cfx_sentinel()).unwrap();
        }
        let before = [user_a(), user_b(), user_c()]
            .map(|principal| state.deposits[&principal].stablecoin_balances[&icusd_ledger()]);
        let mut consumed = BTreeMap::new();
        consumed.insert(icusd_ledger(), 5);

        state
            .process_chain_liquidation_gains_at(
                101,
                cfx_sentinel(),
                &consumed,
                5,
                100_000_000,
                123,
            )
            .expect("exact chain accounting");

        let after = [user_a(), user_b(), user_c()]
            .map(|principal| state.deposits[&principal].stablecoin_balances[&icusd_ledger()]);
        let debits = [
            before[0] - after[0],
            before[1] - after[1],
            before[2] - after[2],
        ];
        assert_eq!(debits, [2, 2, 1], "principal order receives the one-unit remainder");
        assert_eq!(debits.into_iter().sum::<u64>(), 5);
        assert_eq!(
            state.total_stablecoin_balances.get(&icusd_ledger()),
            Some(&9),
        );
        assert_eq!(
            [user_a(), user_b(), user_c()].map(|principal| {
                state.deposits[&principal]
                    .cfx_claims
                    .as_ref()
                    .and_then(|claims| claims.get(&cfx_sentinel()))
                    .copied()
                    .unwrap_or(0)
            }),
            [2, 2, 1],
        );
        assert!(state.validate_state().is_ok());
    }

    #[test]
    fn chain_absorb_short_opted_backing_rejects_without_mutation() {
        let mut state = test_state();
        state.register_chain_collateral_sentinel(cfx_sentinel());
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 3);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 7);
        state.opt_in_cfx(&user_a(), cfx_sentinel()).unwrap();
        let deposits_before = state.deposits.clone();
        let totals_before = state.total_stablecoin_balances.clone();
        let sources_before = state.chain_claim_sources.clone();
        let counter_before = state.total_liquidations_executed;
        let mut consumed = BTreeMap::new();
        consumed.insert(icusd_ledger(), 4);

        let error = state
            .process_chain_liquidation_gains_at(
                102,
                cfx_sentinel(),
                &consumed,
                4,
                100_000_000,
                124,
            )
            .unwrap_err();

        assert!(matches!(error, StabilityPoolError::LiquidationFailed { .. }));
        assert_eq!(state.deposits, deposits_before);
        assert_eq!(state.total_stablecoin_balances, totals_before);
        assert_eq!(state.chain_claim_sources, sources_before);
        assert_eq!(state.total_liquidations_executed, counter_before);
    }

    #[test]
    fn stale_chain_absorb_plan_rejects_without_further_mutation() {
        let mut state = test_state();
        state.register_chain_collateral_sentinel(cfx_sentinel());
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 4);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 6);
        state.opt_in_cfx(&user_a(), cfx_sentinel()).unwrap();
        state.opt_in_cfx(&user_b(), cfx_sentinel()).unwrap();
        let mut consumed = BTreeMap::new();
        consumed.insert(icusd_ledger(), 5);
        let plan = state
            .plan_chain_liquidation_gains_at(103, cfx_sentinel(), &consumed, 5)
            .expect("initial plan");

        // Simulate another state transition before commit. The aggregate is
        // adjusted consistently, but the planned debit can no longer be paid.
        state
            .deposits
            .get_mut(&user_a())
            .unwrap()
            .stablecoin_balances
            .insert(icusd_ledger(), 1);
        state.total_stablecoin_balances.insert(icusd_ledger(), 7);
        let deposits_before_commit = state.deposits.clone();
        let totals_before_commit = state.total_stablecoin_balances.clone();
        let sources_before_commit = state.chain_claim_sources.clone();
        let counter_before_commit = state.total_liquidations_executed;

        let error = state.commit_chain_absorb_gains(plan, Some((77, 5))).unwrap_err();

        assert!(matches!(error, StabilityPoolError::LiquidationFailed { .. }));
        assert_eq!(state.deposits, deposits_before_commit);
        assert_eq!(state.total_stablecoin_balances, totals_before_commit);
        assert_eq!(state.chain_claim_sources, sources_before_commit);
        assert_eq!(state.total_liquidations_executed, counter_before_commit);
    }

    #[test]
    fn chain_absorb_claim_overflow_rejects_without_mutation() {
        let mut state = test_state();
        state.register_chain_collateral_sentinel(cfx_sentinel());
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 1);
        state.opt_in_cfx(&user_a(), cfx_sentinel()).unwrap();
        state
            .deposits
            .get_mut(&user_a())
            .unwrap()
            .cfx_claims
            .get_or_insert_with(BTreeMap::new)
            .insert(cfx_sentinel(), u128::MAX);
        let deposits_before = state.deposits.clone();
        let totals_before = state.total_stablecoin_balances.clone();
        let sources_before = state.chain_claim_sources.clone();
        let counter_before = state.total_liquidations_executed;
        let mut consumed = BTreeMap::new();
        consumed.insert(icusd_ledger(), 1);

        let error = state
            .process_chain_liquidation_gains_at(
                104,
                cfx_sentinel(),
                &consumed,
                1,
                100_000_000,
                125,
            )
            .unwrap_err();

        assert!(matches!(error, StabilityPoolError::LiquidationFailed { .. }));
        assert_eq!(state.deposits, deposits_before);
        assert_eq!(state.total_stablecoin_balances, totals_before);
        assert_eq!(state.chain_claim_sources, sources_before);
        assert_eq!(state.total_liquidations_executed, counter_before);
    }

    #[test]
    fn chain_claim_restore_overflows_reject_without_partial_write() {
        let mut source_overflow = test_state();
        source_overflow.register_chain_collateral_sentinel(cfx_sentinel());
        source_overflow
            .record_chain_claim_source(105, cfx_sentinel(), 88, u128::MAX)
            .expect("initial source");
        let mut position = DepositPosition::new(0);
        position
            .cfx_claims
            .get_or_insert_with(BTreeMap::new)
            .insert(cfx_sentinel(), 12);
        source_overflow.deposits.insert(user_a(), position);
        let deposits_before = source_overflow.deposits.clone();
        let sources_before = source_overflow.chain_claim_sources.clone();

        let error = source_overflow
            .restore_chain_claim_and_depositor_claim(
                105,
                cfx_sentinel(),
                88,
                user_a(),
                1,
            )
            .unwrap_err();

        assert!(matches!(error, StabilityPoolError::LiquidationFailed { .. }));
        assert_eq!(source_overflow.deposits, deposits_before);
        assert_eq!(source_overflow.chain_claim_sources, sources_before);

        let mut claim_overflow = test_state();
        claim_overflow.register_chain_collateral_sentinel(cfx_sentinel());
        claim_overflow
            .record_chain_claim_source(106, cfx_sentinel(), 89, 12)
            .expect("initial source");
        let mut position = DepositPosition::new(0);
        position
            .cfx_claims
            .get_or_insert_with(BTreeMap::new)
            .insert(cfx_sentinel(), u128::MAX);
        claim_overflow.deposits.insert(user_a(), position);
        let deposits_before = claim_overflow.deposits.clone();
        let sources_before = claim_overflow.chain_claim_sources.clone();

        let error = claim_overflow
            .restore_chain_claim_and_depositor_claim(
                106,
                cfx_sentinel(),
                89,
                user_a(),
                1,
            )
            .unwrap_err();

        assert!(matches!(error, StabilityPoolError::LiquidationFailed { .. }));
        assert_eq!(claim_overflow.deposits, deposits_before);
        assert_eq!(claim_overflow.chain_claim_sources, sources_before);
    }

    #[test]
    fn chain_icusd_draw_ignores_ckstables_and_lp_tokens() {
        let mut state = test_state_with_3usd();
        state.register_chain_collateral_sentinel(cfx_sentinel());

        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 40_00000000);
        add_deposit_direct(&mut state, user_a(), ckusdc_ledger(), 500_000_000);
        add_deposit_direct(&mut state, user_a(), three_usd_ledger(), 500_00000000);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 100_00000000);
        state.opt_in_cfx(&user_a(), cfx_sentinel()).unwrap();

        assert_eq!(
            state.effective_icusd_pool_for_collateral(&cfx_sentinel()),
            40_00000000,
            "only opted-in icUSD counts toward chain absorb coverage",
        );

        let draw = state.compute_icusd_chain_draw(70_00000000, &cfx_sentinel());
        assert_eq!(draw.len(), 1, "chain draw should contain only icUSD");
        assert_eq!(
            draw.get(&icusd_ledger()).copied(),
            Some(40_00000000),
            "chain draw caps to opted-in icUSD, not total stable value",
        );
        assert!(
            !draw.contains_key(&ckusdc_ledger()),
            "ckUSDC must not be burned for Inc 4 chain absorb"
        );
        assert!(
            !draw.contains_key(&three_usd_ledger()),
            "3USD LP must not be burned for Inc 4 chain absorb"
        );

        state.opt_in_cfx(&user_b(), cfx_sentinel()).unwrap();
        let full_draw = state.compute_icusd_chain_draw(70_00000000, &cfx_sentinel());
        assert_eq!(
            full_draw.get(&icusd_ledger()).copied(),
            Some(70_00000000),
            "additional opted-in icUSD can cover the requested debt",
        );
    }

    // ─── Test: Multi-token liquidation with mixed decimals ───

    #[test]
    fn test_liquidation_multi_token_mixed_decimals() {
        let mut state = test_state();

        // user_a: 100 icUSD (8 dec) + 50 ckUSDT (6 dec)
        // user_b: 50 ckUSDC (6 dec)
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_a(), ckusdt_ledger(), 50_000_000); // 50 ckUSDT
        add_deposit_direct(&mut state, user_b(), ckusdc_ledger(), 50_000_000); // 50 ckUSDC

        // Total pool: 100 + 50 + 50 = 200 USD

        // Liquidation consumes some of each token
        let mut stables_consumed = BTreeMap::new();
        stables_consumed.insert(ckusdt_ledger(), 20_000_000); // 20 ckUSDT consumed
        stables_consumed.insert(ckusdc_ledger(), 20_000_000); // 20 ckUSDC consumed
                                                              // total consumed = 40 USD

        state.process_liquidation_gains_at(
            10,
            icp_ledger(),
            &stables_consumed,
            20_00000000,
            7_50000000,
            3_000_000_000,
        ).unwrap();

        // user_a has all the ckUSDT, so consumes all 20 ckUSDT
        let pos_a = state.deposits.get(&user_a()).unwrap();
        assert_eq!(
            pos_a
                .stablecoin_balances
                .get(&ckusdt_ledger())
                .copied()
                .unwrap_or(0),
            30_000_000
        ); // 50 - 20
           // user_a's icUSD should be untouched (not consumed)
        assert_eq!(
            pos_a
                .stablecoin_balances
                .get(&icusd_ledger())
                .copied()
                .unwrap_or(0),
            100_00000000
        );

        // user_b has all the ckUSDC, so consumes all 20 ckUSDC
        let pos_b = state.deposits.get(&user_b()).unwrap();
        assert_eq!(
            pos_b
                .stablecoin_balances
                .get(&ckusdc_ledger())
                .copied()
                .unwrap_or(0),
            30_000_000
        ); // 50 - 20

        // Collateral distribution: each consumed 20 USD worth out of 40 total = 50% each
        // user_a: 50% of 20 ICP = 10 ICP
        // user_b: 50% of 20 ICP = 10 ICP
        assert_eq!(
            pos_a
                .collateral_gains
                .get(&icp_ledger())
                .copied()
                .unwrap_or(0),
            10_00000000
        );
        assert_eq!(
            pos_b
                .collateral_gains
                .get(&icp_ledger())
                .copied()
                .unwrap_or(0),
            10_00000000
        );
    }

    // ─── Test: Liquidation cleans up fully consumed positions ───

    #[test]
    fn test_liquidation_cleans_empty_positions() {
        let mut state = test_state();

        // user_a: 100 icUSD (will be fully consumed)
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);

        let mut stables_consumed = BTreeMap::new();
        stables_consumed.insert(icusd_ledger(), 100_00000000); // consume all 100 icUSD

        state.process_liquidation_gains_at(
            5,
            icp_ledger(),
            &stables_consumed,
            50_00000000,
            7_50000000,
            4_000_000_000,
        ).unwrap();

        // user_a's stablecoin balance is zero, but they have collateral gains
        // so position should NOT be removed
        let pos = state.deposits.get(&user_a());
        assert!(
            pos.is_some(),
            "Position with collateral gains should not be cleaned up"
        );
        let pos = pos.unwrap();
        assert_eq!(
            pos.stablecoin_balances
                .get(&icusd_ledger())
                .copied()
                .unwrap_or(0),
            0
        );
        assert_eq!(
            pos.collateral_gains
                .get(&icp_ledger())
                .copied()
                .unwrap_or(0),
            50_00000000
        );
    }

    // ─── Test: Token draw with no available balance ───

    #[test]
    fn test_token_draw_empty_pool() {
        let state = test_state();

        // No deposits -> empty draw
        let draw = state.compute_token_draw(100_00000000, &icp_ledger());
        assert!(draw.is_empty(), "Draw from empty pool should be empty");
    }

    // ─── Test: Register stablecoin initializes aggregate tracking ───

    #[test]
    fn test_register_stablecoin_initializes_totals() {
        let state = test_state();

        // Registration should initialize zero balances in total tracking
        assert_eq!(
            state.total_stablecoin_balances.get(&icusd_ledger()),
            Some(&0)
        );
        assert_eq!(
            state.total_stablecoin_balances.get(&ckusdt_ledger()),
            Some(&0)
        );
        assert_eq!(
            state.total_stablecoin_balances.get(&ckusdc_ledger()),
            Some(&0)
        );
    }

    // ─── Test: Pool status query ───

    #[test]
    fn test_get_pool_status() {
        let mut state = test_state();

        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_b(), ckusdt_ledger(), 50_000_000); // 50 ckUSDT

        let status = state.get_pool_status();
        // 100 icUSD + 50 ckUSDT = 150 USD in e8s
        assert_eq!(status.total_deposits_e8s, 150_00000000);
        assert_eq!(status.total_depositors, 2);
        assert_eq!(status.total_liquidations_executed, 0);
        assert!(!status.emergency_paused);
    }

    // ─── Test: User position query ───

    #[test]
    fn test_get_user_position() {
        let mut state = test_state();

        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_a(), ckusdt_ledger(), 25_000_000);
        state
            .deposits
            .get_mut(&user_a())
            .unwrap()
            .cfx_claims
            .get_or_insert_with(BTreeMap::new)
            .insert(cfx_sentinel(), 1_000_000_000_000_000_000);

        let pos = state.get_user_position(&user_a()).unwrap();
        assert_eq!(pos.total_usd_value_e8s, 125_00000000); // 100 + 25
        assert_eq!(
            pos.stablecoin_balances.get(&icusd_ledger()),
            Some(&100_00000000)
        );
        assert_eq!(
            pos.stablecoin_balances.get(&ckusdt_ledger()),
            Some(&25_000_000)
        );
        assert_eq!(
            pos.cfx_claims
                .as_ref()
                .and_then(|claims| claims.get(&cfx_sentinel()))
                .copied(),
            Some(1_000_000_000_000_000_000),
            "user position exposes restored CFX claims for auditability",
        );

        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 1_00000000);
        let pos_b = state.get_user_position(&user_b()).unwrap();
        assert!(
            pos_b.cfx_claims.clone().unwrap_or_default().is_empty(),
            "normal depositors without chain claims expose an empty optional map",
        );

        // Nonexistent user
        assert!(state.get_user_position(&user_c()).is_none());
    }

    // ─── Test: Multiple deposits accumulate ───

    #[test]
    fn test_multiple_deposits_accumulate() {
        let mut state = test_state();

        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 50_00000000);
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 30_00000000);
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 20_00000000);

        let pos = state.deposits.get(&user_a()).unwrap();
        assert_eq!(
            pos.stablecoin_balances.get(&icusd_ledger()),
            Some(&100_00000000)
        );
        assert_eq!(
            state.total_stablecoin_balances.get(&icusd_ledger()),
            Some(&100_00000000)
        );
    }

    // ─── Test: Interest Distribution ───

    #[test]
    fn test_distribute_interest_single_depositor() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);

        state.distribute_interest_revenue(icusd_ledger(), 5_00000000, None);

        let pos = state.deposits.get(&user_a()).unwrap();
        assert_eq!(pos.stablecoin_balances[&icusd_ledger()], 105_00000000);
        assert_eq!(pos.total_interest_earned_e8s, Some(5_00000000)); // icUSD is 8 decimals = e8s
        assert_eq!(state.total_interest_received_e8s, Some(5_00000000));
        assert_eq!(
            state.total_stablecoin_balances[&icusd_ledger()],
            105_00000000
        );
    }

    #[test]
    fn test_distribute_interest_proportional() {
        let mut state = test_state();
        // A has 75%, B has 25%
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 75_00000000);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 25_00000000);

        state.distribute_interest_revenue(icusd_ledger(), 10_00000000, None);

        let a = state.deposits.get(&user_a()).unwrap();
        let b = state.deposits.get(&user_b()).unwrap();
        // A gets 7.5, B gets 2.5
        assert_eq!(a.stablecoin_balances[&icusd_ledger()], 82_50000000);
        assert_eq!(b.stablecoin_balances[&icusd_ledger()], 27_50000000);
        // Total should be exactly original + interest
        assert_eq!(
            state.total_stablecoin_balances[&icusd_ledger()],
            110_00000000
        );
    }

    #[test]
    fn test_distribute_interest_zero_total_noop() {
        let mut state = test_state();
        // No depositors for icUSD
        state.distribute_interest_revenue(icusd_ledger(), 5_00000000, None);
        assert_eq!(state.total_interest_received_e8s, Some(0));
    }

    #[test]
    fn test_distribute_interest_dust_handling() {
        let mut state = test_state();
        // 3 depositors with equal balances, interest = 10 (not divisible by 3)
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 100);
        add_deposit_direct(
            &mut state,
            Principal::from_slice(&[99]),
            icusd_ledger(),
            100,
        );

        state.distribute_interest_revenue(icusd_ledger(), 10, None);

        // Each gets floor(10 * 100/300) = 3. Dust = 10 - 9 = 1 goes to first depositor.
        let total: u64 = state
            .deposits
            .values()
            .map(|p| {
                p.stablecoin_balances
                    .get(&icusd_ledger())
                    .copied()
                    .unwrap_or(0)
            })
            .sum();
        assert_eq!(total, 310, "All interest must be accounted for");
        assert_eq!(state.total_stablecoin_balances[&icusd_ledger()], 310);
    }

    #[test]
    fn test_distribute_interest_cross_stablecoin() {
        // Under the icUSD-only interest rule, a ckUSDT-only depositor earns
        // no interest. They still participate in liquidations pro-rata
        // (separate code path) but are excluded from the interest stream.
        let mut state = test_state(); // Already has ckUSDT registered (6 decimals, priority 2)

        // A deposits 50 icUSD, B deposits 50 ckUSDT (both worth $50)
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 50_00000000);
        add_deposit_direct(&mut state, user_b(), ckusdt_ledger(), 50_000_000); // 50 * 10^6

        // Distribute 10 icUSD interest
        state.distribute_interest_revenue(icusd_ledger(), 10_00000000, None);

        let a = state.deposits.get(&user_a()).unwrap();
        let b = state.deposits.get(&user_b()).unwrap();
        let a_interest = a.stablecoin_balances[&icusd_ledger()] - 50_00000000;
        let b_interest = b
            .stablecoin_balances
            .get(&icusd_ledger())
            .copied()
            .unwrap_or(0);
        // icUSD-only rule: A (the icUSD depositor) gets the full 10 icUSD,
        // B (the ckUSDT depositor) gets nothing.
        assert_eq!(
            a_interest, 10_00000000,
            "icUSD depositor should receive the full 10 icUSD interest"
        );
        assert_eq!(
            b_interest, 0,
            "ckUSDT depositor should earn no interest under icUSD-only rule"
        );
        assert_eq!(
            b.stablecoin_balances[&ckusdt_ledger()],
            50_000_000,
            "B: ckUSDT unchanged"
        );
        assert_eq!(
            state.total_stablecoin_balances[&icusd_ledger()],
            60_00000000
        );
    }

    #[test]
    fn test_distribute_interest_3usd_lp_depositor() {
        // Under the icUSD-only interest rule, a 3USD LP depositor earns
        // no interest. They still participate in liquidations pro-rata
        // (separate code path) but are excluded from the interest stream.
        let mut state = test_state_with_3usd();

        // A deposits 100 icUSD ($100), B deposits 100 3USD (worth ~$104.92 at vp=1.0492)
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_b(), three_usd_ledger(), 100_00000000);

        // Distribute 20 icUSD interest
        state.distribute_interest_revenue(icusd_ledger(), 20_00000000, None);

        let a = state.deposits.get(&user_a()).unwrap();
        let b = state.deposits.get(&user_b()).unwrap();
        let a_interest = a.stablecoin_balances[&icusd_ledger()] - 100_00000000;
        let b_interest = b
            .stablecoin_balances
            .get(&icusd_ledger())
            .copied()
            .unwrap_or(0);
        // icUSD-only rule: A (the icUSD depositor) takes the entire 20 icUSD,
        // B (the 3USD LP depositor) gets nothing.
        assert_eq!(
            a_interest, 20_00000000,
            "icUSD depositor should receive the full 20 icUSD interest"
        );
        assert_eq!(
            b_interest, 0,
            "3USD depositor should earn no interest under icUSD-only rule"
        );
        assert_eq!(
            b.stablecoin_balances[&three_usd_ledger()],
            100_00000000,
            "B: 3USD position unchanged"
        );
    }

    #[test]
    fn test_distribute_interest_icusd_only() {
        // Two depositors, both opted in for ICP collateral interest:
        //   - user_a: 100 icUSD
        //   - user_b: 100 3USD (LP token, virtual_price = 1.0492)
        // Interest of 10 icUSD is distributed.
        // Expected (under icUSD-only rule): user_a gets 10 icUSD, user_b gets 0.
        let mut state = test_state_with_3usd();

        // Deposit 100 icUSD for user_a, 100 3USD for user_b (both opted in for ICP by default)
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_b(), three_usd_ledger(), 100_00000000);

        state.distribute_interest_revenue(icusd_ledger(), 10_00000000, Some(icp_ledger()));

        let alice_icusd = state
            .deposits
            .get(&user_a())
            .unwrap()
            .stablecoin_balances
            .get(&icusd_ledger())
            .copied()
            .unwrap_or(0);
        let bob_icusd = state
            .deposits
            .get(&user_b())
            .unwrap()
            .stablecoin_balances
            .get(&icusd_ledger())
            .copied()
            .unwrap_or(0);

        assert_eq!(
            alice_icusd,
            100_00000000 + 10_00000000,
            "icUSD depositor should receive the full 10 icUSD interest"
        );
        assert_eq!(
            bob_icusd, 0,
            "3USD depositor should receive no icUSD interest"
        );
    }

    #[test]
    fn test_distribute_interest_mixed_position() {
        // Tests the most common real-world scenario: a depositor with both icUSD
        // and 3USD. Only the icUSD slice should count toward their interest share.
        //
        // Setup:
        //   - user_a: 100 icUSD only
        //   - user_b: 100 icUSD + 100 3USD (mixed position)
        // Distribute: 20 icUSD interest, no collateral_type filter
        // Expected (pro-rata on icUSD-only): each gets 10 icUSD
        //   - user_a: 100 → 110
        //   - user_b's icUSD: 100 → 110 (user_b's 3USD unchanged at 100)
        let mut state = test_state_with_3usd();

        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_b(), three_usd_ledger(), 100_00000000);

        state.distribute_interest_revenue(icusd_ledger(), 20_00000000, None);

        let alice_icusd = state
            .deposits
            .get(&user_a())
            .unwrap()
            .stablecoin_balances
            .get(&icusd_ledger())
            .copied()
            .unwrap_or(0);
        let bob_icusd = state
            .deposits
            .get(&user_b())
            .unwrap()
            .stablecoin_balances
            .get(&icusd_ledger())
            .copied()
            .unwrap_or(0);
        let bob_three_usd = state
            .deposits
            .get(&user_b())
            .unwrap()
            .stablecoin_balances
            .get(&three_usd_ledger())
            .copied()
            .unwrap_or(0);

        assert_eq!(
            alice_icusd, 110_00000000,
            "user_a (100 icUSD) earns 10 icUSD on equal-icUSD share"
        );
        assert_eq!(
            bob_icusd, 110_00000000,
            "user_b's icUSD slice (100) earns 10 icUSD (same as user_a)"
        );
        assert_eq!(
            bob_three_usd, 100_00000000,
            "user_b's 3USD balance is not credited and not touched"
        );
    }

    #[test]
    fn test_eligible_icusd_per_collateral_excludes_non_icusd_deposits() {
        let mut state = test_state_with_3usd();

        // Interest is paid only against icUSD. Mixed and non-icUSD positions
        // must not dilute the per-collateral APY denominator.
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_b(), three_usd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_c(), ckusdt_ledger(), 100_000_000);

        let status = state.get_pool_status();
        let eligible_icp = status
            .eligible_icusd_per_collateral
            .iter()
            .find(|(collateral, _)| *collateral == icp_ledger())
            .map(|(_, amount)| *amount)
            .expect("ICP collateral should be registered");

        assert_eq!(
            eligible_icp, 200_00000000,
            "only the two 100 icUSD balances should determine the interest APY"
        );

        let liquidation_capacity_icp = status
            .eligible_usd_per_collateral
            .as_ref()
            .expect("current canister must report all-token liquidation capacity")
            .iter()
            .find(|(collateral, _)| *collateral == icp_ledger())
            .map(|(_, amount)| *amount)
            .expect("ICP collateral should be registered");
        assert_eq!(
            liquidation_capacity_icp, 404_92000000,
            "liquidation capacity must still include 3USD at its virtual price and ckUSDT"
        );
    }

    #[test]
    fn test_distribute_interest_no_icusd_depositors_requires_reconciliation() {
        // Automatic reassignment of this mint to a later depositor would create
        // a windfall with no defined entitlement, so it remains uncredited for
        // explicit operator reconciliation.
        let mut state = test_state_with_3usd();

        // Both depositors hold only 3USD — no icUSD anywhere
        add_deposit_direct(&mut state, user_a(), three_usd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_b(), three_usd_ledger(), 100_00000000);

        let total_received_before = state.total_interest_received_e8s.unwrap_or(0);
        let stable_balance_before = state
            .total_stablecoin_balances
            .get(&icusd_ledger())
            .copied()
            .unwrap_or(0);

        state.distribute_interest_revenue(icusd_ledger(), 10_00000000, Some(icp_ledger()));

        // No depositor or aggregate is credited.
        assert_eq!(
            state.total_interest_received_e8s.unwrap_or(0),
            total_received_before,
        );
        assert_eq!(
            state
                .total_stablecoin_balances
                .get(&icusd_ledger())
                .copied()
                .unwrap_or(0),
            stable_balance_before,
            "unallocated interest is not withdrawable without reconciliation"
        );

        // Neither depositor's balances changed
        for user in [user_a(), user_b()] {
            let pos = state.deposits.get(&user).unwrap();
            assert_eq!(
                pos.stablecoin_balances
                    .get(&icusd_ledger())
                    .copied()
                    .unwrap_or(0),
                0,
                "depositor without icUSD should not be credited"
            );
            assert_eq!(
                pos.stablecoin_balances
                    .get(&three_usd_ledger())
                    .copied()
                    .unwrap_or(0),
                100_00000000,
                "3USD balance unchanged"
            );
        }
    }

    #[test]
    fn interest_excludes_icusd_depositor_opted_out_of_source_collateral() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 100_00000000);
        state.opt_out_collateral(&user_a(), icp_ledger()).unwrap();

        state.distribute_interest_revenue(icusd_ledger(), 20_00000000, Some(icp_ledger()));

        assert_eq!(
            state.deposits[&user_a()].stablecoin_balances[&icusd_ledger()],
            100_00000000,
            "a depositor opted out of ICP receives none of the ICP-vault interest"
        );
        assert_eq!(
            state.deposits[&user_b()].stablecoin_balances[&icusd_ledger()],
            120_00000000,
            "the opted-in icUSD depositor receives the full ICP-vault interest"
        );
    }

    #[test]
    fn user_interest_eligibility_matches_native_opt_in_policy() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_00000000);

        let before = state.get_user_position(&user_a()).unwrap();
        assert!(
            !before
                .eligible_interest_collateral
                .as_ref()
                .expect("current canister reports exact eligibility")
                .contains(&xrp_ledger()),
            "XRP must be absent until a payout address opts the depositor in"
        );

        state
            .opt_in_native_collateral(&user_a(), xrp_ledger(), valid_xrp_address())
            .unwrap();
        let after = state.get_user_position(&user_a()).unwrap();
        assert!(
            after
                .eligible_interest_collateral
                .as_ref()
                .expect("current canister reports exact eligibility")
                .contains(&xrp_ledger()),
            "the UI-facing eligibility set must include XRP after native opt-in"
        );
    }

    // ─── Test: Rounding dust doesn't drift aggregate totals ───

    #[test]
    fn test_liquidation_no_rounding_drift() {
        let mut state = test_state();

        // Create 3 depositors with balances that produce rounding dust:
        // 3_333_333, 3_333_333, 3_333_334 = 10_000_000 total (in e8s icUSD)
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 3_333_333);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 3_333_333);
        add_deposit_direct(&mut state, user_c(), icusd_ledger(), 3_333_334);

        // Total: 10_000_000
        assert!(state.validate_state().is_ok());

        // Consume 1_000_000 — proportional split produces rounding:
        // user_a: 1_000_000 * 3_333_333 / 10_000_000 = 333_333 (truncated from 333_333.3)
        // user_b: 333_333
        // user_c: 1_000_000 * 3_333_334 / 10_000_000 = 333_333 (truncated from 333_333.4)
        // Sum of shares: 999_999 (less than 1_000_000!)
        let mut consumed = BTreeMap::new();
        consumed.insert(icusd_ledger(), 1_000_000);

        state.process_liquidation_gains_at(
            1,
            icp_ledger(),
            &consumed,
            500_000,
            7_50000000,
            1_000_000_000,
        ).unwrap();

        // The critical assertion: both the aggregate and depositor balances
        // fall by the full ledger debit, including the one-unit remainder.
        assert!(
            state.validate_state().is_ok(),
            "State must remain consistent after rounding"
        );

        // Verify individual balances sum to aggregate
        let sum: u64 = state
            .deposits
            .values()
            .map(|p| {
                p.stablecoin_balances
                    .get(&icusd_ledger())
                    .copied()
                    .unwrap_or(0)
            })
            .sum();
        let tracked = state
            .total_stablecoin_balances
            .get(&icusd_ledger())
            .copied()
            .unwrap_or(0);
        assert_eq!(
            sum, tracked,
            "Sum of individual balances must equal aggregate"
        );
        assert_eq!(tracked, 9_000_000, "the full debit must be accounted");

        let debits = [user_a(), user_b(), user_c()].map(|owner| {
            let remaining = state
                .deposits
                .get(&owner)
                .and_then(|position| position.stablecoin_balances.get(&icusd_ledger()))
                .copied()
                .unwrap_or(0);
            let initial = if owner == user_c() { 3_333_334 } else { 3_333_333 };
            initial - remaining
        });
        assert_eq!(debits.iter().sum::<u64>(), 1_000_000);
        assert_eq!(debits, [333_334, 333_333, 333_333]);
    }

    #[test]
    fn exact_liquidation_debit_rejects_insufficient_balance_without_mutation() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 1);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 1);
        add_deposit_direct(&mut state, user_c(), icusd_ledger(), 1);
        let before = state.clone();
        let consumed = BTreeMap::from([(icusd_ledger(), 4)]);

        let result = state.process_liquidation_gains_at(
            9,
            icp_ledger(),
            &consumed,
            1,
            7_50000000,
            1_000_000_001,
        );

        assert!(matches!(
            result,
            Err(StabilityPoolError::LiquidationFailed { .. })
        ));
        assert_eq!(state.deposits, before.deposits);
        assert_eq!(
            state.total_stablecoin_balances,
            before.total_stablecoin_balances
        );
        assert_eq!(state.liquidation_history, before.liquidation_history);
    }

    #[test]
    fn exact_liquidation_debit_assigns_dust_in_principal_order() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 1);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 1);
        add_deposit_direct(&mut state, user_c(), icusd_ledger(), 1);
        let consumed = BTreeMap::from([(icusd_ledger(), 2)]);

        state
            .process_liquidation_gains_at(
                10,
                icp_ledger(),
                &consumed,
                2,
                7_50000000,
                1_000_000_002,
            )
            .expect("dust liquidation debit must be exact");

        let remaining = [user_a(), user_b(), user_c()].map(|owner| {
            state
                .deposits
                .get(&owner)
                .and_then(|position| position.stablecoin_balances.get(&icusd_ledger()))
                .copied()
                .unwrap_or(0)
        });
        assert_eq!(remaining, [0, 0, 1]);
        assert_eq!(state.total_stablecoin_balances[&icusd_ledger()], 1);
        assert!(state.validate_state().is_ok());
    }

    // ─── 3USD / LP Token Tests ───

    fn three_usd_ledger() -> Principal {
        Principal::from_slice(&[30])
    }
    fn three_pool_canister() -> Principal {
        Principal::from_slice(&[31])
    }

    /// Build a test state with 3USD LP token registered.
    fn test_state_with_3usd() -> StabilityPoolState {
        let mut state = test_state();
        state.register_stablecoin(StablecoinConfig {
            ledger_id: three_usd_ledger(),
            symbol: "3USD".to_string(),
            decimals: 8,
            priority: 0, // consumed last
            is_active: true,
            transfer_fee: Some(0),
            is_lp_token: Some(true),
            underlying_pool: Some(three_pool_canister()),
        });
        // Set virtual price to ~1.0492 (scaled 1e18)
        state
            .cached_virtual_prices
            .get_or_insert_with(BTreeMap::new)
            .insert(three_usd_ledger(), 1_049_200_000_000_000_000u128);
        state
    }

    #[test]
    fn exact_three_usd_gain_assigns_tiny_rounding_debit_and_collateral_deterministically() {
        let mut state = test_state_with_3usd();
        let ledger = three_usd_ledger();
        let collateral = icp_ledger();
        state.add_deposit_at(user_a(), ledger, 1, 123);
        state.add_deposit_at(user_b(), ledger, 1, 123);

        state
            .process_three_usd_reserve_gains_exact_at(
                77,
                ledger,
                collateral,
                1,
                7,
                100_000_000,
                123,
            )
            .expect("exact one-unit absorb is charged");

        assert_eq!(state.total_stablecoin_balances.get(&ledger), Some(&1));
        assert_eq!(
            state.deposits[&user_a()].stablecoin_balances.get(&ledger),
            None
        );
        assert_eq!(
            state.deposits[&user_b()].stablecoin_balances.get(&ledger),
            Some(&1)
        );
        assert_eq!(
            state.deposits[&user_a()].collateral_gains.get(&collateral),
            Some(&7)
        );
        assert_eq!(
            state
                .deposits
                .get(&user_b())
                .and_then(|p| p.collateral_gains.get(&collateral)),
            None
        );
        assert!(state.validate_state().is_ok());
    }

    #[test]
    fn exact_three_usd_gain_rejects_insufficient_opted_balance_without_mutation() {
        let mut state = test_state_with_3usd();
        let ledger = three_usd_ledger();
        let collateral = icp_ledger();
        state.add_deposit_at(user_a(), ledger, 1, 123);
        let before = state.clone();
        assert!(state
            .process_three_usd_reserve_gains_exact_at(
                77,
                ledger,
                collateral,
                2,
                7,
                100_000_000,
                123,
            )
            .is_err());
        assert_eq!(
            state.total_stablecoin_balances,
            before.total_stablecoin_balances
        );
        assert_eq!(state.deposits, before.deposits);
    }

    #[test]
    fn test_lp_to_usd_e8s_conversion() {
        // 1 3USD at vp=1.0492 → 1.0492 USD
        let vp = 1_049_200_000_000_000_000u128;
        assert_eq!(lp_to_usd_e8s(100_000_000, vp), 104_920_000);

        // 10 3USD
        assert_eq!(lp_to_usd_e8s(1_000_000_000, vp), 1_049_200_000);

        // 0 3USD
        assert_eq!(lp_to_usd_e8s(0, vp), 0);

        // vp=1.0 (exactly 1e18)
        assert_eq!(
            lp_to_usd_e8s(100_000_000, 1_000_000_000_000_000_000),
            100_000_000
        );
    }

    #[test]
    fn test_usd_e8s_to_lp_conversion() {
        let vp = 1_049_200_000_000_000_000u128;
        // 1 USD → ~0.9531 3USD LP
        let lp = usd_e8s_to_lp(100_000_000, vp);
        assert!(
            lp > 95_000_000 && lp < 96_000_000,
            "Expected ~95.3M, got {}",
            lp
        );

        // Round-trip: lp_to_usd then back (may lose 1 unit to rounding)
        let usd = lp_to_usd_e8s(lp, vp);
        assert!(
            (usd as i64 - 100_000_000i64).abs() <= 1,
            "Round-trip drift too large"
        );

        // Zero virtual price → 0
        assert_eq!(usd_e8s_to_lp(100_000_000, 0), 0);
    }

    #[test]
    fn test_total_usd_value_with_lp_token() {
        let state = test_state_with_3usd();
        let vp_map = state.virtual_prices();

        let mut pos = DepositPosition::new(0);
        // 1 icUSD (e8s)
        pos.stablecoin_balances.insert(icusd_ledger(), 100_000_000);
        // 1 3USD LP (worth ~1.0492 USD)
        pos.stablecoin_balances
            .insert(three_usd_ledger(), 100_000_000);

        let total = pos.total_usd_value(&state.stablecoin_registry, vp_map);
        // 100_000_000 + 104_920_000 = 204_920_000
        assert_eq!(total, 204_920_000);
    }

    #[test]
    fn test_total_usd_value_lp_without_virtual_price() {
        let mut state = test_state_with_3usd();
        // Remove cached virtual price
        state.cached_virtual_prices = Some(BTreeMap::new());

        let mut pos = DepositPosition::new(0);
        pos.stablecoin_balances
            .insert(three_usd_ledger(), 100_000_000);

        // Without virtual price, LP tokens valued at 0
        let total = pos.total_usd_value(&state.stablecoin_registry, state.virtual_prices());
        assert_eq!(total, 0);
    }

    #[test]
    fn test_compute_token_draw_with_3usd() {
        let mut state = test_state_with_3usd();

        // Add deposits: 1 icUSD (priority 1), 2 ckUSDT (priority 2), 5 3USD (priority 0)
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 100_000_000); // 1 icUSD
        add_deposit_direct(&mut state, user_a(), ckusdt_ledger(), 2_000_000); // 2 ckUSDT
        add_deposit_direct(&mut state, user_a(), three_usd_ledger(), 500_000_000); // 5 3USD

        // Draw 3 USD — should consume ckUSDT first (priority 2), then icUSD (priority 1)
        let draw = state.compute_token_draw(300_000_000, &icp_ledger()); // 3 USD e8s
        assert!(
            draw.contains_key(&ckusdt_ledger()),
            "Should draw from ckUSDT (priority 2)"
        );
        assert!(
            draw.contains_key(&icusd_ledger()),
            "Should draw from icUSD (priority 1)"
        );
        assert!(
            !draw.contains_key(&three_usd_ledger()),
            "Should NOT draw from 3USD yet (priority 0)"
        );

        // Draw 5 USD — should consume all ckUSDT + icUSD, then dip into 3USD
        let draw = state.compute_token_draw(500_000_000, &icp_ledger()); // 5 USD e8s
        assert!(
            draw.contains_key(&ckusdt_ledger()),
            "Should draw from ckUSDT"
        );
        assert!(draw.contains_key(&icusd_ledger()), "Should draw from icUSD");
        assert!(
            draw.contains_key(&three_usd_ledger()),
            "Should draw from 3USD for remainder"
        );
    }

    #[test]
    fn three_usd_admission_draw_uses_only_the_unique_3usd_lp_and_caps_to_balance() {
        let mut state = test_state_with_3usd();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 900_000_000);
        add_deposit_direct(&mut state, user_a(), ckusdt_ledger(), 900_000_000);
        add_deposit_direct(&mut state, user_a(), three_usd_ledger(), 200_000_000);
        state.register_stablecoin(StablecoinConfig {
            ledger_id: Principal::from_slice(&[45]),
            symbol: "otherLP".into(),
            decimals: 8,
            priority: 5,
            is_active: true,
            transfer_fee: Some(0),
            is_lp_token: Some(true),
            underlying_pool: Some(Principal::from_slice(&[46])),
        });
        add_deposit_direct(&mut state, user_a(), Principal::from_slice(&[45]), 900_000_000);

        let (ledger, amount, covered) = state
            .compute_three_usd_token_draw(500_000_000, &icp_ledger())
            .expect("configured 3USD LP is eligible");
        assert_eq!(ledger, three_usd_ledger());
        assert!(amount > 0 && amount <= 200_000_000);
        assert!(covered > 0 && covered <= 500_000_000);
        assert_eq!(covered, lp_to_usd_e8s(amount, 1_049_200_000_000_000_000));
    }

    #[test]
    fn three_usd_admission_draw_fails_closed_without_exact_3usd_lp_or_price() {
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 500_000_000);
        assert!(state
            .compute_three_usd_token_draw(100_000_000, &icp_ledger())
            .is_none());

        let mut state = test_state_with_3usd();
        add_deposit_direct(&mut state, user_a(), three_usd_ledger(), 500_000_000);
        state.cached_virtual_prices = Some(BTreeMap::new());
        assert!(state
            .compute_three_usd_token_draw(100_000_000, &icp_ledger())
            .is_none());

        let mut state = test_state_with_3usd();
        add_deposit_direct(&mut state, user_a(), three_usd_ledger(), 500_000_000);
        state
            .cached_virtual_prices
            .as_mut()
            .unwrap()
            .insert(three_usd_ledger(), 3_000_000_000_000_000_000);
        let (_, amount, covered) = state
            .compute_three_usd_token_draw(10_000_000, &icp_ledger())
            .expect("high virtual price still yields a bounded draw");
        assert_eq!(amount, 3_333_333);
        assert_eq!(covered, 9_999_999);
        assert!(covered <= 10_000_000, "rounded LP value cannot exceed debt target");

        let config = state
            .stablecoin_registry
            .get_mut(&three_usd_ledger())
            .unwrap();
        config.is_active = false;
        assert!(state
            .compute_three_usd_token_draw(10_000_000, &icp_ledger())
            .is_none());
    }

    #[test]
    fn test_effective_pool_includes_3usd_at_virtual_price() {
        let mut state = test_state_with_3usd();

        // Only 3USD deposit: 10 LP tokens at vp=1.0492
        add_deposit_direct(&mut state, user_a(), three_usd_ledger(), 1_000_000_000); // 10 3USD

        let effective = state.effective_pool_for_collateral(&icp_ledger());
        // 10 * 1.0492 = 10.492 USD = 1_049_200_000 e8s
        assert_eq!(effective, 1_049_200_000);
    }

    // ─── Test: Pending Refunds (audit IC-S-001) ───

    #[test]
    fn ic_s_001_pending_refund_bookkeeping() {
        let mut state = test_state();

        // Record two refunds for user_a and one for user_b.
        let id0 = state.record_pending_refund(
            user_a(),
            icusd_ledger(),
            5_00000000,
            "approve failed".to_string(),
            100,
        );
        let id1 = state.record_pending_refund(
            user_a(),
            ckusdt_ledger(),
            7_000_000,
            "add_liquidity failed".to_string(),
            200,
        );
        let id2 = state.record_pending_refund(
            user_b(),
            icusd_ledger(),
            1_00000000,
            "approve failed".to_string(),
            300,
        );
        assert_eq!((id0, id1, id2), (0, 1, 2), "refund ids must be monotonic");

        // Per-user listing only returns the owner's records.
        let a_refunds = state.pending_refunds_for(&user_a());
        assert_eq!(a_refunds.len(), 2);
        assert!(a_refunds.iter().all(|r| r.user == user_a()));
        assert_eq!(state.pending_refunds_for(&user_b()).len(), 1);
        assert!(state.pending_refunds_for(&user_c()).is_empty());

        // take removes the record (remove-before-transfer): a second take
        // returns None, so two concurrent claims cannot both pay out.
        let taken = state.take_pending_refund(id0).expect("first take succeeds");
        assert_eq!(taken.amount, 5_00000000);
        assert!(
            state.take_pending_refund(id0).is_none(),
            "double-claim must not pay twice"
        );

        // put_pending_refund restores the record after a failed payout transfer.
        state.put_pending_refund(taken);
        assert_eq!(state.pending_refunds_for(&user_a()).len(), 2);

        // ids keep growing across take/put cycles.
        let id3 = state.record_pending_refund(user_c(), icusd_ledger(), 1, "x".to_string(), 400);
        assert_eq!(id3, 3);
    }

    #[test]
    fn cl10_forward_receipt_index_rebuilds_for_old_batches_and_caps_new_history() {
        let mut state = test_state();
        let batch = state
            .queue_unallocated_interest_forward_at(44, icusd_ledger(), 50, 1)
            .expect("queue receipt");
        state.unallocated_interest_mint_index = None;
        state.initialize_unallocated_interest_mint_index();
        assert_eq!(state.unallocated_interest_mint_index.as_ref().unwrap().get(&44), Some(&batch));
        assert_eq!(batch, 0);

        let mut full = test_state();
        let index = full.unallocated_interest_mint_index.as_mut().unwrap();
        index.extend((0..MAX_UNALLOCATED_INTEREST_MINT_RECEIPTS as u64).map(|block| (block, 0)));
        assert!(
            matches!(
            full.queue_unallocated_interest_forward_at(20_000, icusd_ledger(), 1, 2),
            Err(StabilityPoolError::SystemBusy),
            ),
            "bounded receipt history holds new backend notifications at capacity"
        );
    }

    #[test]
    fn interest_forward_stable_admission_happens_before_heap_journal_mutation() {
        let mut state = test_state();
        let before = state.clone();
        let rejected = state.queue_unallocated_interest_forward_at_with_admission(
            91,
            icusd_ledger(),
            500,
            7,
            |pool, id| {
                assert_eq!(id, 0);
                assert_eq!(pool.unallocated_interest_forward_batches.as_ref().unwrap().len(), 0);
                assert!(!pool.unallocated_interest_mint_index.as_ref().unwrap().contains_key(&91));
                Err(StabilityPoolError::SystemBusy)
            },
        );
        assert!(matches!(rejected, Err(StabilityPoolError::SystemBusy)));
        assert_eq!(state.unallocated_interest_forward_batches, before.unallocated_interest_forward_batches);
        assert_eq!(state.unallocated_interest_mint_index, before.unallocated_interest_mint_index);

        let admitted = state.queue_unallocated_interest_forward_at_with_admission(
            91,
            icusd_ledger(),
            500,
            7,
            |pool, id| {
                assert_eq!(pool.unallocated_interest_forward_batches.as_ref().unwrap().len(), 0);
                assert_eq!(id, 0);
                Ok(())
            },
        ).unwrap();
        assert_eq!(admitted, 0);
        assert_eq!(state.unallocated_interest_forward_batches.as_ref().unwrap()[&0].source_mint_blocks, vec![91]);
        assert_eq!(state.unallocated_interest_mint_index.as_ref().unwrap().get(&91), Some(&0));
    }

    #[test]
    fn ic_s_001_pending_refund_overflow_preserves_oldest_rows() {
        let mut state = test_state();
        for i in 0..MAX_PENDING_REFUNDS {
            state.record_pending_refund(
                user_a(),
                icusd_ledger(),
                i as u64 + 1,
                "fail".to_string(),
                i as u64,
            );
        }
        assert_eq!(
            state.pending_refunds_for(&user_a()).len(),
            MAX_PENDING_REFUNDS
        );

        // Admission is rejected before a pull when full. If the invariant is
        // nevertheless exceeded after value movement, insertion is fail-safe.
        let extra_id =
            state.record_pending_refund(user_a(), icusd_ledger(), 999, "fail".to_string(), 999);
        assert_eq!(extra_id, MAX_PENDING_REFUNDS as u64);
        assert_eq!(
            state.pending_refunds_for(&user_a()).len(),
            MAX_PENDING_REFUNDS + 1
        );
        assert_eq!(state.take_pending_refund(0).unwrap().amount, 1);
    }

    #[test]
    fn pending_refund_liability_is_removed_only_with_the_current_verified_attempt() {
        let mut state = test_state();
        let id = state.record_pending_refund(
            user_a(),
            icusd_ledger(),
            1_000_000,
            "ambiguous transfer".to_string(),
            100,
        );
        assert!(state.pending_refund_attempt_initializable(id));
        let attempt = PendingRefundPayoutAttempt {
            refund_id: id,
            token_ledger: icusd_ledger(),
            from: icrc_ledger_types::icrc1::account::Account {
                owner: Principal::from_slice(&[99]),
                subaccount: None,
            },
            to: icrc_ledger_types::icrc1::account::Account {
                owner: user_a(),
                subaccount: None,
            },
            amount: 900_000,
            fee: 100_000,
            memo: b"RSPRFND:attempt".to_vec(),
            created_at_time_ns: 200,
            history_start_index: 5,
            dispatch_started: true,
            history_next_index: Some(5),
            history_tip: Some(6),
            expected_block_index: Some(5),
            last_error: None,
        };
        state.put_pending_refund_attempt(attempt.clone());
        assert!(!state.pending_refund_attempt_initializable(id));
        let stable_bytes = Encode!(&state).expect("encode pending refund attempt");
        state = Decode!(&stable_bytes, StabilityPoolState)
            .expect("attempt journal survives stable-state decode");
        assert_eq!(state.pending_refund_attempt(id), Some(attempt.clone()));
        assert!(!state.pending_refund_attempt_initializable(id));
        assert_eq!(state.pending_refunds_for(&user_a()).len(), 1);

        let mut mismatched = attempt.clone();
        mismatched.fee += 1;
        assert!(
            !state.finalize_pending_refund_payout(id, &mismatched),
            "a receipt for a different tuple cannot discharge the row",
        );
        assert_eq!(state.pending_refunds_for(&user_a()).len(), 1);
        assert!(state.finalize_pending_refund_payout(id, &attempt));
        assert!(state.pending_refunds_for(&user_a()).is_empty());
        assert!(state.pending_refund_attempt(id).is_none());
    }

    #[test]
    fn legacy_attemptless_refund_is_not_marked_safe_for_first_dispatch() {
        let mut state = test_state();
        let id = state.record_pending_refund(
            user_a(),
            icusd_ledger(),
            1_000_000,
            "legacy ambiguous refund".to_string(),
            100,
        );
        state.pending_refund_attempt_initialization = None;
        let stable_bytes = Encode!(&state).expect("encode prior pending-refund state");
        let restored =
            Decode!(&stable_bytes, StabilityPoolState).expect("decode prior pending-refund state");
        assert!(restored.pending_refund_attempt(id).is_none());
        assert!(!restored.pending_refund_attempt_initializable(id));
        assert_eq!(restored.pending_refunds_for(&user_a()).len(), 1);
    }

    #[test]
    fn ic_s_001_state_v1_snapshot_decodes_with_empty_pending_refunds() {
        // Pre-IC-S-001 snapshot bytes (no pending_refunds / next_pending_refund_id)
        // must decode without losing positions; pending refunds start empty.
        let mut current = test_state();
        add_deposit_direct(&mut current, user_a(), icusd_ledger(), 42_00000000);
        current.in_flight_liquidations.insert(9_901);
        let v1 = StabilityPoolStateV1 {
            deposits: current.deposits.clone(),
            total_stablecoin_balances: current.total_stablecoin_balances.clone(),
            stablecoin_registry: current.stablecoin_registry.clone(),
            collateral_registry: current.collateral_registry.clone(),
            protocol_canister_id: current.protocol_canister_id,
            configuration: current.configuration.clone(),
            liquidation_history: current.liquidation_history.clone(),
            in_flight_liquidations: current.in_flight_liquidations.clone(),
            total_liquidations_executed: current.total_liquidations_executed,
            pool_creation_timestamp: current.pool_creation_timestamp,
            total_interest_received_e8s: current.total_interest_received_e8s,
            token_consecutive_failures: current.token_consecutive_failures.clone(),
            cached_virtual_prices: current.cached_virtual_prices.clone(),
            protocol_reserve_address: current.protocol_reserve_address,
            is_initialized: current.is_initialized,
            pool_events: current.pool_events.clone(),
            next_event_id: current.next_event_id,
        };
        let bytes = Encode!(&v1).expect("encode v1 snapshot");

        let mut decoded = try_decode_state(&bytes).expect("v1 snapshot must decode");
        assert!(decoded.in_flight_liquidations.contains(&9_901));
        assert!(decoded
            .legacy_ambiguous_liquidation_vaults()
            .is_empty());
        assert_eq!(
            decoded.reconcile_legacy_in_flight_liquidations_after_upgrade(),
            (0, 1)
        );
        assert!(decoded.in_flight_liquidations.is_empty());
        assert!(decoded.is_legacy_liquidation_quarantined(9_901));
        assert!(decoded.pending_outbound_payouts.is_none());
        assert!(decoded.pending_withdrawals.is_none());
        decoded.reconcile_pending_withdrawals_after_upgrade();
        assert!(decoded.pending_withdrawals.as_ref().unwrap().is_empty());
        decoded.initialize_pending_outbound_payouts();
        assert_eq!(
            decoded
                .deposits
                .get(&user_a())
                .and_then(|p| p.stablecoin_balances.get(&icusd_ledger()).copied()),
            Some(42_00000000),
            "depositor positions must survive the v1 fallback",
        );
        assert!(
            decoded
                .pending_refunds
                .clone()
                .unwrap_or_default()
                .is_empty(),
            "pending refunds must start empty after a v1 upgrade",
        );
        assert_eq!(decoded.next_pending_refund_id.unwrap_or(0), 0);
        assert!(decoded
            .pending_refund_attempts
            .unwrap_or_default()
            .is_empty());
        assert!(decoded
            .unallocated_interest_mint_index
            .unwrap_or_default()
            .is_empty());
        assert!(decoded
            .pending_outbound_payouts
            .as_ref()
            .expect("new payout journal initialized for predecessor snapshot")
            .is_empty());
        assert!(decoded
            .completed_outbound_payouts
            .as_ref()
            .expect("completion receipts initialized for predecessor snapshot")
            .is_empty());
        assert_eq!(decoded.last_outbound_payout_created_at_ns, None);
        assert!(decoded.deposit_intent_high_watermarks.unwrap_or_default().is_empty());
        assert!(decoded.pending_deposit_intents.unwrap_or_default().is_empty());
        assert!(decoded.completed_deposit_intents.unwrap_or_default().is_empty());
    }

    #[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
    struct DepositPositionPreCfx {
        pub stablecoin_balances: BTreeMap<Principal, u64>,
        pub collateral_gains: BTreeMap<Principal, u64>,
        pub opted_out_collateral: BTreeSet<Principal>,
        pub deposit_timestamp: u64,
        pub total_claimed_gains: BTreeMap<Principal, u64>,
        pub total_interest_earned_e8s: Option<u64>,
    }

    #[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
    struct StabilityPoolStatePreCfx {
        pub deposits: BTreeMap<Principal, DepositPositionPreCfx>,
        pub total_stablecoin_balances: BTreeMap<Principal, u64>,
        pub stablecoin_registry: BTreeMap<Principal, StablecoinConfig>,
        pub collateral_registry: BTreeMap<Principal, CollateralInfo>,
        pub protocol_canister_id: Principal,
        pub configuration: PoolConfiguration,
        pub liquidation_history: Vec<PoolLiquidationRecord>,
        pub in_flight_liquidations: BTreeSet<u64>,
        pub total_liquidations_executed: u64,
        pub pool_creation_timestamp: u64,
        pub total_interest_received_e8s: Option<u64>,
        pub token_consecutive_failures: Option<BTreeMap<Principal, u32>>,
        pub cached_virtual_prices: Option<BTreeMap<Principal, u128>>,
        pub protocol_reserve_address: Option<Principal>,
        pub is_initialized: bool,
        pub pool_events: Option<Vec<PoolEvent>>,
        pub next_event_id: Option<u64>,
        pub pending_refunds: Option<BTreeMap<u64, PendingRefund>>,
        pub next_pending_refund_id: Option<u64>,
    }

    #[test]
    fn pre_cfx_snapshot_decodes_with_empty_cfx_claims() {
        let mut current = test_state();
        add_deposit_direct(&mut current, user_a(), icusd_ledger(), 42_00000000);
        let pos = current.deposits.get(&user_a()).unwrap();
        let mut deposits = BTreeMap::new();
        deposits.insert(
            user_a(),
            DepositPositionPreCfx {
                stablecoin_balances: pos.stablecoin_balances.clone(),
                collateral_gains: pos.collateral_gains.clone(),
                opted_out_collateral: pos.opted_out_collateral.clone(),
                deposit_timestamp: pos.deposit_timestamp,
                total_claimed_gains: pos.total_claimed_gains.clone(),
                total_interest_earned_e8s: pos.total_interest_earned_e8s,
            },
        );
        let pre_cfx = StabilityPoolStatePreCfx {
            deposits,
            total_stablecoin_balances: current.total_stablecoin_balances.clone(),
            stablecoin_registry: current.stablecoin_registry.clone(),
            collateral_registry: current.collateral_registry.clone(),
            protocol_canister_id: current.protocol_canister_id,
            configuration: current.configuration.clone(),
            liquidation_history: current.liquidation_history.clone(),
            in_flight_liquidations: current.in_flight_liquidations.clone(),
            total_liquidations_executed: current.total_liquidations_executed,
            pool_creation_timestamp: current.pool_creation_timestamp,
            total_interest_received_e8s: current.total_interest_received_e8s,
            token_consecutive_failures: current.token_consecutive_failures.clone(),
            cached_virtual_prices: current.cached_virtual_prices.clone(),
            protocol_reserve_address: current.protocol_reserve_address,
            is_initialized: current.is_initialized,
            pool_events: current.pool_events.clone(),
            next_event_id: current.next_event_id,
            pending_refunds: current.pending_refunds.clone(),
            next_pending_refund_id: current.next_pending_refund_id,
        };
        let bytes = Encode!(&pre_cfx).expect("encode pre-CFX snapshot");

        let decoded = try_decode_state(&bytes).expect("pre-CFX snapshot must decode");
        let decoded_pos = decoded.deposits.get(&user_a()).expect("deposit survives");
        assert!(
            decoded_pos
                .cfx_claims
                .clone()
                .unwrap_or_default()
                .is_empty(),
            "missing CFX claims field must decode as empty",
        );
        assert!(
            decoded_pos
                .native_payout_addresses
                .clone()
                .unwrap_or_default()
                .is_empty(),
            "missing native payout-address field must decode as empty (no UPG-002 wipe)",
        );
        assert!(
            decoded_pos
                .native_payout_destination_tags
                .clone()
                .unwrap_or_default()
                .is_empty(),
            "missing native payout destination-tag field must decode as empty",
        );
        assert!(
            decoded_pos
                .pending_native_xrp_payouts
                .clone()
                .unwrap_or_default()
                .is_empty(),
            "missing pending native-XRP payout field must decode as empty",
        );
        assert!(
            decoded_pos
                .opted_in_chain_collateral
                .clone()
                .unwrap_or_default()
                .is_empty(),
            "missing chain opt-in field must decode as empty",
        );
        assert!(
            decoded
                .chain_collateral_sentinels
                .clone()
                .unwrap_or_default()
                .is_empty(),
            "missing chain sentinel registry must decode as empty",
        );
        assert!(
            decoded
                .chain_claim_sources
                .clone()
                .unwrap_or_default()
                .is_empty(),
            "missing chain claim source inventory must decode as empty",
        );
        assert!(
            decoded
                .pending_chain_absorbs
                .clone()
                .unwrap_or_default()
                .is_empty(),
            "missing pending chain absorb journal must decode as empty",
        );
        assert!(
            decoded
                .completed_chain_absorbs
                .clone()
                .unwrap_or_default()
                .is_empty(),
            "missing completed chain absorb journal must decode as empty",
        );
        assert!(
            decoded
                .pending_native_xrp_absorbs
                .clone()
                .unwrap_or_default()
                .is_empty(),
            "missing pending native-XRP absorb journal must decode as empty",
        );
        assert!(
            decoded
                .completed_cfx_claim_payout_recoveries
                .clone()
                .unwrap_or_default()
                .is_empty(),
            "missing CFX claim payout recovery journal must decode as empty",
        );
        assert!(
            decoded
                .completed_cfx_claim_payout_recovery_floor
                .clone()
                .unwrap_or_default()
                .is_empty(),
            "missing CFX claim payout recovery floor must decode as empty",
        );
    }

    #[test]
    fn completed_chain_absorbs_are_bounded() {
        let mut state = StabilityPoolState::default();
        for vault_id in 0..(MAX_COMPLETED_CHAIN_ABSORBS as u64 + 5) {
            state.record_completed_chain_absorb(ChainSpAbsorbCompletion {
                vault_id,
                result: ChainSpAbsorbResult {
                    success: true,
                    vault_id,
                    chain_id: rumi_protocol_backend::chains::config::ChainId(1030),
                    icusd_burned_e8s: 100_00000000,
                    liquidated_debt_e8s: 100_00000000,
                    collateral_received_native: 10_000_000_000_000_000_000u128,
                    claim_id: vault_id,
                    custody_address: "0xcustody".to_string(),
                    block_index: vault_id,
                    collateral_price_e8s: 5_000_000,
                },
                completed_at_ns: vault_id,
            });
        }

        let completed = state.completed_chain_absorbs.as_ref().unwrap();
        assert_eq!(completed.len(), MAX_COMPLETED_CHAIN_ABSORBS);
        assert!(!completed.contains_key(&0));
        assert!(completed.contains_key(&(MAX_COMPLETED_CHAIN_ABSORBS as u64 + 4)));
    }

    // ─── Test: Opt-out mid-liquidation burn escape (audit AR-S-002) ───

    #[test]
    fn ar_s_002_opt_out_mid_liquidation_escapes_burn() {
        // Demonstrates WHY opt_in/opt_out must reject while a liquidation holds
        // the SP guard: an opt-out landing between the draw snapshot and the
        // burn apportionment escapes its share of the burn entirely while the
        // opted-in remainder over-absorbs. The endpoint-level fix gates
        // opt_in_collateral / opt_out_collateral on
        // pool_guard::liquidation_in_progress() (SystemBusy), so this state
        // sequence is no longer reachable through the canister interface.
        let mut state = test_state();
        add_deposit_direct(&mut state, user_a(), icusd_ledger(), 50_00000000);
        add_deposit_direct(&mut state, user_b(), icusd_ledger(), 50_00000000);

        // Liquidation snapshot: both users opted in, draw 40 icUSD of debt.
        let draw = state.compute_token_draw(40_00000000, &icp_ledger());
        assert_eq!(draw.get(&icusd_ledger()).copied(), Some(40_00000000));

        // Mid-flight mutation (what AR-S-002 blocks): user_b opts out while
        // the liquidation awaits the backend.
        state.opt_out_collateral(&user_b(), icp_ledger()).unwrap();

        state.process_liquidation_gains_at(
            1,
            icp_ledger(),
            &draw,
            10_00000000,
            7_50000000,
            1_000_000_000,
        ).unwrap();

        // user_b escaped the burn entirely (balance untouched, no gains)...
        let pos_b = state.deposits.get(&user_b()).unwrap();
        assert_eq!(
            pos_b.stablecoin_balances.get(&icusd_ledger()).copied(),
            Some(50_00000000),
            "opt-out mid-liquidation escapes the burn",
        );
        assert_eq!(
            pos_b
                .collateral_gains
                .get(&icp_ledger())
                .copied()
                .unwrap_or(0),
            0
        );

        // ...while user_a absorbed the FULL 40 instead of their fair 20.
        let pos_a = state.deposits.get(&user_a()).unwrap();
        assert_eq!(
            pos_a.stablecoin_balances.get(&icusd_ledger()).copied(),
            Some(10_00000000),
            "remaining depositor over-absorbs the escaped share",
        );
    }

    #[test]
    fn three_usd_inventory_pages_pending_then_completed_ids_only() {
        let mut state = StabilityPoolState::default();
        let ledger = Principal::from_slice(&[73]);
        state.pending_three_usd_absorbs = Some(BTreeMap::from([(
            7,
            ThreeUsdReserveAbsorbIntent {
                absorb_id: 20,
                vault_id: 7,
                debt_e8s: 100,
                amount: 90,
                ledger,
                collateral_type: None,
                collateral_ledger: None,
                collateral_price_e8s: None,
            },
        )]));
        state.completed_three_usd_absorbs = Some(BTreeSet::from([21, 23]));

        let first = state.three_usd_absorb_inventory_page(None, 1);
        assert!(matches!(first.entries.as_slice(), [ThreeUsdAbsorbInventoryEntry::Pending(row)] if row.absorb_id == 20));
        assert_eq!(first.next_cursor, Some(ThreeUsdAbsorbInventoryCursor::AfterPendingVaultId(7)));
        assert_eq!(first.completed_id_count, 2);
        assert_eq!(first.completed_id_retention_limit, MAX_COMPLETED_THREE_USD_ABSORBS as u64);
        assert!(first.completed_rows_retain_ids_only);

        let second = state.three_usd_absorb_inventory_page(first.next_cursor, 1);
        assert_eq!(second.entries, vec![ThreeUsdAbsorbInventoryEntry::CompletedAbsorbId(21)]);
        assert_eq!(second.next_cursor, Some(ThreeUsdAbsorbInventoryCursor::AfterCompletedAbsorbId(21)));
        let third = state.three_usd_absorb_inventory_page(second.next_cursor, 1);
        assert_eq!(third.entries, vec![ThreeUsdAbsorbInventoryEntry::CompletedAbsorbId(23)]);
        assert_eq!(third.next_cursor, None);
    }
}
