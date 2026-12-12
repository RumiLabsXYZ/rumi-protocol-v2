import type { Principal } from '@dfinity/principal';
import type { ActorMethod } from '@dfinity/agent';
import type { IDL } from '@dfinity/candid';

export interface Account {
  'owner' : Principal,
  'subaccount' : [] | [Uint8Array | number[]],
}
export interface AddCollateralArg {
  'redemption_fee_ceiling' : [] | [number],
  'debt_ceiling' : bigint,
  'min_vault_debt' : bigint,
  'min_collateral_deposit' : bigint,
  'redemption_tier' : [] | [number],
  'redemption_fee_floor' : [] | [number],
  'borrow_threshold_ratio' : number,
  'ledger_canister_id' : Principal,
  'price_source' : PriceSource,
  'liquidation_bonus' : number,
  'display_color' : [] | [string],
  'borrowing_fee' : number,
  'interest_rate_apr' : number,
  'liquidation_ratio' : number,
}
export interface AddMarginRecovery {
  'payout_operation_id' : bigint,
  'block_index' : bigint,
  'vault_id' : bigint,
  'ledger' : Principal,
  'amount' : bigint,
}
export interface AddMarginV2Args {
  'operation_id' : bigint,
  'vault_id' : bigint,
  'amount' : bigint,
}
export interface Amm1DonationInspectionPage {
  'total' : bigint,
  'items' : Array<Amm1DonationInspectionRow>,
  'next_offset' : [] | [bigint],
}
export interface Amm1DonationInspectionRow {
  'status' : string,
  'mint_op_nonce' : [] | [bigint],
  'amount_e8s' : bigint,
  'amm_canister' : [] | [Principal],
  'ledger' : [] | [Principal],
  'mint_block_index' : [] | [bigint],
  'pool_id' : [] | [string],
  'reward_subaccount' : [] | [Uint8Array | number[]],
  'notify_nonce' : bigint,
  'reason' : [] | [string],
}
export type AssetType = { 'ICP' : null } |
  { 'CKUSDC' : null } |
  { 'CKUSDT' : null } |
  { 'ICUSD' : null } |
  { 'CKBTC' : null };
export type AttemptStatus = { 'Prepared' : null } |
  { 'FailedOnLedger' : { 'result' : string } } |
  { 'Submitted' : null } |
  { 'Quarantined' : { 'reason' : string } } |
  { 'Validated' : { 'ledger_index' : number } } |
  { 'Signed' : null } |
  { 'Expired' : { 'validated_ledger' : number } };
export type BorrowFeeMintPhase = { 'ReceiptRecoveryRequired' : null } |
  { 'TreasuryMissing' : null } |
  { 'NotificationPending' : { 'mint_block_index' : bigint } } |
  { 'SubmittedOrUnknown' : null };
export interface BorrowFeeMintRecoveryPage {
  'next_cursor' : [] | [bigint],
  'items' : Array<BorrowFeeMintStatus>,
}
export interface BorrowFeeMintStatus {
  'tuple' : [] | [BorrowMintTuple],
  'owner' : Principal,
  'borrow_block_index' : bigint,
  'fee_amount_e8s' : bigint,
  'vault_id' : bigint,
  'to_repay_e8s' : bigint,
  'phase' : BorrowFeeMintPhase,
  'borrow_op_nonce' : bigint,
  'treasury' : [] | [Principal],
  'to_treasury_e8s' : bigint,
}
export interface BorrowMintAbsenceScan {
  'fixed_tip' : [] | [bigint],
  'candidate_block_index' : [] | [bigint],
  'next_block_index' : bigint,
}
export type BorrowMintPhase = { 'ReceiptRecoveryRequired' : null } |
  { 'MintConfirmedHeld' : { 'block_index' : bigint } } |
  { 'SubmittedOrUnknown' : null };
export interface BorrowMintStatus {
  'vault_id' : bigint,
  'borrowed_amount_e8s' : bigint,
  'phase' : BorrowMintPhase,
}
export interface BorrowMintTuple {
  'destination' : Principal,
  'created_at_time_ns' : bigint,
  'memo' : Uint8Array | number[],
  'amount_e8s' : bigint,
  'ledger' : Principal,
  'op_nonce' : bigint,
}
export interface BorrowToXrplArg {
  'request_nonce' : Uint8Array | number[],
  'recipient' : string,
  'network' : XrplNetwork,
  'vault_id' : bigint,
  'gross_e8s' : bigint,
}
export interface BotCollateralReturnProofArg {
  'block_index' : bigint,
  'claim_generation' : bigint,
  'vault_id' : bigint,
  'created_at_time' : bigint,
  'amount' : bigint,
}
export interface BotLiquidationResult {
  'collateral_amount' : bigint,
  'collateral_price_e8s' : bigint,
  'payment_memo' : Uint8Array | number[],
  'collateral_outbound_fee' : [] | [bigint],
  'claim_generation' : bigint,
  'vault_id' : bigint,
  'payment_ledger_principal' : [] | [Principal],
  'collateral_return_memo' : Uint8Array | number[],
  'debt_covered' : bigint,
  'collateral_received_amount' : [] | [bigint],
}
export interface BotPaymentProof {
  'block_index' : bigint,
  'claim_generation' : bigint,
  'vault_id' : bigint,
  'amount_e6s' : bigint,
  'ledger_principal' : Principal,
  'created_at_time' : bigint,
}
export type BotProofAuditEvent = {
    'bot_claim_generation_reserved' : { 'generation' : bigint }
  } |
  { 'bot_proof_mode_enabled' : null } |
  {
    'bot_payment_proof_consumed' : {
      'block_index' : bigint,
      'claim_generation' : bigint,
      'vault_id' : bigint,
      'ledger_principal' : Principal,
    }
  };
export interface BotProofAuditEventsResponse {
  'scan_end' : bigint,
  'exhausted' : boolean,
  'total_journal_entries' : bigint,
  'events' : Array<BotProofAuditRecord>,
}
export interface BotProofAuditRecord {
  'after_event_count' : bigint,
  'event' : BotProofAuditEvent,
  'journal_index' : bigint,
}
export interface BotStatsResponse {
  'total_debt_covered_e8s' : bigint,
  'budget_remaining_e8s' : bigint,
  'liquidation_bot_principal' : [] | [Principal],
  'budget_total_e8s' : bigint,
  'budget_start_timestamp' : bigint,
}
export interface BurnSettlementProofArg {
  'log_index' : bigint,
  'expected_burner' : [] | [string],
  'tx_hash' : string,
}
export interface CandidVault {
  'collateral_amount' : bigint,
  'owner' : Principal,
  'vault_id' : bigint,
  'collateral_type' : Principal,
  'accrued_interest' : bigint,
  'icp_margin_amount' : bigint,
  'nicp_redemption_claim' : [] | [NicpRedemptionClaim],
  'borrowed_icusd_amount' : bigint,
}
export interface ChainBadDebtCircuitStatus {
  'tripped_at_ns' : [] | [bigint],
  'tripped' : boolean,
  'bad_debt_e8s' : bigint,
  'chain_id' : number,
  'threshold_e8s' : [] | [bigint],
  'registered' : boolean,
}
export interface ChainDebtConfigV1 {
  'debt_ceiling_e8s' : [] | [bigint],
  'min_vault_debt_e8s' : bigint,
}
export interface ChainHotWalletBalanceRefresh {
  'refreshed_at_ns' : bigint,
  'chain_id' : number,
  'balance_e18' : bigint,
}
export interface ChainLiquidatableVault {
  'sized_repay_e8s' : bigint,
  'cr_e4' : bigint,
  'collateral_native' : bigint,
  'vault_id' : bigint,
  'sp_attempted' : boolean,
  'chain_collateral_sentinel' : Principal,
  'chain_id' : number,
  'liquidation_threshold_e4' : bigint,
  'effective_debt_e8s' : bigint,
  'debt_e8s' : bigint,
}
export interface ChainLiquidationConfigV1 {
  'dex' : DexKind,
  'max_swap_value_e8s' : bigint,
  'pair' : string,
  'max_price_age_ns' : bigint,
  'fee_bps' : number,
  'restore_target_cr_e4' : bigint,
  'max_dex_oracle_divergence_bps' : number,
  'enabled' : boolean,
  'collateral_token' : string,
  'settle_stable_decimals' : number,
  'factory' : string,
  'slippage_cap_bps' : number,
  'router' : string,
  'settle_stable_token' : string,
  'deadline_secs' : bigint,
}
export interface ChainPublicLaunchStatus {
  'status' : [] | [ChainStatus],
  'chains_ecdsa_key_matches_expected' : boolean,
  'liquidation_configured' : boolean,
  'expected_liquidation_config_digest' : string,
  'chain_supply_e8s' : bigint,
  'hot_wallet_balance_e18' : [] | [bigint],
  'liquidation_config_matches_expected' : boolean,
  'hot_wallet_min_balance_e18' : bigint,
  'icusd_contract_matches_expected' : boolean,
  'rpc_endpoint_count' : number,
  'rpc_min_quorum_providers' : number,
  'rpc_effective_agreement_requirement' : number,
  'bad_debt_threshold_e8s' : [] | [bigint],
  'finality_depth' : [] | [number],
  'native_symbol' : [] | [string],
  'public_open_ready' : boolean,
  'max_price_age_ns' : [] | [bigint],
  'liquidation_config_digest' : [] | [string],
  'bad_debt_e8s' : bigint,
  'collateral_price_age_ns' : [] | [bigint],
  'effective_debt_config' : [] | [ChainDebtConfigV1],
  'hot_wallet_balance_is_fresh' : boolean,
  'burn_cursor' : bigint,
  'debt_config_matches_expected' : boolean,
  'hot_wallet_ready' : [] | [boolean],
  'min_cr_e4' : [] | [bigint],
  'chains_ecdsa_key_name' : string,
  'liquidation_enabled' : boolean,
  'hot_wallet_balance_refreshed_at_ns' : [] | [bigint],
  'bound_icusd_contract' : [] | [string],
  'chain_id' : number,
  'collateral_config_matches_expected' : boolean,
  'configured' : boolean,
  'chain_reserve_backing_e8s' : bigint,
  'invariant_halted' : boolean,
  'protocol_mode' : Mode,
  'reorg_halted' : boolean,
  'blocking_reasons' : Array<string>,
  'bad_debt_circuit_tripped' : boolean,
  'rpc_configuration_sufficient' : boolean,
  'liquidation_threshold_e4' : [] | [bigint],
  'collateral_price_e8' : [] | [bigint],
  'hot_wallet_balance_max_age_ns' : bigint,
  'evm_rpc_principal_matches_expected' : boolean,
  'collateral_price_is_fresh' : boolean,
  'bad_debt_tripped_at_ns' : [] | [bigint],
  'collateral_price_set_at_ns' : [] | [bigint],
  'effective_evm_rpc_principal' : Principal,
  'chain_pending_burn_e8s' : bigint,
  'hot_wallet_balance_age_ns' : [] | [bigint],
  'protocol_frozen' : boolean,
  'registered' : boolean,
}
export interface ChainReserveReport {
  'recorded_supply_e8s' : bigint,
  'onchain_usdc_balance_native' : [] | [bigint],
  'pending_chain_burn_e8s' : bigint,
  'reserve_backing_e8s' : bigint,
  'reserve_usdc_native' : bigint,
  'finalized_block' : bigint,
  'bad_debt_e8s' : bigint,
  'reserve_address' : [] | [string],
  'chain_id' : number,
  'onchain_usdc_error' : [] | [string],
  'settle_stable_token' : [] | [string],
}
export type ChainRpcEndpointDigestError = { 'ChainNotRegistered' : number } |
  { 'Unauthorized' : null };
export interface ChainRpcEndpointSetDigestV1 {
  'digest_sha256' : string,
  'effective_min_quorum_providers' : number,
  'endpoint_count' : number,
  'chain_id' : number,
}
export interface ChainStabilityPoolLiquidationResult {
  'collateral_price_e8s' : bigint,
  'liquidated_debt_e8s' : bigint,
  'collateral_received_native' : bigint,
  'block_index' : bigint,
  'claim_id' : bigint,
  'custody_address' : string,
  'vault_id' : bigint,
  'chain_id' : number,
  'success' : boolean,
}
export type ChainStatus = { 'Disabled' : null } |
  { 'Registered' : null };
export interface ChainSupplyReconciliation {
  'recorded_supply_e8s' : bigint,
  'pending_chain_burn_e8s' : bigint,
  'reserve_backing_e8s' : bigint,
  'gap_e8s' : bigint,
  'reserve_usdc_native' : bigint,
  'unbacked_excess' : boolean,
  'finalized_block' : bigint,
  'in_flight_mint_e8s' : bigint,
  'chain_id' : number,
  'onchain_total_supply_e8s' : bigint,
}
export interface ChainVaultPage {
  'done' : boolean,
  'vaults' : Array<ChainVaultV1>,
  'scanned_count' : number,
  'next_start_after' : [] | [bigint],
}
export type ChainVaultStatus = { 'MintPending' : null } |
  { 'Open' : null } |
  { 'Closed' : null } |
  { 'Closing' : null } |
  { 'AwaitingDeposit' : null };
export interface ChainVaultV1 {
  'status' : ChainVaultStatus,
  'owner_evm' : [] | [string],
  'owner' : Principal,
  'pending_mint_e8s' : bigint,
  'pending_interest_mint_e8s' : bigint,
  'custody_address' : string,
  'collateral_amount_e18' : bigint,
  'opened_at_ns' : bigint,
  'vault_id' : bigint,
  'last_interest_accrual_ns' : bigint,
  'pending_liquidation' : [] | [PendingLiquidationV1],
  'collateral_chain' : number,
  'mint_recipient' : string,
  'debt_e8s' : bigint,
}
export interface CkSolIcpPayment {
  'rate_permyriad' : bigint,
  'deposit_id' : [] | [bigint],
  'service_fee_cycles' : bigint,
  'charged_e8s' : bigint,
  'rate_timestamp_seconds' : bigint,
  'refundable_e8s' : bigint,
  'ledger_fee_e8s' : bigint,
  'operating_fee_cycles' : bigint,
  'message' : [] | [string],
  'refund_block' : [] | [bigint],
  'net_cycles' : bigint,
  'phase' : CkSolPaymentPhase,
  'created_at_time' : bigint,
  'funding_block' : [] | [bigint],
  'sequence' : bigint,
  'actual_refund_fee_e8s' : bigint,
  'deposit_e8s' : bigint,
}
export interface CkSolIcpTerms {
  'cmc' : Principal,
  'service_fee_bps' : bigint,
  'available' : boolean,
  'icp_ledger' : Principal,
  'reserve_available_cycles' : bigint,
  'operating_fee_cycles' : bigint,
  'next_sequence' : bigint,
  'attached_cycles' : bigint,
}
export interface CkSolPayment {
  'deposit_id' : [] | [bigint],
  'message' : [] | [string],
  'refund_block' : [] | [bigint],
  'phase' : CkSolPaymentPhase,
  'created_at_time' : bigint,
  'refundable_cycles' : bigint,
  'funding_block' : [] | [bigint],
  'sequence' : bigint,
}
export type CkSolPaymentPhase = { 'RefundUnknown' : null } |
  { 'FundingPending' : null } |
  { 'FundingRejected' : null } |
  { 'Complete' : null } |
  { 'RefundPending' : null } |
  { 'Funded' : null } |
  { 'RefundReady' : null } |
  { 'DepositPending' : null } |
  { 'FundingUnknown' : null };
export interface CkSolPaymentQuote {
  'approval_amount' : bigint,
  'processing_fee' : bigint,
  'funding_cycles' : bigint,
  'next_sequence' : bigint,
  'refund_fee_reserve' : bigint,
  'ledger_fee' : bigint,
  'cycles_ledger' : Principal,
}
export interface CkSolRelayAttempt {
  'status' : CkSolRelayStatus,
  'started_at_ns' : bigint,
}
export type CkSolRelayStatus = { 'Queued' : bigint } |
  { 'Rejected' : string } |
  { 'SubmittedOrUnknown' : null };
export type ClaimAction = { 'ReissueXrpl' : null } |
  { 'CancelUnexecutedRepayment' : null } |
  { 'ReceiveCanonical' : null };
export interface ClaimRelease {
  'fee_e8s' : bigint,
  'amount_e8s' : bigint,
  'nonce' : bigint,
  'block' : [] | [bigint],
}
export type ClaimStage = { 'WithdrawalSubmitted' : null } |
  { 'Approved' : null } |
  { 'ClaimConfirmed' : null } |
  { 'Prepared' : null } |
  { 'ApprovalSubmitted' : null } |
  { 'Funded' : null } |
  { 'FundingSubmitted' : null } |
  { 'Settled' : null };
export interface CollateralAdoption {
  'completed' : boolean,
  'fee_e8s' : bigint,
  'amount_e8s' : bigint,
  'nonce' : bigint,
  'block' : [] | [bigint],
}
export interface CollateralConfig {
  'last_redemption_time' : bigint,
  'status' : CollateralStatus,
  'decimals' : number,
  'recovery_interest_rate_apr' : [] | [Uint8Array | number[]],
  'redemption_fee_ceiling' : Uint8Array | number[],
  'healthy_cr' : [] | [Uint8Array | number[]],
  'debt_ceiling' : bigint,
  'min_vault_debt' : bigint,
  'rate_curve' : [] | [RateCurve],
  'recovery_borrowing_fee' : [] | [Uint8Array | number[]],
  'min_xrc_sources' : [] | [number],
  'min_collateral_deposit' : bigint,
  'last_price' : [] | [number],
  'last_price_timestamp' : [] | [bigint],
  'redemption_tier' : number,
  'redemption_fee_floor' : Uint8Array | number[],
  'borrow_threshold_ratio' : Uint8Array | number[],
  'custody_kind' : [] | [CustodyKind],
  'ledger_fee' : bigint,
  'recovery_target_cr' : Uint8Array | number[],
  'current_base_rate' : Uint8Array | number[],
  'ledger_canister_id' : Principal,
  'price_source' : PriceSource,
  'liquidation_bonus' : Uint8Array | number[],
  'display_color' : [] | [string],
  'borrowing_fee' : Uint8Array | number[],
  'interest_rate_apr' : Uint8Array | number[],
  'symbol' : [] | [string],
  'liquidation_ratio' : Uint8Array | number[],
}
export interface CollateralInterestInfo {
  'total_debt_e8s' : bigint,
  'collateral_type' : Principal,
  'weighted_interest_rate' : number,
}
export interface CollateralSnapshot {
  'total_collateral' : bigint,
  'total_debt' : bigint,
  'collateral_type' : Principal,
  'price' : number,
  'vault_count' : bigint,
}
export type CollateralStatus = { 'Paused' : null } |
  { 'Active' : null } |
  { 'Deprecated' : null } |
  { 'Sunset' : null } |
  { 'Frozen' : null };
