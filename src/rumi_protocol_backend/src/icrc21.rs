// ICRC-21 Consent Message Support for Oisy Wallet Integration
// This module implements the ICRC-21 standard for human-readable consent messages

use candid::{CandidType, Decode, Deserialize, Nat, Principal};
use crate::vault::{
    AddMarginV2Args, OpenVaultAndBorrowV2Args, OpenVaultV2Args, VaultArg, VaultOperationIdArg,
};

/// Bound secondary Candid decoding and consent-message formatting work below
/// the IC ingress limit. Current Rumi call arguments are tiny; 64 KiB leaves
/// ample wallet compatibility headroom while preventing oversized anonymous
/// requests from driving avoidable decode and allocation work.
const MAX_CONSENT_ARG_BYTES: usize = 64 * 1024;
const MAX_CONSENT_METHOD_BYTES: usize = 256;
const MAX_CONSENT_LANGUAGE_BYTES: usize = 64;
/// The outer Candid request includes the nested argument plus method, metadata,
/// and encoding overhead.  Keep this larger than the nested argument ceiling
/// so a legitimate 64 KiB argument is not rejected by the ingress pre-filter.
pub const MAX_CONSENT_INGRESS_BYTES: usize = 128 * 1024;

pub fn consent_ingress_allowed(method: &str, raw_size: usize) -> bool {
    method != "icrc21_canister_call_consent_message" || raw_size <= MAX_CONSENT_INGRESS_BYTES
}

/// Metadata about the consent message request
#[derive(CandidType, Deserialize, Clone, Debug)]
pub struct ConsentMessageMetadata {
    /// Language tag (BCP-47) for the message, e.g., "en"
    pub language: String,
    /// Optional UTC offset in minutes for displaying timestamps
    pub utc_offset_minutes: Option<i16>,
}

/// Device specification for formatting consent messages
#[derive(CandidType, Deserialize, Clone, Debug)]
pub enum DeviceSpec {
    /// For devices with generic displays
    GenericDisplay,
    /// For devices with line-based displays (like hardware wallets)
    LineDisplay {
        /// Number of characters per line
        characters_per_line: u16,
        /// Number of lines on the display
        lines_per_page: u16,
    },
}

/// Preferences for how the consent message should be formatted
#[derive(CandidType, Deserialize, Clone, Debug)]
pub struct ConsentMessageSpec {
    /// Metadata about the consent message request
    pub metadata: ConsentMessageMetadata,
    /// Optional device specification for formatting
    pub device_spec: Option<DeviceSpec>,
}

/// Request for a consent message
#[derive(CandidType, Deserialize, Clone, Debug)]
pub struct ConsentMessageRequest {
    /// The name of the canister method being called
    pub method: String,
    /// The encoded arguments for the method
    pub arg: Vec<u8>,
    /// User preferences for the consent message
    pub user_preferences: ConsentMessageSpec,
}

/// A page of text for line-based displays
#[derive(CandidType, Deserialize, Clone, Debug)]
pub struct LineDisplayPage {
    /// Lines of text for this page
    pub lines: Vec<String>,
}

/// The consent message content
#[derive(CandidType, Deserialize, Clone, Debug)]
pub enum ConsentMessage {
    /// A generic text message (Markdown supported)
    GenericDisplayMessage(String),
    /// A message formatted for line-based displays
    LineDisplayMessage { pages: Vec<LineDisplayPage> },
}

/// Successful consent message response
#[derive(CandidType, Deserialize, Clone, Debug)]
pub struct ConsentInfo {
    /// Metadata about the consent message
    pub metadata: ConsentMessageMetadata,
    /// The consent message content
    pub consent_message: ConsentMessage,
}

/// Error information for consent message failures
#[derive(CandidType, Deserialize, Clone, Debug)]
pub struct ErrorInfo {
    /// Human-readable error description
    pub description: String,
}

/// Supported standards declaration
#[derive(CandidType, Deserialize, Clone, Debug)]
pub struct Icrc28TrustedOriginsResponse {
    pub trusted_origins: Vec<String>,
}

/// Result type for consent message requests
pub type Icrc21ConsentMessageResult = Result<ConsentInfo, Icrc21Error>;

/// Error types for ICRC-21
#[derive(CandidType, Deserialize, Clone, Debug)]
pub enum Icrc21Error {
    /// Generic error
    GenericError { error_code: u64, description: String },
    /// Unsupported canister call
    UnsupportedCanisterCall(ErrorInfo),
    /// Consent message unavailable
    ConsentMessageUnavailable(ErrorInfo),
}

fn consent_unavailable(description: impl Into<String>) -> Icrc21Error {
    Icrc21Error::ConsentMessageUnavailable(ErrorInfo {
        description: description.into(),
    })
}

fn validate_consent_request(request: &ConsentMessageRequest) -> Result<(), Icrc21Error> {
    if request.arg.len() > MAX_CONSENT_ARG_BYTES {
        return Err(consent_unavailable(format!(
            "Encoded call arguments exceed the {} byte consent preview limit",
            MAX_CONSENT_ARG_BYTES
        )));
    }
    if request.method.len() > MAX_CONSENT_METHOD_BYTES {
        return Err(consent_unavailable("Canister method name is too long"));
    }
    if request.user_preferences.metadata.language.len() > MAX_CONSENT_LANGUAGE_BYTES {
        return Err(consent_unavailable("Language tag is too long"));
    }
    if let Some(DeviceSpec::LineDisplay {
        characters_per_line,
        lines_per_page,
    }) = &request.user_preferences.device_spec
    {
        if *characters_per_line == 0 || *lines_per_page == 0 {
            return Err(consent_unavailable(
                "Line display dimensions must both be greater than zero",
            ));
        }
    }
    Ok(())
}

/// Helper to format icUSD amount from e8s
fn format_icusd_amount(e8s: u64) -> String {
    let icusd = e8s as f64 / 100_000_000.0;
    format!("{:.2} icUSD", icusd)
}

fn format_icusd_exact_amount(e8s: u64) -> String {
    format!("{}.{:08} icUSD", e8s / 100_000_000, e8s % 100_000_000)
}

/// Format XRP drops without floating-point rounding.
fn format_xrp_drops(drops: u64) -> String {
    const DROPS_PER_XRP: u64 = 1_000_000;
    let whole = drops / DROPS_PER_XRP;
    let fraction = drops % DROPS_PER_XRP;
    if fraction == 0 {
        format!("{} XRP", whole)
    } else {
        let fraction = format!("{:06}", fraction);
        format!("{}.{} XRP", whole, fraction.trim_end_matches('0'))
    }
}

enum XrpClaimConsentPreview {
    Ready(String),
    PriorSettlement {
        destination: Option<String>,
        destination_tag: Option<u32>,
    },
    Unavailable,
}

/// Return the settlement amount only when no prior payment's XRPL status can
/// change the fee-adjusted payout or effective destination.
fn xrp_claim_consent_preview(claim_id: u64, caller: Principal) -> XrpClaimConsentPreview {
    let claim = crate::state::read_state(|s| s.xrp_claims.get(&claim_id).cloned());
    match claim {
        Some(claim) if caller != Principal::anonymous() && claim.claimant == caller => match claim.settlement {
            Some(previous) => XrpClaimConsentPreview::PriorSettlement {
                destination: previous.destination,
                destination_tag: previous.destination_tag,
            },
            None => crate::vault::xrp_claim_send_amount(
                claim.drops,
                crate::chains::xrp::adapter::XRP_FEE_DROPS,
            )
            .ok()
            .map(format_xrp_drops)
            .map(XrpClaimConsentPreview::Ready)
            .unwrap_or(XrpClaimConsentPreview::Unavailable),
        },
        _ => XrpClaimConsentPreview::Unavailable,
    }
}

fn describe_prior_xrp_settlement(
    claim_id: u64,
    previous_destination: Option<String>,
    previous_tag: Option<u32>,
    requested_destination: &str,
    requested_tag: Option<u32>,
) -> String {
    let previous_destination = previous_destination
        .map(|destination| format!("{:?}", destination))
        .unwrap_or_else(|| "unknown".to_string());
    let previous_tag = previous_tag
        .map(|tag| tag.to_string())
        .unwrap_or_else(|| "none".to_string());
    let requested_tag = requested_tag
        .map(|tag| tag.to_string())
        .unwrap_or_else(|| "none".to_string());
    format!(
        "A prior settlement exists for XRP claim #{}. The signed destination was {} (tag {}). The requested destination is {:?} (tag {}). XRPL status determines whether the claim is already paid or a replacement payment is sent, and may change the payout after fees. The effective payout cannot be confirmed in this consent preview; reconcile the prior settlement before approving.",
        claim_id, previous_destination, previous_tag, requested_destination, requested_tag
    )
}

/// Human-readable label for a collateral whose symbol is unknown (not yet
/// backfilled, or a fetch failure). We deliberately do NOT default to "ICP" —
/// that is the exact bug this module is fixing.
const UNKNOWN_COLLATERAL_LABEL: &str = "collateral";

