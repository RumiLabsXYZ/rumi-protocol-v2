// Import types from declarations
import type {
  _SERVICE,
  Vault as CanisterVault,
  ProtocolStatus as CanisterProtocolStatus,
  LiquidityStatus as CanisterLiquidityStatus,
  Fees,
  SuccessWithFee,
  ProtocolError,
  OpenVaultSuccess,
} from '$declarations/rumi_protocol_backend/rumi_protocol_backend.did';

import { ApiClient} from './protocol/apiClient';
import { QueryOperations } from './protocol/queryOperations';
import { walletOperations, StaleActionSessionError } from './protocol/walletOperations';
import type { ActionBoundContext } from './protocol/walletOperations';
import type {
  BoundActionOutcomeKind,
  BoundOpenVaultAndBorrowResult,
  BoundBorrowFromVaultResult,
} from './protocol/apiClient';

export { StaleActionSessionError };
export type {
  ActionBoundContext,
  BoundActionOutcomeKind,
  BoundOpenVaultAndBorrowResult,
  BoundBorrowFromVaultResult,
};


// Constants from backend
const E8S = 100_000_000;
const MIN_ICP_AMOUNT = 100_000; // 0.001 ICP
const MIN_ICUSD_AMOUNT = 100_000_000; // 1 icUSD (reduced from 5)
/**
 * Protocol Service provides a consolidated API to interact with the protocol canister
 * This is the main entry point that delegates to specialized modules
 */
export class ProtocolService {
  // API Client utility methods
  static isAlreadyProcessingError = ApiClient.isAlreadyProcessingError;
  static isStaleProcessingState = ApiClient.isStaleProcessingState;

  // Query Operations - direct pass-through to QueryOperations for read-only operations
  static getProtocolStatus = QueryOperations.getProtocolStatus;
  static getICPPrice = QueryOperations.getICPPrice;
  static getFees = QueryOperations.getFees;
  static getPendingTransfers = QueryOperations.getPendingTransfers;
  static triggerPendingTransfers = ApiClient.triggerPendingTransfers;

  // Vault Operations - these go through ProtocolManager for proper error handling and queuing
  static openVault = ApiClient.openVault;
  static openVaultAndBorrow = ApiClient.openVaultAndBorrow;
  static openVaultAndBorrowBound = ApiClient.openVaultAndBorrowBound;
  static getUserVaults = ApiClient.getUserVaults;
  static getMyPendingBorrowMintsBound = ApiClient.getMyPendingBorrowMintsBound;
  static getVaultById = ApiClient.getVaultById;
  static borrowFromVault = ApiClient.borrowFromVault;
  static borrowFromVaultBound = ApiClient.borrowFromVaultBound;
  static withdrawPartialCollateralBound = ApiClient.withdrawPartialCollateralBound;
  static withdrawCollateralAndCloseVaultBound = ApiClient.withdrawCollateralAndCloseVaultBound;
  static retryPendingBorrowMintBound = ApiClient.retryPendingBorrowMintBound;
  static reconcilePendingBorrowMintFromBlockBound = ApiClient.reconcilePendingBorrowMintFromBlockBound;
  static addMarginToVault = ApiClient.addMarginToVault;
  static addMarginToVaultBound = ApiClient.addMarginToVaultBound;
  static repayToVault = ApiClient.repayToVault;
  static repayToVaultBound = ApiClient.repayToVaultBound;
  static partialRepayToVault = ApiClient.repayToVault;
  static repayAndCloseVault = ApiClient.repayAndCloseVault;
  static repayAndCloseVaultBound = ApiClient.repayAndCloseVaultBound;
  static repayToVaultWithStableBound = ApiClient.repayToVaultWithStableBound;
  static getThreeUsdRepaymentQuote = ApiClient.getThreeUsdRepaymentQuote;
  static getMyThreeUsdRepaymentBound = ApiClient.getMyThreeUsdRepaymentBound;
  static repayToVaultWithThreeUsdBound = ApiClient.repayToVaultWithThreeUsdBound;
  static reconcileThreeUsdRepaymentBound = ApiClient.reconcileThreeUsdRepaymentBound;