export interface CollateralTotals {
  'decimals' : number,
  'total_collateral' : bigint,
  'total_debt' : bigint,
  'collateral_type' : Principal,
  'price' : number,
  'vault_count' : bigint,
  'symbol' : string,
}
export interface ConfigureXrplIcusdArg {
  'max_fee_drops' : [] | [bigint],
  'network' : [] | [XrplNetwork],
  'enabled' : [] | [boolean],
  'per_operation_cap_e8s' : [] | [bigint],
  'outstanding_cap_e8s' : [] | [bigint],
  'rounding_buffer_e8s' : [] | [bigint],
  'min_auto_refund_e8s' : [] | [bigint],
  'policy' : [] | [IssuerPolicy],
}
export interface ConsentInfo {
  'metadata' : ConsentMessageMetadata,
  'consent_message' : ConsentMessage,
}
export type ConsentMessage = {
    'LineDisplayMessage' : { 'pages' : Array<LineDisplayPage> }
  } |
  { 'GenericDisplayMessage' : string };
export interface ConsentMessageMetadata {
  'utc_offset_minutes' : [] | [number],
  'language' : string,
}
export interface ConsentMessageRequest {
  'arg' : Uint8Array | number[],
  'method' : string,
  'user_preferences' : ConsentMessageSpec,
}
export interface ConsentMessageSpec {
  'metadata' : ConsentMessageMetadata,
  'device_spec' : [] | [DeviceSpec],
}
export interface CoverageReport {
  'holder_backing_e8s' : bigint,
  'quarantined_e8s' : bigint,
  'status' : CoverageStatus,
  'snapshot_e8s' : [] | [bigint],
  'snapshot_ledger_index' : [] | [number],
  'in_flight_e8s' : bigint,
  'h_e8s' : bigint,
  'o_e8s' : bigint,
  'escrow_balance_e8s' : bigint,
  'fee_surplus_required_e8s' : bigint,
  'surplus_e8s' : bigint,
  'required_e8s' : bigint,
  'buffer_e8s' : bigint,
  'd_e8s' : bigint,
  'ic_fee_reserve_e8s' : bigint,
  'r_e8s' : bigint,
}
export type CoverageStatus = { 'SnapshotDisagrees' : { 'detail' : string } } |
  { 'Shortfall' : { 'short_e8s' : bigint } } |
  { 'Covered' : null } |
  { 'SnapshotMissing' : null };
export type CustodyKind = { 'IcrcLedger' : null } |
  { 'NativeXrp' : null };
export interface CycleManagerCyclesStatus {
  'idle_burn_cycles_per_day' : [] | [bigint],
  'stable_memory_bytes' : [] | [bigint],
  'low_watermark' : bigint,
  'balance' : bigint,
  'heap_memory_bytes' : [] | [bigint],
  'healthy' : boolean,
  'freeze_threshold_secs' : bigint,
}
export interface CycleManagerMetric {
  'key' : string,
  'value' : bigint,
  'count' : bigint,
  'label' : [] | [string],
}
export type DeficitSource = { 'Liquidation' : { 'vault_id' : bigint } } |
  { 'Redemption' : { 'redeemer' : Principal } };
export type DepositType = { 'BorrowingFee' : null } |
  { 'LiquidationFee' : null } |
  { 'RedemptionFee' : null } |
  { 'InterestRevenue' : null };
export type DeviceSpec = { 'GenericDisplay' : null } |
  {
    'LineDisplay' : {
      'characters_per_line' : number,
      'lines_per_page' : number,
    }
  };
export type DexKind = { 'UniswapV2' : null };
export interface ErrorInfo { 'description' : string }
export type Event = { 'set_borrowing_fee' : { 'rate' : string } } |
  {
    'supply_invariant_self_check_failed' : {
      'sum_chain_supplies_e8s' : bigint,
      'total_debt_e8s' : bigint,
      'timestamp' : bigint,
    }
  } |
  {
    'VaultWithdrawnAndClosed' : {
      'vault_id' : bigint,
      'timestamp' : bigint,
      'caller' : Principal,
      'amount' : bigint,
    }
  } |
  {
    'claim_liquidity_returns' : {
      'block_index' : bigint,
      'timestamp' : [] | [bigint],
      'caller' : Principal,
      'amount' : bigint,
    }
  } |
  { 'set_bot_cr_tolerance_bps' : { 'bps' : bigint } } |
  {
    'collateral_withdrawn' : {
      'block_index' : bigint,
      'vault_id' : bigint,
      'timestamp' : [] | [bigint],
      'caller' : [] | [Principal],
      'amount' : bigint,
    }
  } |
  {
    'repay_to_vault' : {
      'block_index' : bigint,
      'vault_id' : bigint,
      'repayed_amount' : bigint,
      'timestamp' : [] | [bigint],
      'caller' : [] | [Principal],
      'settlement' : [] | [RepaymentSettlement],
    }
  } |
  {
    'withdrawal_signed' : {
      'op_id' : bigint,
      'recipient' : string,
      'vault_id' : bigint,
      'amount_e18' : bigint,
      'chain_id' : number,
      'timestamp' : bigint,
      'tx_hash' : string,
    }
  } |
  {
    'chain_liquidation_deferred' : {
      'vault_id' : bigint,
      'chain_id' : number,
      'timestamp' : bigint,
      'reason' : string,
    }
  } |
  {
    'chain_reserve_credited' : {
      'usdc_native' : bigint,
      'backing_added_e8s' : bigint,
      'vault_id' : bigint,
      'chain_id' : number,
      'timestamp' : bigint,
    }
  } |
  {
    'chain_bad_debt_circuit_cleared' : {
      'total_bad_debt_e8s' : bigint,
      'chain_id' : number,
      'timestamp' : bigint,
    }
  } |
  {
    'provide_liquidity' : {
      'block_index' : bigint,
      'timestamp' : [] | [bigint],
      'caller' : Principal,
      'amount' : bigint,
    }
  } |
  {
    'price_update' : {
      'timestamp' : bigint,
      'collateral_type' : Principal,
      'price' : string,
    }
  } |
  { 'set_rmr_ceiling_cr' : { 'value' : string } } |
  { 'set_amm1_canister' : { 'canister' : Principal } } |
  { 'set_recovery_rate_curve' : { 'markers' : string } } |
  {
    'chain_reserve_burn_settled' : {
      'amount_e8s' : bigint,
      'chain_id' : number,
      'timestamp' : bigint,
      'proof' : string,
    }
  } |
  { 'set_ckstable_repay_fee' : { 'rate' : string } } |
  { 'set_treasury_principal' : { 'principal' : Principal } } |
  { 'accrue_interest' : { 'timestamp' : bigint } } |
  {
    'chain_burn_observed' : {
      'vault_id' : bigint,
      'block_number' : bigint,
      'amount_e8s' : bigint,
      'chain_id' : number,
      'timestamp' : bigint,
      'tx_hash' : string,
    }
  } |
  { 'set_max_partial_liquidation_ratio' : { 'rate' : string } } |
  {
    'breaker_tripped' : {
      'total_e8s' : bigint,
      'timestamp' : bigint,
      'ceiling_e8s' : bigint,
    }
  } |
  {
    'withdraw_and_close_vault' : {
      'block_index' : [] | [bigint],
      'vault_id' : bigint,
      'timestamp' : [] | [bigint],
      'caller' : [] | [Principal],
      'amount' : bigint,
    }
  } |
  {
    'admin_vault_correction' : {
      'vault_id' : bigint,
      'new_amount' : bigint,
      'old_amount' : bigint,
      'reason' : string,
    }
  } |
  {
    'set_collateral_min_vault_debt' : {
      'min_vault_debt' : bigint,
      'collateral_type' : Principal,
    }
  } |
  { 'set_recovery_target_cr' : { 'rate' : string } } |
  {
    'bot_claim_reconciliation_needed' : {
      'required_balance' : bigint,
      'vault_id' : bigint,
      'timestamp' : bigint,
      'observed_balance' : bigint,
    }
  } |
  {
    'oracle_circuit_breaker' : {
      'timestamp' : bigint,
      'consecutive_failures' : bigint,
    }
  } |
  {
    'set_collateral_redemption_fee_floor' : {
      'redemption_fee_floor' : string,
      'collateral_type' : Principal,
    }
  } |
  {
    'chain_settlement_failed' : {
      'op_id' : bigint,
      'chain_id' : number,
      'timestamp' : bigint,
      'reason' : string,
    }
  } |
  { 'init' : InitArg } |
  {
    'set_stable_ledger_principal' : {
      'principal' : Principal,
      'token_type' : StableTokenType,
    }
  } |
  {
    'open_vault' : {
      'block_index' : bigint,
      'vault' : Vault,
      'timestamp' : [] | [bigint],
    }
  } |
  {
    'set_collateral_display_color' : {
      'collateral_type' : Principal,
      'display_color' : [] | [string],
    }
  } |
  {
    'redemption_on_vaults' : {
      'payout_operation_id' : [] | [bigint],
      'icusd_amount' : bigint,
      'payout_ledger' : [] | [Principal],
      'icusd_block_index' : bigint,
      'owner' : Principal,
      'payout_transfer_amount_raw' : [] | [bigint],
      'timestamp' : [] | [bigint],
      'payout_collateral_raw' : [] | [bigint],
      'fee_amount' : bigint,
      'payout_attempt_nonce' : [] | [bigint],
      'collateral_type' : [] | [Principal],
      'min_net_collateral_raw' : [] | [bigint],
      'vault_redemptions' : [] | [Array<VaultRedemption>],
      'current_icp_rate' : Uint8Array | number[],
    }
  } |
  {
    'set_recovery_parameters' : {
      'recovery_interest_rate_apr' : [] | [string],
      'recovery_borrowing_fee' : [] | [string],
      'collateral_type' : Principal,
    }
  } |
  {
    'set_collateral_borrowing_fee' : {
      'fee' : [] | [string],
      'rate' : [] | [string],
      'collateral_type' : Principal,
      'borrowing_fee' : [] | [string],
    }
  } |
  {
    'set_collateral_redemption_fee_ceiling' : {
      'redemption_fee_ceiling' : string,
      'collateral_type' : Principal,
    }
  } |
  {
    'margin_transfer' : {
      'payout_kind' : [] | [PendingPayoutKind],
      'block_index' : bigint,
      'operation_id' : [] | [bigint],
      'vault_id' : bigint,
      'timestamp' : [] | [bigint],
    }
  } |
  {
    'admin_sweep_to_treasury' : {
      'block_index' : bigint,
      'amount' : bigint,
      'treasury' : Principal,
      'reason' : string,
    }
  } |
  { 'set_rmr_floor_cr' : { 'value' : string } } |
  {
    'chain_pending_burn_settled' : {
      'amount_e8s' : bigint,
      'chain_id' : number,
      'timestamp' : bigint,
      'proof' : string,
    }
  } |
  { 'set_rmr_ceiling' : { 'value' : string } } |
  {
    'set_collateral_liquidation_bonus' : {
      'collateral_type' : Principal,
      'liquidation_bonus' : string,
    }
  } |
  { 'set_dust_liquidation_threshold' : { 'amount' : string } } |
  { 'set_amm1_pool_id' : { 'pool_id' : string } } |
  {
    'set_global_icusd_mint_cap' : {
      'cap' : [] | [string],
      'amount' : [] | [string],
    }
  } |
  { 'upgrade' : UpgradeArg } |
  {
    'borrow_from_vault' : {
      'block_index' : bigint,
      'vault_id' : bigint,
      'timestamp' : [] | [bigint],
      'fee_amount' : bigint,
      'caller' : [] | [Principal],
      'borrowed_amount' : bigint,
    }
  } |
  {
    'set_breaker_window_debt_ceiling_e8s' : {
      'timestamp' : bigint,
      'ceiling_e8s' : bigint,
    }
  } |
  {
    'set_bot_allowed_collateral_types' : {
      'collateral_types' : Array<Principal>,
    }
  } |
  { 'set_reserve_redemptions_enabled' : { 'enabled' : boolean } } |
  { 'set_min_icusd_amount' : { 'amount' : string } } |
  { 'set_borrowing_fee_curve' : { 'markers' : string } } |
  {
    'chain_interest_minted' : {
      'mint_id' : bigint,
      'vault_id' : bigint,
      'block_number' : bigint,
      'amount_e8s' : bigint,
      'chain_id' : number,
      'timestamp' : bigint,
      'tx_hash' : string,
    }
  } |
  { 'set_interest_pool_share' : { 'share' : string } } |
  { 'set_liquidation_protocol_share' : { 'share' : string } } |
  {
    'update_collateral_config' : {
      'config' : CollateralConfig,
      'collateral_type' : Principal,
    }
  } |
  {
    'redistribute_vault' : { 'vault_id' : bigint, 'timestamp' : [] | [bigint] }
  } |
  {
    'chain_mint_confirmed' : {
      'op_id' : bigint,
      'vault_id' : bigint,
      'block_number' : bigint,
      'amount_e8s' : bigint,
      'chain_id' : number,
      'timestamp' : bigint,
      'tx_hash' : string,
    }
  } |
  {
    'chain_reorg_detected' : {
      'chain_id' : number,
      'timestamp' : bigint,
      'reorg_depth' : bigint,
      'observed_block' : bigint,
    }
  } |
  {
    'partial_collateral_withdrawn' : {
      'block_index' : bigint,
      'vault_id' : bigint,
      'timestamp' : [] | [bigint],
      'caller' : [] | [Principal],
      'amount' : bigint,
    }
  } |
  {
    'admin_debt_correction' : {
      'new_accrued' : bigint,
      'new_borrowed' : bigint,
      'old_accrued' : bigint,
      'vault_id' : bigint,
      'timestamp' : [] | [bigint],
      'old_borrowed' : bigint,
    }
  } |
  {
    'stability_pool_call_failed' : {
      'reject_message' : string,
      'vault_ids' : BigUint64Array | bigint[],
      'reject_code' : number,
      'timestamp' : bigint,
    }
  } |
  {
    'chain_bad_debt_circuit_threshold_set' : {
      'chain_id' : number,
      'threshold_e8s' : [] | [bigint],
      'timestamp' : bigint,
    }
  } |
  {
    'set_rate_curve_markers' : {
      'markers' : string,
      'collateral_type' : [] | [string],
    }
  } |
  {
    'set_collateral_liquidation_ratio' : {
      'collateral_type' : Principal,
      'liquidation_ratio' : string,
    }
  } |
  {
    'chain_hot_wallet_low' : {
      'chain_id' : number,
      'threshold_e18' : bigint,
      'timestamp' : bigint,
      'balance_e18' : bigint,
    }
  } |
  {
    'dust_forgiven' : {
      'vault_id' : bigint,
      'timestamp' : [] | [bigint],
      'amount' : bigint,
    }
  } |
  {
    'chain_bad_debt_circuit_tripped' : {
      'total_bad_debt_e8s' : bigint,
      'bad_debt_e8s' : bigint,
      'chain_id' : number,
      'threshold_e8s' : bigint,
      'timestamp' : bigint,
    }
  } |
  { 'set_breaker_window_ns' : { 'window_ns' : bigint, 'timestamp' : bigint } } |
  {
    'partial_liquidate_vault' : {
      'protocol_fee_collateral' : [] | [bigint],
      'icp_rate' : [] | [Uint8Array | number[]],
      'liquidator_payment' : bigint,
      'vault_id' : bigint,
      'ledger_fee_collateral' : [] | [bigint],
      'timestamp' : [] | [bigint],
      'three_usd_reserves_e8s' : [] | [bigint],
      'liquidator' : [] | [Principal],
      'icp_to_liquidator' : bigint,
    }
  } |
  {
    'withdraw_liquidity' : {
      'block_index' : bigint,
      'timestamp' : [] | [bigint],
      'caller' : Principal,
      'amount' : bigint,
    }
  } |
  {
    'oracle_source_count_insufficient' : {
      'num_sources' : number,
      'min_required' : number,
      'timestamp' : bigint,
      'collateral_type' : Principal,
    }
  } |
  {
    'admin_mint' : {
      'to' : Principal,
      'block_index' : bigint,
      'timestamp' : [] | [bigint],
      'amount' : bigint,
      'reason' : string,
    }
  } |
  { 'set_three_pool_canister' : { 'canister' : Principal } } |
  { 'set_liquidation_bonus' : { 'rate' : string } } |
  {
    'reserve_redemption' : {
      'icusd_amount' : bigint,
      'icusd_block_index' : bigint,
      'fee_stable_amount' : bigint,
      'owner' : Principal,
      'timestamp' : [] | [bigint],
      'fee_amount' : bigint,
      'stable_amount_sent' : bigint,
      'stable_token_ledger' : Principal,
    }
  } |
  {
    'close_vault' : {
      'block_index' : [] | [bigint],
      'vault_id' : bigint,
      'timestamp' : [] | [bigint],
    }
  } |
  {
    'set_collateral_min_deposit' : {
      'min_collateral_deposit' : bigint,
      'collateral_type' : Principal,
    }
  } |
  {
    'breaker_cleared' : { 'remaining_total_e8s' : bigint, 'timestamp' : bigint }
  } |
  {
    'update_collateral_status' : {
      'status' : CollateralStatus,
      'collateral_type' : Principal,
    }
  } |
  {
    'set_healthy_cr' : {
      'healthy_cr' : [] | [string],
      'collateral_type' : string,
    }
  } |
  {
    'set_deficit_repayment_fraction' : {
      'fraction' : Uint8Array | number[],
      'timestamp' : bigint,
    }
  } |
  { 'set_redemption_fee_ceiling' : { 'rate' : string } } |
  {
    'set_deficit_readonly_threshold_e8s' : {
      'threshold_e8s' : bigint,
      'timestamp' : bigint,
    }
  } |
  {
    'add_margin_to_vault' : {
      'block_index' : bigint,
      'vault_id' : bigint,
      'timestamp' : [] | [bigint],
      'caller' : [] | [Principal],
      'margin_added' : bigint,
    }
  } |
  { 'chain_disabled' : { 'chain_id' : number, 'timestamp' : bigint } } |
  {
    'set_collateral_min_xrc_sources' : {
      'min_xrc_sources' : [] | [number],
      'collateral_type' : Principal,
    }
  } |
  { 'set_stability_pool_principal' : { 'principal' : Principal } } |
  { 'set_interest_split' : { 'split' : string } } |
  { 'set_icpswap_routing_enabled' : { 'enabled' : boolean } } |
  { 'set_bot_budget' : { 'start_timestamp' : bigint, 'total_e8s' : bigint } } |
  { 'set_rmr_floor' : { 'value' : string } } |
  {
    'chain_cfx_claim_settled' : {
      'claim_id' : bigint,
      'amount_native' : bigint,
      'recipient' : string,
      'chain_id' : number,
      'timestamp' : bigint,
    }
  } |
  { 'set_redemption_fee_floor' : { 'rate' : string } } |
  {
    'set_interest_rate' : {
      'collateral_type' : Principal,
      'interest_rate_apr' : string,
    }
  } |
  { 'set_reserve_redemption_fee' : { 'fee' : string } } |
  {
    'chain_mint_submitted' : {
      'op_id' : bigint,
      'recipient' : string,
      'vault_id' : bigint,
      'amount_e8s' : bigint,
      'chain_id' : number,
      'timestamp' : bigint,
      'tx_hash' : string,
    }
  } |
  {
    'deficit_repaid' : {
      'remaining_deficit' : bigint,
      'source' : FeeSource,
      'timestamp' : bigint,
      'anchor_block_index' : [] | [bigint],
      'amount' : bigint,
    }
  } |
  {
    'redemption_transfered' : {
      'icusd_block_index' : bigint,
      'operation_id' : [] | [bigint],
      'icp_block_index' : bigint,
      'timestamp' : [] | [bigint],
    }
  } |
  { 'set_liquidation_bot_principal' : { 'principal' : Principal } } |
  { 'chain_config_updated' : { 'chain_id' : number, 'timestamp' : bigint } } |
  {
    'deficit_accrued' : {
      'new_deficit' : bigint,
      'source' : [] | [DeficitSource],
      'vault_id' : bigint,
      'timestamp' : bigint,
      'amount' : bigint,
    }
  } |
  {
    'liquidate_vault' : {
      'mode' : Mode,
      'icp_rate' : Uint8Array | number[],
      'vault_id' : bigint,
      'repay_amount' : [] | [bigint],
      'timestamp' : [] | [bigint],
      'liquidator' : [] | [Principal],
    }
  } |
  {
    'set_collateral_borrow_threshold' : {
      'borrow_threshold_ratio' : string,
      'collateral_type' : Principal,
    }
  } |
  {
    'chain_vault_liquidated' : {
      'collateral_seized_native' : bigint,
      'op_id' : bigint,
      'tier' : LiquidationTier,
      'vault_id' : bigint,
      'chain_id' : number,
      'timestamp' : bigint,
      'debt_cleared_e8s' : bigint,
    }
  } |
  {
    'add_collateral_type' : {
      'config' : CollateralConfig,
      'collateral_type' : Principal,
    }
  } |
  {
    'deposit_observed' : {
      'custody_address' : string,
      'vault_id' : bigint,
      'block_number' : bigint,
      'amount_e18' : bigint,
      'chain_id' : number,
      'timestamp' : bigint,
      'tx_hash' : string,
    }
  } |
  {
    'chain_registered' : {
      'display_name' : string,
      'chain_id' : number,
      'timestamp' : bigint,
    }
  } |
  {
    'set_collateral_ledger_fee' : {
      'ledger_fee' : bigint,
      'collateral_type' : Principal,
    }
  } |
  {
    'set_stable_token_enabled' : {
      'enabled' : boolean,
      'token_type' : StableTokenType,
    }
  } |
  { 'set_recovery_cr_multiplier' : { 'multiplier' : string } };
