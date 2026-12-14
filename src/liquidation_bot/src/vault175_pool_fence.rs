//! First recovery step only: fence the saved ambiguous pool debit, never return
//! collateral or settle/clear a claim. The tombstone deliberately has no reset.
use crate::{
    state::{self, BotClaimJournal, BotClaimJournalStatus, BotState},
    swap,
};
use candid::{CandidType, Nat, Principal};
use icrc_ledger_types::icrc1::account::Account;
use icrc_ledger_types::icrc1::transfer::Memo;
use icrc_ledger_types::icrc2::{
    allowance::{Allowance, AllowanceArgs},
    approve::{ApproveArgs, ApproveError},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const FEE: u64 = 10_000;
const CLAIM_DIGEST: [u8; 32] = [
    0x87, 0xf2, 0xbf, 0x41, 0xd9, 0x7e, 0xad, 0xc6, 0xb5, 0x83, 0xf4, 0xd3, 0xd9, 0x64, 0x55, 0x60,
    0x38, 0x18, 0xa7, 0xa2, 0x39, 0x9b, 0x7a, 0x75, 0x48, 0x92, 0xf3, 0xb2, 0xbf, 0xf0, 0x79, 0x29,
];

#[derive(CandidType, Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum FencePhase {
    Preparing,
    Dispatched,
    ReceiptObserved,
    Ambiguous,
    Rejected,
    AllowanceZeroObserved,
}

#[derive(CandidType, Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Vault175PoolFence {
    pub claim_digest: Vec<u8>,
    pub ledger: Principal,
    pub pool: Principal,
    pub fee_e8s: u64,
    pub expected_allowance: Option<Nat>,
    pub created_at_time: u64,
    pub memo: Vec<u8>,
    pub phase: FencePhase,
    pub block_index: Option<Nat>,
    pub last_error: Option<String>,
}

pub fn blocks_pool_reapproval_or_unpause(fence: Option<&Vault175PoolFence>) -> bool {
    fence.is_some()
}

fn digest(claim: &BotClaimJournal) -> Result<Vec<u8>, String> {
    candid::encode_one(claim)
        .map(|b| Sha256::digest(b).to_vec())
        .map_err(|e| format!("claim fingerprint encoding failed: {e}"))
}
fn p(text: &str) -> Principal {
    Principal::from_text(text).expect("constant principal")
}

fn validate(s: &BotState, expected: &[u8], bot: Principal) -> Result<(), String> {
    let c = s.config.as_ref().ok_or("Bot config is absent")?;
    let claim = s
        .pending_claims
        .get(&175)
        .ok_or("Original vault 175 claim is absent")?;
    if !s.processing_paused
        || s.pending_claims.len() != 1
        || !s.pending_payments.is_empty()
        || !s.pending_treasury.is_empty()
        || bot != p("nygob-3qaaa-aaaap-qttcq-cai")
        || c.backend_principal != p("tfesu-vyaaa-aaaap-qrd7a-cai")
        || c.icp_ledger != p("ryjl3-tyaaa-aaaaa-aaaba-cai")
        || c.ckusdc_ledger != p("xevnm-gaaaa-aaaar-qafnq-cai")
        || c.icpswap_pool != p("mohjv-bqaaa-aaaag-qjyia-cai")
        || claim.vault_id != 175
        || claim.status != BotClaimJournalStatus::SwapMayHaveStarted
        || claim.collateral_amount_e8s != 77_981_928
        || claim.collateral_received_amount_e8s != Some(77_971_928)
        || claim.collateral_outbound_fee_e8s != Some(FEE)
        || claim.debt_covered_e8s != 129_639_012
        || claim.collateral_return.is_some()
        || !claim.failed_return_attempts.is_empty()
        || claim.swap_intents.len() != 1
        || digest(claim)? != expected
    {
        return Err("State differs from paused, exact saved vault 175 recovery scope, or another monetary obligation is pending".into());
    }
    if let Some(f) = &s.vault175_pool_fence {
        if f.claim_digest != expected
            || f.ledger != c.icp_ledger
            || f.pool != c.icpswap_pool
            || f.fee_e8s != FEE
        {
            return Err("Existing fence has a different immutable identity".into());
        }
    }
    Ok(())
}

