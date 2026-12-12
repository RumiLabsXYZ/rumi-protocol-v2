export const idlFactory = ({ IDL }) => {
  const Mode = IDL.Variant({
    'ReadOnly' : IDL.Null,
    'GeneralAvailability' : IDL.Null,
    'Recovery' : IDL.Null,
  });
  const UpgradeArg = IDL.Record({
    'mode' : IDL.Opt(Mode),
    'description' : IDL.Opt(IDL.Text),
    'preserve_sp_liquidation_pause' : IDL.Opt(IDL.Bool),
  });
  const InitArg = IDL.Record({
    'ckusdc_ledger_principal' : IDL.Opt(IDL.Principal),
    'xrc_principal' : IDL.Principal,
    'icp_ledger_principal' : IDL.Principal,
    'fee_e8s' : IDL.Nat64,
    'ckusdt_ledger_principal' : IDL.Opt(IDL.Principal),
    'stability_pool_principal' : IDL.Opt(IDL.Principal),
    'treasury_principal' : IDL.Opt(IDL.Principal),
    'developer_principal' : IDL.Principal,
    'icusd_ledger_principal' : IDL.Principal,
  });
  const ProtocolArg = IDL.Variant({ 'Upgrade' : UpgradeArg, 'Init' : InitArg });
  const VaultOperationIdArg = IDL.Record({ 'operation_id' : IDL.Nat64 });
  const TransferError = IDL.Variant({
    'GenericError' : IDL.Record({
      'message' : IDL.Text,
      'error_code' : IDL.Nat,
    }),
    'TemporarilyUnavailable' : IDL.Null,
    'BadBurn' : IDL.Record({ 'min_burn_amount' : IDL.Nat }),
    'Duplicate' : IDL.Record({ 'duplicate_of' : IDL.Nat }),
    'BadFee' : IDL.Record({ 'expected_fee' : IDL.Nat }),
    'CreatedInFuture' : IDL.Record({ 'ledger_time' : IDL.Nat64 }),
    'TooOld' : IDL.Null,
    'InsufficientFunds' : IDL.Record({ 'balance' : IDL.Nat }),
  });
  const TransferFromError = IDL.Variant({
    'GenericError' : IDL.Record({
      'message' : IDL.Text,
      'error_code' : IDL.Nat,
    }),
    'TemporarilyUnavailable' : IDL.Null,
    'InsufficientAllowance' : IDL.Record({ 'allowance' : IDL.Nat }),
    'BadBurn' : IDL.Record({ 'min_burn_amount' : IDL.Nat }),
    'Duplicate' : IDL.Record({ 'duplicate_of' : IDL.Nat }),
    'BadFee' : IDL.Record({ 'expected_fee' : IDL.Nat }),
    'CreatedInFuture' : IDL.Record({ 'ledger_time' : IDL.Nat64 }),
    'TooOld' : IDL.Null,
    'InsufficientFunds' : IDL.Record({ 'balance' : IDL.Nat }),
  });
  const ProtocolError = IDL.Variant({
    'GenericError' : IDL.Text,
    'TemporarilyUnavailable' : IDL.Text,
    'TransferError' : TransferError,
    'AlreadyProcessing' : IDL.Null,
    'NotLowestCR' : IDL.Null,
    'SupplyInvariantHalted' : IDL.Null,
    'EvmAuth' : IDL.Text,
    'AnonymousCallerNotAllowed' : IDL.Null,
    'ChainAdmin' : IDL.Text,
    'AmountTooLow' : IDL.Record({ 'minimum_amount' : IDL.Nat64 }),
    'TransferFromError' : IDL.Tuple(TransferFromError, IDL.Nat64),
    'CallerNotOwner' : IDL.Null,
  });
  const Result = IDL.Variant({ 'Ok' : IDL.Nat64, 'Err' : ProtocolError });
  const Result_1 = IDL.Variant({ 'Ok' : IDL.Null, 'Err' : ProtocolError });
  const XrcAssetClass = IDL.Variant({
    'Cryptocurrency' : IDL.Null,
    'FiatCurrency' : IDL.Null,
  });
  const PriceSource = IDL.Variant({
    'Xrc' : IDL.Record({
      'quote_asset_class' : XrcAssetClass,
      'quote_asset' : IDL.Text,
      'base_asset_class' : XrcAssetClass,
      'base_asset' : IDL.Text,
    }),
    'CoinGecko' : IDL.Record({
      'coin_id' : IDL.Text,
      'vs_currency' : IDL.Text,
    }),
    'LstWrapped' : IDL.Record({
      'quote_asset_class' : XrcAssetClass,
      'haircut' : IDL.Float64,
      'rate_canister_id' : IDL.Principal,
      'quote_asset' : IDL.Text,
      'base_asset_class' : XrcAssetClass,
      'base_asset' : IDL.Text,
      'rate_method' : IDL.Text,
    }),
  });
  const AddCollateralArg = IDL.Record({
    'redemption_fee_ceiling' : IDL.Opt(IDL.Float64),
    'debt_ceiling' : IDL.Nat64,
    'min_vault_debt' : IDL.Nat64,
    'min_collateral_deposit' : IDL.Nat64,
    'redemption_tier' : IDL.Opt(IDL.Nat8),
    'redemption_fee_floor' : IDL.Opt(IDL.Float64),
    'borrow_threshold_ratio' : IDL.Float64,
    'ledger_canister_id' : IDL.Principal,
    'price_source' : PriceSource,
    'liquidation_bonus' : IDL.Float64,
    'display_color' : IDL.Opt(IDL.Text),
    'borrowing_fee' : IDL.Float64,
    'interest_rate_apr' : IDL.Float64,
    'liquidation_ratio' : IDL.Float64,
  });
  const VaultArg = IDL.Record({ 'vault_id' : IDL.Nat64, 'amount' : IDL.Nat64 });
  const AddMarginV2Args = IDL.Record({
    'operation_id' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'amount' : IDL.Nat64,
  });
  const VaultDebtCorrection = IDL.Record({
    'correct_accrued_interest_e8s' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'correct_borrowed_e8s' : IDL.Nat64,
  });
  const Result_2 = IDL.Variant({ 'Ok' : IDL.Text, 'Err' : ProtocolError });
  const Account = IDL.Record({
    'owner' : IDL.Principal,
    'subaccount' : IDL.Opt(IDL.Vec(IDL.Nat8)),
  });
  const ReserveRedemptionLegHint = IDL.Record({
    'to' : Account,
    'leg' : IDL.Text,
    'created_at_time_ns' : IDL.Nat64,
    'from' : Account,
    'memo' : IDL.Vec(IDL.Nat8),
    'ledger' : IDL.Principal,
    'amount' : IDL.Nat64,
    'spender' : IDL.Opt(Account),
  });
  const ReserveRedemptionAdminStatus = IDL.Record({
    'journal_count' : IDL.Nat64,
    'operation_id' : IDL.Opt(IDL.Nat),
    'unresolved_leg' : IDL.Opt(ReserveRedemptionLegHint),
    'phase' : IDL.Opt(IDL.Text),
  });
  const Result_3 = IDL.Variant({
    'Ok' : ReserveRedemptionAdminStatus,
    'Err' : ProtocolError,
  });
  const XrpClaimResolution = IDL.Variant({
    'ReleaseForRetry' : IDL.Null,
    'ConfirmPaid' : IDL.Null,
  });
  const CollateralAdoption = IDL.Record({
    'completed' : IDL.Bool,
    'fee_e8s' : IDL.Nat64,
    'amount_e8s' : IDL.Nat64,
    'nonce' : IDL.Nat,
    'block' : IDL.Opt(IDL.Nat64),
  });
  const ClaimRelease = IDL.Record({
    'fee_e8s' : IDL.Nat64,
    'amount_e8s' : IDL.Nat64,
    'nonce' : IDL.Nat,
    'block' : IDL.Opt(IDL.Nat64),
  });
  const ClaimStage = IDL.Variant({
    'WithdrawalSubmitted' : IDL.Null,
    'Approved' : IDL.Null,
    'ClaimConfirmed' : IDL.Null,
    'Prepared' : IDL.Null,
    'ApprovalSubmitted' : IDL.Null,
    'Funded' : IDL.Null,
    'FundingSubmitted' : IDL.Null,
    'Settled' : IDL.Null,
  });
  const NicpRedemptionClaim = IDL.Record({
    'last_error' : IDL.Opt(IDL.Text),
    'burn_block' : IDL.Opt(IDL.Nat64),
    'adoption' : IDL.Opt(CollateralAdoption),
    'icp_due_e8s' : IDL.Nat64,
    'owner' : IDL.Principal,
    'withdrawal_id' : IDL.Opt(IDL.Nat64),
    'redeem_nicp_e8s' : IDL.Nat64,
    'release' : IDL.Opt(ClaimRelease),
    'fee_e8s' : IDL.Nat64,
    'updated_at_ns' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'escrow_subaccount' : IDL.Vec(IDL.Nat8),
    'created_at_ns' : IDL.Nat64,
    'received_icp_e8s' : IDL.Opt(IDL.Nat64),
    'stage' : ClaimStage,
    'funding_nonce' : IDL.Nat,
    'funding_block' : IDL.Opt(IDL.Nat64),
    'approval_nonce' : IDL.Nat,
    'settlement_block' : IDL.Opt(IDL.Nat64),
    'approval_block' : IDL.Opt(IDL.Nat64),
    'original_nicp_e8s' : IDL.Nat64,
  });
  const Result_4 = IDL.Variant({
    'Ok' : NicpRedemptionClaim,
    'Err' : IDL.Text,
  });
  const Result_5 = IDL.Variant({
    'Ok' : IDL.Vec(IDL.Tuple(IDL.Principal, IDL.Text)),
    'Err' : ProtocolError,
  });
  const VaultIntent = IDL.Record({
    'action' : IDL.Nat8,
    'owner' : IDL.Text,
    'recipient' : IDL.Text,
    'collateral_wei' : IDL.Nat,
    'vault_id' : IDL.Nat64,
    'chain_id' : IDL.Nat64,
    'nonce' : IDL.Nat64,
    'deadline_secs' : IDL.Nat64,
    'debt_e8s' : IDL.Nat,
  });
  const SuccessWithFee = IDL.Record({
    'block_index' : IDL.Nat64,
    'debt_liquidated_e8s' : IDL.Opt(IDL.Nat64),
    'fee_amount_paid' : IDL.Nat64,
    'stable_pulled_e6s' : IDL.Opt(IDL.Nat64),
    'collateral_amount_received' : IDL.Opt(IDL.Nat64),
    'xrp_claim_id' : IDL.Opt(IDL.Nat64),
  });
  const Result_6 = IDL.Variant({
    'Ok' : SuccessWithFee,
    'Err' : ProtocolError,
  });
  const XrplNetwork = IDL.Variant({
    'Mainnet' : IDL.Null,
    'Testnet' : IDL.Null,
  });
  const BorrowToXrplArg = IDL.Record({
    'request_nonce' : IDL.Vec(IDL.Nat8),
    'recipient' : IDL.Text,
    'network' : XrplNetwork,
    'vault_id' : IDL.Nat64,
    'gross_e8s' : IDL.Nat64,
  });
  const OperationKindTag = IDL.Variant({
    'Repayment' : IDL.Null,
    'Refund' : IDL.Null,
    'Import' : IDL.Null,
    'Borrow' : IDL.Null,
  });
  const ClaimAction = IDL.Variant({
    'ReissueXrpl' : IDL.Null,
    'CancelUnexecutedRepayment' : IDL.Null,
    'ReceiveCanonical' : IDL.Null,
  });
  const NextAction = IDL.Variant({
    'ContactOperator' : IDL.Null,
    'None' : IDL.Null,
    'Wait' : IDL.Null,
    'ResolveClaim' : IDL.Null,
    'ReconcileMint' : IDL.Null,
  });
  const Phase = IDL.Variant({
    'EscrowMintPending' : IDL.Null,
    'EscrowPullPending' : IDL.Null,
    'Held' : IDL.Null,
    'Delivered' : IDL.Null,
    'Complete' : IDL.Null,
    'ClaimResolved' : IDL.Null,
    'RefundPending' : IDL.Null,
    'EscrowBurnPending' : IDL.Null,
    'Prepared' : IDL.Null,
    'ReturnVerified' : IDL.Null,
    'Cancelled' : IDL.Null,
    'Submitted' : IDL.Null,
    'ReturnObserved' : IDL.Null,
    'IntentPrepared' : IDL.Null,
    'DebtApplied' : IDL.Null,
    'Signed' : IDL.Null,
    'IssuePrepared' : IDL.Null,
    'DebtCommitted' : IDL.Null,
  });
  const OperationView = IDL.Record({
    'observed_exact_amount' : IDL.Opt(IDL.Text),
    'kind' : OperationKindTag,
    'net_e8s' : IDL.Nat64,
    'recipient' : IDL.Opt(IDL.Text),
    'network' : XrplNetwork,
    'fee_e8s' : IDL.Nat64,
    'xrpl_tx_hashes' : IDL.Vec(IDL.Text),
    'updated_at_ns' : IDL.Nat64,
    'operation_id' : IDL.Nat64,
    'vault_id' : IDL.Opt(IDL.Nat64),
    'ic_ledger_blocks' : IDL.Vec(IDL.Nat64),
    'resolution' : IDL.Opt(ClaimAction),
    'created_at_ns' : IDL.Nat64,
    'held_exact_amount' : IDL.Opt(IDL.Text),
    'next_action' : NextAction,
    'notes' : IDL.Vec(IDL.Text),
    'debt_applied_e8s' : IDL.Nat64,
    'phase' : Phase,
    'gross_e8s' : IDL.Nat64,
    'settlement_cutoff_ns' : IDL.Opt(IDL.Nat64),
  });
  const XrplIcusdError = IDL.Variant({
    'Internal' : IDL.Text,
    'NotApplicable' : IDL.Text,
    'TrustLineMissing' : IDL.Text,
    'Paused' : IDL.Text,
    'Policy' : IDL.Text,
    'CoverageUnavailable' : IDL.Text,
    'Disabled' : IDL.Text,
    'Ambiguous' : IDL.Text,
    'NotFound' : IDL.Null,
    'WrongPhase' : IDL.Text,
    'Unauthorized' : IDL.Null,
    'InvalidArgument' : IDL.Text,
    'NonceConflict' : IDL.Null,
    'MintingAccount' : IDL.Text,
    'Unavailable' : IDL.Text,
    'LimitExceeded' : IDL.Text,
    'WrongNetwork' : IDL.Text,
    'AnonymousCaller' : IDL.Null,
  });
  const Result_7 = IDL.Variant({
    'Ok' : OperationView,
    'Err' : XrplIcusdError,
  });
  const BotLiquidationResult = IDL.Record({
    'collateral_amount' : IDL.Nat64,
    'collateral_price_e8s' : IDL.Nat64,
    'payment_memo' : IDL.Vec(IDL.Nat8),
    'collateral_outbound_fee' : IDL.Opt(IDL.Nat64),
    'claim_generation' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'payment_ledger_principal' : IDL.Opt(IDL.Principal),
    'collateral_return_memo' : IDL.Vec(IDL.Nat8),
    'debt_covered' : IDL.Nat64,
    'collateral_received_amount' : IDL.Opt(IDL.Nat64),
  });
  const Result_8 = IDL.Variant({
    'Ok' : BotLiquidationResult,
    'Err' : ProtocolError,
  });
  const BotPaymentProof = IDL.Record({
    'block_index' : IDL.Nat64,
    'claim_generation' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'amount_e6s' : IDL.Nat64,
    'ledger_principal' : IDL.Principal,
    'created_at_time' : IDL.Nat64,
  });
  const BotCollateralReturnProofArg = IDL.Record({
    'block_index' : IDL.Nat64,
    'claim_generation' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'created_at_time' : IDL.Nat64,
    'amount' : IDL.Nat64,
  });
  const VaultCollateralPullRequest = IDL.Variant({
    'AddMargin' : IDL.Record({
      'vault_id' : IDL.Nat64,
      'amount_e8s' : IDL.Nat64,
    }),
    'OpenVault' : IDL.Record({
      'amount_e8s' : IDL.Nat64,
      'collateral_type' : IDL.Principal,
    }),
    'OpenVaultAndBorrow' : IDL.Record({
      'amount_e8s' : IDL.Nat64,
      'borrow_amount_e8s' : IDL.Nat64,
      'collateral_type' : IDL.Principal,
    }),
  });
  const VaultOperationCancelArg = IDL.Record({
    'request' : VaultCollateralPullRequest,
    'operation_id' : IDL.Nat64,
  });
  const CkSolPaymentPhase = IDL.Variant({
    'RefundUnknown' : IDL.Null,
    'FundingPending' : IDL.Null,
    'FundingRejected' : IDL.Null,
    'Complete' : IDL.Null,
    'RefundPending' : IDL.Null,
    'Funded' : IDL.Null,
    'RefundReady' : IDL.Null,
    'DepositPending' : IDL.Null,
    'FundingUnknown' : IDL.Null,
  });
  const CkSolPayment = IDL.Record({
    'deposit_id' : IDL.Opt(IDL.Nat64),
    'message' : IDL.Opt(IDL.Text),
    'refund_block' : IDL.Opt(IDL.Nat),
    'phase' : CkSolPaymentPhase,
    'created_at_time' : IDL.Nat64,
    'refundable_cycles' : IDL.Nat64,
    'funding_block' : IDL.Opt(IDL.Nat),
    'sequence' : IDL.Nat64,
  });
  const Result_9 = IDL.Variant({ 'Ok' : CkSolPayment, 'Err' : IDL.Text });
  const Result_10 = IDL.Variant({ 'Ok' : IDL.Null, 'Err' : IDL.Text });
  const Result_11 = IDL.Variant({
    'Ok' : IDL.Opt(IDL.Nat64),
    'Err' : ProtocolError,
  });
  const HttpHeader = IDL.Record({ 'value' : IDL.Text, 'name' : IDL.Text });
  const HttpResponse = IDL.Record({
    'status' : IDL.Nat,
    'body' : IDL.Vec(IDL.Nat8),
    'headers' : IDL.Vec(HttpHeader),
  });
  const TransformArgs = IDL.Record({
    'context' : IDL.Vec(IDL.Nat8),
    'response' : HttpResponse,
  });
  const IssuerPolicy = IDL.Record({
    'no_freeze' : IDL.Bool,
    'allow_clawback' : IDL.Bool,
  });
  const ConfigureXrplIcusdArg = IDL.Record({
    'max_fee_drops' : IDL.Opt(IDL.Nat64),
    'network' : IDL.Opt(XrplNetwork),
    'enabled' : IDL.Opt(IDL.Bool),
    'per_operation_cap_e8s' : IDL.Opt(IDL.Nat64),
    'outstanding_cap_e8s' : IDL.Opt(IDL.Nat64),
    'rounding_buffer_e8s' : IDL.Opt(IDL.Nat64),
    'min_auto_refund_e8s' : IDL.Opt(IDL.Nat64),
    'policy' : IDL.Opt(IssuerPolicy),
  });
  const IssuerSetupStep = IDL.Variant({
    'AllowClawback' : IDL.Null,
    'NoFreeze' : IDL.Null,
    'RequireDest' : IDL.Null,
    'DefaultRipple' : IDL.Null,
    'TransferRate' : IDL.Null,
  });
  const IssuerSetupState = IDL.Variant({
    'Configuring' : IDL.Record({ 'step' : IssuerSetupStep }),
    'Ready' : IDL.Record({ 'ledger_index' : IDL.Nat32 }),
    'Verifying' : IDL.Null,
    'NotStarted' : IDL.Null,
  });
  const PublicXrplIcusdConfig = IDL.Record({
    'settlement_paused' : IDL.Bool,
    'issuer_setup' : IssuerSetupState,
    'verified_minting_account' : IDL.Opt(Account),
    'escrow_account' : Account,
    'issuer_address' : IDL.Opt(IDL.Text),
    'max_fee_drops' : IDL.Nat64,
    'network' : IDL.Opt(XrplNetwork),
    'enabled' : IDL.Bool,
    'per_operation_cap_e8s' : IDL.Nat64,
    'outstanding_cap_e8s' : IDL.Nat64,
    'config_version' : IDL.Nat64,
    'min_auto_refund_e8s' : IDL.Nat64,
    'currency_hex' : IDL.Text,
    'ready' : IDL.Bool,
    'issuance_paused' : IDL.Bool,
    'policy' : IDL.Opt(IssuerPolicy),
  });
  const Result_12 = IDL.Variant({
    'Ok' : PublicXrplIcusdConfig,
    'Err' : XrplIcusdError,
  });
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
  const CandidVault = IDL.Record({
    'collateral_amount' : IDL.Nat64,
    'owner' : IDL.Principal,
    'vault_id' : IDL.Nat64,
    'collateral_type' : IDL.Principal,
    'accrued_interest' : IDL.Nat64,
    'icp_margin_amount' : IDL.Nat64,
    'nicp_redemption_claim' : IDL.Opt(NicpRedemptionClaim),
    'borrowed_icusd_amount' : IDL.Nat64,
  });
  const Amm1DonationInspectionRow = IDL.Record({
    'status' : IDL.Text,
    'mint_op_nonce' : IDL.Opt(IDL.Nat),
    'amount_e8s' : IDL.Nat64,
    'amm_canister' : IDL.Opt(IDL.Principal),
    'ledger' : IDL.Opt(IDL.Principal),
    'mint_block_index' : IDL.Opt(IDL.Nat64),
    'pool_id' : IDL.Opt(IDL.Text),
    'reward_subaccount' : IDL.Opt(IDL.Vec(IDL.Nat8)),
    'notify_nonce' : IDL.Nat64,
    'reason' : IDL.Opt(IDL.Text),
  });
  const Amm1DonationInspectionPage = IDL.Record({
    'total' : IDL.Nat64,
    'items' : IDL.Vec(Amm1DonationInspectionRow),
    'next_offset' : IDL.Opt(IDL.Nat64),
  });
  const Result_13 = IDL.Variant({
    'Ok' : Amm1DonationInspectionPage,
    'Err' : ProtocolError,
  });
  const BotProofAuditEvent = IDL.Variant({
    'bot_claim_generation_reserved' : IDL.Record({ 'generation' : IDL.Nat64 }),
    'bot_proof_mode_enabled' : IDL.Null,
    'bot_payment_proof_consumed' : IDL.Record({
      'block_index' : IDL.Nat64,
      'claim_generation' : IDL.Nat64,
      'vault_id' : IDL.Nat64,
      'ledger_principal' : IDL.Principal,
    }),
  });
  const BotProofAuditRecord = IDL.Record({
    'after_event_count' : IDL.Nat64,
    'event' : BotProofAuditEvent,
    'journal_index' : IDL.Nat64,
  });
  const BotProofAuditEventsResponse = IDL.Record({
    'scan_end' : IDL.Nat64,
    'exhausted' : IDL.Bool,
    'total_journal_entries' : IDL.Nat64,
    'events' : IDL.Vec(BotProofAuditRecord),
  });
  const Result_14 = IDL.Variant({
    'Ok' : BotProofAuditEventsResponse,
    'Err' : ProtocolError,
  });
  const BotStatsResponse = IDL.Record({
    'total_debt_covered_e8s' : IDL.Nat64,
    'budget_remaining_e8s' : IDL.Nat64,
    'liquidation_bot_principal' : IDL.Opt(IDL.Principal),
    'budget_total_e8s' : IDL.Nat64,
    'budget_start_timestamp' : IDL.Nat64,
  });
  const ChainBadDebtCircuitStatus = IDL.Record({
    'tripped_at_ns' : IDL.Opt(IDL.Nat64),
    'tripped' : IDL.Bool,
    'bad_debt_e8s' : IDL.Nat,
    'chain_id' : IDL.Nat32,
    'threshold_e8s' : IDL.Opt(IDL.Nat),
    'registered' : IDL.Bool,
  });
  const ChainDebtConfigV1 = IDL.Record({
    'debt_ceiling_e8s' : IDL.Opt(IDL.Nat),
    'min_vault_debt_e8s' : IDL.Nat,
  });
  const ChainLiquidatableVault = IDL.Record({
    'sized_repay_e8s' : IDL.Nat,
    'cr_e4' : IDL.Nat64,
    'collateral_native' : IDL.Nat,
    'vault_id' : IDL.Nat64,
    'sp_attempted' : IDL.Bool,
    'chain_collateral_sentinel' : IDL.Principal,
    'chain_id' : IDL.Nat32,
    'liquidation_threshold_e4' : IDL.Nat64,
    'effective_debt_e8s' : IDL.Nat,
    'debt_e8s' : IDL.Nat,
  });
  const DexKind = IDL.Variant({ 'UniswapV2' : IDL.Null });
  const ChainLiquidationConfigV1 = IDL.Record({
    'dex' : DexKind,
    'max_swap_value_e8s' : IDL.Nat,
    'pair' : IDL.Text,
    'max_price_age_ns' : IDL.Nat64,
    'fee_bps' : IDL.Nat16,
    'restore_target_cr_e4' : IDL.Nat64,
    'max_dex_oracle_divergence_bps' : IDL.Nat32,
    'enabled' : IDL.Bool,
    'collateral_token' : IDL.Text,
    'settle_stable_decimals' : IDL.Nat8,
    'factory' : IDL.Text,
    'slippage_cap_bps' : IDL.Nat16,
    'router' : IDL.Text,
    'settle_stable_token' : IDL.Text,
    'deadline_secs' : IDL.Nat64,
  });
  const ChainStatus = IDL.Variant({
    'Disabled' : IDL.Null,
    'Registered' : IDL.Null,
  });
  const ChainPublicLaunchStatus = IDL.Record({
    'status' : IDL.Opt(ChainStatus),
    'chains_ecdsa_key_matches_expected' : IDL.Bool,
    'liquidation_configured' : IDL.Bool,
    'expected_liquidation_config_digest' : IDL.Text,
    'chain_supply_e8s' : IDL.Nat,
    'hot_wallet_balance_e18' : IDL.Opt(IDL.Nat),
    'liquidation_config_matches_expected' : IDL.Bool,
    'hot_wallet_min_balance_e18' : IDL.Nat,
    'icusd_contract_matches_expected' : IDL.Bool,
    'rpc_endpoint_count' : IDL.Nat32,
    'rpc_min_quorum_providers' : IDL.Nat32,
    'rpc_effective_agreement_requirement' : IDL.Nat32,
    'bad_debt_threshold_e8s' : IDL.Opt(IDL.Nat),
    'finality_depth' : IDL.Opt(IDL.Nat32),
    'native_symbol' : IDL.Opt(IDL.Text),
    'public_open_ready' : IDL.Bool,
    'max_price_age_ns' : IDL.Opt(IDL.Nat64),
    'liquidation_config_digest' : IDL.Opt(IDL.Text),
    'bad_debt_e8s' : IDL.Nat,
    'collateral_price_age_ns' : IDL.Opt(IDL.Nat64),
    'effective_debt_config' : IDL.Opt(ChainDebtConfigV1),
    'hot_wallet_balance_is_fresh' : IDL.Bool,
    'burn_cursor' : IDL.Nat64,
    'debt_config_matches_expected' : IDL.Bool,
    'hot_wallet_ready' : IDL.Opt(IDL.Bool),
    'min_cr_e4' : IDL.Opt(IDL.Nat64),
    'chains_ecdsa_key_name' : IDL.Text,
    'liquidation_enabled' : IDL.Bool,
    'hot_wallet_balance_refreshed_at_ns' : IDL.Opt(IDL.Nat64),
    'bound_icusd_contract' : IDL.Opt(IDL.Text),
    'chain_id' : IDL.Nat32,
    'collateral_config_matches_expected' : IDL.Bool,
    'configured' : IDL.Bool,
    'chain_reserve_backing_e8s' : IDL.Nat,
    'invariant_halted' : IDL.Bool,
    'protocol_mode' : Mode,
    'reorg_halted' : IDL.Bool,
    'blocking_reasons' : IDL.Vec(IDL.Text),
    'bad_debt_circuit_tripped' : IDL.Bool,
    'rpc_configuration_sufficient' : IDL.Bool,
    'liquidation_threshold_e4' : IDL.Opt(IDL.Nat64),
    'collateral_price_e8' : IDL.Opt(IDL.Nat64),
    'hot_wallet_balance_max_age_ns' : IDL.Nat64,
    'evm_rpc_principal_matches_expected' : IDL.Bool,
    'collateral_price_is_fresh' : IDL.Bool,
    'bad_debt_tripped_at_ns' : IDL.Opt(IDL.Nat64),
    'collateral_price_set_at_ns' : IDL.Opt(IDL.Nat64),
    'effective_evm_rpc_principal' : IDL.Principal,
    'chain_pending_burn_e8s' : IDL.Nat,
    'hot_wallet_balance_age_ns' : IDL.Opt(IDL.Nat64),
    'protocol_frozen' : IDL.Bool,
    'registered' : IDL.Bool,
  });
  const ChainReserveReport = IDL.Record({
    'recorded_supply_e8s' : IDL.Nat,
    'onchain_usdc_balance_native' : IDL.Opt(IDL.Nat),
    'pending_chain_burn_e8s' : IDL.Nat,
    'reserve_backing_e8s' : IDL.Nat,
    'reserve_usdc_native' : IDL.Nat,
    'finalized_block' : IDL.Nat64,
    'bad_debt_e8s' : IDL.Nat,
    'reserve_address' : IDL.Opt(IDL.Text),
    'chain_id' : IDL.Nat32,
    'onchain_usdc_error' : IDL.Opt(IDL.Text),
    'settle_stable_token' : IDL.Opt(IDL.Text),
  });
  const Result_15 = IDL.Variant({
    'Ok' : ChainReserveReport,
    'Err' : ProtocolError,
  });
  const ChainRpcEndpointSetDigestV1 = IDL.Record({
    'digest_sha256' : IDL.Text,
    'effective_min_quorum_providers' : IDL.Nat32,
    'endpoint_count' : IDL.Nat32,
    'chain_id' : IDL.Nat32,
  });
  const ChainRpcEndpointDigestError = IDL.Variant({
    'ChainNotRegistered' : IDL.Nat32,
    'Unauthorized' : IDL.Null,
  });
  const Result_16 = IDL.Variant({
    'Ok' : ChainRpcEndpointSetDigestV1,
    'Err' : ChainRpcEndpointDigestError,
  });
  const ChainVaultStatus = IDL.Variant({
    'MintPending' : IDL.Null,
    'Open' : IDL.Null,
    'Closed' : IDL.Null,
    'Closing' : IDL.Null,
    'AwaitingDeposit' : IDL.Null,
  });
  const LiquidationTier = IDL.Variant({
    'Bot' : IDL.Null,
    'StabilityPool' : IDL.Null,
  });
  const PendingLiquidationV1 = IDL.Record({
    'started_at_ns' : IDL.Nat64,
    'op_id' : IDL.Nat64,
    'tier' : LiquidationTier,
    'debt_to_clear_e8s' : IDL.Nat,
    'collateral_reserved_native' : IDL.Nat,
  });
  const ChainVaultV1 = IDL.Record({
    'status' : ChainVaultStatus,
    'owner_evm' : IDL.Opt(IDL.Text),
    'owner' : IDL.Principal,
    'pending_mint_e8s' : IDL.Nat,
    'pending_interest_mint_e8s' : IDL.Nat,
    'custody_address' : IDL.Text,
    'collateral_amount_e18' : IDL.Nat,
    'opened_at_ns' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'last_interest_accrual_ns' : IDL.Nat64,
    'pending_liquidation' : IDL.Opt(PendingLiquidationV1),
    'collateral_chain' : IDL.Nat32,
    'mint_recipient' : IDL.Text,
    'debt_e8s' : IDL.Nat,
  });
  const CkSolRelayStatus = IDL.Variant({
    'Queued' : IDL.Nat64,
    'Rejected' : IDL.Text,
    'SubmittedOrUnknown' : IDL.Null,
  });
  const CkSolRelayAttempt = IDL.Record({
    'status' : CkSolRelayStatus,
    'started_at_ns' : IDL.Nat64,
  });
  const CkSolIcpPayment = IDL.Record({
    'rate_permyriad' : IDL.Nat64,
    'deposit_id' : IDL.Opt(IDL.Nat64),
    'service_fee_cycles' : IDL.Nat64,
    'charged_e8s' : IDL.Nat64,
    'rate_timestamp_seconds' : IDL.Nat64,
    'refundable_e8s' : IDL.Nat64,
    'ledger_fee_e8s' : IDL.Nat64,
    'operating_fee_cycles' : IDL.Nat64,
    'message' : IDL.Opt(IDL.Text),
    'refund_block' : IDL.Opt(IDL.Nat),
    'net_cycles' : IDL.Nat64,
    'phase' : CkSolPaymentPhase,
    'created_at_time' : IDL.Nat64,
    'funding_block' : IDL.Opt(IDL.Nat),
    'sequence' : IDL.Nat64,
    'actual_refund_fee_e8s' : IDL.Nat64,
    'deposit_e8s' : IDL.Nat64,
  });
  const CkSolIcpTerms = IDL.Record({
    'cmc' : IDL.Principal,
    'service_fee_bps' : IDL.Nat64,
    'available' : IDL.Bool,
    'icp_ledger' : IDL.Principal,
    'reserve_available_cycles' : IDL.Nat64,
    'operating_fee_cycles' : IDL.Nat64,
    'next_sequence' : IDL.Nat64,
    'attached_cycles' : IDL.Nat64,
  });
  const CkSolPaymentQuote = IDL.Record({
    'approval_amount' : IDL.Nat64,
    'processing_fee' : IDL.Nat64,
    'funding_cycles' : IDL.Nat64,
    'next_sequence' : IDL.Nat64,
    'refund_fee_reserve' : IDL.Nat64,
    'ledger_fee' : IDL.Nat64,
    'cycles_ledger' : IDL.Principal,
  });
  const CollateralStatus = IDL.Variant({
    'Paused' : IDL.Null,
    'Active' : IDL.Null,
    'Deprecated' : IDL.Null,
    'Sunset' : IDL.Null,
    'Frozen' : IDL.Null,
  });
  const InterpolationMethod = IDL.Variant({ 'Linear' : IDL.Null });
  const RateMarker = IDL.Record({
    'multiplier' : IDL.Vec(IDL.Nat8),
    'cr_level' : IDL.Vec(IDL.Nat8),
  });
  const RateCurve = IDL.Record({
    'method' : InterpolationMethod,
    'markers' : IDL.Vec(RateMarker),
  });
  const CustodyKind = IDL.Variant({
    'IcrcLedger' : IDL.Null,
    'NativeXrp' : IDL.Null,
  });
  const CollateralConfig = IDL.Record({
    'last_redemption_time' : IDL.Nat64,
    'status' : CollateralStatus,
    'decimals' : IDL.Nat8,
    'recovery_interest_rate_apr' : IDL.Opt(IDL.Vec(IDL.Nat8)),
    'redemption_fee_ceiling' : IDL.Vec(IDL.Nat8),
    'healthy_cr' : IDL.Opt(IDL.Vec(IDL.Nat8)),
    'debt_ceiling' : IDL.Nat64,
    'min_vault_debt' : IDL.Nat64,
    'rate_curve' : IDL.Opt(RateCurve),
    'recovery_borrowing_fee' : IDL.Opt(IDL.Vec(IDL.Nat8)),
    'min_xrc_sources' : IDL.Opt(IDL.Nat32),
    'min_collateral_deposit' : IDL.Nat64,
    'last_price' : IDL.Opt(IDL.Float64),
    'last_price_timestamp' : IDL.Opt(IDL.Nat64),
    'redemption_tier' : IDL.Nat8,
    'redemption_fee_floor' : IDL.Vec(IDL.Nat8),
    'borrow_threshold_ratio' : IDL.Vec(IDL.Nat8),
    'custody_kind' : IDL.Opt(CustodyKind),
    'ledger_fee' : IDL.Nat64,
    'recovery_target_cr' : IDL.Vec(IDL.Nat8),
    'current_base_rate' : IDL.Vec(IDL.Nat8),
    'ledger_canister_id' : IDL.Principal,
    'price_source' : PriceSource,
    'liquidation_bonus' : IDL.Vec(IDL.Nat8),
    'display_color' : IDL.Opt(IDL.Text),
    'borrowing_fee' : IDL.Vec(IDL.Nat8),
    'interest_rate_apr' : IDL.Vec(IDL.Nat8),
    'symbol' : IDL.Opt(IDL.Text),
    'liquidation_ratio' : IDL.Vec(IDL.Nat8),
  });
  const CollateralTotals = IDL.Record({
    'decimals' : IDL.Nat8,
    'total_collateral' : IDL.Nat64,
    'total_debt' : IDL.Nat64,
    'collateral_type' : IDL.Principal,
    'price' : IDL.Float64,
    'vault_count' : IDL.Nat64,
    'symbol' : IDL.Text,
  });
  const LegacySpProofLedger = IDL.Variant({
    'IcusdBurn' : IDL.Null,
    'ThreePoolTransfer' : IDL.Null,
  });
  const EventTypeFilter = IDL.Variant({
    'BreakerTripped' : IDL.Null,
    'StabilityPoolDeposit' : IDL.Null,
    'AdminSweepToTreasury' : IDL.Null,
    'AdminMint' : IDL.Null,
    'BotClaimReconciliationNeeded' : IDL.Null,
    'AdjustVault' : IDL.Null,
    'PartialLiquidation' : IDL.Null,
    'OpenVault' : IDL.Null,
    'StabilityPoolWithdraw' : IDL.Null,
    'AccrueInterest' : IDL.Null,
    'ReserveRedemption' : IDL.Null,
    'Repay' : IDL.Null,
    'DeficitAccrued' : IDL.Null,
    'Liquidation' : IDL.Null,
    'Borrow' : IDL.Null,
    'PriceUpdate' : IDL.Null,
    'Admin' : IDL.Null,
    'DeficitRepaid' : IDL.Null,
    'Redemption' : IDL.Null,
    'CloseVault' : IDL.Null,
  });
  const EventTimeRange = IDL.Record({
    'start_ns' : IDL.Nat64,
    'end_ns' : IDL.Nat64,
  });
  const GetEventsArg = IDL.Record({
    'principal' : IDL.Opt(IDL.Principal),
    'types' : IDL.Opt(IDL.Vec(EventTypeFilter)),
    'time_range' : IDL.Opt(EventTimeRange),
    'start' : IDL.Nat64,
    'collateral_token' : IDL.Opt(IDL.Principal),
    'length' : IDL.Nat64,
    'min_size_e8s' : IDL.Opt(IDL.Nat64),
    'admin_labels' : IDL.Opt(IDL.Vec(IDL.Text)),
  });
  const ThreeUsdRepaymentPayment = IDL.Record({
    'operation_id' : IDL.Nat64,
    'amount_e8s' : IDL.Nat64,
    'ledger' : IDL.Principal,
  });
  const RepaymentSettlement = IDL.Record({
    'three_usd_payment' : IDL.Opt(ThreeUsdRepaymentPayment),
    'interest_before' : IDL.Nat64,
    'last_accrual_time' : IDL.Nat64,
    'debt_before' : IDL.Nat64,
    'forgiven' : IDL.Nat64,
  });
  const StableTokenType = IDL.Variant({
    'CKUSDC' : IDL.Null,
    'CKUSDT' : IDL.Null,
  });
  const Vault = IDL.Record({
    'collateral_amount' : IDL.Nat64,
    'owner' : IDL.Principal,
    'bot_processing' : IDL.Bool,
    'vault_id' : IDL.Nat64,
    'collateral_type' : IDL.Principal,
    'last_accrual_time' : IDL.Nat64,
    'accrued_interest' : IDL.Nat64,
    'borrowed_icusd_amount' : IDL.Nat64,
  });
  const VaultRedemption = IDL.Record({
    'icusd_redeemed_e8s' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'collateral_seized' : IDL.Nat64,
  });
  const PendingPayoutKind = IDL.Variant({
    'Margin' : IDL.Null,
    'Redemption' : IDL.Null,
    'Excess' : IDL.Null,
  });
  const FeeSource = IDL.Variant({
    'BorrowingFee' : IDL.Null,
    'RedemptionFee' : IDL.Null,
  });
  const DeficitSource = IDL.Variant({
    'Liquidation' : IDL.Record({ 'vault_id' : IDL.Nat64 }),
    'Redemption' : IDL.Record({ 'redeemer' : IDL.Principal }),
  });
  const Event = IDL.Variant({
    'set_borrowing_fee' : IDL.Record({ 'rate' : IDL.Text }),
    'supply_invariant_self_check_failed' : IDL.Record({
      'sum_chain_supplies_e8s' : IDL.Nat,
      'total_debt_e8s' : IDL.Nat,
      'timestamp' : IDL.Nat64,
    }),
    'VaultWithdrawnAndClosed' : IDL.Record({
      'vault_id' : IDL.Nat64,
      'timestamp' : IDL.Nat64,
      'caller' : IDL.Principal,
      'amount' : IDL.Nat64,
    }),
    'claim_liquidity_returns' : IDL.Record({
      'block_index' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
      'caller' : IDL.Principal,
      'amount' : IDL.Nat64,
    }),
    'set_bot_cr_tolerance_bps' : IDL.Record({ 'bps' : IDL.Nat64 }),
    'collateral_withdrawn' : IDL.Record({
      'block_index' : IDL.Nat64,
      'vault_id' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
      'caller' : IDL.Opt(IDL.Principal),
      'amount' : IDL.Nat64,
    }),
    'repay_to_vault' : IDL.Record({
      'block_index' : IDL.Nat64,
      'vault_id' : IDL.Nat64,
      'repayed_amount' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
      'caller' : IDL.Opt(IDL.Principal),
      'settlement' : IDL.Opt(RepaymentSettlement),
    }),
    'withdrawal_signed' : IDL.Record({
      'op_id' : IDL.Nat64,
      'recipient' : IDL.Text,
      'vault_id' : IDL.Nat64,
      'amount_e18' : IDL.Nat,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
      'tx_hash' : IDL.Text,
    }),
    'chain_liquidation_deferred' : IDL.Record({
      'vault_id' : IDL.Nat64,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
      'reason' : IDL.Text,
    }),
    'chain_reserve_credited' : IDL.Record({
      'usdc_native' : IDL.Nat,
      'backing_added_e8s' : IDL.Nat,
      'vault_id' : IDL.Nat64,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
    }),
    'chain_bad_debt_circuit_cleared' : IDL.Record({
      'total_bad_debt_e8s' : IDL.Nat,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
    }),
    'provide_liquidity' : IDL.Record({
      'block_index' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
      'caller' : IDL.Principal,
      'amount' : IDL.Nat64,
    }),
    'price_update' : IDL.Record({
      'timestamp' : IDL.Nat64,
      'collateral_type' : IDL.Principal,
      'price' : IDL.Text,
    }),
    'set_rmr_ceiling_cr' : IDL.Record({ 'value' : IDL.Text }),
    'set_amm1_canister' : IDL.Record({ 'canister' : IDL.Principal }),
    'set_recovery_rate_curve' : IDL.Record({ 'markers' : IDL.Text }),
    'chain_reserve_burn_settled' : IDL.Record({
      'amount_e8s' : IDL.Nat,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
      'proof' : IDL.Text,
    }),
    'set_ckstable_repay_fee' : IDL.Record({ 'rate' : IDL.Text }),
    'set_treasury_principal' : IDL.Record({ 'principal' : IDL.Principal }),
    'accrue_interest' : IDL.Record({ 'timestamp' : IDL.Nat64 }),
    'chain_burn_observed' : IDL.Record({
      'vault_id' : IDL.Nat64,
      'block_number' : IDL.Nat64,
      'amount_e8s' : IDL.Nat,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
      'tx_hash' : IDL.Text,
    }),
    'set_max_partial_liquidation_ratio' : IDL.Record({ 'rate' : IDL.Text }),
    'breaker_tripped' : IDL.Record({
      'total_e8s' : IDL.Nat64,
      'timestamp' : IDL.Nat64,
      'ceiling_e8s' : IDL.Nat64,
    }),
    'withdraw_and_close_vault' : IDL.Record({
      'block_index' : IDL.Opt(IDL.Nat64),
      'vault_id' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
      'caller' : IDL.Opt(IDL.Principal),
      'amount' : IDL.Nat64,
    }),
    'admin_vault_correction' : IDL.Record({
      'vault_id' : IDL.Nat64,
      'new_amount' : IDL.Nat64,
      'old_amount' : IDL.Nat64,
      'reason' : IDL.Text,
    }),
    'set_collateral_min_vault_debt' : IDL.Record({
      'min_vault_debt' : IDL.Nat64,
      'collateral_type' : IDL.Principal,
    }),
    'set_recovery_target_cr' : IDL.Record({ 'rate' : IDL.Text }),
    'bot_claim_reconciliation_needed' : IDL.Record({
      'required_balance' : IDL.Nat64,
      'vault_id' : IDL.Nat64,
      'timestamp' : IDL.Nat64,
      'observed_balance' : IDL.Nat64,
    }),
    'oracle_circuit_breaker' : IDL.Record({
      'timestamp' : IDL.Nat64,
      'consecutive_failures' : IDL.Nat64,
    }),
    'set_collateral_redemption_fee_floor' : IDL.Record({
      'redemption_fee_floor' : IDL.Text,
      'collateral_type' : IDL.Principal,
    }),
    'chain_settlement_failed' : IDL.Record({
      'op_id' : IDL.Nat64,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
      'reason' : IDL.Text,
    }),
    'init' : InitArg,
    'set_stable_ledger_principal' : IDL.Record({
      'principal' : IDL.Principal,
      'token_type' : StableTokenType,
    }),
    'open_vault' : IDL.Record({
      'block_index' : IDL.Nat64,
      'vault' : Vault,
      'timestamp' : IDL.Opt(IDL.Nat64),
    }),
    'set_collateral_display_color' : IDL.Record({
      'collateral_type' : IDL.Principal,
      'display_color' : IDL.Opt(IDL.Text),
    }),
    'redemption_on_vaults' : IDL.Record({
      'payout_operation_id' : IDL.Opt(IDL.Nat),
      'icusd_amount' : IDL.Nat64,
      'payout_ledger' : IDL.Opt(IDL.Principal),
      'icusd_block_index' : IDL.Nat64,
      'owner' : IDL.Principal,
      'payout_transfer_amount_raw' : IDL.Opt(IDL.Nat64),
      'timestamp' : IDL.Opt(IDL.Nat64),
      'payout_collateral_raw' : IDL.Opt(IDL.Nat64),
      'fee_amount' : IDL.Nat64,
      'payout_attempt_nonce' : IDL.Opt(IDL.Nat),
      'collateral_type' : IDL.Opt(IDL.Principal),
      'min_net_collateral_raw' : IDL.Opt(IDL.Nat64),
      'vault_redemptions' : IDL.Opt(IDL.Vec(VaultRedemption)),
      'current_icp_rate' : IDL.Vec(IDL.Nat8),
    }),
    'set_recovery_parameters' : IDL.Record({
      'recovery_interest_rate_apr' : IDL.Opt(IDL.Text),
      'recovery_borrowing_fee' : IDL.Opt(IDL.Text),
      'collateral_type' : IDL.Principal,
    }),
    'set_collateral_borrowing_fee' : IDL.Record({
      'fee' : IDL.Opt(IDL.Text),
      'rate' : IDL.Opt(IDL.Text),
      'collateral_type' : IDL.Principal,
      'borrowing_fee' : IDL.Opt(IDL.Text),
    }),
    'set_collateral_redemption_fee_ceiling' : IDL.Record({
      'redemption_fee_ceiling' : IDL.Text,
      'collateral_type' : IDL.Principal,
    }),
    'margin_transfer' : IDL.Record({
      'payout_kind' : IDL.Opt(PendingPayoutKind),
      'block_index' : IDL.Nat64,
      'operation_id' : IDL.Opt(IDL.Nat),
      'vault_id' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
    }),
    'admin_sweep_to_treasury' : IDL.Record({
      'block_index' : IDL.Nat64,
      'amount' : IDL.Nat64,
      'treasury' : IDL.Principal,
      'reason' : IDL.Text,
    }),
    'set_rmr_floor_cr' : IDL.Record({ 'value' : IDL.Text }),
    'chain_pending_burn_settled' : IDL.Record({
      'amount_e8s' : IDL.Nat,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
      'proof' : IDL.Text,
    }),
    'set_rmr_ceiling' : IDL.Record({ 'value' : IDL.Text }),
    'set_collateral_liquidation_bonus' : IDL.Record({
      'collateral_type' : IDL.Principal,
      'liquidation_bonus' : IDL.Text,
    }),
    'set_dust_liquidation_threshold' : IDL.Record({ 'amount' : IDL.Text }),
    'set_amm1_pool_id' : IDL.Record({ 'pool_id' : IDL.Text }),
    'set_global_icusd_mint_cap' : IDL.Record({
      'cap' : IDL.Opt(IDL.Text),
      'amount' : IDL.Opt(IDL.Text),
    }),
    'upgrade' : UpgradeArg,
    'borrow_from_vault' : IDL.Record({
      'block_index' : IDL.Nat64,
      'vault_id' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
      'fee_amount' : IDL.Nat64,
      'caller' : IDL.Opt(IDL.Principal),
      'borrowed_amount' : IDL.Nat64,
    }),
    'set_breaker_window_debt_ceiling_e8s' : IDL.Record({
      'timestamp' : IDL.Nat64,
      'ceiling_e8s' : IDL.Nat64,
    }),
    'set_bot_allowed_collateral_types' : IDL.Record({
      'collateral_types' : IDL.Vec(IDL.Principal),
    }),
    'set_reserve_redemptions_enabled' : IDL.Record({ 'enabled' : IDL.Bool }),
    'set_min_icusd_amount' : IDL.Record({ 'amount' : IDL.Text }),
    'set_borrowing_fee_curve' : IDL.Record({ 'markers' : IDL.Text }),
    'chain_interest_minted' : IDL.Record({
      'mint_id' : IDL.Nat64,
      'vault_id' : IDL.Nat64,
      'block_number' : IDL.Nat64,
      'amount_e8s' : IDL.Nat,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
      'tx_hash' : IDL.Text,
    }),
    'set_interest_pool_share' : IDL.Record({ 'share' : IDL.Text }),
    'set_liquidation_protocol_share' : IDL.Record({ 'share' : IDL.Text }),
    'update_collateral_config' : IDL.Record({
      'config' : CollateralConfig,
      'collateral_type' : IDL.Principal,
    }),
    'redistribute_vault' : IDL.Record({
      'vault_id' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
    }),
    'chain_mint_confirmed' : IDL.Record({
      'op_id' : IDL.Nat64,
      'vault_id' : IDL.Nat64,
      'block_number' : IDL.Nat64,
      'amount_e8s' : IDL.Nat,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
      'tx_hash' : IDL.Text,
    }),
    'chain_reorg_detected' : IDL.Record({
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
      'reorg_depth' : IDL.Nat64,
      'observed_block' : IDL.Nat64,
    }),
    'partial_collateral_withdrawn' : IDL.Record({
      'block_index' : IDL.Nat64,
      'vault_id' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
      'caller' : IDL.Opt(IDL.Principal),
      'amount' : IDL.Nat64,
    }),
    'admin_debt_correction' : IDL.Record({
      'new_accrued' : IDL.Nat64,
      'new_borrowed' : IDL.Nat64,
      'old_accrued' : IDL.Nat64,
      'vault_id' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
      'old_borrowed' : IDL.Nat64,
    }),
    'stability_pool_call_failed' : IDL.Record({
      'reject_message' : IDL.Text,
      'vault_ids' : IDL.Vec(IDL.Nat64),
      'reject_code' : IDL.Int32,
      'timestamp' : IDL.Nat64,
    }),
    'chain_bad_debt_circuit_threshold_set' : IDL.Record({
      'chain_id' : IDL.Nat32,
      'threshold_e8s' : IDL.Opt(IDL.Nat),
      'timestamp' : IDL.Nat64,
    }),
    'set_rate_curve_markers' : IDL.Record({
      'markers' : IDL.Text,
      'collateral_type' : IDL.Opt(IDL.Text),
    }),
    'set_collateral_liquidation_ratio' : IDL.Record({
      'collateral_type' : IDL.Principal,
      'liquidation_ratio' : IDL.Text,
    }),
    'chain_hot_wallet_low' : IDL.Record({
      'chain_id' : IDL.Nat32,
      'threshold_e18' : IDL.Nat,
      'timestamp' : IDL.Nat64,
      'balance_e18' : IDL.Nat,
    }),
    'dust_forgiven' : IDL.Record({
      'vault_id' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
      'amount' : IDL.Nat64,
    }),
    'chain_bad_debt_circuit_tripped' : IDL.Record({
      'total_bad_debt_e8s' : IDL.Nat,
      'bad_debt_e8s' : IDL.Nat,
      'chain_id' : IDL.Nat32,
      'threshold_e8s' : IDL.Nat,
      'timestamp' : IDL.Nat64,
    }),
    'set_breaker_window_ns' : IDL.Record({
      'window_ns' : IDL.Nat64,
      'timestamp' : IDL.Nat64,
    }),
    'partial_liquidate_vault' : IDL.Record({
      'protocol_fee_collateral' : IDL.Opt(IDL.Nat64),
      'icp_rate' : IDL.Opt(IDL.Vec(IDL.Nat8)),
      'liquidator_payment' : IDL.Nat64,
      'vault_id' : IDL.Nat64,
      'ledger_fee_collateral' : IDL.Opt(IDL.Nat64),
      'timestamp' : IDL.Opt(IDL.Nat64),
      'three_usd_reserves_e8s' : IDL.Opt(IDL.Nat64),
      'liquidator' : IDL.Opt(IDL.Principal),
      'icp_to_liquidator' : IDL.Nat64,
    }),
    'withdraw_liquidity' : IDL.Record({
      'block_index' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
      'caller' : IDL.Principal,
      'amount' : IDL.Nat64,
    }),
    'oracle_source_count_insufficient' : IDL.Record({
      'num_sources' : IDL.Nat32,
      'min_required' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
      'collateral_type' : IDL.Principal,
    }),
    'admin_mint' : IDL.Record({
      'to' : IDL.Principal,
      'block_index' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
      'amount' : IDL.Nat64,
      'reason' : IDL.Text,
    }),
    'set_three_pool_canister' : IDL.Record({ 'canister' : IDL.Principal }),
    'set_liquidation_bonus' : IDL.Record({ 'rate' : IDL.Text }),
    'reserve_redemption' : IDL.Record({
      'icusd_amount' : IDL.Nat64,
      'icusd_block_index' : IDL.Nat64,
      'fee_stable_amount' : IDL.Nat64,
      'owner' : IDL.Principal,
      'timestamp' : IDL.Opt(IDL.Nat64),
      'fee_amount' : IDL.Nat64,
      'stable_amount_sent' : IDL.Nat64,
      'stable_token_ledger' : IDL.Principal,
    }),
    'close_vault' : IDL.Record({
      'block_index' : IDL.Opt(IDL.Nat64),
      'vault_id' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
    }),
    'set_collateral_min_deposit' : IDL.Record({
      'min_collateral_deposit' : IDL.Nat64,
      'collateral_type' : IDL.Principal,
    }),
    'breaker_cleared' : IDL.Record({
      'remaining_total_e8s' : IDL.Nat64,
      'timestamp' : IDL.Nat64,
    }),
    'update_collateral_status' : IDL.Record({
      'status' : CollateralStatus,
      'collateral_type' : IDL.Principal,
    }),
    'set_healthy_cr' : IDL.Record({
      'healthy_cr' : IDL.Opt(IDL.Text),
      'collateral_type' : IDL.Text,
    }),
    'set_deficit_repayment_fraction' : IDL.Record({
      'fraction' : IDL.Vec(IDL.Nat8),
      'timestamp' : IDL.Nat64,
    }),
    'set_redemption_fee_ceiling' : IDL.Record({ 'rate' : IDL.Text }),
    'set_deficit_readonly_threshold_e8s' : IDL.Record({
      'threshold_e8s' : IDL.Nat64,
      'timestamp' : IDL.Nat64,
    }),
    'add_margin_to_vault' : IDL.Record({
      'block_index' : IDL.Nat64,
      'vault_id' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
      'caller' : IDL.Opt(IDL.Principal),
      'margin_added' : IDL.Nat64,
    }),
    'chain_disabled' : IDL.Record({
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
    }),
    'set_collateral_min_xrc_sources' : IDL.Record({
      'min_xrc_sources' : IDL.Opt(IDL.Nat32),
      'collateral_type' : IDL.Principal,
    }),
    'set_stability_pool_principal' : IDL.Record({
      'principal' : IDL.Principal,
    }),
    'set_interest_split' : IDL.Record({ 'split' : IDL.Text }),
    'set_icpswap_routing_enabled' : IDL.Record({ 'enabled' : IDL.Bool }),
    'set_bot_budget' : IDL.Record({
      'start_timestamp' : IDL.Nat64,
      'total_e8s' : IDL.Nat64,
    }),
    'set_rmr_floor' : IDL.Record({ 'value' : IDL.Text }),
    'chain_cfx_claim_settled' : IDL.Record({
      'claim_id' : IDL.Nat64,
      'amount_native' : IDL.Nat,
      'recipient' : IDL.Text,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
    }),
    'set_redemption_fee_floor' : IDL.Record({ 'rate' : IDL.Text }),
    'set_interest_rate' : IDL.Record({
      'collateral_type' : IDL.Principal,
      'interest_rate_apr' : IDL.Text,
    }),
    'set_reserve_redemption_fee' : IDL.Record({ 'fee' : IDL.Text }),
    'chain_mint_submitted' : IDL.Record({
      'op_id' : IDL.Nat64,
      'recipient' : IDL.Text,
      'vault_id' : IDL.Nat64,
      'amount_e8s' : IDL.Nat,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
      'tx_hash' : IDL.Text,
    }),
    'deficit_repaid' : IDL.Record({
      'remaining_deficit' : IDL.Nat64,
      'source' : FeeSource,
      'timestamp' : IDL.Nat64,
      'anchor_block_index' : IDL.Opt(IDL.Nat64),
      'amount' : IDL.Nat64,
    }),
    'redemption_transfered' : IDL.Record({
      'icusd_block_index' : IDL.Nat64,
      'operation_id' : IDL.Opt(IDL.Nat),
      'icp_block_index' : IDL.Nat64,
      'timestamp' : IDL.Opt(IDL.Nat64),
    }),
    'set_liquidation_bot_principal' : IDL.Record({
      'principal' : IDL.Principal,
    }),
    'chain_config_updated' : IDL.Record({
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
    }),
    'deficit_accrued' : IDL.Record({
      'new_deficit' : IDL.Nat64,
      'source' : IDL.Opt(DeficitSource),
      'vault_id' : IDL.Nat64,
      'timestamp' : IDL.Nat64,
      'amount' : IDL.Nat64,
    }),
    'liquidate_vault' : IDL.Record({
      'mode' : Mode,
      'icp_rate' : IDL.Vec(IDL.Nat8),
      'vault_id' : IDL.Nat64,
      'repay_amount' : IDL.Opt(IDL.Nat64),
      'timestamp' : IDL.Opt(IDL.Nat64),
      'liquidator' : IDL.Opt(IDL.Principal),
    }),
    'set_collateral_borrow_threshold' : IDL.Record({
      'borrow_threshold_ratio' : IDL.Text,
      'collateral_type' : IDL.Principal,
    }),
    'chain_vault_liquidated' : IDL.Record({
      'collateral_seized_native' : IDL.Nat,
      'op_id' : IDL.Nat64,
      'tier' : LiquidationTier,
      'vault_id' : IDL.Nat64,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
      'debt_cleared_e8s' : IDL.Nat,
    }),
    'add_collateral_type' : IDL.Record({
      'config' : CollateralConfig,
      'collateral_type' : IDL.Principal,
    }),
    'deposit_observed' : IDL.Record({
      'custody_address' : IDL.Text,
      'vault_id' : IDL.Nat64,
      'block_number' : IDL.Nat64,
      'amount_e18' : IDL.Nat,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
      'tx_hash' : IDL.Text,
    }),
    'chain_registered' : IDL.Record({
      'display_name' : IDL.Text,
      'chain_id' : IDL.Nat32,
      'timestamp' : IDL.Nat64,
    }),
    'set_collateral_ledger_fee' : IDL.Record({
      'ledger_fee' : IDL.Nat64,
      'collateral_type' : IDL.Principal,
    }),
    'set_stable_token_enabled' : IDL.Record({
      'enabled' : IDL.Bool,
      'token_type' : StableTokenType,
    }),
    'set_recovery_cr_multiplier' : IDL.Record({ 'multiplier' : IDL.Text }),
  });
  const EventsByPrincipalPagedResponse = IDL.Record({
    'scan_end' : IDL.Nat64,
    'exhausted' : IDL.Bool,
    'events' : IDL.Vec(IDL.Tuple(IDL.Nat64, Event)),
    'total_events' : IDL.Nat64,
  });
  const GetEventsFilteredResponse = IDL.Record({
    'total' : IDL.Nat64,
    'events' : IDL.Vec(IDL.Tuple(IDL.Nat64, Event)),
  });
  const ForwardFilteredEventsResponse = IDL.Record({
    'next_start' : IDL.Nat64,
    'reached_end' : IDL.Bool,
    'events' : IDL.Vec(IDL.Tuple(IDL.Nat64, Event)),
  });
  const EvmRpcPrincipalInfo = IDL.Record({
    'effective' : IDL.Principal,
    'overridden' : IDL.Bool,
  });
  const Fees = IDL.Record({
    'redemption_fee' : IDL.Float64,
    'borrowing_fee' : IDL.Float64,
  });
  const ProtocolStatusLite = IDL.Record({ 'price_e8s' : IDL.Nat });
  const InterestSplitArg = IDL.Record({
    'bps' : IDL.Nat64,
    'destination' : IDL.Text,
  });
  const VaultsPageResponse = IDL.Record({
    'vaults' : IDL.Vec(CandidVault),
    'next_start_id' : IDL.Opt(IDL.Nat64),
  });
  const LiquidityStatus = IDL.Record({
    'liquidity_provided' : IDL.Nat64,
    'total_liquidity_provided' : IDL.Nat64,
    'liquidity_pool_share' : IDL.Float64,
    'available_liquidity_reward' : IDL.Nat64,
    'total_available_returns' : IDL.Nat64,
  });
  const ManualPriceInfo = IDL.Record({
    'set_at_ns' : IDL.Nat64,
    'price_e8' : IDL.Nat64,
  });
  const LiquidityWithdrawPhase = IDL.Variant({
    'ReceiptRecoveryRequired' : IDL.Null,
    'RejectedNoEffect' : IDL.Null,
    'Completed' : IDL.Record({ 'block_index' : IDL.Nat64 }),
    'SubmittedOrUnknown' : IDL.Null,
  });
  const LiquidityWithdrawStatus = IDL.Record({
    'request_id' : IDL.Nat,
    'amount_e8s' : IDL.Nat64,
    'phase' : LiquidityWithdrawPhase,
  });
  const BorrowMintTuple = IDL.Record({
    'destination' : IDL.Principal,
    'created_at_time_ns' : IDL.Nat64,
    'memo' : IDL.Vec(IDL.Nat8),
    'amount_e8s' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'op_nonce' : IDL.Nat,
  });
  const BorrowFeeMintPhase = IDL.Variant({
    'ReceiptRecoveryRequired' : IDL.Null,
    'TreasuryMissing' : IDL.Null,
    'NotificationPending' : IDL.Record({ 'mint_block_index' : IDL.Nat64 }),
    'SubmittedOrUnknown' : IDL.Null,
  });
  const BorrowFeeMintStatus = IDL.Record({
    'tuple' : IDL.Opt(BorrowMintTuple),
    'owner' : IDL.Principal,
    'borrow_block_index' : IDL.Nat64,
    'fee_amount_e8s' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'to_repay_e8s' : IDL.Nat64,
    'phase' : BorrowFeeMintPhase,
    'borrow_op_nonce' : IDL.Nat,
    'treasury' : IDL.Opt(IDL.Principal),
    'to_treasury_e8s' : IDL.Nat64,
  });
  const BorrowFeeMintRecoveryPage = IDL.Record({
    'next_cursor' : IDL.Opt(IDL.Nat),
    'items' : IDL.Vec(BorrowFeeMintStatus),
  });
  const Result_17 = IDL.Variant({
    'Ok' : BorrowFeeMintRecoveryPage,
    'Err' : ProtocolError,
  });
  const BorrowMintPhase = IDL.Variant({
    'ReceiptRecoveryRequired' : IDL.Null,
    'MintConfirmedHeld' : IDL.Record({ 'block_index' : IDL.Nat64 }),
    'SubmittedOrUnknown' : IDL.Null,
  });
  const BorrowMintStatus = IDL.Record({
    'vault_id' : IDL.Nat64,
    'borrowed_amount_e8s' : IDL.Nat64,
    'phase' : BorrowMintPhase,
  });
  const PendingIcusdRefundView = IDL.Record({
    'retry_count' : IDL.Nat8,
    'amount_e8s' : IDL.Nat64,
    'burn_block_index' : IDL.Nat64,
    'held_for_manual_retry' : IDL.Bool,
  });
  const ThreeUsdRepaymentPhase = IDL.Variant({
    'Rejected' : IDL.Null,
    'NeedsReconciliation' : IDL.Null,
    'Submitted' : IDL.Null,
    'Completed' : IDL.Null,
  });
  const ThreeUsdRepaymentReceipt = IDL.Record({
    'block_index' : IDL.Opt(IDL.Nat),
    'operation_id' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'error' : IDL.Opt(IDL.Text),
    'three_usd_amount_e8s' : IDL.Nat64,
    'debt_reduction_e8s' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'phase' : ThreeUsdRepaymentPhase,
  });
  const XrpSettlement = IDL.Record({
    'destination' : IDL.Opt(IDL.Text),
    'source_sequence' : IDL.Opt(IDL.Nat32),
    'destination_tag' : IDL.Opt(IDL.Nat32),
    'last_ledger_sequence' : IDL.Nat32,
    'tx_hash' : IDL.Text,
  });
  const XrpClaim = IDL.Record({
    'custody_nonce' : IDL.Nat64,
    'claimant' : IDL.Principal,
    'created_at_ns' : IDL.Nat64,
    'quarantine_reason' : IDL.Opt(IDL.Text),
    'custody_owner' : IDL.Principal,
    'drops' : IDL.Nat64,
    'settlement' : IDL.Opt(XrpSettlement),
  });
  const XrpPendingDeposit = IDL.Record({
    'reserve_base_drops' : IDL.Nat64,
    'owner' : IDL.Principal,
    'custody_address' : IDL.Text,
    'opened_at_ns' : IDL.Nat64,
    'cancelled_at_ns' : IDL.Opt(IDL.Nat64),
    'derivation_nonce' : IDL.Nat64,
  });
  const OperationPage = IDL.Record({
    'next_cursor' : IDL.Opt(IDL.Nat64),
    'items' : IDL.Vec(OperationView),
  });
  const LegacyPendingThreeUsdRefund = IDL.Record({
    'retry_count' : IDL.Nat8,
    'vault_id' : IDL.Nat64,
    'amount_e8s' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'op_nonce' : IDL.Nat,
    'stability_pool' : IDL.Principal,
  });
  const PendingChainBurnAging = IDL.Record({
    'pending_chain_burn_e8s' : IDL.Nat,
    'proof_count' : IDL.Nat64,
    'age_ns' : IDL.Opt(IDL.Nat64),
    'chain_id' : IDL.Nat32,
    'oldest_reference_ns' : IDL.Opt(IDL.Nat64),
  });
  const PendingPayoutView = IDL.Record({
    'too_old_confirmed' : IDL.Bool,
    'retry_count' : IDL.Nat8,
    'kind' : PendingPayoutKind,
    'minimum_net_raw' : IDL.Opt(IDL.Nat64),
    'operation_id' : IDL.Nat,
    'redemption_block_index' : IDL.Opt(IDL.Nat64),
    'hold_reason' : IDL.Opt(IDL.Text),
    'amount_gross' : IDL.Nat64,
    'reconciliation_required' : IDL.Bool,
    'amount_net_raw' : IDL.Opt(IDL.Nat64),
    'ledger' : IDL.Opt(IDL.Principal),
    'held_for_manual_retry' : IDL.Bool,
  });
  const PendingPayoutPage = IDL.Record({
    'next_cursor' : IDL.Opt(IDL.Nat),
    'items' : IDL.Vec(PendingPayoutView),
  });
  const PendingStabilityPoolInterestNotification = IDL.Record({
    'source_mint_block' : IDL.Nat64,
    'receipt_protocol_version' : IDL.Opt(IDL.Nat8),
    'amount_e8s' : IDL.Nat64,
    'pool_principal' : IDL.Principal,
    'collateral_type' : IDL.Principal,
    'token_ledger' : IDL.Principal,
  });
  const Result_18 = IDL.Variant({
    'Ok' : IDL.Vec(PendingStabilityPoolInterestNotification),
    'Err' : ProtocolError,
  });
  const TreasuryInterestMintPhase = IDL.Variant({
    'NotifyPending' : IDL.Record({ 'mint_block_index' : IDL.Nat64 }),
    'MintPending' : IDL.Null,
    'ReceiptRecoveryRequired' : IDL.Null,
    'AwaitingHistoryFloor' : IDL.Null,
  });
  const BorrowMintAbsenceScan = IDL.Record({
    'fixed_tip' : IDL.Opt(IDL.Nat64),
    'candidate_block_index' : IDL.Opt(IDL.Nat64),
    'next_block_index' : IDL.Nat64,
  });
  const TreasuryInterestMintRoute = IDL.Variant({
    'ThreePool' : IDL.Null,
    'StabilityPool' : IDL.Record({ 'collateral_type' : IDL.Principal }),
    'Treasury' : IDL.Null,
  });
  const TreasuryInterestMintRecoveryRow = IDL.Record({
    'tuple' : BorrowMintTuple,
    'expiry_proven' : IDL.Bool,
    'phase' : TreasuryInterestMintPhase,
    'absence_scan' : IDL.Opt(BorrowMintAbsenceScan),
    'history_floor' : IDL.Opt(IDL.Nat64),
    'route' : TreasuryInterestMintRoute,
    'treasury' : IDL.Principal,
  });
  const TreasuryInterestMintRecoveryPage = IDL.Record({
    'next_cursor' : IDL.Opt(IDL.Nat),
    'items' : IDL.Vec(TreasuryInterestMintRecoveryRow),
  });
  const Result_19 = IDL.Variant({
    'Ok' : TreasuryInterestMintRecoveryPage,
    'Err' : ProtocolError,
  });
  const TreasuryStableTransferSource = IDL.Record({
    'block_index' : IDL.Nat64,
    'lane' : IDL.Text,
    'slot' : IDL.Nat32,
    'ledger' : IDL.Principal,
  });
  const AssetType = IDL.Variant({
    'ICP' : IDL.Null,
    'CKUSDC' : IDL.Null,
    'CKUSDT' : IDL.Null,
    'ICUSD' : IDL.Null,
    'CKBTC' : IDL.Null,
  });
  const DepositType = IDL.Variant({
    'BorrowingFee' : IDL.Null,
    'LiquidationFee' : IDL.Null,
    'RedemptionFee' : IDL.Null,
    'InterestRevenue' : IDL.Null,
  });
  const TreasuryStableTransferPhase = IDL.Variant({
    'NotifyPending' : IDL.Record({ 'block_index' : IDL.Nat64 }),
    'ReceiptRecoveryRequired' : IDL.Null,
    'ConfigurationReviewRequired' : IDL.Record({ 'block_index' : IDL.Nat64 }),
    'TransferPending' : IDL.Null,
    'AwaitingPreflight' : IDL.Null,
    'ConfigurationHold' : IDL.Null,
  });
  const TreasuryStableTransferJournal = IDL.Record({
    'gross_amount_e6s' : IDL.Opt(IDL.Nat64),
    'asset_type' : AssetType,
    'source' : TreasuryStableTransferSource,
    'created_at_time_ns' : IDL.Nat64,
    'deposit_type' : DepositType,
    'memo' : IDL.Vec(IDL.Nat8),
    'fee_e6s' : IDL.Opt(IDL.Nat64),
    'amount_e6s' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'op_nonce' : IDL.Nat,
    'expiry_proven' : IDL.Bool,
    'phase' : TreasuryStableTransferPhase,
    'recovery_scan' : IDL.Opt(BorrowMintAbsenceScan),
    'history_floor' : IDL.Opt(IDL.Nat64),
    'treasury' : IDL.Opt(IDL.Principal),
  });
  const TreasuryStableTransferRecoveryPage = IDL.Record({
    'next_cursor' : IDL.Opt(TreasuryStableTransferSource),
    'items' : IDL.Vec(TreasuryStableTransferJournal),
  });
  const Result_20 = IDL.Variant({
    'Ok' : TreasuryStableTransferRecoveryPage,
    'Err' : ProtocolError,
  });
  const ProtocolConfig = IDL.Record({
    'global_rate_curve' : IDL.Vec(IDL.Tuple(IDL.Float64, IDL.Float64)),
    'bot_budget_remaining_e8s' : IDL.Nat64,
    'recovery_rate_curve' : IDL.Vec(IDL.Tuple(IDL.Text, IDL.Float64)),
    'redemption_fee_ceiling' : IDL.Float64,
    'ckusdc_ledger_principal' : IDL.Opt(IDL.Principal),
    'recovery_mode_threshold' : IDL.Float64,
    'bot_allowed_collateral_types' : IDL.Vec(IDL.Principal),
    'liquidation_bot_principal' : IDL.Opt(IDL.Principal),
    'reserve_redemption_fee' : IDL.Float64,
    'liquidation_protocol_share' : IDL.Float64,
    'mode' : Mode,
    'interest_split' : IDL.Vec(InterestSplitArg),
    'recovery_cr_multiplier' : IDL.Float64,
    'borrowing_fee_curve' : IDL.Vec(IDL.Tuple(IDL.Float64, IDL.Float64)),
    'ckusdt_ledger_principal' : IDL.Opt(IDL.Principal),
    'min_icusd_amount' : IDL.Nat64,
    'redemption_fee_floor' : IDL.Float64,
    'interest_flush_threshold_e8s' : IDL.Nat64,
    'three_pool_canister' : IDL.Opt(IDL.Principal),
    'collateral_configs' : IDL.Vec(IDL.Tuple(IDL.Principal, CollateralConfig)),
    'rmr_ceiling' : IDL.Float64,
    'ckstable_repay_fee' : IDL.Float64,
    'treasury_principal' : IDL.Opt(IDL.Principal),
    'rmr_ceiling_cr' : IDL.Float64,
    'frozen' : IDL.Bool,
    'bot_cr_tolerance_bps' : IDL.Nat64,
    'icpswap_routing_enabled' : IDL.Bool,
    'ckusdc_enabled' : IDL.Bool,
    'ckusdt_enabled' : IDL.Bool,
    'rmr_floor' : IDL.Float64,
    'manual_mode_override' : IDL.Bool,
    'liquidation_bonus' : IDL.Float64,
    'reserve_redemptions_enabled' : IDL.Bool,
    'borrowing_fee' : IDL.Float64,
    'bot_budget_total_e8s' : IDL.Nat64,
    'max_partial_liquidation_ratio' : IDL.Float64,
    'global_icusd_mint_cap' : IDL.Nat64,
    'stability_pool_canister' : IDL.Opt(IDL.Principal),
    'rmr_floor_cr' : IDL.Float64,
  });
  const GetSnapshotsArg = IDL.Record({
    'start' : IDL.Nat64,
    'length' : IDL.Nat64,
  });
  const CollateralSnapshot = IDL.Record({
    'total_collateral' : IDL.Nat64,
    'total_debt' : IDL.Nat64,
    'collateral_type' : IDL.Principal,
    'price' : IDL.Float64,
    'vault_count' : IDL.Nat64,
  });
  const ProtocolSnapshot = IDL.Record({
    'total_debt' : IDL.Nat64,
    'collateral_snapshots' : IDL.Vec(CollateralSnapshot),
    'timestamp' : IDL.Nat64,
    'total_vault_count' : IDL.Nat64,
    'total_collateral_value_usd' : IDL.Nat64,
  });
  const CollateralInterestInfo = IDL.Record({
    'total_debt_e8s' : IDL.Nat64,
    'collateral_type' : IDL.Principal,
    'weighted_interest_rate' : IDL.Float64,
  });
  const PerCollateralRateCurve = IDL.Record({
    'markers' : IDL.Vec(IDL.Tuple(IDL.Float64, IDL.Float64)),
    'base_rate' : IDL.Float64,
    'collateral_type' : IDL.Principal,
  });
  const ProtocolStatus = IDL.Record({
    'last_icp_timestamp' : IDL.Nat64,
    'borrowing_fee_curve_resolved' : IDL.Vec(
      IDL.Tuple(IDL.Float64, IDL.Float64)
    ),
    'deficit_readonly_threshold_e8s' : IDL.Nat64,
    'recovery_mode_threshold' : IDL.Float64,
    'per_collateral_interest' : IDL.Vec(CollateralInterestInfo),
    'reserve_redemption_fee' : IDL.Float64,
    'mode' : Mode,
    'interest_split' : IDL.Vec(InterestSplitArg),
    'recovery_cr_multiplier' : IDL.Float64,
    'interest_pool_share' : IDL.Float64,
    'dust_liquidation_threshold_e8s' : IDL.Nat64,
    'total_icusd_borrowed' : IDL.Nat64,
    'min_icusd_amount' : IDL.Nat64,
    'snapshot_ts_ns' : IDL.Nat64,
    'total_collateral_ratio' : IDL.Float64,
    'deficit_repayment_fraction' : IDL.Float64,
    'ckstable_repay_fee' : IDL.Float64,
    'windowed_liquidation_total_e8s' : IDL.Nat64,
    'total_icp_margin' : IDL.Nat64,
    'recovery_target_cr' : IDL.Float64,
    'frozen' : IDL.Bool,
    'weighted_average_interest_rate' : IDL.Float64,
    'liquidation_breaker_tripped' : IDL.Bool,
    'protocol_deficit_icusd' : IDL.Nat64,
    'breaker_window_ns' : IDL.Nat64,
    'manual_mode_override' : IDL.Bool,
    'liquidation_bonus' : IDL.Float64,
    'per_collateral_rate_curves' : IDL.Vec(PerCollateralRateCurve),
    'reserve_redemptions_enabled' : IDL.Bool,
    'total_deficit_repaid_icusd' : IDL.Nat64,
    'global_icusd_mint_cap' : IDL.Nat64,
    'breaker_window_debt_ceiling_e8s' : IDL.Nat64,
    'last_icp_rate' : IDL.Float64,
  });
  const RedemptionQuote = IDL.Record({
    'rmr' : IDL.Float64,
    'price_fresh' : IDL.Bool,
    'decimals' : IDL.Nat8,
    'fee_e8s' : IDL.Nat64,
    'gross_collateral_raw' : IDL.Nat64,
    'effective_icusd_e8s' : IDL.Nat64,
    'price_timestamp_ns' : IDL.Nat64,
    'net_collateral_raw' : IDL.Nat64,
    'amount_e8s' : IDL.Nat64,
    'quote_validity_window_ns' : IDL.Nat64,
    'ranking_fresh' : IDL.Bool,
    'ledger_fee_raw' : IDL.Nat64,
    'run_index' : IDL.Nat32,
    'collateral_type' : IDL.Principal,
    'price_usd' : IDL.Float64,
    'quoted_at_ns' : IDL.Nat64,
    'symbol' : IDL.Text,
    'max_input_icusd_e8s' : IDL.Nat64,
  });
  const RedemptionError = IDL.Variant({
    'RedemptionCapacityExceeded' : IDL.Record({
      'max_input_icusd_e8s' : IDL.Nat64,
    }),
    'RedemptionMinimumNotMet' : IDL.Record({
      'minimum_net_raw' : IDL.Nat64,
      'actual_net_raw' : IDL.Nat64,
    }),
    'RedemptionQuoteUnavailable' : IDL.Text,
    'Protocol' : ProtocolError,
    'RedemptionPriorityChanged' : IDL.Record({
      'actual' : IDL.Principal,
      'expected' : IDL.Principal,
    }),
  });
  const Result_21 = IDL.Variant({
    'Ok' : RedemptionQuote,
    'Err' : RedemptionError,
  });
  const RedemptionQueueEntry = IDL.Record({
    'price_fresh' : IDL.Bool,
    'decimals' : IDL.Nat8,
    'max_net_collateral_raw' : IDL.Nat64,
    'min_cr' : IDL.Float64,
    'eligible_debt_e8s' : IDL.Nat64,
    'price_timestamp_ns' : IDL.Nat64,
    'eligible_collateral_raw' : IDL.Nat,
    'health_headroom' : IDL.Float64,
    'liquidation_cr' : IDL.Float64,
    'run_index' : IDL.Nat32,
    'collateral_type' : IDL.Principal,
    'price_usd' : IDL.Float64,
    'vault_count' : IDL.Nat64,
    'weakest_vault_cr' : IDL.Float64,
    'symbol' : IDL.Text,
    'max_input_icusd_e8s' : IDL.Nat64,
  });
  const RedemptionQueue = IDL.Record({
    'rmr' : IDL.Float64,
    'observed_at_ns' : IDL.Nat64,
    'entries' : IDL.Vec(RedemptionQueueEntry),
    'ranking_fresh' : IDL.Bool,
    'price_freshness_window_ns' : IDL.Nat64,
  });
  const RedemptionPreview = IDL.Record({
    'estimate' : Result_21,
    'queue' : RedemptionQueue,
  });
  const Result_22 = IDL.Variant({ 'Ok' : IDL.Nat8, 'Err' : ProtocolError });
  const ReserveBalance = IDL.Record({
    'balance' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'symbol' : IDL.Text,
  });
  const ReserveRedemptionStatus = IDL.Record({
    'stable_token' : IDL.Principal,
    'treasury_fee_e6s' : IDL.Nat64,
    'refund_amount_e8s' : IDL.Opt(IDL.Nat64),
    'treasury_block_index' : IDL.Opt(IDL.Nat64),
    'pull_block_index' : IDL.Opt(IDL.Nat64),
    'payout_block_index' : IDL.Opt(IDL.Nat64),
    'icusd_amount_e8s' : IDL.Nat64,
    'stable_amount_e6s' : IDL.Nat64,
    'refund_block_index' : IDL.Opt(IDL.Nat64),
    'phase' : IDL.Text,
  });
  const SettlementProofIds = IDL.Record({
    'pending' : IDL.Vec(IDL.Text),
    'reserve' : IDL.Vec(IDL.Text),
  });
  const StabilityPoolConfig = IDL.Record({
    'enabled' : IDL.Bool,
    'liquidation_discount' : IDL.Nat64,
    'stability_pool_canister' : IDL.Opt(IDL.Principal),
  });
  const ThreeUsdReservePayoutAttempt = IDL.Record({
    'created_at_time_ns' : IDL.Nat64,
    'memo' : IDL.Vec(IDL.Nat8),
    'fee_arg_e8s' : IDL.Opt(IDL.Nat64),
    'op_nonce' : IDL.Nat,
    'candidate_block_index' : IDL.Opt(IDL.Nat64),
    'observed_fee_e8s' : IDL.Opt(IDL.Nat64),
  });
  const ThreeUsdReserveCollateralPayout = IDL.Record({
    'destination' : Account,
    'source' : Account,
    'created_at_time_ns' : IDL.Nat64,
    'memo' : IDL.Vec(IDL.Nat8),
    'net_e8s' : IDL.Nat64,
    'operation_id' : IDL.Nat,
    'fee_arg_e8s' : IDL.Opt(IDL.Nat64),
    'ledger' : IDL.Principal,
    'op_nonce' : IDL.Nat,
    'candidate_block_index' : IDL.Opt(IDL.Nat64),
    'expected_fee_e8s' : IDL.Nat64,
    'collateral_type' : IDL.Principal,
    'gross_e8s' : IDL.Nat64,
    'rearmed_attempts' : IDL.Vec(ThreeUsdReservePayoutAttempt),
    'observed_fee_e8s' : IDL.Opt(IDL.Nat64),
  });
  const ThreeUsdReserveRefundTuple = IDL.Record({
    'source_subaccount' : IDL.Opt(IDL.Vec(IDL.Nat8)),
    'destination' : Account,
    'charged_fee_e8s' : IDL.Nat64,
    'created_at_time_ns' : IDL.Nat64,
    'memo' : IDL.Vec(IDL.Nat8),
    'fee_e8s' : IDL.Opt(IDL.Nat64),
    'amount_e8s' : IDL.Nat64,
    'source_owner' : IDL.Principal,
  });
  const ThreeUsdReserveRefundReceipt = IDL.Record({
    'tuple' : ThreeUsdReserveRefundTuple,
    'block_index' : IDL.Nat64,
  });
  const StabilityPoolLiquidationResult = IDL.Record({
    'fee' : IDL.Nat64,
    'collateral_price_e8s' : IDL.Nat64,
    'block_index' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'liquidated_debt' : IDL.Nat64,
    'success' : IDL.Bool,
    'collateral_type' : IDL.Text,
    'collateral_received' : IDL.Nat64,
  });
  const ThreeUsdReserveIngressV2Status = IDL.Variant({
    'FailedAfterTransferRefunded' : IDL.Record({
      'transfer_block_index' : IDL.Nat64,
      'error' : IDL.Text,
      'ingress_fee_e8s' : IDL.Nat64,
      'refund_receipt' : ThreeUsdReserveRefundReceipt,
      'refund_fee_e8s' : IDL.Nat64,
    }),
    'TransferSubmittedOrUnknown' : IDL.Null,
    'PreTransferRejected' : IDL.Record({ 'reason' : IDL.Text }),
    'TransferConfirmed' : IDL.Record({ 'transfer_block_index' : IDL.Nat64 }),
    'FailedRefundPending' : IDL.Record({
      'transfer_block_index' : IDL.Nat64,
      'refund_amount_e8s' : IDL.Nat64,
      'error' : IDL.Text,
    }),
    'AdmissionPending' : IDL.Null,
    'Unseen' : IDL.Null,
    'Absorbed' : IDL.Record({
      'result' : StabilityPoolLiquidationResult,
      'transfer_block_index' : IDL.Nat64,
      'proportional_refund' : IDL.Opt(ThreeUsdReserveRefundReceipt),
      'ingress_fee_e8s' : IDL.Nat64,
    }),
    'ReconciliationRequired' : IDL.Record({ 'reason' : IDL.Text }),
    'AbsorbedRefundPending' : IDL.Record({
      'result' : StabilityPoolLiquidationResult,
      'transfer_block_index' : IDL.Nat64,
      'refund_amount_e8s' : IDL.Nat64,
    }),
  });
  const ThreeUsdReserveIngressV2StatusView = IDL.Record({
    'status' : ThreeUsdReserveIngressV2Status,
    'vault_id' : IDL.Nat64,
    'absorb_id' : IDL.Nat64,
    'stability_pool' : IDL.Principal,
  });
  const LiquidatableVaultInfo = IDL.Record({
    'collateral_amount' : IDL.Nat64,
    'recommended_liquidation_amount' : IDL.Nat64,
    'collateral_price_e8s' : IDL.Nat64,
    'debt_amount' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'collateral_type' : IDL.Principal,
  });
  const SupplyAuditEntry = IDL.Record({
    'supply_e8s' : IDL.Nat,
    'display_name' : IDL.Text,
    'chain_id' : IDL.Nat32,
  });
  const SupplyAudit = IDL.Record({
    'total_e8s' : IDL.Nat,
    'per_chain' : IDL.Vec(SupplyAuditEntry),
  });
  const ThreeUsdRepaymentQuote = IDL.Record({
    'max_three_usd_e8s' : IDL.Nat64,
    'owner' : IDL.Principal,
    'vault_id' : IDL.Nat64,
    'three_usd_amount_e8s' : IDL.Nat64,
    'ledger_fee_e8s' : IDL.Nat64,
    'debt_reduction_e8s' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'expires_at_ns' : IDL.Nat64,
    'virtual_price_e18' : IDL.Nat,
    'debt_e8s' : IDL.Nat64,
  });
  const Result_23 = IDL.Variant({
    'Ok' : ThreeUsdRepaymentQuote,
    'Err' : ProtocolError,
  });
  const ThreeUsdReserveIngressKey = IDL.Record({
    'vault_id' : IDL.Nat64,
    'absorb_id' : IDL.Nat64,
    'stability_pool' : IDL.Principal,
  });
  const SpProofLedger = IDL.Variant({
    'IcusdBurn' : IDL.Null,
    'ThreePoolTransfer' : IDL.Null,
    'ThreePoolTransferDefault' : IDL.Null,
  });
  const ThreeUsdReserveInventoryCursor = IDL.Variant({
    'AfterCollateralPayout' : ThreeUsdReserveIngressKey,
    'AfterPayoutCandidateScan' : ThreeUsdReserveIngressKey,
    'AfterRefund' : IDL.Nat,
    'AfterIngress' : ThreeUsdReserveIngressKey,
    'AfterPayoutOperation' : IDL.Nat,
    'AfterAbsorbProof' : IDL.Tuple(SpProofLedger, IDL.Nat64),
  });
  const ThreeUsdReserveV1Cutover = IDL.Variant({
    'Reconciled' : IDL.Record({
      'operator' : IDL.Principal,
      'resolved_at_ns' : IDL.Nat64,
      'evidence_sha256' : IDL.Vec(IDL.Nat8),
    }),
    'Retired' : IDL.Null,
    'NoLegacyExposure' : IDL.Null,
    'Quarantined' : IDL.Null,
  });
  const ThreeUsdReserveInventoryContext = IDL.Record({
    'payout_rows' : IDL.Nat64,
    'payout_candidate_scan_rows' : IDL.Nat64,
    'v1_cutover' : ThreeUsdReserveV1Cutover,
    'proof_result_rows' : IDL.Nat64,
    'refund_rows' : IDL.Nat64,
    'payout_operation_rows' : IDL.Nat64,
    'three_usd_ledger' : IDL.Opt(IDL.Principal),
    'v2_client_ready' : IDL.Bool,
    'ingress_enabled' : IDL.Bool,
    'ingress_rows' : IDL.Nat64,
    'stability_pool_canister' : IDL.Opt(IDL.Principal),
    'protocol_3usd_reserves_e8s' : IDL.Nat64,
  });
  const ThreeUsdReservePayoutCandidateScan = IDL.Record({
    'next_index' : IDL.Nat64,
    'operation_id' : IDL.Nat,
    'multiple_candidates' : IDL.Bool,
    'snapshot_log_length' : IDL.Nat64,
    'candidate_block_index' : IDL.Opt(IDL.Nat64),
    'snapshot_count' : IDL.Nat8,
    'attempt_nonce' : IDL.Nat,
    'start_index' : IDL.Nat64,
  });
  const ThreeUsdRefundSource = IDL.Variant({
    'DefaultAccount' : IDL.Null,
    'LegacyHashedReserve' : IDL.Null,
  });
  const ThreeUsdRefundResolution = IDL.Variant({
    'ReceiptVerified' : IDL.Record({
      'block_index' : IDL.Nat64,
      'fee_e8s' : IDL.Nat64,
      'reconciled_at_ns' : IDL.Nat64,
    }),
  });
  const PendingThreeUsdRefund = IDL.Record({
    'dispatch_amount_e8s' : IDL.Opt(IDL.Nat64),
    'source' : ThreeUsdRefundSource,
    'dispatch_submitted' : IDL.Bool,
    'retry_count' : IDL.Nat8,
    'vault_id' : IDL.Nat64,
    'resolution' : IDL.Opt(ThreeUsdRefundResolution),
    'amount_e8s' : IDL.Nat64,
    'parent_absorb_id' : IDL.Opt(IDL.Nat64),
    'ledger' : IDL.Principal,
    'op_nonce' : IDL.Nat,
    'legacy_dispatch_retryable' : IDL.Bool,
    'dispatch_block_index' : IDL.Opt(IDL.Nat64),
    'dispatch_fee_e8s' : IDL.Opt(IDL.Nat64),
    'stability_pool' : IDL.Principal,
  });
  const ThreeUsdReserveIngressRequest = IDL.Record({
    'three_usd_amount_e8s' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'icusd_debt_covered_e8s' : IDL.Nat64,
  });
  const ThreeUsdReserveIngressTuple = IDL.Record({
    'destination' : Account,
    'spender_subaccount' : IDL.Opt(IDL.Vec(IDL.Nat8)),
    'source' : Account,
    'created_at_time_ns' : IDL.Nat64,
    'spender_owner' : IDL.Principal,
    'memo' : IDL.Vec(IDL.Nat8),
    'fee_e8s' : IDL.Opt(IDL.Nat64),
    'amount_e8s' : IDL.Nat64,
    'ledger_fee_e8s' : IDL.Nat64,
    'parent_absorb_id' : IDL.Nat64,
    'op_nonce' : IDL.Nat,
  });
  const ThreeUsdIngressNonInclusionScan = IDL.Record({
    'tip_log_length' : IDL.Opt(IDL.Nat64),
    'tuple' : ThreeUsdReserveIngressTuple,
    'ledger' : IDL.Principal,
    'next_block_index' : IDL.Nat64,
  });
  const ThreeUsdReserveIngressPhase = IDL.Variant({
    'PreTransferRejected' : IDL.Record({ 'reason' : IDL.Text }),
    'TransferConfirmed' : IDL.Record({
      'tuple' : ThreeUsdReserveIngressTuple,
      'block_index' : IDL.Nat64,
    }),
    'AdmissionPending' : IDL.Null,
    'Absorbed' : IDL.Record({
      'result' : StabilityPoolLiquidationResult,
      'tuple' : ThreeUsdReserveIngressTuple,
      'block_index' : IDL.Nat64,
    }),
    'FailedAfterTransfer' : IDL.Record({
      'tuple' : ThreeUsdReserveIngressTuple,
      'block_index' : IDL.Nat64,
      'error' : IDL.Text,
    }),
    'NoTransferProven' : IDL.Record({
      'tip_log_length' : IDL.Nat64,
      'tuple' : ThreeUsdReserveIngressTuple,
    }),
    'SubmittedOrUnknown' : IDL.Record({
      'tuple' : ThreeUsdReserveIngressTuple,
    }),
  });
  const ThreeUsdReserveIngressRefund = IDL.Record({
    'settled_receipt' : IDL.Opt(ThreeUsdReserveRefundReceipt),
    'op_nonce' : IDL.Nat,
    'required_net_credit_e8s' : IDL.Nat64,
  });
  const ThreeUsdReserveIngressJournal = IDL.Record({
    'ingress_proof_verified' : IDL.Bool,
    'request' : ThreeUsdReserveIngressRequest,
    'non_inclusion_scan' : IDL.Opt(ThreeUsdIngressNonInclusionScan),
    'protocol_refund_fee_reserve_e8s' : IDL.Nat64,
    'phase' : ThreeUsdReserveIngressPhase,
    'confirmed_unindexable_block' : IDL.Opt(IDL.Nat),
    'refund' : IDL.Opt(ThreeUsdReserveIngressRefund),
  });
  const SpWritedownProof = IDL.Record({
    'block_index' : IDL.Nat64,
    'ledger_kind' : SpProofLedger,
    'vault_id_memo' : IDL.Nat64,
  });
  const StoredThreeUsdReserveAbsorbResult = IDL.Record({
    'result' : StabilityPoolLiquidationResult,
    'vault_id' : IDL.Nat64,
    'three_usd_amount_e8s' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'caller' : IDL.Principal,
    'absorb_id' : IDL.Nat64,
    'proof' : SpWritedownProof,
    'icusd_debt_covered_e8s' : IDL.Nat64,
  });
  const ThreeUsdReserveInventoryEntry = IDL.Variant({
    'PayoutOperation' : IDL.Record({
      'key' : ThreeUsdReserveIngressKey,
      'operation_id' : IDL.Nat,
    }),
    'PayoutCandidateScan' : IDL.Record({
      'key' : ThreeUsdReserveIngressKey,
      'row' : ThreeUsdReservePayoutCandidateScan,
    }),
    'Refund' : IDL.Record({
      'row' : PendingThreeUsdRefund,
      'op_nonce' : IDL.Nat,
    }),
    'Ingress' : IDL.Record({
      'key' : ThreeUsdReserveIngressKey,
      'row' : ThreeUsdReserveIngressJournal,
    }),
    'CollateralPayout' : IDL.Record({
      'key' : ThreeUsdReserveIngressKey,
      'row' : ThreeUsdReserveCollateralPayout,
    }),
    'AbsorbProof' : IDL.Record({
      'row' : StoredThreeUsdReserveAbsorbResult,
      'block_index' : IDL.Nat64,
      'ledger' : SpProofLedger,
    }),
  });
  const ThreeUsdReserveInventoryPage = IDL.Record({
    'context' : ThreeUsdReserveInventoryContext,
    'entries' : IDL.Vec(ThreeUsdReserveInventoryEntry),
    'next_cursor' : IDL.Opt(ThreeUsdReserveInventoryCursor),
  });
  const Result_24 = IDL.Variant({
    'Ok' : ThreeUsdReserveInventoryPage,
    'Err' : ProtocolError,
  });
  const TreasuryStats = IDL.Record({
    'pending_treasury_collateral_entries' : IDL.Nat64,
    'liquidation_protocol_share' : IDL.Float64,
    'snapshot_ts_ns' : IDL.Nat64,
    'interest_flush_threshold_e8s' : IDL.Nat64,
    'pending_treasury_interest' : IDL.Nat64,
    'treasury_principal' : IDL.Opt(IDL.Principal),
    'total_accrued_interest_system' : IDL.Nat64,
    'pending_interest_for_pools_total' : IDL.Nat64,
  });
  const UnsupportedIcrcOperation = IDL.Variant({
    'Approve' : IDL.Null,
    'Transfer' : IDL.Null,
    'TransferFrom' : IDL.Null,
  });
  const UnsupportedIcrcReceipt = IDL.Record({
    'fee' : IDL.Opt(IDL.Nat),
    'destination' : Account,
    'block_index' : IDL.Nat,
    'source' : IDL.Opt(Account),
    'memo' : IDL.Vec(IDL.Nat8),
    'operation_id' : IDL.Nat,
    'ledger' : IDL.Principal,
    'operation' : UnsupportedIcrcOperation,
    'created_at_time' : IDL.Nat64,
    'amount' : IDL.Nat,
  });
  const Result_25 = IDL.Variant({
    'Ok' : IDL.Vec(UnsupportedIcrcReceipt),
    'Err' : IDL.Text,
  });
  const Vault215Diagnostic_SpLiquidationPhaseView = IDL.Variant({
    'PaymentConfirmed' : IDL.Null,
    'PayoutSettled' : IDL.Null,
    'PaymentNoEffect' : IDL.Null,
    'Prepared' : IDL.Null,
    'PayoutSubmitted' : IDL.Null,
    'PaymentSubmitted' : IDL.Null,
    'PayoutNoEffect' : IDL.Null,
    'Cancelled' : IDL.Null,
    'DebtCommitted' : IDL.Null,
  });
  const Vault215Diagnostic_Vault215SpLiquidationDiagnostic = IDL.Record({
    'request_id' : IDL.Vec(IDL.Nat8),
    'payout_operation_id' : IDL.Opt(IDL.Nat),
    'payout_ledger' : IDL.Opt(IDL.Principal),
    'payment_block_index' : IDL.Opt(IDL.Nat64),
    'payout_block_index' : IDL.Opt(IDL.Nat64),
    'caller' : IDL.Principal,
    'phase' : Vault215Diagnostic_SpLiquidationPhaseView,
    'payment_ledger' : IDL.Principal,
  });
  const Vault215Diagnostic_TransferError = IDL.Variant({
    'GenericError' : IDL.Record({
      'message' : IDL.Text,
      'error_code' : IDL.Nat,
    }),
    'TemporarilyUnavailable' : IDL.Null,
    'BadBurn' : IDL.Record({ 'min_burn_amount' : IDL.Nat }),
    'Duplicate' : IDL.Record({ 'duplicate_of' : IDL.Nat }),
    'BadFee' : IDL.Record({ 'expected_fee' : IDL.Nat }),
    'CreatedInFuture' : IDL.Record({ 'ledger_time' : IDL.Nat64 }),
    'TooOld' : IDL.Null,
    'InsufficientFunds' : IDL.Record({ 'balance' : IDL.Nat }),
  });
  const Vault215Diagnostic_TransferFromError = IDL.Variant({
    'GenericError' : IDL.Record({
      'message' : IDL.Text,
      'error_code' : IDL.Nat,
    }),
    'TemporarilyUnavailable' : IDL.Null,
    'InsufficientAllowance' : IDL.Record({ 'allowance' : IDL.Nat }),
    'BadBurn' : IDL.Record({ 'min_burn_amount' : IDL.Nat }),
    'Duplicate' : IDL.Record({ 'duplicate_of' : IDL.Nat }),
    'BadFee' : IDL.Record({ 'expected_fee' : IDL.Nat }),
    'CreatedInFuture' : IDL.Record({ 'ledger_time' : IDL.Nat64 }),
    'TooOld' : IDL.Null,
    'InsufficientFunds' : IDL.Record({ 'balance' : IDL.Nat }),
  });
  const Vault215Diagnostic_ProtocolError = IDL.Variant({
    'GenericError' : IDL.Text,
    'TemporarilyUnavailable' : IDL.Text,
    'TransferError' : Vault215Diagnostic_TransferError,
    'AlreadyProcessing' : IDL.Null,
    'NotLowestCR' : IDL.Null,
    'SupplyInvariantHalted' : IDL.Null,
    'EvmAuth' : IDL.Text,
    'AnonymousCallerNotAllowed' : IDL.Null,
    'ChainAdmin' : IDL.Text,
    'AmountTooLow' : IDL.Record({ 'minimum_amount' : IDL.Nat64 }),
    'TransferFromError' : IDL.Tuple(
      Vault215Diagnostic_TransferFromError,
      IDL.Nat64,
    ),
    'CallerNotOwner' : IDL.Null,
  });
  const Vault215Diagnostic_Result_26 = IDL.Variant({
    'Ok' : IDL.Vec(Vault215Diagnostic_Vault215SpLiquidationDiagnostic),
    'Err' : Vault215Diagnostic_ProtocolError,
  });
  const Result_26 = IDL.Variant({ 'Ok' : IDL.Float64, 'Err' : ProtocolError });
  const AddMarginRecovery = IDL.Record({
    'payout_operation_id' : IDL.Nat,
    'block_index' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'amount' : IDL.Nat64,
  });
  const VaultOperationResult = IDL.Variant({
    'AddMargin' : IDL.Record({
      'block_index' : IDL.Nat64,
      'vault_id' : IDL.Nat64,
    }),
    'OpenVault' : IDL.Record({
      'block_index' : IDL.Nat64,
      'vault_id' : IDL.Nat64,
    }),
    'OpenVaultAndBorrow' : IDL.Record({
      'failure' : IDL.Opt(IDL.Text),
      'block_index' : IDL.Nat64,
      'vault_id' : IDL.Nat64,
      'borrowed' : IDL.Bool,
    }),
  });
  const VaultCollateralPullPhase = IDL.Variant({
    'SafeNoEffect' : IDL.Record({ 'message' : IDL.Text }),
    'Prepared' : IDL.Null,
    'VaultCredited' : IDL.Record({ 'block_index' : IDL.Nat64 }),
    'PullConfirmed' : IDL.Record({ 'block_index' : IDL.Nat64 }),
    'Submitted' : IDL.Null,
    'Completed' : IDL.Record({ 'result' : VaultOperationResult }),
  });
  const VaultOperationView = IDL.Record({
    'request' : VaultCollateralPullRequest,
    'operation_id' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'recovery' : IDL.Opt(AddMarginRecovery),
    'phase' : VaultCollateralPullPhase,
    'confirmed_wide_block_index' : IDL.Opt(IDL.Nat),
  });
  const VaultOperationStatus = IDL.Record({
    'active' : IDL.Opt(VaultOperationView),
    'acknowledged_through' : IDL.Nat64,
  });
  const Result_27 = IDL.Variant({
    'Ok' : VaultOperationStatus,
    'Err' : ProtocolError,
  });
  const Result_28 = IDL.Variant({
    'Ok' : IDL.Vec(IDL.Principal),
    'Err' : ProtocolError,
  });
  const XrpVaultDepositAddress = IDL.Record({
    'custody_address' : IDL.Text,
    'network' : IDL.Text,
    'receipt_count' : IDL.Nat64,
    'opening_ledger_index' : IDL.Nat64,
    'receipt_limit' : IDL.Nat64,
  });
  const Result_29 = IDL.Variant({
    'Ok' : XrpVaultDepositAddress,
    'Err' : ProtocolError,
  });
  const CoverageStatus = IDL.Variant({
    'SnapshotDisagrees' : IDL.Record({ 'detail' : IDL.Text }),
    'Shortfall' : IDL.Record({ 'short_e8s' : IDL.Nat }),
    'Covered' : IDL.Null,
    'SnapshotMissing' : IDL.Null,
  });
  const CoverageReport = IDL.Record({
    'holder_backing_e8s' : IDL.Nat,
    'quarantined_e8s' : IDL.Nat,
    'status' : CoverageStatus,
    'snapshot_e8s' : IDL.Opt(IDL.Nat),
    'snapshot_ledger_index' : IDL.Opt(IDL.Nat32),
    'in_flight_e8s' : IDL.Nat,
    'h_e8s' : IDL.Nat,
    'o_e8s' : IDL.Nat,
    'escrow_balance_e8s' : IDL.Nat,
    'fee_surplus_required_e8s' : IDL.Nat,
    'surplus_e8s' : IDL.Nat,
    'required_e8s' : IDL.Nat,
    'buffer_e8s' : IDL.Nat,
    'd_e8s' : IDL.Nat,
    'ic_fee_reserve_e8s' : IDL.Nat,
    'r_e8s' : IDL.Nat,
  });
  const Result_30 = IDL.Variant({
    'Ok' : CoverageReport,
    'Err' : XrplIcusdError,
  });
  const QuarantinedReceiptView = IDL.Record({
    'at_ns' : IDL.Nat64,
    'ledger_index' : IDL.Nat32,
    'sender' : IDL.Text,
    'destination_tag' : IDL.Opt(IDL.Nat32),
    'tx_hash' : IDL.Text,
    'amount' : IDL.Text,
    'reason' : IDL.Text,
  });
  const Result_31 = IDL.Variant({
    'Ok' : IDL.Vec(QuarantinedReceiptView),
    'Err' : XrplIcusdError,
  });
  const Result_32 = IDL.Variant({ 'Ok' : IDL.Bool, 'Err' : ProtocolError });
  const HttpRequest = IDL.Record({
    'url' : IDL.Text,
    'method' : IDL.Text,
    'body' : IDL.Vec(IDL.Nat8),
    'headers' : IDL.Vec(IDL.Tuple(IDL.Text, IDL.Text)),
  });
  const HttpResponse_1 = IDL.Record({
    'body' : IDL.Vec(IDL.Nat8),
    'headers' : IDL.Vec(IDL.Tuple(IDL.Text, IDL.Text)),
    'status_code' : IDL.Nat16,
  });
  const StandardRecord = IDL.Record({ 'url' : IDL.Text, 'name' : IDL.Text });
  const ConsentMessageMetadata = IDL.Record({
    'utc_offset_minutes' : IDL.Opt(IDL.Int16),
    'language' : IDL.Text,
  });
  const DeviceSpec = IDL.Variant({
    'GenericDisplay' : IDL.Null,
    'LineDisplay' : IDL.Record({
      'characters_per_line' : IDL.Nat16,
      'lines_per_page' : IDL.Nat16,
    }),
  });
  const ConsentMessageSpec = IDL.Record({
    'metadata' : ConsentMessageMetadata,
    'device_spec' : IDL.Opt(DeviceSpec),
  });
  const ConsentMessageRequest = IDL.Record({
    'arg' : IDL.Vec(IDL.Nat8),
    'method' : IDL.Text,
    'user_preferences' : ConsentMessageSpec,
  });
  const LineDisplayPage = IDL.Record({ 'lines' : IDL.Vec(IDL.Text) });
  const ConsentMessage = IDL.Variant({
    'LineDisplayMessage' : IDL.Record({ 'pages' : IDL.Vec(LineDisplayPage) }),
    'GenericDisplayMessage' : IDL.Text,
  });
  const ConsentInfo = IDL.Record({
    'metadata' : ConsentMessageMetadata,
    'consent_message' : ConsentMessage,
  });
  const ErrorInfo = IDL.Record({ 'description' : IDL.Text });
  const Icrc21Error = IDL.Variant({
    'GenericError' : IDL.Record({
      'description' : IDL.Text,
      'error_code' : IDL.Nat64,
    }),
    'UnsupportedCanisterCall' : ErrorInfo,
    'ConsentMessageUnavailable' : ErrorInfo,
  });
  const Result_33 = IDL.Variant({ 'Ok' : ConsentInfo, 'Err' : Icrc21Error });
  const Icrc28TrustedOriginsResponse = IDL.Record({
    'trusted_origins' : IDL.Vec(IDL.Text),
  });
  const IssueFromCanonicalArg = IDL.Record({
    'request_nonce' : IDL.Vec(IDL.Nat8),
    'recipient' : IDL.Text,
    'network' : XrplNetwork,
    'amount_e8s' : IDL.Nat64,
  });
  const VaultArgWithToken = IDL.Record({
    'vault_id' : IDL.Nat64,
    'amount' : IDL.Nat64,
    'token_type' : StableTokenType,
  });
  const ChainVaultPage = IDL.Record({
    'done' : IDL.Bool,
    'vaults' : IDL.Vec(ChainVaultV1),
    'scanned_count' : IDL.Nat16,
    'next_start_after' : IDL.Opt(IDL.Nat64),
  });
  const ObserveRepaymentArg = IDL.Record({
    'operation_id' : IDL.Nat64,
    'tx_hash' : IDL.Text,
  });
  const Result_34 = IDL.Variant({ 'Ok' : ChainVaultV1, 'Err' : ProtocolError });
  const OpenVaultSuccess = IDL.Record({
    'block_index' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
  });
  const Result_35 = IDL.Variant({
    'Ok' : OpenVaultSuccess,
    'Err' : ProtocolError,
  });
  const OpenVaultAndBorrowV2Args = IDL.Record({
    'collateral_amount' : IDL.Nat64,
    'operation_id' : IDL.Nat64,
    'borrow_amount' : IDL.Nat64,
    'collateral_type' : IDL.Opt(IDL.Principal),
  });
  const OpenVaultV2Args = IDL.Record({
    'collateral_amount' : IDL.Nat64,
    'operation_id' : IDL.Nat64,
    'collateral_type' : IDL.Opt(IDL.Principal),
  });
  const XrpVaultOpenInfo = IDL.Record({
    'reserve_base_drops' : IDL.Nat64,
    'custody_address' : IDL.Text,
    'vault_id' : IDL.Nat64,
  });
  const Result_36 = IDL.Variant({
    'Ok' : XrpVaultOpenInfo,
    'Err' : ProtocolError,
  });
  const OperatorPayoutRecoveryStatus = IDL.Variant({
    'NotHeld' : IDL.Null,
    'HeldForManualReview' : IDL.Null,
    'HeldAmbiguous' : IDL.Null,
    'RearmedAndAttempted' : IDL.Null,
    'HeldWithoutAbsenceProof' : IDL.Null,
    'HistoryScanInProgress' : IDL.Null,
    'HeldUnsupportedOrLegacy' : IDL.Null,
    'Settled' : IDL.Null,
  });
  const Result_37 = IDL.Variant({
    'Ok' : OperatorPayoutRecoveryStatus,
    'Err' : ProtocolError,
  });
  const LegacySpBurnCompensationIdentity = IDL.Record({
    'destination' : Account,
    'source' : Account,
    'created_at_time_ns' : IDL.Nat64,
    'memo' : IDL.Vec(IDL.Nat8),
    'vault_id' : IDL.Nat64,
    'amount_e8s' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'op_nonce' : IDL.Nat,
  });
  const Result_38 = IDL.Variant({
    'Ok' : LegacySpBurnCompensationIdentity,
    'Err' : ProtocolError,
  });
  const PreparedRedemptionOffer = IDL.Record({
    'queue' : RedemptionQueue,
    'quote' : Result_21,
  });
  const RedemptionOfferRefreshError = IDL.Variant({
    'CandidateLimitExceeded' : IDL.Record({ 'max_candidates' : IDL.Nat64 }),
    'RefreshCooldown' : IDL.Record({ 'retry_after_ns' : IDL.Nat64 }),
    'RefreshInProgress' : IDL.Record({ 'retry_after_ns' : IDL.Nat64 }),
    'RefreshUnavailable' : IDL.Record({
      'message' : IDL.Text,
      'retry_after_ns' : IDL.Nat64,
    }),
  });
  const Result_39 = IDL.Variant({
    'Ok' : PreparedRedemptionOffer,
    'Err' : RedemptionOfferRefreshError,
  });
  const PrepareNicpRedemption = IDL.Record({
    'expected_owner' : IDL.Principal,
    'max_debt_e8s' : IDL.Nat64,
    'expected_nicp_e8s' : IDL.Nat64,
  });
  const PrepareRepaymentArg = IDL.Record({
    'request_nonce' : IDL.Vec(IDL.Nat8),
    'top_up_operation' : IDL.Opt(IDL.Nat64),
    'network' : XrplNetwork,
    'vault_id' : IDL.Nat64,
    'payer' : IDL.Text,
    'max_e8s' : IDL.Nat64,
    'full_close' : IDL.Bool,
  });
  const RepaymentIntentView = IDL.Record({
    'payment_json' : IDL.Text,
    'quote_time_ns' : IDL.Nat64,
    'network' : XrplNetwork,
    'operation_id' : IDL.Nat64,
    'destination_tag' : IDL.Nat32,
    'issuer' : IDL.Text,
    'currency' : IDL.Text,
    'payer' : IDL.Text,
    'max_e8s' : IDL.Nat64,
  });
  const Result_40 = IDL.Variant({
    'Ok' : RepaymentIntentView,
    'Err' : XrplIcusdError,
  });
  const ChainSupplyReconciliation = IDL.Record({
    'recorded_supply_e8s' : IDL.Nat,
    'pending_chain_burn_e8s' : IDL.Nat,
    'reserve_backing_e8s' : IDL.Nat,
    'gap_e8s' : IDL.Int,
    'reserve_usdc_native' : IDL.Nat,
    'unbacked_excess' : IDL.Bool,
    'finalized_block' : IDL.Nat64,
    'in_flight_mint_e8s' : IDL.Nat,
    'chain_id' : IDL.Nat32,
    'onchain_total_supply_e8s' : IDL.Nat,
  });
  const Result_41 = IDL.Variant({
    'Ok' : ChainSupplyReconciliation,
    'Err' : ProtocolError,
  });
  const Result_42 = IDL.Variant({ 'Ok' : CkSolIcpPayment, 'Err' : IDL.Text });
  const Result_43 = IDL.Variant({
    'Ok' : ThreeUsdRepaymentReceipt,
    'Err' : ProtocolError,
  });
  const Result_44 = IDL.Variant({
    'Ok' : QuarantinedReceiptView,
    'Err' : XrplIcusdError,
  });
  const RedeemQuotedRequest = IDL.Record({
    'amount_e8s' : IDL.Nat64,
    'expected_collateral_type' : IDL.Principal,
    'min_net_collateral_raw' : IDL.Nat64,
  });
  const RedemptionPayoutStatus = IDL.Variant({ 'Queued' : IDL.Null });
  const RedemptionResult = IDL.Record({
    'decimals' : IDL.Nat8,
    'icusd_block_index' : IDL.Nat64,
    'net_collateral_raw' : IDL.Nat64,
    'payout_status' : RedemptionPayoutStatus,
    'fee_paid_e8s' : IDL.Nat64,
    'collateral_type' : IDL.Principal,
    'symbol' : IDL.Text,
  });
  const Result_45 = IDL.Variant({
    'Ok' : RedemptionResult,
    'Err' : RedemptionError,
  });
  const ReserveRedemptionResult = IDL.Record({
    'icusd_block_index' : IDL.Nat64,
    'stable_token_used' : IDL.Principal,
    'vault_spillover_amount' : IDL.Nat64,
    'fee_amount' : IDL.Nat64,
    'stable_amount_sent' : IDL.Nat64,
  });
  const Result_46 = IDL.Variant({
    'Ok' : ReserveRedemptionResult,
    'Err' : ProtocolError,
  });
  const ChainHotWalletBalanceRefresh = IDL.Record({
    'refreshed_at_ns' : IDL.Nat64,
    'chain_id' : IDL.Nat32,
    'balance_e18' : IDL.Nat,
  });
  const Result_47 = IDL.Variant({
    'Ok' : ChainHotWalletBalanceRefresh,
    'Err' : ProtocolError,
  });
  const SpBurnRefundReceipt = IDL.Record({
    'refund_memo' : IDL.Vec(IDL.Nat8),
    'recipient' : IDL.Principal,
    'vault_id' : IDL.Nat64,
    'amount_e8s' : IDL.Nat64,
    'burn_block_index' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'refund_block_index' : IDL.Nat64,
    'refund_created_at_time' : IDL.Nat64,
  });
  const Result_48 = IDL.Variant({
    'Ok' : SpBurnRefundReceipt,
    'Err' : ProtocolError,
  });
  const GasStrategy = IDL.Variant({
    'NotApplicable' : IDL.Null,
    'SolanaPriorityFee' : IDL.Record({ 'lamports_per_cu_ceiling' : IDL.Nat64 }),
    'EvmEip1559' : IDL.Record({
      'max_fee_gwei_ceiling' : IDL.Nat64,
      'max_priority_fee_gwei' : IDL.Nat64,
    }),
    'EvmLegacy' : IDL.Record({ 'gas_price_gwei_ceiling' : IDL.Nat64 }),
  });
  const RegisterChainArg = IDL.Record({
    'rpc_endpoints' : IDL.Vec(IDL.Text),
    'gas_strategy' : GasStrategy,
    'finality_depth' : IDL.Nat32,
    'chain_native_decimals' : IDL.Nat8,
    'display_name' : IDL.Text,
    'chain_id' : IDL.Nat32,
    'min_quorum_providers' : IDL.Opt(IDL.Nat32),
  });
  const RepayAndCloseSuccess = IDL.Record({
    'collateral_return_block_index' : IDL.Opt(IDL.Nat64),
    'repay_block_index' : IDL.Nat64,
  });
  const Result_49 = IDL.Variant({
    'Ok' : RepayAndCloseSuccess,
    'Err' : ProtocolError,
  });
  const ThreeUsdRepaymentArg = IDL.Record({
    'max_three_usd_e8s' : IDL.Nat64,
    'operation_id' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'min_debt_reduction_e8s' : IDL.Nat64,
  });
  const ResolveClaimArg = IDL.Record({
    'action' : ClaimAction,
    'operation_id' : IDL.Nat64,
  });
  const Result_50 = IDL.Variant({
    'Ok' : ThreeUsdReserveIngressV2StatusView,
    'Err' : ProtocolError,
  });
  const AttemptStatus = IDL.Variant({
    'Prepared' : IDL.Null,
    'FailedOnLedger' : IDL.Record({ 'result' : IDL.Text }),
    'Submitted' : IDL.Null,
    'Quarantined' : IDL.Record({ 'reason' : IDL.Text }),
    'Validated' : IDL.Record({ 'ledger_index' : IDL.Nat32 }),
    'Signed' : IDL.Null,
    'Expired' : IDL.Record({ 'validated_ledger' : IDL.Nat32 }),
  });
  const IssuerSetupStatus = IDL.Record({
    'issuer_address' : IDL.Opt(IDL.Text),
    'note' : IDL.Opt(IDL.Text),
    'setup' : IssuerSetupState,
    'attempt_status' : IDL.Opt(AttemptStatus),
  });
  const Result_51 = IDL.Variant({
    'Ok' : IssuerSetupStatus,
    'Err' : XrplIcusdError,
  });
  const UpdateChainConfigArg = IDL.Record({
    'rpc_endpoints' : IDL.Opt(IDL.Vec(IDL.Text)),
    'gas_strategy' : IDL.Opt(GasStrategy),
    'finality_depth' : IDL.Opt(IDL.Nat32),
    'display_name' : IDL.Opt(IDL.Text),
    'min_quorum_providers' : IDL.Opt(IDL.Opt(IDL.Nat32)),
  });
  const SetPausesArg = IDL.Record({
    'settlement_paused' : IDL.Opt(IDL.Bool),
    'issuance_paused' : IDL.Opt(IDL.Bool),
  });
  const BurnSettlementProofArg = IDL.Record({
    'log_index' : IDL.Nat64,
    'expected_burner' : IDL.Opt(IDL.Text),
    'tx_hash' : IDL.Text,
  });
  const ReserveSettlementProofArg = IDL.Record({
    'expected_burner' : IDL.Opt(IDL.Text),
    'burn_tx_hash' : IDL.Text,
    'burn_log_index' : IDL.Nat64,
    'reserve_tx_hash' : IDL.Text,
    'reserve_transfer_log_index' : IDL.Nat64,
  });
  const Result_52 = IDL.Variant({
    'Ok' : IDL.Vec(IDL.Nat8),
    'Err' : ProtocolError,
  });
  const SpLiquidationPayoutTuple = IDL.Record({
    'destination' : Account,
    'source' : Account,
    'created_at_time_ns' : IDL.Nat64,
    'memo' : IDL.Vec(IDL.Nat8),
    'amount_raw' : IDL.Nat64,
    'ledger_fee_raw' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'op_nonce' : IDL.Nat,
    'gross_raw' : IDL.Nat64,
  });
  const SpLiquidationPhaseView = IDL.Variant({
    'PaymentConfirmed' : IDL.Null,
    'PayoutSettled' : IDL.Null,
    'PaymentNoEffect' : IDL.Null,
    'Prepared' : IDL.Null,
    'PayoutSubmitted' : IDL.Null,
    'PaymentSubmitted' : IDL.Null,
    'PayoutNoEffect' : IDL.Null,
    'Cancelled' : IDL.Null,
    'DebtCommitted' : IDL.Null,
  });
  const SpLiquidationPayment = IDL.Variant({
    'Icusd' : IDL.Null,
    'Ckusdc' : IDL.Null,
    'Ckusdt' : IDL.Null,
  });
  const SpLiquidationPaymentTuple = IDL.Record({
    'destination' : Account,
    'source' : Account,
    'created_at_time_ns' : IDL.Nat64,
    'memo' : IDL.Vec(IDL.Nat8),
    'amount_raw' : IDL.Nat64,
    'ledger_fee_raw' : IDL.Nat64,
    'ledger' : IDL.Principal,
    'op_nonce' : IDL.Nat,
  });
  const SpLiquidationReceipt = IDL.Record({
    'request_id' : IDL.Vec(IDL.Nat8),
    'payout_tuple' : IDL.Opt(SpLiquidationPayoutTuple),
    'payout_operation_id' : IDL.Opt(IDL.Nat),
    'collateral_price_e8s' : IDL.Nat64,
    'collateral_gross_raw' : IDL.Nat64,
    'pull_fee_raw' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'payment_block_index' : IDL.Opt(IDL.Nat64),
    'payout_block_index' : IDL.Opt(IDL.Nat64),
    'payout_net_raw' : IDL.Opt(IDL.Nat64),
    'collateral_price_decimal' : IDL.Vec(IDL.Nat8),
    'surcharge_raw' : IDL.Nat64,
    'principal_raw' : IDL.Nat64,
    'phase' : SpLiquidationPhaseView,
    'collateral_ledger' : IDL.Principal,
    'collateral_net_raw' : IDL.Nat64,
    'gross_payment_raw' : IDL.Nat64,
    'payment' : SpLiquidationPayment,
    'payment_tuple' : SpLiquidationPaymentTuple,
    'collateral_payout_net_raw' : IDL.Nat64,
    'debt_e8s' : IDL.Nat64,
  });
  const Result_53 = IDL.Variant({
    'Ok' : SpLiquidationReceipt,
    'Err' : ProtocolError,
  });
  const SpLiquidationRequest = IDL.Record({
    'request_id' : IDL.Vec(IDL.Nat8),
    'max_gross_raw' : IDL.Nat64,
    'max_debt_e8s' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'payment' : SpLiquidationPayment,
  });
  const Result_54 = IDL.Variant({
    'Ok' : StabilityPoolLiquidationResult,
    'Err' : ProtocolError,
  });
  const ChainStabilityPoolLiquidationResult = IDL.Record({
    'collateral_price_e8s' : IDL.Nat64,
    'liquidated_debt_e8s' : IDL.Nat,
    'collateral_received_native' : IDL.Nat,
    'block_index' : IDL.Nat64,
    'claim_id' : IDL.Nat64,
    'custody_address' : IDL.Text,
    'vault_id' : IDL.Nat64,
    'chain_id' : IDL.Nat32,
    'success' : IDL.Bool,
  });
  const Result_55 = IDL.Variant({
    'Ok' : ChainStabilityPoolLiquidationResult,
    'Err' : ProtocolError,
  });
  const XrpSpPayoutAllocation = IDL.Record({
    'claimant' : IDL.Principal,
    'destination_tag' : IDL.Opt(IDL.Nat32),
    'payout_address' : IDL.Text,
    'drops' : IDL.Nat64,
  });
  const XrpSpAbsorbRequest = IDL.Record({
    'vault_id' : IDL.Nat64,
    'allocations' : IDL.Vec(XrpSpPayoutAllocation),
    'icusd_burned_e8s' : IDL.Nat64,
    'proof' : SpWritedownProof,
  });
  const XrpSpPayoutClaim = IDL.Record({
    'claim_id' : IDL.Nat64,
    'claimant' : IDL.Principal,
    'destination_tag' : IDL.Opt(IDL.Nat32),
    'payout_address' : IDL.Text,
    'drops' : IDL.Nat64,
  });
  const XrpSpAbsorbResult = IDL.Record({
    'collateral_price_e8s' : IDL.Nat64,
    'liquidated_debt_e8s' : IDL.Nat64,
    'block_index' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'payout_claims' : IDL.Vec(XrpSpPayoutClaim),
    'collateral_received_drops' : IDL.Nat64,
    'success' : IDL.Bool,
  });
  const Result_56 = IDL.Variant({
    'Ok' : XrpSpAbsorbResult,
    'Err' : ProtocolError,
  });
  const XrpSpAbsorbPreflight = IDL.Record({
    'collateral_price_e8s' : IDL.Nat64,
    'icusd_burn_e8s' : IDL.Nat64,
    'vault_id' : IDL.Nat64,
    'collateral_received_drops' : IDL.Nat64,
    'expires_at_ns' : IDL.Nat64,
  });
  const Result_57 = IDL.Variant({
    'Ok' : XrpSpAbsorbPreflight,
    'Err' : ProtocolError,
  });
  const XrpSpAbsorbStatus = IDL.Variant({
    'ConsumedWithoutResult' : IDL.Null,
    'Unseen' : IDL.Null,
    'Accepted' : XrpSpAbsorbResult,
    'RefundJournaled' : IDL.Null,
  });
  const Result_58 = IDL.Variant({
    'Ok' : XrpSpAbsorbStatus,
    'Err' : ProtocolError,
  });
  const Result_59 = IDL.Variant({ 'Ok' : IDL.Nat64, 'Err' : IDL.Text });
  const Result_60 = IDL.Variant({ 'Ok' : IDL.Nat32, 'Err' : ProtocolError });
  const Result_61 = IDL.Variant({ 'Ok' : Account, 'Err' : XrplIcusdError });
  return IDL.Service({
    'ack_vault_operation' : IDL.Func([VaultOperationIdArg], [Result], []),
    'acknowledge_three_usd_reserve_v2_client' : IDL.Func([], [Result_1], []),
    'add_collateral_token' : IDL.Func([AddCollateralArg], [Result_1], []),
    'add_margin_to_vault' : IDL.Func([VaultArg], [Result], []),
    'add_margin_to_vault_v2' : IDL.Func([AddMarginV2Args], [Result], []),
    'add_margin_with_deposit' : IDL.Func([IDL.Nat64], [Result], []),
    'admin_correct_vault_collateral' : IDL.Func(
        [IDL.Nat64, IDL.Nat64, IDL.Text],
        [Result_1],
        [],
      ),
    'admin_correct_vault_debts' : IDL.Func(
        [IDL.Vec(VaultDebtCorrection)],
        [Result_2],
        [],
      ),
    'admin_get_reserve_redemption_status' : IDL.Func([], [Result_3], ['query']),
    'admin_mint_icusd' : IDL.Func(
        [IDL.Nat64, IDL.Principal, IDL.Text],
        [Result],
        [],
      ),
    'admin_quarantine_xrp_claim' : IDL.Func(
        [IDL.Nat64, IDL.Text],
        [Result_1],
        [],
      ),
    'admin_reconcile_reserve_redemption' : IDL.Func(
        [IDL.Nat, IDL.Opt(IDL.Nat64)],
        [Result_1],
        [],
      ),
    'admin_resolve_stuck_claim' : IDL.Func(
        [IDL.Nat64, IDL.Bool],
        [Result_1],
        [],
      ),
    'admin_resolve_xrp_claim' : IDL.Func(
        [IDL.Nat64, XrpClaimResolution],
        [Result_1],
        [],
      ),
    'admin_sweep_to_treasury' : IDL.Func([IDL.Text], [Result], []),
    'advance_pending_borrow_mint_recovery' : IDL.Func(
        [IDL.Nat64],
        [Result_1],
        [],
      ),
    'advance_pending_treasury_interest_mint_recovery' : IDL.Func(
        [IDL.Nat],
        [Result_1],
        [],
      ),
    'advance_pending_treasury_stable_transfer_recovery' : IDL.Func(
        [IDL.Nat],
        [Result_1],
        [],
      ),
    'advance_vault51_nicp_redemption' : IDL.Func([], [Result_4], []),
    'backfill_collateral_symbols' : IDL.Func([], [Result_5], []),
    'bind_and_retry_missing_borrow_fee_treasury' : IDL.Func(
        [IDL.Nat],
        [Result_1],
        [],
      ),
    'borrow_chain_vault_evm' : IDL.Func(
        [VaultIntent, IDL.Vec(IDL.Nat8)],
        [Result_1],
        [],
      ),
    'borrow_from_vault' : IDL.Func([VaultArg], [Result_6], []),
    'borrow_to_xrpl' : IDL.Func([BorrowToXrplArg], [Result_7], []),
    'bot_cancel_liquidation' : IDL.Func([IDL.Nat64], [Result_1], []),
    'bot_claim_liquidation' : IDL.Func([IDL.Nat64], [Result_8], []),
    'bot_confirm_liquidation' : IDL.Func([IDL.Nat64], [Result_1], []),
    'bot_confirm_liquidation_with_proof' : IDL.Func(
        [BotPaymentProof],
        [Result_1],
        [],
      ),
    'bot_confirm_liquidation_with_proofs' : IDL.Func(
        [IDL.Vec(BotPaymentProof)],
        [Result_1],
        [],
      ),
    'bot_record_collateral_return_proof' : IDL.Func(
        [BotCollateralReturnProofArg],
        [Result_1],
        [],
      ),
    'bot_verify_liquidation_payment_proof' : IDL.Func(
        [BotPaymentProof],
        [Result_1],
        [],
      ),
    'cancel_vault_operation' : IDL.Func(
        [VaultOperationCancelArg],
        [Result],
        [],
      ),
    'cancel_xrp_pending_open' : IDL.Func([IDL.Nat64], [Result_1], []),
    'chain_has_active_settlement_op' : IDL.Func(
        [IDL.Nat32],
        [IDL.Bool],
        ['query'],
      ),
    'claim_chain_collateral' : IDL.Func(
        [IDL.Nat64, IDL.Principal, IDL.Nat, IDL.Text],
        [Result],
        [],
      ),
    'claim_cksol_cycle_refund' : IDL.Func([IDL.Nat64], [Result_9], []),
    'claim_liquidity_returns' : IDL.Func([], [Result], []),
    'clear_chain_bad_debt_circuit' : IDL.Func([IDL.Nat32], [Result_1], []),
    'clear_cksol_deposit' : IDL.Func([], [Result_10], []),
    'clear_invariant_halt' : IDL.Func([], [Result_1], []),
    'clear_liquidation_breaker' : IDL.Func([], [Result_1], []),
    'clear_reorg_halt' : IDL.Func([IDL.Nat32], [Result_1], []),
    'clear_stuck_operations' : IDL.Func([IDL.Opt(IDL.Principal)], [Result], []),
    'close_chain_vault' : IDL.Func([IDL.Nat64, IDL.Text], [Result_1], []),
    'close_chain_vault_evm' : IDL.Func(
        [VaultIntent, IDL.Vec(IDL.Nat8)],
        [Result_1],
        [],
      ),
    'close_solana_vault' : IDL.Func([IDL.Nat64, IDL.Text], [Result_1], []),
    'close_vault' : IDL.Func([IDL.Nat64], [Result_11], []),
    'coingecko_transform' : IDL.Func(
        [TransformArgs],
        [HttpResponse],
        ['query'],
      ),
    'configure_xrpl_icusd' : IDL.Func([ConfigureXrplIcusdArg], [Result_12], []),
    'confirm_xrp_deposit' : IDL.Func([IDL.Nat64], [Result], []),
    'confirm_xrp_vault_topup' : IDL.Func(
        [IDL.Nat64, IDL.Text, IDL.Opt(IDL.Nat64)],
        [Result],
        [],
      ),
    'cycle_manager_metrics' : IDL.Func(
        [],
        [IDL.Vec(CycleManagerMetric)],
        ['query'],
      ),
    'cycles_status' : IDL.Func([], [CycleManagerCyclesStatus], ['query']),
    'delete_chain' : IDL.Func([IDL.Nat32], [Result_1], []),
    'disable_chain' : IDL.Func([IDL.Nat32], [Result_1], []),
    'enable_bot_confirm_proof_requirement' : IDL.Func([], [Result_1], []),
    'enable_chain' : IDL.Func([IDL.Nat32], [Result_1], []),
    'enter_recovery_mode' : IDL.Func([], [Result_1], []),
    'execute_legacy_sp_burn_compensation' : IDL.Func([IDL.Nat64], [Result], []),
    'exit_recovery_mode' : IDL.Func([], [Result_1], []),
    'freeze_protocol' : IDL.Func([], [Result_1], []),
    'get_all_vaults' : IDL.Func([], [IDL.Vec(CandidVault)], ['query']),
    'get_amm1_canister' : IDL.Func([], [IDL.Opt(IDL.Principal)], ['query']),
    'get_amm1_donation_inspection_page' : IDL.Func(
        [IDL.Nat64, IDL.Opt(IDL.Nat16)],
        [Result_13],
        ['query'],
      ),
    'get_amm1_pool_id' : IDL.Func([], [IDL.Opt(IDL.Text)], ['query']),
    'get_borrowing_fee' : IDL.Func([], [IDL.Float64], ['query']),
    'get_bot_allowed_collateral_types' : IDL.Func(
        [],
        [IDL.Vec(IDL.Principal)],
        ['query'],
      ),
    'get_bot_claim_vault_ids' : IDL.Func([], [IDL.Vec(IDL.Nat64)], ['query']),
    'get_bot_cr_tolerance_bps' : IDL.Func([], [IDL.Nat64], ['query']),
    'get_bot_proof_audit_events' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result_14],
        ['query'],
      ),
    'get_bot_stats' : IDL.Func([], [BotStatsResponse], ['query']),
    'get_chain_bad_debt_circuit_status' : IDL.Func(
        [IDL.Nat32],
        [ChainBadDebtCircuitStatus],
        ['query'],
      ),
    'get_chain_debt_config' : IDL.Func(
        [IDL.Nat32],
        [IDL.Opt(ChainDebtConfigV1)],
        ['query'],
      ),
    'get_chain_interest_treasury_address' : IDL.Func(
        [IDL.Nat32],
        [Result_2],
        [],
      ),
    'get_chain_liquidatable_vaults' : IDL.Func(
        [IDL.Nat32],
        [IDL.Vec(ChainLiquidatableVault)],
        ['query'],
      ),
    'get_chain_liquidation_config' : IDL.Func(
        [IDL.Nat32],
        [IDL.Opt(ChainLiquidationConfigV1)],
        ['query'],
      ),
    'get_chain_public_launch_status' : IDL.Func(
        [IDL.Nat32],
        [ChainPublicLaunchStatus],
        ['query'],
      ),
    'get_chain_reserve_address' : IDL.Func([IDL.Nat32], [Result_2], []),
    'get_chain_reserves' : IDL.Func([IDL.Nat32], [Result_15], []),
    'get_chain_rpc_endpoint_set_digest' : IDL.Func(
        [IDL.Nat32],
        [Result_16],
        [],
      ),
    'get_chain_settlement_address' : IDL.Func([IDL.Nat32], [Result_2], []),
    'get_chain_vault' : IDL.Func(
        [IDL.Nat64],
        [IDL.Opt(ChainVaultV1)],
        ['query'],
      ),
    'get_chains_ecdsa_key_name' : IDL.Func([], [IDL.Text], ['query']),
    'get_cksol_deposit' : IDL.Func(
        [IDL.Principal],
        [IDL.Opt(CkSolRelayAttempt)],
        ['query'],
      ),
    'get_cksol_icp_payment' : IDL.Func(
        [IDL.Principal],
        [IDL.Opt(CkSolIcpPayment)],
        ['query'],
      ),
    'get_cksol_icp_terms' : IDL.Func([], [CkSolIcpTerms], ['query']),
    'get_cksol_payment' : IDL.Func(
        [IDL.Principal],
        [IDL.Opt(CkSolPayment)],
        ['query'],
      ),
    'get_cksol_payment_quote' : IDL.Func([], [CkSolPaymentQuote], ['query']),
    'get_cksol_relay_budget' : IDL.Func([], [IDL.Nat64], ['query']),
    'get_ckstable_repay_fee' : IDL.Func([], [IDL.Float64], ['query']),
    'get_collateral_config' : IDL.Func(
        [IDL.Principal],
        [IDL.Opt(CollateralConfig)],
        ['query'],
      ),
    'get_collateral_price_fetch_intervals' : IDL.Func(
        [],
        [IDL.Vec(IDL.Tuple(IDL.Principal, IDL.Nat64))],
        ['query'],
      ),
    'get_collateral_totals' : IDL.Func(
        [],
        [IDL.Vec(CollateralTotals)],
        ['query'],
      ),
    'get_consumed_writedown_proofs' : IDL.Func(
        [],
        [IDL.Vec(IDL.Tuple(LegacySpProofLedger, IDL.Nat64))],
        ['query'],
      ),
    'get_deposit_account' : IDL.Func(
        [IDL.Opt(IDL.Principal)],
        [Account],
        ['query'],
      ),
    'get_dust_liquidation_threshold' : IDL.Func([], [IDL.Nat64], ['query']),
    'get_effective_chain_debt_config' : IDL.Func(
        [IDL.Nat32],
        [IDL.Opt(ChainDebtConfigV1)],
        ['query'],
      ),
    'get_event_count' : IDL.Func([], [IDL.Nat64], ['query']),
    'get_event_timestamps' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [IDL.Vec(IDL.Nat64)],
        ['query'],
      ),
    'get_events' : IDL.Func([GetEventsArg], [IDL.Vec(Event)], ['query']),
    'get_events_by_principal' : IDL.Func(
        [IDL.Principal],
        [IDL.Vec(IDL.Tuple(IDL.Nat64, Event))],
        ['query'],
      ),
    'get_events_by_principal_paged' : IDL.Func(
        [IDL.Principal, IDL.Nat64, IDL.Nat64],
        [EventsByPrincipalPagedResponse],
        ['query'],
      ),
    'get_events_filtered' : IDL.Func(
        [GetEventsArg],
        [GetEventsFilteredResponse],
        ['query'],
      ),
    'get_events_forward_filtered' : IDL.Func(
        [IDL.Nat64, IDL.Nat64, IDL.Opt(IDL.Vec(EventTypeFilter))],
        [ForwardFilteredEventsResponse],
        ['query'],
      ),
    'get_evm_rpc_principal' : IDL.Func([], [EvmRpcPrincipalInfo], ['query']),
    'get_expected_evm_nonce' : IDL.Func(
        [IDL.Nat32, IDL.Text],
        [Result],
        ['query'],
      ),
    'get_fees' : IDL.Func([IDL.Nat64], [Fees], ['query']),
    'get_fees_for_collateral' : IDL.Func(
        [IDL.Principal, IDL.Nat64],
        [Fees],
        ['query'],
      ),
    'get_global_icusd_mint_cap' : IDL.Func([], [IDL.Nat64], ['query']),
    'get_global_icusd_supply' : IDL.Func([], [IDL.Nat], ['query']),
    'get_icp_usd_price_e8s' : IDL.Func([], [ProtocolStatusLite], ['query']),
    'get_icpswap_routing_enabled' : IDL.Func([], [IDL.Bool], ['query']),
    'get_interest_pool_share' : IDL.Func([], [IDL.Float64], ['query']),
    'get_interest_split' : IDL.Func([], [IDL.Vec(InterestSplitArg)], ['query']),
    'get_last_observed_block' : IDL.Func([IDL.Nat32], [IDL.Nat64], ['query']),
    'get_liquidatable_vaults' : IDL.Func([], [IDL.Vec(CandidVault)], ['query']),
    'get_liquidatable_vaults_page' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [VaultsPageResponse],
        ['query'],
      ),
    'get_liquidation_bonus' : IDL.Func([], [IDL.Float64], ['query']),
    'get_liquidation_frozen' : IDL.Func([], [IDL.Bool], ['query']),
    'get_liquidation_ordering_tolerance_bps' : IDL.Func(
        [],
        [IDL.Nat64],
        ['query'],
      ),
    'get_liquidation_protocol_share' : IDL.Func([], [IDL.Float64], ['query']),
    'get_liquidity_status' : IDL.Func(
        [IDL.Principal],
        [LiquidityStatus],
        ['query'],
      ),
    'get_manual_collateral_price' : IDL.Func(
        [IDL.Nat32, IDL.Text],
        [IDL.Opt(ManualPriceInfo)],
        ['query'],
      ),
    'get_min_icusd_amount' : IDL.Func([], [IDL.Nat64], ['query']),
    'get_my_liquidity_withdrawal_status' : IDL.Func(
        [],
        [IDL.Opt(LiquidityWithdrawStatus)],
        ['query'],
      ),
    'get_my_pending_borrow_fee_mints' : IDL.Func(
        [IDL.Opt(IDL.Nat), IDL.Nat16],
        [Result_17],
        ['query'],
      ),
    'get_my_pending_borrow_mints' : IDL.Func(
        [],
        [IDL.Vec(BorrowMintStatus)],
        ['query'],
      ),
    'get_my_pending_icusd_refunds' : IDL.Func(
        [],
        [IDL.Vec(PendingIcusdRefundView)],
        ['query'],
      ),
    'get_my_three_usd_repayment' : IDL.Func(
        [],
        [IDL.Opt(ThreeUsdRepaymentReceipt)],
        ['query'],
      ),
    'get_my_xrp_claims' : IDL.Func(
        [],
        [IDL.Vec(IDL.Tuple(IDL.Nat64, XrpClaim))],
        ['query'],
      ),
    'get_my_xrp_open_permit' : IDL.Func([], [IDL.Bool], ['query']),
    'get_my_xrp_pending_deposits' : IDL.Func(
        [],
        [IDL.Vec(IDL.Tuple(IDL.Nat64, XrpPendingDeposit))],
        ['query'],
      ),
    'get_my_xrpl_operations' : IDL.Func(
        [IDL.Opt(IDL.Nat64), IDL.Nat32],
        [OperationPage],
        ['query'],
      ),
    'get_nicp_redemption_claim' : IDL.Func(
        [],
        [IDL.Opt(NicpRedemptionClaim)],
        ['query'],
      ),
    'get_pending_3usd_refunds' : IDL.Func(
        [],
        [IDL.Vec(LegacyPendingThreeUsdRefund)],
        ['query'],
      ),
    'get_pending_amm1_donations_count' : IDL.Func([], [IDL.Nat64], ['query']),
    'get_pending_borrow_fee_mint_recovery_page' : IDL.Func(
        [IDL.Opt(IDL.Nat), IDL.Nat16],
        [Result_17],
        ['query'],
      ),
    'get_pending_chain_burn_aging' : IDL.Func(
        [],
        [IDL.Vec(PendingChainBurnAging)],
        ['query'],
      ),
    'get_pending_payouts' : IDL.Func(
        [IDL.Opt(IDL.Nat), IDL.Opt(IDL.Nat16)],
        [PendingPayoutPage],
        ['query'],
      ),
    'get_pending_stability_pool_interest_notification_count' : IDL.Func(
        [],
        [IDL.Nat64],
        ['query'],
      ),
    'get_pending_stability_pool_interest_notifications' : IDL.Func(
        [IDL.Opt(IDL.Nat64), IDL.Nat64],
        [Result_18],
        ['query'],
      ),
    'get_pending_treasury_interest_mint_recovery_page' : IDL.Func(
        [IDL.Opt(IDL.Nat), IDL.Nat16],
        [Result_19],
        ['query'],
      ),
    'get_pending_treasury_stable_transfer_recovery_page' : IDL.Func(
        [IDL.Opt(TreasuryStableTransferSource), IDL.Nat16],
        [Result_20],
        ['query'],
      ),
    'get_price_pusher_allowed' : IDL.Func(
        [],
        [IDL.Vec(IDL.Tuple(IDL.Nat32, IDL.Text))],
        ['query'],
      ),
    'get_price_pusher_principal' : IDL.Func(
        [],
        [IDL.Opt(IDL.Principal)],
        ['query'],
      ),
    'get_protocol_3usd_reserves' : IDL.Func([], [IDL.Nat64], ['query']),
    'get_protocol_config' : IDL.Func([], [ProtocolConfig], ['query']),
    'get_protocol_snapshots' : IDL.Func(
        [GetSnapshotsArg],
        [IDL.Vec(ProtocolSnapshot)],
        ['query'],
      ),
    'get_protocol_status' : IDL.Func([], [ProtocolStatus], ['query']),
    'get_recovery_cr_multiplier' : IDL.Func([], [IDL.Float64], ['query']),
    'get_recovery_target_cr' : IDL.Func([], [IDL.Float64], ['query']),
    'get_redemption_fee_ceiling' : IDL.Func([], [IDL.Float64], ['query']),
    'get_redemption_fee_floor' : IDL.Func([], [IDL.Float64], ['query']),
    'get_redemption_preview' : IDL.Func(
        [IDL.Nat64],
        [RedemptionPreview],
        ['query'],
      ),
    'get_redemption_queue' : IDL.Func([], [RedemptionQueue], ['query']),
    'get_redemption_quote' : IDL.Func([IDL.Nat64], [Result_21], ['query']),
    'get_redemption_rate' : IDL.Func([], [IDL.Float64], ['query']),
    'get_redemption_tier' : IDL.Func([IDL.Principal], [Result_22], ['query']),
    'get_reserve_balances' : IDL.Func([], [IDL.Vec(ReserveBalance)], ['query']),
    'get_reserve_redemption_fee' : IDL.Func([], [IDL.Float64], ['query']),
    'get_reserve_redemption_status' : IDL.Func(
        [],
        [IDL.Opt(ReserveRedemptionStatus)],
        ['query'],
      ),
    'get_reserve_redemptions_enabled' : IDL.Func([], [IDL.Bool], ['query']),
    'get_rmr_ceiling' : IDL.Func([], [IDL.Float64], ['query']),
    'get_rmr_ceiling_cr' : IDL.Func([], [IDL.Float64], ['query']),
    'get_rmr_floor' : IDL.Func([], [IDL.Float64], ['query']),
    'get_rmr_floor_cr' : IDL.Func([], [IDL.Float64], ['query']),
    'get_settlement_proof_ids' : IDL.Func(
        [IDL.Opt(IDL.Nat32)],
        [SettlementProofIds],
        ['query'],
      ),
    'get_snapshot_count' : IDL.Func([], [IDL.Nat64], ['query']),
    'get_sp_writedown_disabled' : IDL.Func([], [IDL.Bool], ['query']),
    'get_stability_pool_config' : IDL.Func(
        [],
        [StabilityPoolConfig],
        ['query'],
      ),
    'get_stability_pool_liquidate_with_reserves_v2_payout_candidate' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [IDL.Opt(ThreeUsdReserveCollateralPayout)],
        ['query'],
      ),
    'get_stability_pool_liquidate_with_reserves_v2_payout_operation_id' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [IDL.Opt(IDL.Nat)],
        ['query'],
      ),
    'get_stability_pool_liquidate_with_reserves_v2_status' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [ThreeUsdReserveIngressV2StatusView],
        ['query'],
      ),
    'get_stability_pool_liquidation_candidate' : IDL.Func(
        [IDL.Nat64],
        [IDL.Opt(LiquidatableVaultInfo)],
        ['query'],
      ),
    'get_stability_pool_principal' : IDL.Func(
        [],
        [IDL.Opt(IDL.Principal)],
        ['query'],
      ),
    'get_stable_token_enabled' : IDL.Func(
        [StableTokenType],
        [IDL.Bool],
        ['query'],
      ),
    'get_supply_audit' : IDL.Func([], [SupplyAudit], ['query']),
    'get_supported_collateral_types' : IDL.Func(
        [],
        [IDL.Vec(IDL.Tuple(IDL.Principal, CollateralStatus))],
        ['query'],
      ),
    'get_three_pool_canister' : IDL.Func(
        [],
        [IDL.Opt(IDL.Principal)],
        ['query'],
      ),
    'get_three_usd_repayment_quote' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result_23],
        [],
      ),
    'get_three_usd_reserve_ingress_enabled' : IDL.Func(
        [],
        [IDL.Bool],
        ['query'],
      ),
    'get_three_usd_reserve_inventory_page' : IDL.Func(
        [IDL.Opt(ThreeUsdReserveInventoryCursor), IDL.Nat16],
        [Result_24],
        ['query'],
      ),
    'get_treasury_principal' : IDL.Func(
        [],
        [IDL.Opt(IDL.Principal)],
        ['query'],
      ),
    'get_treasury_stats' : IDL.Func([], [TreasuryStats], ['query']),
    'get_unsupported_icrc_receipts' : IDL.Func([], [Result_25], ['query']),
    'get_vault215_sp_liquidation_diagnostic' : IDL.Func(
        [],
        [Vault215Diagnostic_Result_26],
        ['query'],
      ),
    'get_vault_count' : IDL.Func([], [IDL.Nat64], ['query']),
    'get_vault_history' : IDL.Func(
        [IDL.Nat64],
        [IDL.Vec(IDL.Tuple(IDL.Nat64, Event))],
        ['query'],
      ),
    'get_vault_history_paged' : IDL.Func(
        [IDL.Nat64, IDL.Nat64, IDL.Nat64],
        [GetEventsFilteredResponse],
        ['query'],
      ),
    'get_vault_interest_rate' : IDL.Func([IDL.Nat64], [Result_26], ['query']),
    'get_vault_operation_status' : IDL.Func([], [Result_27], ['query']),
    'get_vaults' : IDL.Func(
        [IDL.Opt(IDL.Principal)],
        [IDL.Vec(CandidVault)],
        ['query'],
      ),
    'get_vaults_page' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [VaultsPageResponse],
        ['query'],
      ),
    'get_xrp_claims' : IDL.Func(
        [],
        [IDL.Vec(IDL.Tuple(IDL.Nat64, XrpClaim))],
        ['query'],
      ),
    'get_xrp_open_permits' : IDL.Func([], [Result_28], ['query']),
    'get_xrp_pending_deposits' : IDL.Func(
        [],
        [IDL.Vec(IDL.Tuple(IDL.Nat64, XrpPendingDeposit))],
        ['query'],
      ),
    'get_xrp_quarantined_claims' : IDL.Func(
        [],
        [IDL.Vec(IDL.Tuple(IDL.Nat64, XrpClaim))],
        ['query'],
      ),
    'get_xrp_schnorr_key_name' : IDL.Func([], [IDL.Text], ['query']),
    'get_xrp_vault_deposit_address' : IDL.Func(
        [IDL.Nat64, IDL.Opt(IDL.Nat64)],
        [Result_29],
        [],
      ),
    'get_xrpl_icusd_config' : IDL.Func([], [PublicXrplIcusdConfig], ['query']),
    'get_xrpl_icusd_coverage' : IDL.Func([], [Result_30], []),
    'get_xrpl_overflow_evidence' : IDL.Func([], [Result_31], ['query']),
    'get_xrpl_quarantined_receipts' : IDL.Func([], [Result_31], ['query']),
    'grant_xrp_open_permit' : IDL.Func([IDL.Principal], [Result_32], []),
    'harvest_chain_interest' : IDL.Func([IDL.Nat32], [Result], []),
    'http_request' : IDL.Func([HttpRequest], [HttpResponse_1], ['query']),
    'icrc10_supported_standards' : IDL.Func(
        [],
        [IDL.Vec(StandardRecord)],
        ['query'],
      ),
    'icrc21_canister_call_consent_message' : IDL.Func(
        [ConsentMessageRequest],
        [Result_33],
        [],
      ),
    'icrc28_trusted_origins' : IDL.Func(
        [],
        [Icrc28TrustedOriginsResponse],
        ['query'],
      ),
    'issue_xrpl_from_canonical' : IDL.Func(
        [IssueFromCanonicalArg],
        [Result_7],
        [],
      ),
    'liquidate_chain_vault' : IDL.Func([IDL.Nat64], [Result], []),
    'liquidate_vault' : IDL.Func([IDL.Nat64], [Result_6], []),
    'liquidate_vault_partial' : IDL.Func([VaultArg], [Result_6], []),
    'liquidate_vault_partial_with_stable' : IDL.Func(
        [VaultArgWithToken],
        [Result_6],
        [],
      ),
    'list_chain_vaults' : IDL.Func(
        [IDL.Nat32],
        [IDL.Vec(ChainVaultV1)],
        ['query'],
      ),
    'list_chain_vaults_page' : IDL.Func(
        [IDL.Nat32, IDL.Opt(IDL.Nat64), IDL.Nat16],
        [ChainVaultPage],
        ['query'],
      ),
    'observe_xrpl_repayment' : IDL.Func([ObserveRepaymentArg], [Result_7], []),
    'open_chain_vault' : IDL.Func(
        [IDL.Nat32, IDL.Nat, IDL.Nat, IDL.Text],
        [Result],
        [],
      ),
    'open_chain_vault_evm' : IDL.Func(
        [VaultIntent, IDL.Vec(IDL.Nat8)],
        [Result],
        [],
      ),
    'open_solana_vault' : IDL.Func(
        [IDL.Nat, IDL.Nat, IDL.Text],
        [Result_34],
        [],
      ),
    'open_vault' : IDL.Func(
        [IDL.Nat64, IDL.Opt(IDL.Principal)],
        [Result_35],
        [],
      ),
    'open_vault_and_borrow' : IDL.Func(
        [IDL.Nat64, IDL.Nat64, IDL.Opt(IDL.Principal)],
        [Result_35],
        [],
      ),
    'open_vault_and_borrow_v2' : IDL.Func(
        [OpenVaultAndBorrowV2Args],
        [Result_35],
        [],
      ),
    'open_vault_v2' : IDL.Func([OpenVaultV2Args], [Result_35], []),
    'open_vault_with_deposit' : IDL.Func(
        [IDL.Nat64, IDL.Opt(IDL.Principal)],
        [Result_35],
        [],
      ),
    'open_xrp_vault' : IDL.Func([], [Result_36], []),
    'operator_recover_pending_payout' : IDL.Func([IDL.Nat], [Result_37], []),
    'partial_liquidate_vault' : IDL.Func([VaultArg], [Result_6], []),
    'partial_repay_to_vault' : IDL.Func([VaultArg], [Result], []),
    'prepare_legacy_sp_burn_compensation' : IDL.Func(
        [IDL.Nat64],
        [Result_38],
        [],
      ),
    'prepare_redemption_offer' : IDL.Func([IDL.Nat64], [Result_39], []),
    'prepare_vault51_nicp_redemption' : IDL.Func(
        [PrepareNicpRedemption],
        [Result_4],
        [],
      ),
    'prepare_xrpl_repayment' : IDL.Func([PrepareRepaymentArg], [Result_40], []),
    'provide_liquidity' : IDL.Func([IDL.Nat64], [Result], []),
    'rearm_unsent_legacy_three_usd_refund' : IDL.Func(
        [IDL.Nat],
        [Result_1],
        [],
      ),
    'rearm_unsent_v2_default_account_refund' : IDL.Func(
        [IDL.Nat],
        [Result_1],
        [],
      ),
    'reconcile_amm1_donation_mint_candidate_block' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result_1],
        [],
      ),
    'reconcile_chain_supply' : IDL.Func([IDL.Nat32], [Result_41], []),
    'reconcile_cksol_icp_funding_from_block' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result_42],
        [],
      ),
    'reconcile_held_sp_interest_receipt' : IDL.Func(
        [PendingStabilityPoolInterestNotification, IDL.Vec(IDL.Nat8)],
        [Result_32],
        [],
      ),
    'reconcile_legacy_three_usd_refund_candidate_block' : IDL.Func(
        [IDL.Nat, IDL.Nat64],
        [Result_1],
        [],
      ),
    'reconcile_liquidity_withdrawal_from_block' : IDL.Func(
        [IDL.Nat, IDL.Nat64],
        [Result],
        [],
      ),
    'reconcile_pending_borrow_fee_mint_from_block' : IDL.Func(
        [IDL.Nat, IDL.Nat64],
        [Result_1],
        [],
      ),
    'reconcile_pending_borrow_mint_from_block' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result_6],
        [],
      ),
    'reconcile_pending_treasury_interest_mint_from_block' : IDL.Func(
        [IDL.Nat, IDL.Nat64],
        [Result_1],
        [],
      ),
    'reconcile_reserve_redemption' : IDL.Func(
        [IDL.Opt(IDL.Nat64)],
        [Result_1],
        [],
      ),
    'reconcile_three_usd_repayment' : IDL.Func(
        [IDL.Nat64, IDL.Nat],
        [Result_43],
        [],
      ),
    'reconcile_three_usd_reserve_ingress_candidate_block' : IDL.Func(
        [IDL.Nat64, IDL.Nat64, IDL.Nat64],
        [Result_1],
        [],
      ),
    'reconcile_three_usd_reserve_v1_cutover' : IDL.Func(
        [IDL.Vec(IDL.Nat8)],
        [Result_1],
        [],
      ),
    'reconcile_v2_default_account_three_usd_refund_candidate_block' : IDL.Func(
        [IDL.Nat, IDL.Nat64],
        [Result_1],
        [],
      ),
    'reconcile_vault51_collateral_adoption' : IDL.Func(
        [IDL.Nat64],
        [Result_4],
        [],
      ),
    'reconcile_vault51_icp_payout' : IDL.Func([IDL.Nat64], [Result_4], []),
    'reconcile_vault_collateral_pull_from_block' : IDL.Func(
        [VaultOperationIdArg, IDL.Nat64],
        [Result_1],
        [],
      ),
    'reconcile_xrpl_borrow_mint' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result_7],
        [],
      ),
    'reconcile_xrpl_overflow_receipt' : IDL.Func([IDL.Text], [Result_44], []),
    'reconcile_xrpl_quarantined_receipt' : IDL.Func(
        [IDL.Text],
        [Result_44],
        [],
      ),
    'recover_cksol_deposit_id' : IDL.Func(
        [IDL.Principal, IDL.Nat64],
        [Result_10],
        [],
      ),
    'recover_pending_payout' : IDL.Func([IDL.Nat], [Result_32], []),
    'recover_pending_transfer' : IDL.Func([IDL.Nat64], [Result_32], []),
    'recover_stuck_chain_vault' : IDL.Func(
        [IDL.Nat32, IDL.Nat64],
        [Result_1],
        [],
      ),
    'redeem_collateral' : IDL.Func([IDL.Principal, IDL.Nat64], [Result_6], []),
    'redeem_icp' : IDL.Func([IDL.Nat64], [Result_6], []),
    'redeem_quoted' : IDL.Func([RedeemQuotedRequest], [Result_45], []),
    'redeem_reserves' : IDL.Func(
        [IDL.Nat64, IDL.Opt(IDL.Principal)],
        [Result_46],
        [],
      ),
    'refresh_chain_hot_wallet_balance' : IDL.Func([IDL.Nat32], [Result_47], []),
    'refresh_vault51_redemption_claim' : IDL.Func([], [Result_4], []),
    'refund_stability_pool_burn' : IDL.Func(
        [IDL.Nat64, IDL.Nat64, SpWritedownProof],
        [Result_48],
        [],
      ),
    'register_chain' : IDL.Func([RegisterChainArg], [Result_1], []),
    'register_ckdoge_collateral' : IDL.Func([], [Result_1], []),
    'register_cksol_collateral' : IDL.Func([], [Result_1], []),
    'register_xrp_collateral' : IDL.Func([], [Result_1], []),
    'repay_and_close_vault' : IDL.Func([VaultArg], [Result_49], []),
    'repay_to_vault' : IDL.Func([VaultArg], [Result], []),
    'repay_to_vault_with_stable' : IDL.Func([VaultArgWithToken], [Result], []),
    'repay_to_vault_with_three_usd' : IDL.Func(
        [ThreeUsdRepaymentArg],
        [Result_43],
        [],
      ),
    'reset_bot_budget' : IDL.Func([IDL.Nat64], [Result_1], []),
    'resolve_pending_treasury_stable_transfer' : IDL.Func(
        [IDL.Nat],
        [Result_1],
        [],
      ),
    'resolve_stuck_settlement_op' : IDL.Func(
        [IDL.Nat32, IDL.Nat64],
        [Result_1],
        [],
      ),
    'resolve_xrpl_claim' : IDL.Func([ResolveClaimArg], [Result_7], []),
    'resume_cksol_icp_payment' : IDL.Func([IDL.Nat64], [Result_42], []),
    'resume_xrpl_operation' : IDL.Func([IDL.Nat64], [Result_7], []),
    'retire_stability_pool_liquidate_with_reserves_v2' : IDL.Func(
        [IDL.Nat64, IDL.Nat64, IDL.Nat64, IDL.Nat64, IDL.Principal],
        [Result_50],
        [],
      ),
    'retry_pending_borrow_fee_mint' : IDL.Func([IDL.Nat], [Result_1], []),
    'retry_xrpl_fee_mint' : IDL.Func([IDL.Nat64], [Result_7], []),
    'revoke_xrp_open_permit' : IDL.Func([IDL.Principal], [Result_32], []),
    'run_xrpl_issuer_setup_step' : IDL.Func([], [Result_51], []),
    'set_amm1_canister' : IDL.Func([IDL.Principal], [Result_1], []),
    'set_amm1_pool_id' : IDL.Func([IDL.Text], [Result_1], []),
    'set_borrowing_fee' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_borrowing_fee_curve' : IDL.Func([IDL.Opt(IDL.Text)], [Result_1], []),
    'set_bot_allowed_collateral_types' : IDL.Func(
        [IDL.Vec(IDL.Principal)],
        [Result_1],
        [],
      ),
    'set_bot_cr_tolerance_bps' : IDL.Func([IDL.Nat64], [Result_1], []),
    'set_breaker_window_debt_ceiling_e8s' : IDL.Func(
        [IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_breaker_window_ns' : IDL.Func([IDL.Nat64], [Result_1], []),
    'set_burn_watch_poll_enabled' : IDL.Func(
        [IDL.Nat32, IDL.Bool],
        [Result_1],
        [],
      ),
    'set_chain_bad_debt_circuit_threshold' : IDL.Func(
        [IDL.Nat32, IDL.Opt(IDL.Nat)],
        [Result_1],
        [],
      ),
    'set_chain_config' : IDL.Func(
        [IDL.Nat32, UpdateChainConfigArg],
        [Result_1],
        [],
      ),
    'set_chain_contract' : IDL.Func([IDL.Nat32, IDL.Text], [Result_1], []),
    'set_chain_debt_config' : IDL.Func(
        [IDL.Nat32, ChainDebtConfigV1],
        [Result_1],
        [],
      ),
    'set_chain_interest_min_realize_e8s' : IDL.Func([IDL.Nat], [Result_1], []),
    'set_chain_interest_tick_interval_secs' : IDL.Func(
        [IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_chain_liquidation_config' : IDL.Func(
        [IDL.Nat32, ChainLiquidationConfigV1],
        [Result_1],
        [],
      ),
    'set_chains_ecdsa_key_name' : IDL.Func([IDL.Text], [Result_1], []),
    'set_check_vaults_alert_band_bps' : IDL.Func([IDL.Nat64], [Result_1], []),
    'set_check_vaults_full_sweep_every_n_ticks' : IDL.Func(
        [IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_cksol_icp_reserve' : IDL.Func([IDL.Nat64], [Result_10], []),
    'set_cksol_relay_budget' : IDL.Func([IDL.Nat64], [Result_10], []),
    'set_ckstable_repay_fee' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_collateral_borrow_threshold' : IDL.Func(
        [IDL.Principal, IDL.Float64],
        [Result_1],
        [],
      ),
    'set_collateral_borrowing_fee' : IDL.Func(
        [IDL.Principal, IDL.Float64],
        [Result_1],
        [],
      ),
    'set_collateral_debt_ceiling' : IDL.Func(
        [IDL.Principal, IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_collateral_display_color' : IDL.Func(
        [IDL.Principal, IDL.Opt(IDL.Text)],
        [Result_1],
        [],
      ),
    'set_collateral_ledger_fee' : IDL.Func(
        [IDL.Principal, IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_collateral_liquidation_bonus' : IDL.Func(
        [IDL.Principal, IDL.Float64],
        [Result_1],
        [],
      ),
    'set_collateral_liquidation_ratio' : IDL.Func(
        [IDL.Principal, IDL.Float64],
        [Result_1],
        [],
      ),
    'set_collateral_min_deposit' : IDL.Func(
        [IDL.Principal, IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_collateral_min_vault_debt' : IDL.Func(
        [IDL.Principal, IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_collateral_min_xrc_sources' : IDL.Func(
        [IDL.Principal, IDL.Opt(IDL.Nat32)],
        [Result_1],
        [],
      ),
    'set_collateral_price_fetch_interval_secs' : IDL.Func(
        [IDL.Principal, IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_collateral_redemption_fee_ceiling' : IDL.Func(
        [IDL.Principal, IDL.Float64],
        [Result_1],
        [],
      ),
    'set_collateral_redemption_fee_floor' : IDL.Func(
        [IDL.Principal, IDL.Float64],
        [Result_1],
        [],
      ),
    'set_collateral_status' : IDL.Func(
        [IDL.Principal, CollateralStatus],
        [Result_1],
        [],
      ),
    'set_deficit_readonly_threshold_e8s' : IDL.Func(
        [IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_deficit_repayment_fraction' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_dust_liquidation_threshold' : IDL.Func([IDL.Nat64], [Result_1], []),
    'set_evm_rpc_principal' : IDL.Func([IDL.Principal], [Result_1], []),
    'set_global_icusd_mint_cap' : IDL.Func([IDL.Nat64], [Result_1], []),
    'set_healthy_cr' : IDL.Func(
        [IDL.Principal, IDL.Opt(IDL.Float64)],
        [Result_1],
        [],
      ),
    'set_icpswap_routing_enabled' : IDL.Func([IDL.Bool], [Result_1], []),
    'set_interest_flush_threshold' : IDL.Func([IDL.Nat64], [Result_1], []),
    'set_interest_pool_share' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_interest_rate' : IDL.Func(
        [IDL.Principal, IDL.Float64],
        [Result_1],
        [],
      ),
    'set_interest_split' : IDL.Func(
        [IDL.Vec(InterestSplitArg)],
        [Result_1],
        [],
      ),
    'set_interest_treasury_tick_interval_secs' : IDL.Func(
        [IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_last_observed_block' : IDL.Func(
        [IDL.Nat32, IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_liquidation_bonus' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_liquidation_bot_config' : IDL.Func(
        [IDL.Principal, IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_liquidation_frozen' : IDL.Func([IDL.Bool], [Result_1], []),
    'set_liquidation_ordering_tolerance' : IDL.Func(
        [IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_liquidation_protocol_share' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_lst_haircut' : IDL.Func([IDL.Principal, IDL.Float64], [Result_1], []),
    'set_manual_collateral_price' : IDL.Func(
        [IDL.Nat32, IDL.Text, IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_min_icusd_amount' : IDL.Func([IDL.Nat64], [Result_1], []),
    'set_min_xrc_sources_used' : IDL.Func([IDL.Nat32], [Result_1], []),
    'set_observer_tick_interval_secs' : IDL.Func([IDL.Nat64], [Result_1], []),
    'set_price_pusher_principal' : IDL.Func(
        [IDL.Opt(IDL.Principal), IDL.Vec(IDL.Tuple(IDL.Nat32, IDL.Text))],
        [Result_1],
        [],
      ),
    'set_rate_curve_markers' : IDL.Func(
        [IDL.Opt(IDL.Principal), IDL.Vec(IDL.Tuple(IDL.Float64, IDL.Float64))],
        [Result_1],
        [],
      ),
    'set_recovery_cr_multiplier' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_recovery_parameters' : IDL.Func(
        [IDL.Principal, IDL.Opt(IDL.Float64), IDL.Opt(IDL.Float64)],
        [Result_1],
        [],
      ),
    'set_recovery_rate_curve' : IDL.Func(
        [IDL.Vec(IDL.Tuple(IDL.Text, IDL.Float64))],
        [Result_1],
        [],
      ),
    'set_recovery_target_cr' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_redemption_fee_ceiling' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_redemption_fee_floor' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_redemption_tier' : IDL.Func([IDL.Principal, IDL.Nat8], [Result_1], []),
    'set_reserve_redemption_fee' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_reserve_redemptions_enabled' : IDL.Func([IDL.Bool], [Result_1], []),
    'set_rmr_ceiling' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_rmr_ceiling_cr' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_rmr_floor' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_rmr_floor_cr' : IDL.Func([IDL.Float64], [Result_1], []),
    'set_settlement_tick_interval_secs' : IDL.Func([IDL.Nat64], [Result_1], []),
    'set_sol_rpc_principal' : IDL.Func([IDL.Principal], [Result_1], []),
    'set_solana_workers_enabled' : IDL.Func([IDL.Bool], [Result_1], []),
    'set_sp_writedown_disabled' : IDL.Func([IDL.Bool], [Result_1], []),
    'set_stability_pool_principal' : IDL.Func([IDL.Principal], [Result_1], []),
    'set_stable_ledger_principal' : IDL.Func(
        [StableTokenType, IDL.Principal],
        [Result_1],
        [],
      ),
    'set_stable_token_enabled' : IDL.Func(
        [StableTokenType, IDL.Bool],
        [Result_1],
        [],
      ),
    'set_three_pool_canister' : IDL.Func([IDL.Principal], [Result_1], []),
    'set_three_usd_reserve_ingress_enabled' : IDL.Func(
        [IDL.Bool],
        [Result_1],
        [],
      ),
    'set_treasury_principal' : IDL.Func([IDL.Principal], [Result_1], []),
    'set_vault_check_tick_interval_secs' : IDL.Func(
        [IDL.Nat64],
        [Result_1],
        [],
      ),
    'set_xrc_fetch_interval_secs' : IDL.Func([IDL.Nat64], [Result_1], []),
    'set_xrp_schnorr_key_name' : IDL.Func([IDL.Text], [Result_1], []),
    'set_xrpl_icusd_pauses' : IDL.Func([SetPausesArg], [Result_12], []),
    'settle_pending_chain_burn' : IDL.Func(
        [IDL.Nat32, IDL.Nat, IDL.Text],
        [Result_1],
        [],
      ),
    'settle_pending_chain_burn_with_proof' : IDL.Func(
        [IDL.Nat32, BurnSettlementProofArg],
        [Result_1],
        [],
      ),
    'settle_reserve_burn' : IDL.Func(
        [IDL.Nat32, IDL.Nat, IDL.Text],
        [Result_1],
        [],
      ),
    'settle_reserve_burn_with_proof' : IDL.Func(
        [IDL.Nat32, ReserveSettlementProofArg],
        [Result_1],
        [],
      ),
    'settle_xrp_claim' : IDL.Func([IDL.Nat64, IDL.Text], [Result_2], []),
    'settle_xrp_claim_with_tag' : IDL.Func(
        [IDL.Nat64, IDL.Text, IDL.Nat32],
        [Result_2],
        [],
      ),
    'solana_bootstrap_nonce' : IDL.Func([IDL.Opt(IDL.Text)], [Result_1], []),
    'solana_get_balance' : IDL.Func([IDL.Text], [Result], []),
    'solana_get_mint_supply' : IDL.Func([], [Result], []),
    'solana_settlement_address' : IDL.Func([], [Result_2], []),
    'solana_sign_test_transfer' : IDL.Func(
        [IDL.Text, IDL.Nat64],
        [Result_52],
        [],
      ),
    'stability_pool_cancel_liquidation' : IDL.Func(
        [IDL.Vec(IDL.Nat8)],
        [Result_53],
        [],
      ),
    'stability_pool_cancel_liquidation_bound' : IDL.Func(
        [SpLiquidationRequest, IDL.Principal],
        [Result_53],
        [],
      ),
    'stability_pool_execute_liquidation' : IDL.Func(
        [IDL.Vec(IDL.Nat8)],
        [Result_53],
        [],
      ),
    'stability_pool_liquidate' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result_54],
        [],
      ),
    'stability_pool_liquidate_chain_vault' : IDL.Func(
        [IDL.Nat64, IDL.Nat64, SpWritedownProof],
        [Result_55],
        [],
      ),
    'stability_pool_liquidate_debt_burned' : IDL.Func(
        [IDL.Nat64, IDL.Nat64, SpWritedownProof],
        [Result_54],
        [],
      ),
    'stability_pool_liquidate_with_reserves' : IDL.Func(
        [IDL.Nat64, IDL.Nat64, IDL.Nat64, IDL.Principal],
        [Result_54],
        [],
      ),
    'stability_pool_liquidate_with_reserves_v2' : IDL.Func(
        [IDL.Nat64, IDL.Nat64, IDL.Nat64, IDL.Nat64, IDL.Principal],
        [Result_54],
        [],
      ),
    'stability_pool_liquidate_xrp_vault' : IDL.Func(
        [XrpSpAbsorbRequest],
        [Result_56],
        [],
      ),
    'stability_pool_liquidation_status' : IDL.Func(
        [IDL.Vec(IDL.Nat8)],
        [Result_53],
        ['query'],
      ),
    'stability_pool_preflight_chain_absorb' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result_1],
        [],
      ),
    'stability_pool_preflight_xrp_absorb' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result_57],
        [],
      ),
    'stability_pool_prepare_liquidation' : IDL.Func(
        [SpLiquidationRequest],
        [Result_53],
        [],
      ),
    'stability_pool_reconcile_liquidation_payment' : IDL.Func(
        [IDL.Vec(IDL.Nat8), IDL.Nat64],
        [Result_53],
        [],
      ),
    'stability_pool_reconcile_liquidation_payout' : IDL.Func(
        [IDL.Vec(IDL.Nat8), IDL.Nat64],
        [Result_53],
        [],
      ),
    'stability_pool_reconcile_liquidation_protocol_fee' : IDL.Func(
        [IDL.Vec(IDL.Nat8), IDL.Nat64],
        [Result_53],
        [],
      ),
    'stability_pool_release_xrp_absorb_preflight' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result_32],
        [],
      ),
    'stability_pool_settle_xrp_claim' : IDL.Func(
        [IDL.Nat64, IDL.Principal, IDL.Text, IDL.Opt(IDL.Nat32)],
        [Result_2],
        [],
      ),
    'stability_pool_xrp_absorb_status' : IDL.Func(
        [XrpSpAbsorbRequest],
        [Result_58],
        [],
      ),
    'stability_pool_xrp_claim_outstanding' : IDL.Func(
        [IDL.Nat64, IDL.Principal],
        [Result_32],
        [],
      ),
    'start_cksol_deposit' : IDL.Func([], [Result_59], []),
    'start_cksol_deposit_paid' : IDL.Func(
        [IDL.Nat64, IDL.Nat64],
        [Result_9],
        [],
      ),
    'start_cksol_deposit_with_icp' : IDL.Func(
        [IDL.Nat64, IDL.Nat64, IDL.Nat64, IDL.Nat64, IDL.Nat64],
        [Result_42],
        [],
      ),
    'submit_burn_proof' : IDL.Func([IDL.Nat32, IDL.Text], [Result_60], []),
    'sweep_xrp_pending_open' : IDL.Func([IDL.Nat64], [Result_1], []),
    'unfreeze_protocol' : IDL.Func([], [Result_1], []),
    'update_collateral_config' : IDL.Func(
        [IDL.Principal, CollateralConfig],
        [Result_1],
        [],
      ),
    'verify_xrpl_icusd_minting_account' : IDL.Func([], [Result_61], []),
    'withdraw_and_close_vault' : IDL.Func([IDL.Nat64], [Result_11], []),
    'withdraw_chain_collateral' : IDL.Func(
        [IDL.Nat64, IDL.Nat, IDL.Text],
        [Result_1],
        [],
      ),
    'withdraw_chain_collateral_evm' : IDL.Func(
        [VaultIntent, IDL.Vec(IDL.Nat8)],
        [Result_1],
        [],
      ),
    'withdraw_collateral' : IDL.Func([IDL.Nat64], [Result], []),
    'withdraw_liquidity' : IDL.Func([IDL.Nat64], [Result], []),
    'withdraw_liquidity_with_id' : IDL.Func([IDL.Nat, IDL.Nat64], [Result], []),
    'withdraw_partial_collateral' : IDL.Func([VaultArg], [Result], []),
    'withdraw_solana_collateral' : IDL.Func(
        [IDL.Nat64, IDL.Nat, IDL.Text],
        [Result_1],
        [],
      ),
    'withdraw_vault51_settled_icp' : IDL.Func([], [Result_4], []),
    'xrp_balance' : IDL.Func([IDL.Text], [Result], []),
    'xrp_custody_address' : IDL.Func(
        [IDL.Principal, IDL.Nat64],
        [Result_2],
        [],
      ),
    'xrp_settlement_address' : IDL.Func([], [Result_2], []),
    'xrp_transform_account' : IDL.Func(
        [TransformArgs],
        [HttpResponse],
        ['query'],
      ),
    'xrp_transform_account_tx' : IDL.Func(
        [TransformArgs],
        [HttpResponse],
        ['query'],
      ),
    'xrp_transform_deposit_receipt' : IDL.Func(
        [TransformArgs],
        [HttpResponse],
        ['query'],
      ),
    'xrp_transform_fee' : IDL.Func([TransformArgs], [HttpResponse], ['query']),
    'xrp_transform_issued_tx' : IDL.Func(
        [TransformArgs],
        [HttpResponse],
        ['query'],
      ),
    'xrp_transform_issuer_account' : IDL.Func(
        [TransformArgs],
        [HttpResponse],
        ['query'],
      ),
    'xrp_transform_issuer_objects' : IDL.Func(
        [TransformArgs],
        [HttpResponse],
        ['query'],
      ),
    'xrp_transform_lines' : IDL.Func(
        [TransformArgs],
        [HttpResponse],
        ['query'],
      ),
    'xrp_transform_server' : IDL.Func(
        [TransformArgs],
        [HttpResponse],
        ['query'],
      ),
    'xrp_transform_server_info' : IDL.Func(
        [TransformArgs],
        [HttpResponse],
        ['query'],
      ),
    'xrp_transform_submit' : IDL.Func(
        [TransformArgs],
        [HttpResponse],
        ['query'],
      ),
    'xrp_transform_tx' : IDL.Func([TransformArgs], [HttpResponse], ['query']),
  });
};
export const init = ({ IDL }) => {
  const Mode = IDL.Variant({
    'ReadOnly' : IDL.Null,
    'GeneralAvailability' : IDL.Null,
    'Recovery' : IDL.Null,
  });
  const UpgradeArg = IDL.Record({
    'mode' : IDL.Opt(Mode),
    'description' : IDL.Opt(IDL.Text),
    'preserve_sp_liquidation_pause' : IDL.Opt(IDL.Bool),
  });
  const InitArg = IDL.Record({
    'ckusdc_ledger_principal' : IDL.Opt(IDL.Principal),
    'xrc_principal' : IDL.Principal,
    'icp_ledger_principal' : IDL.Principal,
    'fee_e8s' : IDL.Nat64,
    'ckusdt_ledger_principal' : IDL.Opt(IDL.Principal),
    'stability_pool_principal' : IDL.Opt(IDL.Principal),
    'treasury_principal' : IDL.Opt(IDL.Principal),
    'developer_principal' : IDL.Principal,
    'icusd_ledger_principal' : IDL.Principal,
  });
  const ProtocolArg = IDL.Variant({ 'Upgrade' : UpgradeArg, 'Init' : InitArg });
  return [ProtocolArg];
};