export interface EventTimeRange { 'start_ns' : bigint, 'end_ns' : bigint }
export type EventTypeFilter = { 'BreakerTripped' : null } |
  { 'StabilityPoolDeposit' : null } |
  { 'AdminSweepToTreasury' : null } |
  { 'AdminMint' : null } |
  { 'BotClaimReconciliationNeeded' : null } |
  { 'AdjustVault' : null } |
  { 'PartialLiquidation' : null } |
  { 'OpenVault' : null } |
  { 'StabilityPoolWithdraw' : null } |
  { 'AccrueInterest' : null } |
  { 'ReserveRedemption' : null } |
  { 'Repay' : null } |
  { 'DeficitAccrued' : null } |
  { 'Liquidation' : null } |
  { 'Borrow' : null } |
  { 'PriceUpdate' : null } |
  { 'Admin' : null } |
  { 'DeficitRepaid' : null } |
  { 'Redemption' : null } |
  { 'CloseVault' : null };
export interface EventsByPrincipalPagedResponse {
  'scan_end' : bigint,
  'exhausted' : boolean,
  'events' : Array<[bigint, Event]>,
  'total_events' : bigint,
}
export interface EvmRpcPrincipalInfo {
  'effective' : Principal,
  'overridden' : boolean,
}
export type FeeSource = { 'BorrowingFee' : null } |
  { 'RedemptionFee' : null };
export interface Fees { 'redemption_fee' : number, 'borrowing_fee' : number }
export interface ForwardFilteredEventsResponse {
  'next_start' : bigint,
  'reached_end' : boolean,
  'events' : Array<[bigint, Event]>,
}
export type GasStrategy = { 'NotApplicable' : null } |
  { 'SolanaPriorityFee' : { 'lamports_per_cu_ceiling' : bigint } } |
  {
    'EvmEip1559' : {
      'max_fee_gwei_ceiling' : bigint,
      'max_priority_fee_gwei' : bigint,
    }
  } |
  { 'EvmLegacy' : { 'gas_price_gwei_ceiling' : bigint } };
export interface GetEventsArg {
  'principal' : [] | [Principal],
  'types' : [] | [Array<EventTypeFilter>],
  'time_range' : [] | [EventTimeRange],
  'start' : bigint,
  'collateral_token' : [] | [Principal],
  'length' : bigint,
  'min_size_e8s' : [] | [bigint],
  'admin_labels' : [] | [Array<string>],
}
export interface GetEventsFilteredResponse {
  'total' : bigint,
  'events' : Array<[bigint, Event]>,
}
export interface GetSnapshotsArg { 'start' : bigint, 'length' : bigint }
export interface HttpHeader { 'value' : string, 'name' : string }
export interface HttpRequest {
  'url' : string,
  'method' : string,
  'body' : Uint8Array | number[],
  'headers' : Array<[string, string]>,
}
export interface HttpResponse {
  'status' : bigint,
  'body' : Uint8Array | number[],
  'headers' : Array<HttpHeader>,
}
export interface HttpResponse_1 {
  'body' : Uint8Array | number[],
  'headers' : Array<[string, string]>,
  'status_code' : number,
}
export type Icrc21Error = {
    'GenericError' : { 'description' : string, 'error_code' : bigint }
  } |
  { 'UnsupportedCanisterCall' : ErrorInfo } |
  { 'ConsentMessageUnavailable' : ErrorInfo };
export interface Icrc28TrustedOriginsResponse {
  'trusted_origins' : Array<string>,
}
export interface InitArg {
  'ckusdc_ledger_principal' : [] | [Principal],
  'xrc_principal' : Principal,
  'icp_ledger_principal' : Principal,
  'fee_e8s' : bigint,
  'ckusdt_ledger_principal' : [] | [Principal],
  'stability_pool_principal' : [] | [Principal],
  'treasury_principal' : [] | [Principal],
  'developer_principal' : Principal,
  'icusd_ledger_principal' : Principal,
}
export interface InterestSplitArg { 'bps' : bigint, 'destination' : string }
export type InterpolationMethod = { 'Linear' : null };
export interface IssueFromCanonicalArg {
  'request_nonce' : Uint8Array | number[],
  'recipient' : string,
  'network' : XrplNetwork,
  'amount_e8s' : bigint,
}
export interface IssuerPolicy {
  'no_freeze' : boolean,
  'allow_clawback' : boolean,
}
export type IssuerSetupState = {
    'Configuring' : { 'step' : IssuerSetupStep }
  } |
  { 'Ready' : { 'ledger_index' : number } } |
  { 'Verifying' : null } |
  { 'NotStarted' : null };
export interface IssuerSetupStatus {
  'issuer_address' : [] | [string],
  'note' : [] | [string],
  'setup' : IssuerSetupState,
  'attempt_status' : [] | [AttemptStatus],
}
export type IssuerSetupStep = { 'AllowClawback' : null } |
  { 'NoFreeze' : null } |
  { 'RequireDest' : null } |
  { 'DefaultRipple' : null } |
  { 'TransferRate' : null };
export interface LegacyPendingThreeUsdRefund {
  'retry_count' : number,
  'vault_id' : bigint,
  'amount_e8s' : bigint,
  'ledger' : Principal,
  'op_nonce' : bigint,
  'stability_pool' : Principal,
}
export interface LegacySpBurnCompensationIdentity {
  'destination' : Account,
  'source' : Account,
  'created_at_time_ns' : bigint,
  'memo' : Uint8Array | number[],
  'vault_id' : bigint,
  'amount_e8s' : bigint,
  'ledger' : Principal,
  'op_nonce' : bigint,
}
export type LegacySpProofLedger = { 'IcusdBurn' : null } |
  { 'ThreePoolTransfer' : null };
export interface LineDisplayPage { 'lines' : Array<string> }
export interface LiquidatableVaultInfo {
  'collateral_amount' : bigint,
  'recommended_liquidation_amount' : bigint,
  'collateral_price_e8s' : bigint,
  'debt_amount' : bigint,
  'vault_id' : bigint,
  'collateral_type' : Principal,
}
export type LiquidationTier = { 'Bot' : null } |
  { 'StabilityPool' : null };
export interface LiquidityStatus {
  'liquidity_provided' : bigint,
  'total_liquidity_provided' : bigint,
  'liquidity_pool_share' : number,
  'available_liquidity_reward' : bigint,
  'total_available_returns' : bigint,
}
export type LiquidityWithdrawPhase = { 'ReceiptRecoveryRequired' : null } |
  { 'RejectedNoEffect' : null } |
  { 'Completed' : { 'block_index' : bigint } } |
  { 'SubmittedOrUnknown' : null };
export interface LiquidityWithdrawStatus {
  'request_id' : bigint,
  'amount_e8s' : bigint,
  'phase' : LiquidityWithdrawPhase,
}
export interface ManualPriceInfo { 'set_at_ns' : bigint, 'price_e8' : bigint }
export type Mode = { 'ReadOnly' : null } |
  { 'GeneralAvailability' : null } |
  { 'Recovery' : null };
export type NextAction = { 'ContactOperator' : null } |
  { 'None' : null } |
  { 'Wait' : null } |
  { 'ResolveClaim' : null } |
  { 'ReconcileMint' : null };
export interface NicpRedemptionClaim {
  'last_error' : [] | [string],
  'burn_block' : [] | [bigint],
  'adoption' : [] | [CollateralAdoption],
  'icp_due_e8s' : bigint,
  'owner' : Principal,
  'withdrawal_id' : [] | [bigint],
  'redeem_nicp_e8s' : bigint,
  'release' : [] | [ClaimRelease],
  'fee_e8s' : bigint,
  'updated_at_ns' : bigint,
  'vault_id' : bigint,
  'escrow_subaccount' : Uint8Array | number[],
  'created_at_ns' : bigint,
  'received_icp_e8s' : [] | [bigint],
  'stage' : ClaimStage,
  'funding_nonce' : bigint,
  'funding_block' : [] | [bigint],
  'approval_nonce' : bigint,
  'settlement_block' : [] | [bigint],
  'approval_block' : [] | [bigint],
  'original_nicp_e8s' : bigint,
}
export interface ObserveRepaymentArg {
  'operation_id' : bigint,
  'tx_hash' : string,
}
export interface OpenVaultAndBorrowV2Args {
  'collateral_amount' : bigint,
  'operation_id' : bigint,
  'borrow_amount' : bigint,
  'collateral_type' : [] | [Principal],
}
export interface OpenVaultSuccess {
  'block_index' : bigint,
  'vault_id' : bigint,
}
export interface OpenVaultV2Args {
  'collateral_amount' : bigint,
  'operation_id' : bigint,
  'collateral_type' : [] | [Principal],
}
export type OperationKindTag = { 'Repayment' : null } |
  { 'Refund' : null } |
  { 'Import' : null } |
  { 'Borrow' : null };
export interface OperationPage {
  'next_cursor' : [] | [bigint],
  'items' : Array<OperationView>,
}
export interface OperationView {
  'observed_exact_amount' : [] | [string],
  'kind' : OperationKindTag,
  'net_e8s' : bigint,
  'recipient' : [] | [string],
  'network' : XrplNetwork,
  'fee_e8s' : bigint,
  'xrpl_tx_hashes' : Array<string>,
  'updated_at_ns' : bigint,
  'operation_id' : bigint,
  'vault_id' : [] | [bigint],
  'ic_ledger_blocks' : BigUint64Array | bigint[],
  'resolution' : [] | [ClaimAction],
  'created_at_ns' : bigint,
  'held_exact_amount' : [] | [string],
  'next_action' : NextAction,
  'notes' : Array<string>,
  'debt_applied_e8s' : bigint,
  'phase' : Phase,
  'gross_e8s' : bigint,
  'settlement_cutoff_ns' : [] | [bigint],
}
export type OperatorPayoutRecoveryStatus = { 'NotHeld' : null } |
  { 'HeldForManualReview' : null } |
  { 'HeldAmbiguous' : null } |
  { 'RearmedAndAttempted' : null } |
  { 'HeldWithoutAbsenceProof' : null } |
  { 'HistoryScanInProgress' : null } |
  { 'HeldUnsupportedOrLegacy' : null } |
  { 'Settled' : null };
export interface PendingChainBurnAging {
  'pending_chain_burn_e8s' : bigint,
  'proof_count' : bigint,
  'age_ns' : [] | [bigint],
  'chain_id' : number,
  'oldest_reference_ns' : [] | [bigint],
}
export interface PendingIcusdRefundView {
  'retry_count' : number,
  'amount_e8s' : bigint,
  'burn_block_index' : bigint,
  'held_for_manual_retry' : boolean,
}
export interface PendingLiquidationV1 {
  'started_at_ns' : bigint,
  'op_id' : bigint,
  'tier' : LiquidationTier,
  'debt_to_clear_e8s' : bigint,
  'collateral_reserved_native' : bigint,
}
export type PendingPayoutKind = { 'Margin' : null } |
  { 'Redemption' : null } |
  { 'Excess' : null };
export interface PendingPayoutPage {
  'next_cursor' : [] | [bigint],
  'items' : Array<PendingPayoutView>,
}
export interface PendingPayoutView {
  'too_old_confirmed' : boolean,
  'retry_count' : number,
  'kind' : PendingPayoutKind,
  'minimum_net_raw' : [] | [bigint],
  'operation_id' : bigint,
  'redemption_block_index' : [] | [bigint],
  'hold_reason' : [] | [string],
  'amount_gross' : bigint,
  'reconciliation_required' : boolean,
  'amount_net_raw' : [] | [bigint],
  'ledger' : [] | [Principal],
  'held_for_manual_retry' : boolean,
}
export interface PendingStabilityPoolInterestNotification {
  'source_mint_block' : bigint,
  'receipt_protocol_version' : [] | [number],
  'amount_e8s' : bigint,
  'pool_principal' : Principal,
  'collateral_type' : Principal,
  'token_ledger' : Principal,
}
export interface PendingThreeUsdRefund {
  'dispatch_amount_e8s' : [] | [bigint],
  'source' : ThreeUsdRefundSource,
  'dispatch_submitted' : boolean,
  'retry_count' : number,
  'vault_id' : bigint,
  'resolution' : [] | [ThreeUsdRefundResolution],
  'amount_e8s' : bigint,
  'parent_absorb_id' : [] | [bigint],
  'ledger' : Principal,
  'op_nonce' : bigint,
  'legacy_dispatch_retryable' : boolean,
  'dispatch_block_index' : [] | [bigint],
  'dispatch_fee_e8s' : [] | [bigint],
  'stability_pool' : Principal,
}
export interface PerCollateralRateCurve {
  'markers' : Array<[number, number]>,
  'base_rate' : number,
  'collateral_type' : Principal,
}
export type Phase = { 'EscrowMintPending' : null } |
  { 'EscrowPullPending' : null } |
  { 'Held' : null } |
  { 'Delivered' : null } |
  { 'Complete' : null } |
  { 'ClaimResolved' : null } |
  { 'RefundPending' : null } |
  { 'EscrowBurnPending' : null } |
  { 'Prepared' : null } |
  { 'ReturnVerified' : null } |
  { 'Cancelled' : null } |
  { 'Submitted' : null } |
  { 'ReturnObserved' : null } |
  { 'IntentPrepared' : null } |
  { 'DebtApplied' : null } |
  { 'Signed' : null } |
  { 'IssuePrepared' : null } |
  { 'DebtCommitted' : null };
export interface PrepareNicpRedemption {
  'expected_owner' : Principal,
  'max_debt_e8s' : bigint,
  'expected_nicp_e8s' : bigint,
}
export interface PrepareRepaymentArg {
  'request_nonce' : Uint8Array | number[],
  'top_up_operation' : [] | [bigint],
  'network' : XrplNetwork,
  'vault_id' : bigint,
  'payer' : string,
  'max_e8s' : bigint,
  'full_close' : boolean,
}
export interface PreparedRedemptionOffer {
  'queue' : RedemptionQueue,
  'quote' : Result_21,
}
export type PriceSource = {
    'Xrc' : {
      'quote_asset_class' : XrcAssetClass,
      'quote_asset' : string,
      'base_asset_class' : XrcAssetClass,
      'base_asset' : string,
    }
  } |
  { 'CoinGecko' : { 'coin_id' : string, 'vs_currency' : string } } |
  {
    'LstWrapped' : {
      'quote_asset_class' : XrcAssetClass,
      'haircut' : number,
      'rate_canister_id' : Principal,
      'quote_asset' : string,
      'base_asset_class' : XrcAssetClass,
      'base_asset' : string,
      'rate_method' : string,
    }
  };