/// Resolve `(symbol, decimals)` for a collateral from protocol state, so consent
/// messages name the ACTUAL locked token instead of assuming ICP.
///
/// `collateral_type == None` means "the caller omitted the optional collateral
/// type", which the vault methods treat as the default ICP collateral — so we
/// resolve it to the ICP config. A registered collateral whose `symbol` has not
/// been backfilled yet falls back to a generic label, never to "ICP". Decimals
/// are always taken from the collateral's own config (they are stored for every
/// collateral), so amounts are scaled correctly even for non-8-decimal tokens
/// such as ckETH (18) or XRP (6).
fn resolve_collateral_display(collateral_type: Option<Principal>) -> (String, u8) {
    crate::state::read_state(|s| {
        let ct = collateral_type.unwrap_or_else(|| s.icp_collateral_type());
        match s.get_collateral_config(&ct) {
            Some(cfg) => (
                cfg.symbol
                    .clone()
                    .unwrap_or_else(|| UNKNOWN_COLLATERAL_LABEL.to_string()),
                cfg.decimals,
            ),
            None => (UNKNOWN_COLLATERAL_LABEL.to_string(), 8),
        }
    })
}

/// Resolve `(symbol, decimals)` for the collateral backing a specific vault.
/// Used for methods (`add_margin_to_vault`, `withdraw_collateral`, ...) whose
/// argument carries only a `vault_id` and no collateral identity. Returns the
/// generic fallback if the vault is unknown (e.g. Oisy probing before submit).
fn resolve_collateral_for_vault(vault_id: u64) -> (String, u8) {
    let ct = crate::state::read_state(|s| {
        s.vault_id_to_vaults.get(&vault_id).map(|v| v.collateral_type)
    });
    match ct {
        Some(ct) => resolve_collateral_display(Some(ct)),
        None => (UNKNOWN_COLLATERAL_LABEL.to_string(), 8),
    }
}

/// Format a raw token amount (in the token's smallest unit) using the token's
/// own decimals and symbol. Trailing zeros are trimmed for readability, so e.g.
/// 400_000 drops of XRP (6 decimals) renders "0.4 XRP" and 4_000_000_000_000_000
/// wei of ckETH (18 decimals) renders "0.004 ckETH".
fn format_collateral_amount(raw: u64, decimals: u8, symbol: &str) -> String {
    let digits = raw.to_string();
    let decimals = decimals as usize;
    let mut amount = if decimals == 0 {
        digits
    } else if digits.len() <= decimals {
        format!("0.{}{}", "0".repeat(decimals - digits.len()), digits)
    } else {
        let split = digits.len() - decimals;
        format!("{}.{}", &digits[..split], &digits[split..])
    };
    if amount.contains('.') {
        amount = amount
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string();
    }
    format!("{} {}", amount, symbol)
}

/// Try to decode a u64 from Candid bytes, handling empty args gracefully
fn try_decode_u64(arg: &[u8], _method_name: &str) -> Result<Option<u64>, String> {
    // Handle empty or minimal args - Oisy may call this before user enters a value
    if arg.is_empty() || arg.len() < 6 {
        return Ok(None);
    }
    
    // Check for DIDL magic bytes - if invalid, fall back gracefully
    if arg.len() >= 4 && &arg[0..4] != b"DIDL" {
        return Ok(None);
    }
    
    // Try standard decoding - fall back to None on failure
    match Decode!(arg, u64) {
        Ok(value) => Ok(Some(value)),
        Err(_) => Ok(None), // Graceful fallback - return generic message
    }
}

/// Try to decode VaultArg from Candid bytes - returns None for graceful fallback
fn try_decode_vault_arg(arg: &[u8], _method_name: &str) -> Result<Option<VaultArg>, String> {
    if arg.is_empty() || arg.len() < 6 {
        return Ok(None);
    }
    
    match Decode!(arg, VaultArg) {
        Ok(value) => Ok(Some(value)),
        Err(_) => Ok(None), // Graceful fallback - return generic message
    }
}

/// Try to decode (principal, u64) for redeem_collateral — the collateral type
/// being redeemed for, and the icUSD amount in e8s.
fn try_decode_principal_u64(
    arg: &[u8],
    _method_name: &str,
) -> Result<Option<(Principal, u64)>, String> {
    if arg.is_empty() || arg.len() < 6 {
        return Ok(None);
    }
    match Decode!(arg, Principal, u64) {
        Ok((ct, amount)) => Ok(Some((ct, amount))),
        Err(_) => Ok(None),
    }
}

/// Try to decode two u64 values from Candid bytes
fn try_decode_u64_pair(arg: &[u8], _method_name: &str) -> Result<Option<(u64, u64)>, String> {
    if arg.is_empty() || arg.len() < 6 {
        return Ok(None);
    }

    match Decode!(arg, u64, u64) {
        Ok(values) => Ok(Some(values)),
        Err(_) => Ok(None), // Graceful fallback - return generic message
    }
}

/// Try to decode (u64, opt principal) for open_vault — collateral amount and the
/// optional collateral type. The collateral type is what lets us name the actual
/// locked token instead of assuming ICP.
fn try_decode_u64_opt_principal(
    arg: &[u8],
    _method_name: &str,
) -> Result<Option<(u64, Option<Principal>)>, String> {
    if arg.is_empty() || arg.len() < 6 {
        return Ok(None);
    }
    match Decode!(arg, u64, Option<Principal>) {
        Ok((amount, ct)) => Ok(Some((amount, ct))),
        // Fall back to a bare u64 (e.g. an older client that omits the optional).
        Err(_) => match Decode!(arg, u64) {
            Ok(amount) => Ok(Some((amount, None))),
            Err(_) => Ok(None),
        },
    }
}

/// Try to decode (u64, u64, opt principal) for open_vault_and_borrow —
/// collateral amount, borrow amount, and the optional collateral type. The
/// collateral type is preserved so the consent message names the real token.
fn try_decode_u64_u64_opt_principal(
    arg: &[u8],
    _method_name: &str,
) -> Result<Option<(u64, u64, Option<Principal>)>, String> {
    if arg.is_empty() || arg.len() < 6 {
        return Ok(None);
    }
    match Decode!(arg, u64, u64, Option<Principal>) {
        Ok((collateral, borrow, ct)) => Ok(Some((collateral, borrow, ct))),
        // Fall back to just decoding two u64s (e.g. if Oisy omits the optional).
        Err(_) => match Decode!(arg, u64, u64) {
            Ok((collateral, borrow)) => Ok(Some((collateral, borrow, None))),
            Err(_) => Ok(None),
        },
    }
}

/// Generate consent message for a specific method and arguments
fn generate_consent_message(method: &str, arg: &[u8]) -> Result<String, String> {
    let caller = match method {
        "settle_xrp_claim" | "settle_xrp_claim_with_tag" => ic_cdk::caller(),
        _ => Principal::anonymous(),
    };
    generate_consent_message_for_caller(method, arg, caller)
}

