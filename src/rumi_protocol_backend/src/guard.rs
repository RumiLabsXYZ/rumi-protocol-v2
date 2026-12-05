use crate::state::{mutate_state, read_state, PushSweepRequest};
use candid::Principal;
use std::marker::PhantomData;
use ic_cdk::api::time;
use ic_canister_log::log;

const MAX_CONCURRENT: usize = 100;
const SYSTEM_RESERVED_SLOTS: usize = 1;

// Add a timeout duration for guards
const GUARD_TIMEOUT_NANOS: u64 = 5 * 60 * 1_000_000_000; // 5 minutes in nanoseconds

// Track operation state
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub enum OperationState {
    #[default]
    InProgress,
    Completed,
    Failed,
}

/// Guards a block from executing twice when called by the same user and from being
/// executed [MAX_CONCURRENT] or more times in parallel.
#[must_use]
pub struct GuardPrincipal {
    principal: Principal,
    _created_at: u64,
    _operation_name: String,
    _marker: PhantomData<GuardPrincipal>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum GuardError {
    AlreadyProcessing,
    TooManyConcurrentRequests,
    StaleOperation,
}

impl GuardPrincipal {
    /// Attempts to create a new guard for the current block. Fails if there is
    /// already a pending request for the specified principal or if there
    /// are at least [MAX_CONCURRENT] pending requests.
    pub fn new(principal: Principal, operation_name: &str) -> Result<Self, GuardError> {
        Self::new_with_capacity_class(principal, operation_name, false)
    }

    /// Admit one authenticated protocol-system operation even when ordinary
    /// callers occupy all user slots. Callers must authenticate the principal
    /// against protocol configuration before selecting this constructor.
    pub(crate) fn new_system(
        principal: Principal,
        operation_name: &str,
    ) -> Result<Self, GuardError> {
        Self::new_with_capacity_class(principal, operation_name, true)
    }

    fn new_with_capacity_class(
        principal: Principal,
        operation_name: &str,
        system_caller: bool,
    ) -> Result<Self, GuardError> {
        mutate_state(|s| {
            let current_time = time();

            // Clean up stale guards before processing new request
            let mut stale_principals = Vec::new();
            for guard_principal in s.principal_guards.iter() {
                if let Some(timestamp) = s.principal_guard_timestamps.get(guard_principal) {
                    if current_time.saturating_sub(*timestamp) > GUARD_TIMEOUT_NANOS {
                        if let Some(op_name) = s.operation_names.get(guard_principal) {
                            log!(crate::INFO,
                                "[guard] Removing stale operation: {} for principal: {} (age: {}s)",
                                op_name,
                                guard_principal.to_string(),
                                current_time.saturating_sub(*timestamp) / 1_000_000_000
                            );
                        }
                        stale_principals.push(*guard_principal);
                    }

                    // Also check for operations marked as failed
                    if let Some(state) = s.operation_states.get(guard_principal) {
                        if *state == OperationState::Failed {
                            stale_principals.push(*guard_principal);
                        }
                    }
                } else {
                    stale_principals.push(*guard_principal);
                }
            }

            // Remove stale guards
            for p in stale_principals {
                s.principal_guards.remove(&p);
                s.principal_guard_timestamps.remove(&p);
                s.operation_states.remove(&p);
                s.operation_names.remove(&p);
            }

            // Check if this principal already has a guard
            if s.principal_guards.contains(&principal) {
                let op_name = s.operation_names.get(&principal)
                    .cloned()
                    .unwrap_or_default();
                let timestamp = s.principal_guard_timestamps.get(&principal)
                    .copied()
                    .unwrap_or_default();
                let age_seconds = current_time.saturating_sub(timestamp) / 1_000_000_000;

                if age_seconds > (GUARD_TIMEOUT_NANOS / 1_000_000_000) / 2 {
                    log!(crate::INFO,
                        "[guard] Operation '{}' for principal {} is stale ({}s old), allowing new request",
                        op_name, principal.to_string(), age_seconds
                    );
                    s.principal_guards.remove(&principal);
                    s.principal_guard_timestamps.remove(&principal);
                    s.operation_states.remove(&principal);
                    s.operation_names.remove(&principal);
                } else {
                    log!(crate::INFO,
                        "[guard] Operation '{}' for principal {} is already in progress ({}s old)",
                        op_name, principal.to_string(), age_seconds
                    );
                    return Err(GuardError::AlreadyProcessing);
                }
            }

            if guard_capacity_exhausted(s.principal_guards.len(), system_caller) {
                return Err(GuardError::TooManyConcurrentRequests);
            }

            // Add the guard
            s.principal_guards.insert(principal);
            s.principal_guard_timestamps.insert(principal, current_time);
            s.operation_states.insert(principal, OperationState::InProgress);
            s.operation_names.insert(principal, operation_name.to_string());

            log!(crate::INFO,
                "[guard] Created new guard for principal {} operation '{}'",
                principal.to_string(), operation_name
            );

            Ok(Self {
                principal,
                _created_at: current_time,
                _operation_name: operation_name.to_string(),
                _marker: PhantomData,
            })
        })
    }