export type ProtocolArg = { 'Upgrade' : UpgradeArg } |
  { 'Init' : InitArg };
export interface ProtocolConfig {
  'global_rate_curve' : Array<[number, number]>,
  'bot_budget_remaining_e8s' : bigint,
  'recovery_rate_curve' : Array<[string, number]>,
  'redemption_fee_ceiling' : number,
  'ckusdc_ledger_principal' : [] | [Principal],
  'recovery_mode_threshold' : number,
  'bot_allowed_collateral_types' : Array<Principal>,
  'liquidation_bot_principal' : [] | [Principal],
  'reserve_redemption_fee' : number,
  'liquidation_protocol_share' : number,
  'mode' : Mode,
  'interest_split' : Array<InterestSplitArg>,
  'recovery_cr_multiplier' : number,
  'borrowing_fee_curve' : Array<[number, number]>,
  'ckusdt_ledger_principal' : [] | [Principal],
  'min_icusd_amount' : bigint,
  'redemption_fee_floor' : number,
  'interest_flush_threshold_e8s' : bigint,
  'three_pool_canister' : [] | [Principal],
  'collateral_configs' : Array<[Principal, CollateralConfig]>,
  'rmr_ceiling' : number,
  'ckstable_repay_fee' : number,
  'treasury_principal' : [] | [Principal],
  'rmr_ceiling_cr' : number,
  'frozen' : boolean,
  'bot_cr_tolerance_bps' : bigint,
  'icpswap_routing_enabled' : boolean,
  'ckusdc_enabled' : boolean,
  'ckusdt_enabled' : boolean,
  'rmr_floor' : number,
  'manual_mode_override' : boolean,
  'liquidation_bonus' : number,
  'reserve_redemptions_enabled' : boolean,
  'borrowing_fee' : number,
  'bot_budget_total_e8s' : bigint,
  'max_partial_liquidation_ratio' : number,
  'global_icusd_mint_cap' : bigint,
  'stability_pool_canister' : [] | [Principal],
  'rmr_floor_cr' : number,
}
export type ProtocolError = { 'GenericError' : string } |
  { 'TemporarilyUnavailable' : string } |
  { 'TransferError' : TransferError } |
  { 'AlreadyProcessing' : null } |
  { 'NotLowestCR' : null } |
  { 'SupplyInvariantHalted' : null } |
  { 'EvmAuth' : string } |
  { 'AnonymousCallerNotAllowed' : null } |
  { 'ChainAdmin' : string } |
  { 'AmountTooLow' : { 'minimum_amount' : bigint } } |
  { 'TransferFromError' : [TransferFromError, bigint] } |
  { 'CallerNotOwner' : null };
export interface ProtocolSnapshot {
  'total_debt' : bigint,
  'collateral_snapshots' : Array<CollateralSnapshot>,
  'timestamp' : bigint,
  'total_vault_count' : bigint,
  'total_collateral_value_usd' : bigint,
}
export interface ProtocolStatus {
  'last_icp_timestamp' : bigint,
  'borrowing_fee_curve_resolved' : Array<[number, number]>,
  'deficit_readonly_threshold_e8s' : bigint,
  'recovery_mode_threshold' : number,
  'per_collateral_interest' : Array<CollateralInterestInfo>,
  'reserve_redemption_fee' : number,
  'mode' : Mode,
  'interest_split' : Array<InterestSplitArg>,
  'recovery_cr_multiplier' : number,
  'interest_pool_share' : number,
  'dust_liquidation_threshold_e8s' : bigint,
  'total_icusd_borrowed' : bigint,
  'min_icusd_amount' : bigint,
  'snapshot_ts_ns' : bigint,
  'total_collateral_ratio' : number,
  'deficit_repayment_fraction' : number,
  'ckstable_repay_fee' : number,
  'windowed_liquidation_total_e8s' : bigint,
  'total_icp_margin' : bigint,
  'recovery_target_cr' : number,
  'frozen' : boolean,
  'weighted_average_interest_rate' : number,
  'liquidation_breaker_tripped' : boolean,
  'protocol_deficit_icusd' : bigint,
  'breaker_window_ns' : bigint,
  'manual_mode_override' : boolean,
  'liquidation_bonus' : number,
  'per_collateral_rate_curves' : Array<PerCollateralRateCurve>,
  'reserve_redemptions_enabled' : boolean,
  'total_deficit_repaid_icusd' : bigint,
  'global_icusd_mint_cap' : bigint,
  'breaker_window_debt_ceiling_e8s' : bigint,
  'last_icp_rate' : number,
}
export interface ProtocolStatusLite { 'price_e8s' : bigint }
export interface PublicXrplIcusdConfig {
  'settlement_paused' : boolean,
  'issuer_setup' : IssuerSetupState,
  'verified_minting_account' : [] | [Account],
  'escrow_account' : Account,
  'issuer_address' : [] | [string],
  'max_fee_drops' : bigint,
  'network' : [] | [XrplNetwork],
  'enabled' : boolean,
  'per_operation_cap_e8s' : bigint,
  'outstanding_cap_e8s' : bigint,
  'config_version' : bigint,
  'min_auto_refund_e8s' : bigint,
  'currency_hex' : string,
  'ready' : boolean,
  'issuance_paused' : boolean,
  'policy' : [] | [IssuerPolicy],
}
export interface QuarantinedReceiptView {
  'at_ns' : bigint,
  'ledger_index' : number,
  'sender' : string,
  'destination_tag' : [] | [number],
  'tx_hash' : string,
  'amount' : string,
  'reason' : string,
}
export interface RateCurve {
  'method' : InterpolationMethod,
  'markers' : Array<RateMarker>,
}
export interface RateMarker {
  'multiplier' : Uint8Array | number[],
  'cr_level' : Uint8Array | number[],
}
export interface RedeemQuotedRequest {
  'amount_e8s' : bigint,
  'expected_collateral_type' : Principal,
  'min_net_collateral_raw' : bigint,
}
export type RedemptionError = {
    'RedemptionCapacityExceeded' : { 'max_input_icusd_e8s' : bigint }
  } |
  {
    'RedemptionMinimumNotMet' : {
      'minimum_net_raw' : bigint,
      'actual_net_raw' : bigint,
    }
  } |
  { 'RedemptionQuoteUnavailable' : string } |
  { 'Protocol' : ProtocolError } |
  {
    'RedemptionPriorityChanged' : {
      'actual' : Principal,
      'expected' : Principal,
    }
  };
export type RedemptionOfferRefreshError = {
    'CandidateLimitExceeded' : { 'max_candidates' : bigint }
  } |
  { 'RefreshCooldown' : { 'retry_after_ns' : bigint } } |
  { 'RefreshInProgress' : { 'retry_after_ns' : bigint } } |
  { 'RefreshUnavailable' : { 'message' : string, 'retry_after_ns' : bigint } };
export type RedemptionPayoutStatus = { 'Queued' : null };
export interface RedemptionPreview {
  'estimate' : Result_21,
  'queue' : RedemptionQueue,
}
export interface RedemptionQueue {
  'rmr' : number,
  'observed_at_ns' : bigint,
  'entries' : Array<RedemptionQueueEntry>,
  'ranking_fresh' : boolean,
  'price_freshness_window_ns' : bigint,
}
export interface RedemptionQueueEntry {
  'price_fresh' : boolean,
  'decimals' : number,
  'max_net_collateral_raw' : bigint,
  'min_cr' : number,
  'eligible_debt_e8s' : bigint,
  'price_timestamp_ns' : bigint,
  'eligible_collateral_raw' : bigint,
  'health_headroom' : number,
  'liquidation_cr' : number,
  'run_index' : number,
  'collateral_type' : Principal,
  'price_usd' : number,
  'vault_count' : bigint,
  'weakest_vault_cr' : number,
  'symbol' : string,
  'max_input_icusd_e8s' : bigint,
}
export interface RedemptionQuote {
  'rmr' : number,
  'price_fresh' : boolean,
  'decimals' : number,
  'fee_e8s' : bigint,
  'gross_collateral_raw' : bigint,
  'effective_icusd_e8s' : bigint,
  'price_timestamp_ns' : bigint,
  'net_collateral_raw' : bigint,
  'amount_e8s' : bigint,
  'quote_validity_window_ns' : bigint,
  'ranking_fresh' : boolean,
  'ledger_fee_raw' : bigint,
  'run_index' : number,
  'collateral_type' : Principal,
  'price_usd' : number,
  'quoted_at_ns' : bigint,
  'symbol' : string,
  'max_input_icusd_e8s' : bigint,
}
export interface RedemptionResult {
  'decimals' : number,
  'icusd_block_index' : bigint,
  'net_collateral_raw' : bigint,
  'payout_status' : RedemptionPayoutStatus,
  'fee_paid_e8s' : bigint,
  'collateral_type' : Principal,
  'symbol' : string,
}
export interface RegisterChainArg {
  'rpc_endpoints' : Array<string>,
  'gas_strategy' : GasStrategy,
  'finality_depth' : number,
  'chain_native_decimals' : number,
  'display_name' : string,
  'chain_id' : number,
  'min_quorum_providers' : [] | [number],
}
export interface RepayAndCloseSuccess {
  'collateral_return_block_index' : [] | [bigint],
  'repay_block_index' : bigint,
}
export interface RepaymentIntentView {
  'payment_json' : string,
  'quote_time_ns' : bigint,
  'network' : XrplNetwork,
  'operation_id' : bigint,
  'destination_tag' : number,
  'issuer' : string,
  'currency' : string,
  'payer' : string,
  'max_e8s' : bigint,
}
export interface RepaymentSettlement {
  'three_usd_payment' : [] | [ThreeUsdRepaymentPayment],
  'interest_before' : bigint,
  'last_accrual_time' : bigint,
  'debt_before' : bigint,
  'forgiven' : bigint,
}
export interface ReserveBalance {
  'balance' : bigint,
  'ledger' : Principal,
  'symbol' : string,
}
export interface ReserveRedemptionAdminStatus {
  'journal_count' : bigint,
  'operation_id' : [] | [bigint],
  'unresolved_leg' : [] | [ReserveRedemptionLegHint],
  'phase' : [] | [string],
}
export interface ReserveRedemptionLegHint {
  'to' : Account,
  'leg' : string,
  'created_at_time_ns' : bigint,
  'from' : Account,
  'memo' : Uint8Array | number[],
  'ledger' : Principal,
  'amount' : bigint,
  'spender' : [] | [Account],
}
export interface ReserveRedemptionResult {
  'icusd_block_index' : bigint,
  'stable_token_used' : Principal,
  'vault_spillover_amount' : bigint,
  'fee_amount' : bigint,
  'stable_amount_sent' : bigint,
}
export interface ReserveRedemptionStatus {
  'stable_token' : Principal,
  'treasury_fee_e6s' : bigint,
  'refund_amount_e8s' : [] | [bigint],
  'treasury_block_index' : [] | [bigint],
  'pull_block_index' : [] | [bigint],
  'payout_block_index' : [] | [bigint],
  'icusd_amount_e8s' : bigint,
  'stable_amount_e6s' : bigint,
  'refund_block_index' : [] | [bigint],
  'phase' : string,
}
export interface ReserveSettlementProofArg {
  'expected_burner' : [] | [string],
  'burn_tx_hash' : string,
  'burn_log_index' : bigint,
  'reserve_tx_hash' : string,
  'reserve_transfer_log_index' : bigint,
}
export interface ResolveClaimArg {
  'action' : ClaimAction,
  'operation_id' : bigint,
}
export type Result = { 'Ok' : bigint } |
  { 'Err' : ProtocolError };
export type Result_1 = { 'Ok' : null } |
  { 'Err' : ProtocolError };
export type Result_10 = { 'Ok' : null } |
  { 'Err' : string };
export type Result_11 = { 'Ok' : [] | [bigint] } |
  { 'Err' : ProtocolError };
export type Result_12 = { 'Ok' : PublicXrplIcusdConfig } |
  { 'Err' : XrplIcusdError };
export type Result_13 = { 'Ok' : Amm1DonationInspectionPage } |
  { 'Err' : ProtocolError };
export type Result_14 = { 'Ok' : BotProofAuditEventsResponse } |
  { 'Err' : ProtocolError };
export type Result_15 = { 'Ok' : ChainReserveReport } |
  { 'Err' : ProtocolError };
export type Result_16 = { 'Ok' : ChainRpcEndpointSetDigestV1 } |
  { 'Err' : ChainRpcEndpointDigestError };
export type Result_17 = { 'Ok' : BorrowFeeMintRecoveryPage } |
  { 'Err' : ProtocolError };
export type Result_18 = {
    'Ok' : Array<PendingStabilityPoolInterestNotification>
  } |
  { 'Err' : ProtocolError };
export type Result_19 = { 'Ok' : TreasuryInterestMintRecoveryPage } |
  { 'Err' : ProtocolError };
export type Result_2 = { 'Ok' : string } |
  { 'Err' : ProtocolError };
export type Result_20 = { 'Ok' : TreasuryStableTransferRecoveryPage } |
  { 'Err' : ProtocolError };
export type Result_21 = { 'Ok' : RedemptionQuote } |
  { 'Err' : RedemptionError };
export type Result_22 = { 'Ok' : number } |
  { 'Err' : ProtocolError };
export type Result_23 = { 'Ok' : ThreeUsdRepaymentQuote } |
  { 'Err' : ProtocolError };
export type Result_24 = { 'Ok' : ThreeUsdReserveInventoryPage } |
  { 'Err' : ProtocolError };
export type Result_25 = { 'Ok' : Array<UnsupportedIcrcReceipt> } |
  { 'Err' : string };
export type Result_26 = { 'Ok' : number } |
  { 'Err' : ProtocolError };
export type Result_27 = { 'Ok' : VaultOperationStatus } |
  { 'Err' : ProtocolError };
export type Result_28 = { 'Ok' : Array<Principal> } |
  { 'Err' : ProtocolError };
export type Result_29 = { 'Ok' : XrpVaultDepositAddress } |
  { 'Err' : ProtocolError };
export type Result_3 = { 'Ok' : ReserveRedemptionAdminStatus } |
  { 'Err' : ProtocolError };
export type Result_30 = { 'Ok' : CoverageReport } |
  { 'Err' : XrplIcusdError };
export type Result_31 = { 'Ok' : Array<QuarantinedReceiptView> } |
  { 'Err' : XrplIcusdError };
export type Result_32 = { 'Ok' : boolean } |
  { 'Err' : ProtocolError };
export type Result_33 = { 'Ok' : ConsentInfo } |
  { 'Err' : Icrc21Error };
export type Result_34 = { 'Ok' : ChainVaultV1 } |
  { 'Err' : ProtocolError };
export type Result_35 = { 'Ok' : OpenVaultSuccess } |
  { 'Err' : ProtocolError };
export type Result_36 = { 'Ok' : XrpVaultOpenInfo } |
  { 'Err' : ProtocolError };
export type Result_37 = { 'Ok' : OperatorPayoutRecoveryStatus } |
  { 'Err' : ProtocolError };
export type Result_38 = { 'Ok' : LegacySpBurnCompensationIdentity } |
  { 'Err' : ProtocolError };
export type Result_39 = { 'Ok' : PreparedRedemptionOffer } |
  { 'Err' : RedemptionOfferRefreshError };
export type Result_4 = { 'Ok' : NicpRedemptionClaim } |
  { 'Err' : string };
export type Result_40 = { 'Ok' : RepaymentIntentView } |
  { 'Err' : XrplIcusdError };
export type Result_41 = { 'Ok' : ChainSupplyReconciliation } |
  { 'Err' : ProtocolError };
export type Result_42 = { 'Ok' : CkSolIcpPayment } |
  { 'Err' : string };
export type Result_43 = { 'Ok' : ThreeUsdRepaymentReceipt } |
  { 'Err' : ProtocolError };
export type Result_44 = { 'Ok' : QuarantinedReceiptView } |
  { 'Err' : XrplIcusdError };
export type Result_45 = { 'Ok' : RedemptionResult } |
  { 'Err' : RedemptionError };
export type Result_46 = { 'Ok' : ReserveRedemptionResult } |
  { 'Err' : ProtocolError };
export type Result_47 = { 'Ok' : ChainHotWalletBalanceRefresh } |
  { 'Err' : ProtocolError };
export type Result_48 = { 'Ok' : SpBurnRefundReceipt } |
  { 'Err' : ProtocolError };
export type Result_49 = { 'Ok' : RepayAndCloseSuccess } |
  { 'Err' : ProtocolError };
export type Result_5 = { 'Ok' : Array<[Principal, string]> } |
  { 'Err' : ProtocolError };
export type Result_50 = { 'Ok' : ThreeUsdReserveIngressV2StatusView } |
  { 'Err' : ProtocolError };
export type Result_51 = { 'Ok' : IssuerSetupStatus } |
  { 'Err' : XrplIcusdError };
export type Result_52 = { 'Ok' : Uint8Array | number[] } |
  { 'Err' : ProtocolError };
export type Result_53 = { 'Ok' : SpLiquidationReceipt } |
  { 'Err' : ProtocolError };
export type Result_54 = { 'Ok' : StabilityPoolLiquidationResult } |
  { 'Err' : ProtocolError };
export type Result_55 = { 'Ok' : ChainStabilityPoolLiquidationResult } |
  { 'Err' : ProtocolError };
export type Result_56 = { 'Ok' : XrpSpAbsorbResult } |
  { 'Err' : ProtocolError };
export type Result_57 = { 'Ok' : XrpSpAbsorbPreflight } |
  { 'Err' : ProtocolError };
export type Result_58 = { 'Ok' : XrpSpAbsorbStatus } |
  { 'Err' : ProtocolError };
export type Result_59 = { 'Ok' : bigint } |
  { 'Err' : string };
export type Result_6 = { 'Ok' : SuccessWithFee } |
  { 'Err' : ProtocolError };
export type Result_60 = { 'Ok' : number } |
  { 'Err' : ProtocolError };