fn generate_consent_message_for_caller(
    method: &str,
    arg: &[u8],
    caller: Principal,
) -> Result<String, String> {
    match method {
        "refresh_vault51_redemption_claim" => {
            candid::decode_args::<()>(arg).map_err(|_| "Invalid refresh arguments".to_string())?;
            Ok("## Refresh Vault 51 Redemption\n\nCheck the WaterNeuron withdrawal and record a verified settlement if ICP has arrived. This action does not send funds.".into())
        }
        "reconcile_vault51_icp_payout" => {
            let block = Decode!(arg, u64).map_err(|_| "Invalid payout block".to_string())?;
            let claim = crate::nicp_redemption::current().ok_or("No vault 51 claim")?;
            if caller != claim.owner || caller == Principal::anonymous() { return Err("Only the vault owner may reconcile".into()); }
            Ok(format!("## Reconcile Vault 51 ICP Payout\n\nCheck ICP ledger block **{}** against the exact recorded payout from Rumi custody to your account. This action does not send funds.", block))
        }
        "withdraw_vault51_settled_icp" => {
            candid::decode_args::<()>(arg).map_err(|_| "Invalid withdrawal arguments".to_string())?;
            let claim = crate::nicp_redemption::current().ok_or("No vault 51 claim")?;
            if caller != claim.owner || caller == Principal::anonymous() { return Err("Only the vault owner may withdraw".into()); }
            let amount = claim.received_icp_e8s.ok_or("ICP settlement is not verified")?;
            Ok(format!("## Withdraw Vault 51 ICP\n\nSend the verified settled balance of **{:.8} ICP**, less the ICP ledger fee, from Rumi's dedicated custody account to your default account **{}**. All vault debt must first be repaid. An interrupted payout remains bound to its original transfer.", amount as f64 / 100_000_000.0, caller))
        }
        "open_vault_v2" => {
            match Decode!(arg, OpenVaultV2Args) {
                Ok(request) => {
                    let (symbol, decimals) = resolve_collateral_display(request.collateral_type);
                    Ok(format!(
                        "## Create Vault (operation {})\n\nYou are authorizing operation **{}** to pull **{}** from your wallet into the Rumi Protocol and create a vault. The client operation ID makes an exact retry safe if the response is lost.\n\nThe collateral will be locked in the protocol and can support icUSD borrowing.",
                        request.operation_id,
                        request.operation_id,
                        format_collateral_amount(request.collateral_amount, decimals, &symbol),
                    ))
                }
                Err(_) => Ok("## Create Vault\n\nThe operation ID and collateral details could not be decoded. Verify the request in Rumi before approving.".into()),
            }
        }

        "open_vault" => {
            Ok("## Create Vault\n\nThis legacy method is disabled. No collateral will be pulled. Refresh Rumi and use the operation-ID method before approving.".into())
        }

        "open_vault_and_borrow_v2" => {
            match Decode!(arg, OpenVaultAndBorrowV2Args) {
                Ok(request) => {
                    let (symbol, decimals) = resolve_collateral_display(request.collateral_type);
                    Ok(format!(
                        "## Create Vault and Borrow (operation {})\n\nYou are authorizing operation **{}** to pull **{}** from your wallet into the Rumi Protocol, create a vault, and borrow **{}** to your wallet. The client operation ID makes exact retries resume the same collateral pull and borrow.\n\nA borrowing fee applies and the vault must satisfy the minimum collateral ratio.",
                        request.operation_id,
                        request.operation_id,
                        format_collateral_amount(request.collateral_amount, decimals, &symbol),
                        format_icusd_exact_amount(request.borrow_amount),
                    ))
                }
                Err(_) => Ok("## Create Vault and Borrow\n\nThe operation ID and request details could not be decoded. Verify the request in Rumi before approving.".into()),
            }
        }

        "open_vault_and_borrow" => {
            Ok("## Create Vault and Borrow\n\nThis legacy method is disabled. No collateral will be pulled or icUSD borrowed. Refresh Rumi and use the operation-ID method before approving.".into())
        }

        "add_margin_to_vault_v2" => {
            match Decode!(arg, AddMarginV2Args) {
                Ok(request) => {
                    let (symbol, decimals) = resolve_collateral_for_vault(request.vault_id);
                    Ok(format!(
                        "## Add Collateral (operation {})\n\nAuthorize adding **{}** ({} smallest units) to vault #{}. A confirmed pull that cannot be applied to the vault is held for recovery; it is not an added collateral balance.",
                        request.operation_id,
                        format_collateral_amount(request.amount, decimals, &symbol),
                        request.amount,
                        request.vault_id,
                    ))
                }
                Err(_) => Ok("## Add Collateral\n\nThe operation ID and request details could not be decoded. Verify the request in Rumi before approving.".into()),
            }
        }

        "add_margin_to_vault" => {
            Ok("## Add Collateral\n\nThis legacy method is disabled. No collateral will be pulled. Refresh Rumi and use the operation-ID method before approving.".into())
        }

        "ack_vault_operation" => match Decode!(arg, VaultOperationIdArg) {
            Ok(request) => Ok(format!(
                "## Acknowledge Vault Operation {}\n\nThis clears the saved terminal result for operation **{}**. After acknowledgement, the exact result is no longer available; the operation ID remains permanently stale and can never execute again.",
                request.operation_id, request.operation_id
            )),
            Err(_) => Ok("## Acknowledge Vault Operation\n\nThe operation ID could not be decoded. Verify it before approving.".into()),
        },

        "get_vault_operation_status" => Ok(
            "## Vault Operation Status\n\nThis authenticated query shows your operation watermark and the safe status of your active operation. It does not expose the ledger transfer tuple or move funds.".into()
        ),

        "start_cksol_deposit_with_icp" => {
            let (sequence, deposit, rate, rate_time, fee) = candid::decode_args::<(u64,u64,u64,u64,u64)>(arg).map_err(|_| "Invalid ckSOL ICP payment arguments".to_string())?;
            if crate::cksol_icp_paid::deposit_cap(rate, fee) != Some(deposit) { return Err("Invalid ckSOL ICP quote".into()); }
            Ok(format!("## Pay for SOL processing with ICP\n\nPayment #{} deposits at most {} e8s from your connected ICP account, plus a transfer fee of {} e8s. The approved rate is {} permyriad at timestamp {}. Rumi charges the measured minter cycles, a 5% service fee on those cycles, 1 billion operating cycles, and the refund ledger fee. Unused ICP is returned to your connected account; an uncertain refund is held for recovery. Failed processing may still incur a charge. This does not establish that minting completed.", sequence, deposit, fee, rate, rate_time))
        }
        "reconcile_cksol_icp_funding_from_block" => {
            let (sequence, block) = candid::decode_args::<(u64, u64)>(arg).map_err(|_| "Invalid ckSOL funding proof arguments".to_string())?;
            Ok(format!("## Verify SOL processing payment #{}\n\nVerify ICP ledger block {} for your existing payment. If it proves the original deposit, your unused ICP becomes available to return, less the ledger refund fee. This does not debit new ICP or submit SOL processing.", sequence, block))
        }
        "resume_cksol_icp_payment" => {
            let (sequence,) = candid::decode_args::<(u64,)>(arg).map_err(|_| "Invalid ckSOL payment sequence".to_string())?;
            Ok(format!("## Resume SOL processing payment #{}\n\nResume an existing payment or return unused ICP to your connected account. This does not debit new ICP. Uncertain outcomes remain held.",sequence))
        }
        "start_cksol_deposit_paid" => {
            let (sequence, max_payment) = candid::decode_args::<(u64, u64)>(arg)
                .map_err(|_| "Invalid ckSOL payment arguments".to_string())?;
            let q = crate::cksol_paid::quote();
            if max_payment != q.funding_cycles { return Err("Refresh ckSOL payment terms".into()); }
            Ok(format!("## Pay for SOL deposit processing\n\nPayment #{}: authorize at most {} cycles from your connected account on Cycles Ledger {}. The ledger withdrawal fee is {} cycles, in addition to the payment; approval has its own ledger fee. This includes {} processing cycles (including a {} refund-fee reserve) and a 1T minter attachment. Unused attached cycles return to the same account. An uncertain operation is retained, never automatically charged again. This consent does not move SOL or withdraw ckSOL.", sequence, max_payment, q.cycles_ledger, q.ledger_fee, q.processing_fee, q.refund_fee_reserve))
        }
        "claim_cksol_cycle_refund" => {
            let (sequence,) = candid::decode_args::<(u64,)>(arg)
                .map_err(|_| "Invalid ckSOL refund arguments".to_string())?;
            Ok(format!("## Return unused ckSOL processing cycles\n\nReturn available credit from payment #{} to your same connected Cycles Ledger account. No new deposit is submitted. Unknown refund outcomes remain held for reconciliation rather than risking a duplicate refund.", sequence))
        }
        "start_cksol_deposit" => Ok(
            "## Sponsored ckSOL Deposit Disabled\n\nPublic sponsorship is disabled. This legacy method rejects without submitting a deposit. Use the caller-funded ckSOL payment flow.".into()
        ),

        "clear_cksol_deposit" => Ok(
            "## Clear Completed ckSOL Deposit\n\nRumi will read the fixed ckSOL minter status and forget this completed relay record only when the upstream status is Minted or Dropped. This action does not pull tokens, spend wallet funds, or send cycles.".into()
        ),

        "reconcile_vault_collateral_pull_from_block" => match Decode!(arg, VaultOperationIdArg, u64) {
            Ok((request, block_index)) => Ok(format!(
                "## Verify Vault Collateral Pull (operation {})\n\nRumi will read ledger block **{}** and compare it with the exact collateral transfer already pinned for operation **{}**. This check does not send another transfer or move additional funds. If the block is not a direct exact match, the operation remains held.",
                request.operation_id, block_index, request.operation_id
            )),
            Err(_) => Ok("## Verify Vault Collateral Pull\n\nThe operation ID and block index could not be decoded. Verify the request in Rumi before approving.".into()),
        },

        "borrow_from_vault" => {
            match try_decode_vault_arg(arg, "borrow_from_vault")? {
                Some(vault_arg) => Ok(format!(
                    "## Borrow icUSD\n\n\
                    You are borrowing **{}** from vault #{}.\n\n\
                    This will:\n\
                    - Transfer icUSD to your wallet\n\
                    - Decrease your collateral ratio\n\n\
                    *A small borrowing fee will be applied.*",
                    format_icusd_amount(vault_arg.amount),
                    vault_arg.vault_id
                )),
                None => Ok(
                    "## Borrow icUSD\n\n\
                    You are borrowing icUSD from your vault.\n\n\
                    This will:\n\
                    - Transfer icUSD to your wallet\n\
                    - Decrease your collateral ratio\n\n\
                    *A small borrowing fee will be applied.*".to_string()
                ),
            }
        }
        
        "repay_to_vault_with_three_usd" => {
            let request = Decode!(arg, crate::three_usd_repayment::ThreeUsdRepaymentArg)
                .map_err(|_| "Invalid 3USD repayment arguments".to_string())?;
            Ok(format!("## Repay with 3USD\n\nAuthorize up to **{} 3USD** to repay vault #{} from ledger {}. The actual payment is capped at the current debt and valued at the pool virtual price, with at least **{} icUSD** of debt reduction unless less debt remains. No liquidation penalty or collateral transfer is included. A full repayment keeps your vault open. Operation #{} reuses its exact payment on retry.",
                format!("{}.{:08}", request.max_three_usd_e8s / 100_000_000, request.max_three_usd_e8s % 100_000_000), request.vault_id, request.ledger,
                format!("{}.{:08}", request.min_debt_reduction_e8s / 100_000_000, request.min_debt_reduction_e8s % 100_000_000), request.operation_id))
        }
        "reconcile_three_usd_repayment" => {
            let (operation_id, block_index) = candid::decode_args::<(u64, Nat)>(arg)
                .map_err(|_| "Invalid 3USD repayment receipt arguments".to_string())?;
            Ok(format!("## Check 3USD repayment receipt\n\nVerify ledger block {block_index} for your existing repayment operation #{operation_id}. Only an exact payment proof can reduce the reserved vault debt. No new token transfer is submitted."))
        }
        "repay_to_vault_with_stable" => {
            let arg = Decode!(arg, crate::VaultArgWithToken).map_err(|_| "Invalid stable repayment arguments".to_string())?;
            if crate::state::read_state(|s| s.has_pending_nicp_claim(arg.vault_id)) {
                let token = match arg.token_type { crate::StableTokenType::CKUSDT => "ckUSDT", crate::StableTokenType::CKUSDC => "ckUSDC" };
                Ok(format!("## Repay Vault 51 with {}\n\nRepay up to **{}** of accrued icUSD debt using {}. The protocol fee and token ledger fee are additional; the total token debit depends on the actual debt and current fee. Check the amount and allowance in Rumi before approving. If accrued debt exceeds your authorized debt maximum, refresh and authorize a higher amount to repay in full.", token, format_icusd_amount(arg.amount), token))
            } else {
                Ok("## Repay Vault with Stablecoin\n\nRepay debt using the selected stablecoin. A protocol fee and ledger fee may apply; check the amount and allowance in Rumi.".into())
            }
        }
        "repay_to_vault" => {
            match try_decode_vault_arg(arg, "repay_to_vault")? {
                Some(vault_arg) if crate::state::read_state(|s| s.has_pending_nicp_claim(vault_arg.vault_id)) => Ok(format!(
                    "## Repay Vault 51 icUSD\n\nYou authorize repayment of **up to {}** from your balance. The actual debit is capped at the freshly accrued debt. If interest causes the debt to exceed this maximum, refresh and authorize a higher amount to repay in full.",
                    format_icusd_amount(vault_arg.amount)
                )),
                Some(vault_arg) => Ok(format!(
                    "## Repay icUSD\n\n\
                    You are repaying **{}** to vault #{}.\n\n\
                    This will:\n\
                    - Burn the icUSD from your balance\n\
                    - Increase your collateral ratio",
                    format_icusd_amount(vault_arg.amount),
                    vault_arg.vault_id
                )),
                None => Ok(
                    "## Repay icUSD\n\n\
                    You are repaying icUSD to your vault.\n\n\
                    This will:\n\
                    - Burn the icUSD from your balance\n\
                    - Increase your collateral ratio".to_string()
                ),
            }
        }

        "repay_and_close_vault" => {
            match try_decode_vault_arg(arg, "repay_and_close_vault")? {
                Some(vault_arg) => Ok(format!(
                    "## Repay and Close Vault\n\n\
                    You are repaying **{}** to vault #{} and closing it.\n\n\
                    This will:\n\
                    - Burn the icUSD from your balance\n\
                    - Return all remaining collateral to your wallet\n\
                    - Remove the vault from the protocol",
                    format_icusd_amount(vault_arg.amount),
                    vault_arg.vault_id
                )),
                None => Ok(
                    "## Repay and Close Vault\n\n\
                    You are repaying icUSD to your vault and closing it.\n\n\
                    This will:\n\
                    - Burn the icUSD from your balance\n\
                    - Return all remaining collateral to your wallet\n\
                    - Remove the vault from the protocol".to_string()
                ),
            }
        }

        "close_vault" => {
            match try_decode_u64(arg, "close_vault")? {
                Some(vault_id) => Ok(format!(
                    "## Close Vault\n\n\
                    You are closing vault #{}.\n\n\
                    **Requirements:**\n\
                    - Debt must be zero (tiny dust may be forgiven)\n\
                    - Withdraw all collateral before closing\n\n\
                    Closing this vault does not transfer collateral.",
                    vault_id
                )),
                None => Ok(
                    "## Close Vault\n\n\
                    You are closing your vault.\n\n\
                    **Requirements:**\n\
                    - Debt must be zero (tiny dust may be forgiven)\n\
                    - Withdraw all collateral before closing\n\n\
                    Closing this vault does not transfer collateral.".to_string()
                ),
            }
        }
        
        "withdraw_collateral" => {
            // Argument is the VAULT ID (nat64); withdrawal requires zero debt
            // and withdraws the vault's entire collateral balance.
            match try_decode_u64(arg, "withdraw_collateral")? {
                Some(vault_id) => {
                    let (symbol, _decimals) = resolve_collateral_for_vault(vault_id);
                    Ok(format!(
                        "## Withdraw Collateral\n\n\
                        You are withdrawing all **{}** collateral from debt-free vault #{}.\n\n\
                        This action requires the vault to have no outstanding icUSD debt.",
                        symbol,
                        vault_id
                    ))
                }
                None => Ok(
                    "## Withdraw Collateral\n\n\
                    You are withdrawing all collateral from your debt-free vault.\n\n\
                    This action requires the vault to have no outstanding icUSD debt.".to_string()
                ),
            }
        }
        
        "reconcile_owner_withdrawal" => {
            let (vault_id, block) = candid::decode_args::<(u64, u64)>(arg)
                .map_err(|_| "Invalid withdrawal receipt arguments".to_string())?;
            Ok(format!("## Verify withdrawal for vault #{vault_id}\n\nCheck ledger block {block} against your pending withdrawal. A matching receipt records the withdrawal and closes the vault if originally requested. No new transfer is sent."))
        }

        "withdraw_and_close_vault" => {
            match try_decode_u64(arg, "withdraw_and_close_vault")? {
                Some(vault_id) => Ok(format!(
                    "## Withdraw and Close Vault\n\n\
                    You are withdrawing all collateral and closing vault #{}.\n\n\
                    **Requirements:**\n\
                    - All borrowed icUSD must be repaid first\n\n\
                    For ICRC collateral, the ledger fee is deducted from the amount returned to your wallet.",
                    vault_id
                )),
                None => Ok(
                    "## Withdraw and Close Vault\n\n\
                    You are withdrawing all collateral and closing your vault.\n\n\
                    **Requirements:**\n\
                    - All borrowed icUSD must be repaid first\n\n\
                    For ICRC collateral, the ledger fee is deducted from the amount returned to your wallet.".to_string()
                ),
            }
        }
        
        "liquidate_vault" => {
            match try_decode_u64(arg, "liquidate_vault")? {
                Some(vault_id) => Ok(format!(
                    "## Liquidate Vault\n\n\
                    You are liquidating vault #{} which is undercollateralized.\n\n\
                    This will:\n\
                    - Use your icUSD balance to cover the debt (the backend determines the amount)\n\
                    - Transfer the vault's collateral to liquidators\n\n\
                    *You will receive a liquidation reward.*",
                    vault_id
                )),
                None => Ok(
                    "## Liquidate Vault\n\n\
                    You are liquidating an undercollateralized vault.\n\n\
                    This will:\n\
                    - Use your icUSD balance to cover the debt (the backend determines the amount)\n\
                    - Transfer the vault's collateral to liquidators\n\n\
                    *You will receive a liquidation reward.*".to_string()
                ),
            }
        }
        
        "liquidate_vault_partial" => {
            match try_decode_u64_pair(arg, "liquidate_vault_partial")? {
                Some((vault_id, amount)) => Ok(format!(
                    "## Partial Liquidation\n\n\
                    You are partially liquidating vault #{} for **{}**.\n\n\
                    This will:\n\
                    - Repay part of the vault's debt\n\
                    - Transfer proportional collateral to you at a discount\n\n\
                    *You will receive the collateral at a discount to market rate.*",
                    vault_id,
                    format_icusd_amount(amount)
                )),
                None => Ok(
                    "## Partial Liquidation\n\n\
                    You are partially liquidating an undercollateralized vault.\n\n\
                    This will:\n\
                    - Repay part of the vault's debt\n\
                    - Transfer proportional collateral to you at a discount\n\n\
                    *You will receive the collateral at a discount to market rate.*".to_string()
                ),
            }
        }
        
        "provide_liquidity" => {
            Ok("## Provide Liquidity\n\nNew deposits to the legacy liquidity pool are disabled. This call will fail before any icUSD transfer. Refresh Rumi to see the withdrawal-only page.".to_string())
        }
        
        "withdraw_liquidity" => {
            Ok("## Withdraw Liquidity\n\nThis legacy method is disabled. Refresh Rumi and use the withdrawal method with a request ID; no funds will move from this call.".to_string())
        }

        "withdraw_liquidity_with_id" => {
            match Decode!(arg, u128, u64) {
                Ok((request_id, amount)) => Ok(format!(
                    "## Withdraw Liquidity\n\nYou are requesting **{}** from the legacy backend liquidity pool to your connected wallet. Request ID: **{}**. The backend mints icUSD for a successful withdrawal and reduces your recorded liquidity by the same amount; it does not return the deposited tokens.",
                    format_icusd_exact_amount(amount), request_id
                )),
                Err(_) => Ok("## Withdraw Liquidity\n\nThe request ID and amount could not be decoded. Verify both in Rumi before approving.".to_string()),
            }
        }
        
        "claim_liquidity_returns" => {
            Ok("## Claim Historical ICP Returns\n\nThis legacy claim method is held for safe payout reconciliation. The call will fail before any ICP transfer; your recorded return balance remains unchanged.".to_string())
        }
        
        "redeem_collateral" => {
            // Argument: (principal, nat64) — the collateral type to receive and
            // the icUSD amount to redeem. Generic, collateral-aware redemption.
            match try_decode_principal_u64(arg, "redeem_collateral")? {
                Some((collateral_type, amount)) => {
                    let (symbol, _decimals) = resolve_collateral_display(Some(collateral_type));
                    Ok(format!(
                        "## Redeem icUSD for {}\n\n\
                        You are redeeming **{}** for {}.\n\n\
                        This will:\n\
                        - Burn your icUSD\n\
                        - Transfer {} to your wallet at the current oracle rate\n\n\
                        *A small redemption fee may apply.*",
                        symbol,
                        format_icusd_amount(amount),
                        symbol,
                        symbol
                    ))
                }
                None => Ok(
                    "## Redeem icUSD for Collateral\n\n\
                    You are redeeming icUSD for collateral.\n\n\
                    This will:\n\
                    - Burn your icUSD\n\
                    - Transfer collateral to your wallet at the current oracle rate\n\n\
                    *A small redemption fee may apply.*".to_string()
                ),
            }
        }

        "redeem_quoted" => {
            let request = Decode!(arg, crate::RedeemQuotedRequest)
                .map_err(|_| "Invalid quoted redemption arguments; consent preview unavailable".to_string())?;
            let (symbol, decimals) = resolve_collateral_display(Some(request.expected_collateral_type));
            Ok(format!(
                "## Redeem icUSD for {}\n\nYou authorize pulling **{} icUSD** from your wallet for redemption into **{} (collateral type {})**. The requested minimum is **{} net collateral in that asset**. The live quote, collateral fee, and ledger transfer fee determine the final payout; this preview cannot promise a dynamic amount. The call burns the pulled icUSD and queues the collateral payout only if the fresh quote still selects this asset and meets your minimum.",
                symbol,
                format_icusd_exact_amount(request.amount_e8s),
                symbol,
                request.expected_collateral_type,
                format_collateral_amount(request.min_net_collateral_raw, decimals, &symbol),
            ))
        }

        "redeem_reserves" => {
            let (amount, preferred_token) = candid::decode_args::<(u64, Option<Principal>)>(arg)
                .map_err(|_| "Invalid reserve redemption arguments; consent preview unavailable".to_string())?;
            let (selected_ledger, symbol) = crate::state::read_state(|state| {
                let selected = match preferred_token {
                    Some(token)
                        if Some(token) == state.ckusdt_ledger_principal
                            || Some(token) == state.ckusdc_ledger_principal => token,
                    Some(_) => return None,
                    None => state
                        .ckusdt_ledger_principal
                        .or(state.ckusdc_ledger_principal)?,
                };
                let symbol = if Some(selected) == state.ckusdt_ledger_principal {
                    "ckUSDT"
                } else {
                    "ckUSDC"
                };
                Some((selected, symbol))
            })
            .ok_or_else(|| {
                "Preferred reserve token is unsupported or no reserve ledger is configured; consent preview refused".to_string()
            })?;
            Ok(format!(
                "## Redeem icUSD from reserves\n\nYou authorize pulling **{} icUSD** from your wallet for payout from the selected **{}** reserve ledger **{}**. The redemption fee, redemption-margin ratio, and reserve-ledger transfer fees determine the net payout, so this preview cannot promise a fixed net amount. If this selected reserve lacks enough liquidity, the action is held before any icUSD is pulled; it does not switch assets or use vault collateral. If the pull later succeeds, the operation follows its durable payout, refund, or recovery record until resolved.",
                format_icusd_exact_amount(amount), symbol, selected_ledger
            ))
        }

        "withdraw_partial_collateral" => {
            let request = Decode!(arg, VaultArg)
                .map_err(|_| "Invalid partial collateral withdrawal arguments; consent preview unavailable".to_string())?;
            let (symbol, decimals, native_xrp) = crate::state::read_state(|state| {
                let vault = state.vault_id_to_vaults.get(&request.vault_id)?;
                let config = state.get_collateral_config(&vault.collateral_type)?;
                Some((
                    config
                        .symbol
                        .clone()
                        .unwrap_or_else(|| UNKNOWN_COLLATERAL_LABEL.to_string()),
                    config.decimals,
                    config.is_native_xrp(),
                ))
            })
            .ok_or_else(|| {
                format!(
                    "Vault #{} or its collateral configuration is unavailable; consent preview refused",
                    request.vault_id,
                )
            })?;
            let payout = if native_xrp {
                format!("The requested {} is recorded as an XRP claim for the calling wallet; it is not an immediate ledger payout. The claim must be settled to its chosen XRPL destination later, and the claimant-paid XRPL network fee is deducted at settlement.", format_collateral_amount(request.amount, decimals, &symbol))
            } else {
                format!("The requested {} is debited from vault #{} and paid to the calling wallet less the collateral ledger fee. The exact net payout depends on that ledger's current fee.", format_collateral_amount(request.amount, decimals, &symbol), request.vault_id)
            };
            Ok(format!(
                "## Withdraw Partial Collateral\n\n{} This reduces vault #{} collateral and may lower its collateral ratio; the withdrawal is accepted only if the resulting vault remains within protocol risk limits. The amount shown is the requested gross amount, not a promise of the net amount received.",
                payout, request.vault_id
            ))
        }

        "borrow_to_xrpl" => {
            let request = Decode!(arg, crate::xrpl_icusd::types::BorrowToXrplArg)
                .map_err(|_| "Invalid XRPL borrowing arguments; consent preview unavailable".to_string())?;
            let network = request.network.name();
            Ok(format!(
                "## Borrow icUSD to XRPL\n\nYou request a gross borrow of **{} icUSD** from vault #{} to XRPL {} recipient **{}**. The current borrowing fee is deducted from the gross amount, so the net issued icUSD delivered is determined by the live fee quote and is not shown as a fixed amount here. Vault debt increases by the gross borrow and its collateral ratio decreases; the request nonce binds retries to the same operation. The recipient must have the required icUSD trust line.",
                format_icusd_exact_amount(request.gross_e8s), request.vault_id, network,
                request.recipient
            ))
        }

        "redeem_icp" => {
            match try_decode_u64(arg, "redeem_icp")? {
                Some(amount) => Ok(format!(
                    "## Redeem icUSD for ICP\n\n\
                    You are redeeming **{}** for ICP.\n\n\
                    This will:\n\
                    - Burn your icUSD\n\
                    - Transfer ICP to your wallet at the current oracle rate\n\n\
                    *A small redemption fee may apply.*",
                    format_icusd_amount(amount)
                )),
                None => Ok(
                    "## Redeem icUSD for ICP\n\n\
                    You are redeeming icUSD for ICP.\n\n\
                    This will:\n\
                    - Burn your icUSD\n\
                    - Transfer ICP to your wallet at the current oracle rate\n\n\
                    *A small redemption fee may apply.*".to_string()
                ),
            }
        }
        
        // ─── Push-deposit methods (Oisy wallet integration) ───
        "open_vault_with_deposit" => {
            match try_decode_u64(arg, "open_vault_with_deposit")? {
                Some(borrow_amount) if borrow_amount > 0 => Ok(format!(
                    "## Create Vault (Push-Deposit)\n\n\
                    You are creating a new vault using collateral you deposited to your deposit account.\n\n\
                    Requested initial borrow: **{}**\n\n\
                    This will:\n\
                    - Sweep deposited collateral into the protocol\n\
                    - Create a new vault\n\
                    - Borrow the requested icUSD amount\n\n\
                    *Minimum collateral ratio: 150%*",
                    format_icusd_amount(borrow_amount)
                )),
                _ => Ok(
                    "## Create Vault (Push-Deposit)\n\n\
                    You are creating a new vault using collateral you deposited to your deposit account.\n\n\
                    This will:\n\
                    - Sweep deposited collateral into the protocol\n\
                    - Create a new vault that you can borrow icUSD against\n\n\
                    *Minimum collateral ratio: 150%*".to_string()
                ),
            }
        }

        "add_margin_with_deposit" => {
            match try_decode_u64(arg, "add_margin_with_deposit")? {
                Some(vault_id) => Ok(format!(
                    "## Add Collateral (Push-Deposit)\n\n\
                    You are adding collateral to vault #{} using funds from your deposit account.\n\n\
                    This will sweep your deposited collateral and increase your vault's collateral ratio.",
                    vault_id
                )),
                None => Ok(
                    "## Add Collateral (Push-Deposit)\n\n\
                    You are adding collateral to your vault using funds from your deposit account.\n\n\
                    This will increase your collateral ratio and reduce liquidation risk.".to_string()
                ),
            }
        }

        "get_deposit_account" => {
            Ok("## Get Deposit Account\n\n\
                This is a read-only query that returns your deposit account address.\n\
                No funds will be moved.".to_string())
        }

        "settle_xrp_claim" => match Decode!(arg, u64, String) {
            Ok((claim_id, destination)) => match xrp_claim_consent_preview(claim_id, caller) {
                XrpClaimConsentPreview::Ready(amount) => Ok(format!(
                    "## Settle XRP Claim\n\nYou are paying claim #{}: **{}** from the vault's custody address to destination {:?}. The displayed amount is net of the claimant-paid XRPL network fee.",
                    claim_id, amount, destination
                )),
                XrpClaimConsentPreview::PriorSettlement { destination: previous, destination_tag } => Ok(format!(
                    "## Settle XRP Claim\n\n{}",
                    describe_prior_xrp_settlement(claim_id, previous, destination_tag, &destination, None)
                )),
                XrpClaimConsentPreview::Unavailable => Ok(format!(
                    "## Settle XRP Claim\n\nThe payout amount for claim #{} is unavailable in this consent preview. Destination: {:?}. Verify the claim amount in Rumi before approving.",
                    claim_id, destination
                )),
            },
            Err(_) => Ok("## Settle XRP Claim\n\nThe claim id, payout amount, and destination could not be decoded for this consent preview. Verify them in Rumi before approving.".to_string()),
        },
        "settle_xrp_claim_with_tag" => match Decode!(arg, u64, String, u32) {
            Ok((claim_id, destination, tag)) => match xrp_claim_consent_preview(claim_id, caller) {
                XrpClaimConsentPreview::Ready(amount) => Ok(format!(
                    "## Settle XRP Claim\n\nYou are paying claim #{}: **{}** from the vault's custody address to destination {:?} with destination tag {}. The displayed amount is net of the claimant-paid XRPL network fee.",
                    claim_id, amount, destination, tag
                )),
                XrpClaimConsentPreview::PriorSettlement { destination: previous, destination_tag } => Ok(format!(
                    "## Settle XRP Claim\n\n{}",
                    describe_prior_xrp_settlement(claim_id, previous, destination_tag, &destination, Some(tag))
                )),
                XrpClaimConsentPreview::Unavailable => Ok(format!(
                    "## Settle XRP Claim\n\nThe payout amount for claim #{} is unavailable in this consent preview. Destination: {:?}, tag {}. Verify the claim amount in Rumi before approving.",
                    claim_id, destination, tag
                )),
            },
            Err(_) => Ok("## Settle XRP Claim\n\nThe claim id, payout amount, destination, and destination tag could not be decoded for this consent preview. Verify them in Rumi before approving.".to_string()),
        },

        // Query methods don't need consent messages, but we handle them gracefully
        "get_fees" | "get_liquidity_status" | "get_protocol_status" |
        "get_vaults" | "get_vault_history" | "get_events" |
        "get_redemption_rate" | "get_liquidatable_vaults" | "http_request" => {
            Ok(format!(
                "## Query: {}\n\n\
                This is a read-only query that does not modify any state.",
                method
            ))
        }
        
        _ => {
            // Unknown method - provide a generic message
            Ok(format!(
                "## Rumi Protocol Action\n\n\
                You are calling the **{}** method on the Rumi Protocol.\n\n\
                *Please verify this action before approving.*",
                method
            ))
        }
    }
}

