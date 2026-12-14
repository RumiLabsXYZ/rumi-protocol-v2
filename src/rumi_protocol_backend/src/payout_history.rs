//! Conservative ICRC-3 history scans for owner-requested payout recovery.
//!
//! This scanner is used only after a typed TooOld from the pinned ledger. It
//! proves absence only over one complete, bounded snapshot prefix served
//! directly by the pinned ledger. Archived ranges remain held until archive
//! blocks can be tied to an authenticated ledger anchor. A matching loose
//! transfer tuple is always inconclusive, including when memo or
//! created_at_time is omitted by the ledger.

use candid::{Nat, Principal};
use icrc_ledger_types::icrc::generic_value::ICRC3Value;
use icrc_ledger_types::icrc1::account::Account;
use icrc_ledger_types::icrc3::blocks::{
    ArchivedBlocks, BlockWithId, GetBlocksRequest, GetBlocksResult,
};
use num_traits::ToPrimitive;
use std::collections::BTreeSet;

const PAGE_BLOCKS: u64 = 64;
const MAX_ARCHIVE_DESCRIPTORS: usize = 8;
const MAX_ARCHIVE_RANGES: usize = 64;
const MAX_REARM_HISTORY_BLOCKS: u64 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutPageResult {
    CoveredAbsent,
    Candidate,
    Incomplete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutRearmProgress {
    Scanning,
    Rearmed,
    CandidateHeld,
    UnsupportedHeld,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReserveCandidateDiscoveryProgress {
    Scanning,
    CandidateRecorded,
    Held,
}

/// The payout owner may recover their own row. The configured developer may
/// drive the same proof-only recovery only for rows owned by a currently
/// registered protocol canister that has no recovery call into this backend.
/// Keep ordinary user-owned rows owner-only even when the caller is developer.
pub fn recovery_actor_authorized(
    owner: Principal,
    caller: Principal,
    developer: Principal,
    stability_pool: Option<Principal>,
    liquidation_bot: Option<Principal>,
) -> bool {
    caller != Principal::anonymous()
        && (caller == owner
            || (caller == developer
                && [stability_pool, liquidation_bot]
                    .into_iter()
                    .flatten()
                    .any(|registered_owner| registered_owner == owner)))
}

/// Operator recovery is narrower than owner recovery: the caller must be the
/// current developer and the row owner must be a currently registered protocol
/// canister. Use this at every callback boundary for operator-originated work.
pub fn recovery_operator_authorized(
    owner: Principal,
    caller: Principal,
    developer: Principal,
    stability_pool: Option<Principal>,
    liquidation_bot: Option<Principal>,
) -> bool {
    caller != Principal::anonymous()
        && caller == developer
        && [stability_pool, liquidation_bot]
            .into_iter()
            .flatten()
            .any(|registered_owner| registered_owner == owner)
}

/// Recheck authorization and the exact reserve-payout ownership binding at a
/// mutation boundary. Reserve candidate recovery is only for the currently
/// registered Stability Pool; this prevents stale developer/canister
/// configuration captured before an inter-canister await from committing a
/// candidate or settlement afterward.
pub(crate) fn reserve_candidate_recovery_authorized(
    state: &crate::state::State,
    key: &crate::state::ThreeUsdReserveIngressKey,
    operation_id: u128,
    caller: Principal,
    operator_request: bool,
) -> bool {
    let Some((_, row)) = state.get_pending_payout(operation_id) else {
        return false;
    };
    let Some(payout) = state.three_usd_reserve_collateral_payouts.get(key) else {
        return false;
    };
    state.three_usd_reserve_payout_operation_keys.get(&operation_id) == Some(key)
        && row.operation_id == operation_id
        && row.owner == key.stability_pool
        && state.stability_pool_canister == Some(row.owner)
        && payout.operation_id == operation_id
        && payout.destination.owner == row.owner
        && (if operator_request {
            recovery_operator_authorized(
                row.owner,
                caller,
                state.developer_principal,
                state.stability_pool_canister,
                state.liquidation_bot_principal,
            )
        } else {
            recovery_actor_authorized(
                row.owner,
                caller,
                state.developer_principal,
                state.stability_pool_canister,
                state.liquidation_bot_principal,
            )
        })
}

/// Discover a lost-reply 3USD reserve payout candidate from the exact
/// pre-dispatch history boundary. This never proves absence and never rearms:
/// only a unique exact tuple in a complete direct-ledger prefix is recorded.
pub async fn advance_owner_reserve_candidate_discovery(
    operation_id: u128,
    caller: Principal,
    operator_request: bool,
) -> Result<ReserveCandidateDiscoveryProgress, String> {
    let Some((key, payout, row, saved_scan)) = crate::state::read_state(|state| {
        let key = state.three_usd_reserve_payout_operation_keys.get(&operation_id)?.clone();
        let payout = state.three_usd_reserve_collateral_payouts.get(&key)?.clone();
        let (_, row) = state.get_pending_payout(operation_id)?;
        let scan = state.three_usd_reserve_payout_candidate_scans.get(&key).cloned();
        Some((key, payout, row, scan))
    }) else {
        return Ok(ReserveCandidateDiscoveryProgress::Held);
    };
    if !crate::state::read_state(|state| {
        reserve_candidate_recovery_authorized(state, &key, operation_id, caller, operator_request)
    }) {
        return Err("caller is neither the payout owner nor an authorized canister-recovery operator".into());
    }
    let Some(attempt) = reserve_attempt(&payout, row.op_nonce) else {
        return Ok(ReserveCandidateDiscoveryProgress::Held);
    };
    if !row.held_for_manual_retry
        || !row.reconciliation_required
        || row.in_flight
        || row.operation_id != operation_id
        || row.payout_kind != crate::state::PendingPayoutKind::Margin
        || row.ledger != Some(payout.ledger)
        || row.collateral_type != payout.collateral_type
        || row.margin.to_u64() != payout.gross_e8s
        || row.transfer_amount_raw != Some(payout.net_e8s)
        || row.history_start_index.is_none()
        || payout.operation_id != operation_id
        || payout.ledger == Principal::anonymous()
        || payout.source.owner != ic_cdk::id()
        || payout.destination.owner != row.owner
        || payout.gross_e8s.checked_sub(payout.net_e8s) != Some(payout.expected_fee_e8s)
        || attempt.fee_arg_e8s != Some(payout.expected_fee_e8s)
        || attempt.candidate_block_index.is_some()
        || attempt.observed_fee_e8s.is_some()
        || payout.candidate_block_index.is_some()
        || payout.observed_fee_e8s.is_some()
    {
        return Ok(ReserveCandidateDiscoveryProgress::Held);
    }
    let start_index = row.history_start_index.unwrap();
    let next_snapshot_count = saved_scan.as_ref().map_or(1, |scan| {
        scan.snapshot_count.saturating_add(1)
    });
    let existing_scan = saved_scan;
    if let Some(scan) = existing_scan.as_ref() {
        if scan.operation_id != operation_id
            || scan.attempt_nonce != row.op_nonce
            || scan.start_index != start_index
            || scan.next_index > scan.snapshot_log_length
        {
            return Ok(ReserveCandidateDiscoveryProgress::Held);
        }
        if scan.multiple_candidates {
            return Ok(ReserveCandidateDiscoveryProgress::Held);
        }
        if scan.next_index == scan.snapshot_log_length
            && scan.candidate_block_index.is_none()
            && scan.snapshot_count >= crate::state::MAX_THREE_USD_RESERVE_CANDIDATE_SCAN_SNAPSHOTS
        {
            // Lifetime cap exhausted. Keep the payout held and avoid creating
            // another journal event; this is not proof of non-inclusion.
            return Ok(ReserveCandidateDiscoveryProgress::Held);
        }
    }
    let now = ic_cdk::api::time();
    if !crate::state::mutate_state(|state| state.claim_payout_history_scan_slot(now)) {
        return Ok(ReserveCandidateDiscoveryProgress::Scanning);
    }

    let scan = match existing_scan {
        Some(scan)
            if scan.next_index < scan.snapshot_log_length
                || scan.candidate_block_index.is_some() => scan,
        _ => {
            let snapshot_count = next_snapshot_count;
            if snapshot_count > crate::state::MAX_THREE_USD_RESERVE_CANDIDATE_SCAN_SNAPSHOTS {
                return Ok(ReserveCandidateDiscoveryProgress::Held);
            }
            let ledger = payout.ledger;
            let request = vec![GetBlocksRequest {
                start: Nat::from(start_index),
                length: Nat::from(1u64),
            }];
            let result: Result<(GetBlocksResult,), _> =
                ic_cdk::call(ledger, "icrc3_get_blocks", (request,)).await;
            let Some(snapshot_log_length) = result.ok().and_then(|(response,)| response.log_length.0.to_u64()) else {
                return Ok(ReserveCandidateDiscoveryProgress::Held);
            };
            if snapshot_log_length < start_index
                || !history_span_within_budget(start_index, snapshot_log_length)
            {
                return Ok(ReserveCandidateDiscoveryProgress::Held);
            }
            let scan = crate::state::ThreeUsdReservePayoutCandidateScan {
                operation_id,
                attempt_nonce: row.op_nonce,
                start_index,
                snapshot_log_length,
                snapshot_count,
                next_index: start_index,
                candidate_block_index: None,
                multiple_candidates: false,
            };
            let stored = crate::state::mutate_state(|state| {
                let same_row = state.get_pending_payout(operation_id)
                    .is_some_and(|(_, current)| current == row);
                let same_payout = state.three_usd_reserve_collateral_payouts.get(&key)
                    .is_some_and(|current| current == &payout);
                same_row && same_payout
                    && reserve_candidate_recovery_authorized(
                        state, &key, operation_id, caller, operator_request,
                    )
                    && crate::event::record_three_usd_reserve_payout_candidate_scan(
                    state, key.clone(), operation_id, row.op_nonce, scan.clone(),
                )
            });
            if !stored {
                return Ok(ReserveCandidateDiscoveryProgress::Held);
            }
            scan
        }
    };

    if scan.next_index == scan.snapshot_log_length {
        return finish_reserve_candidate_scan(&key, &payout, &row, scan, caller, operator_request);
    }
    let Some(end) = next_page_end(scan.next_index, scan.snapshot_log_length) else {
        return Ok(ReserveCandidateDiscoveryProgress::Held);
    };
    let request = vec![GetBlocksRequest {
        start: Nat::from(scan.next_index),
        length: Nat::from(end - scan.next_index),
    }];
    let response: Result<(GetBlocksResult,), _> =
        ic_cdk::call(payout.ledger, "icrc3_get_blocks", (request,)).await;
    let Ok((history,)) = response else {
        return Ok(ReserveCandidateDiscoveryProgress::Held);
    };
    let Some(matches) = exact_reserve_candidate_page(
        scan.next_index,
        end,
        scan.snapshot_log_length,
        &payout,
        row.op_nonce,
        history,
    ) else {
        return Ok(ReserveCandidateDiscoveryProgress::Held);
    };
    let mut advanced = scan.clone();
    advanced.next_index = end;
    for index in matches {
        if let Some(previous) = advanced.candidate_block_index {
            if previous != index {
                advanced.multiple_candidates = true;
            }
        } else {
            advanced.candidate_block_index = Some(index);
        }
    }
    let stored = crate::state::mutate_state(|state| {
        let same_row = state.get_pending_payout(operation_id)
            .is_some_and(|(_, current)| current == row);
        same_row
            && state.three_usd_reserve_collateral_payouts.get(&key)
                .is_some_and(|current| current == &payout)
            && reserve_candidate_recovery_authorized(
                state, &key, operation_id, caller, operator_request,
            )
            && crate::event::record_three_usd_reserve_payout_candidate_scan(
            state, key.clone(), operation_id, row.op_nonce, advanced.clone(),
        )
    });
    if !stored {
        return Ok(ReserveCandidateDiscoveryProgress::Held);
    }
    if end == scan.snapshot_log_length {
        finish_reserve_candidate_scan(&key, &payout, &row, advanced, caller, operator_request)
    } else {
        Ok(ReserveCandidateDiscoveryProgress::Scanning)
    }
}

fn reserve_attempt(
    payout: &crate::state::ThreeUsdReserveCollateralPayout,
    nonce: u128,
) -> Option<crate::state::ThreeUsdReservePayoutAttempt> {
    if payout.op_nonce == nonce {
        Some(crate::state::ThreeUsdReservePayoutAttempt {
            op_nonce: payout.op_nonce,
            memo: payout.memo,
            created_at_time_ns: payout.created_at_time_ns,
            fee_arg_e8s: payout.fee_arg_e8s,
            candidate_block_index: payout.candidate_block_index,
            observed_fee_e8s: payout.observed_fee_e8s,
        })
    } else {
        payout.rearmed_attempts.iter().find(|attempt| attempt.op_nonce == nonce).cloned()
    }
}

fn finish_reserve_candidate_scan(
    key: &crate::state::ThreeUsdReserveIngressKey,
    payout: &crate::state::ThreeUsdReserveCollateralPayout,
    row: &crate::state::PendingMarginTransfer,
    scan: crate::state::ThreeUsdReservePayoutCandidateScan,
    caller: Principal,
    operator_request: bool,
) -> Result<ReserveCandidateDiscoveryProgress, String> {
    if scan.next_index != scan.snapshot_log_length || scan.multiple_candidates {
        return Ok(ReserveCandidateDiscoveryProgress::Held);
    }
    let Some(block_index) = scan.candidate_block_index else {
        return Ok(ReserveCandidateDiscoveryProgress::Held);
    };
    let stored = crate::state::mutate_state(|state| {
        if !state.get_pending_payout(scan.operation_id).is_some_and(|(_, current)| current == *row)
            || !state.three_usd_reserve_collateral_payouts.get(key).is_some_and(|current| {
                current == payout
            })
            || state.three_usd_reserve_payout_candidate_scans.get(key) != Some(&scan)
            || !reserve_candidate_recovery_authorized(
                state, key, scan.operation_id, caller, operator_request,
            )
        {
            return false;
        }
        crate::event::record_three_usd_reserve_payout_candidate(
            state,
            key.clone(),
            scan.operation_id,
            scan.attempt_nonce,
            block_index,
        )
    });
    Ok(if stored {
        ReserveCandidateDiscoveryProgress::CandidateRecorded
    } else {
        ReserveCandidateDiscoveryProgress::Held
    })
}

/// Return exact matching block IDs only after the direct ledger page is fully
/// covered. Any archive, unknown block, wrong fee encoding, or malformed page
/// yields None and leaves the payout held.
fn exact_reserve_candidate_page(
    start: u64,
    end: u64,
    snapshot_log_length: u64,
    payout: &crate::state::ThreeUsdReserveCollateralPayout,
    nonce: u128,
    history: GetBlocksResult,
) -> Option<Vec<u64>> {
    let length = end.checked_sub(start)?;
    if length == 0
        || length > PAGE_BLOCKS
        || end > snapshot_log_length
        || history.log_length.0.to_u64()? < snapshot_log_length
        || history.blocks.len() > PAGE_BLOCKS as usize
        || history.archived_blocks.len() > MAX_ARCHIVE_DESCRIPTORS
    {
        return None;
    }
    let attempt = reserve_attempt(payout, nonce)?;
    if attempt.fee_arg_e8s != Some(payout.expected_fee_e8s) {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut matches = Vec::new();
    for block in &history.blocks {
        let index = block.id.0.to_u64()?;
        if index < start || index >= end || !seen.insert(index) {
            return None;
        }
        let decoded = crate::icrc3_proof::decode_block(&block.block).ok()?;
        if !matches!(
            decoded.btype.as_deref(),
            Some("1xfer" | "2xfer" | "1mint" | "1burn" | "1approve" | "2approve")
        ) {
            return None;
        }
        if decoded.btype.as_deref() == Some("1xfer")
            && decoded.op == "xfer"
            && decoded.spender.is_none()
            && decoded.from.as_ref() == Some(&payout.source)
            && decoded.to.as_ref() == Some(&payout.destination)
            && decoded.amount == u128::from(payout.net_e8s)
            && decoded.memo.as_deref() == Some(attempt.memo.as_slice())
            && decoded.created_at_time == Some(attempt.created_at_time_ns)
        {
            // A same-nonce tuple with a missing or drifted charged fee is
            // ambiguous, not absence and not a settlement candidate.
            if decoded.fee != attempt.fee_arg_e8s {
                return None;
            }
            matches.push(index);
        }
    }
    for archive in &history.archived_blocks {
        if match clipped_requests(archive, start, end) {
            Ok(ranges) => !ranges.is_empty(),
            Err(()) => true,
        } {
            return None;
        }
    }
    if seen.len() as u64 != length || (start..end).any(|index| !seen.contains(&index)) {
        return None;
    }
    Some(matches)
}

/// Capture a lower block bound before the first dispatch for this attempt.
/// If ICRC-3 is unavailable or malformed, keep normal payout processing but
/// permanently disable automatic rearm for this receipt.
pub async fn capture_dispatch_boundary(
    operation_id: u128,
    expected: crate::state::PendingMarginTransfer,
) -> bool {
    if expected.rearm_schema_version != 1 || expected.history_start_index.is_some() {
        return true;
    }
    let ledger = match expected.ledger {
        Some(ledger) => ledger,
        None => return true,
    };
    let request = vec![GetBlocksRequest {
        start: Nat::from(0u64),
        length: Nat::from(1u64),
    }];
    let result: Result<(GetBlocksResult,), _> =
        ic_cdk::call(ledger, "icrc3_get_blocks", (request,)).await;
    let log_length = result
        .ok()
        .and_then(|(response,)| response.log_length.0.to_u64());
    let Some(amount_raw) = expected.transfer_amount_raw else {
        return true;
    };
    crate::state::mutate_state(|state| {
        if !dispatch_boundary_matches(
            operation_id,
            expected,
            state
                .get_pending_payout(operation_id)
                .map(|(_, current)| current),
        ) {
            return false;
        }
        crate::event::record_pending_payout_dispatch_boundary(
            state,
            operation_id,
            expected.op_nonce,
            ledger,
            expected.owner,
            amount_raw,
            log_length,
        )
    })
}

/// Hold only the exact attempt whose preflight callback failed. A stale await
/// must not alter a row that replaced or advanced the operation while it was
/// suspended.
pub fn hold_failed_dispatch_preflight(
    operation_id: u128,
    expected: crate::state::PendingMarginTransfer,
) -> bool {
    crate::state::mutate_state(|state| {
        hold_failed_dispatch_preflight_in_state(state, operation_id, expected)
    })
}

fn hold_failed_dispatch_preflight_in_state(
    state: &mut crate::state::State,
    operation_id: u128,
    expected: crate::state::PendingMarginTransfer,
) -> bool {
    let Some((_, current)) = state.get_pending_payout(operation_id) else {
        return false;
    };
    if !preflight_failure_matches(operation_id, expected, current) {
        return false;
    }
    state.mutate_pending_payout(operation_id, |row| {
        row.in_flight = false;
        row.held_for_manual_retry = true;
        row.reconciliation_required = true;
    });
    true
}

fn preflight_failure_matches(
    operation_id: u128,
    expected: crate::state::PendingMarginTransfer,
    current: crate::state::PendingMarginTransfer,
) -> bool {
    current.operation_id == operation_id
        && expected.operation_id == operation_id
        && current.payout_kind == expected.payout_kind
        && current.owner == expected.owner
        && current.ledger == expected.ledger
        && current.transfer_amount_raw == expected.transfer_amount_raw
        && current.op_nonce == expected.op_nonce
        && current.rearm_schema_version == expected.rearm_schema_version
        && current.retry_count == expected.retry_count
        && current.no_effect_proof == expected.no_effect_proof
        && current.in_flight
}

fn dispatch_boundary_matches(
    operation_id: u128,
    expected: crate::state::PendingMarginTransfer,
    current: Option<crate::state::PendingMarginTransfer>,
) -> bool {
    current.is_some_and(|row| {
        row.operation_id == operation_id
            && expected.operation_id == operation_id
            && row.payout_kind == expected.payout_kind
            && row.owner == expected.owner
            && row.ledger == expected.ledger
            && row.transfer_amount_raw == expected.transfer_amount_raw
            && row.op_nonce == expected.op_nonce
            && row.rearm_schema_version == expected.rearm_schema_version
            && row.retry_count == expected.retry_count
            && row.no_effect_proof == expected.no_effect_proof
            && !row.held_for_manual_retry
            && !row.reconciliation_required
            && !row.too_old_confirmed
            && row.in_flight
            && row.history_start_index.is_none()
    })
}

/// Bound the next page to one snapshot and one backend message's work budget.
pub fn next_page_end(cursor: u64, log_length: u64) -> Option<u64> {
    (cursor < log_length).then(|| log_length.min(cursor.saturating_add(PAGE_BLOCKS)))
}

/// Validate exact direct-ledger coverage, then conservatively check every
/// ICRC-1/2 transfer against the payout's loose account/amount tuple. Any
/// intersecting archive delegation is inconclusive and stays held.
pub fn scan_page(
    start: u64,
    end: u64,
    snapshot_log_length: u64,
    source: Principal,
    recipient: Principal,
    amount_raw: u64,
    history: GetBlocksResult,
) -> PayoutPageResult {
    let Some(length) = end.checked_sub(start) else {
        return PayoutPageResult::Incomplete;
    };
    if length == 0
        || length > PAGE_BLOCKS
        || end > snapshot_log_length
        || history
            .log_length
            .0
            .to_u64()
            .is_none_or(|n| n < snapshot_log_length)
        || history.blocks.len() > PAGE_BLOCKS as usize
        || history.archived_blocks.len() > MAX_ARCHIVE_DESCRIPTORS
    {
        return PayoutPageResult::Incomplete;
    }

    let mut seen = BTreeSet::new();
    let mut candidate = false;
    if !inspect_blocks(
        &history.blocks,
        start,
        end,
        None,
        source,
        recipient,
        amount_raw,
        &mut seen,
        &mut candidate,
    ) {
        return PayoutPageResult::Incomplete;
    }

    // The ledger authenticates these descriptors, but this canister has no
    // cryptographic proof that a separate archive's returned blocks belong to
    // the ledger's history. Until an archive trust list or chained proof is
    // available, any requested range delegated to an archive stays held.
    for archive in &history.archived_blocks {
        if match clipped_requests(archive, start, end) {
            Ok(ranges) => !ranges.is_empty(),
            Err(()) => true,
        } {
            return PayoutPageResult::Incomplete;
        }
    }

    if seen.len() as u64 != length || (start..end).any(|i| !seen.contains(&i)) {
        return PayoutPageResult::Incomplete;
    }
    if candidate {
        PayoutPageResult::Candidate
    } else {
        PayoutPageResult::CoveredAbsent
    }
}

/// Advance one owner-authorized page, or commit a fresh nonce only after the
/// complete post-dispatch prefix has been covered with no loose tuple match.
pub async fn advance_owner_rearm(
    operation_id: u128,
    caller: Principal,
    operator_request: bool,
) -> Result<PayoutRearmProgress, String> {
    let now = ic_cdk::api::time();
    let initial = crate::state::read_state(|state| state.get_pending_payout(operation_id));
    let Some((_, mut row)) = initial else {
        return Err("pending payout no longer exists".into());
    };
    let (developer, stability_pool, liquidation_bot) = crate::state::read_state(|state| {
        (
            state.developer_principal,
            state.stability_pool_canister,
            state.liquidation_bot_principal,
        )
    });
    if !rearm_actor_authorized(
        row.owner,
        caller,
        developer,
        stability_pool,
        liquidation_bot,
        operator_request,
    ) {
        return Err("caller is neither the payout owner nor an authorized canister-recovery operator".into());
    }
    if row.history_candidate_seen {
        return Ok(PayoutRearmProgress::CandidateHeld);
    }
    if !eligible(&row) {
        return Ok(PayoutRearmProgress::UnsupportedHeld);
    }
    if !crate::state::mutate_state(|state| state.claim_payout_history_scan_slot(now)) {
        return Ok(PayoutRearmProgress::Scanning);
    }
    let ledger = row.ledger.expect("eligible row has pinned ledger");
    let start_index = row
        .history_start_index
        .expect("eligible row has pre-dispatch log boundary");
    let scan = match row.history_scan.clone() {
        Some(scan) if scan_matches_row(&scan, operation_id, &row) => scan,
        Some(_) => return Ok(PayoutRearmProgress::UnsupportedHeld),
        None => {
            let request = vec![GetBlocksRequest {
                start: Nat::from(start_index),
                length: Nat::from(1u64),
            }];
            let result: Result<(GetBlocksResult,), _> =
                ic_cdk::call(ledger, "icrc3_get_blocks", (request,)).await;
            let Some(snapshot_log_length) = result
                .ok()
                .and_then(|(response,)| response.log_length.0.to_u64())
            else {
                return Ok(PayoutRearmProgress::UnsupportedHeld);
            };
            if snapshot_log_length < start_index {
                return Ok(PayoutRearmProgress::UnsupportedHeld);
            }
            if !history_span_within_budget(start_index, snapshot_log_length) {
                return Ok(PayoutRearmProgress::UnsupportedHeld);
            }
            let scan = crate::state::PendingPayoutHistoryScan {
                operation_id,
                payout_kind: row.payout_kind,
                ledger,
                owner: row.owner,
                amount_raw: row.transfer_amount_raw.unwrap(),
                attempt_nonce: row.op_nonce,
                start_index,
                snapshot_log_length,
                next_index: start_index,
            };
            let stored = crate::state::mutate_state(|state| {
                store_initial_history_scan_in_state(
                    state,
                    operation_id,
                    &row,
                    &scan,
                    caller,
                    operator_request,
                )
            });
            if !stored {
                return Ok(PayoutRearmProgress::UnsupportedHeld);
            }
            row.history_log_length = Some(snapshot_log_length);
            row.history_cursor = start_index;
            row.history_scan = Some(scan.clone());
            scan
        }
    };

    if scan.next_index == scan.snapshot_log_length {
        return commit_rearm(operation_id, caller, row, scan, now, operator_request);
    }
    let Some(end) = next_page_end(scan.next_index, scan.snapshot_log_length) else {
        return Ok(PayoutRearmProgress::UnsupportedHeld);
    };
    let request = vec![GetBlocksRequest {
        start: Nat::from(scan.next_index),
        length: Nat::from(end - scan.next_index),
    }];
    let response: Result<(GetBlocksResult,), _> =
        ic_cdk::call(ledger, "icrc3_get_blocks", (request,)).await;
    let Ok((history,)) = response else {
        discard_incomplete_scan(operation_id, &row, &scan, caller, operator_request);
        return Ok(PayoutRearmProgress::UnsupportedHeld);
    };
    let source = ic_cdk::id();
    let page_result = scan_page(
        scan.next_index,
        end,
        scan.snapshot_log_length,
        source,
        row.owner,
        scan.amount_raw,
        history,
    );
    match page_result {
        PayoutPageResult::Candidate => {
            let marked = crate::state::mutate_state(|state| {
                mark_history_candidate_seen_in_state(
                    state, operation_id, &row, &scan, caller, operator_request,
                )
            });
            Ok(if marked {
                PayoutRearmProgress::CandidateHeld
            } else {
                PayoutRearmProgress::UnsupportedHeld
            })
        }
        PayoutPageResult::Incomplete => {
            discard_incomplete_scan(operation_id, &row, &scan, caller, operator_request);
            Ok(PayoutRearmProgress::UnsupportedHeld)
        }
        PayoutPageResult::CoveredAbsent => {
            let advanced = crate::state::mutate_state(|state| {
                advance_history_scan_in_state(
                    state, operation_id, &row, &scan, end, caller, operator_request,
                )
            });
            if !advanced {
                return Ok(PayoutRearmProgress::UnsupportedHeld);
            }
            if end == scan.snapshot_log_length {
                let mut complete = scan;
                complete.next_index = end;
                row.history_cursor = end;
                if let Some(stored) = row.history_scan.as_mut() {
                    stored.next_index = end;
                }
                commit_rearm(operation_id, caller, row, complete, now, operator_request)
            } else {
                Ok(PayoutRearmProgress::Scanning)
            }
        }
    }
}

fn rearm_callback_authorized(
    state: &crate::state::State,
    operation_id: u128,
    expected_row: &crate::state::PendingMarginTransfer,
    caller: Principal,
    operator_request: bool,
) -> bool {
    state
        .get_pending_payout(operation_id)
        .is_some_and(|(_, current)| {
            current == *expected_row
                && current.operation_id == operation_id
                && eligible(&current)
                && rearm_actor_authorized(
                    current.owner,
                    caller,
                    state.developer_principal,
                    state.stability_pool_canister,
                    state.liquidation_bot_principal,
                    operator_request,
                )
        })
}

fn rearm_actor_authorized(
    owner: Principal,
    caller: Principal,
    developer: Principal,
    stability_pool: Option<Principal>,
    liquidation_bot: Option<Principal>,
    operator_request: bool,
) -> bool {
    if operator_request {
        recovery_operator_authorized(
            owner, caller, developer, stability_pool, liquidation_bot,
        )
    } else {
        recovery_actor_authorized(owner, caller, developer, stability_pool, liquidation_bot)
    }
}

fn initial_scan_matches_row(
    scan: &crate::state::PendingPayoutHistoryScan,
    operation_id: u128,
    row: &crate::state::PendingMarginTransfer,
) -> bool {
    let Some(start_index) = row.history_start_index else {
        return false;
    };
    scan.operation_id == operation_id
        && row.operation_id == operation_id
        && scan.payout_kind == row.payout_kind
        && row.ledger == Some(scan.ledger)
        && scan.owner == row.owner
        && row.transfer_amount_raw == Some(scan.amount_raw)
        && scan.attempt_nonce == row.op_nonce
        && scan.start_index == start_index
        && scan.next_index == start_index
        && history_span_within_budget(scan.start_index, scan.snapshot_log_length)
}

fn store_initial_history_scan_in_state(
    state: &mut crate::state::State,
    operation_id: u128,
    expected_row: &crate::state::PendingMarginTransfer,
    scan: &crate::state::PendingPayoutHistoryScan,
    caller: Principal,
    operator_request: bool,
) -> bool {
    if !rearm_callback_authorized(
        state, operation_id, expected_row, caller, operator_request,
    )
        || expected_row.history_scan.is_some()
        || !initial_scan_matches_row(scan, operation_id, expected_row)
    {
        return false;
    }
    state.mutate_pending_payout(operation_id, |current| {
        current.history_log_length = Some(scan.snapshot_log_length);
        current.history_cursor = scan.start_index;
        current.history_scan = Some(scan.clone());
    });
    true
}

fn mark_history_candidate_seen_in_state(
    state: &mut crate::state::State,
    operation_id: u128,
    expected_row: &crate::state::PendingMarginTransfer,
    scan: &crate::state::PendingPayoutHistoryScan,
    caller: Principal,
    operator_request: bool,
) -> bool {
    let authorized = state
        .get_pending_payout(operation_id)
        .is_some_and(|(_, row)| {
            row == *expected_row
                && row.operation_id == operation_id
                && eligible(&row)
                && rearm_actor_authorized(
                    row.owner,
                    caller,
                    state.developer_principal,
                    state.stability_pool_canister,
                    state.liquidation_bot_principal,
                    operator_request,
                )
                && scan_matches_row(scan, operation_id, &row)
                && row.history_scan.as_ref() == Some(scan)
        });
    if !authorized {
        return false;
    }
    state.mutate_pending_payout(operation_id, |row| row.history_candidate_seen = true);
    true
}

fn advance_history_scan_in_state(
    state: &mut crate::state::State,
    operation_id: u128,
    expected_row: &crate::state::PendingMarginTransfer,
    scan: &crate::state::PendingPayoutHistoryScan,
    end: u64,
    caller: Principal,
    operator_request: bool,
) -> bool {
    let authorized = state
        .get_pending_payout(operation_id)
        .is_some_and(|(_, row)| {
            row == *expected_row
                && row.operation_id == operation_id
                && eligible(&row)
                && rearm_actor_authorized(
                    row.owner,
                    caller,
                    state.developer_principal,
                    state.stability_pool_canister,
                    state.liquidation_bot_principal,
                    operator_request,
                )
                && scan_matches_row(scan, operation_id, &row)
                && row.history_scan.as_ref() == Some(scan)
                && end == next_page_end(scan.next_index, scan.snapshot_log_length).unwrap_or(0)
        });
    if !authorized {
        return false;
    }
    state.mutate_pending_payout(operation_id, |current| {
        if let Some(stored) = current.history_scan.as_mut() {
            stored.next_index = end;
        }
        current.history_cursor = end;
    });
    true
}

fn discard_incomplete_scan(
    operation_id: u128,
    expected_row: &crate::state::PendingMarginTransfer,
    scan: &crate::state::PendingPayoutHistoryScan,
    caller: Principal,
    operator_request: bool,
) {
    crate::state::mutate_state(|state| {
        discard_incomplete_scan_in_state(
            state, operation_id, expected_row, scan, caller, operator_request,
        )
    });
}

fn discard_incomplete_scan_in_state(
    state: &mut crate::state::State,
    operation_id: u128,
    expected_row: &crate::state::PendingMarginTransfer,
    scan: &crate::state::PendingPayoutHistoryScan,
    caller: Principal,
    operator_request: bool,
) -> bool {
    if rearm_callback_authorized(state, operation_id, expected_row, caller, operator_request)
        && expected_row.history_scan.as_ref() == Some(scan)
        && scan_matches_row(scan, operation_id, expected_row)
    {
        state.mutate_pending_payout(operation_id, |current| {
            current.history_scan = None;
            current.history_log_length = None;
            current.history_cursor = 0;
        });
        true
    } else {
        false
    }
}

fn eligible(row: &crate::state::PendingMarginTransfer) -> bool {
    row.rearm_schema_version == 1
        && row.held_for_manual_retry
        && row.reconciliation_required
        && row.too_old_confirmed
        && !row.in_flight
        && row.op_nonce != 0
        && row.history_start_index.is_some()
        && row.ledger.is_some()
        && row.transfer_amount_raw.is_some_and(|amount| amount > 0)
        && row.no_effect_proof.is_none()
        && !row.history_candidate_seen
}

fn scan_matches_row(
    scan: &crate::state::PendingPayoutHistoryScan,
    operation_id: u128,
    row: &crate::state::PendingMarginTransfer,
) -> bool {
    scan.operation_id == operation_id
        && row.operation_id == operation_id
        && scan.payout_kind == row.payout_kind
        && row.ledger == Some(scan.ledger)
        && scan.owner == row.owner
        && row.transfer_amount_raw == Some(scan.amount_raw)
        && scan.attempt_nonce == row.op_nonce
        && row.history_start_index == Some(scan.start_index)
        && history_span_within_budget(scan.start_index, scan.snapshot_log_length)
        && scan.start_index <= scan.next_index
        && scan.next_index <= scan.snapshot_log_length
}

fn history_span_within_budget(start_index: u64, snapshot_log_length: u64) -> bool {
    snapshot_log_length
        .checked_sub(start_index)
        .is_some_and(|span| span <= MAX_REARM_HISTORY_BLOCKS)
}

fn commit_rearm(
    operation_id: u128,
    caller: Principal,
    expected_row: crate::state::PendingMarginTransfer,
    scan: crate::state::PendingPayoutHistoryScan,
    now: u64,
    operator_request: bool,
) -> Result<PayoutRearmProgress, String> {
    let committed = crate::state::mutate_state(|state| {
        commit_rearm_in_state(
            state,
            operation_id,
            caller,
            expected_row,
            scan,
            now,
            operator_request,
        )
    });
    Ok(if committed {
        PayoutRearmProgress::Rearmed
    } else {
        PayoutRearmProgress::UnsupportedHeld
    })
}

fn commit_rearm_in_state(
    state: &mut crate::state::State,
    operation_id: u128,
    caller: Principal,
    expected_row: crate::state::PendingMarginTransfer,
    scan: crate::state::PendingPayoutHistoryScan,
    now: u64,
    operator_request: bool,
) -> bool {
    let Some((_, row)) = state.get_pending_payout(operation_id) else {
        return false;
    };
    if row != expected_row
        || !rearm_callback_authorized(
            state,
            operation_id,
            &expected_row,
            caller,
            operator_request,
        )
        || !scan_matches_row(&scan, operation_id, &row)
        || scan.next_index != scan.snapshot_log_length
        || row.history_scan.as_ref() != Some(&scan)
    {
        return false;
    }
    let mut new_nonce = state.next_op_nonce_at(now);
    while new_nonce == 0 || new_nonce == row.op_nonce {
        new_nonce = state.next_op_nonce_at(now);
    }
    crate::event::record_pending_payout_rearmed(
        state,
        crate::state::PendingPayoutNoEffectProof {
            operation_id,
            payout_kind: row.payout_kind,
            ledger: scan.ledger,
            owner: row.owner,
            amount_raw: scan.amount_raw,
            old_attempt_nonce: scan.attempt_nonce,
            new_attempt_nonce: new_nonce,
            start_index: scan.start_index,
            snapshot_log_length: scan.snapshot_log_length,
            complete_prefix: true,
            verified_at_ns: now,
        },
    )
}

fn inspect_blocks(
    blocks: &[BlockWithId],
    start: u64,
    end: u64,
    requested: Option<&[GetBlocksRequest]>,
    source: Principal,
    recipient: Principal,
    amount_raw: u64,
    seen: &mut BTreeSet<u64>,
    candidate: &mut bool,
) -> bool {
    for block in blocks {
        let Some(index) = block.id.0.to_u64() else {
            return false;
        };
        if index < start
            || index >= end
            || requested.is_some_and(|ranges| !ranges.iter().any(|r| covers(r, index)))
            || !seen.insert(index)
        {
            return false;
        }
        match transfer_candidate(&block.block, source, recipient, amount_raw) {
            Some(true) => *candidate = true,
            Some(false) => {}
            None => return false,
        }
    }
    true
}

/// `None` means the block cannot safely be classified; `Some(true)` means a
/// same-source/destination/amount transfer could be the attempted payout.
fn transfer_candidate(
    block: &ICRC3Value,
    source: Principal,
    recipient: Principal,
    amount_raw: u64,
) -> Option<bool> {
    let decoded = crate::icrc3_proof::decode_block(block).ok()?;
    let ICRC3Value::Map(fields) = block else {
        return None;
    };
    let known_type = match fields.get("btype") {
        Some(ICRC3Value::Text(kind)) => matches!(
            kind.as_str(),
            "1mint" | "1burn" | "1xfer" | "2xfer" | "1approve" | "2approve"
        ),
        Some(_) => false,
        None => matches!(decoded.op.as_str(), "mint" | "burn" | "xfer" | "approve"),
    };
    if !known_type {
        return None;
    }
    if decoded.op != "xfer" {
        return Some(false);
    }
    let from = decoded.from?;
    let to = decoded.to?;
    Some(
        is_default_account(from, source)
            && is_default_account(to, recipient)
            && decoded.amount == amount_raw as u128,
    )
}

fn is_default_account(account: Account, owner: Principal) -> bool {
    account.owner == owner
        && account
            .subaccount
            .is_none_or(|subaccount| subaccount == [0; 32])
}

fn clipped_requests(
    archive: &ArchivedBlocks,
    start: u64,
    end: u64,
) -> Result<Vec<GetBlocksRequest>, ()> {
    if archive.args.is_empty() || archive.args.len() > MAX_ARCHIVE_RANGES {
        return Err(());
    }
    let mut ranges = Vec::new();
    for advertised in &archive.args {
        let Some(a_start) = advertised.start.0.to_u64() else {
            return Err(());
        };
        let Some(a_length) = advertised.length.0.to_u64() else {
            return Err(());
        };
        let Some(a_end) = a_start.checked_add(a_length) else {
            return Err(());
        };
        let clipped_start = start.max(a_start);
        let clipped_end = end.min(a_end);
        if clipped_start < clipped_end {
            ranges.push(GetBlocksRequest {
                start: Nat::from(clipped_start),
                length: Nat::from(clipped_end - clipped_start),
            });
        }
    }
    Ok(ranges)
}

fn covers(request: &GetBlocksRequest, index: u64) -> bool {
    let (Some(start), Some(length)) = (request.start.0.to_u64(), request.length.0.to_u64()) else {
        return false;
    };
    start <= index && start.checked_add(length).is_some_and(|end| index < end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use icrc_ledger_types::icrc3::archive::QueryArchiveFn;

    fn pending_row() -> crate::state::PendingMarginTransfer {
        crate::state::PendingMarginTransfer {
            vault_id: 7,
            operation_id: 44,
            payout_kind: crate::state::PendingPayoutKind::Margin,
            owner: Principal::from_slice(&[2]),
            margin: crate::numeric::ICP::new(100),
            collateral_type: Principal::from_slice(&[3]),
            retry_count: 0,
            op_nonce: 55,
            ledger: Some(Principal::from_slice(&[4])),
            transfer_amount_raw: Some(90),
            held_for_manual_retry: false,
            reconciliation_required: false,
            in_flight: false,
            too_old_confirmed: false,
            history_start_index: None,
            bind_gross_fee: false, rearm_schema_version: 1,
            history_scan: None,
            history_candidate_seen: false,
            no_effect_proof: None,
            history_log_length: None,
            history_cursor: 0,
            min_net_collateral_raw: None,
        }
    }

    fn held_rearm_row() -> crate::state::PendingMarginTransfer {
        let mut row = pending_row();
        row.held_for_manual_retry = true;
        row.reconciliation_required = true;
        row.too_old_confirmed = true;
        row.history_start_index = Some(10);
        row
    }

    fn rearm_scan(
        row: &crate::state::PendingMarginTransfer,
        snapshot_log_length: u64,
        next_index: u64,
    ) -> crate::state::PendingPayoutHistoryScan {
        crate::state::PendingPayoutHistoryScan {
            operation_id: row.operation_id,
            payout_kind: row.payout_kind,
            ledger: row.ledger.unwrap(),
            owner: row.owner,
            amount_raw: row.transfer_amount_raw.unwrap(),
            attempt_nonce: row.op_nonce,
            start_index: row.history_start_index.unwrap(),
            snapshot_log_length,
            next_index,
        }
    }

    fn operator_rearm_state(
        mut row: crate::state::PendingMarginTransfer,
        scan: Option<crate::state::PendingPayoutHistoryScan>,
    ) -> (
        crate::state::State,
        crate::state::PendingMarginTransfer,
        Principal,
    ) {
        let developer = Principal::from_slice(&[9]);
        if let Some(scan) = scan {
            row.history_log_length = Some(scan.snapshot_log_length);
            row.history_cursor = scan.next_index;
            row.history_scan = Some(scan);
        }
        let mut state = crate::state::State::default();
        state.developer_principal = developer;
        state.stability_pool_canister = Some(row.owner);
        state.insert_pending_payout(row.clone());
        (state, row, developer)
    }

    fn block(index: u64, value: ICRC3Value) -> BlockWithId {
        BlockWithId {
            id: Nat::from(index),
            block: value,
        }
    }

    fn response(log_length: u64, blocks: Vec<BlockWithId>) -> GetBlocksResult {
        GetBlocksResult {
            log_length: Nat::from(log_length),
            blocks,
            archived_blocks: vec![],
        }
    }

    fn reserve_payout() -> crate::state::ThreeUsdReserveCollateralPayout {
        let backend = Principal::from_slice(&[4]);
        let pool = Principal::from_slice(&[2]);
        let nonce = 55;
        crate::state::ThreeUsdReserveCollateralPayout {
            operation_id: 44,
            op_nonce: nonce,
            collateral_type: Principal::from_slice(&[4]),
            ledger: Principal::from_slice(&[4]),
            source: Account { owner: backend, subaccount: None },
            destination: Account { owner: pool, subaccount: None },
            gross_e8s: 100,
            net_e8s: 90,
            expected_fee_e8s: 10,
            memo: crate::management::nonce_to_memo(nonce).0.as_slice().try_into().unwrap(),
            created_at_time_ns: crate::management::nonce_to_created_at_time(nonce),
            fee_arg_e8s: Some(10),
            candidate_block_index: None,
            observed_fee_e8s: None,
            rearmed_attempts: Vec::new(),
        }
    }

    fn exact_reserve_block(payout: &crate::state::ThreeUsdReserveCollateralPayout) -> ICRC3Value {
        let mut block = crate::icrc3_proof::make_test_transfer_block(
            payout.source.clone(), payout.destination.clone(), payout.net_e8s,
            &payout.memo, true,
        );
        let ICRC3Value::Map(fields) = &mut block else { panic!("block is map") };
        fields.insert("btype".into(), ICRC3Value::Text("1xfer".into()));
        let Some(ICRC3Value::Map(tx)) = fields.get_mut("tx") else { panic!("tx is map") };
        tx.insert("ts".into(), ICRC3Value::Nat(Nat::from(payout.created_at_time_ns)));
        tx.insert("fee".into(), ICRC3Value::Nat(Nat::from(payout.expected_fee_e8s)));
        block
    }

    fn xfer(source: Principal, recipient: Principal, amount: u64) -> ICRC3Value {
        crate::icrc3_proof::make_test_transfer_block(
            Account {
                owner: source,
                subaccount: None,
            },
            Account {
                owner: recipient,
                subaccount: None,
            },
            amount,
            &[1, 2, 3],
            true,
        )
    }

    #[test]
    fn any_same_tuple_transfer_is_a_candidate_even_without_optional_identity_fields() {
        let source = Principal::from_slice(&[1]);
        let recipient = Principal::from_slice(&[2]);
        let mut block = xfer(source, recipient, 55);
        let ICRC3Value::Map(fields) = &mut block else {
            panic!("test block is a map")
        };
        let Some(ICRC3Value::Map(tx)) = fields.get_mut("tx") else {
            panic!("test block has tx map")
        };
        tx.remove("memo");
        tx.remove("ts");
        assert_eq!(
            transfer_candidate(&block, source, recipient, 55),
            Some(true)
        );
    }

    #[test]
    fn unrelated_tuple_is_absent_but_unknown_block_type_is_incomplete() {
        let source = Principal::from_slice(&[1]);
        let recipient = Principal::from_slice(&[2]);
        assert_eq!(
            transfer_candidate(&xfer(source, recipient, 56), source, recipient, 55),
            Some(false)
        );

        let mut unknown = xfer(source, recipient, 56);
        let ICRC3Value::Map(fields) = &mut unknown else {
            panic!("test block is a map")
        };
        fields.insert("btype".into(), ICRC3Value::Text("9xfer".into()));
        assert_eq!(transfer_candidate(&unknown, source, recipient, 55), None);
    }

    #[test]
    fn zero_subaccount_is_equivalent_to_default_account() {
        let source = Principal::from_slice(&[1]);
        let recipient = Principal::from_slice(&[2]);
        let mut block = xfer(source, recipient, 55);
        let ICRC3Value::Map(fields) = &mut block else {
            panic!("test block is a map")
        };
        let Some(ICRC3Value::Map(tx)) = fields.get_mut("tx") else {
            panic!("test block has tx map")
        };
        for key in ["from", "to"] {
            let Some(ICRC3Value::Array(account)) = tx.get_mut(key) else {
                panic!("test account is an array")
            };
            account.push(ICRC3Value::Blob(vec![0; 32].into()));
        }
        assert_eq!(
            transfer_candidate(&block, source, recipient, 55),
            Some(true)
        );
    }

    #[test]
    fn page_requires_exact_contiguous_coverage() {
        let source = Principal::from_slice(&[1]);
        let recipient = Principal::from_slice(&[2]);
        let absent = scan_page(
            10,
            12,
            12,
            source,
            recipient,
            55,
            response(
                12,
                vec![
                    block(10, xfer(source, recipient, 56)),
                    block(11, xfer(source, recipient, 57)),
                ],
            ),
        );
        assert_eq!(absent, PayoutPageResult::CoveredAbsent);

        let gap = scan_page(
            10,
            12,
            12,
            source,
            recipient,
            55,
            response(12, vec![block(10, xfer(source, recipient, 56))]),
        );
        assert_eq!(gap, PayoutPageResult::Incomplete);
    }

    #[test]
    fn archive_range_outside_page_does_not_block_direct_scan() {
        let source = Principal::from_slice(&[1]);
        let recipient = Principal::from_slice(&[2]);
        let archive_id = Principal::from_slice(&[3]);
        let archive = ArchivedBlocks {
            args: vec![GetBlocksRequest {
                start: Nat::from(12u64),
                length: Nat::from(1u64),
            }],
            callback: QueryArchiveFn::new(archive_id, "archive_blocks_v2"),
        };
        let history = GetBlocksResult {
            log_length: Nat::from(13u64),
            blocks: vec![block(10, xfer(source, recipient, 56))],
            archived_blocks: vec![archive],
        };
        let gap = scan_page(10, 11, 11, source, recipient, 55, history);
        assert_eq!(gap, PayoutPageResult::CoveredAbsent);
    }

    #[test]
    fn forged_gap_free_archive_data_is_rejected_without_calling_archive() {
        let source = Principal::from_slice(&[1]);
        let recipient = Principal::from_slice(&[2]);
        let archived_blocks = vec![ArchivedBlocks {
            args: vec![GetBlocksRequest {
                start: Nat::from(10u64),
                length: Nat::from(1u64),
            }],
            callback: QueryArchiveFn::new(Principal::from_slice(&[9]), "get_blocks"),
        }];
        let history = GetBlocksResult {
            log_length: Nat::from(11u64),
            blocks: vec![],
            archived_blocks,
        };
        let result = scan_page(10, 11, 11, source, recipient, 55, history);
        assert_eq!(result, PayoutPageResult::Incomplete);
    }

    #[test]
    fn dispatch_preflight_revalidates_the_locked_attempt_after_await() {
        let expected = pending_row();
        let mut current = expected;
        current.in_flight = true;
        assert!(dispatch_boundary_matches(44, expected, Some(current)));

        let mut changed_nonce = current;
        changed_nonce.op_nonce += 1;
        assert!(!dispatch_boundary_matches(
            44,
            expected,
            Some(changed_nonce)
        ));
        let mut changed_ledger = current;
        changed_ledger.ledger = Some(Principal::from_slice(&[5]));
        assert!(!dispatch_boundary_matches(
            44,
            expected,
            Some(changed_ledger)
        ));
        let mut changed_owner = current;
        changed_owner.owner = Principal::from_slice(&[6]);
        assert!(!dispatch_boundary_matches(
            44,
            expected,
            Some(changed_owner)
        ));
        let mut changed_amount = current;
        changed_amount.transfer_amount_raw = Some(91);
        assert!(!dispatch_boundary_matches(
            44,
            expected,
            Some(changed_amount)
        ));
        let mut concurrently_held = current;
        concurrently_held.held_for_manual_retry = true;
        assert!(!dispatch_boundary_matches(
            44,
            expected,
            Some(concurrently_held)
        ));
        let mut unlocked = current;
        unlocked.in_flight = false;
        assert!(!dispatch_boundary_matches(44, expected, Some(unlocked)));
        assert!(!dispatch_boundary_matches(44, expected, None));
    }

    #[test]
    fn stale_preflight_failure_does_not_hold_a_replacement_attempt() {
        let expected = pending_row();
        let mut replacement = expected;
        replacement.in_flight = true;
        replacement.op_nonce += 1;
        replacement.retry_count += 1;
        let mut state = crate::state::State::default();
        state.insert_pending_payout(replacement);

        assert!(!hold_failed_dispatch_preflight_in_state(
            &mut state,
            expected.operation_id,
            expected
        ));
        let (_, current) = state.get_pending_payout(expected.operation_id).unwrap();
        assert_eq!(current.op_nonce, replacement.op_nonce);
        assert!(current.in_flight);
        assert!(!current.held_for_manual_retry);
        assert!(!current.reconciliation_required);

        let mut same_attempt = expected;
        same_attempt.in_flight = true;
        let mut state = crate::state::State::default();
        state.insert_pending_payout(same_attempt);
        assert!(hold_failed_dispatch_preflight_in_state(
            &mut state,
            expected.operation_id,
            expected
        ));
        let (_, held) = state.get_pending_payout(expected.operation_id).unwrap();
        assert!(!held.in_flight);
        assert!(held.held_for_manual_retry);
        assert!(held.reconciliation_required);
    }

    #[test]
    fn legacy_rows_and_rows_without_pre_dispatch_boundary_cannot_rearm() {
        let mut row = pending_row();
        row.held_for_manual_retry = true;
        row.reconciliation_required = true;
        row.too_old_confirmed = true;
        assert!(!eligible(&row), "missing lower boundary must fail closed");
        row.history_start_index = Some(10);
        assert!(eligible(&row));
        row.rearm_schema_version = 0;
        assert!(
            !eligible(&row),
            "legacy row cannot be opted in by migration"
        );
    }

    #[test]
    fn developer_may_recover_canister_owned_payout_rows_only() {
        let developer = Principal::from_slice(&[9]);
        let unrelated = Principal::from_slice(&[10]);
        let stability_pool = Principal::from_slice(&[2]);
        let liquidation_bot = Principal::from_slice(&[3]);
        let ordinary_user = Principal::from_slice(&[5]);
        assert!(recovery_actor_authorized(
            stability_pool, developer, developer, Some(stability_pool), Some(liquidation_bot),
        ));
        assert!(recovery_actor_authorized(
            liquidation_bot, developer, developer, Some(stability_pool), Some(liquidation_bot),
        ));
        assert!(recovery_actor_authorized(
            ordinary_user, ordinary_user, developer, Some(stability_pool), Some(liquidation_bot),
        ));
        assert!(!recovery_actor_authorized(
            ordinary_user, developer, developer, Some(stability_pool), Some(liquidation_bot),
        ), "developer cannot recover an ordinary user's payout");
        assert!(!recovery_actor_authorized(
            stability_pool, unrelated, developer, Some(stability_pool), Some(liquidation_bot),
        ));
        assert!(!recovery_actor_authorized(
            stability_pool,
            Principal::anonymous(),
            developer,
            Some(stability_pool),
            Some(liquidation_bot),
        ));
        assert!(!recovery_actor_authorized(
            ordinary_user, developer, developer, None, None,
        ), "unconfigured canister owners do not receive operator recovery");
    }

    #[test]
    fn retry_cap_does_not_block_too_old_history_proof_but_does_not_create_proof() {
        let mut row = pending_row();
        row.held_for_manual_retry = true;
        row.reconciliation_required = true;
        row.retry_count = crate::MAX_PENDING_RETRIES;
        row.too_old_confirmed = false;
        row.history_start_index = Some(10);
        assert!(!eligible(&row), "retry-cap disposition alone is not no-effect proof");
        row.too_old_confirmed = true;
        assert!(eligible(&row), "typed TooOld may enter bounded history proof even at cap");
    }

    #[test]
    fn snapshot_callback_does_not_persist_after_operator_revocation() {
        let row = held_rearm_row();
        let scan = rearm_scan(&row, 12, 10);
        let (mut state, row, _) = operator_rearm_state(row, None);
        state.developer_principal = row.owner;
        let developer = row.owner;
        let before = state.get_pending_payout(row.operation_id);
        state.developer_principal = Principal::from_slice(&[8]);

        assert!(!store_initial_history_scan_in_state(
            &mut state,
            row.operation_id,
            &row,
            &scan,
            developer,
            true,
        ));
        assert_eq!(state.get_pending_payout(row.operation_id), before);
    }

    #[test]
    fn candidate_callback_does_not_poison_row_after_owner_registration_changes() {
        let row = held_rearm_row();
        let scan = rearm_scan(&row, 12, 10);
        let (mut state, row, developer) = operator_rearm_state(row, Some(scan.clone()));
        let before = state.get_pending_payout(row.operation_id);
        state.stability_pool_canister = Some(Principal::from_slice(&[8]));

        assert!(!mark_history_candidate_seen_in_state(
            &mut state,
            row.operation_id,
            &row,
            &scan,
            developer,
            true,
        ));
        assert_eq!(state.get_pending_payout(row.operation_id), before);
        assert!(!state.get_pending_payout(row.operation_id).unwrap().1.in_flight);
    }

    #[test]
    fn absent_page_callback_does_not_advance_after_exact_row_changes() {
        let row = held_rearm_row();
        let scan = rearm_scan(&row, 12, 10);
        let (mut state, row, developer) = operator_rearm_state(row, Some(scan.clone()));
        state.mutate_pending_payout(row.operation_id, |current| {
            current.collateral_type = Principal::from_slice(&[7]);
        });
        let before = state.get_pending_payout(row.operation_id);

        assert!(!advance_history_scan_in_state(
            &mut state,
            row.operation_id,
            &row,
            &scan,
            12,
            developer,
            true,
        ));
        assert_eq!(state.get_pending_payout(row.operation_id), before);
    }

    #[test]
    fn incomplete_callback_preserves_resumable_scan_after_operator_revocation() {
        let row = held_rearm_row();
        let scan = rearm_scan(&row, 12, 10);
        let (mut state, row, developer) = operator_rearm_state(row, Some(scan.clone()));
        let before = state.get_pending_payout(row.operation_id);
        state.developer_principal = Principal::from_slice(&[8]);

        assert!(!discard_incomplete_scan_in_state(
            &mut state,
            row.operation_id,
            &row,
            &scan,
            developer,
            true,
        ));
        assert_eq!(state.get_pending_payout(row.operation_id), before);
    }

    #[test]
    fn final_rearm_callback_does_not_commit_after_operator_revocation() {
        let row = held_rearm_row();
        let scan = rearm_scan(&row, 12, 12);
        let (mut state, mut row, developer) = operator_rearm_state(row, Some(scan.clone()));
        row.history_cursor = 12;
        let before = state.get_pending_payout(row.operation_id);
        state.developer_principal = Principal::from_slice(&[8]);

        assert!(!commit_rearm_in_state(
            &mut state,
            row.operation_id,
            developer,
            row,
            scan,
            100,
            true,
        ));
        assert_eq!(state.get_pending_payout(row.operation_id), before);
    }

    #[test]
    fn full_history_scan_has_a_per_attempt_work_cap() {
        assert!(history_span_within_budget(10, 10_010));
        assert!(!history_span_within_budget(10, 10_011));
        assert!(!history_span_within_budget(11, 10));
    }

    #[test]
    fn aggregate_history_scan_quota_limits_repeat_page_fetches() {
        let mut state = crate::state::State::default();
        for _ in 0..12 {
            assert!(state.claim_payout_history_scan_slot(1_000));
        }
        assert!(!state.claim_payout_history_scan_slot(1_000));
        assert!(state.claim_payout_history_scan_slot(60_000_001_000));
    }

    #[test]
    fn reserve_candidate_requires_exact_icrc1_tuple_and_fee_presence() {
        let payout = reserve_payout();
        assert_eq!(
            exact_reserve_candidate_page(10, 11, 11, &payout, payout.op_nonce,
                response(11, vec![block(10, exact_reserve_block(&payout))])),
            Some(vec![10]),
        );
        let mut wrong_memo = exact_reserve_block(&payout);
        let ICRC3Value::Map(fields) = &mut wrong_memo else { panic!("block is map") };
        let Some(ICRC3Value::Map(tx)) = fields.get_mut("tx") else { panic!("tx is map") };
        tx.insert("memo".into(), ICRC3Value::Blob(serde_bytes::ByteBuf::from(vec![9; 16])));
        assert_eq!(exact_reserve_candidate_page(10, 11, 11, &payout, payout.op_nonce,
            response(11, vec![block(10, wrong_memo)])), Some(vec![]));
        let mut no_fee = exact_reserve_block(&payout);
        let ICRC3Value::Map(fields) = &mut no_fee else { panic!("block is map") };
        let Some(ICRC3Value::Map(tx)) = fields.get_mut("tx") else { panic!("tx is map") };
        tx.remove("fee");
        assert_eq!(exact_reserve_candidate_page(10, 11, 11, &payout, payout.op_nonce,
            response(11, vec![block(10, no_fee)])), None);
        let mut drifted_fee = exact_reserve_block(&payout);
        let ICRC3Value::Map(fields) = &mut drifted_fee else { panic!("block is map") };
        let Some(ICRC3Value::Map(tx)) = fields.get_mut("tx") else { panic!("tx is map") };
        tx.insert("fee".into(), ICRC3Value::Nat(Nat::from(11u64)));
        assert_eq!(exact_reserve_candidate_page(10, 11, 11, &payout, payout.op_nonce,
            response(11, vec![block(10, drifted_fee)])), None);
        let mut wrong_type = exact_reserve_block(&payout);
        let ICRC3Value::Map(fields) = &mut wrong_type else { panic!("block is map") };
        fields.insert("btype".into(), ICRC3Value::Text("2xfer".into()));
        assert_eq!(exact_reserve_candidate_page(10, 11, 11, &payout, payout.op_nonce,
            response(11, vec![block(10, wrong_type)])), Some(vec![]));
    }

    #[test]
    fn reserve_candidate_page_requires_all_direct_ids_and_rejects_archive_overlap() {
        let payout = reserve_payout();
        assert_eq!(exact_reserve_candidate_page(10, 12, 12, &payout, payout.op_nonce,
            response(12, vec![block(10, exact_reserve_block(&payout))])), None);
        let archived = GetBlocksResult {
            log_length: Nat::from(11u64),
            blocks: vec![],
            archived_blocks: vec![ArchivedBlocks {
                args: vec![GetBlocksRequest { start: Nat::from(10u64), length: Nat::from(1u64) }],
                callback: QueryArchiveFn::new(Principal::from_slice(&[9]), "archive_blocks_v2"),
            }],
        };
        assert_eq!(exact_reserve_candidate_page(10, 11, 11, &payout, payout.op_nonce, archived), None);
    }
}
