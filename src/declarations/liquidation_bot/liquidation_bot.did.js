export const idlFactory = ({ IDL }) => {
  const BotConfig = IDL.Record({
    'ckusdt_ledger' : IDL.Opt(IDL.Principal),
    'icp_fee_e8s' : IDL.Opt(IDL.Nat64),
    'admin' : IDL.Principal,
    'backend_principal' : IDL.Principal,
    'icpswap_zero_for_one' : IDL.Opt(IDL.Bool),
    'ckusdc_ledger' : IDL.Principal,
    'kong_swap_principal' : IDL.Opt(IDL.Principal),
    'icp_ledger' : IDL.Principal,
    'treasury_principal' : IDL.Principal,
    'icpswap_pool' : IDL.Principal,
    'icusd_ledger' : IDL.Opt(IDL.Principal),
    'max_slippage_bps' : IDL.Nat16,
    'ckusdc_fee_e6' : IDL.Opt(IDL.Nat64),
    'three_pool_principal' : IDL.Opt(IDL.Principal),
  });
  const BotInitArgs = IDL.Record({ 'config' : BotConfig });
  const Result = IDL.Variant({ 'Ok' : IDL.Null, 'Err' : IDL.Text });
  const OperatorReserveConfig = IDL.Record({
    'per_claim_cap_e6' : IDL.Nat64,
    'protected_balance_e6' : IDL.Nat64,
    'budget_e6' : IDL.Nat64,
  });
  const FencePhase = IDL.Variant({
    'ReceiptObserved' : IDL.Null,
    'AllowanceZeroObserved' : IDL.Null,
    'Dispatched' : IDL.Null,
    'Ambiguous' : IDL.Null,
    'Rejected' : IDL.Null,
    'Preparing' : IDL.Null,
  });
  const Vault175PoolFence = IDL.Record({
    'last_error' : IDL.Opt(IDL.Text),
    'block_index' : IDL.Opt(IDL.Nat),
    'memo' : IDL.Vec(IDL.Nat8),
    'pool' : IDL.Principal,
    'fee_e8s' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'claim_digest' : IDL.Vec(IDL.Nat8),
    'phase' : FencePhase,
    'created_at_time' : IDL.Nat64,
    'expected_allowance' : IDL.Opt(IDL.Nat),
  });
  const Result_1 = IDL.Variant({ 'Ok' : Vault175PoolFence, 'Err' : IDL.Text });
  const BotTreasuryReissueRequest = IDL.Record({
    'gross_amount_e8s' : IDL.Nat64,
    'expected_attempt_generation' : IDL.Nat32,
    'memo' : IDL.Vec(IDL.Nat8),
    'fee_e8s' : IDL.Nat64,
    'claim_generation' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'amount_e8s' : IDL.Nat64,
    'treasury_principal' : IDL.Principal,
    'ledger_principal' : IDL.Principal,
    'checked_through_block' : IDL.Nat64,
    'created_at_time' : IDL.Nat64,
    'absence_evidence_digest' : IDL.Vec(IDL.Nat8),
    'record_id' : IDL.Nat64,
    'sender_principal' : IDL.Principal,
  });
  const BotTreasuryStatus = IDL.Variant({
    'ReceiptObserved' : IDL.Null,
    'NoEffect' : IDL.Null,
    'Paid' : IDL.Null,
    'Ambiguous' : IDL.Null,
    'Prepared' : IDL.Null,
    'NeedsPreparation' : IDL.Null,
  });
  const TransferReceipt = IDL.Record({
    'block_index' : IDL.Nat64,
    'created_at_time' : IDL.Nat64,
    'amount' : IDL.Nat64,
  });
  const BotTreasuryIntentView = IDL.Record({
    'status' : BotTreasuryStatus,
    'gross_amount_e8s' : IDL.Nat64,
    'receipt' : IDL.Opt(TransferReceipt),
    'memo' : IDL.Vec(IDL.Nat8),
    'fee_e8s' : IDL.Nat64,
    'claim_generation' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'amount_e8s' : IDL.Nat64,
    'prior_attempt_count' : IDL.Nat32,
    'treasury_principal' : IDL.Principal,
    'attempt_generation' : IDL.Nat32,
    'ledger_principal' : IDL.Principal,
    'created_at_time' : IDL.Nat64,
    'record_id' : IDL.Nat64,
    'sender_principal' : IDL.Principal,
  });
  const Result_2 = IDL.Variant({
    'Ok' : BotTreasuryIntentView,
    'Err' : IDL.Text,
  });
  const SwapResult = IDL.Record({
    'ckusdc_received_e6' : IDL.Nat64,
    'effective_price_e8s' : IDL.Nat64,
  });
  const Result_3 = IDL.Variant({ 'Ok' : SwapResult, 'Err' : IDL.Text });
  const CycleManagerMetric = IDL.Record({
    'key' : IDL.Text,
    'value' : IDL.Nat,
    'count' : IDL.Nat64,
    'label' : IDL.Opt(IDL.Text),
  });
  const CycleManagerCyclesStatus = IDL.Record({
    'idle_burn_cycles_per_day' : IDL.Opt(IDL.Nat),
    'stable_memory_bytes' : IDL.Opt(IDL.Nat64),
    'low_watermark' : IDL.Nat,
    'balance' : IDL.Nat,
    'heap_memory_bytes' : IDL.Opt(IDL.Nat64),
    'healthy' : IDL.Bool,
    'freeze_threshold_secs' : IDL.Nat64,
  });
  const BotAdminAction = IDL.Variant({
    'VaultsNotified' : IDL.Record({ 'count' : IDL.Nat64 }),
    'ConfigUpdated' : IDL.Null,
  });
  const BotAdminEvent = IDL.Record({
    'action' : BotAdminAction,
    'timestamp' : IDL.Nat64,
    'caller' : IDL.Text,
  });
  const BotStats = IDL.Record({
    'total_debt_covered_e8s' : IDL.Nat64,
    'total_ckusdc_surplus_held_e6' : IDL.Nat64,
    'total_collateral_to_treasury_e8s' : IDL.Nat64,
    'total_ckusdc_deposited_e6' : IDL.Nat64,
    'events_count' : IDL.Nat64,
    'total_collateral_received_e8s' : IDL.Nat64,
  });
  const LiquidationStatus = IDL.Variant({
    'ClaimFailed' : IDL.Null,
    'SwapFailed' : IDL.Null,
    'ConfirmFailed' : IDL.Null,
    'AdminResolved' : IDL.Null,
    'TransferFailed' : IDL.Null,
    'Completed' : IDL.Null,
  });
  const LiquidationRecordV1 = IDL.Record({
    'id' : IDL.Nat64,
    'status' : LiquidationStatus,
    'ckusdc_transferred_e6' : IDL.Nat64,
    'oracle_price_e8s' : IDL.Nat64,
    'ckusdc_received_e6' : IDL.Nat64,
    'error_message' : IDL.Opt(IDL.Text),
    'icp_to_treasury_e8s' : IDL.Nat64,
    'collateral_claimed_e8s' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'slippage_bps' : IDL.Int32,
    'timestamp' : IDL.Nat64,
    'confirm_retry_count' : IDL.Nat8,
    'debt_to_cover_e8s' : IDL.Nat64,
    'effective_price_e8s' : IDL.Nat64,
    'icp_swapped_e8s' : IDL.Nat64,
  });
  const LiquidationRecordVersioned = IDL.Variant({
    'V1' : LiquidationRecordV1,
  });
  const ReserveAllocation = IDL.Record({
    'payment_memo' : IDL.Vec(IDL.Nat8),
    'backend_principal' : IDL.Principal,
    'settled' : IDL.Bool,
    'payment_amount_e6' : IDL.Nat64,
    'claim_generation' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'payment_fee_e6' : IDL.Nat64,
    'ledger_principal' : IDL.Principal,
    'amount_e6' : IDL.Nat64,
    'payment_created_at_time' : IDL.Nat64,
  });
  const OperatorReserve = IDL.Record({
    'enabled' : IDL.Bool,
    'allocated_e6' : IDL.Nat64,
    'allocations' : IDL.Vec(IDL.Tuple(IDL.Nat64, ReserveAllocation)),
    'config' : OperatorReserveConfig,
    'settled_e6' : IDL.Nat64,
  });
  const BotClaimJournalStatus = IDL.Variant({
    'ReturnPending' : IDL.Null,
    'PaymentShortfall' : IDL.Null,
    'SwapMayHaveStarted' : IDL.Null,
    'ReturnFeeQueryPending' : IDL.Null,
    'ReturnFeeRefreshExhausted' : IDL.Null,
  });
  const BotReturnTransferStatus = IDL.Variant({
    'ReceiptObserved' : IDL.Null,
    'NoEffect' : IDL.Null,
    'Ambiguous' : IDL.Null,
    'Prepared' : IDL.Null,
    'FeeMismatchAmbiguous' : IDL.Null,
  });
  const BotReturnTransferJournal = IDL.Record({
    'status' : BotReturnTransferStatus,
    'backend_principal' : IDL.Principal,
    'receipt' : IDL.Opt(TransferReceipt),
    'memo' : IDL.Vec(IDL.Nat8),
    'fee_e8s' : IDL.Nat64,
    'amount_e8s' : IDL.Nat64,
    'transfer_fee_e8s' : IDL.Opt(IDL.Nat64),
    'ledger_principal' : IDL.Principal,
    'created_at_time' : IDL.Nat64,
  });
  const BotSwapIntent = IDL.Record({
    'output_ledger_principal' : IDL.Principal,
    'input_ledger_principal' : IDL.Principal,
    'input_fee_e8s' : IDL.Nat64,
    'zero_for_one' : IDL.Bool,
    'attempt_ordinal' : IDL.Nat32,
    'pre_swap_ckusdc_balance_e6' : IDL.Nat64,
    'pool_principal' : IDL.Principal,
    'amount_in_e8s' : IDL.Nat64,
    'created_at_time' : IDL.Nat64,
    'output_fee_e6' : IDL.Nat64,
    'amount_out_minimum_e6' : IDL.Nat64,
  });
  const BotClaimJournal = IDL.Record({
    'status' : BotClaimJournalStatus,
    'collateral_price_e8s' : IDL.Nat64,
    'payment_memo' : IDL.Vec(IDL.Nat8),
    'collateral_outbound_fee_e8s' : IDL.Opt(IDL.Nat64),
    'collateral_return' : IDL.Opt(BotReturnTransferJournal),
    'collateral_amount_e8s' : IDL.Nat64,
    'claim_generation' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'collateral_received_amount_e8s' : IDL.Opt(IDL.Nat64),
    'collateral_return_memo' : IDL.Vec(IDL.Nat8),
    'debt_covered_e8s' : IDL.Nat64,
    'swap_intents' : IDL.Vec(BotSwapIntent),
    'failed_return_attempts' : IDL.Vec(BotReturnTransferJournal),
  });
  const BotPaymentStatus = IDL.Variant({
    'ReceiptObserved' : IDL.Null,
    'NoEffect' : IDL.Null,
    'Confirmed' : IDL.Null,
    'Ambiguous' : IDL.Null,
    'Prepared' : IDL.Null,
  });
  const BotPaymentTopUpJournal = IDL.Record({
    'status' : BotPaymentStatus,
    'backend_principal' : IDL.Principal,
    'receipt' : IDL.Opt(TransferReceipt),
    'fee_e6' : IDL.Nat64,
    'memo' : IDL.Vec(IDL.Nat8),
    'funding_allocation_e6' : IDL.Nat64,
    'ledger_principal' : IDL.Principal,
    'amount_e6' : IDL.Nat64,
    'created_at_time' : IDL.Nat64,
  });
  const BotPaymentJournal = IDL.Record({
    'status' : BotPaymentStatus,
    'shortfall_receipt_observed' : IDL.Bool,
    'collateral_price_e8s' : IDL.Nat64,
    'backend_principal' : IDL.Principal,
    'receipt' : IDL.Opt(TransferReceipt),
    'fee_e6' : IDL.Nat64,
    'shortfall_topup' : IDL.Opt(BotPaymentTopUpJournal),
    'ckusdc_received_e6' : IDL.Nat64,
    'memo' : IDL.Vec(IDL.Nat8),
    'swap_input_fee_e8s' : IDL.Nat64,
    'collateral_amount_e8s' : IDL.Nat64,
    'claim_generation' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'gross_amount_e6' : IDL.Nat64,
    'collateral_received_amount_e8s' : IDL.Opt(IDL.Nat64),
    'held_surplus_e6' : IDL.Nat64,
    'ledger_principal' : IDL.Principal,
    'amount_e6' : IDL.Nat64,
    'created_at_time' : IDL.Nat64,
    'debt_covered_e8s' : IDL.Nat64,
    'record_id' : IDL.Opt(IDL.Nat64),
    'icp_swapped_e8s' : IDL.Nat64,
  });
  const BotRecoveryConfigView = IDL.Record({
    'icp_fee_e8s' : IDL.Opt(IDL.Nat64),
    'backend_principal' : IDL.Principal,
    'ckusdc_ledger' : IDL.Principal,
    'icp_ledger' : IDL.Principal,
    'treasury_principal' : IDL.Principal,
    'ckusdc_fee_e6' : IDL.Opt(IDL.Nat64),
  });
  const Vault158RecoveryStatus = IDL.Variant({
    'PaymentConfirmed' : IDL.Null,
    'TreasurySettled' : IDL.Null,
    'PaymentPrepared' : IDL.Null,
    'EvidencePrepared' : IDL.Null,
  });
  const Vault158RecoveryEvidence = IDL.Record({
    'status' : Vault158RecoveryStatus,
    'payment_memo' : IDL.Vec(IDL.Nat8),
    'backend_principal' : IDL.Principal,
    'swap_input_receipt' : TransferReceipt,
    'swap_output_amount_e6' : IDL.Nat64,
    'ckusdc_ledger_principal' : IDL.Principal,
    'swap_output_receipt' : TransferReceipt,
    'icp_ledger_principal' : IDL.Principal,
    'swap_input_fee_e8s' : IDL.Nat64,
    'payment_amount_e6' : IDL.Nat64,
    'collateral_amount_e8s' : IDL.Nat64,
    'swap_input_amount_e8s' : IDL.Nat64,
    'payment_receipt' : IDL.Opt(TransferReceipt),
    'claim_generation' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'payment_gross_e6' : IDL.Nat64,
    'held_surplus_e6' : IDL.Nat64,
    'pre_swap_ckusdc_balance_e6' : IDL.Nat64,
    'payment_fee_e6' : IDL.Nat64,
    'pool_principal' : IDL.Principal,
    'debt_covered_e8s' : IDL.Nat64,
    'record_id' : IDL.Nat64,
    'payment_created_at_time' : IDL.Opt(IDL.Nat64),
    'collateral_received_e8s' : IDL.Nat64,
  });
  const Vault175RecoveryDiagnostic = IDL.Record({
    'claim' : IDL.Opt(BotClaimJournal),
    'vault_id' : IDL.Nat64,
    'payment' : IDL.Opt(BotPaymentJournal),
  });
  const Result_4 = IDL.Variant({
    'Ok' : Vault175RecoveryDiagnostic,
    'Err' : IDL.Text,
  });
  const LiquidatableVaultInfo = IDL.Record({
    'collateral_amount' : IDL.Nat64,
    'recommended_liquidation_amount' : IDL.Nat64,
    'collateral_price_e8s' : IDL.Nat64,
    'debt_amount' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'collateral_type' : IDL.Principal,
  });
  return IDL.Service({
    'admin_approve_pool' : IDL.Func([], [], []),
    'admin_authorize_shortfall_topup' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result],
        [],
      ),
    'admin_configure_operator_reserve' : IDL.Func(
        [OperatorReserveConfig],
        [Result],
        [],
      ),
    'admin_execute_vault158_recovery' : IDL.Func([], [Result], []),
    'admin_execute_vault202_recovery' : IDL.Func([], [Result], []),
    'admin_fence_vault175_pool' : IDL.Func([], [Result_1], []),
    'admin_prepare_vault158_recovery' : IDL.Func([], [Result], []),
    'admin_reconcile_payment_block' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result],
        [],
      ),
    'admin_reconcile_return_block' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result],
        [],
      ),
    'admin_reconcile_shortfall_topup_block' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result],
        [],
      ),
    'admin_reconcile_treasury_block' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result],
        [],
      ),
    'admin_refresh_fees' : IDL.Func([], [IDL.Nat64, IDL.Nat64], []),
    'admin_reissue_expired_treasury_intent' : IDL.Func(
        [BotTreasuryReissueRequest],
        [Result_2],
        [],
      ),
    'admin_resolve_pool_ordering' : IDL.Func([], [], []),
    'admin_retry_stuck_claim' : IDL.Func([IDL.Nat64], [], []),
    'admin_set_operator_reserve_enabled' : IDL.Func([IDL.Bool], [Result], []),
    'admin_sweep_ckusdc' : IDL.Func(
        [IDL.Principal, IDL.Opt(IDL.Nat64)],
        [],
        [],
      ),
    'admin_test_swap' : IDL.Func([IDL.Nat64], [Result_3], []),
    'cycle_manager_metrics' : IDL.Func(
        [],
        [IDL.Vec(CycleManagerMetric)],
        ['query'],
      ),
    'cycles_status' : IDL.Func([], [CycleManagerCyclesStatus], ['query']),
    'get_admin_event_count' : IDL.Func([], [IDL.Nat64], ['query']),
    'get_admin_events' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [IDL.Vec(BotAdminEvent)],
        ['query'],
      ),
    'get_bot_stats' : IDL.Func([], [BotStats], ['query']),
    'get_liquidation' : IDL.Func(
        [IDL.Nat64],
        [IDL.Opt(LiquidationRecordVersioned)],
        ['query'],
      ),
    'get_liquidation_count' : IDL.Func([], [IDL.Nat64], ['query']),
    'get_liquidation_events' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [IDL.Vec(LiquidationRecordVersioned)],
        ['query'],
      ),
    'get_liquidations' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [IDL.Vec(LiquidationRecordVersioned)],
        ['query'],
      ),
    'get_operator_reserve' : IDL.Func(
        [],
        [IDL.Opt(OperatorReserve)],
        ['query'],
      ),
    'get_pending_claim_journals' : IDL.Func(
        [],
        [IDL.Vec(BotClaimJournal)],
        ['query'],
      ),
    'get_pending_payment_journals' : IDL.Func(
        [],
        [IDL.Vec(BotPaymentJournal)],
        ['query'],
      ),
    'get_pending_treasury_intent' : IDL.Func(
        [IDL.Nat64],
        [IDL.Opt(BotTreasuryIntentView)],
        ['query'],
      ),
    'get_processing_paused' : IDL.Func([], [IDL.Bool], ['query']),
    'get_recovery_config' : IDL.Func(
        [],
        [IDL.Opt(BotRecoveryConfigView)],
        ['query'],
      ),
    'get_stuck_liquidations' : IDL.Func(
        [],
        [IDL.Vec(LiquidationRecordVersioned)],
        ['query'],
      ),
    'get_vault158_recovery' : IDL.Func(
        [],
        [IDL.Opt(Vault158RecoveryEvidence)],
        ['query'],
      ),
    'get_vault175_recovery_diagnostic' : IDL.Func([], [Result_4], ['query']),
    'notify_liquidatable_vaults' : IDL.Func(
        [IDL.Vec(LiquidatableVaultInfo)],
        [],
        [],
      ),
    'set_config' : IDL.Func([BotConfig], [], []),
    'set_processing_paused' : IDL.Func([IDL.Bool], [Result], []),
  });
};
export const init = ({ IDL }) => {
  const BotConfig = IDL.Record({
    'ckusdt_ledger' : IDL.Opt(IDL.Principal),
    'icp_fee_e8s' : IDL.Opt(IDL.Nat64),
    'admin' : IDL.Principal,
    'backend_principal' : IDL.Principal,
    'icpswap_zero_for_one' : IDL.Opt(IDL.Bool),
    'ckusdc_ledger' : IDL.Principal,
    'kong_swap_principal' : IDL.Opt(IDL.Principal),
    'icp_ledger' : IDL.Principal,
    'treasury_principal' : IDL.Principal,
    'icpswap_pool' : IDL.Principal,
    'icusd_ledger' : IDL.Opt(IDL.Principal),
    'max_slippage_bps' : IDL.Nat16,
    'ckusdc_fee_e6' : IDL.Opt(IDL.Nat64),
    'three_pool_principal' : IDL.Opt(IDL.Principal),
  });
  const BotInitArgs = IDL.Record({ 'config' : BotConfig });
  return [BotInitArgs];
};