  static closeVault = ApiClient.closeVault;
  static getVaultHistory = ApiClient.getVaultHistory;
  static getVaultInterestRate = ApiClient.getVaultInterestRate;
  static redeemIcp = ApiClient.redeemIcp;
  static redeemCollateral = ApiClient.redeemCollateral;
  static redeemReserves = ApiClient.redeemReserves;
  static getRedemptionQueue = ApiClient.getRedemptionQueue;
  static getRedemptionQuote = ApiClient.getRedemptionQuote;
  static getRedemptionPreview = ApiClient.getRedemptionPreview;
  static prepareRedemptionOffer = ApiClient.prepareRedemptionOffer;
  static getRedemptionPreflight = ApiClient.getRedemptionPreflight;
  static redeemQuoted = ApiClient.redeemQuoted;
  static getReserveBalances = ApiClient.getReserveBalances;
  static withdrawCollateral = ApiClient.withdrawCollateral;
  static withdrawPartialCollateral = ApiClient.withdrawPartialCollateral;

  // Liquidity Operations - these go through ProtocolManager for proper error handling and queuing
  static getLiquidityStatus = ApiClient.getLiquidityStatus;
  static provideLiquidity = ApiClient.provideLiquidity;
  static withdrawLiquidity = ApiClient.withdrawLiquidity;
  static claimLiquidityReturns = ApiClient.claimLiquidityReturns;
  static withdrawCollateralAndCloseVault = ApiClient.withdrawCollateralAndCloseVault;
  static liquidate_vault = ApiClient.liquidateVault;
  static partialLiquidateVault = ApiClient.liquidateVaultPartial;
  static partialLiquidateVaultWithStable = ApiClient.liquidateVaultPartialWithStable;
  static getLiquidatableVaults = ApiClient.getLiquidatableVaults;
  static getAllVaults = ApiClient.getAllVaults;



  // Wallet Operations
  static checkIcpAllowance = walletOperations.checkIcpAllowance;
  static checkIcusdAllowance = walletOperations.checkIcusdAllowance;
  static approveIcusdTransfer = walletOperations.approveIcusdTransfer;
  static approveIcpTransfer = walletOperations.approveIcpTransfer;
  static resetWalletSignerState = walletOperations.resetWalletSignerState;

  // Multi-collateral wallet operations
  static approveCollateralTransfer = walletOperations.approveCollateralTransfer;
  static checkCollateralAllowance = walletOperations.checkCollateralAllowance;

  // Multi-collateral queries
  static getSupportedCollateralTypes = QueryOperations.getSupportedCollateralTypes;
  static getCollateralConfig = QueryOperations.getCollateralConfig;

}


/**
 * Public singleton for more convenient access
 */