fn fresh(s: &BotState) -> Vault175PoolFence {
    let c = s.config.as_ref().expect("validated config");
    Vault175PoolFence {
        claim_digest: CLAIM_DIGEST.to_vec(),
        ledger: c.icp_ledger,
        pool: c.icpswap_pool,
        fee_e8s: FEE,
        expected_allowance: None,
        created_at_time: 0,
        memo: Vec::new(),
        phase: FencePhase::Preparing,
        block_index: None,
        last_error: None,
    }
}

fn persist(f: Vault175PoolFence) {
    state::mutate_state(|s| s.vault175_pool_fence = Some(f));
    state::save_config_to_stable();
}

fn prepare_dispatch(
    f: &mut Vault175PoolFence,
    allowance: Nat,
    now: u64,
) -> Result<ApproveArgs, String> {
    if f.phase != FencePhase::Preparing
        || f.expected_allowance.is_some()
        || f.created_at_time != 0
        || now == 0
        || allowance == Nat::from(0u64)
    {
        return Err("A fence tuple may be allocated only once, before any dispatch".into());
    }
    f.expected_allowance = Some(allowance);
    f.created_at_time = now;
    f.memo = b"RUMI-175-FENCE:".to_vec();
    f.memo.extend_from_slice(&now.to_be_bytes());
    f.phase = FencePhase::Dispatched;
    Ok(ApproveArgs {
        from_subaccount: None,
        spender: Account {
            owner: f.pool,
            subaccount: None,
        },
        amount: Nat::from(0u64),
        expected_allowance: f.expected_allowance.clone(),
        expires_at: None,
        fee: Some(Nat::from(f.fee_e8s)),
        memo: Some(Memo::from(f.memo.clone())),
        created_at_time: Some(f.created_at_time),
    })
}

fn apply_reply(f: &mut Vault175PoolFence, reply: Result<Result<Nat, ApproveError>, String>) {
    match reply {
        Ok(Ok(block))
        | Ok(Err(ApproveError::Duplicate {
            duplicate_of: block,
        })) => {
            f.block_index = Some(block);
            f.phase = FencePhase::ReceiptObserved;
            f.last_error = None;
        }
        Ok(Err(e)) => {
            f.phase = FencePhase::Rejected;
            f.last_error = Some(format!("Approval rejected; no replacement tuple: {e:?}"));
        }
        Err(e) => {
            f.phase = FencePhase::Ambiguous;
            f.last_error = Some(e);
        }
    }
}

fn observe_zero(f: &mut Vault175PoolFence, allowance: &Allowance) -> Result<(), String> {
    if allowance.allowance != Nat::from(0u64) {
        return Err("Pool allowance is still positive; keep paused. No automatic approval retry, return or claim clearance".into());
    }
    f.phase = FencePhase::AllowanceZeroObserved;
    Ok(())
}

async fn allowance(f: &Vault175PoolFence) -> Result<Allowance, String> {
    let arg = AllowanceArgs {
        account: Account {
            owner: ic_cdk::id(),
            subaccount: None,
        },
        spender: Account {
            owner: f.pool,
            subaccount: None,
        },
    };
    let result: Result<(Allowance,), _> = ic_cdk::call(f.ledger, "icrc2_allowance", (arg,)).await;
    result
        .map(|(a,)| a)
        .map_err(|e| format!("Allowance read failed: {e:?}"))
}