/// ICRC-21: Get consent message for a canister call
pub fn icrc21_canister_call_consent_message(
    request: ConsentMessageRequest,
) -> Icrc21ConsentMessageResult {
    validate_consent_request(&request)?;
    let message = match generate_consent_message(&request.method, &request.arg) {
        Ok(msg) => {
            ic_cdk::println!("[ICRC21] Generated message successfully for method: {}", request.method);
            msg
        },
        Err(description) => {
            ic_cdk::println!("[ICRC21] Error generating message: {}", description);
            return Err(Icrc21Error::ConsentMessageUnavailable(ErrorInfo {
                description,
            }));
        }
    };

    let consent_message = match &request.user_preferences.device_spec {
        Some(DeviceSpec::LineDisplay { characters_per_line, lines_per_page }) => {
            // Format for line displays (hardware wallets)
            let chars = *characters_per_line as usize;
            let lines = *lines_per_page as usize;
            
            // Simple line breaking - split by newlines first, then wrap long lines
            let all_lines: Vec<String> = message
                .lines()
                .flat_map(|line| {
                    // Remove markdown formatting for line displays
                    let clean_line = line
                        .replace("##", "")
                        .replace("**", "")
                        .replace("*", "")
                        .trim()
                        .to_string();
                    
                    if clean_line.is_empty() {
                        vec![]
                    } else if clean_line.len() <= chars {
                        vec![clean_line]
                    } else {
                        // Word wrap
                        let mut wrapped = Vec::new();
                        let mut current_line = String::new();
                        for word in clean_line.split_whitespace() {
                            if current_line.is_empty() {
                                current_line = word.to_string();
                            } else if current_line.len() + 1 + word.len() <= chars {
                                current_line.push(' ');
                                current_line.push_str(word);
                            } else {
                                wrapped.push(current_line);
                                current_line = word.to_string();
                            }
                        }
                        if !current_line.is_empty() {
                            wrapped.push(current_line);
                        }
                        wrapped
                    }
                })
                .collect();
            
            // Split into pages
            let pages: Vec<LineDisplayPage> = all_lines
                .chunks(lines)
                .map(|chunk| LineDisplayPage {
                    lines: chunk.to_vec(),
                })
                .collect();
            
            ConsentMessage::LineDisplayMessage { pages }
        }
        _ => {
            // Generic display - use markdown
            ConsentMessage::GenericDisplayMessage(message)
        }
    };

    Ok(ConsentInfo {
        metadata: ConsentMessageMetadata {
            language: request.user_preferences.metadata.language,
            utc_offset_minutes: request.user_preferences.metadata.utc_offset_minutes,
        },
        consent_message,
    })
}

