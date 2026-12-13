//! Incident-only readback. No transfer, transition, retry or collection export.
use candid::{CandidType, Principal};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::state::{BotClaimJournal, BotPaymentJournal};

#[derive(CandidType, Clone, Debug, Deserialize, Serialize)]
pub struct Vault175RecoveryDiagnostic {
    pub vault_id: u64,
    pub claim: Option<BotClaimJournal>,
    pub payment: Option<BotPaymentJournal>,
}

/// The existing configured admin may read only key 175. Authenticate before
/// inspecting either map; unrelated rows are neither scanned nor cloned.
/// Stored unknown fields remain unknown. A result does not certify settlement.
pub fn vault175_diagnostic(
    caller: Principal,
    configured_admin: Option<Principal>,
    claims: &BTreeMap<u64, BotClaimJournal>,
    payments: &BTreeMap<u64, BotPaymentJournal>,
) -> Result<Vault175RecoveryDiagnostic, String> {
    if caller == Principal::anonymous() || configured_admin != Some(caller) {
        return Err(
            "Only the configured non-anonymous admin may inspect vault 175 recovery".into(),
        );
    }
    let claim = claims.get(&175);
    let payment = payments.get(&175);
    if claim.is_some_and(|row| row.vault_id != 175)
        || payment.is_some_and(|row| row.vault_id != 175)
    {
        return Err("Vault 175 recovery journal key binding is inconsistent".into());
    }
    Ok(Vault175RecoveryDiagnostic {
        vault_id: 175,
        claim: claim.cloned(),
        payment: payment.cloned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{BotClaimJournalStatus, BotPaymentStatus, BotSwapIntent};

    fn claim(vault_id: u64) -> BotClaimJournal {
        BotClaimJournal {
            vault_id,
            claim_generation: 9,
            debt_covered_e8s: 123,
            collateral_amount_e8s: 456,
            collateral_received_amount_e8s: None,
            collateral_outbound_fee_e8s: None,
            collateral_price_e8s: 789,
            payment_memo: b"synthetic-175-payment".to_vec(),
            collateral_return_memo: b"synthetic-175-return".to_vec(),
            failed_return_attempts: Vec::new(),
            collateral_return: None,
            swap_intents: vec![BotSwapIntent {
                pool_principal: Principal::from_slice(&[3]),
                input_ledger_principal: Principal::from_slice(&[4]),
                output_ledger_principal: Principal::from_slice(&[5]),
                amount_in_e8s: 111,
                amount_out_minimum_e6: 222,
                zero_for_one: true,
                input_fee_e8s: 10,
                output_fee_e6: 20,
                attempt_ordinal: 1,
                created_at_time: 333,
                pre_swap_ckusdc_balance_e6: 444,
            }],
            status: BotClaimJournalStatus::SwapMayHaveStarted,
        }
    }

    fn payment(vault_id: u64) -> BotPaymentJournal {
        BotPaymentJournal {
            record_id: Some(281),
            vault_id,
            backend_principal: Principal::from_slice(&[6]),
            ledger_principal: Principal::from_slice(&[5]),
            claim_generation: 9,
            debt_covered_e8s: 123,
            collateral_amount_e8s: 456,
            collateral_received_amount_e8s: None,
            collateral_price_e8s: 789,
            icp_swapped_e8s: 111,
            swap_input_fee_e8s: 10,
            ckusdc_received_e6: 222,
            held_surplus_e6: 0,
            gross_amount_e6: 222,
            amount_e6: 202,
            fee_e6: 20,
            created_at_time: 555,
            memo: b"synthetic-175-payment".to_vec(),
            status: BotPaymentStatus::Ambiguous,
            receipt: None,
            shortfall_receipt_observed: false,
            shortfall_topup: None,
        }
    }

    #[test]
    fn vault175_diagnostic_rejects_anonymous_wrong_and_unconfigured_admins() {
        let admin = Principal::from_slice(&[1]);
        let claims = BTreeMap::from([(175, claim(175))]);
        let payments = BTreeMap::new();
        for (caller, configured) in [
            (Principal::anonymous(), Some(admin)),
            (Principal::from_slice(&[2]), Some(admin)),
            (admin, None),
            (Principal::anonymous(), Some(Principal::anonymous())),
        ] {
            assert!(vault175_diagnostic(caller, configured, &claims, &payments).is_err());
        }
    }

    #[test]
    fn vault175_diagnostic_returns_only_exact_stored_target_without_mutation() {
        let admin = Principal::from_slice(&[1]);
        let mut other = claim(215);
        other.payment_memo = b"OTHER-VAULT-PRIVATE-MEMO".to_vec();
        let claims = BTreeMap::from([(175, claim(175)), (215, other)]);
        let payments = BTreeMap::from([(175, payment(175)), (215, payment(215))]);
        let before = serde_json::to_vec(&(&claims, &payments)).unwrap();
        let result = vault175_diagnostic(admin, Some(admin), &claims, &payments).unwrap();
        assert_eq!(result.vault_id, 175);
        let saved = result.claim.as_ref().unwrap();
        assert_eq!(saved.vault_id, 175);
        assert_eq!(saved.claim_generation, 9);
        assert_eq!(saved.collateral_received_amount_e8s, None);
        assert_eq!(saved.collateral_outbound_fee_e8s, None);
        assert_eq!(saved.swap_intents, claims[&175].swap_intents);
        assert_eq!(result.payment.as_ref().unwrap().vault_id, 175);
        assert!(result.payment.as_ref().unwrap().receipt.is_none());
        let encoded = candid::encode_one(&result).unwrap();
        assert!(!encoded
            .windows(b"OTHER-VAULT-PRIVATE-MEMO".len())
            .any(|bytes| bytes == b"OTHER-VAULT-PRIVATE-MEMO"));
        let decoded: Vault175RecoveryDiagnostic = candid::decode_one(&encoded).unwrap();
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            serde_json::to_value(decoded).unwrap()
        );
        assert_eq!(before, serde_json::to_vec(&(&claims, &payments)).unwrap());
        let empty =
            vault175_diagnostic(admin, Some(admin), &BTreeMap::new(), &BTreeMap::new()).unwrap();
        assert!(empty.claim.is_none() && empty.payment.is_none());
    }

    #[test]
    fn vault175_diagnostic_rejects_inconsistent_target_key_bindings() {
        let admin = Principal::from_slice(&[1]);
        assert!(vault175_diagnostic(
            admin,
            Some(admin),
            &BTreeMap::from([(175, claim(215))]),
            &BTreeMap::new()
        )
        .is_err());
        assert!(vault175_diagnostic(
            admin,
            Some(admin),
            &BTreeMap::new(),
            &BTreeMap::from([(175, payment(215))])
        )
        .is_err());
    }
}
