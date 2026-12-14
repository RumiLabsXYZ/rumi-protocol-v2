import type { Principal } from '@dfinity/principal';
import type { ActorMethod } from '@dfinity/agent';
import type { IDL } from '@dfinity/candid';

export type BotAdminAction = { 'VaultsNotified' : { 'count' : bigint } } |
  { 'ConfigUpdated' : null };
export interface BotAdminEvent {
  'action' : BotAdminAction,
  'timestamp' : bigint,
  'caller' : string,
}
export interface BotClaimJournal {
  'status' : BotClaimJournalStatus,
  'collateral_price_e8s' : bigint,
  'payment_memo' : Uint8Array | number[],
  'collateral_outbound_fee_e8s' : [] | [bigint],
  'collateral_return' : [] | [BotReturnTransferJournal],
  'collateral_amount_e8s' : bigint,
  'claim_generation' : bigint,
  'vault_id' : bigint,
  'collateral_received_amount_e8s' : [] | [bigint],
  'collateral_return_memo' : Uint8Array | number[],
  'debt_covered_e8s' : bigint,
  'swap_intents' : Array<BotSwapIntent>,
  'failed_return_attempts' : Array<BotReturnTransferJournal>,
}
export type BotClaimJournalStatus = { 'ReturnPending' : null } |
  { 'PaymentShortfall' : null } |
  { 'SwapMayHaveStarted' : null } |
  { 'ReturnFeeQueryPending' : null } |
  { 'ReturnFeeRefreshExhausted' : null };
export interface BotConfig {
  'ckusdt_ledger' : [] | [Principal],
  'icp_fee_e8s' : [] | [bigint],
  'admin' : Principal,
  'backend_principal' : Principal,
  'icpswap_zero_for_one' : [] | [boolean],
  'ckusdc_ledger' : Principal,
  'kong_swap_principal' : [] | [Principal],
  'icp_ledger' : Principal,
  'treasury_principal' : Principal,
  'icpswap_pool' : Principal,
  'icusd_ledger' : [] | [Principal],
  'max_slippage_bps' : number,
  'ckusdc_fee_e6' : [] | [bigint],
  'three_pool_principal' : [] | [Principal],
}
export interface BotInitArgs { 'config' : BotConfig }
export interface BotPaymentJournal {
  'status' : BotPaymentStatus,
  'shortfall_receipt_observed' : boolean,
  'collateral_price_e8s' : bigint,
  'backend_principal' : Principal,
  'receipt' : [] | [TransferReceipt],
  'fee_e6' : bigint,
  'shortfall_topup' : [] | [BotPaymentTopUpJournal],
  'ckusdc_received_e6' : bigint,
  'memo' : Uint8Array | number[],
  'swap_input_fee_e8s' : bigint,
  'collateral_amount_e8s' : bigint,
  'claim_generation' : bigint,
  'vault_id' : bigint,
  'gross_amount_e6' : bigint,
  'collateral_received_amount_e8s' : [] | [bigint],
  'held_surplus_e6' : bigint,
  'ledger_principal' : Principal,
  'amount_e6' : bigint,
  'created_at_time' : bigint,
  'debt_covered_e8s' : bigint,
  'record_id' : [] | [bigint],
  'icp_swapped_e8s' : bigint,
}
export type BotPaymentStatus = { 'ReceiptObserved' : null } |
  { 'NoEffect' : null } |
  { 'Confirmed' : null } |
  { 'Ambiguous' : null } |
  { 'Prepared' : null };
