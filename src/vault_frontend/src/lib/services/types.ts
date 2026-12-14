import type { Principal } from '@dfinity/principal';

const E8S = 100_000_000;

// Liquidity provider status
export interface LiquidityStatus {
  liquidityProvided: number;
  totalLiquidityProvided: number;
  liquidityPoolShare: number;
  availableLiquidityReward: number;
}

// Fee information returned by the protocol
export interface FeesInfo {
  borrowingFee: number;
  redemptionFee: number;
}

// Results from vault operations
export interface VaultOperationResult {
  success: boolean;
  /** Do not retry approval or liquidation until the original outcome is reconciled. */
  manualLiquidationNeedsReview?: boolean;
  vaultId?: number;
  error?: string;
  blockIndex?: number;
  feePaid?: number;
  /** Exact native XRP claim ID from the collateral-return leg of a withdrawal or liquidation. */
  xrpClaimId?: string;
  message?: string;
  /** Confirmed top-up retained as a recovery liability; never a credited deposit or refund delivery. */
  collateralRecovery?: {
    vaultId: string; blockIndex: string; amountRaw: string;
    ledger: string; payoutOperationId: string;
  };
  /**
   * The icUSD debt the backend actually cleared (human icUSD), when the
   * backend populates `debt_liquidated_e8s` on this result. Authoritative —
   * prefer this over a client-side prediction for user-facing messages.
   * `undefined` on operations/paths that don't return it.
   */
  debtLiquidatedIcusd?: number;
  /**
   * True when the underlying signer (Oisy) returned a false-negative `_arr`
   * error but on-chain verification confirmed the operation actually landed.
   * Callers can surface a softer toast ("Submitted, refresh to confirm").
   * `blockIndex` and `feePaid` are unavailable in this case because the
   * normal response carrying them was never delivered.
   */
  oisyResilient?: boolean;
  /** Redemption output accepted into the ledger-send queue. This is not proof of delivery. */
  redemption?: QueuedRedemptionReceipt;
  /** The signer returned no result even though the icUSD debit was observed. */
  ambiguous?: boolean;
  /**
   * A bound repayment reached the ledger approval dispatch before failing or
   * noticing a stale wallet session. The allowance may have changed even when
   * the backend repayment itself was never dispatched.
   */
  approvalMayHaveMutated?: boolean;
}

export interface QueuedRedemptionReceipt {
  collateralType: string;
  symbol: string;
  decimals: number;
  netCollateralRaw: bigint;
  payoutStatus: string | Record<string, unknown>;
}

export interface VaultHistoryEvent {
  type: string;
  timestamp: number;
  amount: number;
  details: Record<string, any>;
}

export interface UserBalances {
  icp: number;
  icusd: number;
}

// Fees returned to the frontend
export interface FeesDTO {
  borrowingFee: number;
  redemptionFee: number;
}

// Vault as returned to the frontend
export interface NicpRedemptionClaimDTO {
  stage: string;
  icpAmount: number;
  withdrawalId?: string;
  releasePending?: boolean;
  releaseBlock?: string;
}

export interface VaultDTO {
  nicpRedemptionClaim?: NicpRedemptionClaimDTO;
  vaultId: number;
  owner: string;
  icpMargin: number;              // Kept for backward compat (same as collateralAmount for ICP)
  borrowedIcusd: number;
  timestamp?: number;
  // Multi-collateral fields
  collateralType: string;         // Principal text of collateral token's ledger
  collateralAmount: number;       // Human-readable (divided by decimals)
  collateralSymbol: string;       // "ICP", "ckETH", "ckBTC", etc.
  collateralDecimals: number;     // 8 for ICP, 18 for ckETH, etc.
  accruedInterest: number;        // Accumulated interest in e8s
}

/**
 * Interface for CandidVault as returned by the backend.
 * Matches the regenerated Candid declarations.
 */
export interface CandidVault {
  vault_id: number;
  owner: string;
  borrowed_icusd_amount: number;
  icp_margin_amount: number;        // Kept for backward compat
  collateral_amount: number;        // Raw amount in token's native precision
  collateral_type: string;          // Principal text of collateral token's ledger
  accrued_interest: number;         // Accumulated interest in e8s
}

// Liquidity status as returned to the frontend
export interface LiquidityStatusDTO {
  liquidity_provided: bigint;
  total_liquidity_provided: bigint;
  liquidity_pool_share: number;
  available_liquidity_reward: bigint;
  total_available_returns: bigint;
}