/// Admin wrapper holds ProcessingGuard. A resumed possibly dispatched call only
/// reads allowance; it never allocates another fee/timestamp or retries approve.
pub async fn execute() -> Result<Vault175PoolFence, String> {
    state::read_state(|s| validate(s, &CLAIM_DIGEST, ic_cdk::id()))?;
    if state::read_state(|s| s.vault175_pool_fence.is_none()) {
        let f = state::read_state(fresh);
        persist(f); // Block reapproval, config changes and unpause before any await.
    }
    let mut f = state::read_state(|s| s.vault175_pool_fence.clone().expect("persisted fence"));
    if f.phase == FencePhase::Preparing {
        let current = allowance(&f).await?;
        if current.allowance == Nat::from(0u64) {
            observe_zero(&mut f, &current)?;
            persist(f.clone());
            return Ok(f);
        }
        let fee = swap::fetch_ledger_fee(f.ledger).await?;
        if fee != FEE {
            return Err(
                "Current fee differs from the fixed 10000 e8s approval cap; no dispatch".into(),
            );
        }
        let config = state::read_state(|s| s.config.clone().expect("validated config"));
        let balance = swap::balance_of_self_icp(&config).await?;
        if balance < 77_971_928 + FEE {
            return Err("No separately approved fee float above the complete net claim collateral; no dispatch".into());
        }
        state::read_state(|s| validate(s, &CLAIM_DIGEST, ic_cdk::id()))?;
        let args = prepare_dispatch(&mut f, current.allowance, ic_cdk::api::time())?;
        persist(f.clone()); // Exact allowance/fee/memo/time survive reply loss/upgrade.
        let reply: Result<(Result<Nat, ApproveError>,), _> =
            ic_cdk::call(f.ledger, "icrc2_approve", (args,)).await;
        apply_reply(
            &mut f,
            reply.map(|(r,)| r).map_err(|e| {
                format!(
                    "Approval outcome unknown; inspect saved identity, never blindly retry: {e:?}"
                )
            }),
        );
        persist(f.clone());
    }
    // Including Dispatched after interrupted upgrade and every error: read only.
    let current = allowance(&f).await?;
    observe_zero(&mut f, &current)?;
    persist(f.clone());
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{BotConfig, BotSwapIntent};
    fn fixture() -> BotState {
        let mut s = BotState {
            processing_paused: true,
            ..Default::default()
        };
        s.config = Some(BotConfig {
            backend_principal: p("tfesu-vyaaa-aaaap-qrd7a-cai"),
            treasury_principal: Principal::from_slice(&[1]),
            admin: Principal::from_slice(&[2]),
            max_slippage_bps: 100,
            icp_ledger: p("ryjl3-tyaaa-aaaaa-aaaba-cai"),
            ckusdc_ledger: p("xevnm-gaaaa-aaaar-qafnq-cai"),
            icpswap_pool: p("mohjv-bqaaa-aaaag-qjyia-cai"),
            icpswap_zero_for_one: Some(true),
            icp_fee_e8s: Some(FEE),
            ckusdc_fee_e6: Some(FEE),
            three_pool_principal: None,
            kong_swap_principal: None,
            ckusdt_ledger: None,
            icusd_ledger: None,
        });
        s.pending_claims.insert(
            175,
            BotClaimJournal {
                vault_id: 175,
                claim_generation: 42,
                debt_covered_e8s: 129_639_012,
                collateral_amount_e8s: 77_981_928,
                collateral_received_amount_e8s: Some(77_971_928),
                collateral_outbound_fee_e8s: Some(FEE),
                collateral_price_e8s: 100,
                payment_memo: b"synthetic-only".to_vec(),
                collateral_return_memo: b"synthetic-return".to_vec(),
                failed_return_attempts: Vec::new(),
                collateral_return: None,
                swap_intents: vec![BotSwapIntent {
                    pool_principal: p("mohjv-bqaaa-aaaag-qjyia-cai"),
                    input_ledger_principal: p("ryjl3-tyaaa-aaaaa-aaaba-cai"),
                    output_ledger_principal: p("xevnm-gaaaa-aaaar-qafnq-cai"),
                    amount_in_e8s: 74_437_295,
                    amount_out_minimum_e6: 123,
                    zero_for_one: true,
                    input_fee_e8s: FEE,
                    output_fee_e6: FEE,
                    attempt_ordinal: 1,
                    created_at_time: 123,
                    pre_swap_ckusdc_balance_e6: 456,
                }],
                status: BotClaimJournalStatus::SwapMayHaveStarted,
            },
        );
        s
    }
    fn bot() -> Principal {
        p("nygob-3qaaa-aaaap-qttcq-cai")
    }
    #[test]
    fn vault175_fence_binds_exact_private_identity_and_paused_obligations() {
        let mut s = fixture();
        let d = digest(&s.pending_claims[&175]).unwrap();
        assert!(validate(&s, &d, bot()).is_ok());
        s.processing_paused = false;
        assert!(validate(&s, &d, bot()).is_err());
        s.processing_paused = true;
        s.pending_claims.get_mut(&175).unwrap().claim_generation += 1;
        assert!(validate(&s, &d, bot()).is_err());
        let s = fixture();
        assert!(validate(&s, &d, Principal::anonymous()).is_err());
        let mut s = fixture();
        let mut other = s.pending_claims[&175].clone();
        other.vault_id = 176;
        s.pending_claims.insert(176, other);
        assert!(validate(&s, &d, bot()).is_err());
        let mut s = fixture();
        s.config.as_mut().unwrap().icpswap_pool = Principal::anonymous();
        assert!(validate(&s, &d, bot()).is_err());
    }
    #[test]
    fn vault175_fence_persists_exact_zero_approval_and_legacy_defaults() {
        let mut s = fixture();
        let mut f = fresh(&s);
        let a = prepare_dispatch(&mut f, Nat::from(999u64), 123456).unwrap();
        assert_eq!(a.amount, Nat::from(0u64));
        assert_eq!(a.expected_allowance, Some(Nat::from(999u64)));
        assert_eq!(a.fee, Some(Nat::from(FEE)));
        assert_eq!(a.spender.owner, f.pool);
        assert_eq!(a.created_at_time, Some(f.created_at_time));
        assert!(f.memo.len() <= 32);
        s.vault175_pool_fence = Some(f.clone());
        let bytes = serde_json::to_vec(&s).unwrap();
        let back: BotState = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back.vault175_pool_fence, Some(f));
        let mut legacy = serde_json::to_value(&s).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("vault175_pool_fence");
        let back: BotState = serde_json::from_value(legacy).unwrap();
        assert!(back.vault175_pool_fence.is_none());
        assert_eq!(
            digest(&back.pending_claims[&175]).unwrap(),
            digest(&s.pending_claims[&175]).unwrap()
        );
    }
    #[test]
    fn vault175_fence_never_reallocates_after_dispatch_reply_loss_or_rejection() {
        for outcome in [
            Err("reply lost".into()),
            Ok(Err(ApproveError::BadFee {
                expected_fee: Nat::from(20000u64),
            })),
            Ok(Ok(Nat::from(55u64))),
            Ok(Err(ApproveError::Duplicate {
                duplicate_of: Nat::from(55u64),
            })),
        ] {
            let mut f = fresh(&fixture());
            prepare_dispatch(&mut f, Nat::from(999u64), 123).unwrap();
            let tuple = (
                f.expected_allowance.clone(),
                f.created_at_time,
                f.memo.clone(),
                f.fee_e8s,
            );
            apply_reply(&mut f, outcome);
            assert!(prepare_dispatch(&mut f, Nat::from(888u64), 456).is_err());
            assert_eq!(
                (
                    f.expected_allowance.clone(),
                    f.created_at_time,
                    f.memo.clone(),
                    f.fee_e8s
                ),
                tuple
            );
            assert!(observe_zero(
                &mut f,
                &Allowance {
                    allowance: Nat::from(1u64),
                    expires_at: None
                }
            )
            .is_err());
            observe_zero(
                &mut f,
                &Allowance {
                    allowance: Nat::from(0u64),
                    expires_at: None,
                },
            )
            .unwrap();
            assert_eq!(f.phase, FencePhase::AllowanceZeroObserved);
        }
    }
    #[test]
    fn vault175_fence_tombstone_blocks_reapproval_unpause_and_config_even_after_zero() {
        assert!(!blocks_pool_reapproval_or_unpause(None));
        let mut f = fresh(&fixture());
        assert!(blocks_pool_reapproval_or_unpause(Some(&f)));
        observe_zero(
            &mut f,
            &Allowance {
                allowance: Nat::from(0u64),
                expires_at: None,
            },
        )
        .unwrap();
        assert!(blocks_pool_reapproval_or_unpause(Some(&f)));
        let encoded = candid::encode_one(&f).unwrap();
        let decoded: Vault175PoolFence = candid::decode_one(&encoded).unwrap();
        assert_eq!(f, decoded);
        let s = fixture();
        assert!(s.pending_claims[&175].collateral_return.is_none());
        assert!(s.pending_payments.is_empty());
        assert_eq!(s.stats.total_debt_covered_e8s, 0);
    }
}