export type Result_61 = { 'Ok' : Account } |
  { 'Err' : XrplIcusdError };
export type Result_7 = { 'Ok' : OperationView } |
  { 'Err' : XrplIcusdError };
export type Result_8 = { 'Ok' : BotLiquidationResult } |
  { 'Err' : ProtocolError };
export type Result_9 = { 'Ok' : CkSolPayment } |
  { 'Err' : string };
export interface SetPausesArg {
  'settlement_paused' : [] | [boolean],
  'issuance_paused' : [] | [boolean],
}
export interface SettlementProofIds {
  'pending' : Array<string>,
  'reserve' : Array<string>,
}
export interface SpBurnRefundReceipt {
  'refund_memo' : Uint8Array | number[],
  'recipient' : Principal,
  'vault_id' : bigint,
  'amount_e8s' : bigint,
  'burn_block_index' : bigint,
  'ledger' : Principal,
  'refund_block_index' : bigint,
  'refund_created_at_time' : bigint,
}
export type SpLiquidationPayment = { 'Icusd' : null } |
  { 'Ckusdc' : null } |
  { 'Ckusdt' : null };
export interface SpLiquidationPaymentTuple {
  'destination' : Account,
  'source' : Account,
  'created_at_time_ns' : bigint,
  'memo' : Uint8Array | number[],
  'amount_raw' : bigint,
  'ledger_fee_raw' : bigint,
  'ledger' : Principal,
  'op_nonce' : bigint,
}
export interface SpLiquidationPayoutTuple {
  'destination' : Account,
  'source' : Account,
  'created_at_time_ns' : bigint,
  'memo' : Uint8Array | number[],
  'amount_raw' : bigint,
  'ledger_fee_raw' : bigint,
  'ledger' : Principal,
  'op_nonce' : bigint,
  'gross_raw' : bigint,
}
export type SpLiquidationPhaseView = { 'PaymentConfirmed' : null } |
  { 'PayoutSettled' : null } |
  { 'PaymentNoEffect' : null } |
  { 'Prepared' : null } |
  { 'PayoutSubmitted' : null } |
  { 'PaymentSubmitted' : null } |
  { 'PayoutNoEffect' : null } |
  { 'Cancelled' : null } |
  { 'DebtCommitted' : null };
export interface SpLiquidationReceipt {
  'request_id' : Uint8Array | number[],
  'payout_tuple' : [] | [SpLiquidationPayoutTuple],
  'payout_operation_id' : [] | [bigint],
  'collateral_price_e8s' : bigint,
  'collateral_gross_raw' : bigint,
  'pull_fee_raw' : bigint,
  'vault_id' : bigint,
  'payment_block_index' : [] | [bigint],
  'payout_block_index' : [] | [bigint],
  'payout_net_raw' : [] | [bigint],
  'collateral_price_decimal' : Uint8Array | number[],
  'surcharge_raw' : bigint,
  'principal_raw' : bigint,
  'phase' : SpLiquidationPhaseView,
  'collateral_ledger' : Principal,
  'collateral_net_raw' : bigint,
  'gross_payment_raw' : bigint,
  'payment' : SpLiquidationPayment,
  'payment_tuple' : SpLiquidationPaymentTuple,
  'collateral_payout_net_raw' : bigint,
  'debt_e8s' : bigint,
}
export interface SpLiquidationRequest {
  'request_id' : Uint8Array | number[],
  'max_gross_raw' : bigint,
  'max_debt_e8s' : bigint,
  'vault_id' : bigint,
  'payment' : SpLiquidationPayment,
}
export type SpProofLedger = { 'IcusdBurn' : null } |
  { 'ThreePoolTransfer' : null } |
  { 'ThreePoolTransferDefault' : null };
export interface SpWritedownProof {
  'block_index' : bigint,
  'ledger_kind' : SpProofLedger,
  'vault_id_memo' : bigint,
}
export interface StabilityPoolConfig {
  'enabled' : boolean,
  'liquidation_discount' : bigint,
  'stability_pool_canister' : [] | [Principal],
}
export interface StabilityPoolLiquidationResult {
  'fee' : bigint,
  'collateral_price_e8s' : bigint,
  'block_index' : bigint,
  'vault_id' : bigint,
  'liquidated_debt' : bigint,
  'success' : boolean,
  'collateral_type' : string,
  'collateral_received' : bigint,
}
export type StableTokenType = { 'CKUSDC' : null } |
  { 'CKUSDT' : null };
export interface StandardRecord { 'url' : string, 'name' : string }
export interface StoredThreeUsdReserveAbsorbResult {
  'result' : StabilityPoolLiquidationResult,
  'vault_id' : bigint,
  'three_usd_amount_e8s' : bigint,
  'ledger' : Principal,
  'caller' : Principal,
  'absorb_id' : bigint,
  'proof' : SpWritedownProof,
  'icusd_debt_covered_e8s' : bigint,
}
export interface SuccessWithFee {
  'block_index' : bigint,
  'debt_liquidated_e8s' : [] | [bigint],
  'fee_amount_paid' : bigint,
  'stable_pulled_e6s' : [] | [bigint],
  'collateral_amount_received' : [] | [bigint],
  'xrp_claim_id' : [] | [bigint],
}
export interface SupplyAudit {
  'total_e8s' : bigint,
  'per_chain' : Array<SupplyAuditEntry>,
}
export interface SupplyAuditEntry {
  'supply_e8s' : bigint,
  'display_name' : string,
  'chain_id' : number,
}
export interface ThreeUsdIngressNonInclusionScan {
  'tip_log_length' : [] | [bigint],
  'tuple' : ThreeUsdReserveIngressTuple,
  'ledger' : Principal,
  'next_block_index' : bigint,
}
export type ThreeUsdRefundResolution = {
    'ReceiptVerified' : {
      'block_index' : bigint,
      'fee_e8s' : bigint,
      'reconciled_at_ns' : bigint,
    }
  };
export type ThreeUsdRefundSource = { 'DefaultAccount' : null } |
  { 'LegacyHashedReserve' : null };
export interface ThreeUsdRepaymentArg {
  'max_three_usd_e8s' : bigint,
  'operation_id' : bigint,
  'vault_id' : bigint,
  'ledger' : Principal,
  'min_debt_reduction_e8s' : bigint,
}
export interface ThreeUsdRepaymentPayment {
  'operation_id' : bigint,
  'amount_e8s' : bigint,
  'ledger' : Principal,
}
export type ThreeUsdRepaymentPhase = { 'Rejected' : null } |
  { 'NeedsReconciliation' : null } |
  { 'Submitted' : null } |
  { 'Completed' : null };
export interface ThreeUsdRepaymentQuote {
  'max_three_usd_e8s' : bigint,
  'owner' : Principal,
  'vault_id' : bigint,
  'three_usd_amount_e8s' : bigint,
  'ledger_fee_e8s' : bigint,
  'debt_reduction_e8s' : bigint,
  'ledger' : Principal,
  'expires_at_ns' : bigint,
  'virtual_price_e18' : bigint,
  'debt_e8s' : bigint,
}
export interface ThreeUsdRepaymentReceipt {
  'block_index' : [] | [bigint],
  'operation_id' : bigint,
  'vault_id' : bigint,
  'error' : [] | [string],
  'three_usd_amount_e8s' : bigint,
  'debt_reduction_e8s' : bigint,
  'ledger' : Principal,
  'phase' : ThreeUsdRepaymentPhase,
}
export interface ThreeUsdReserveCollateralPayout {
  'destination' : Account,
  'source' : Account,
  'created_at_time_ns' : bigint,
  'memo' : Uint8Array | number[],
  'net_e8s' : bigint,
  'operation_id' : bigint,
  'fee_arg_e8s' : [] | [bigint],
  'ledger' : Principal,
  'op_nonce' : bigint,
  'candidate_block_index' : [] | [bigint],
  'expected_fee_e8s' : bigint,
  'collateral_type' : Principal,
  'gross_e8s' : bigint,
  'rearmed_attempts' : Array<ThreeUsdReservePayoutAttempt>,
  'observed_fee_e8s' : [] | [bigint],
}
export interface ThreeUsdReserveIngressJournal {
  'ingress_proof_verified' : boolean,
  'request' : ThreeUsdReserveIngressRequest,
  'non_inclusion_scan' : [] | [ThreeUsdIngressNonInclusionScan],
  'protocol_refund_fee_reserve_e8s' : bigint,
  'phase' : ThreeUsdReserveIngressPhase,
  'confirmed_unindexable_block' : [] | [bigint],
  'refund' : [] | [ThreeUsdReserveIngressRefund],
}
export interface ThreeUsdReserveIngressKey {
  'vault_id' : bigint,
  'absorb_id' : bigint,
  'stability_pool' : Principal,
}
export type ThreeUsdReserveIngressPhase = {
    'PreTransferRejected' : { 'reason' : string }
  } |
  {
    'TransferConfirmed' : {
      'tuple' : ThreeUsdReserveIngressTuple,
      'block_index' : bigint,
    }
  } |
  { 'AdmissionPending' : null } |
  {
    'Absorbed' : {
      'result' : StabilityPoolLiquidationResult,
      'tuple' : ThreeUsdReserveIngressTuple,
      'block_index' : bigint,
    }
  } |
  {
    'FailedAfterTransfer' : {
      'tuple' : ThreeUsdReserveIngressTuple,
      'block_index' : bigint,
      'error' : string,
    }
  } |
  {
    'NoTransferProven' : {
      'tip_log_length' : bigint,
      'tuple' : ThreeUsdReserveIngressTuple,
    }
  } |
  { 'SubmittedOrUnknown' : { 'tuple' : ThreeUsdReserveIngressTuple } };
export interface ThreeUsdReserveIngressRefund {
  'settled_receipt' : [] | [ThreeUsdReserveRefundReceipt],
  'op_nonce' : bigint,
  'required_net_credit_e8s' : bigint,
}
export interface ThreeUsdReserveIngressRequest {
  'three_usd_amount_e8s' : bigint,
  'ledger' : Principal,
  'icusd_debt_covered_e8s' : bigint,
}
export interface ThreeUsdReserveIngressTuple {
  'destination' : Account,
  'spender_subaccount' : [] | [Uint8Array | number[]],
  'source' : Account,
  'created_at_time_ns' : bigint,
  'spender_owner' : Principal,
  'memo' : Uint8Array | number[],
  'fee_e8s' : [] | [bigint],
  'amount_e8s' : bigint,
  'ledger_fee_e8s' : bigint,
  'parent_absorb_id' : bigint,
  'op_nonce' : bigint,
}
export type ThreeUsdReserveIngressV2Status = {
    'FailedAfterTransferRefunded' : {
      'transfer_block_index' : bigint,
      'error' : string,
      'ingress_fee_e8s' : bigint,
      'refund_receipt' : ThreeUsdReserveRefundReceipt,
      'refund_fee_e8s' : bigint,
    }
  } |
  { 'TransferSubmittedOrUnknown' : null } |
  { 'PreTransferRejected' : { 'reason' : string } } |
  { 'TransferConfirmed' : { 'transfer_block_index' : bigint } } |
  {
    'FailedRefundPending' : {
      'transfer_block_index' : bigint,
      'refund_amount_e8s' : bigint,
      'error' : string,
    }
  } |
  { 'AdmissionPending' : null } |
  { 'Unseen' : null } |
  {
    'Absorbed' : {
      'result' : StabilityPoolLiquidationResult,
      'transfer_block_index' : bigint,
      'proportional_refund' : [] | [ThreeUsdReserveRefundReceipt],
      'ingress_fee_e8s' : bigint,
    }
  } |
  { 'ReconciliationRequired' : { 'reason' : string } } |
  {
    'AbsorbedRefundPending' : {
      'result' : StabilityPoolLiquidationResult,
      'transfer_block_index' : bigint,
      'refund_amount_e8s' : bigint,
    }
  };
export interface ThreeUsdReserveIngressV2StatusView {
  'status' : ThreeUsdReserveIngressV2Status,
  'vault_id' : bigint,
  'absorb_id' : bigint,
  'stability_pool' : Principal,
}
export interface ThreeUsdReserveInventoryContext {
  'payout_rows' : bigint,
  'payout_candidate_scan_rows' : bigint,
  'v1_cutover' : ThreeUsdReserveV1Cutover,
  'proof_result_rows' : bigint,
  'refund_rows' : bigint,
  'payout_operation_rows' : bigint,
  'three_usd_ledger' : [] | [Principal],
  'v2_client_ready' : boolean,
  'ingress_enabled' : boolean,
  'ingress_rows' : bigint,
  'stability_pool_canister' : [] | [Principal],
  'protocol_3usd_reserves_e8s' : bigint,
}
export type ThreeUsdReserveInventoryCursor = {
    'AfterCollateralPayout' : ThreeUsdReserveIngressKey
  } |
  { 'AfterPayoutCandidateScan' : ThreeUsdReserveIngressKey } |
  { 'AfterRefund' : bigint } |
  { 'AfterIngress' : ThreeUsdReserveIngressKey } |
  { 'AfterPayoutOperation' : bigint } |
  { 'AfterAbsorbProof' : [SpProofLedger, bigint] };
export type ThreeUsdReserveInventoryEntry = {
    'PayoutOperation' : {
      'key' : ThreeUsdReserveIngressKey,
      'operation_id' : bigint,
    }
  } |
  {
    'PayoutCandidateScan' : {
      'key' : ThreeUsdReserveIngressKey,
      'row' : ThreeUsdReservePayoutCandidateScan,
    }
  } |
  { 'Refund' : { 'row' : PendingThreeUsdRefund, 'op_nonce' : bigint } } |
  {
    'Ingress' : {
      'key' : ThreeUsdReserveIngressKey,
      'row' : ThreeUsdReserveIngressJournal,
    }
  } |
  {
    'CollateralPayout' : {
      'key' : ThreeUsdReserveIngressKey,
      'row' : ThreeUsdReserveCollateralPayout,
    }
  } |
  {
    'AbsorbProof' : {
      'row' : StoredThreeUsdReserveAbsorbResult,
      'block_index' : bigint,
      'ledger' : SpProofLedger,
    }
  };
export interface ThreeUsdReserveInventoryPage {
  'context' : ThreeUsdReserveInventoryContext,
  'entries' : Array<ThreeUsdReserveInventoryEntry>,
  'next_cursor' : [] | [ThreeUsdReserveInventoryCursor],
}
export interface ThreeUsdReservePayoutAttempt {
  'created_at_time_ns' : bigint,
  'memo' : Uint8Array | number[],
  'fee_arg_e8s' : [] | [bigint],
  'op_nonce' : bigint,
  'candidate_block_index' : [] | [bigint],
  'observed_fee_e8s' : [] | [bigint],
}
export interface ThreeUsdReservePayoutCandidateScan {
  'next_index' : bigint,
  'operation_id' : bigint,
  'multiple_candidates' : boolean,
  'snapshot_log_length' : bigint,
  'candidate_block_index' : [] | [bigint],
  'snapshot_count' : number,
  'attempt_nonce' : bigint,
  'start_index' : bigint,
}
export interface ThreeUsdReserveRefundReceipt {
  'tuple' : ThreeUsdReserveRefundTuple,
  'block_index' : bigint,
}
export interface ThreeUsdReserveRefundTuple {
  'source_subaccount' : [] | [Uint8Array | number[]],
  'destination' : Account,
  'charged_fee_e8s' : bigint,
  'created_at_time_ns' : bigint,
  'memo' : Uint8Array | number[],
  'fee_e8s' : [] | [bigint],
  'amount_e8s' : bigint,
  'source_owner' : Principal,
}
export type ThreeUsdReserveV1Cutover = {
    'Reconciled' : {
      'operator' : Principal,
      'resolved_at_ns' : bigint,
      'evidence_sha256' : Uint8Array | number[],
    }
  } |
  { 'Retired' : null } |
  { 'NoLegacyExposure' : null } |
  { 'Quarantined' : null };
export type TransferError = {
    'GenericError' : { 'message' : string, 'error_code' : bigint }
  } |
  { 'TemporarilyUnavailable' : null } |
  { 'BadBurn' : { 'min_burn_amount' : bigint } } |
  { 'Duplicate' : { 'duplicate_of' : bigint } } |
  { 'BadFee' : { 'expected_fee' : bigint } } |
  { 'CreatedInFuture' : { 'ledger_time' : bigint } } |
  { 'TooOld' : null } |
  { 'InsufficientFunds' : { 'balance' : bigint } };
export type TransferFromError = {
    'GenericError' : { 'message' : string, 'error_code' : bigint }
  } |
  { 'TemporarilyUnavailable' : null } |
  { 'InsufficientAllowance' : { 'allowance' : bigint } } |
  { 'BadBurn' : { 'min_burn_amount' : bigint } } |
  { 'Duplicate' : { 'duplicate_of' : bigint } } |
  { 'BadFee' : { 'expected_fee' : bigint } } |
  { 'CreatedInFuture' : { 'ledger_time' : bigint } } |
  { 'TooOld' : null } |
  { 'InsufficientFunds' : { 'balance' : bigint } };
export interface TransformArgs {
  'context' : Uint8Array | number[],
  'response' : HttpResponse,
}
export type TreasuryInterestMintPhase = {
    'NotifyPending' : { 'mint_block_index' : bigint }
  } |
  { 'MintPending' : null } |
  { 'ReceiptRecoveryRequired' : null } |
  { 'AwaitingHistoryFloor' : null };
export interface TreasuryInterestMintRecoveryPage {
  'next_cursor' : [] | [bigint],
  'items' : Array<TreasuryInterestMintRecoveryRow>,
}
export interface TreasuryInterestMintRecoveryRow {
  'tuple' : BorrowMintTuple,
  'expiry_proven' : boolean,
  'phase' : TreasuryInterestMintPhase,
  'absence_scan' : [] | [BorrowMintAbsenceScan],
  'history_floor' : [] | [bigint],
  'route' : TreasuryInterestMintRoute,
  'treasury' : Principal,
}
export type TreasuryInterestMintRoute = { 'ThreePool' : null } |
  { 'StabilityPool' : { 'collateral_type' : Principal } } |
  { 'Treasury' : null };
