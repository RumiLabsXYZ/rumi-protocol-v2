export const idlFactory = ({ IDL }) => {
  const TreasuryInitArgs = IDL.Record({
    'controller' : IDL.Principal,
    'ckusdt_ledger' : IDL.Opt(IDL.Principal),
    'ckusdc_ledger' : IDL.Opt(IDL.Principal),
    'icp_ledger' : IDL.Principal,
    'ckbtc_ledger' : IDL.Opt(IDL.Principal),
    'icusd_ledger' : IDL.Principal,
  });
  const AssetType = IDL.Variant({
    'ICP' : IDL.Null,
    'CKUSDC' : IDL.Null,
    'CKUSDT' : IDL.Null,
    'ICUSD' : IDL.Null,
    'CKBTC' : IDL.Null,
  });
  const Result = IDL.Variant({ 'Ok' : IDL.Null, 'Err' : IDL.Text });
  const Result_1 = IDL.Variant({ 'Ok' : IDL.Text, 'Err' : IDL.Text });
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
  const DepositType = IDL.Variant({
    'BorrowingFee' : IDL.Null,
    'LiquidationFee' : IDL.Null,
    'RedemptionFee' : IDL.Null,
    'InterestRevenue' : IDL.Null,
  });
  const DepositArgs = IDL.Record({
    'asset_type' : AssetType,
    'block_index' : IDL.Nat64,
    'deposit_type' : DepositType,
    'memo' : IDL.Opt(IDL.Text),
    'amount' : IDL.Nat64,
  });
  const Result_2 = IDL.Variant({ 'Ok' : IDL.Nat64, 'Err' : IDL.Text });
  const WithdrawResult = IDL.Record({
    'fee' : IDL.Nat64,
    'block_index' : IDL.Nat64,
    'amount_transferred' : IDL.Nat64,
  });
  const WithdrawalIntentStatus = IDL.Variant({
    'Held' : IDL.Record({ 'reason' : IDL.Text }),
    'TransportAmbiguous' : IDL.Null,
    'Rejected' : IDL.Record({ 'error' : IDL.Text }),
    'InFlight' : IDL.Null,
    'ConfirmedUnrepresentable' : IDL.Record({ 'block_index' : IDL.Text }),
    'Completed' : WithdrawResult,
  });
  const WithdrawalIntentStatusView = IDL.Record({
    'to' : IDL.Principal,
    'request_id' : IDL.Nat64,
    'status' : WithdrawalIntentStatus,
    'asset_type' : AssetType,
    'may_have_committed' : IDL.Bool,
    'ledger' : IDL.Principal,
    'created_at_time' : IDL.Nat64,
    'amount' : IDL.Nat64,
  });
  const Result_3 = IDL.Variant({
    'Ok' : IDL.Opt(WithdrawalIntentStatusView),
    'Err' : IDL.Text,
  });
  const RepairStatus = IDL.Variant({
    'Confirmed' : IDL.Nat,
    'Ambiguous' : IDL.Null,
    'Rejected' : IDL.Text,
    'Submitted' : IDL.Null,
  });
  const CkDogeRepair = IDL.Record({
    'fee' : IDL.Nat64,
    'controller' : IDL.Principal,
    'status' : RepairStatus,
    'deposit_id' : IDL.Nat64,
    'memo' : IDL.Vec(IDL.Nat8),
    'recipient' : IDL.Principal,
    'ledger' : IDL.Principal,
    'event_id' : IDL.Nat64,
    'created_at_time' : IDL.Nat64,
    'reversed_icp_e8s' : IDL.Nat64,
    'amount' : IDL.Nat64,
  });
  const Result_4 = IDL.Variant({
    'Ok' : IDL.Opt(CkDogeRepair),
    'Err' : IDL.Text,
  });
  const DepositRecord = IDL.Record({
    'id' : IDL.Nat64,
    'asset_type' : AssetType,
    'block_index' : IDL.Nat64,
    'deposit_type' : DepositType,
    'memo' : IDL.Opt(IDL.Text),
    'timestamp' : IDL.Nat64,
    'amount' : IDL.Nat64,
  });
  const TreasuryAction = IDL.Variant({
    'Withdraw' : IDL.Record({
      'to' : IDL.Principal,
      'asset_type' : AssetType,
      'amount' : IDL.Nat64,
    }),
    'Deposit' : IDL.Record({
      'asset_type' : AssetType,
      'deposit_type' : DepositType,
      'amount' : IDL.Nat64,
    }),
    'SetPaused' : IDL.Record({ 'paused' : IDL.Bool }),
  });
  const TreasuryEvent = IDL.Record({
    'id' : IDL.Nat64,
    'action' : TreasuryAction,
    'timestamp' : IDL.Nat64,
    'caller' : IDL.Principal,
  });
  const ExternalTokenDepositBackfill = IDL.Variant({
    'Complete' : IDL.Null,
    'Uninitialized' : IDL.Null,
    'InProgress' : IDL.Record({
      'next_deposit_id' : IDL.Nat64,
      'snapshot_max_id' : IDL.Nat64,
    }),
  });
  const ExternalTokenDepositBackfillStatus = IDL.Record({
    'state' : ExternalTokenDepositBackfill,
    'indexed_through_deposit_id' : IDL.Nat64,
    'ambiguous_legacy_blocks' : IDL.Nat64,
  });
  const AssetBalance = IDL.Record({
    'total' : IDL.Nat64,
    'reserved' : IDL.Nat64,
    'available' : IDL.Nat64,
  });
  const TreasuryStatus = IDL.Record({
    'controller' : IDL.Principal,
    'total_deposits' : IDL.Nat64,
    'is_paused' : IDL.Bool,
    'balances' : IDL.Vec(IDL.Tuple(AssetType, AssetBalance)),
  });
  const Result_5 = IDL.Variant({
    'Ok' : IDL.Vec(IDL.Principal),
    'Err' : IDL.Text,
  });
  const ExternalTokenDepositArgs = IDL.Record({
    'asset_type' : AssetType,
    'block_index' : IDL.Nat64,
    'deposit_type' : DepositType,
    'memo' : IDL.Opt(IDL.Text),
    'ledger' : IDL.Principal,
    'amount' : IDL.Nat64,
  });
  const ReportedTransferDepositArgs = IDL.Record({
    'asset_type' : AssetType,
    'block_index' : IDL.Nat64,
    'deposit_type' : DepositType,
    'memo' : IDL.Opt(IDL.Text),
    'operation_id' : IDL.Vec(IDL.Nat8),
    'ledger' : IDL.Principal,
    'amount' : IDL.Nat64,
  });
  const Result_6 = IDL.Variant({ 'Ok' : CkDogeRepair, 'Err' : IDL.Text });
  const WithdrawArgs = IDL.Record({
    'to' : IDL.Principal,
    'request_id' : IDL.Opt(IDL.Nat64),
    'asset_type' : AssetType,
    'memo' : IDL.Opt(IDL.Text),
    'amount' : IDL.Nat64,
  });
  const Result_7 = IDL.Variant({ 'Ok' : WithdrawResult, 'Err' : IDL.Text });
  return IDL.Service({
    'bind_external_token_ledger_once' : IDL.Func(
        [AssetType, IDL.Principal],
        [Result],
        [],
      ),
    'continue_external_token_deposit_backfill' : IDL.Func([], [Result_1], []),
    'continue_icusd_deposit_block_backfill' : IDL.Func([], [Result_1], []),
    'cycle_manager_metrics' : IDL.Func(
        [],
        [IDL.Vec(CycleManagerMetric)],
        ['query'],
      ),
    'cycles_status' : IDL.Func([], [CycleManagerCyclesStatus], ['query']),
    'deposit' : IDL.Func([DepositArgs], [Result_2], []),
    'deposit_borrowing_fee_once' : IDL.Func([DepositArgs], [Result_2], []),
    'deposit_interest_revenue_once' : IDL.Func([DepositArgs], [Result_2], []),
    'get_active_withdrawal_intent_status' : IDL.Func([], [Result_3], ['query']),
    'get_ckdoge_207_repair' : IDL.Func([], [Result_4], ['query']),
    'get_deposits' : IDL.Func(
        [IDL.Opt(IDL.Nat64), IDL.Opt(IDL.Nat64)],
        [IDL.Vec(DepositRecord)],
        ['query'],
      ),
    'get_event_count' : IDL.Func([], [IDL.Nat64], ['query']),
    'get_events' : IDL.Func(
        [IDL.Opt(IDL.Nat64), IDL.Opt(IDL.Nat64)],
        [IDL.Vec(TreasuryEvent)],
        ['query'],
      ),
    'get_external_token_deposit_backfill_status' : IDL.Func(
        [],
        [ExternalTokenDepositBackfillStatus],
        ['query'],
      ),
    'get_status' : IDL.Func([], [TreasuryStatus], ['query']),
    'get_transfer_reporters' : IDL.Func([], [Result_5], ['query']),
    'get_withdrawal_intent_status' : IDL.Func(
        [IDL.Nat64],
        [Result_3],
        ['query'],
      ),
    'is_caller_controller' : IDL.Func([], [IDL.Bool], ['query']),
    'record_external_token_deposit_once' : IDL.Func(
        [ExternalTokenDepositArgs],
        [Result_2],
        [],
      ),
    'record_reported_transfer_once' : IDL.Func(
        [ReportedTransferDepositArgs],
        [Result_2],
        [],
      ),
    'record_stability_pool_unallocated_interest' : IDL.Func(
        [IDL.Nat64, IDL.Nat64, IDL.Vec(IDL.Nat64)],
        [Result_2],
        [],
      ),
    'repair_ckdoge_207' : IDL.Func([], [Result_6], []),
    'set_paused' : IDL.Func([IDL.Bool], [Result], []),
    'set_stability_pool_reporter' : IDL.Func(
        [IDL.Opt(IDL.Principal)],
        [Result],
        [],
      ),
    'set_transfer_reporter' : IDL.Func([IDL.Principal, IDL.Bool], [Result], []),
    'withdraw' : IDL.Func([WithdrawArgs], [Result_7], []),
  });
};
export const init = ({ IDL }) => {
  const TreasuryInitArgs = IDL.Record({
    'controller' : IDL.Principal,
    'ckusdt_ledger' : IDL.Opt(IDL.Principal),
    'ckusdc_ledger' : IDL.Opt(IDL.Principal),
    'icp_ledger' : IDL.Principal,
    'ckbtc_ledger' : IDL.Opt(IDL.Principal),
    'icusd_ledger' : IDL.Principal,
  });
  return [TreasuryInitArgs];
};