    /// Mark this operation as complete
    pub fn complete(self) {
        mutate_state(|s| {
            if let Some(state) = s.operation_states.get_mut(&self.principal) {
                *state = OperationState::Completed;
            }
        });
    }

    /// Mark this operation as failed
    pub fn fail(self) {
        mutate_state(|s| {
            if let Some(state) = s.operation_states.get_mut(&self.principal) {
                *state = OperationState::Failed;
            }
        });
    }
}

fn guard_capacity_exhausted(current: usize, system_caller: bool) -> bool {
    let limit = if system_caller {
        MAX_CONCURRENT.saturating_add(SYSTEM_RESERVED_SLOTS)
    } else {
        MAX_CONCURRENT
    };
    current >= limit
}

impl Drop for GuardPrincipal {
    fn drop(&mut self) {
        // Always release the guard when the struct goes out of scope.
        // The guard exists to prevent concurrent access during an operation;
        // once the Rust function returns (success or failure), the lock must be freed.
        mutate_state(|s| {
            s.principal_guards.remove(&self.principal);
            s.principal_guard_timestamps.remove(&self.principal);
            s.operation_states.remove(&self.principal);
            s.operation_names.remove(&self.principal);
        });
    }
}

#[cfg(test)]
mod capacity_tests {
    use super::{guard_capacity_exhausted, MAX_CONCURRENT, SYSTEM_RESERVED_SLOTS};