/// ICRC-28: Return trusted origins for this canister
/// This allows signers to verify which frontends are trusted
pub fn icrc28_trusted_origins() -> Icrc28TrustedOriginsResponse {
    Icrc28TrustedOriginsResponse {
        trusted_origins: vec![
            "https://tcfua-yaaaa-aaaap-qrd7q-cai.icp0.io".to_string(),
            "https://tcfua-yaaaa-aaaap-qrd7q-cai.raw.icp0.io".to_string(),
            "https://rumi.finance".to_string(),
            "https://www.rumi.finance".to_string(),
            "https://app.rumiprotocol.com".to_string(),
            "https://app.rumiprotocol.xyz".to_string(),
            "https://rumiprotocol.io".to_string(),
        ],
    }
}

/// ICRC-10: Return supported standards
pub fn icrc10_supported_standards() -> Vec<StandardRecord> {
    vec![
        StandardRecord {
            name: "ICRC-21".to_string(),
            url: "https://github.com/dfinity/ICRC/blob/main/ICRCs/ICRC-21/ICRC-21.md".to_string(),
        },
        StandardRecord {
            name: "ICRC-28".to_string(),
            url: "https://github.com/dfinity/ICRC/blob/main/ICRCs/ICRC-28/ICRC-28.md".to_string(),
        },
    ]
}

