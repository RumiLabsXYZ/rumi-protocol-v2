//! Focused invariants for the temporary admission-only native-XRP stop.
use crate::guard::VaultLiquidationGuard;
use crate::numeric::{Ratio, ICUSD};
use crate::state::{self, xrp_collateral_principal, CollateralStatus, CustodyKind, State};
use crate::vault::Vault;
use candid::Principal;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;

const XRP_VAULT: u64 = 7;
const ICP_VAULT: u64 = 8;

fn fixture() -> State {
    let mut s = State::from(crate::InitArg {
        xrc_principal: Principal::anonymous(),
        icusd_ledger_principal: Principal::from_slice(&[10]),
        icp_ledger_principal: Principal::from_slice(&[11]),
        fee_e8s: 0,
        developer_principal: Principal::from_slice(&[12]),
        treasury_principal: None,
        stability_pool_principal: Some(Principal::from_slice(&[13])),
        ckusdt_ledger_principal: None,
        ckusdc_ledger_principal: None,
    });
    let icp = s.icp_collateral_type();
    s.collateral_configs.get_mut(&icp).unwrap().last_price = Some(10.0);
    let xrp = xrp_collateral_principal();
    let mut cfg = state::xrp_collateral_config(
        Ratio::from(Decimal::ZERO),
        Ratio::from(Decimal::ZERO),
        Ratio::new(dec!(1.033333333333333333)),
    );
    cfg.last_price = Some(0.5);
    cfg.status = CollateralStatus::Active;
    cfg.custody_kind = Some(CustodyKind::NativeXrp);
    s.collateral_configs.insert(xrp, cfg);
    for (id, collateral) in [(XRP_VAULT, xrp), (ICP_VAULT, icp)] {
        s.vault_id_to_vaults.insert(
            id,
            Vault {
                owner: Principal::from_slice(&[42]),
                vault_id: id,
                borrowed_icusd_amount: ICUSD::new(10_000_000_000),
                collateral_amount: 1_000_000,
                collateral_type: collateral,
                last_accrual_time: 0,
                accrued_interest: ICUSD::new(0),
                bot_processing: false,
            },
        );
    }
    s
}

#[test]
fn native_xrp_stop_blocks_new_liquidation_without_touching_vault_or_config() {
    let s = fixture();
    let before = s.vault_id_to_vaults[&XRP_VAULT].clone();
    let cfg = s.collateral_configs[&xrp_collateral_principal()].clone();
    assert!(matches!(
        s.ensure_new_liquidation_allowed(XRP_VAULT),
        Err(crate::ProtocolError::TemporarilyUnavailable(_))
    ));
    assert_eq!(
        s.vault_id_to_vaults[&XRP_VAULT].collateral_amount,
        before.collateral_amount
    );
    assert_eq!(
        s.vault_id_to_vaults[&XRP_VAULT].borrowed_icusd_amount,
        before.borrowed_icusd_amount
    );
    assert!(s.collateral_configs[&xrp_collateral_principal()] == cfg);
}

#[test]
fn native_xrp_stop_classifies_canonical_and_alias_native_custody_only() {
    let mut s = fixture();
    let alias = Principal::from_slice(&[77]);
    let mut cfg = s.collateral_configs[&xrp_collateral_principal()].clone();
    s.collateral_configs.insert(alias, cfg.clone());
    assert!(s.collateral_liquidations_paused(&alias));
    cfg.custody_kind = Some(CustodyKind::IcrcLedger);
    s.collateral_configs.insert(alias, cfg);
    assert!(!s.collateral_liquidations_paused(&alias));
    assert!(!s.collateral_liquidations_paused(&s.icp_collateral_type()));
}

#[test]
fn native_xrp_stop_only_changes_new_liquidation_guard_not_borrower_or_claim_locks() {
    state::replace_state(fixture());
    assert!(VaultLiquidationGuard::new_for_liquidation(XRP_VAULT).is_err());
    drop(VaultLiquidationGuard::new(XRP_VAULT).expect("ordinary borrower guard remains available"));
    drop(
        VaultLiquidationGuard::new_for_claim_settlement(XRP_VAULT)
            .expect("existing claim settlement stays available"),
    );
    drop(
        VaultLiquidationGuard::new_for_liquidation(ICP_VAULT)
            .expect("other collateral is not frozen"),
    );
}

#[test]
fn native_xrp_stop_does_not_change_borrower_status_permissions() {
    let s = fixture();
    let status = s.collateral_configs[&xrp_collateral_principal()].status;
    assert!(status.allows_borrow());
    assert!(status.allows_add_collateral());
    assert!(status.allows_repay());
    assert!(status.allows_withdraw());
    assert!(status.allows_close());
}

#[test]
fn native_xrp_stop_removes_only_xrp_from_sp_candidate_quote() {
    let s = fixture();
    assert!(crate::stability_pool_liquidation_candidate(&s, XRP_VAULT).is_none());
    assert!(crate::stability_pool_liquidation_candidate(&s, ICP_VAULT).is_some());
}

#[test]
fn native_xrp_stop_blocks_old_unfunded_sp_quote_but_preserves_dispatched_receipts() {
    let s = fixture();
    assert!(crate::sp_liquidation::ensure_payment_admission(&s, XRP_VAULT, false, None).is_err());
    assert!(crate::sp_liquidation::ensure_payment_admission(&s, XRP_VAULT, true, None).is_ok());
    assert!(
        crate::sp_liquidation::ensure_payment_admission(&s, XRP_VAULT, false, Some(123)).is_ok()
    );
    assert!(crate::sp_liquidation::ensure_payment_admission(&s, ICP_VAULT, false, None).is_ok());
}