export interface TreasuryStableTransferJournal {
  'gross_amount_e6s' : [] | [bigint],
  'asset_type' : AssetType,
  'source' : TreasuryStableTransferSource,
  'created_at_time_ns' : bigint,
  'deposit_type' : DepositType,
  'memo' : Uint8Array | number[],
  'fee_e6s' : [] | [bigint],
  'amount_e6s' : bigint,
  'ledger' : Principal,
  'op_nonce' : bigint,
  'expiry_proven' : boolean,
  'phase' : TreasuryStableTransferPhase,
  'recovery_scan' : [] | [BorrowMintAbsenceScan],
  'history_floor' : [] | [bigint],
  'treasury' : [] | [Principal],
}
export type TreasuryStableTransferPhase = {
    'NotifyPending' : { 'block_index' : bigint }
  } |
  { 'ReceiptRecoveryRequired' : null } |
  { 'ConfigurationReviewRequired' : { 'block_index' : bigint } } |
  { 'TransferPending' : null } |
  { 'AwaitingPreflight' : null } |
  { 'ConfigurationHold' : null };
export interface TreasuryStableTransferRecoveryPage {
  'next_cursor' : [] | [TreasuryStableTransferSource],
  'items' : Array<TreasuryStableTransferJournal>,
}
export interface TreasuryStableTransferSource {
  'block_index' : bigint,
  'lane' : string,
  'slot' : number,
  'ledger' : Principal,
}
export interface TreasuryStats {
  'pending_treasury_collateral_entries' : bigint,
  'liquidation_protocol_share' : number,
  'snapshot_ts_ns' : bigint,
  'interest_flush_threshold_e8s' : bigint,
  'pending_treasury_interest' : bigint,
  'treasury_principal' : [] | [Principal],
  'total_accrued_interest_system' : bigint,
  'pending_interest_for_pools_total' : bigint,
}
export type UnsupportedIcrcOperation = { 'Approve' : null } |
  { 'Transfer' : null } |
  { 'TransferFrom' : null };
export interface UnsupportedIcrcReceipt {
  'fee' : [] | [bigint],
  'destination' : Account,
  'block_index' : bigint,
  'source' : [] | [Account],
  'memo' : Uint8Array | number[],
  'operation_id' : bigint,
  'ledger' : Principal,
  'operation' : UnsupportedIcrcOperation,
  'created_at_time' : bigint,
  'amount' : bigint,
}
export interface UpdateChainConfigArg {
  'rpc_endpoints' : [] | [Array<string>],
  'gas_strategy' : [] | [GasStrategy],
  'finality_depth' : [] | [number],
  'display_name' : [] | [string],
  'min_quorum_providers' : [] | [[] | [number]],
}
export interface UpgradeArg {
  'mode' : [] | [Mode],
  'description' : [] | [string],
  'preserve_sp_liquidation_pause' : [] | [boolean],
}
export interface Vault {
  'collateral_amount' : bigint,
  'owner' : Principal,
  'bot_processing' : boolean,
  'vault_id' : bigint,
  'collateral_type' : Principal,
  'last_accrual_time' : bigint,
  'accrued_interest' : bigint,
  'borrowed_icusd_amount' : bigint,
}
export type Vault215Diagnostic_ProtocolError = { 'GenericError' : string } |
  { 'TemporarilyUnavailable' : string } |
  { 'TransferError' : Vault215Diagnostic_TransferError } |
  { 'AlreadyProcessing' : null } |
  { 'NotLowestCR' : null } |
  { 'SupplyInvariantHalted' : null } |
  { 'EvmAuth' : string } |
  { 'AnonymousCallerNotAllowed' : null } |
  { 'ChainAdmin' : string } |
  { 'AmountTooLow' : { 'minimum_amount' : bigint } } |
  { 'TransferFromError' : [Vault215Diagnostic_TransferFromError, bigint] } |
  { 'CallerNotOwner' : null };
export type Vault215Diagnostic_Result_26 = {
    'Ok' : Array<Vault215Diagnostic_Vault215SpLiquidationDiagnostic>
  } |
  { 'Err' : Vault215Diagnostic_ProtocolError };
export type Vault215Diagnostic_SpLiquidationPhaseView = {
    'PaymentConfirmed' : null
  } |
  { 'PayoutSettled' : null } |
  { 'PaymentNoEffect' : null } |
  { 'Prepared' : null } |
  { 'PayoutSubmitted' : null } |
  { 'PaymentSubmitted' : null } |
  { 'PayoutNoEffect' : null } |
  { 'Cancelled' : null } |
  { 'DebtCommitted' : null };
export type Vault215Diagnostic_TransferError = {
    'GenericError' : { 'message' : string, 'error_code' : bigint }
  } |
  { 'TemporarilyUnavailable' : null } |
  { 'BadBurn' : { 'min_burn_amount' : bigint } } |
  { 'Duplicate' : { 'duplicate_of' : bigint } } |
  { 'BadFee' : { 'expected_fee' : bigint } } |
  { 'CreatedInFuture' : { 'ledger_time' : bigint } } |
  { 'TooOld' : null } |
  { 'InsufficientFunds' : { 'balance' : bigint } };
export type Vault215Diagnostic_TransferFromError = {
    'GenericError' : { 'message' : string, 'error_code' : bigint }
  } |
  { 'TemporarilyUnavailable' : null } |
  { 'InsufficientAllowance' : { 'allowance' : bigint } } |
  { 'BadBurn' : { 'min_burn_amount' : bigint } } |
  { 'Duplicate' : { 'duplicate_of' : bigint } } |
  { 'BadFee' : { 'expected_fee' : bigint } } |
  { 'CreatedInFuture' : { 'ledger_time' : bigint } } |
  { 'TooOld' : null } |
  { 'InsufficientFunds' : { 'balance' : bigint } };
export interface Vault215Diagnostic_Vault215SpLiquidationDiagnostic {
  'request_id' : Uint8Array | number[],
  'payout_operation_id' : [] | [bigint],
  'payout_ledger' : [] | [Principal],
  'payment_block_index' : [] | [bigint],
  'payout_block_index' : [] | [bigint],
  'caller' : Principal,
  'phase' : Vault215Diagnostic_SpLiquidationPhaseView,
  'payment_ledger' : Principal,
}
export interface VaultArg { 'vault_id' : bigint, 'amount' : bigint }
export interface VaultArgWithToken {
  'vault_id' : bigint,
  'amount' : bigint,
  'token_type' : StableTokenType,
}
export type VaultCollateralPullPhase = {
    'SafeNoEffect' : { 'message' : string }
  } |
  { 'Prepared' : null } |
  { 'VaultCredited' : { 'block_index' : bigint } } |
  { 'PullConfirmed' : { 'block_index' : bigint } } |
  { 'Submitted' : null } |
  { 'Completed' : { 'result' : VaultOperationResult } };
export type VaultCollateralPullRequest = {
    'AddMargin' : { 'vault_id' : bigint, 'amount_e8s' : bigint }
  } |
  { 'OpenVault' : { 'amount_e8s' : bigint, 'collateral_type' : Principal } } |
  {
    'OpenVaultAndBorrow' : {
      'amount_e8s' : bigint,
      'borrow_amount_e8s' : bigint,
      'collateral_type' : Principal,
    }
  };
export interface VaultDebtCorrection {
  'correct_accrued_interest_e8s' : bigint,
  'vault_id' : bigint,
  'correct_borrowed_e8s' : bigint,
}
export interface VaultIntent {
  'action' : number,
  'owner' : string,
  'recipient' : string,
  'collateral_wei' : bigint,
  'vault_id' : bigint,
  'chain_id' : bigint,
  'nonce' : bigint,
  'deadline_secs' : bigint,
  'debt_e8s' : bigint,
}
export interface VaultOperationCancelArg {
  'request' : VaultCollateralPullRequest,
  'operation_id' : bigint,
}
export interface VaultOperationIdArg { 'operation_id' : bigint }
export type VaultOperationResult = {
    'AddMargin' : { 'block_index' : bigint, 'vault_id' : bigint }
  } |
  { 'OpenVault' : { 'block_index' : bigint, 'vault_id' : bigint } } |
  {
    'OpenVaultAndBorrow' : {
      'failure' : [] | [string],
      'block_index' : bigint,
      'vault_id' : bigint,
      'borrowed' : boolean,
    }
  };
export interface VaultOperationStatus {
  'active' : [] | [VaultOperationView],
  'acknowledged_through' : bigint,
}
export interface VaultOperationView {
  'request' : VaultCollateralPullRequest,
  'operation_id' : bigint,
  'vault_id' : bigint,
  'recovery' : [] | [AddMarginRecovery],
  'phase' : VaultCollateralPullPhase,
  'confirmed_wide_block_index' : [] | [bigint],
}
export interface VaultRedemption {
  'icusd_redeemed_e8s' : bigint,
  'vault_id' : bigint,
  'collateral_seized' : bigint,
}
export interface VaultsPageResponse {
  'vaults' : Array<CandidVault>,
  'next_start_id' : [] | [bigint],
}
export type XrcAssetClass = { 'Cryptocurrency' : null } |
  { 'FiatCurrency' : null };
export interface XrpClaim {
  'custody_nonce' : bigint,
  'claimant' : Principal,
  'created_at_ns' : bigint,
  'quarantine_reason' : [] | [string],
  'custody_owner' : Principal,
  'drops' : bigint,
  'settlement' : [] | [XrpSettlement],
}
export type XrpClaimResolution = { 'ReleaseForRetry' : null } |
  { 'ConfirmPaid' : null };
export interface XrpPendingDeposit {
  'reserve_base_drops' : bigint,
  'owner' : Principal,
  'custody_address' : string,
  'opened_at_ns' : bigint,
  'cancelled_at_ns' : [] | [bigint],
  'derivation_nonce' : bigint,
}
export interface XrpSettlement {
  'destination' : [] | [string],
  'source_sequence' : [] | [number],
  'destination_tag' : [] | [number],
  'last_ledger_sequence' : number,
  'tx_hash' : string,
}
export interface XrpSpAbsorbPreflight {
  'collateral_price_e8s' : bigint,
  'icusd_burn_e8s' : bigint,
  'vault_id' : bigint,
  'collateral_received_drops' : bigint,
  'expires_at_ns' : bigint,
}
export interface XrpSpAbsorbRequest {
  'vault_id' : bigint,
  'allocations' : Array<XrpSpPayoutAllocation>,
  'icusd_burned_e8s' : bigint,
  'proof' : SpWritedownProof,
}
export interface XrpSpAbsorbResult {
  'collateral_price_e8s' : bigint,
  'liquidated_debt_e8s' : bigint,
  'block_index' : bigint,
  'vault_id' : bigint,
  'payout_claims' : Array<XrpSpPayoutClaim>,
  'collateral_received_drops' : bigint,
  'success' : boolean,
}
export type XrpSpAbsorbStatus = { 'ConsumedWithoutResult' : null } |
  { 'Unseen' : null } |
  { 'Accepted' : XrpSpAbsorbResult } |
  { 'RefundJournaled' : null };
export interface XrpSpPayoutAllocation {
  'claimant' : Principal,
  'destination_tag' : [] | [number],
  'payout_address' : string,
  'drops' : bigint,
}
export interface XrpSpPayoutClaim {
  'claim_id' : bigint,
  'claimant' : Principal,
  'destination_tag' : [] | [number],
  'payout_address' : string,
  'drops' : bigint,
}
export interface XrpVaultDepositAddress {
  'custody_address' : string,
  'network' : string,
  'receipt_count' : bigint,
  'opening_ledger_index' : bigint,
  'receipt_limit' : bigint,
}
export interface XrpVaultOpenInfo {
  'reserve_base_drops' : bigint,
  'custody_address' : string,
  'vault_id' : bigint,
}
export type XrplIcusdError = { 'Internal' : string } |
  { 'NotApplicable' : string } |
  { 'TrustLineMissing' : string } |
  { 'Paused' : string } |
  { 'Policy' : string } |
  { 'CoverageUnavailable' : string } |
  { 'Disabled' : string } |
  { 'Ambiguous' : string } |
  { 'NotFound' : null } |
  { 'WrongPhase' : string } |
  { 'Unauthorized' : null } |
  { 'InvalidArgument' : string } |
  { 'NonceConflict' : null } |
  { 'MintingAccount' : string } |
  { 'Unavailable' : string } |
  { 'LimitExceeded' : string } |
  { 'WrongNetwork' : string } |
  { 'AnonymousCaller' : null };
export type XrplNetwork = { 'Mainnet' : null } |
  { 'Testnet' : null };