#[derive(CandidType, Deserialize, Clone, Debug)]
pub struct StandardRecord {
    pub name: String,
    pub url: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use candid::Encode;

    #[test]
    fn three_usd_repayment_consent_binds_token_limit_vault_and_minimum_credit() {
        let request = crate::three_usd_repayment::ThreeUsdRepaymentArg {
            vault_id: 51, operation_id: 9, ledger: sample_ct(), max_three_usd_e8s: 123_000_000,
            min_debt_reduction_e8s: 100_000_000,
        };
        let message = generate_consent_message("repay_to_vault_with_three_usd", &Encode!(&request).unwrap()).unwrap();
        assert!(message.contains("1.23000000 3USD"));
        assert!(message.contains("vault #51"));
        assert!(message.contains(&sample_ct().to_text()));
        assert!(message.contains("1.00000000 icUSD"));
        assert!(message.contains("keeps your vault open"));
        assert!(generate_consent_message("repay_to_vault_with_three_usd", &[]).is_err());
    }

    // A stand-in ledger principal for decode round-trip tests (ckBTC ledger).
    fn sample_ct() -> Principal {
        Principal::from_text("mxzaz-hqaaa-aaaar-qaada-cai").unwrap()
    }

    fn request(arg_len: usize) -> ConsentMessageRequest {
        ConsentMessageRequest {
            method: "borrow".to_string(),
            arg: vec![0; arg_len],
            user_preferences: ConsentMessageSpec {
                metadata: ConsentMessageMetadata {
                    language: "en".to_string(),
                    utc_offset_minutes: None,
                },
                device_spec: None,
            },
        }
    }