    #[test]
    fn ordinary_capacity_preserves_one_authenticated_system_slot() {
        assert!(!guard_capacity_exhausted(MAX_CONCURRENT - 1, false));
        assert!(guard_capacity_exhausted(MAX_CONCURRENT, false));
        assert!(!guard_capacity_exhausted(MAX_CONCURRENT, true));
        assert!(guard_capacity_exhausted(
            MAX_CONCURRENT + SYSTEM_RESERVED_SLOTS,
            true,
        ));
    }
}

thread_local! {
    /// Vault ids with a vault-mutating operation (liquidation OR owner
    /// write-op) currently in flight across an `await`. Transient (heap):
    /// in-flight operations never span a canister upgrade, and ic-cdk's
    /// `call_on_cleanup` runs this guard's `Drop` even when a post-`await`
    /// continuation traps, so the entry is always released. Same pattern the
    /// 3pool/amm `PoolGuard`s use.
    static LIQUIDATING_VAULTS: std::cell::RefCell<std::collections::HashSet<u64>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

/// True while a `VaultLiquidationGuard` is held for `vault_id`. Used by the
/// redemption water-fill (AR-B-001, audit 2026-06-09) to skip vaults that a
/// liquidation or owner write-op is mid-flight on: redemption is synchronous,
/// so by skipping locked vaults it can never interleave between another
/// operation's pre-`await` snapshot and its post-`await` commit.
pub fn is_vault_liquidating(vault_id: u64) -> bool {
    LIQUIDATING_VAULTS.with(|set| set.borrow().contains(&vault_id))
}

/// Per-vault operation lock. Serializes EVERY vault-mutating flow that spans
/// an `await` (any liquidator — two humans, the stability pool, a human + the
/// SP — and, since the 2026-06-09 audit, owner write-ops: borrow, repay,
/// partial-withdraw, add-margin, close) on a single vault across the
/// snapshot -> external-call -> re-cap -> payout/commit sequence.
///
/// BK-001/002 (audit 2026-06-05): `GuardPrincipal` keys on the CALLER, so two
/// different liquidators racing the same vault both pass it. Each snapshots the
/// vault's full collateral before its `await`; the post-`await` re-cap
/// (ASYNC-001) prevents the vault-accounting underflow/wrap, but the collateral
/// PAYOUT (`pending_margin_transfers`) still uses the stale per-caller snapshot,
/// so the loser is paid the full pre-state collateral out of the SHARED
/// collateral pool — draining other vaults' backing. Keying the lock on
/// `vault_id` (not the caller) makes the whole sequence atomic per vault and
/// closes the economic over-seize the re-cap alone left open.
///
/// AR-B-003 (audit 2026-06-09): the same race exists between a liquidation and
/// an OWNER write-op (repay / partial-withdraw / borrow), whose post-`await`
/// commits asserted the pre-`await` snapshot still held — trapping after an
/// irreversible transfer, or over-paying from the shared pool. Owner write-ops
/// now hold this lock too, so liquidation-vs-user-op interleavings on one vault
/// are excluded, and the redemption water-fill skips locked vaults
/// (`is_vault_liquidating`).
#[must_use]
pub struct VaultLiquidationGuard(u64);

impl VaultLiquidationGuard {
    /// Acquire the operation lock for `vault_id`. Returns
    /// `TemporarilyUnavailable` if another operation on the same vault is in
    /// flight; the caller should back off (the stability pool, per project
    /// rule, must NOT retry — it falls through to manual, which is correct).
    pub fn new(vault_id: u64) -> Result<Self, crate::ProtocolError> {
        Self::acquire(vault_id, None, false, None, false, true, None)
    }

    /// Admission lock for a NEW liquidation. Ordinary borrower locks and the
    /// exact retry/settlement constructors deliberately retain their old gates.
    pub fn new_for_liquidation(vault_id: u64) -> Result<Self, crate::ProtocolError> {
        read_state(|state| state.ensure_new_liquidation_allowed(vault_id))?;
        Self::new(vault_id)
    }

    /// Per-vault lock for settling an EXISTING XRP claim (`settle_xrp_claim`). The
    /// claim's custody nonce is the source vault id; the lock only serializes the
    /// custody address' XRPL Sequence. Settling pays out collateral that already left
    /// the vault's books and never touches the vault's debt, interest or collateral
    /// accounting, so the XRPL icUSD lane's durable vault exclusion (which protects a
    /// saved debt/interest snapshot or a headroom reservation) does not apply. Every
    /// other guard (nICP claim fence, push sweeps, SP journals, pending borrow mints,
    /// in-flight operations) still does.
    pub fn new_for_claim_settlement(vault_id: u64) -> Result<Self, crate::ProtocolError> {
        Self::acquire(vault_id, None, false, None, false, false, None)
    }

    /// Acquire the lock only for the exact caller/vault add-margin retry whose
    /// durable push-sweep journal currently owns the vault. All other callers
    /// remain blocked until that journal settles.
    pub fn new_for_push_sweep_retry(
        vault_id: u64,
        owner: Principal,
    ) -> Result<Self, crate::ProtocolError> {
        Self::acquire(vault_id, Some(owner), false, None, false, true, None)
    }

    /// Only the already-authorized exact borrow retry may pass its own
    /// pending mint lock. A pending push sweep still blocks that retry.
    pub fn new_for_borrow_retry(vault_id: u64) -> Result<Self, crate::ProtocolError> {
        let bot_liquidation_pending = read_state(|s| {
            s.vault_id_to_vaults
                .get(&vault_id)
                .is_some_and(|vault| vault.bot_processing)
                || s.bot_claims.contains_key(&vault_id)
        });
        if bot_liquidation_pending {
            return Err(crate::ProtocolError::TemporarilyUnavailable(format!(
                "Vault #{vault_id} has an unresolved bot liquidation; retry after it settles"
            )));
        }
        Self::acquire(vault_id, None, true, None, false, true, None)
    }

    /// Acquire a vault for the exact caller-owned ordinary SP journal. A
    /// durable prepared/submitted journal is a reservation across upgrades;
    /// no other caller or request may enter the vault while it is unresolved.
    /// The XRPL icUSD exclusion still applies: a liquidation must not run while
    /// an XRPL borrow mint or repayment burn on this vault is unresolved.
    pub fn new_for_sp_liquidation_retry(
        vault_id: u64,
        caller: Principal,
        request_id: [u8; 32],
    ) -> Result<Self, crate::ProtocolError> {
        Self::acquire(vault_id, None, false, Some((caller, request_id)), false, true, None)
    }

    /// Only the debt-repayment entry points may bypass the collateral-claim fence.
    /// The XRPL icUSD exclusion still applies: debt must not change while an XRPL
    /// borrow mint or repayment burn on this vault is unresolved.
    pub(crate) fn new_for_nicp_repayment(vault_id: u64) -> Result<Self, crate::ProtocolError> {
        Self::acquire(vault_id, None, false, None, true, true, None)
    }

    /// Dedicated migration/reconciliation module, never an ordinary payout path.
    /// The XRPL icUSD exclusion still applies.
    pub(crate) fn new_for_nicp_claim(vault_id: u64) -> Result<Self, crate::ProtocolError> {
        Self::acquire(vault_id, None, false, None, true, true, None)
    }

    pub(crate) fn new_for_three_usd_repayment(vault_id: u64, owner: Principal, operation_id: u64) -> Result<Self, crate::ProtocolError> {
        Self::acquire(vault_id, None, false, None, true, true, Some((owner, operation_id)))
    }

    fn acquire(
        vault_id: u64,
        retry_owner: Option<Principal>,
        allow_pending_borrow: bool,
        // The ordinary stability-pool journal is the only durable owner that
        // may retry a reserved vault. `None` is used by every legacy path.
        sp_retry: Option<(Principal, [u8; 32])>,
        allow_nicp_claim: bool,
        respect_xrpl_exclusion: bool,
        three_usd_retry: Option<(Principal, u64)>,
    ) -> Result<Self, crate::ProtocolError> {
        let pending_three_usd = read_state(|s| s.three_usd_repayments.values().filter(|j| j.request.vault_id == vault_id && j.blocks_vault()).map(|j| (j.owner, j.request.operation_id)).collect::<Vec<_>>());
        if !pending_three_usd.is_empty() && !(pending_three_usd.len() == 1 && three_usd_retry == Some(pending_three_usd[0])) {
            return Err(crate::ProtocolError::TemporarilyUnavailable(format!("Vault #{vault_id} has an unresolved 3USD repayment; reconcile its exact payment")));
        }
        if !allow_nicp_claim && read_state(|s| s.has_pending_nicp_claim(vault_id)) {
            return Err(crate::ProtocolError::TemporarilyUnavailable(format!(
                "Vault #{vault_id} collateral is reserved for protocol-controlled nICP redemption; only debt repayment is available"
            )));
        }
        let pending = read_state(|s| {
            s.push_sweep_journals
                .iter()
                .filter(|(_, journal)| journal.vault_id == vault_id)
                .map(|(owner, journal)| (*owner, journal.request.clone()))
                .collect::<Vec<_>>()
        });
        if !pending.is_empty()
            && !(pending.len() == 1
                && retry_owner.is_some_and(|owner| {
                    pending[0].0 == owner
                        && pending[0].1 == (PushSweepRequest::AddMargin { vault_id })
                }))
        {
            return Err(crate::ProtocolError::TemporarilyUnavailable(format!(
                "Vault #{vault_id} has an unresolved push-deposit sweep; retry that exact operation"
            )));
        }
        let sp_pending = read_state(|s| {
            s.sp_liquidation_journals
                .values()
                .filter(|journal| journal.vault_id == vault_id && journal.phase.blocks_vault())
                .map(|journal| (journal.caller, journal.request_id))
                .collect::<Vec<_>>()
        });
        if !sp_pending.is_empty()
            && !(sp_pending.len() == 1 && sp_retry.is_some_and(|retry| sp_pending[0] == retry))
        {
            return Err(crate::ProtocolError::TemporarilyUnavailable(format!(
                "Vault #{vault_id} has an unresolved stability-pool liquidation; retry that exact request"
            )));
        }
        if !allow_pending_borrow && crate::state::has_pending_borrow_mint(vault_id) {
            return Err(crate::ProtocolError::TemporarilyUnavailable(format!(
                "Vault #{vault_id} has an unresolved icUSD mint; retry the exact borrow to reconcile it"
            )));
        }
        // XRPL icUSD lane: a durable operation (unresolved borrow mint, or an
        // admitted repayment burn) excludes every conflicting mutation of this
        // vault. This also covers the borrow-retry and push-sweep-retry entries:
        // neither retry is an XRPL-lane operation.
        if respect_xrpl_exclusion && crate::state::has_xrpl_vault_exclusion(vault_id) {
            return Err(crate::ProtocolError::TemporarilyUnavailable(format!(
                "Vault #{vault_id} is locked by an unresolved XRPL icUSD operation; retry after it settles"
            )));
        }
        LIQUIDATING_VAULTS.with(|set| {
            let mut set = set.borrow_mut();
            if set.contains(&vault_id) {
                return Err(crate::ProtocolError::TemporarilyUnavailable(format!(
                    "Another operation on vault #{vault_id} is in flight; retry shortly"
                )));
            }
            set.insert(vault_id);
            Ok(Self(vault_id))
        })
    }
}

impl Drop for VaultLiquidationGuard {
    fn drop(&mut self) {
        LIQUIDATING_VAULTS.with(|set| {
            set.borrow_mut().remove(&self.0);
        });
    }
}

thread_local! {
    /// Foreign-CHAIN vault ids with a liquidation in flight across an `await`
    /// (the bot swap: begin -> submit -> confirm). Separate id-space from the
    /// ICP `LIQUIDATING_VAULTS` (chain vault ids live in
    /// `MultiChainState.chain_vaults`, keyed independently). Transient/heap;
    /// ic-cdk `call_on_cleanup` drops the guard even on a post-`await`
    /// continuation trap, so the lock is always released. The DURABLE lock is the
    /// persisted `pending_liquidation` marker (spec §10); this heap guard just
    /// serializes the async swap against concurrent triggers within one canister.
    static CHAIN_LIQUIDATING_VAULTS: std::cell::RefCell<std::collections::HashSet<u64>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

/// Per-vault lock for a foreign-chain liquidation held across the async swap
/// (spec §10). Mirrors `VaultLiquidationGuard` but on the chain vault id-space.
#[must_use]
pub struct ChainVaultLiquidationGuard(u64);

impl ChainVaultLiquidationGuard {
    /// Acquire the chain-liquidation lock for `vault_id`. Returns
    /// `TemporarilyUnavailable` if another liquidation on the same chain vault is
    /// in flight (the caller must NOT retry — per the no-retry rule it falls
    /// through to the next tier/manual).
    pub fn new(vault_id: u64) -> Result<Self, crate::ProtocolError> {
        CHAIN_LIQUIDATING_VAULTS.with(|set| {
            let mut set = set.borrow_mut();
            if set.contains(&vault_id) {
                return Err(crate::ProtocolError::TemporarilyUnavailable(format!(
                    "Another liquidation on chain vault #{vault_id} is in flight; retry shortly"
                )));
            }
            set.insert(vault_id);
            Ok(Self(vault_id))
        })
    }
}

impl Drop for ChainVaultLiquidationGuard {
    fn drop(&mut self) {
        CHAIN_LIQUIDATING_VAULTS.with(|set| {
            set.borrow_mut().remove(&self.0);
        });
    }
}

thread_local! {
    /// In-flight borrow reservations per collateral type (icUSD e8s). A borrow
    /// checks the debt ceiling / global mint cap, then mints icUSD across an
    /// `await`, then records the debt. Concurrent borrows from DIFFERENT owners
    /// both pass the pre-await check against the same committed aggregate and
    /// both mint, blowing past the cap (BK-003). This map bridges the gap: a
    /// borrow reserves its amount here (counted by every concurrent borrow's
    /// cap check) before minting, and releases on Drop. Transient/heap; ic-cdk
    /// `call_on_cleanup` drops the guard on continuation-trap, so reservations
    /// never leak.
    static BORROW_RESERVATIONS: std::cell::RefCell<std::collections::HashMap<Principal, u64>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Atomically check-and-reserve borrow headroom against in-flight reservations.
///
/// BK-003 (audit 2026-06-05): enforces the per-collateral debt ceiling and the
/// global icUSD mint cap across the mint `await`, so two distinct owners cannot
/// each pass the pre-await check and jointly exceed the cap.
#[must_use]
pub struct BorrowReservationGuard {
    collateral: Principal,
    amount: u64,
}

/// In-flight (heap) reservations: `(this collateral, all collaterals)`.
pub fn heap_borrow_reserved(collateral: Principal) -> Result<(u64, u64), String> {
    BORROW_RESERVATIONS.with(|r| {
        let map = r.borrow();
        Ok((
            map.get(&collateral).copied().unwrap_or(0),
            map.values()
                .copied()
                .try_fold(0u64, u64::checked_add)
                .ok_or_else(|| {
                    "Borrow reservation aggregate exceeds the representable icUSD range"
                        .to_string()
                })?,
        ))
    })
}

/// Pure headroom rule shared by every admission (legacy heap reservation and the
/// XRPL lane's durable reservation): committed + every reservation bucket + the new
/// amount must fit under the per-collateral ceiling and the global mint cap.
#[allow(clippy::too_many_arguments)]
fn headroom_rule(
    coll_reserved: u64,
    total_reserved: u64,
    amount: u64,
    current_collateral_debt: u64,
    debt_ceiling: u64,
    current_global_borrowed: u64,
    global_cap: u64,
) -> Result<(), String> {
    let projected_collateral = current_collateral_debt
        .checked_add(coll_reserved)
        .and_then(|value| value.checked_add(amount))
        .ok_or_else(|| {
            "Borrow collateral debt plus reservations exceeds the representable icUSD range"
                .to_string()
        })?;
    if projected_collateral > debt_ceiling {
        return Err(format!(
            "Borrow would exceed debt ceiling incl in-flight ({} + {} + {} > {})",
            current_collateral_debt, coll_reserved, amount, debt_ceiling
        ));
    }
    let projected_global = current_global_borrowed
        .checked_add(total_reserved)
        .and_then(|value| value.checked_add(amount))
        .ok_or_else(|| {
            "Borrow global debt plus reservations exceeds the representable icUSD range"
                .to_string()
        })?;
    if projected_global > global_cap {
        return Err(format!(
            "Borrow would exceed global icUSD mint cap incl in-flight ({} + {} + {} > {})",
            current_global_borrowed, total_reserved, amount, global_cap
        ));
    }
    Ok(())
}

/// Read-only headroom check against committed debt, the legacy heap reservations
/// (read here) and the durable XRPL reservations (passed in). Used by the XRPL lane,
/// whose reservation is a durable operation inserted in the same synchronous block.
#[allow(clippy::too_many_arguments)]
pub fn check_borrow_headroom(
    collateral: Principal,
    amount: u64,
    current_collateral_debt: u64,
    debt_ceiling: u64,
    current_global_borrowed: u64,
    global_cap: u64,
    durable_collateral: u64,
    durable_total: u64,
) -> Result<(), String> {
    let (heap_coll, heap_total) = heap_borrow_reserved(collateral)?;
    let collateral_reserved = heap_coll.checked_add(durable_collateral).ok_or_else(|| {
        "Borrow collateral reservation buckets exceed the representable icUSD range".to_string()
    })?;
    let total_reserved = heap_total.checked_add(durable_total).ok_or_else(|| {
        "Borrow global reservation buckets exceed the representable icUSD range".to_string()
    })?;
    headroom_rule(
        collateral_reserved,
        total_reserved,
        amount,
        current_collateral_debt,
        debt_ceiling,
        current_global_borrowed,
        global_cap,
    )
}

impl BorrowReservationGuard {
    /// Reserve `amount` for `collateral` iff, counting all in-flight
    /// reservations, the per-collateral ceiling and the global mint cap both
    /// still hold. The committed aggregates (`current_collateral_debt`,
    /// `current_global_borrowed`) are read by the caller and passed in. The
    /// durable XRPL-lane reservations are read from state here, so EVERY caller
    /// counts them without remembering to. Returns `Err` (no reservation taken)
    /// when a concurrent in-flight borrow has already consumed the headroom.
    pub fn try_reserve(
        collateral: Principal,
        amount: u64,
        current_collateral_debt: u64,
        debt_ceiling: u64,
        current_global_borrowed: u64,
        global_cap: u64,
    ) -> Result<Self, String> {
        let (durable_collateral, durable_total) = crate::state::xrpl_durable_reserved(collateral);
        Self::try_reserve_with_durable(
            collateral,
            amount,
            current_collateral_debt,
            debt_ceiling,
            current_global_borrowed,
            global_cap,
            durable_collateral,
            durable_total,
        )
    }

    /// As [`Self::try_reserve`], with the durable XRPL reservations given explicitly
    /// (the check and the heap insert happen in one synchronous section).
    #[allow(clippy::too_many_arguments)]
    pub fn try_reserve_with_durable(
        collateral: Principal,
        amount: u64,
        current_collateral_debt: u64,
        debt_ceiling: u64,
        current_global_borrowed: u64,
        global_cap: u64,
        durable_collateral: u64,
        durable_total: u64,
    ) -> Result<Self, String> {
        BORROW_RESERVATIONS.with(|r| {
            let mut map = r.borrow_mut();
            let coll_reserved: u64 = map.get(&collateral).copied().unwrap_or(0);
            let total_reserved = map
                .values()
                .copied()
                .try_fold(0u64, u64::checked_add)
                .ok_or_else(|| {
                    "Borrow reservation aggregate exceeds the representable icUSD range"
                        .to_string()
                })?;
            let collateral_reserved =
                coll_reserved.checked_add(durable_collateral).ok_or_else(|| {
                    "Borrow collateral reservation buckets exceed the representable icUSD range"
                        .to_string()
                })?;
            let all_reserved = total_reserved.checked_add(durable_total).ok_or_else(|| {
                "Borrow global reservation buckets exceed the representable icUSD range"
                    .to_string()
            })?;
            headroom_rule(
                collateral_reserved,
                all_reserved,
                amount,
                current_collateral_debt,
                debt_ceiling,
                current_global_borrowed,
                global_cap,
            )?;
            let next_collateral_reservation = coll_reserved.checked_add(amount).ok_or_else(|| {
                "Borrow collateral reservation exceeds the representable icUSD range".to_string()
            })?;
            map.insert(collateral, next_collateral_reservation);
            Ok(Self { collateral, amount })
        })
    }
}

impl Drop for BorrowReservationGuard {
    fn drop(&mut self) {
        BORROW_RESERVATIONS.with(|r| {
            let mut map = r.borrow_mut();
            if let Some(v) = map.get_mut(&self.collateral) {
                *v = v.saturating_sub(self.amount);
                if *v == 0 {
                    map.remove(&self.collateral);
                }
            }
        });
    }
}

#[cfg(test)]
mod vault_liquidation_guard_tests {
    use super::*;

    #[test]
    fn vault_liquidation_guard_is_exclusive_per_vault() {
        crate::state::replace_state(crate::state::State::default());
        // BK-001/002 fence: the lock is per-vault, not per-caller.
        let g1 = VaultLiquidationGuard::new(42).expect("first acquire for vault 42");
        // A second liquidator (any caller) racing the SAME vault is rejected.
        assert!(
            VaultLiquidationGuard::new(42).is_err(),
            "second concurrent liquidation of vault 42 must be rejected",
        );
        // A different vault is independent and acquires concurrently.
        let g2 = VaultLiquidationGuard::new(43).expect("different vault acquires independently");
        drop(g1);
        // Once vault 42's liquidation finishes (guard dropped), it can be re-acquired.
        let _g3 = VaultLiquidationGuard::new(42).expect("re-acquire vault 42 after release");
        drop(g2);
    }

    #[test]
    fn durable_borrow_journal_blocks_other_vault_operations_but_allows_retry() {
        let owner = Principal::from_slice(&[7]);
        let collateral_type = Principal::from_slice(&[8]);
        let mut state = crate::state::State::default();
        state.pending_borrow_mints.insert(
            77,
            crate::state::BorrowMintJournal {
                vault_id: 77,
                owner,
                collateral_type,
                borrowed_amount_e8s: 100,
                fee_amount_e8s: 1,
                tuple: crate::state::BorrowMintTuple {
                    ledger: Principal::from_slice(&[9]),
                    destination: owner,
                    amount_e8s: 99,
                    memo: [1; 16],
                    created_at_time_ns: 1,
                    op_nonce: 1,
                },
                phase: crate::state::BorrowMintPhase::SubmittedOrUnknown,
                history_floor: None,
                absence_scan: None,
                dispatch_attempt_count: None,
                typed_too_old: false,
            },
        );
        crate::state::replace_state(state);

        assert!(VaultLiquidationGuard::new(77).is_err());
        let retry_guard = VaultLiquidationGuard::new_for_borrow_retry(77)
            .expect("exact borrow retry may acquire the held vault");
        assert!(
            VaultLiquidationGuard::new_for_borrow_retry(77).is_err(),
            "owner and developer recovery calls must share one per-vault lock"
        );
        drop(retry_guard);
        let recovery_after_release = VaultLiquidationGuard::new_for_borrow_retry(77)
            .expect("another recovery may begin only after the first guard releases");
        drop(recovery_after_release);
        assert!(VaultLiquidationGuard::new(77).is_err());
    }

    #[test]
    fn borrow_retry_remains_blocked_until_both_bot_liquidation_markers_clear() {
        let vault_id = 78;
        let mut state = crate::state::State::default();
        state.vault_id_to_vaults.insert(
            vault_id,
            crate::vault::Vault {
                owner: Principal::anonymous(),
                borrowed_icusd_amount: crate::numeric::ICUSD::new(0),
                collateral_amount: 1,
                vault_id,
                collateral_type: Principal::anonymous(),
                last_accrual_time: 0,
                accrued_interest: crate::numeric::ICUSD::new(0),
                bot_processing: true,
            },
        );
        state.bot_claims.insert(
            vault_id,
            crate::state::BotClaim {
                vault_id,
                generation: 1,
                memo_version: None,
                collateral_transfer: None,
                prior_collateral_transfer: None,
                payment_ledger_principal: None,
                collateral_amount: 1,
                debt_amount: 0,
                collateral_type: Principal::anonymous(),
                claimed_at: 0,
                collateral_price_e8s: 0,
                collateral_return_proof: None,
            },
        );
        crate::state::replace_state(state);

        assert!(
            VaultLiquidationGuard::new_for_borrow_retry(vault_id).is_err(),
            "borrow retry must not overlap an active bot claim"
        );

        // A restored state can have only one of the persisted markers set.
        // Clearing bot_processing alone must not bypass the remaining claim.
        crate::state::mutate_state(|s| {
            s.vault_id_to_vaults
                .get_mut(&vault_id)
                .expect("test vault exists")
                .bot_processing = false;
        });
        assert!(
            VaultLiquidationGuard::new_for_borrow_retry(vault_id).is_err(),
            "a bot claim must block even when bot_processing is false"
        );

        // Conversely, bot_processing alone must also block a restored state.
        crate::state::mutate_state(|s| {
            s.bot_claims.remove(&vault_id);
            s.vault_id_to_vaults
                .get_mut(&vault_id)
                .expect("test vault exists")
                .bot_processing = true;
        });
        assert!(
            VaultLiquidationGuard::new_for_borrow_retry(vault_id).is_err(),
            "bot_processing must block even when no bot claim exists"
        );

        crate::state::mutate_state(|s| {
            s.vault_id_to_vaults
                .get_mut(&vault_id)
                .expect("test vault exists")
                .bot_processing = false;
        });
        let _guard = VaultLiquidationGuard::new_for_borrow_retry(vault_id)
            .expect("retry may acquire only after both persisted bot markers clear");
    }

    #[test]
    fn claim_settlement_guard_ignores_only_the_xrpl_exclusion() {
        let vault_id = 4242;
        let mut state = crate::state::State::default();
        // A durable XRPL operation excludes the vault from conflicting mutations.
        state.xrpl_icusd.vault_exclusions.insert(vault_id);
        crate::state::replace_state(state);
        assert!(
            VaultLiquidationGuard::new(vault_id).is_err(),
            "debt-touching mutations stay excluded"
        );
        assert!(VaultLiquidationGuard::new_for_borrow_retry(vault_id).is_err());
        // Settling an existing XRP claim pays out collateral that is already off the
        // vault's books and never touches debt: it must not be blocked.
        let held = VaultLiquidationGuard::new_for_claim_settlement(vault_id)
            .expect("claim settlement is not blocked by the XRPL exclusion");
        // It still serializes against every other operation on the same vault (the
        // custody address' XRPL Sequence).
        assert!(VaultLiquidationGuard::new_for_claim_settlement(vault_id).is_err());
        assert!(VaultLiquidationGuard::new(vault_id).is_err());
        drop(held);
        // A pending borrow mint / push sweep keeps blocking it (unchanged).
        crate::state::mutate_state(|s| {
            s.xrpl_icusd.vault_exclusions.clear();
        });
        let _ok = VaultLiquidationGuard::new_for_claim_settlement(vault_id).unwrap();
    }

    #[test]
    fn chain_vault_liquidation_guard_is_exclusive_and_independent_of_icp() {
        crate::state::replace_state(crate::state::State::default());
        let g1 = ChainVaultLiquidationGuard::new(7).expect("first acquire chain vault 7");
        assert!(
            ChainVaultLiquidationGuard::new(7).is_err(),
            "second concurrent chain liquidation of vault 7 must be rejected",
        );
        // Separate id-space from the ICP guard: the same id locks independently.
        let _icp = VaultLiquidationGuard::new(7).expect("ICP guard for id 7 is independent");
        drop(g1);
        let _g2 = ChainVaultLiquidationGuard::new(7).expect("re-acquire chain vault 7 after release");
    }

    #[test]
    fn unresolved_add_margin_journal_locks_vault_except_exact_retry() {
        let owner = Principal::from_slice(&[71]);
        let vault_id = 72;
        let journal = crate::state::PushSweepJournal {
            owner,
            request: PushSweepRequest::AddMargin { vault_id },
            vault_id,
            ledger: Principal::from_slice(&[73]),
            from_subaccount: [74; 32],
            to_owner: Principal::from_slice(&[75]),
            amount_e8s: 76,
            fee_e8s: 77,
            memo: vec![78],
            created_at_time_ns: 79,
            op_nonce: 80,
            dispatch_attempts: 1,
        };
        crate::state::replace_state(crate::state::State::default());
        crate::state::mutate_state(|s| {
            s.push_sweep_journals.insert(owner, journal);
        });

        assert!(VaultLiquidationGuard::new(vault_id).is_err());
        assert!(
            VaultLiquidationGuard::new_for_borrow_retry(vault_id).is_err(),
            "borrow recovery must not overlap an unresolved push sweep on the same vault"
        );
        assert!(VaultLiquidationGuard::new_for_push_sweep_retry(vault_id, Principal::from_slice(&[81])).is_err());
        let exact_retry = VaultLiquidationGuard::new_for_push_sweep_retry(vault_id, owner)
            .expect("only the journal owner can retry the exact add-margin operation");
        drop(exact_retry);
        assert!(VaultLiquidationGuard::new(vault_id).is_err());
    }

    #[test]
    fn borrow_reservation_enforces_ceiling_across_concurrent_inflight() {
        // BK-003 fence: a second in-flight borrow that would push committed debt
        // + in-flight reservations over the ceiling is rejected, even though the
        // committed aggregate alone still has headroom.
        let coll = Principal::from_slice(&[7]);
        let ceiling = 1_000u64;
        let global = u64::MAX;

        // Committed debt 600, ceiling 1000. First borrow of 300 reserves -> 900 headroom used.
        let g1 = BorrowReservationGuard::try_reserve(coll, 300, 600, ceiling, 600, global)
            .expect("first in-flight borrow fits (600+0+300<=1000)");
        // Second concurrent borrow of 300 sees committed 600 + reserved 300 + 300 = 1200 > 1000 -> rejected.
        assert!(
            BorrowReservationGuard::try_reserve(coll, 300, 600, ceiling, 600, global).is_err(),
            "second concurrent borrow must be rejected once in-flight reservations are counted",
        );
        // A smaller second borrow that fits (600+300+100=1000) is allowed.
        let _g2 = BorrowReservationGuard::try_reserve(coll, 100, 600, ceiling, 600, global)
            .expect("second borrow of 100 fits exactly at the ceiling");
        drop(g1);
        // After the first releases, headroom frees up again.
        let _g3 = BorrowReservationGuard::try_reserve(coll, 300, 600, ceiling, 600, global)
            .expect("headroom freed after first reservation dropped");
    }

    #[test]
    fn borrow_reservation_enforces_global_cap() {
        // Different collaterals still share the global mint cap.
        let c1 = Principal::from_slice(&[1]);
        let c2 = Principal::from_slice(&[2]);
        let big_ceiling = u64::MAX;
        let global = 1_000u64;
        let g1 = BorrowReservationGuard::try_reserve(c1, 700, 0, big_ceiling, 0, global)
            .expect("first global reservation fits");
        assert!(
            BorrowReservationGuard::try_reserve(c2, 400, 0, big_ceiling, 0, global).is_err(),
            "second collateral's borrow must respect the shared global cap (0+700+400>1000)",
        );
        drop(g1);
    }

    #[test]
    fn borrow_headroom_rejects_u64_overflow_with_uncapped_limits() {
        let uncapped = u64::MAX;

        assert!(
            headroom_rule(0, 0, 1, u64::MAX, uncapped, 0, uncapped).is_err(),
            "collateral debt overflow must fail closed even when the ceiling is u64::MAX"
        );
        assert!(
            headroom_rule(0, 0, 1, 0, uncapped, u64::MAX, uncapped).is_err(),
            "global debt overflow must fail closed even when the cap is u64::MAX"
        );
        assert!(
            headroom_rule(
                0,
                0,
                1,
                u64::MAX - 1,
                uncapped,
                u64::MAX - 1,
                uncapped,
            )
            .is_ok(),
            "the exact representable boundary remains admissible"
        );
    }

    #[test]
    fn borrow_reservation_aggregate_overflow_fails_closed() {
        let c1 = Principal::from_slice(&[21]);
        let c2 = Principal::from_slice(&[22]);
        let c3 = Principal::from_slice(&[23]);
        BORROW_RESERVATIONS.with(|reservations| {
            let mut reservations = reservations.borrow_mut();
            reservations.clear();
            reservations.insert(c1, u64::MAX);
            reservations.insert(c2, 1);
        });

        assert!(
            heap_borrow_reserved(c3).is_err(),
            "an over-wide heap aggregate must not wrap to zero"
        );
        assert!(
            BorrowReservationGuard::try_reserve_with_durable(
                c3,
                1,
                0,
                u64::MAX,
                0,
                u64::MAX,
                0,
                0,
            )
            .is_err(),
            "an invalid aggregate must reject admission without inserting another reservation"
        );

        BORROW_RESERVATIONS.with(|reservations| reservations.borrow_mut().clear());
    }
}

#[must_use]
pub struct TimerLogicGuard(());

impl TimerLogicGuard {
    pub fn new() -> Option<Self> {
        mutate_state(|s| {
            if s.is_timer_running {
                return None;
            }
            s.is_timer_running = true;
            Some(TimerLogicGuard(()))
        })
    }
}

impl Drop for TimerLogicGuard {
    fn drop(&mut self) {
        mutate_state(|s| {
            s.is_timer_running = false;
        });
    }
}

#[must_use]
pub struct FetchXrcGuard(());

impl FetchXrcGuard {
    pub fn new() -> Option<Self> {
        mutate_state(|s| {
            if s.is_fetching_rate {
                return None;
            }
            s.is_fetching_rate = true;
            Some(FetchXrcGuard(()))
        })
    }
}

impl Drop for FetchXrcGuard {
    fn drop(&mut self) {
        mutate_state(|s| {
            s.is_fetching_rate = false;
        });
    }
}