// Alias for compatibility with existing code
export type Vault = VaultDTO;

export interface ProtocolStatusDTO {
  mode: any;
  totalIcpMargin: number;
  totalIcusdBorrowed: number;
  /** Protocol-wide icUSD mint cap, human icUSD (0 when unset/unavailable). */
  globalIcusdMintCap: number;
  lastIcpRate: number;
  lastIcpTimestamp: number;
  totalCollateralRatio: number;
  liquidationBonus: number;
  recoveryTargetCr: number;
  recoveryModeThreshold: number;
  recoveryCrMultiplier: number;
  /**
   * Global admin `dust_liquidation_threshold_e8s`, human icUSD. Below this debt
   * a liquidatable vault is always repaid in full by the backend, regardless
   * of the amount argument sent. Defaults to 1 icUSD when the backend doesn't
   * return the field yet (see QueryOperations.getProtocolStatus).
   */
  dustLiquidationThresholdIcusd: number;
  reserveRedemptionsEnabled: boolean;
  reserveRedemptionFee: number;
  ckstableRepayFee: number;
  minIcusdAmount: number;
  weightedAverageInterestRate: number;
  interestPoolShare: number;
  borrowingFeeCurveResolved: [number, number][];
  perCollateralInterest: CollateralInterestInfoDTO[];
  perCollateralRateCurves: PerCollateralRateCurveDTO[];
  interestSplit: InterestSplitEntryDTO[];
}

export interface InterestSplitEntryDTO {
  destination: string;  // "stability_pool", "treasury", "three_pool"
  bps: number;
}

export interface PerCollateralRateCurveDTO {
  collateralType: string;  // Principal text
  baseRate: number;
  markers: [number, number][];  // (cr_level, multiplier) pairs
}

export interface CollateralInterestInfoDTO {
  collateralType: string;  // Principal text
  totalDebtE8s: number;
  weightedInterestRate: number;
}

// Reserve redemption result from backend
export interface ReserveRedemptionResult {
  icusdBlockIndex: number;
  stableAmountSent: number;    // in e6s (ckStable native units)
  feeAmount: number;           // in icUSD e8s
  stableTokenUsed: string;     // principal text of the ledger used
  vaultSpilloverAmount: number; // icUSD e8s that spilled over to vault redemptions
}

// Reserve balance for a given ckStable token
export interface ReserveBalance {
  ledger: string;   // principal text
  balance: number;  // raw native units (e6s for ckStable)
  symbol: string;
}

export type ProtocolStatus = ProtocolStatusDTO;

export interface EnhancedVault {
  vaultId: number;
  owner: string;
  icpMargin: number;
  borrowedIcusd: number;
  timestamp: number;
  lastUpdated: number;
  collateralRatio?: number;
  collateralValueUSD?: number;
  maxBorrowable?: number;
  status?: 'healthy' | 'warning' | 'danger';
  // Multi-collateral fields
  collateralType: string;
  collateralAmount: number;
  collateralSymbol: string;
  collateralDecimals: number;
}

// Per-collateral configuration from backend CollateralConfig
export interface CollateralInfo {
  lstHaircut?: number;
  principal: string;            // Ledger canister principal (text)
  symbol: string;               // "ICP", "ckETH", "ckBTC"
  decimals: number;             // 8 for ICP, 18 for ckETH, etc.
  ledgerCanisterId: string;     // Same as principal for ICRC-1 tokens
  price: number;                // Current USD price
  priceTimestamp: number;       // When price was last updated
  minimumCr: number;            // borrow_threshold_ratio
  liquidationCr: number;        // liquidation_ratio
  borrowingFee: number;         // One-time fee at mint
  liquidationBonus: number;
  recoveryTargetCr: number;
  interestRateApr: number;      // Annual interest rate (0.0 = 0%)
  debtCeiling: number;          // In ICUSD e8s
  minVaultDebt: number;         // Dust threshold in ICUSD e8s
  minCollateralDeposit: number; // Minimum collateral in native units
  ledgerFee: number;            // Transfer fee in native units
  color: string;                // UI badge color
  status: string;               // "Active", "Paused", "Frozen", etc.
  custodyKind?: 'IcrcLedger' | 'NativeXrp'; // How the collateral is custodied; NativeXrp = off-chain XRPL via threshold Ed25519 (no real ICRC ledger)
}