    #[test]
    fn consent_argument_limit_accepts_boundary_and_rejects_oversize() {
        assert!(validate_consent_request(&request(MAX_CONSENT_ARG_BYTES)).is_ok());
        assert!(matches!(
            validate_consent_request(&request(MAX_CONSENT_ARG_BYTES + 1)),
            Err(Icrc21Error::ConsentMessageUnavailable(_))
        ));
    }

    #[test]
    fn consent_ingress_filter_is_method_scoped_and_inclusive_at_boundary() {
        assert!(consent_ingress_allowed(
            "icrc21_canister_call_consent_message",
            MAX_CONSENT_INGRESS_BYTES
        ));
        assert!(!consent_ingress_allowed(
            "icrc21_canister_call_consent_message",
            MAX_CONSENT_INGRESS_BYTES + 1
        ));
        assert!(consent_ingress_allowed(
            "open_vault",
            MAX_CONSENT_INGRESS_BYTES + 1
        ));
    }

    #[test]
    fn consent_request_rejects_unbounded_strings_and_zero_line_dimensions() {
        let mut oversized_method = request(0);
        oversized_method.method = "m".repeat(MAX_CONSENT_METHOD_BYTES + 1);
        assert!(validate_consent_request(&oversized_method).is_err());

        let mut oversized_language = request(0);
        oversized_language.user_preferences.metadata.language =
            "l".repeat(MAX_CONSENT_LANGUAGE_BYTES + 1);
        assert!(validate_consent_request(&oversized_language).is_err());

        for (characters_per_line, lines_per_page) in [(0, 1), (1, 0)] {
            let mut invalid_display = request(0);
            invalid_display.user_preferences.device_spec = Some(DeviceSpec::LineDisplay {
                characters_per_line,
                lines_per_page,
            });
            assert!(validate_consent_request(&invalid_display).is_err());
        }
    }

    #[test]
    fn format_collateral_amount_respects_decimals_and_symbol() {
        // 8-decimal ICP
        assert_eq!(format_collateral_amount(400_000, 8, "ICP"), "0.004 ICP");
        // 6-decimal XRP (drops)
        assert_eq!(format_collateral_amount(400_000, 6, "XRP"), "0.4 XRP");
        // 18-decimal ckETH — the fixed /1e8 divisor would have understated this
        // by 10 orders of magnitude and labeled it ICP.
        assert_eq!(
            format_collateral_amount(4_000_000_000_000_000, 18, "ckETH"),
            "0.004 ckETH"
        );
        assert_eq!(
            format_collateral_amount(1, 18, "ckETH"),
            "0.000000000000000001 ckETH"
        );
        // Whole number trims the trailing dot.
        assert_eq!(format_collateral_amount(500_000_000, 8, "ICP"), "5 ICP");
        // Zero.
        assert_eq!(format_collateral_amount(0, 8, "ckXAUT"), "0 ckXAUT");
    }

    #[test]
    fn decode_open_vault_preserves_collateral_type() {
        let ct = sample_ct();
        let arg = Encode!(&1_000_000u64, &Some(ct)).unwrap();
        assert_eq!(
            try_decode_u64_opt_principal(&arg, "open_vault").unwrap(),
            Some((1_000_000u64, Some(ct)))
        );
    }

    #[test]
    fn decode_open_vault_none_collateral_type() {
        let none: Option<Principal> = None;
        let arg = Encode!(&2_000_000u64, &none).unwrap();
        assert_eq!(
            try_decode_u64_opt_principal(&arg, "open_vault").unwrap(),
            Some((2_000_000u64, None))
        );
    }

    #[test]
    fn decode_open_vault_and_borrow_preserves_collateral_type() {
        let ct = sample_ct();
        let arg = Encode!(&1_000_000u64, &500_000u64, &Some(ct)).unwrap();
        assert_eq!(
            try_decode_u64_u64_opt_principal(&arg, "open_vault_and_borrow").unwrap(),
            Some((1_000_000u64, 500_000u64, Some(ct)))
        );
    }

    #[test]
    fn decode_redeem_collateral() {
        let ct = sample_ct();
        let arg = Encode!(&ct, &750_000u64).unwrap();
        assert_eq!(
            try_decode_principal_u64(&arg, "redeem_collateral").unwrap(),
            Some((ct, 750_000u64))
        );
    }

    #[test]
    fn consent_text_matches_fund_source_and_effect() {
        crate::state::replace_state(crate::state::State::default());
        let liquidation = generate_consent_message("liquidate_vault", &Encode!(&7u64).unwrap()).unwrap();
        assert!(liquidation.contains("your icUSD balance"));
        assert!(!liquidation.contains("stability pool"));
        let provide = generate_consent_message("provide_liquidity", &Encode!(&100_000_000u64).unwrap()).unwrap();
        assert!(provide.contains("legacy liquidity pool"));
        assert!(provide.contains("disabled"));
        assert!(provide.contains("before any icUSD transfer"));
        let withdraw = generate_consent_message("withdraw_liquidity_with_id", &Encode!(&7u128, &100_000_000u64).unwrap()).unwrap();
        assert!(withdraw.contains("backend mints icUSD"));
        assert!(withdraw.contains("does not return the deposited tokens"));
        assert!(withdraw.contains("1.00000000"));
        assert!(withdraw.contains("Request ID: **7**"));
        let precise = generate_consent_message("withdraw_liquidity_with_id", &Encode!(&8u128, &1u64).unwrap()).unwrap();
        assert!(precise.contains("0.00000001 icUSD"));
        let legacy_withdraw = generate_consent_message("withdraw_liquidity", &Encode!(&100_000_000u64).unwrap()).unwrap();
        assert!(legacy_withdraw.contains("disabled"));
        let held_claim = generate_consent_message("claim_liquidity_returns", &Encode!().unwrap()).unwrap();
        assert!(held_claim.contains("held for safe payout reconciliation"));
        assert!(held_claim.contains("before any ICP transfer"));
        let close = generate_consent_message("close_vault", &Encode!(&7u64).unwrap()).unwrap();
        assert!(close.contains("does not transfer collateral"));
        let repay_close = generate_consent_message("repay_and_close_vault", &Encode!(&VaultArg { vault_id: 7, amount: 10 }).unwrap()).unwrap();
        assert!(repay_close.contains("Return all remaining collateral"));
        let withdraw_collateral = generate_consent_message("withdraw_collateral", &Encode!(&7u64).unwrap()).unwrap();
        assert!(withdraw_collateral.contains("all"));
        assert!(withdraw_collateral.contains("no outstanding icUSD debt"));
    }

    #[test]
    fn v2_collateral_consent_names_operation_id_and_exact_effect() {
        crate::state::replace_state(crate::state::State::default());
        let open = OpenVaultV2Args {
            operation_id: 41,
            collateral_amount: 100_000_000,
            collateral_type: None,
        };
        let open_message = generate_consent_message("open_vault_v2", &Encode!(&open).unwrap()).unwrap();
        assert!(open_message.contains("operation **41**"));
        assert!(open_message.contains("pull **1 collateral**"));

        let compound = OpenVaultAndBorrowV2Args {
            operation_id: 42,
            collateral_amount: 200_000_000,
            borrow_amount: 350_000_000,
            collateral_type: None,
        };
        let compound_message = generate_consent_message("open_vault_and_borrow_v2", &Encode!(&compound).unwrap()).unwrap();
        assert!(compound_message.contains("operation **42**"));
        assert!(compound_message.contains("borrow **3.50000000 icUSD**"));

        let margin = AddMarginV2Args { operation_id: 43, vault_id: 9, amount: 25_000_000 };
        let margin_message = generate_consent_message("add_margin_to_vault_v2", &Encode!(&margin).unwrap()).unwrap();
        assert!(margin_message.contains("operation 43"));
        assert!(margin_message.contains("vault #9"));
        assert!(margin_message.contains("25000000 smallest units"));
        assert!(margin_message.contains("held for recovery"));

        let legacy = generate_consent_message("open_vault", &Encode!(&100_000_000u64, &None::<Principal>).unwrap()).unwrap();
        assert!(legacy.contains("disabled"));
        assert!(legacy.contains("No collateral will be pulled"));

        let ack = VaultOperationIdArg { operation_id: 43 };
        let ack_message = generate_consent_message("ack_vault_operation", &Encode!(&ack).unwrap()).unwrap();
        assert!(ack_message.contains("exact result is no longer available"));
        assert!(ack_message.contains("can never execute again"));

        let receipt_message = generate_consent_message(
            "reconcile_vault_collateral_pull_from_block",
            &Encode!(&ack, &55u64).unwrap(),
        ).unwrap();
        assert!(receipt_message.contains("ledger block **55**"));
        assert!(receipt_message.contains("does not send another transfer"));
    }

