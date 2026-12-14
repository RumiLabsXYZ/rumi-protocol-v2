use candid::{CandidType, Deserialize, Principal};
use ic_stable_structures::writer::Writer;
use serde::Serialize;
use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::memory;

/// Sentinel used by `BotConfig.icpswap_pool` when an old serialized state has
/// no `icpswap_pool` field. `swap.rs` checks for this and refuses to swap
/// until admin sets a real principal via `set_config`.
fn default_icpswap_pool() -> Principal {
    Principal::anonymous()
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct BotConfig {
    pub backend_principal: Principal,
    pub treasury_principal: Principal,
    pub admin: Principal,
    pub max_slippage_bps: u16,
    pub icp_ledger: Principal,
    pub ckusdc_ledger: Principal,

    // ICPSwap config (replaces kong_swap + three_pool).
    //
    // Defaults to the anonymous principal so that pre-Apr-9 BotConfig blobs
    // (which have no `icpswap_pool` field at all) still deserialize cleanly
    // through the post_upgrade legacy-rescue path. Without this default the
    // rescue's `serde_json::from_slice::<BotState>` returns Err, the post
    // upgrade falls through to `load_config_from_stable`, and that traps on
    // an empty MEM_ID_CONFIG region (rolling the upgrade back).
    //
    // Runtime guard: `swap.rs` rejects swaps when this is anonymous so the
    // bot fails loudly instead of routing trades to nowhere. Admin must set
    // a real pool via `set_config` before liquidations resume.
    #[serde(default = "default_icpswap_pool")]
    pub icpswap_pool: Principal,

    // Cached after admin_resolve_pool_ordering (determines swap direction)
    #[serde(default)]
    pub icpswap_zero_for_one: Option<bool>,

    // Cached ledger fees (set by admin or auto-detected)
    #[serde(default)]
    pub icp_fee_e8s: Option<u64>,
    #[serde(default)]
    pub ckusdc_fee_e6: Option<u64>,

    // Legacy fields kept for deserialization compatibility (ignored at runtime).
    // Can be removed after one upgrade cycle.
    #[serde(default)]
    pub three_pool_principal: Option<Principal>,
    #[serde(default)]
    pub kong_swap_principal: Option<Principal>,
    #[serde(default)]
    pub ckusdt_ledger: Option<Principal>,
    #[serde(default)]
    pub icusd_ledger: Option<Principal>,
}

/// Read-only projection of the live `BotConfig` fields that decide where the
/// vault-158 recovery moves funds. Excludes the admin and legacy fields.
#[derive(CandidType, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotRecoveryConfigView {
    pub backend_principal: Principal,
    pub treasury_principal: Principal,
    pub icp_ledger: Principal,
    pub ckusdc_ledger: Principal,
    pub icp_fee_e8s: Option<u64>,
    pub ckusdc_fee_e6: Option<u64>,
}

impl BotRecoveryConfigView {
    pub fn from_config(config: Option<&BotConfig>) -> Option<Self> {
        config.map(|c| Self {
            backend_principal: c.backend_principal,
            treasury_principal: c.treasury_principal,
            icp_ledger: c.icp_ledger,
            ckusdc_ledger: c.ckusdc_ledger,
            icp_fee_e8s: c.icp_fee_e8s,
            ckusdc_fee_e6: c.ckusdc_fee_e6,
        })
    }
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct BotLiquidationEvent {
    pub timestamp: u64,
    pub vault_id: u64,
    pub debt_covered_e8s: u64,
    pub collateral_received_e8s: u64,
    pub icusd_burned_e8s: u64,
    pub collateral_to_treasury_e8s: u64,
    pub swap_route: String,
    pub effective_price_e8s: u64,
    pub slippage_bps: i32,
    pub success: bool,
    pub error_message: Option<String>,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize, Default)]