export interface BotPaymentTopUpJournal {
  'status' : BotPaymentStatus,
  'backend_principal' : Principal,
  'receipt' : [] | [TransferReceipt],
  'fee_e6' : bigint,
  'memo' : Uint8Array | number[],
  'funding_allocation_e6' : bigint,
  'ledger_principal' : Principal,
  'amount_e6' : bigint,
  'created_at_time' : bigint,
}
export interface BotRecoveryConfigView {
  'icp_fee_e8s' : [] | [bigint],
  'backend_principal' : Principal,
  'ckusdc_ledger' : Principal,
  'icp_ledger' : Principal,
  'treasury_principal' : Principal,
  'ckusdc_fee_e6' : [] | [bigint],
}
export interface BotReturnTransferJournal {
  'status' : BotReturnTransferStatus,
  'backend_principal' : Principal,
  'receipt' : [] | [TransferReceipt],
  'memo' : Uint8Array | number[],
  'fee_e8s' : bigint,
  'amount_e8s' : bigint,
  'transfer_fee_e8s' : [] | [bigint],
  'ledger_principal' : Principal,
  'created_at_time' : bigint,
}
export type BotReturnTransferStatus = { 'ReceiptObserved' : null } |
  { 'NoEffect' : null } |
  { 'Ambiguous' : null } |
  { 'Prepared' : null } |
  { 'FeeMismatchAmbiguous' : null };
export interface BotStats {
  'total_debt_covered_e8s' : bigint,
  'total_ckusdc_surplus_held_e6' : bigint,
  'total_collateral_to_treasury_e8s' : bigint,
  'total_ckusdc_deposited_e6' : bigint,
  'events_count' : bigint,
  'total_collateral_received_e8s' : bigint,
}
export interface BotSwapIntent {
  'output_ledger_principal' : Principal,
  'input_ledger_principal' : Principal,
  'input_fee_e8s' : bigint,
  'zero_for_one' : boolean,
  'attempt_ordinal' : number,
  'pre_swap_ckusdc_balance_e6' : bigint,
  'pool_principal' : Principal,
  'amount_in_e8s' : bigint,
  'created_at_time' : bigint,
  'output_fee_e6' : bigint,
  'amount_out_minimum_e6' : bigint,
}
export interface BotTreasuryIntentView {
  'status' : BotTreasuryStatus,
  'gross_amount_e8s' : bigint,
  'receipt' : [] | [TransferReceipt],
  'memo' : Uint8Array | number[],
  'fee_e8s' : bigint,
  'claim_generation' : bigint,
  'vault_id' : bigint,
  'amount_e8s' : bigint,
  'prior_attempt_count' : number,
  'treasury_principal' : Principal,
  'attempt_generation' : number,
  'ledger_principal' : Principal,
  'created_at_time' : bigint,
  'record_id' : bigint,
  'sender_principal' : Principal,
}
export interface BotTreasuryReissueRequest {
  'gross_amount_e8s' : bigint,
  'expected_attempt_generation' : number,
  'memo' : Uint8Array | number[],
  'fee_e8s' : bigint,
  'claim_generation' : bigint,
  'vault_id' : bigint,
  'amount_e8s' : bigint,
  'treasury_principal' : Principal,
  'ledger_principal' : Principal,
  'checked_through_block' : bigint,
  'created_at_time' : bigint,
  'absence_evidence_digest' : Uint8Array | number[],
  'record_id' : bigint,
  'sender_principal' : Principal,
}
export type BotTreasuryStatus = { 'ReceiptObserved' : null } |
  { 'NoEffect' : null } |
  { 'Paid' : null } |
  { 'Ambiguous' : null } |
  { 'Prepared' : null } |
  { 'NeedsPreparation' : null };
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
export type FencePhase = { 'ReceiptObserved' : null } |
  { 'AllowanceZeroObserved' : null } |
  { 'Dispatched' : null } |
  { 'Ambiguous' : null } |
  { 'Rejected' : null } |
  { 'Preparing' : null };