    #[test]
    fn xrp_settlement_consent_shows_amount_destination_and_tag() {
        let claimant = Principal::management_canister();
        let mut state = crate::state::State::default();
        state.xrp_claims.insert(42, crate::state::XrpClaim {
            claimant,
            drops: 1_234_567,
            custody_owner: Principal::anonymous(),
            custody_nonce: 1,
            created_at_ns: 0,
            settlement: None,
            quarantine_reason: None,
        });
        state.xrp_claims.insert(43, crate::state::XrpClaim {
            claimant,
            drops: 2_000_020,
            custody_owner: Principal::anonymous(),
            custody_nonce: 2,
            created_at_ns: 0,
            settlement: None,
            quarantine_reason: None,
        });
        state.xrp_claims.insert(44, crate::state::XrpClaim {
            claimant,
            drops: 3_000_000,
            custody_owner: Principal::anonymous(),
            custody_nonce: 3,
            created_at_ns: 0,
            settlement: Some(crate::state::XrpSettlement {
                tx_hash: "DEADBEEF".to_string(),
                last_ledger_sequence: 100,
                source_sequence: Some(5),
                destination: Some("rPriorDestination".to_string()),
                destination_tag: Some(77),
            }),
            quarantine_reason: None,
        });
        crate::state::replace_state(state);
        assert_eq!(format_xrp_drops(2_000_000), "2 XRP");
        assert_eq!(format_xrp_drops(1_234_547), "1.234547 XRP");

        let destination = "rExampleDestination".to_string();
        let untagged = generate_consent_message_for_caller(
            "settle_xrp_claim",
            &Encode!(&42u64, &destination).unwrap(),
            claimant,
        ).unwrap();
        assert!(untagged.contains("rExampleDestination"));
        assert!(untagged.contains("claim #42"));
        assert!(untagged.contains("1.234547 XRP"));
        let tagged = generate_consent_message_for_caller(
            "settle_xrp_claim_with_tag",
            &Encode!(&43u64, &destination, &1234u32).unwrap(),
            claimant,
        ).unwrap();
        assert!(tagged.contains("rExampleDestination"));
        assert!(tagged.contains("destination tag 1234"));
        assert!(tagged.contains("2 XRP"));
        let pending = generate_consent_message_for_caller(
            "settle_xrp_claim_with_tag",
            &Encode!(&44u64, &destination, &1234u32).unwrap(),
            claimant,
        ).unwrap();
        assert!(pending.contains("rPriorDestination"));
        assert!(pending.contains("tag 77"));
        assert!(pending.contains("rExampleDestination"));
        assert!(pending.contains("tag 1234"));
        assert!(pending.contains("reconcile the prior settlement"));
        assert!(!pending.contains("**"), "pending payout must not claim an exact amount: {pending}");

        let unauthorized = generate_consent_message_for_caller(
            "settle_xrp_claim_with_tag",
            &Encode!(&44u64, &destination, &1234u32).unwrap(),
            Principal::anonymous(),
        )
        .unwrap();
        assert!(unauthorized.contains("payout amount for claim #44 is unavailable"));
        assert!(!unauthorized.contains("rPriorDestination"));
        assert!(!unauthorized.contains("tag 77"));
    }

    #[test]
    fn cksol_icp_consent_binds_cap_and_discloses_service_fee() {
        let (seq,rate,rate_time,fee)=(37u64,31_337u64,123u64,10_000u64);
        let deposit=crate::cksol_icp_paid::deposit_cap(rate,fee).unwrap();
        let text=generate_consent_message("start_cksol_deposit_with_icp",&Encode!(&seq,&deposit,&rate,&rate_time,&fee).unwrap()).unwrap();
        assert!(text.contains(&deposit.to_string())); assert!(text.contains("5% service fee"));
        assert!(text.contains("Unused ICP")); assert!(text.contains("Failed processing"));
        assert!(generate_consent_message("start_cksol_deposit_with_icp",&Encode!(&seq,&(deposit+1),&rate,&rate_time,&fee).unwrap()).is_err());
        let resume=generate_consent_message("resume_cksol_icp_payment",&Encode!(&seq).unwrap()).unwrap();
        assert!(resume.contains("does not debit new ICP"));
        let proof=generate_consent_message("reconcile_cksol_icp_funding_from_block",&Encode!(&seq,&42u64).unwrap()).unwrap();
        assert!(proof.contains("payment #37")); assert!(proof.contains("block 42"));
        assert!(proof.contains("does not debit new ICP")); assert!(proof.contains("refund fee"));
        assert!(generate_consent_message("reconcile_cksol_icp_funding_from_block",&Encode!(&seq).unwrap()).is_err());
    }

    #[test]
    fn cksol_paid_consent_binds_positional_cap_and_discloses_refund() {
        crate::state::replace_state(crate::state::State::default());
        let funding = crate::cksol_paid::quote().funding_cycles;
        let message = generate_consent_message(
            "start_cksol_deposit_paid", &Encode!(&37u64, &funding).unwrap()
        ).unwrap();
        assert!(message.contains("Payment #37"));
        assert!(message.contains(&funding.to_string()));
        assert!(message.contains(crate::cksol_paid::CYCLES_LEDGER));
        assert!(message.contains("same account"));
        assert!(generate_consent_message(
            "start_cksol_deposit_paid", &Encode!(&37u64, &(funding + 1)).unwrap()
        ).is_err());
        assert!(generate_consent_message("start_cksol_deposit_paid", &Encode!(&37u64).unwrap()).is_err());
        let refund = generate_consent_message(
            "claim_cksol_cycle_refund", &Encode!(&37u64).unwrap()
        ).unwrap();
        assert!(refund.contains("payment #37"));
        assert!(refund.contains("No new deposit"));
        let legacy = generate_consent_message("start_cksol_deposit", &[]).unwrap();
        assert!(legacy.contains("Public sponsorship is disabled"));
    }

    // The generic (empty-arg) fallbacks are what Oisy renders while the user is
    // still typing. They must never claim "ICP" for what could be any collateral
    // — that is the exact bug this module fixes.
    #[test]
    fn generic_collateral_messages_never_hardcode_icp() {
        for method in ["open_vault", "open_vault_and_borrow", "add_margin_to_vault"] {
            let msg = generate_consent_message(method, &[]).unwrap();
            assert!(
                !msg.contains("ICP"),
                "generic {method} consent message must not hardcode ICP: {msg}"
            );
        }
    }

    #[test]
    fn active_redemption_and_withdrawal_previews_decode_exact_arguments() {
        crate::state::replace_state(crate::state::State::default());
        let collateral = sample_ct();
        let quoted = crate::RedeemQuotedRequest {
            amount_e8s: 123_456_789,
            expected_collateral_type: collateral,
            min_net_collateral_raw: 765_432,
        };
        let quoted_text = generate_consent_message("redeem_quoted", &Encode!(&quoted).unwrap()).unwrap();
        assert!(quoted_text.contains("1.23456789 icUSD"));
        assert!(quoted_text.contains("765432"));
        assert!(quoted_text.contains(&collateral.to_text()));
        assert!(quoted_text.contains("cannot promise a dynamic amount"));

        let preferred = sample_ct();
        crate::state::mutate_state(|state| {
            state.ckusdt_ledger_principal = Some(preferred);
        });
        let reserves = generate_consent_message(
            "redeem_reserves", &Encode!(&987_654_321u64, &Some(preferred)).unwrap()
        ).unwrap();
        assert!(reserves.contains("9.87654321 icUSD"));
        assert!(reserves.contains(&preferred.to_text()));
        assert!(reserves.contains("held before any icUSD is pulled"));
        assert!(reserves.contains("does not switch assets"));
        assert!(reserves.contains("reserve-ledger transfer fees"));

        assert!(generate_consent_message(
            "withdraw_partial_collateral", &Encode!(&VaultArg { vault_id: 23, amount: 45_000_000 }).unwrap()
        ).is_err());
    }

    #[test]
    fn xrpl_borrow_consent_names_gross_amount_network_and_destination() {
        let request = crate::xrpl_icusd::types::BorrowToXrplArg {
            vault_id: 19,
            gross_e8s: 250_000_000,
            recipient: "rExampleDestination".into(),
            network: crate::chains::xrp::XrplNetwork::Testnet,
            request_nonce: vec![1; 32],
        };
        let text = generate_consent_message("borrow_to_xrpl", &Encode!(&request).unwrap()).unwrap();
        assert!(text.contains("2.50000000 icUSD"));
        assert!(text.contains("vault #19"));
        assert!(text.contains("testnet"));
        assert!(text.contains("rExampleDestination"));
        assert!(text.contains("borrowing fee"));
        assert!(text.contains("collateral ratio decreases"));
    }

    #[test]
    fn active_money_call_previews_fail_closed_on_malformed_arguments() {
        for method in ["redeem_quoted", "redeem_reserves", "withdraw_partial_collateral", "borrow_to_xrpl"] {
            assert!(
                generate_consent_message(method, &[]).is_err(),
                "{method} must not return generic consent for missing arguments"
            );
        }
    }
}