pub struct BotStats {
    pub total_debt_covered_e8s: u64,
    #[serde(default, alias = "total_icusd_burned_e8s")]
    pub total_ckusdc_deposited_e6: u64,
    /// Swap proceeds retained by the bot after exact debt-plus-fee payments.
    /// This is observable accounting only; retained ckUSDC is not reused as
    /// proceeds for a later claim or swept automatically.
    #[serde(default)]
    pub total_ckusdc_surplus_held_e6: u64,
    /// Gross ICP seized/claimed (C), retained as historical aggregate semantics;
    /// this is not the net amount credited to the bot after outbound fees.
    pub total_collateral_received_e8s: u64,
    pub total_collateral_to_treasury_e8s: u64,
    pub events_count: u64,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct LiquidatableVaultInfo {
    pub vault_id: u64,
    pub collateral_type: Principal,
    pub debt_amount: u64,
    pub collateral_amount: u64,
    pub recommended_liquidation_amount: u64,
    pub collateral_price_e8s: u64,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct BotAdminEvent {
    pub timestamp: u64,
    pub caller: String,
    pub action: BotAdminAction,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum BotPaymentStatus {
    Prepared,
    Ambiguous,
    NoEffect,
    ReceiptObserved,
    Confirmed,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct BotPaymentJournal {
    /// Local history identity for reconstructing the treasury phase after an
    /// upgrade between backend confirmation and treasury-intent persistence.
    #[serde(default)]
    pub record_id: Option<u64>,
    pub vault_id: u64,
    pub backend_principal: Principal,
    pub ledger_principal: Principal,
    pub claim_generation: u64,
    pub debt_covered_e8s: u64,
    /// Gross seized ICP (C), retained for compatibility with historical records.
    pub collateral_amount_e8s: u64,
    /// Net ICP credited to the bot after the backend-paid outbound fee.
    /// Missing on legacy journals.
    #[serde(default)]
    pub collateral_received_amount_e8s: Option<u64>,
    pub collateral_price_e8s: u64,
    pub icp_swapped_e8s: u64,
    /// Verified native-ICP swap input ledger fee. Legacy and ordinary
    /// journals default to zero; the vault-158 evidence path records the
    /// separate debit explicitly for residual treasury accounting.
    #[serde(default)]
    pub swap_input_fee_e8s: u64,
    pub ckusdc_received_e6: u64,
    /// Measured claim proceeds left in the bot after the exact payment tuple.
    #[serde(default)]
    pub held_surplus_e6: u64,
    /// Gross amount reserved from this claim's swap proceeds.
    pub gross_amount_e6: u64,
    /// Exact ICRC-1 `amount` and explicit fee in the persisted transfer tuple.
    pub amount_e6: u64,
    pub fee_e6: u64,
    /// Exact ledger dedup tuple, persisted before dispatch.
    pub created_at_time: u64,
    pub memo: Vec<u8>,
    pub status: BotPaymentStatus,
    pub receipt: Option<crate::swap::TransferReceipt>,
    /// Receipt is durable but below the claim's minimum net payment. The
    /// journal is held until an administrator explicitly authorizes an exact
    /// residual transfer and the backend accepts both ledger proofs.
    #[serde(default)]
    pub shortfall_receipt_observed: bool,
    /// A single exact residual payment intent, created only after an
    /// administrator explicitly allocates funds from the bot account. The
    /// original receipt above remains unchanged for cumulative proof.
    #[serde(default)]
    pub shortfall_topup: Option<BotPaymentTopUpJournal>,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotPaymentTopUpJournal {
    pub backend_principal: Principal,
    pub ledger_principal: Principal,
    pub amount_e6: u64,
    pub fee_e6: u64,
    pub created_at_time: u64,
    pub memo: Vec<u8>,
    /// Exact amount the administrator authorized from the mixed bot account
    /// for this residual payment, including its ledger fee.
    pub funding_allocation_e6: u64,
    pub status: BotPaymentStatus,
    pub receipt: Option<crate::swap::TransferReceipt>,
}

/// Durable identity for a claim shortfall where the bot's source path stopped
/// before constructing or dispatching any ckUSDC payment tuple. This lets an
/// administrator authorize one exact full-debt payment without inventing an
/// original receipt.
#[derive(CandidType, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotNoDispatchPaymentRecovery {
    pub record_id: u64,
    pub vault_id: u64,
    pub claim_generation: u64,
    pub backend_principal: Principal,
    pub ledger_principal: Principal,
    pub debt_covered_e8s: u64,
    pub collateral_amount_e8s: u64,
    pub collateral_received_amount_e8s: u64,
    pub collateral_price_e8s: u64,
    pub icp_swapped_e8s: u64,
    pub ckusdc_received_e6: u64,
    pub memo: Vec<u8>,
}

/// Durable, one-time receipt-consumption tombstone for the narrowly pinned
/// vault-158 recovery. It remains after the ordinary pending payment journal
/// is consumed so the same swap receipts cannot be reallocated later.
#[derive(CandidType, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Vault158RecoveryEvidence {
    pub record_id: u64,
    pub vault_id: u64,
    pub claim_generation: u64,
    pub backend_principal: Principal,
    pub pool_principal: Principal,
    pub icp_ledger_principal: Principal,
    pub ckusdc_ledger_principal: Principal,
    pub collateral_amount_e8s: u64,
    pub collateral_received_e8s: u64,
    pub debt_covered_e8s: u64,
    pub swap_input_amount_e8s: u64,
    pub swap_input_fee_e8s: u64,
    pub swap_output_amount_e6: u64,
    pub swap_input_receipt: crate::swap::TransferReceipt,
    pub swap_output_receipt: crate::swap::TransferReceipt,
    pub pre_swap_ckusdc_balance_e6: u64,
    pub held_surplus_e6: u64,
    pub payment_gross_e6: u64,
    pub payment_amount_e6: u64,
    pub payment_fee_e6: u64,
    pub payment_created_at_time: Option<u64>,
    pub payment_memo: Vec<u8>,
    pub payment_receipt: Option<crate::swap::TransferReceipt>,
    pub status: Vault158RecoveryStatus,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Vault158RecoveryStatus {
    EvidencePrepared,
    PaymentPrepared,
    PaymentConfirmed,
    TreasurySettled,
}

/// Durable ICP treasury transfer for one confirmed liquidation claim.
/// The identity fields are fixed before dispatch and survive reply loss.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BotTreasuryJournal {
    pub record_id: u64,
    pub vault_id: u64,
    pub claim_generation: u64,
    pub ledger_principal: Principal,
    pub sender_principal: Principal,
    pub treasury_principal: Principal,
    /// Gross ICP debit reserved for the bonus, including the ledger fee.
    pub gross_amount_e8s: u64,
    /// Exact ICRC-1 amount credited to the treasury.
    pub amount_e8s: u64,
    pub fee_e8s: u64,
    pub memo: Vec<u8>,
    pub created_at_time: u64,
    pub status: BotTreasuryStatus,
    pub receipt: Option<crate::swap::TransferReceipt>,
    /// Generation zero is the original TB1 tuple. Every operator-authorized
    /// reissue increments this value and uses a distinct TB2 memo.
    #[serde(default)]
    pub attempt_generation: u32,
    /// Immutable prior tuples retained so an upgrade cannot erase the reason
    /// a new transfer identity was authorized.
    #[serde(default)]
    pub prior_attempts: Vec<BotTreasuryAttemptArchive>,
    /// Set with the Paid transition so a restart cannot add the metric twice.
    pub paid_total_applied: bool,
    pub record: crate::history::LiquidationRecordV1,
}

/// An expired treasury tuple superseded by an exact operator acknowledgement.
/// This is evidence of an administrative decision, not a ledger-certified
/// non-inclusion proof. The operator must independently inspect the ledger.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotTreasuryAttemptArchive {
    pub attempt_generation: u32,
    pub ledger_principal: Principal,
    pub sender_principal: Principal,
    pub treasury_principal: Principal,
    pub gross_amount_e8s: u64,
    pub amount_e8s: u64,
    pub fee_e8s: u64,
    pub memo: Vec<u8>,
    pub created_at_time: u64,
    pub status: BotTreasuryStatus,
    pub receipt: Option<crate::swap::TransferReceipt>,
    pub checked_through_block: u64,
    pub absence_evidence_digest: Vec<u8>,
    pub authorized_by: Principal,
    pub authorized_at_time: u64,
}

/// Exact, tuple-bound operator acknowledgement used to renew an expired
/// treasury obligation. The digest identifies the operator's external ledger
/// evidence without placing potentially sensitive evidence in public Candid.
#[derive(CandidType, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotTreasuryReissueRequest {
    pub record_id: u64,
    pub vault_id: u64,
    pub claim_generation: u64,
    pub expected_attempt_generation: u32,
    pub ledger_principal: Principal,
    pub sender_principal: Principal,
    pub treasury_principal: Principal,
    pub gross_amount_e8s: u64,
    pub amount_e8s: u64,
    pub fee_e8s: u64,
    pub memo: Vec<u8>,
    pub created_at_time: u64,
    pub checked_through_block: u64,
    pub absence_evidence_digest: Vec<u8>,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum BotTreasuryStatus {
    NeedsPreparation,
    Prepared,
    Ambiguous,
    NoEffect,
    ReceiptObserved,
    Paid,
}

/// Bounded admin projection of the immutable treasury transfer tuple. The
/// mutable liquidation record and accounting flag stay behind the canister.
#[derive(CandidType, Clone, Debug, PartialEq, Eq)]
pub struct BotTreasuryIntentView {
    pub record_id: u64,
    pub vault_id: u64,
    pub claim_generation: u64,
    pub ledger_principal: Principal,
    pub sender_principal: Principal,
    pub treasury_principal: Principal,
    pub gross_amount_e8s: u64,
    pub amount_e8s: u64,
    pub fee_e8s: u64,
    pub memo: Vec<u8>,
    pub created_at_time: u64,
    pub status: BotTreasuryStatus,
    pub receipt: Option<crate::swap::TransferReceipt>,
    pub attempt_generation: u32,
    pub prior_attempt_count: u32,
}

impl From<&BotTreasuryJournal> for BotTreasuryIntentView {
    fn from(journal: &BotTreasuryJournal) -> Self {
        Self {
            record_id: journal.record_id,
            vault_id: journal.vault_id,
            claim_generation: journal.claim_generation,
            ledger_principal: journal.ledger_principal,
            sender_principal: journal.sender_principal,
            treasury_principal: journal.treasury_principal,
            gross_amount_e8s: journal.gross_amount_e8s,
            amount_e8s: journal.amount_e8s,
            fee_e8s: journal.fee_e8s,
            memo: journal.memo.clone(),
            created_at_time: journal.created_at_time,
            status: journal.status.clone(),
            receipt: journal.receipt.clone(),
            attempt_generation: journal.attempt_generation,
            prior_attempt_count: u32::try_from(journal.prior_attempts.len()).unwrap_or(u32::MAX),
        }
    }
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct BotClaimJournal {
    pub vault_id: u64,
    pub claim_generation: u64,
    pub debt_covered_e8s: u64,
    /// Gross ICP claim amount C. Kept separate from the net amount received
    /// after the backend-paid outbound ledger fee.
    pub collateral_amount_e8s: u64,
    /// Net ICP credited to the bot by the backend claim transfer.
    /// Missing on legacy journals, which must remain operator-held.
    #[serde(default)]
    pub collateral_received_amount_e8s: Option<u64>,
    /// Exact outbound fee paid by the backend on the claim transfer.
    /// Missing on legacy journals, which must remain operator-held.
    #[serde(default)]
    pub collateral_outbound_fee_e8s: Option<u64>,
    pub collateral_price_e8s: u64,
    pub payment_memo: Vec<u8>,
    pub collateral_return_memo: Vec<u8>,
    /// Exact return tuples rejected with a typed first-dispatch BadFee. These
    /// are proven no-effect attempts retained so fee refresh never erases an
    /// earlier dedup identity. Bounded by the automatic refresh limit.
    #[serde(default)]
    pub failed_return_attempts: Vec<BotReturnTransferJournal>,
    /// Exact return transfer intent, persisted before dispatch. An ambiguous
    /// reply can therefore be retried with the same ICRC dedup tuple.
    #[serde(default)]
    pub collateral_return: Option<BotReturnTransferJournal>,
    /// Exact ICPSwap call parameters persisted before every dispatch. Old
    /// journals without intents remain operator-held and are never swapped
    /// again. Entries are retained across initial and bounded top-up swaps.
    #[serde(default)]
    pub swap_intents: Vec<BotSwapIntent>,
    /// Persisted before any swap call. An entry on upgrade is operator-held;
    /// the swap itself cannot be blindly replayed.
    pub status: BotClaimJournalStatus,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotSwapIntent {
    pub pool_principal: Principal,
    pub input_ledger_principal: Principal,
    pub output_ledger_principal: Principal,
    pub amount_in_e8s: u64,
    pub amount_out_minimum_e6: u64,
    pub zero_for_one: bool,
    pub input_fee_e8s: u64,
    pub output_fee_e6: u64,
    pub attempt_ordinal: u32,
    pub created_at_time: u64,
    pub pre_swap_ckusdc_balance_e6: u64,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub struct BotReturnTransferJournal {
    pub ledger_principal: Principal,
    pub backend_principal: Principal,
    pub amount_e8s: u64,
    /// Fee recorded for this return. New intents query and pay this exact fee;
    /// legacy intents preserve the old cached sizing fee while replaying their
    /// original `fee: None` wire argument.
    pub fee_e8s: u64,
    /// Exact `TransferArg.fee` value. Missing on old snapshots means the
    /// original request used `fee: None`; replay must preserve that identity.
    #[serde(default)]
    pub transfer_fee_e8s: Option<u64>,
    pub memo: Vec<u8>,
    pub created_at_time: u64,
    pub receipt: Option<crate::swap::TransferReceipt>,
    pub status: BotReturnTransferStatus,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum BotReturnTransferStatus {
    Prepared,
    Ambiguous,
    NoEffect,
    ReceiptObserved,
    FeeMismatchAmbiguous,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum BotClaimJournalStatus {
    SwapMayHaveStarted,
    /// A new return is authorized but no transfer tuple exists yet. Querying
    /// the fee and preparing the tuple is safe because no transfer was sent,
    /// or the prior tuple received a typed first-dispatch BadFee.
    ReturnFeeQueryPending,
    /// The bounded automatic fee refresh attempts were exhausted after
    /// definitive first-dispatch BadFee responses. Operator reconciliation is
    /// required before another tuple can be created.
    ReturnFeeRefreshExhausted,
    ReturnPending,
    PaymentShortfall,
}

#[derive(CandidType, Clone, Debug, Serialize, Deserialize)]
pub enum BotAdminAction {
    ConfigUpdated,
    VaultsNotified { count: u64 },
}

#[derive(Serialize, Deserialize, Default)]
pub struct BotState {
    /// Durable pool-debit fence; old snapshots default to no recovery. Never reset by generic admin paths.
    #[serde(default)]
    pub vault175_pool_fence: Option<crate::vault175_pool_fence::Vault175PoolFence>,
    /// Explicitly funded operator reserve. Absent legacy snapshots are inert.
    #[serde(default)]
    pub operator_reserve: Option<crate::reserve::OperatorReserve>,
    pub config: Option<BotConfig>,
    pub stats: BotStats,
    pub liquidation_events: Vec<BotLiquidationEvent>,
    pub pending_vaults: Vec<LiquidatableVaultInfo>,
    #[serde(default)]
    pub admin_events: Vec<BotAdminEvent>,
    #[serde(default)]
    pub migrated_to_stable_structures: bool,
    /// Per-vault claim-attempt counter. Incremented on each `ClaimFailed`
    /// returned by `bot_claim_liquidation`, cleared on success or after the
    /// retry ceiling is hit. Lives in heap state only (not persisted across
    /// upgrades), because the cascade re-notifies surviving liquidatable
    /// vaults on its next tick anyway.
    #[serde(default)]
    pub claim_retry_counts: BTreeMap<u64, u8>,
    /// Payment intents survive upgrades so reply-loss retries reuse the exact
    /// ckUSDC created_at_time + memo tuple and reconcile by returned block.
    #[serde(default)]
    pub pending_payments: BTreeMap<u64, BotPaymentJournal>,
    #[serde(default)]
    pub pending_claims: BTreeMap<u64, BotClaimJournal>,
    /// Generation-bound evidence that a held short claim has no payment
    /// journal or dispatched tuple. Old states decode to an empty map.
    #[serde(default)]
    pub no_dispatch_payment_recoveries: BTreeMap<u64, BotNoDispatchPaymentRecovery>,
    /// ICP treasury bonus transfers keyed by durable liquidation history ID.
    /// Missing on older snapshots; those snapshots decode with no new work.
    #[serde(default)]
    pub pending_treasury: BTreeMap<u64, BotTreasuryJournal>,
    /// Exact receipt evidence and payment tuple retained permanently for the
    /// bounded vault-158 recovery, including after pending journal cleanup.
    #[serde(default)]
    pub vault158_recovery: Option<Vault158RecoveryEvidence>,
    /// Last treasury obligation selected for worker service; round-robin avoids
    /// one repeatedly failing transfer starving later confirmed obligations.
    #[serde(default)]
    pub treasury_resume_cursor: Option<u64>,
    /// Durable admission/worker pause for mixed-version rollout.
    #[serde(default)]
    pub processing_paused: bool,
}

thread_local! {
    static STATE: RefCell<Option<BotState>> = RefCell::default();
}

pub fn mutate_state<F, R>(f: F) -> R
where
    F: FnOnce(&mut BotState) -> R,
{
    STATE.with(|s| f(s.borrow_mut().as_mut().expect("State not initialized")))
}

pub fn read_state<F, R>(f: F) -> R
where
    F: FnOnce(&BotState) -> R,
{
    STATE.with(|s| f(s.borrow().as_ref().expect("State not initialized")))
}

pub fn init_state(state: BotState) {
    STATE.with(|s| *s.borrow_mut() = Some(state));
}

/// Keep the timer worker inert after an upgrade until an operator explicitly
/// resumes it. This applies to both legacy snapshots without the pause field
/// and snapshots that persisted an earlier `false` value.
pub fn pause_after_upgrade(state: &mut BotState) {
    state.processing_paused = true;
}

/// Trap wrapper: real `ic_cdk::trap` on-canister, plain panic off-canister so
/// unit tests can exercise trap paths via `std::panic::catch_unwind` (the ic0
/// host stub panics with a generic message that would swallow ours).
fn trap(msg: &str) -> ! {
    #[cfg(target_arch = "wasm32")]
    ic_cdk::trap(msg);
    #[cfg(not(target_arch = "wasm32"))]
    panic!("{}", msg);
}

/// Which save path `pre_upgrade` must take.
#[derive(Debug, PartialEq, Eq)]
pub enum PreUpgradeSavePath {
    Config,
    LegacyRaw,
}

/// UPG-001 fence: the legacy raw-offset-0 save is only legal before the first
/// MemoryManager migration. Once the MGR layout exists at offset 0, a raw
/// write there clobbers the header and corrupts every virtual region (config,
/// history, next-id), so the config path wins even if the in-heap migration
/// flag was somehow lost.
pub fn pre_upgrade_save_path(
    migrated: bool,
    memory_manager_layout_exists: bool,
) -> PreUpgradeSavePath {
    if migrated || memory_manager_layout_exists {
        PreUpgradeSavePath::Config
    } else {
        PreUpgradeSavePath::LegacyRaw
    }
}

// ---- Legacy stable memory (raw offset 0, used only for first migration) ----

pub fn save_to_stable_memory() {
    // UPG-001 fence (defense in depth behind pre_upgrade_save_path): never
    // raw-write offset 0 once the MemoryManager layout exists. Trapping here
    // aborts the upgrade with the old wasm and stable memory intact.
    if memory::memory_manager_layout_exists() {
        trap(
            "liquidation_bot UPG-001: legacy raw-offset-0 save blocked, MemoryManager \
             layout already exists; config must be saved via save_config_to_stable",
        );
    }
    STATE.with(|s| {
        let state = s.borrow();
        let state = state.as_ref().expect("State not initialized");
        let bytes = serde_json::to_vec(state).expect("Failed to serialize state");
        let len = bytes.len() as u64;
        let pages_needed = (len + 8 + 65535) / 65536;
        let current_pages = ic_cdk::api::stable::stable64_size();
        if pages_needed > current_pages {
            ic_cdk::api::stable::stable64_grow(pages_needed - current_pages)
                .expect("Failed to grow stable memory");
        }
        ic_cdk::api::stable::stable64_write(0, &len.to_le_bytes());
        ic_cdk::api::stable::stable64_write(8, &bytes);
    });
}

pub fn load_from_stable_memory() {
    let size = ic_cdk::api::stable::stable64_size();
    if size == 0 {
        init_state(BotState::default());
        return;
    }
    let mut len_bytes = [0u8; 8];
    ic_cdk::api::stable::stable64_read(0, &mut len_bytes);
    let len = u64::from_le_bytes(len_bytes) as usize;
    if len == 0 {
        init_state(BotState::default());
        return;
    }
    let mut bytes = vec![0u8; len];
    ic_cdk::api::stable::stable64_read(8, &mut bytes);
    let state: BotState = serde_json::from_slice(&bytes).expect("Failed to deserialize state");
    init_state(state);
}

// ---- New stable memory (MemoryManager virtual region MEM_ID_CONFIG) ----

pub fn save_config_to_stable() {
    STATE.with(|s| {
        let state = s.borrow();
        let state = state.as_ref().expect("State not initialized");
        let bytes = serde_json::to_vec(state).expect("Failed to serialize state");
        let len = bytes.len() as u64;

        let mut mem = memory::get_memory(memory::MEM_ID_CONFIG);
        let mut writer = Writer::new(&mut mem, 0);
        writer
            .write(&len.to_le_bytes())
            .expect("Failed to write config length");
        writer
            .write(&bytes)
            .expect("Failed to write config bytes");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_config_view_is_none_when_unconfigured() {
        assert_eq!(BotRecoveryConfigView::from_config(None), None);
    }

    #[test]
    fn recovery_config_view_reports_configured_values_verbatim() {
        let p = |n: u8| Principal::from_slice(&[n; 29]);
        let cfg = BotConfig {
            backend_principal: p(1),
            treasury_principal: p(2),
            admin: p(3),
            max_slippage_bps: 100,
            icp_ledger: p(4),
            ckusdc_ledger: p(5),
            icpswap_pool: p(6),
            icpswap_zero_for_one: None,
            icp_fee_e8s: Some(10_000),
            ckusdc_fee_e6: None,
            three_pool_principal: None,
            kong_swap_principal: None,
            ckusdt_ledger: None,
            icusd_ledger: None,
        };
        let view = BotRecoveryConfigView::from_config(Some(&cfg)).unwrap();
        assert_eq!(view.treasury_principal, p(2));
        assert_eq!(view.backend_principal, p(1));
        assert_eq!(view.icp_ledger, p(4));
        assert_eq!(view.ckusdc_ledger, p(5));
        assert_eq!(view.icp_fee_e8s, Some(10_000));
        assert_eq!(view.ckusdc_fee_e6, None);
    }

    /// Regression fence: a `BotState` JSON blob written by the pre-Apr-9 wasm
    /// (no `icpswap_pool` field, with the legacy `kong_swap_principal` /
    /// `three_pool_principal` / `ckusdt_ledger` / `icusd_ledger` fields, no
    /// `migrated_to_stable_structures`) MUST deserialize cleanly into the
    /// current `BotState`. Without `#[serde(default = "default_icpswap_pool")]`
    /// on `BotConfig.icpswap_pool`, the deserialization fails, the post
    /// upgrade legacy-rescue returns `None`, and the entire upgrade traps.
    #[test]
    fn legacy_pre_icpswap_state_deserializes() {
        let legacy_blob = serde_json::json!({
            "config": {
                "backend_principal": "tfesu-vyaaa-aaaap-qrd7a-cai",
                "three_pool_principal": "fohh4-yyaaa-aaaap-qtkpa-cai",
                "kong_swap_principal": "2ipq2-uqaaa-aaaar-qailq-cai",
                "treasury_principal": "tlg74-oiaaa-aaaap-qrd6a-cai",
                "admin": "fd7h3-mgmok-dmojz-awmxl-k7eqn-37mcv-jjkxp-parnt-ehngl-l2z3m-kae",
                "max_slippage_bps": 200,
                "icp_ledger": "ryjl3-tyaaa-aaaaa-aaaba-cai",
                "ckusdc_ledger": "xevnm-gaaaa-aaaar-qafnq-cai",
                "ckusdt_ledger": "cngnf-vqaaa-aaaar-qag4q-cai",
                "icusd_ledger": "t6bor-paaaa-aaaap-qrd5q-cai"
            },
            "stats": {
                "total_debt_covered_e8s": 0,
                "total_icusd_burned_e8s": 0,
                "total_collateral_received_e8s": 0,
                "total_collateral_to_treasury_e8s": 0,
                "events_count": 99
            },
            "liquidation_events": [],
            "pending_vaults": [],
            "admin_events": []
        });

        let bytes = serde_json::to_vec(&legacy_blob).expect("encode legacy blob");
        let state: BotState =
            serde_json::from_slice(&bytes).expect("legacy state must deserialize cleanly");

        let config = state.config.expect("config preserved");
        assert_eq!(
            config.icpswap_pool,
            Principal::anonymous(),
            "icpswap_pool must default to the anonymous-principal sentinel"
        );
        assert_eq!(
            config.three_pool_principal,
            Some(Principal::from_text("fohh4-yyaaa-aaaap-qtkpa-cai").unwrap()),
            "legacy three_pool_principal must round-trip via Option"
        );
        assert_eq!(state.stats.events_count, 99, "stats preserved");
        assert!(state.pending_payments.is_empty());
        assert!(state.pending_claims.is_empty());
        assert!(state.no_dispatch_payment_recoveries.is_empty());
        assert!(state.pending_treasury.is_empty(), "new treasury journal defaults empty on legacy snapshots");
        assert_eq!(state.treasury_resume_cursor, None, "new fairness cursor defaults empty on legacy snapshots");
        assert!(
            !state.migrated_to_stable_structures,
            "legacy blob has no migration marker, must default to false so post_upgrade runs the StableBTreeMap migration"
        );
    }

    #[test]
    fn treasury_intent_round_trips_in_stable_state() {
        let mut state = BotState::default();
        state.pending_treasury.insert(19, BotTreasuryJournal {
            record_id: 19, vault_id: 8, claim_generation: 42,
            ledger_principal: Principal::management_canister(),
            sender_principal: Principal::management_canister(),
            treasury_principal: Principal::anonymous(),
            gross_amount_e8s: 25_000, amount_e8s: 15_000, fee_e8s: 10_000,
            memo: b"RUMI:TB1:record-and-claim".to_vec(), created_at_time: 123,
            status: BotTreasuryStatus::Ambiguous, receipt: None,
            attempt_generation: 1,
            prior_attempts: vec![BotTreasuryAttemptArchive {
                attempt_generation: 0,
                ledger_principal: Principal::management_canister(),
                sender_principal: Principal::management_canister(),
                treasury_principal: Principal::anonymous(),
                gross_amount_e8s: 25_000,
                amount_e8s: 15_000,
                fee_e8s: 10_000,
                memo: b"RUMI:TB1:prior".to_vec(),
                created_at_time: 100,
                status: BotTreasuryStatus::Ambiguous,
                receipt: None,
                checked_through_block: 1000,
                absence_evidence_digest: vec![7; 32],
                authorized_by: Principal::from_slice(&[9]),
                authorized_at_time: 122,
            }],
            paid_total_applied: false,
            record: crate::history::LiquidationRecordV1 {
                id: 19, vault_id: 8, timestamp: 100,
                status: crate::history::LiquidationStatus::TransferFailed,
                collateral_claimed_e8s: 30_000, debt_to_cover_e8s: 10,
                icp_swapped_e8s: 4_000, ckusdc_received_e6: 50,
                ckusdc_transferred_e6: 50, icp_to_treasury_e8s: 0,
                oracle_price_e8s: 1, effective_price_e8s: 1, slippage_bps: 0,
                error_message: Some("ambiguous".into()), confirm_retry_count: 1,
            },
        });
        let bytes = serde_json::to_vec(&state).unwrap();
        let decoded: BotState = serde_json::from_slice(&bytes).unwrap();
        let journal = decoded.pending_treasury.get(&19).unwrap();
        assert_eq!(journal.claim_generation, 42);
        assert_eq!(journal.created_at_time, 123);
        assert_eq!(journal.amount_e8s + journal.fee_e8s, journal.gross_amount_e8s);
        assert_eq!(journal.status, BotTreasuryStatus::Ambiguous);
        assert!(!journal.paid_total_applied);
        assert_eq!(journal.attempt_generation, 1);
        assert_eq!(journal.prior_attempts.len(), 1);
        assert_eq!(journal.prior_attempts[0].absence_evidence_digest, vec![7; 32]);

        // A predecessor snapshot has neither field. Upgrade decode must keep
        // the original tuple active as generation zero with no invented
        // authorization history.
        let mut predecessor = serde_json::to_value(&state).unwrap();
        let predecessor_journal = predecessor
            .get_mut("pending_treasury")
            .and_then(|entries| entries.get_mut("19"))
            .and_then(serde_json::Value::as_object_mut)
            .expect("serialized predecessor treasury journal");
        predecessor_journal.remove("attempt_generation");
        predecessor_journal.remove("prior_attempts");
        let restored: BotState = serde_json::from_value(predecessor).unwrap();
        let restored_journal = restored.pending_treasury.get(&19).unwrap();
        assert_eq!(restored_journal.attempt_generation, 0);
        assert!(restored_journal.prior_attempts.is_empty());
        assert_eq!(restored_journal.memo, b"RUMI:TB1:record-and-claim");
    }

    #[test]
    fn no_dispatch_identity_round_trips_and_is_generation_bound() {
        let mut state = BotState::default();
        let identity = BotNoDispatchPaymentRecovery {
            record_id: 229,
            vault_id: 202,
            claim_generation: 3,
            backend_principal: Principal::management_canister(),
            ledger_principal: Principal::anonymous(),
            debt_covered_e8s: 513_841_815,
            collateral_amount_e8s: 236_783_835,
            collateral_received_amount_e8s: 236_773_835,
            collateral_price_e8s: 100_000_000,
            icp_swapped_e8s: 226_020_933,
            ckusdc_received_e6: 5_000_000,
            memo: b"claim-202-3".to_vec(),
        };
        state.no_dispatch_payment_recoveries.insert(202, identity.clone());
        let bytes = serde_json::to_vec(&state).unwrap();
        let decoded: BotState = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded.no_dispatch_payment_recoveries.get(&202), Some(&identity));
        assert_eq!(decoded.no_dispatch_payment_recoveries[&202].claim_generation, 3);
    }

    #[test]
    fn upgrade_pause_handles_legacy_snapshot_without_pause_field() {
        let mut snapshot = serde_json::to_value(BotState::default()).unwrap();
        snapshot
            .as_object_mut()
            .unwrap()
            .remove("processing_paused");

        let mut restored: BotState = serde_json::from_value(snapshot).unwrap();
        assert!(
            !restored.processing_paused,
            "legacy decode uses the bool default"
        );

        pause_after_upgrade(&mut restored);

        assert!(restored.processing_paused);
        let persisted = serde_json::to_value(&restored).unwrap();
        let reloaded: BotState = serde_json::from_value(persisted).unwrap();
        assert!(reloaded.processing_paused);
    }

    #[test]
    fn upgrade_pause_overrides_previously_persisted_false() {
        let snapshot = serde_json::to_value(BotState::default()).unwrap();
        let mut restored: BotState = serde_json::from_value(snapshot).unwrap();
        assert!(!restored.processing_paused);

        pause_after_upgrade(&mut restored);

        assert!(restored.processing_paused);
        let persisted = serde_json::to_value(&restored).unwrap();
        let reloaded: BotState = serde_json::from_value(persisted).unwrap();
        assert!(reloaded.processing_paused);
    }

    fn test_config() -> BotConfig {
        BotConfig {
            backend_principal: Principal::from_text("tfesu-vyaaa-aaaap-qrd7a-cai").unwrap(),
            treasury_principal: Principal::from_text("tlg74-oiaaa-aaaap-qrd6a-cai").unwrap(),
            admin: Principal::anonymous(),
            max_slippage_bps: 200,
            icp_ledger: Principal::from_text("ryjl3-tyaaa-aaaaa-aaaba-cai").unwrap(),
            ckusdc_ledger: Principal::from_text("xevnm-gaaaa-aaaar-qafnq-cai").unwrap(),
            icpswap_pool: Principal::anonymous(),
            icpswap_zero_for_one: None,
            icp_fee_e8s: None,
            ckusdc_fee_e6: None,
            three_pool_principal: None,
            kong_swap_principal: None,
            ckusdt_ledger: None,
            icusd_ledger: None,
        }
    }

    #[test]
    fn durable_payment_tuple_survives_state_snapshot_roundtrip() {
        let vault_id = 73;
        let mut state = BotState::default();
        state.pending_payments.insert(vault_id, BotPaymentJournal {
            record_id: Some(1),
            vault_id,
            backend_principal: Principal::from_text("tfesu-vyaaa-aaaap-qrd7a-cai").unwrap(),
            ledger_principal: Principal::from_text("xevnm-gaaaa-aaaar-qafnq-cai").unwrap(),
            claim_generation: 42,
            debt_covered_e8s: 100_000_000,
            collateral_amount_e8s: 50_000_000,
            collateral_received_amount_e8s: Some(49_980_000),
            collateral_price_e8s: 200_000_000,
            icp_swapped_e8s: 40_000_000,
            swap_input_fee_e8s: 0,
            ckusdc_received_e6: 1_010_000,
            held_surplus_e6: 0,
            gross_amount_e6: 1_010_000,
            amount_e6: 1_000_000,
            fee_e6: 10_000,
            created_at_time: 1_700_000_000_000,
            memo: b"RUMI-BOT-PAYMENT-V1:73:42".to_vec(),
            status: BotPaymentStatus::ReceiptObserved,
            receipt: Some(crate::swap::TransferReceipt {
                block_index: 91,
                amount: 999_999,
                created_at_time: 1_700_000_000_000,
            }),
            shortfall_receipt_observed: true,
            shortfall_topup: Some(BotPaymentTopUpJournal {
                backend_principal: Principal::from_text("tfesu-vyaaa-aaaap-qrd7a-cai").unwrap(),
                ledger_principal: Principal::from_text("xevnm-gaaaa-aaaar-qafnq-cai").unwrap(),
                amount_e6: 1,
                fee_e6: 10_000,
                created_at_time: 1_700_000_000_001,
                memo: b"RUMI-BOT-PAYMENT-V1:73:42".to_vec(),
                funding_allocation_e6: 10_001,
                status: BotPaymentStatus::Ambiguous,
                receipt: None,
            }),
        });
        state.vault158_recovery = Some(Vault158RecoveryEvidence {
            record_id: 229,
            vault_id: 158,
            claim_generation: 1,
            backend_principal: Principal::from_text("tfesu-vyaaa-aaaap-qrd7a-cai").unwrap(),
            pool_principal: Principal::from_text("mohjv-bqaaa-aaaag-qjyia-cai").unwrap(),
            icp_ledger_principal: Principal::from_text("ryjl3-tyaaa-aaaaa-aaaba-cai").unwrap(),
            ckusdc_ledger_principal: Principal::from_text("xevnm-gaaaa-aaaar-qafnq-cai").unwrap(),
            collateral_amount_e8s: 236_783_835,
            collateral_received_e8s: 236_773_835,
            debt_covered_e8s: 513_841_815,
            swap_input_amount_e8s: 226_020_933,
            swap_input_fee_e8s: 10_000,
            swap_output_amount_e6: 5_545_309,
            swap_input_receipt: crate::swap::TransferReceipt {
                block_index: 39_835_236, amount: 226_020_933,
                created_at_time: 1_793_306_981_079_625_901,
            },
            swap_output_receipt: crate::swap::TransferReceipt {
                block_index: 806_697, amount: 5_545_309, created_at_time: 0,
            },
            pre_swap_ckusdc_balance_e6: 26_190_995,
            held_surplus_e6: 396_890,
            payment_gross_e6: 5_148_419,
            payment_amount_e6: 5_138_419,
            payment_fee_e6: 10_000,
            payment_created_at_time: Some(1_700_000_000_002),
            payment_memo: b"RUMI-BPAY-V2:\0\0\0\0\0\0\0\x9e\0\0\0\0\0\0\0\x01".to_vec(),
            payment_receipt: Some(crate::swap::TransferReceipt {
                block_index: 92, amount: 5_138_419, created_at_time: 1_700_000_000_002,
            }),
            status: Vault158RecoveryStatus::PaymentPrepared,
        });
        state.pending_claims.insert(vault_id, BotClaimJournal {
            vault_id,
            claim_generation: 42,
            debt_covered_e8s: 100_000_000,
            collateral_amount_e8s: 50_000_000,
            collateral_received_amount_e8s: Some(49_980_000),
            collateral_outbound_fee_e8s: Some(20_000),
            collateral_price_e8s: 200_000_000,
            payment_memo: b"RUMI-BOT-PAYMENT-V1:73:42".to_vec(),
            collateral_return_memo: b"RUMI-BOT-RETURN-V1:73:42".to_vec(),
            failed_return_attempts: Vec::new(),
            collateral_return: Some(BotReturnTransferJournal {
                ledger_principal: Principal::from_text("ryjl3-tyaaa-aaaaa-aaaba-cai").unwrap(),
                backend_principal: Principal::from_text("tfesu-vyaaa-aaaap-qrd7a-cai").unwrap(),
                amount_e8s: 49_990_000,
                fee_e8s: 10_000,
                transfer_fee_e8s: Some(10_000),
                memo: b"RUMI-BOT-RETURN-V1:73:42".to_vec(),
                created_at_time: 1_700_000_000_001,
                receipt: None,
                status: BotReturnTransferStatus::Ambiguous,
            }),
            swap_intents: vec![BotSwapIntent {
                pool_principal: Principal::from_text("rrkah-fqaaa-aaaaa-aaaaq-cai").unwrap(),
                input_ledger_principal: Principal::from_text("ryjl3-tyaaa-aaaaa-aaaba-cai").unwrap(),
                output_ledger_principal: Principal::from_text("xevnm-gaaaa-aaaar-qafnq-cai").unwrap(),
                amount_in_e8s: 2_000_000,
                amount_out_minimum_e6: 1,
                zero_for_one: true,
                input_fee_e8s: 10_000,
                output_fee_e6: 10_000,
                attempt_ordinal: 1,
                created_at_time: 1_700_000_000_000,
                pre_swap_ckusdc_balance_e6: 50,
            }],
            status: BotClaimJournalStatus::ReturnPending,
        });
        let bytes = serde_json::to_vec(&state).unwrap();
        let restored: BotState = serde_json::from_slice(&bytes).unwrap();
        let journal = restored.pending_payments.get(&vault_id).unwrap();
        assert_eq!(journal.created_at_time, 1_700_000_000_000);
        assert_eq!(journal.amount_e6, 1_000_000);
        assert_eq!(journal.fee_e6, 10_000);
        assert_eq!(journal.collateral_received_amount_e8s, Some(49_980_000));
        assert_eq!(journal.receipt.as_ref().unwrap().block_index, 91);
        assert!(journal.shortfall_receipt_observed);
        let topup = journal.shortfall_topup.as_ref().unwrap();
        assert_eq!(topup.amount_e6, 1);
        assert_eq!(topup.funding_allocation_e6, 10_001);
        assert_eq!(topup.status, BotPaymentStatus::Ambiguous);
        assert_eq!(
            restored.pending_claims[&vault_id].swap_intents[0].pre_swap_ckusdc_balance_e6,
            50
        );
        let return_journal = restored.pending_claims.get(&vault_id).unwrap()
            .collateral_return.as_ref().unwrap();
        assert_eq!(return_journal.created_at_time, 1_700_000_000_001);
        assert_eq!(return_journal.amount_e8s, 49_990_000);
        assert_eq!(return_journal.transfer_fee_e8s, Some(10_000));
        assert_eq!(return_journal.status, BotReturnTransferStatus::Ambiguous);
        assert_eq!(journal.memo, b"RUMI-BOT-PAYMENT-V1:73:42");
        assert_eq!(journal.status, BotPaymentStatus::ReceiptObserved);
        assert_eq!(restored.vault158_recovery, state.vault158_recovery,
            "verified swap receipts and executed tuple survive restart as a permanent tombstone");

        let mut legacy_snapshot = serde_json::to_value(&state).unwrap();
        legacy_snapshot["pending_payments"][vault_id.to_string()]
            .as_object_mut()
            .unwrap()
            .remove("shortfall_receipt_observed");
        legacy_snapshot["pending_payments"][vault_id.to_string()]
            .as_object_mut()
            .unwrap()
            .remove("shortfall_topup");
        legacy_snapshot["pending_payments"][vault_id.to_string()]
            .as_object_mut()
            .unwrap()
            .remove("collateral_received_amount_e8s");
        legacy_snapshot["pending_payments"][vault_id.to_string()]
            .as_object_mut()
            .unwrap()
            .remove("swap_input_fee_e8s");
        legacy_snapshot.as_object_mut().unwrap().remove("vault158_recovery");
        legacy_snapshot["pending_claims"][vault_id.to_string()]["collateral_return"]
            .as_object_mut()
            .unwrap()
            .remove("transfer_fee_e8s");
        legacy_snapshot["pending_claims"][vault_id.to_string()]
            .as_object_mut()
            .unwrap()
            .remove("collateral_received_amount_e8s");
        legacy_snapshot["pending_claims"][vault_id.to_string()]
            .as_object_mut()
            .unwrap()
            .remove("collateral_outbound_fee_e8s");
        legacy_snapshot["pending_claims"][vault_id.to_string()]
            .as_object_mut()
            .unwrap()
            .remove("failed_return_attempts");
        legacy_snapshot["pending_claims"][vault_id.to_string()]
            .as_object_mut()
            .unwrap()
            .remove("swap_intents");
        let legacy_restored: BotState = serde_json::from_value(legacy_snapshot).unwrap();
        assert!(!legacy_restored.pending_payments[&vault_id].shortfall_receipt_observed);
        assert!(legacy_restored.pending_payments[&vault_id].shortfall_topup.is_none());
        assert_eq!(
            legacy_restored.pending_claims[&vault_id]
                .collateral_return.as_ref().unwrap().transfer_fee_e8s,
            None,
            "legacy return intents must preserve their original fee: None wire argument"
        );
        let legacy_claim = &legacy_restored.pending_claims[&vault_id];
        assert_eq!(legacy_claim.collateral_received_amount_e8s, None);
        assert_eq!(legacy_claim.collateral_outbound_fee_e8s, None);
        assert!(legacy_claim.failed_return_attempts.is_empty());
        assert!(legacy_claim.swap_intents.is_empty());
        assert_eq!(
            legacy_restored.pending_payments[&vault_id].collateral_received_amount_e8s,
            None
        );
        assert_eq!(legacy_restored.pending_payments[&vault_id].swap_input_fee_e8s, 0);
        assert!(legacy_restored.vault158_recovery.is_none());

        let mut missing_gross = serde_json::to_value(&state).unwrap();
        missing_gross["pending_claims"][vault_id.to_string()]
            .as_object_mut()
            .unwrap()
            .remove("collateral_amount_e8s");
        assert!(
            serde_json::from_value::<BotState>(missing_gross).is_err(),
            "a claim without its gross collateral must fail closed rather than infer it from net fields"
        );
    }

    fn write_config_region(payload: &[u8]) {
        let mut mem = memory::get_memory(memory::MEM_ID_CONFIG);
        let mut writer = Writer::new(&mut mem, 0);
        writer
            .write(&(payload.len() as u64).to_le_bytes())
            .expect("write len");
        writer.write(payload).expect("write payload");
    }

    fn catch_panic_message<F: FnOnce() + std::panic::UnwindSafe>(f: F) -> Option<String> {
        std::panic::catch_unwind(f).err().map(|payload| {
            payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default()
        })
    }

    /// UPG-001(a): a genuine decode failure of the MEM_ID_CONFIG snapshot must
    /// trap (upgrade rolls back, old wasm + stable memory intact), NOT silently
    /// wipe heap state to `BotState::default()`.
    #[test]
    fn upg_001_decode_failure_traps_instead_of_wiping() {
        memory::init_memory_manager();
        write_config_region(b"definitely not json");

        let msg = catch_panic_message(load_config_from_stable)
            .expect("decode failure must trap, not silently wipe state to default");
        assert!(
            msg.contains("UPG-001") && msg.contains("failed to decode"),
            "trap message must name the finding and the cause, got: {}",
            msg
        );
        STATE.with(|s| {
            assert!(
                s.borrow().is_none(),
                "state must stay uninitialized after the trap (no default wipe)"
            )
        });
    }

    /// UPG-001(a): an implausible snapshot length is corruption, not "no
    /// data", and must also trap instead of wiping.
    #[test]
    fn upg_001_corrupt_length_traps_instead_of_wiping() {
        memory::init_memory_manager();
        let mut mem = memory::get_memory(memory::MEM_ID_CONFIG);
        let mut writer = Writer::new(&mut mem, 0);
        writer.write(&u64::MAX.to_le_bytes()).expect("write len");

        let msg = catch_panic_message(load_config_from_stable)
            .expect("corrupt length must trap, not silently wipe state to default");
        assert!(
            msg.contains("UPG-001") && msg.contains("implausible"),
            "trap message must name the finding, got: {}",
            msg
        );
        STATE.with(|s| assert!(s.borrow().is_none(), "state must stay uninitialized"));
    }

    /// Fresh install / genuinely empty MEM_ID_CONFIG must still default (no
    /// trap), and the default must keep the legacy raw-offset-0 save disarmed
    /// (UPG-001(b)): the MemoryManager layout exists by the time this runs.
    #[test]
    fn upg_001_no_data_defaults_with_migration_flag_set() {
        memory::init_memory_manager();
        load_config_from_stable();
        read_state(|s| {
            assert!(s.config.is_none(), "no data means default config");
            assert!(
                s.migrated_to_stable_structures,
                "no-data default must mark migrated so pre_upgrade never re-arms the legacy save"
            );
        });
    }

    /// Sanity: the happy path (valid snapshot written by save_config_to_stable)
    /// must keep round-tripping, so the new traps are not over-eager.
    #[test]
    fn upg_001_valid_snapshot_roundtrips() {
        memory::init_memory_manager();
        init_state(BotState {
            config: Some(test_config()),
            migrated_to_stable_structures: true,
            ..Default::default()
        });
        save_config_to_stable();
        STATE.with(|s| *s.borrow_mut() = None);

        load_config_from_stable();
        read_state(|s| {
            assert_eq!(
                s.config.as_ref().expect("config preserved").backend_principal,
                test_config().backend_principal
            );
            assert!(s.migrated_to_stable_structures);
        });
    }

    /// UPG-001(b) fence: once the MemoryManager layout exists, the legacy
    /// raw-offset-0 save must trap instead of clobbering the MGR header, even
    /// if heap state was somehow reset to default (migrated == false).
    #[test]
    fn upg_001_legacy_save_fence_blocks_raw_write_when_layout_exists() {
        memory::init_memory_manager();
        init_state(BotState::default()); // migrated_to_stable_structures == false

        let msg = catch_panic_message(save_to_stable_memory)
            .expect("legacy save must trap once the MemoryManager layout exists");
        assert!(
            msg.contains("UPG-001") && msg.contains("raw-offset-0 save blocked"),
            "fence trap must name the finding, got: {}",
            msg
        );
    }

    /// UPG-001(b): pre_upgrade path selection can only reach the legacy save
    /// when BOTH the migration flag is unset AND no MemoryManager layout
    /// exists at offset 0 (a pre-migration canister).
    #[test]
    fn upg_001_pre_upgrade_never_takes_legacy_path_once_layout_exists() {
        assert_eq!(pre_upgrade_save_path(true, true), PreUpgradeSavePath::Config);
        assert_eq!(pre_upgrade_save_path(true, false), PreUpgradeSavePath::Config);
        assert_eq!(pre_upgrade_save_path(false, true), PreUpgradeSavePath::Config);
        assert_eq!(
            pre_upgrade_save_path(false, false),
            PreUpgradeSavePath::LegacyRaw
        );
    }

    /// UPG-001(b): validate the magic constant against the real crate. A fresh
    /// MemoryManager must write a header our fence recognizes.
    #[test]
    fn upg_001_memory_manager_magic_matches_crate() {
        use ic_stable_structures::memory_manager::MemoryManager;
        use ic_stable_structures::{DefaultMemoryImpl, Memory};

        let raw = DefaultMemoryImpl::default();
        let _mm = MemoryManager::init(raw.clone());
        assert!(raw.size() > 0, "MemoryManager::init must write its header");
        let mut first = [0u8; 3];
        raw.read(0, &mut first);
        assert!(
            memory::is_memory_manager_header(&first),
            "fence must recognize the header MemoryManager actually writes"
        );
        assert!(!memory::is_memory_manager_header(&[0u8; 3]));
        assert!(!memory::is_memory_manager_header(b"MG"));
        assert!(!memory::is_memory_manager_header(b""));
    }
}

/// Default state for the genuine no-data branches of `load_config_from_stable`.
/// `migrated_to_stable_structures` starts true (not the derived false) because
/// this only runs after `init_memory_manager`, so the MemoryManager layout
/// exists and a later legacy raw-offset-0 save would corrupt it (UPG-001).
fn fresh_migrated_state() -> BotState {
    BotState {
        migrated_to_stable_structures: true,
        ..Default::default()
    }
}

pub fn load_config_from_stable() {
    let mem = memory::get_memory(memory::MEM_ID_CONFIG);

    // MemoryManager allocates virtual addresses lazily: on the first upgrade
    // after migration, MEM_ID_CONFIG has zero physical pages until a prior
    // pre_upgrade has called `save_config_to_stable`. Reading at offset 0
    // would panic with "out of bounds" and trap the entire upgrade. Bail out
    // to a default state in that case (post_upgrade's other branches handle
    // legacy rescue, so this is reached only when there genuinely is no data).
    if ic_stable_structures::Memory::size(&mem) == 0 {
        init_state(fresh_migrated_state());
        return;
    }

    let mut len_bytes = [0u8; 8];
    ic_stable_structures::Memory::read(&mem, 0, &mut len_bytes);
    let len = u64::from_le_bytes(len_bytes) as usize;

    // A zero length is treated as "no data" (region grown but never written).
    if len == 0 {
        init_state(fresh_migrated_state());
        return;
    }

    // save_config_to_stable always writes the real snapshot length first, so
    // an implausible length means the region is corrupt, not empty. UPG-001:
    // trap (upgrade rolls back, old wasm + state stay intact) instead of
    // silently wiping to default.
    if len > 10_000_000 {
        trap(&format!(
            "liquidation_bot UPG-001: implausible config snapshot length {} in MEM_ID_CONFIG; \
             refusing to wipe state, aborting upgrade",
            len
        ));
    }

    let mut bytes = vec![0u8; len];
    ic_stable_structures::Memory::read(&mem, 8, &mut bytes);
    match serde_json::from_slice::<BotState>(&bytes) {
        Ok(state) => init_state(state),
        Err(e) => {
            ic_canister_log::log!(
                crate::INFO,
                "CRITICAL UPG-001: config snapshot decode failed (len={} bytes): {}. \
                 Trapping to preserve on-chain state rather than wiping to default.",
                bytes.len(),
                e
            );
            trap(&format!(
                "liquidation_bot UPG-001: config snapshot in MEM_ID_CONFIG failed to decode ({}); \
                 trapping to preserve state (old wasm + stable memory stay intact) instead of \
                 wiping to default",
                e
            ));
        }
    }
}