export interface LiquidatableVaultInfo {
  'collateral_amount' : bigint,
  'recommended_liquidation_amount' : bigint,
  'collateral_price_e8s' : bigint,
  'debt_amount' : bigint,
  'vault_id' : bigint,
  'collateral_type' : Principal,
}
export interface LiquidationRecordV1 {
  'id' : bigint,
  'status' : LiquidationStatus,
  'ckusdc_transferred_e6' : bigint,
  'oracle_price_e8s' : bigint,
  'ckusdc_received_e6' : bigint,
  'error_message' : [] | [string],
  'icp_to_treasury_e8s' : bigint,
  'collateral_claimed_e8s' : bigint,
  'vault_id' : bigint,
  'slippage_bps' : number,
  'timestamp' : bigint,
  'confirm_retry_count' : number,
  'debt_to_cover_e8s' : bigint,
  'effective_price_e8s' : bigint,
  'icp_swapped_e8s' : bigint,
}
export type LiquidationRecordVersioned = { 'V1' : LiquidationRecordV1 };
export type LiquidationStatus = { 'ClaimFailed' : null } |
  { 'SwapFailed' : null } |
  { 'ConfirmFailed' : null } |
  { 'AdminResolved' : null } |
  { 'TransferFailed' : null } |
  { 'Completed' : null };
export interface OperatorReserve {
  'enabled' : boolean,
  'allocated_e6' : bigint,
  'allocations' : Array<[bigint, ReserveAllocation]>,
  'config' : OperatorReserveConfig,
  'settled_e6' : bigint,
}
export interface OperatorReserveConfig {
  'per_claim_cap_e6' : bigint,
  'protected_balance_e6' : bigint,
  'budget_e6' : bigint,
}
export interface ReserveAllocation {
  'payment_memo' : Uint8Array | number[],
  'backend_principal' : Principal,
  'settled' : boolean,
  'payment_amount_e6' : bigint,
  'claim_generation' : bigint,
  'vault_id' : bigint,
  'payment_fee_e6' : bigint,
  'ledger_principal' : Principal,
  'amount_e6' : bigint,
  'payment_created_at_time' : bigint,
}
export type Result = { 'Ok' : null } |
  { 'Err' : string };
export type Result_1 = { 'Ok' : Vault175PoolFence } |
  { 'Err' : string };
export type Result_2 = { 'Ok' : BotTreasuryIntentView } |
  { 'Err' : string };
export type Result_3 = { 'Ok' : SwapResult } |
  { 'Err' : string };
export type Result_4 = { 'Ok' : Vault175RecoveryDiagnostic } |
  { 'Err' : string };
export interface SwapResult {
  'ckusdc_received_e6' : bigint,
  'effective_price_e8s' : bigint,
}
export interface TransferReceipt {
  'block_index' : bigint,
  'created_at_time' : bigint,
  'amount' : bigint,
}
export interface Vault158RecoveryEvidence {
  'status' : Vault158RecoveryStatus,
  'payment_memo' : Uint8Array | number[],
  'backend_principal' : Principal,
  'swap_input_receipt' : TransferReceipt,
  'swap_output_amount_e6' : bigint,
  'ckusdc_ledger_principal' : Principal,
  'swap_output_receipt' : TransferReceipt,
  'icp_ledger_principal' : Principal,
  'swap_input_fee_e8s' : bigint,
  'payment_amount_e6' : bigint,
  'collateral_amount_e8s' : bigint,
  'swap_input_amount_e8s' : bigint,
  'payment_receipt' : [] | [TransferReceipt],
  'claim_generation' : bigint,
  'vault_id' : bigint,
  'payment_gross_e6' : bigint,
  'held_surplus_e6' : bigint,
  'pre_swap_ckusdc_balance_e6' : bigint,
  'payment_fee_e6' : bigint,
  'pool_principal' : Principal,
  'debt_covered_e8s' : bigint,
  'record_id' : bigint,
  'payment_created_at_time' : [] | [bigint],
  'collateral_received_e8s' : bigint,
}
export type Vault158RecoveryStatus = { 'PaymentConfirmed' : null } |
  { 'TreasurySettled' : null } |
  { 'PaymentPrepared' : null } |
  { 'EvidencePrepared' : null };