export const protocolService = {
  // Query methods
  getProtocolStatus: ProtocolService.getProtocolStatus,
  getFees: ProtocolService.getFees,
  getICPPrice: ProtocolService.getICPPrice,
  getPendingTransfers: ProtocolService.getPendingTransfers,
  triggerPendingTransfers: ProtocolService.triggerPendingTransfers,
  
  // Vault operations
  openVault: ProtocolService.openVault,
  openVaultAndBorrow: ProtocolService.openVaultAndBorrow,
  openVaultAndBorrowBound: ProtocolService.openVaultAndBorrowBound,
  getUserVaults: ProtocolService.getUserVaults,
  getMyPendingBorrowMintsBound: ProtocolService.getMyPendingBorrowMintsBound,
  borrowFromVault: ProtocolService.borrowFromVault,
  borrowFromVaultBound: ProtocolService.borrowFromVaultBound,
  withdrawPartialCollateralBound: ProtocolService.withdrawPartialCollateralBound,
  withdrawCollateralAndCloseVaultBound: ProtocolService.withdrawCollateralAndCloseVaultBound,
  retryPendingBorrowMintBound: ProtocolService.retryPendingBorrowMintBound,
  reconcilePendingBorrowMintFromBlockBound: ProtocolService.reconcilePendingBorrowMintFromBlockBound,
  addMarginToVault: ProtocolService.addMarginToVault,
  addMarginToVaultBound: ProtocolService.addMarginToVaultBound,
  repayToVault: ProtocolService.repayToVault,
  repayToVaultBound: ProtocolService.repayToVaultBound,
  closeVault: ProtocolService.closeVault,
  getVaultHistory: ProtocolService.getVaultHistory,
  redeemIcp: ProtocolService.redeemIcp,
  redeemCollateral: ProtocolService.redeemCollateral,
  redeemReserves: ProtocolService.redeemReserves,
  getRedemptionQueue: ProtocolService.getRedemptionQueue,
  getRedemptionQuote: ProtocolService.getRedemptionQuote,
  getRedemptionPreview: ProtocolService.getRedemptionPreview,
  prepareRedemptionOffer: ProtocolService.prepareRedemptionOffer,
  getRedemptionPreflight: ProtocolService.getRedemptionPreflight,
  redeemQuoted: ProtocolService.redeemQuoted,
  getReserveBalances: ProtocolService.getReserveBalances,
  getLiquidityStatus: ProtocolService.getLiquidityStatus,
  provideLiquidity: ProtocolService.provideLiquidity,
  withdrawLiquidity: ProtocolService.withdrawLiquidity,
  claimLiquidityReturns: ProtocolService.claimLiquidityReturns,
  withdrawCollateral: ProtocolService.withdrawCollateral,
  withdrawPartialCollateral: ProtocolService.withdrawPartialCollateral,
  getVaultById: ProtocolService.getVaultById,
  getLiquidatableVaults: ProtocolService.getLiquidatableVaults,
  getAllVaults: ProtocolService.getAllVaults,
  liquidateVault: ProtocolService.liquidate_vault,
  partialLiquidateVault: ProtocolService.partialLiquidateVault,
  partialLiquidateVaultWithStable: ProtocolService.partialLiquidateVaultWithStable,

  // Add the new combined operation to the public API
  withdrawCollateralAndCloseVault: ProtocolService.withdrawCollateralAndCloseVault,
  repayAndCloseVault: ProtocolService.repayAndCloseVault,
  repayAndCloseVaultBound: ProtocolService.repayAndCloseVaultBound,
  repayToVaultWithStableBound: ProtocolService.repayToVaultWithStableBound,
  getThreeUsdRepaymentQuote: ProtocolService.getThreeUsdRepaymentQuote,
  getMyThreeUsdRepaymentBound: ProtocolService.getMyThreeUsdRepaymentBound,
  repayToVaultWithThreeUsdBound: ProtocolService.repayToVaultWithThreeUsdBound,
  reconcileThreeUsdRepaymentBound: ProtocolService.reconcileThreeUsdRepaymentBound,


  // Wallet operations
  approveIcpTransfer: ProtocolService.approveIcpTransfer,
  resetWalletSignerState: ProtocolService.resetWalletSignerState,
  checkIcpAllowance: ProtocolService.checkIcpAllowance,
  checkIcusdAllowance: ProtocolService.checkIcusdAllowance,
  approveIcusdTransfer: ProtocolService.approveIcusdTransfer,
  
  // Multi-collateral wallet operations
  approveCollateralTransfer: ProtocolService.approveCollateralTransfer,
  checkCollateralAllowance: ProtocolService.checkCollateralAllowance,

  // Multi-collateral queries
  getSupportedCollateralTypes: ProtocolService.getSupportedCollateralTypes,
  getCollateralConfig: ProtocolService.getCollateralConfig,

  // Error helpers
  isAlreadyProcessingError: ProtocolService.isAlreadyProcessingError,
  isStaleProcessingState: ProtocolService.isStaleProcessingState,
};