export interface _SERVICE {
  'ack_vault_operation' : ActorMethod<[VaultOperationIdArg], Result>,
  'acknowledge_three_usd_reserve_v2_client' : ActorMethod<[], Result_1>,
  'add_collateral_token' : ActorMethod<[AddCollateralArg], Result_1>,
  'add_margin_to_vault' : ActorMethod<[VaultArg], Result>,
  'add_margin_to_vault_v2' : ActorMethod<[AddMarginV2Args], Result>,
  'add_margin_with_deposit' : ActorMethod<[bigint], Result>,
  'admin_correct_vault_collateral' : ActorMethod<
    [bigint, bigint, string],
    Result_1
  >,
  'admin_correct_vault_debts' : ActorMethod<
    [Array<VaultDebtCorrection>],
    Result_2
  >,
  'admin_get_reserve_redemption_status' : ActorMethod<[], Result_3>,
  'admin_mint_icusd' : ActorMethod<[bigint, Principal, string], Result>,
  'admin_quarantine_xrp_claim' : ActorMethod<[bigint, string], Result_1>,
  'admin_reconcile_reserve_redemption' : ActorMethod<
    [bigint, [] | [bigint]],
    Result_1
  >,
  'admin_resolve_stuck_claim' : ActorMethod<[bigint, boolean], Result_1>,
  'admin_resolve_xrp_claim' : ActorMethod<
    [bigint, XrpClaimResolution],
    Result_1
  >,
  'admin_sweep_to_treasury' : ActorMethod<[string], Result>,
  'advance_pending_borrow_mint_recovery' : ActorMethod<[bigint], Result_1>,
  'advance_pending_treasury_interest_mint_recovery' : ActorMethod<
    [bigint],
    Result_1
  >,
  'advance_pending_treasury_stable_transfer_recovery' : ActorMethod<
    [bigint],
    Result_1
  >,
  'advance_vault51_nicp_redemption' : ActorMethod<[], Result_4>,
  'backfill_collateral_symbols' : ActorMethod<[], Result_5>,
  'bind_and_retry_missing_borrow_fee_treasury' : ActorMethod<
    [bigint],
    Result_1
  >,
  'borrow_chain_vault_evm' : ActorMethod<
    [VaultIntent, Uint8Array | number[]],
    Result_1
  >,
  'borrow_from_vault' : ActorMethod<[VaultArg], Result_6>,
  'borrow_to_xrpl' : ActorMethod<[BorrowToXrplArg], Result_7>,
  'bot_cancel_liquidation' : ActorMethod<[bigint], Result_1>,
  'bot_claim_liquidation' : ActorMethod<[bigint], Result_8>,
  'bot_confirm_liquidation' : ActorMethod<[bigint], Result_1>,
  'bot_confirm_liquidation_with_proof' : ActorMethod<
    [BotPaymentProof],
    Result_1
  >,
  'bot_confirm_liquidation_with_proofs' : ActorMethod<
    [Array<BotPaymentProof>],
    Result_1
  >,
  'bot_record_collateral_return_proof' : ActorMethod<
    [BotCollateralReturnProofArg],
    Result_1
  >,
  'bot_verify_liquidation_payment_proof' : ActorMethod<
    [BotPaymentProof],
    Result_1
  >,
  'cancel_vault_operation' : ActorMethod<[VaultOperationCancelArg], Result>,
  'cancel_xrp_pending_open' : ActorMethod<[bigint], Result_1>,
  'chain_has_active_settlement_op' : ActorMethod<[number], boolean>,
  'claim_chain_collateral' : ActorMethod<
    [bigint, Principal, bigint, string],
    Result
  >,
  'claim_cksol_cycle_refund' : ActorMethod<[bigint], Result_9>,
  'claim_liquidity_returns' : ActorMethod<[], Result>,
  'clear_chain_bad_debt_circuit' : ActorMethod<[number], Result_1>,
  'clear_cksol_deposit' : ActorMethod<[], Result_10>,
  'clear_invariant_halt' : ActorMethod<[], Result_1>,
  'clear_liquidation_breaker' : ActorMethod<[], Result_1>,
  'clear_reorg_halt' : ActorMethod<[number], Result_1>,
  'clear_stuck_operations' : ActorMethod<[[] | [Principal]], Result>,
  'close_chain_vault' : ActorMethod<[bigint, string], Result_1>,
  'close_chain_vault_evm' : ActorMethod<
    [VaultIntent, Uint8Array | number[]],
    Result_1
  >,
  'close_solana_vault' : ActorMethod<[bigint, string], Result_1>,
  'close_vault' : ActorMethod<[bigint], Result_11>,
  'coingecko_transform' : ActorMethod<[TransformArgs], HttpResponse>,
  'configure_xrpl_icusd' : ActorMethod<[ConfigureXrplIcusdArg], Result_12>,
  'confirm_xrp_deposit' : ActorMethod<[bigint], Result>,
  'confirm_xrp_vault_topup' : ActorMethod<
    [bigint, string, [] | [bigint]],
    Result
  >,
  'cycle_manager_metrics' : ActorMethod<[], Array<CycleManagerMetric>>,
  'cycles_status' : ActorMethod<[], CycleManagerCyclesStatus>,
  'delete_chain' : ActorMethod<[number], Result_1>,
  'disable_chain' : ActorMethod<[number], Result_1>,
  'enable_bot_confirm_proof_requirement' : ActorMethod<[], Result_1>,
  'enable_chain' : ActorMethod<[number], Result_1>,
  'enter_recovery_mode' : ActorMethod<[], Result_1>,
  'execute_legacy_sp_burn_compensation' : ActorMethod<[bigint], Result>,
  'exit_recovery_mode' : ActorMethod<[], Result_1>,
  'freeze_protocol' : ActorMethod<[], Result_1>,
  'get_all_vaults' : ActorMethod<[], Array<CandidVault>>,
  'get_amm1_canister' : ActorMethod<[], [] | [Principal]>,
  'get_amm1_donation_inspection_page' : ActorMethod<
    [bigint, [] | [number]],
    Result_13
  >,
  'get_amm1_pool_id' : ActorMethod<[], [] | [string]>,
  'get_borrowing_fee' : ActorMethod<[], number>,
  'get_bot_allowed_collateral_types' : ActorMethod<[], Array<Principal>>,
  'get_bot_claim_vault_ids' : ActorMethod<[], BigUint64Array | bigint[]>,
  'get_bot_cr_tolerance_bps' : ActorMethod<[], bigint>,
  'get_bot_proof_audit_events' : ActorMethod<[bigint, bigint], Result_14>,
  'get_bot_stats' : ActorMethod<[], BotStatsResponse>,
  'get_chain_bad_debt_circuit_status' : ActorMethod<
    [number],
    ChainBadDebtCircuitStatus
  >,
  'get_chain_debt_config' : ActorMethod<[number], [] | [ChainDebtConfigV1]>,
  'get_chain_interest_treasury_address' : ActorMethod<[number], Result_2>,
  'get_chain_liquidatable_vaults' : ActorMethod<
    [number],
    Array<ChainLiquidatableVault>
  >,
  'get_chain_liquidation_config' : ActorMethod<
    [number],
    [] | [ChainLiquidationConfigV1]
  >,
  'get_chain_public_launch_status' : ActorMethod<
    [number],
    ChainPublicLaunchStatus
  >,
  'get_chain_reserve_address' : ActorMethod<[number], Result_2>,
  'get_chain_reserves' : ActorMethod<[number], Result_15>,
  'get_chain_rpc_endpoint_set_digest' : ActorMethod<[number], Result_16>,
  'get_chain_settlement_address' : ActorMethod<[number], Result_2>,
  'get_chain_vault' : ActorMethod<[bigint], [] | [ChainVaultV1]>,
  'get_chains_ecdsa_key_name' : ActorMethod<[], string>,
  'get_cksol_deposit' : ActorMethod<[Principal], [] | [CkSolRelayAttempt]>,
  'get_cksol_icp_payment' : ActorMethod<[Principal], [] | [CkSolIcpPayment]>,
  'get_cksol_icp_terms' : ActorMethod<[], CkSolIcpTerms>,
  'get_cksol_payment' : ActorMethod<[Principal], [] | [CkSolPayment]>,
  'get_cksol_payment_quote' : ActorMethod<[], CkSolPaymentQuote>,
  'get_cksol_relay_budget' : ActorMethod<[], bigint>,
  'get_ckstable_repay_fee' : ActorMethod<[], number>,
  'get_collateral_config' : ActorMethod<[Principal], [] | [CollateralConfig]>,
  'get_collateral_price_fetch_intervals' : ActorMethod<
    [],
    Array<[Principal, bigint]>
  >,
  'get_collateral_totals' : ActorMethod<[], Array<CollateralTotals>>,
  'get_consumed_writedown_proofs' : ActorMethod<
    [],
    Array<[LegacySpProofLedger, bigint]>
  >,
  'get_deposit_account' : ActorMethod<[[] | [Principal]], Account>,
  'get_dust_liquidation_threshold' : ActorMethod<[], bigint>,
  'get_effective_chain_debt_config' : ActorMethod<
    [number],
    [] | [ChainDebtConfigV1]
  >,
  'get_event_count' : ActorMethod<[], bigint>,
  'get_event_timestamps' : ActorMethod<
    [bigint, bigint],
    BigUint64Array | bigint[]
  >,
  'get_events' : ActorMethod<[GetEventsArg], Array<Event>>,
  'get_events_by_principal' : ActorMethod<[Principal], Array<[bigint, Event]>>,
  'get_events_by_principal_paged' : ActorMethod<
    [Principal, bigint, bigint],
    EventsByPrincipalPagedResponse
  >,
  'get_events_filtered' : ActorMethod<
    [GetEventsArg],
    GetEventsFilteredResponse
  >,
  'get_events_forward_filtered' : ActorMethod<
    [bigint, bigint, [] | [Array<EventTypeFilter>]],
    ForwardFilteredEventsResponse
  >,
  'get_evm_rpc_principal' : ActorMethod<[], EvmRpcPrincipalInfo>,
  'get_expected_evm_nonce' : ActorMethod<[number, string], Result>,
  'get_fees' : ActorMethod<[bigint], Fees>,
  'get_fees_for_collateral' : ActorMethod<[Principal, bigint], Fees>,
  'get_global_icusd_mint_cap' : ActorMethod<[], bigint>,
  'get_global_icusd_supply' : ActorMethod<[], bigint>,
  'get_icp_usd_price_e8s' : ActorMethod<[], ProtocolStatusLite>,
  'get_icpswap_routing_enabled' : ActorMethod<[], boolean>,
  'get_interest_pool_share' : ActorMethod<[], number>,
  'get_interest_split' : ActorMethod<[], Array<InterestSplitArg>>,
  'get_last_observed_block' : ActorMethod<[number], bigint>,
  'get_liquidatable_vaults' : ActorMethod<[], Array<CandidVault>>,
  'get_liquidatable_vaults_page' : ActorMethod<
    [bigint, bigint],
    VaultsPageResponse
  >,
  'get_liquidation_bonus' : ActorMethod<[], number>,
  'get_liquidation_frozen' : ActorMethod<[], boolean>,
  'get_liquidation_ordering_tolerance_bps' : ActorMethod<[], bigint>,
  'get_liquidation_protocol_share' : ActorMethod<[], number>,
  'get_liquidity_status' : ActorMethod<[Principal], LiquidityStatus>,
  'get_manual_collateral_price' : ActorMethod<
    [number, string],
    [] | [ManualPriceInfo]
  >,
  'get_min_icusd_amount' : ActorMethod<[], bigint>,
  'get_my_liquidity_withdrawal_status' : ActorMethod<
    [],
    [] | [LiquidityWithdrawStatus]
  >,
  'get_my_pending_borrow_fee_mints' : ActorMethod<
    [[] | [bigint], number],
    Result_17
  >,
  'get_my_pending_borrow_mints' : ActorMethod<[], Array<BorrowMintStatus>>,
  'get_my_pending_icusd_refunds' : ActorMethod<
    [],
    Array<PendingIcusdRefundView>
  >,
  'get_my_three_usd_repayment' : ActorMethod<
    [],
    [] | [ThreeUsdRepaymentReceipt]
  >,
  'get_my_xrp_claims' : ActorMethod<[], Array<[bigint, XrpClaim]>>,
  'get_my_xrp_open_permit' : ActorMethod<[], boolean>,
  'get_my_xrp_pending_deposits' : ActorMethod<
    [],
    Array<[bigint, XrpPendingDeposit]>
  >,
  'get_my_xrpl_operations' : ActorMethod<
    [[] | [bigint], number],
    OperationPage
  >,
  'get_nicp_redemption_claim' : ActorMethod<[], [] | [NicpRedemptionClaim]>,
  'get_pending_3usd_refunds' : ActorMethod<
    [],
    Array<LegacyPendingThreeUsdRefund>
  >,
  'get_pending_amm1_donations_count' : ActorMethod<[], bigint>,
  'get_pending_borrow_fee_mint_recovery_page' : ActorMethod<
    [[] | [bigint], number],
    Result_17
  >,
  'get_pending_chain_burn_aging' : ActorMethod<
    [],
    Array<PendingChainBurnAging>
  >,
  'get_pending_payouts' : ActorMethod<
    [[] | [bigint], [] | [number]],
    PendingPayoutPage
  >,
  'get_pending_stability_pool_interest_notification_count' : ActorMethod<
    [],
    bigint
  >,
  'get_pending_stability_pool_interest_notifications' : ActorMethod<
    [[] | [bigint], bigint],
    Result_18
  >,
  'get_pending_treasury_interest_mint_recovery_page' : ActorMethod<
    [[] | [bigint], number],
    Result_19
  >,
  'get_pending_treasury_stable_transfer_recovery_page' : ActorMethod<
    [[] | [TreasuryStableTransferSource], number],
    Result_20
  >,
  'get_price_pusher_allowed' : ActorMethod<[], Array<[number, string]>>,
  'get_price_pusher_principal' : ActorMethod<[], [] | [Principal]>,
  'get_protocol_3usd_reserves' : ActorMethod<[], bigint>,
  'get_protocol_config' : ActorMethod<[], ProtocolConfig>,
  'get_protocol_snapshots' : ActorMethod<
    [GetSnapshotsArg],
    Array<ProtocolSnapshot>
  >,
  'get_protocol_status' : ActorMethod<[], ProtocolStatus>,
  'get_recovery_cr_multiplier' : ActorMethod<[], number>,
  'get_recovery_target_cr' : ActorMethod<[], number>,
  'get_redemption_fee_ceiling' : ActorMethod<[], number>,
  'get_redemption_fee_floor' : ActorMethod<[], number>,
  'get_redemption_preview' : ActorMethod<[bigint], RedemptionPreview>,
  'get_redemption_queue' : ActorMethod<[], RedemptionQueue>,
  'get_redemption_quote' : ActorMethod<[bigint], Result_21>,
  'get_redemption_rate' : ActorMethod<[], number>,
  'get_redemption_tier' : ActorMethod<[Principal], Result_22>,
  'get_reserve_balances' : ActorMethod<[], Array<ReserveBalance>>,
  'get_reserve_redemption_fee' : ActorMethod<[], number>,
  'get_reserve_redemption_status' : ActorMethod<
    [],
    [] | [ReserveRedemptionStatus]
  >,
  'get_reserve_redemptions_enabled' : ActorMethod<[], boolean>,
  'get_rmr_ceiling' : ActorMethod<[], number>,
  'get_rmr_ceiling_cr' : ActorMethod<[], number>,
  'get_rmr_floor' : ActorMethod<[], number>,
  'get_rmr_floor_cr' : ActorMethod<[], number>,
  'get_settlement_proof_ids' : ActorMethod<[[] | [number]], SettlementProofIds>,
  'get_snapshot_count' : ActorMethod<[], bigint>,
  'get_sp_writedown_disabled' : ActorMethod<[], boolean>,
  'get_stability_pool_config' : ActorMethod<[], StabilityPoolConfig>,
  'get_stability_pool_liquidate_with_reserves_v2_payout_candidate' : ActorMethod<
    [bigint, bigint],
    [] | [ThreeUsdReserveCollateralPayout]
  >,
  'get_stability_pool_liquidate_with_reserves_v2_payout_operation_id' : ActorMethod<
    [bigint, bigint],
    [] | [bigint]
  >,
  'get_stability_pool_liquidate_with_reserves_v2_status' : ActorMethod<
    [bigint, bigint],
    ThreeUsdReserveIngressV2StatusView
  >,
  'get_stability_pool_liquidation_candidate' : ActorMethod<
    [bigint],
    [] | [LiquidatableVaultInfo]
  >,
  'get_stability_pool_principal' : ActorMethod<[], [] | [Principal]>,
  'get_stable_token_enabled' : ActorMethod<[StableTokenType], boolean>,
  'get_supply_audit' : ActorMethod<[], SupplyAudit>,
  'get_supported_collateral_types' : ActorMethod<
    [],
    Array<[Principal, CollateralStatus]>
  >,
  'get_three_pool_canister' : ActorMethod<[], [] | [Principal]>,
  'get_three_usd_repayment_quote' : ActorMethod<[bigint, bigint], Result_23>,
  'get_three_usd_reserve_ingress_enabled' : ActorMethod<[], boolean>,
  'get_three_usd_reserve_inventory_page' : ActorMethod<
    [[] | [ThreeUsdReserveInventoryCursor], number],
    Result_24
  >,
  'get_treasury_principal' : ActorMethod<[], [] | [Principal]>,
  'get_treasury_stats' : ActorMethod<[], TreasuryStats>,
  'get_unsupported_icrc_receipts' : ActorMethod<[], Result_25>,
  'get_vault215_sp_liquidation_diagnostic' : ActorMethod<
    [],
    Vault215Diagnostic_Result_26
  >,
  'get_vault_count' : ActorMethod<[], bigint>,
  'get_vault_history' : ActorMethod<[bigint], Array<[bigint, Event]>>,
  'get_vault_history_paged' : ActorMethod<
    [bigint, bigint, bigint],
    GetEventsFilteredResponse
  >,
  'get_vault_interest_rate' : ActorMethod<[bigint], Result_26>,
  'get_vault_operation_status' : ActorMethod<[], Result_27>,
  'get_vaults' : ActorMethod<[[] | [Principal]], Array<CandidVault>>,
  'get_vaults_page' : ActorMethod<[bigint, bigint], VaultsPageResponse>,
  'get_xrp_claims' : ActorMethod<[], Array<[bigint, XrpClaim]>>,
  'get_xrp_open_permits' : ActorMethod<[], Result_28>,
  'get_xrp_pending_deposits' : ActorMethod<
    [],
    Array<[bigint, XrpPendingDeposit]>
  >,
  'get_xrp_quarantined_claims' : ActorMethod<[], Array<[bigint, XrpClaim]>>,
  'get_xrp_schnorr_key_name' : ActorMethod<[], string>,
  'get_xrp_vault_deposit_address' : ActorMethod<
    [bigint, [] | [bigint]],
    Result_29
  >,
  'get_xrpl_icusd_config' : ActorMethod<[], PublicXrplIcusdConfig>,
  'get_xrpl_icusd_coverage' : ActorMethod<[], Result_30>,
  'get_xrpl_overflow_evidence' : ActorMethod<[], Result_31>,
  'get_xrpl_quarantined_receipts' : ActorMethod<[], Result_31>,
  'grant_xrp_open_permit' : ActorMethod<[Principal], Result_32>,
  'harvest_chain_interest' : ActorMethod<[number], Result>,
  'http_request' : ActorMethod<[HttpRequest], HttpResponse_1>,
  'icrc10_supported_standards' : ActorMethod<[], Array<StandardRecord>>,
  'icrc21_canister_call_consent_message' : ActorMethod<
    [ConsentMessageRequest],
    Result_33
  >,
  'icrc28_trusted_origins' : ActorMethod<[], Icrc28TrustedOriginsResponse>,
  'issue_xrpl_from_canonical' : ActorMethod<[IssueFromCanonicalArg], Result_7>,
  'liquidate_chain_vault' : ActorMethod<[bigint], Result>,
  'liquidate_vault' : ActorMethod<[bigint], Result_6>,
  'liquidate_vault_partial' : ActorMethod<[VaultArg], Result_6>,
  'liquidate_vault_partial_with_stable' : ActorMethod<
    [VaultArgWithToken],
    Result_6
  >,
  'list_chain_vaults' : ActorMethod<[number], Array<ChainVaultV1>>,
  'list_chain_vaults_page' : ActorMethod<
    [number, [] | [bigint], number],
    ChainVaultPage
  >,
  'observe_xrpl_repayment' : ActorMethod<[ObserveRepaymentArg], Result_7>,
  'open_chain_vault' : ActorMethod<[number, bigint, bigint, string], Result>,
  'open_chain_vault_evm' : ActorMethod<
    [VaultIntent, Uint8Array | number[]],
    Result
  >,
  'open_solana_vault' : ActorMethod<[bigint, bigint, string], Result_34>,
  'open_vault' : ActorMethod<[bigint, [] | [Principal]], Result_35>,
  'open_vault_and_borrow' : ActorMethod<
    [bigint, bigint, [] | [Principal]],
    Result_35
  >,
  'open_vault_and_borrow_v2' : ActorMethod<
    [OpenVaultAndBorrowV2Args],
    Result_35
  >,
  'open_vault_v2' : ActorMethod<[OpenVaultV2Args], Result_35>,
  'open_vault_with_deposit' : ActorMethod<
    [bigint, [] | [Principal]],
    Result_35
  >,
  'open_xrp_vault' : ActorMethod<[], Result_36>,
  'operator_recover_pending_payout' : ActorMethod<[bigint], Result_37>,
  'partial_liquidate_vault' : ActorMethod<[VaultArg], Result_6>,
  'partial_repay_to_vault' : ActorMethod<[VaultArg], Result>,
  'prepare_legacy_sp_burn_compensation' : ActorMethod<[bigint], Result_38>,
  'prepare_redemption_offer' : ActorMethod<[bigint], Result_39>,
  'prepare_vault51_nicp_redemption' : ActorMethod<
    [PrepareNicpRedemption],
    Result_4
  >,
  'prepare_xrpl_repayment' : ActorMethod<[PrepareRepaymentArg], Result_40>,
  'provide_liquidity' : ActorMethod<[bigint], Result>,
  'rearm_unsent_legacy_three_usd_refund' : ActorMethod<[bigint], Result_1>,
  'rearm_unsent_v2_default_account_refund' : ActorMethod<[bigint], Result_1>,
  'reconcile_amm1_donation_mint_candidate_block' : ActorMethod<
    [bigint, bigint],
    Result_1
  >,
  'reconcile_chain_supply' : ActorMethod<[number], Result_41>,
  'reconcile_cksol_icp_funding_from_block' : ActorMethod<
    [bigint, bigint],
    Result_42
  >,
  'reconcile_held_sp_interest_receipt' : ActorMethod<
    [PendingStabilityPoolInterestNotification, Uint8Array | number[]],
    Result_32
  >,
  'reconcile_legacy_three_usd_refund_candidate_block' : ActorMethod<
    [bigint, bigint],
    Result_1
  >,
  'reconcile_liquidity_withdrawal_from_block' : ActorMethod<
    [bigint, bigint],
    Result
  >,
  'reconcile_pending_borrow_fee_mint_from_block' : ActorMethod<
    [bigint, bigint],
    Result_1
  >,
  'reconcile_pending_borrow_mint_from_block' : ActorMethod<
    [bigint, bigint],
    Result_6
  >,
  'reconcile_pending_treasury_interest_mint_from_block' : ActorMethod<
    [bigint, bigint],
    Result_1
  >,
  'reconcile_reserve_redemption' : ActorMethod<[[] | [bigint]], Result_1>,
  'reconcile_three_usd_repayment' : ActorMethod<[bigint, bigint], Result_43>,
  'reconcile_three_usd_reserve_ingress_candidate_block' : ActorMethod<
    [bigint, bigint, bigint],
    Result_1
  >,
  'reconcile_three_usd_reserve_v1_cutover' : ActorMethod<
    [Uint8Array | number[]],
    Result_1
  >,
  'reconcile_v2_default_account_three_usd_refund_candidate_block' : ActorMethod<
    [bigint, bigint],
    Result_1
  >,
  'reconcile_vault51_collateral_adoption' : ActorMethod<[bigint], Result_4>,
  'reconcile_vault51_icp_payout' : ActorMethod<[bigint], Result_4>,
  'reconcile_vault_collateral_pull_from_block' : ActorMethod<
    [VaultOperationIdArg, bigint],
    Result_1
  >,
  'reconcile_xrpl_borrow_mint' : ActorMethod<[bigint, bigint], Result_7>,
  'reconcile_xrpl_overflow_receipt' : ActorMethod<[string], Result_44>,
  'reconcile_xrpl_quarantined_receipt' : ActorMethod<[string], Result_44>,
  'recover_cksol_deposit_id' : ActorMethod<[Principal, bigint], Result_10>,
  'recover_pending_payout' : ActorMethod<[bigint], Result_32>,
  'recover_pending_transfer' : ActorMethod<[bigint], Result_32>,
  'recover_stuck_chain_vault' : ActorMethod<[number, bigint], Result_1>,
  'redeem_collateral' : ActorMethod<[Principal, bigint], Result_6>,
  'redeem_icp' : ActorMethod<[bigint], Result_6>,
  'redeem_quoted' : ActorMethod<[RedeemQuotedRequest], Result_45>,
  'redeem_reserves' : ActorMethod<[bigint, [] | [Principal]], Result_46>,
  'refresh_chain_hot_wallet_balance' : ActorMethod<[number], Result_47>,
  'refresh_vault51_redemption_claim' : ActorMethod<[], Result_4>,
  'refund_stability_pool_burn' : ActorMethod<
    [bigint, bigint, SpWritedownProof],
    Result_48
  >,
  'register_chain' : ActorMethod<[RegisterChainArg], Result_1>,
  'register_ckdoge_collateral' : ActorMethod<[], Result_1>,
  'register_cksol_collateral' : ActorMethod<[], Result_1>,
  'register_xrp_collateral' : ActorMethod<[], Result_1>,
  'repay_and_close_vault' : ActorMethod<[VaultArg], Result_49>,
  'repay_to_vault' : ActorMethod<[VaultArg], Result>,
  'repay_to_vault_with_stable' : ActorMethod<[VaultArgWithToken], Result>,
  'repay_to_vault_with_three_usd' : ActorMethod<
    [ThreeUsdRepaymentArg],
    Result_43
  >,
  'reset_bot_budget' : ActorMethod<[bigint], Result_1>,
  'resolve_pending_treasury_stable_transfer' : ActorMethod<[bigint], Result_1>,
  'resolve_stuck_settlement_op' : ActorMethod<[number, bigint], Result_1>,
  'resolve_xrpl_claim' : ActorMethod<[ResolveClaimArg], Result_7>,
  'resume_cksol_icp_payment' : ActorMethod<[bigint], Result_42>,
  'resume_xrpl_operation' : ActorMethod<[bigint], Result_7>,
  'retire_stability_pool_liquidate_with_reserves_v2' : ActorMethod<
    [bigint, bigint, bigint, bigint, Principal],
    Result_50
  >,
  'retry_pending_borrow_fee_mint' : ActorMethod<[bigint], Result_1>,
  'retry_xrpl_fee_mint' : ActorMethod<[bigint], Result_7>,
  'revoke_xrp_open_permit' : ActorMethod<[Principal], Result_32>,
  'run_xrpl_issuer_setup_step' : ActorMethod<[], Result_51>,
  'set_amm1_canister' : ActorMethod<[Principal], Result_1>,
  'set_amm1_pool_id' : ActorMethod<[string], Result_1>,
  'set_borrowing_fee' : ActorMethod<[number], Result_1>,
  'set_borrowing_fee_curve' : ActorMethod<[[] | [string]], Result_1>,
  'set_bot_allowed_collateral_types' : ActorMethod<
    [Array<Principal>],
    Result_1
  >,
  'set_bot_cr_tolerance_bps' : ActorMethod<[bigint], Result_1>,
  'set_breaker_window_debt_ceiling_e8s' : ActorMethod<[bigint], Result_1>,
  'set_breaker_window_ns' : ActorMethod<[bigint], Result_1>,
  'set_burn_watch_poll_enabled' : ActorMethod<[number, boolean], Result_1>,
  'set_chain_bad_debt_circuit_threshold' : ActorMethod<
    [number, [] | [bigint]],
    Result_1
  >,
  'set_chain_config' : ActorMethod<[number, UpdateChainConfigArg], Result_1>,
  'set_chain_contract' : ActorMethod<[number, string], Result_1>,
  'set_chain_debt_config' : ActorMethod<[number, ChainDebtConfigV1], Result_1>,
  'set_chain_interest_min_realize_e8s' : ActorMethod<[bigint], Result_1>,
  'set_chain_interest_tick_interval_secs' : ActorMethod<[bigint], Result_1>,
  'set_chain_liquidation_config' : ActorMethod<
    [number, ChainLiquidationConfigV1],
    Result_1
  >,
  'set_chains_ecdsa_key_name' : ActorMethod<[string], Result_1>,
  'set_check_vaults_alert_band_bps' : ActorMethod<[bigint], Result_1>,
  'set_check_vaults_full_sweep_every_n_ticks' : ActorMethod<[bigint], Result_1>,
  'set_cksol_icp_reserve' : ActorMethod<[bigint], Result_10>,
  'set_cksol_relay_budget' : ActorMethod<[bigint], Result_10>,
  'set_ckstable_repay_fee' : ActorMethod<[number], Result_1>,
  'set_collateral_borrow_threshold' : ActorMethod<
    [Principal, number],
    Result_1
  >,
  'set_collateral_borrowing_fee' : ActorMethod<[Principal, number], Result_1>,
  'set_collateral_debt_ceiling' : ActorMethod<[Principal, bigint], Result_1>,
  'set_collateral_display_color' : ActorMethod<
    [Principal, [] | [string]],
    Result_1
  >,
  'set_collateral_ledger_fee' : ActorMethod<[Principal, bigint], Result_1>,
  'set_collateral_liquidation_bonus' : ActorMethod<
    [Principal, number],
    Result_1
  >,
  'set_collateral_liquidation_ratio' : ActorMethod<
    [Principal, number],
    Result_1
  >,
  'set_collateral_min_deposit' : ActorMethod<[Principal, bigint], Result_1>,
  'set_collateral_min_vault_debt' : ActorMethod<[Principal, bigint], Result_1>,
  'set_collateral_min_xrc_sources' : ActorMethod<
    [Principal, [] | [number]],
    Result_1
  >,
  'set_collateral_price_fetch_interval_secs' : ActorMethod<
    [Principal, bigint],
    Result_1
  >,
  'set_collateral_redemption_fee_ceiling' : ActorMethod<
    [Principal, number],
    Result_1
  >,
  'set_collateral_redemption_fee_floor' : ActorMethod<
    [Principal, number],
    Result_1
  >,
  'set_collateral_status' : ActorMethod<
    [Principal, CollateralStatus],
    Result_1
  >,
  'set_deficit_readonly_threshold_e8s' : ActorMethod<[bigint], Result_1>,
  'set_deficit_repayment_fraction' : ActorMethod<[number], Result_1>,
  'set_dust_liquidation_threshold' : ActorMethod<[bigint], Result_1>,
  'set_evm_rpc_principal' : ActorMethod<[Principal], Result_1>,
  'set_global_icusd_mint_cap' : ActorMethod<[bigint], Result_1>,
  'set_healthy_cr' : ActorMethod<[Principal, [] | [number]], Result_1>,
  'set_icpswap_routing_enabled' : ActorMethod<[boolean], Result_1>,
  'set_interest_flush_threshold' : ActorMethod<[bigint], Result_1>,
  'set_interest_pool_share' : ActorMethod<[number], Result_1>,
  'set_interest_rate' : ActorMethod<[Principal, number], Result_1>,
  'set_interest_split' : ActorMethod<[Array<InterestSplitArg>], Result_1>,
  'set_interest_treasury_tick_interval_secs' : ActorMethod<[bigint], Result_1>,
  'set_last_observed_block' : ActorMethod<[number, bigint], Result_1>,
  'set_liquidation_bonus' : ActorMethod<[number], Result_1>,
  'set_liquidation_bot_config' : ActorMethod<[Principal, bigint], Result_1>,
  'set_liquidation_frozen' : ActorMethod<[boolean], Result_1>,
  'set_liquidation_ordering_tolerance' : ActorMethod<[bigint], Result_1>,
  'set_liquidation_protocol_share' : ActorMethod<[number], Result_1>,
  'set_lst_haircut' : ActorMethod<[Principal, number], Result_1>,
  'set_manual_collateral_price' : ActorMethod<
    [number, string, bigint],
    Result_1
  >,
  'set_min_icusd_amount' : ActorMethod<[bigint], Result_1>,
  'set_min_xrc_sources_used' : ActorMethod<[number], Result_1>,
  'set_observer_tick_interval_secs' : ActorMethod<[bigint], Result_1>,
  'set_price_pusher_principal' : ActorMethod<
    [[] | [Principal], Array<[number, string]>],
    Result_1
  >,
  'set_rate_curve_markers' : ActorMethod<
    [[] | [Principal], Array<[number, number]>],
    Result_1
  >,
  'set_recovery_cr_multiplier' : ActorMethod<[number], Result_1>,
  'set_recovery_parameters' : ActorMethod<
    [Principal, [] | [number], [] | [number]],
    Result_1
  >,
  'set_recovery_rate_curve' : ActorMethod<[Array<[string, number]>], Result_1>,
  'set_recovery_target_cr' : ActorMethod<[number], Result_1>,
  'set_redemption_fee_ceiling' : ActorMethod<[number], Result_1>,
  'set_redemption_fee_floor' : ActorMethod<[number], Result_1>,
  'set_redemption_tier' : ActorMethod<[Principal, number], Result_1>,
  'set_reserve_redemption_fee' : ActorMethod<[number], Result_1>,
  'set_reserve_redemptions_enabled' : ActorMethod<[boolean], Result_1>,
  'set_rmr_ceiling' : ActorMethod<[number], Result_1>,
  'set_rmr_ceiling_cr' : ActorMethod<[number], Result_1>,
  'set_rmr_floor' : ActorMethod<[number], Result_1>,
  'set_rmr_floor_cr' : ActorMethod<[number], Result_1>,
  'set_settlement_tick_interval_secs' : ActorMethod<[bigint], Result_1>,
  'set_sol_rpc_principal' : ActorMethod<[Principal], Result_1>,
  'set_solana_workers_enabled' : ActorMethod<[boolean], Result_1>,
  'set_sp_writedown_disabled' : ActorMethod<[boolean], Result_1>,
  'set_stability_pool_principal' : ActorMethod<[Principal], Result_1>,
  'set_stable_ledger_principal' : ActorMethod<
    [StableTokenType, Principal],
    Result_1
  >,
  'set_stable_token_enabled' : ActorMethod<
    [StableTokenType, boolean],
    Result_1
  >,
  'set_three_pool_canister' : ActorMethod<[Principal], Result_1>,
  'set_three_usd_reserve_ingress_enabled' : ActorMethod<[boolean], Result_1>,
  'set_treasury_principal' : ActorMethod<[Principal], Result_1>,
  'set_vault_check_tick_interval_secs' : ActorMethod<[bigint], Result_1>,
  'set_xrc_fetch_interval_secs' : ActorMethod<[bigint], Result_1>,
  'set_xrp_schnorr_key_name' : ActorMethod<[string], Result_1>,
  'set_xrpl_icusd_pauses' : ActorMethod<[SetPausesArg], Result_12>,
  'settle_pending_chain_burn' : ActorMethod<[number, bigint, string], Result_1>,
  'settle_pending_chain_burn_with_proof' : ActorMethod<
    [number, BurnSettlementProofArg],
    Result_1
  >,
  'settle_reserve_burn' : ActorMethod<[number, bigint, string], Result_1>,
  'settle_reserve_burn_with_proof' : ActorMethod<
    [number, ReserveSettlementProofArg],
    Result_1
  >,
  'settle_xrp_claim' : ActorMethod<[bigint, string], Result_2>,
  'settle_xrp_claim_with_tag' : ActorMethod<[bigint, string, number], Result_2>,
  'solana_bootstrap_nonce' : ActorMethod<[[] | [string]], Result_1>,
  'solana_get_balance' : ActorMethod<[string], Result>,
  'solana_get_mint_supply' : ActorMethod<[], Result>,
  'solana_settlement_address' : ActorMethod<[], Result_2>,
  'solana_sign_test_transfer' : ActorMethod<[string, bigint], Result_52>,
  'stability_pool_cancel_liquidation' : ActorMethod<
    [Uint8Array | number[]],
    Result_53
  >,
  'stability_pool_cancel_liquidation_bound' : ActorMethod<
    [SpLiquidationRequest, Principal],
    Result_53
  >,
  'stability_pool_execute_liquidation' : ActorMethod<
    [Uint8Array | number[]],
    Result_53
  >,
  'stability_pool_liquidate' : ActorMethod<[bigint, bigint], Result_54>,
  'stability_pool_liquidate_chain_vault' : ActorMethod<
    [bigint, bigint, SpWritedownProof],
    Result_55
  >,
  'stability_pool_liquidate_debt_burned' : ActorMethod<
    [bigint, bigint, SpWritedownProof],
    Result_54
  >,
  'stability_pool_liquidate_with_reserves' : ActorMethod<
    [bigint, bigint, bigint, Principal],
    Result_54
  >,
  'stability_pool_liquidate_with_reserves_v2' : ActorMethod<
    [bigint, bigint, bigint, bigint, Principal],
    Result_54
  >,
  'stability_pool_liquidate_xrp_vault' : ActorMethod<
    [XrpSpAbsorbRequest],
    Result_56
  >,
  'stability_pool_liquidation_status' : ActorMethod<
    [Uint8Array | number[]],
    Result_53
  >,
  'stability_pool_preflight_chain_absorb' : ActorMethod<
    [bigint, bigint],
    Result_1
  >,
  'stability_pool_preflight_xrp_absorb' : ActorMethod<
    [bigint, bigint],
    Result_57
  >,
  'stability_pool_prepare_liquidation' : ActorMethod<
    [SpLiquidationRequest],
    Result_53
  >,
  'stability_pool_reconcile_liquidation_payment' : ActorMethod<
    [Uint8Array | number[], bigint],
    Result_53
  >,
  'stability_pool_reconcile_liquidation_payout' : ActorMethod<
    [Uint8Array | number[], bigint],
    Result_53
  >,
  'stability_pool_reconcile_liquidation_protocol_fee' : ActorMethod<
    [Uint8Array | number[], bigint],
    Result_53
  >,
  'stability_pool_release_xrp_absorb_preflight' : ActorMethod<
    [bigint, bigint],
    Result_32
  >,
  'stability_pool_settle_xrp_claim' : ActorMethod<
    [bigint, Principal, string, [] | [number]],
    Result_2
  >,
  'stability_pool_xrp_absorb_status' : ActorMethod<
    [XrpSpAbsorbRequest],
    Result_58
  >,
  'stability_pool_xrp_claim_outstanding' : ActorMethod<
    [bigint, Principal],
    Result_32
  >,
  'start_cksol_deposit' : ActorMethod<[], Result_59>,
  'start_cksol_deposit_paid' : ActorMethod<[bigint, bigint], Result_9>,
  'start_cksol_deposit_with_icp' : ActorMethod<
    [bigint, bigint, bigint, bigint, bigint],
    Result_42
  >,
  'submit_burn_proof' : ActorMethod<[number, string], Result_60>,
  'sweep_xrp_pending_open' : ActorMethod<[bigint], Result_1>,
  'unfreeze_protocol' : ActorMethod<[], Result_1>,
  'update_collateral_config' : ActorMethod<
    [Principal, CollateralConfig],
    Result_1
  >,
  'verify_xrpl_icusd_minting_account' : ActorMethod<[], Result_61>,
  'withdraw_and_close_vault' : ActorMethod<[bigint], Result_11>,
  'withdraw_chain_collateral' : ActorMethod<[bigint, bigint, string], Result_1>,
  'withdraw_chain_collateral_evm' : ActorMethod<
    [VaultIntent, Uint8Array | number[]],
    Result_1
  >,
  'withdraw_collateral' : ActorMethod<[bigint], Result>,
  'withdraw_liquidity' : ActorMethod<[bigint], Result>,
  'withdraw_liquidity_with_id' : ActorMethod<[bigint, bigint], Result>,
  'withdraw_partial_collateral' : ActorMethod<[VaultArg], Result>,
  'withdraw_solana_collateral' : ActorMethod<
    [bigint, bigint, string],
    Result_1
  >,
  'withdraw_vault51_settled_icp' : ActorMethod<[], Result_4>,
  'xrp_balance' : ActorMethod<[string], Result>,
  'xrp_custody_address' : ActorMethod<[Principal, bigint], Result_2>,
  'xrp_settlement_address' : ActorMethod<[], Result_2>,
  'xrp_transform_account' : ActorMethod<[TransformArgs], HttpResponse>,
  'xrp_transform_account_tx' : ActorMethod<[TransformArgs], HttpResponse>,
  'xrp_transform_deposit_receipt' : ActorMethod<[TransformArgs], HttpResponse>,
  'xrp_transform_fee' : ActorMethod<[TransformArgs], HttpResponse>,
  'xrp_transform_issued_tx' : ActorMethod<[TransformArgs], HttpResponse>,
  'xrp_transform_issuer_account' : ActorMethod<[TransformArgs], HttpResponse>,
  'xrp_transform_issuer_objects' : ActorMethod<[TransformArgs], HttpResponse>,
  'xrp_transform_lines' : ActorMethod<[TransformArgs], HttpResponse>,
  'xrp_transform_server' : ActorMethod<[TransformArgs], HttpResponse>,
  'xrp_transform_server_info' : ActorMethod<[TransformArgs], HttpResponse>,
  'xrp_transform_submit' : ActorMethod<[TransformArgs], HttpResponse>,
  'xrp_transform_tx' : ActorMethod<[TransformArgs], HttpResponse>,
}
export declare const idlFactory: IDL.InterfaceFactory;
export declare const init: (args: { IDL: typeof IDL }) => IDL.Type[];