export interface Vault175PoolFence {
  'last_error' : [] | [string],
  'block_index' : [] | [bigint],
  'memo' : Uint8Array | number[],
  'pool' : Principal,
  'fee_e8s' : bigint,
  'ledger' : Principal,
  'claim_digest' : Uint8Array | number[],
  'phase' : FencePhase,
  'created_at_time' : bigint,
  'expected_allowance' : [] | [bigint],
}
export interface Vault175RecoveryDiagnostic {
  'claim' : [] | [BotClaimJournal],
  'vault_id' : bigint,
  'payment' : [] | [BotPaymentJournal],
}
export interface _SERVICE {
  'admin_approve_pool' : ActorMethod<[], undefined>,
  'admin_authorize_shortfall_topup' : ActorMethod<[bigint, bigint], Result>,
  'admin_configure_operator_reserve' : ActorMethod<
    [OperatorReserveConfig],
    Result
  >,
  'admin_execute_vault158_recovery' : ActorMethod<[], Result>,
  'admin_execute_vault202_recovery' : ActorMethod<[], Result>,
  'admin_fence_vault175_pool' : ActorMethod<[], Result_1>,
  'admin_prepare_vault158_recovery' : ActorMethod<[], Result>,
  'admin_reconcile_payment_block' : ActorMethod<[bigint, bigint], Result>,
  'admin_reconcile_return_block' : ActorMethod<[bigint, bigint], Result>,
  'admin_reconcile_shortfall_topup_block' : ActorMethod<
    [bigint, bigint],
    Result
  >,
  'admin_reconcile_treasury_block' : ActorMethod<[bigint, bigint], Result>,
  'admin_refresh_fees' : ActorMethod<[], [bigint, bigint]>,
  'admin_reissue_expired_treasury_intent' : ActorMethod<
    [BotTreasuryReissueRequest],
    Result_2
  >,
  'admin_resolve_pool_ordering' : ActorMethod<[], undefined>,
  'admin_retry_stuck_claim' : ActorMethod<[bigint], undefined>,
  'admin_set_operator_reserve_enabled' : ActorMethod<[boolean], Result>,
  'admin_sweep_ckusdc' : ActorMethod<[Principal, [] | [bigint]], undefined>,
  'admin_test_swap' : ActorMethod<[bigint], Result_3>,
  'cycle_manager_metrics' : ActorMethod<[], Array<CycleManagerMetric>>,
  'cycles_status' : ActorMethod<[], CycleManagerCyclesStatus>,
  'get_admin_event_count' : ActorMethod<[], bigint>,
  'get_admin_events' : ActorMethod<[bigint, bigint], Array<BotAdminEvent>>,
  'get_bot_stats' : ActorMethod<[], BotStats>,
  'get_liquidation' : ActorMethod<[bigint], [] | [LiquidationRecordVersioned]>,
  'get_liquidation_count' : ActorMethod<[], bigint>,
  'get_liquidation_events' : ActorMethod<
    [bigint, bigint],
    Array<LiquidationRecordVersioned>
  >,
  'get_liquidations' : ActorMethod<
    [bigint, bigint],
    Array<LiquidationRecordVersioned>
  >,
  'get_operator_reserve' : ActorMethod<[], [] | [OperatorReserve]>,
  'get_pending_claim_journals' : ActorMethod<[], Array<BotClaimJournal>>,
  'get_pending_payment_journals' : ActorMethod<[], Array<BotPaymentJournal>>,
  'get_pending_treasury_intent' : ActorMethod<
    [bigint],
    [] | [BotTreasuryIntentView]
  >,
  'get_processing_paused' : ActorMethod<[], boolean>,
  'get_recovery_config' : ActorMethod<[], [] | [BotRecoveryConfigView]>,
  'get_stuck_liquidations' : ActorMethod<[], Array<LiquidationRecordVersioned>>,
  'get_vault158_recovery' : ActorMethod<[], [] | [Vault158RecoveryEvidence]>,
  'get_vault175_recovery_diagnostic' : ActorMethod<[], Result_4>,
  'notify_liquidatable_vaults' : ActorMethod<
    [Array<LiquidatableVaultInfo>],
    undefined
  >,
  'set_config' : ActorMethod<[BotConfig], undefined>,
  'set_processing_paused' : ActorMethod<[boolean], Result>,
}
export declare const idlFactory: IDL.InterfaceFactory;
export declare const init: (args: { IDL: typeof IDL }) => IDL.Type[];
