import { MIN_REPAY_E8S } from '../../utils/repayLimits';
import { decodeNicpClaim } from '../../utils/nicpClaim';
import { Actor, HttpAgent } from '@dfinity/agent';
import { Principal } from '@dfinity/principal';
import { BigIntUtils } from '../../utils/bigintUtils';
import { friendlyBorrowCapError } from '../../utils/borrowLimits';
import { idlFactory as rumi_backendIDL } from '$declarations/rumi_protocol_backend/rumi_protocol_backend.did.js';
import { idlFactory as icp_ledgerIDL } from '$declarations/icp_ledger/icp_ledger.did.js';
import { idlFactory as icusd_ledgerIDL } from '$declarations/icusd_ledger/icusd_ledger.did.js';
import { idlFactory as treasuryIDL } from '$declarations/rumi_treasury/rumi_treasury.did.js';
import { CANISTER_IDS, CONFIG, LOCAL_CANISTER_IDS  } from '../../config';
import { walletStore } from '../../stores/wallet';
import type {
    _SERVICE,
    Vault as CanisterVault,
    ProtocolStatus as CanisterProtocolStatus,
    LiquidityStatus as CanisterLiquidityStatus,
    Fees,
    SuccessWithFee,
    ProtocolError,
    OpenVaultSuccess,
    BorrowMintStatus,
    LiquidityWithdrawStatus
  } from '$declarations/rumi_protocol_backend/rumi_protocol_backend.did.js';
import {
  walletOperations,
  isOisyWallet,
  largeApprovalExpiry,
  assertActionBoundContextCurrent,
  captureActionBoundContext,
  StaleActionSessionError,
  type ActionBoundContext,
} from './walletOperations';
import { pnp } from '../pnp';
import { createOisyActor } from '../oisySigner';
import { beginSwapOisyAction as beginOwnedOisyAction, OisySwapOwnerMismatchError, isOisySenderMismatch } from '../swapOisySigner';
import { manualLiquidationReview, holdManualLiquidation, clearManualLiquidationHold, MANUAL_LIQUIDATION_REVIEW } from '../manualLiquidationGuard';
import { getRepaymentOisySignerAgent } from '../repaymentOisySigner';
import {
  readThreeUsdRepayment, saveThreeUsdRepayment, clearThreeUsdRepayment,
  prepareThreeUsdRepayment, validateThreeUsdQuote, isThreeUsdReceiptFinal,
  type SavedThreeUsdRepayment, type ThreeUsdRepaymentQuote, type ThreeUsdRepaymentReceipt,
} from '../threeUsdRepayment';
import { get } from 'svelte/store';
import { QueryOperations } from './queryOperations';
import { currentWalletType, walletSessionGeneration, WALLET_TYPES } from '../auth';
import { permissionManager } from '../PermissionManager';
import type {
  VaultDTO,
  VaultOperationResult,
  FeesDTO,
  LiquidityStatusDTO,
  CandidVault
} from '../types';
import type {
  RedemptionQueue,
  RedemptionPreview,
  RedemptionQuoteResult,
  RedemptionOfferRefreshResult,
  RedemptionQuotedRequest,
  RedemptionResultVariant,
  AcceptedRedemptionOffer,
} from '$lib/utils/redemptionPreview';
import { acceptedRedemptionOfferTermsAreCurrent } from '$lib/utils/redemptionPreview';
import { RequestDeduplicator } from '../RequestDeduplicator';
import { collateralStore } from '$lib/stores/collateralStore';
import {
  callWithOisyFalseNegativeGuard,
  isOisyArrFalseNegative,
  isOisyLandedSentinel,
} from './oisyResilience';
import {
  warmRawSnapshots,
  warmRawSnapshot,
  warmRawVaultIds,
  getRawSnapshot,
  getRawVaultIds,
  clearRawSnapshots,
} from './rawSnapshotCache';
import { TokenService } from '../tokenService';
import { rememberXrpWithdrawal } from '$lib/services/xrpWithdrawalReceipts';
import { isNativeXrpPrincipal, mapLiquidationSuccessWithFee } from '../xrpPayoutHelpers';
import {
  runVaultPullOperation,
  recoverSubmittedVaultPullFromBlock,
  hasCompatibleVaultPullIntent,
  normalizeVaultPullStatus,
  heldVaultPullRecovery,
  acknowledgeHeldVaultPullRecovery,
  inspectVaultPullRecovery,
  cancelSavedVaultPullOperation,
  resumeSavedVaultPullOperation,
  type VaultPullRecoverySnapshot,
  type VaultPullIntent,
  type VaultPullRequest,
  type VaultPullView,
  type VaultPullAdapter,
} from './vaultOperationJournal';



// Constants from backend
export const E8S = 100_000_000;
// Paired with backend exact-receipt credit or held collateral recovery.
const isVaultAddMarginV2Enabled = (): boolean => true;
const NAT64_MAX = 18_446_744_073_709_551_615n;

/** Parse an icUSD decimal string into exact e8s without passing through Number. */
export function parseIcusdAmountToE8s(amount: string): bigint {
  if (typeof amount !== 'string' || !/^(?:\d+(?:\.\d{0,8})?|\.\d{1,8})$/.test(amount)) {
    throw new Error('Enter an icUSD amount with up to 8 decimal places');
  }
  const [whole = '0', fraction = ''] = amount.split('.');
  const wholeDigits = whole.replace(/^0+/, '') || '0';
  if (wholeDigits.length > 12) throw new Error('Amount exceeds the maximum supported icUSD amount');
  const e8s = BigInt(wholeDigits) * 100_000_000n + BigInt((fraction + '00000000').slice(0, 8));
  if (e8s > NAT64_MAX) throw new Error('Amount exceeds the maximum supported icUSD amount');
  return e8s;
}

export let MIN_ICUSD_AMOUNT = 10_000_000; // 0.10 icUSD default; updated from protocol status

/** Update the minimum icUSD amount from protocol status (called after fetching status). */
export function updateMinIcusdAmount(amountE8s: number) {
  if (amountE8s > 0) MIN_ICUSD_AMOUNT = amountE8s;
}
// CRITICAL CHANGE: Set this to false to use real data from the backend
export const USE_MOCK_DATA = false;

// Create anonymous agent using CONFIG values
const anonymousAgent = new HttpAgent({ host: CONFIG.host });
if (CONFIG.isLocal) {
  // Only fetch root key in local development to avoid warnings
  anonymousAgent.fetchRootKey().catch(err => {
    console.error("Failed to fetch root key:", err);
  });
}

// Create anonymous actor for public endpoints that don't require authentication
export const publicActor = Actor.createActor<_SERVICE>(rumi_backendIDL as any, {
  agent: anonymousAgent,
  canisterId: CONFIG.currentCanisterId
});

// The same Candid nat64 is an ICRC transfer block or a native XRP claim ID,
// depending on the vault's collateral. Only the collateral-return leg identifies a claim.
function recordWithdrawalClaim(
  ctx: ActionBoundContext,
  vaultId: number | bigint,
  collateralType: string | undefined,
  returnId: bigint | undefined,
  drops?: bigint,
): string | undefined {
  if (!isNativeXrpPrincipal(collateralType) || returnId === undefined || !ctx.assertCurrent()) return;
  const xrpClaimId = returnId.toString();
  const id = Number(vaultId);
  if (Number.isSafeInteger(id)) rememberXrpWithdrawal(ctx.expectedPrincipalText, id, xrpClaimId, drops);
  return xrpClaimId;
}

// Re-exported so callers can import the action-bound primitives from apiClient
// without also reaching into walletOperations directly.
export type { ActionBoundContext };
export { StaleActionSessionError };

/**
 * Typed provenance for a bound (identity- and session-pinned) mutating action.
 *
 *  - predispatch_aborted: the top-level mutating call (open_vault_and_borrow /
 *    borrow_from_vault) was never dispatched — stale session, validation
 *    failure, or an approval failure. This does NOT mean nothing at all was
 *    submitted: see BoundOpenVaultAndBorrowResult.approvalMayHaveMutated.
 *  - dispatched_ok: an actual typed Ok response was received from the backend.
 *  - dispatched_err: an actual typed Err response was received from the
 *    backend — the call reached the canister and was rejected there.
 *  - ambiguous_transport: the call was dispatched but no typed backend result
 *    was ever observed (thrown network/timeout error, lost reply, or the
 *    Oisy `_arr` false-negative pattern). This is NEVER treated as proof of
 *    no mutation — unlike the legacy openVaultAndBorrow/borrowFromVault, the
 *    bound methods do not run an on-chain landed-heuristic to upgrade this to
 *    a success, because a heuristic vault-scan match is not provably
 *    attributable to this specific attempt (see extractPartialZeroDebtVaultId
 *    for the one exception: a source-proven typed Err string).
 */
export type BoundActionOutcomeKind =
  | 'predispatch_aborted'
  | 'dispatched_ok'
  | 'dispatched_err'
  | 'ambiguous_transport';

export interface BoundOpenVaultAndBorrowResult {
  kind: BoundActionOutcomeKind;
  /** Authoritative vault id. ONLY set on dispatched_ok from an actual typed Ok response. */
  vaultId: number | null;
  blockIndex: number | null;
  /**
   * Set only when kind === 'dispatched_err' AND the backend's GenericError text
   * proves the vault.rs partial-failure shape ("Vault created (id=N)..." — vault
   * created, borrow sub-step failed, vault now exists with zero debt). null in
   * every other case, including ambiguous_transport (a thrown error never
   * proves a vault was created).
   */
  partialZeroDebtVaultId: number | null;
  errorMessage: string | null;
  /**
   * True if execution reached (or passed) the ICRC-2 approval dispatch before
   * this result was produced. When true AND kind === 'predispatch_aborted',
   * the allowance may already have been mutated on-chain even though the
   * top-level open_vault_and_borrow call was never dispatched — callers must
   * not tell the user "nothing was submitted" in that case.
   */
  approvalMayHaveMutated: boolean;
  /** Exact raw wire amounts actually submitted, regardless of outcome. */
  submittedCollateralRaw: bigint;
  submittedIcusdRaw: bigint;
}

export interface BoundBorrowFromVaultResult {
  kind: BoundActionOutcomeKind;
  vaultId: number | bigint;
  blockIndex: number | bigint | null;
  feePaidRaw: bigint | null;
  errorMessage: string | null;
  submittedIcusdRaw: bigint;
}

export type RedeemQuotedResult = VaultOperationResult & {
  /** Which wallet mutation had an uncertain transport result. */
  ambiguityStage?: 'approval' | 'submission';
  /** Typed backend response belongs to the initiating session, which is no longer active. */
  sessionChangedAfterSubmission?: boolean;
};

/** Fresh icUSD ledger reads prepared before the click-handler signer window. */
export interface RedemptionPreflight {
  principalText: string;
  walletType: string | null;
  sessionGeneration: number;
  ledgerId: string;
  observedAtMs: number;
  allowanceRaw: bigint;
  balanceRaw: bigint;
  feeRaw: bigint;
}

/**
 * Core API client for interacting with the protocol backend
 */
export class ApiClient {

  private static readonly STALE_OPERATION_TIMEOUT = 60 * 1000; // 60 seconds - reduced from 5 minutes
  private static operationTimestamps: Map<number, number> = new Map();
  private static cleanupInterval: NodeJS.Timeout | null = null;
  static OPERATION_TIMEOUT = 60 * 1000; // 60 seconds to match STALE_OPERATION_TIMEOUT


  // Add this property to track if an operation is in progress
private static operationInProgress = false;

  // Raw-vault-snapshot cache lives in ./rawSnapshotCache, keyed by wallet
  // principal (FE-002) so a verifier never reads a snapshot captured under a
  // different wallet. Warmed wherever get_vaults is fetched so the Oisy `_arr`
  // verifiers can read pre-op ("before") state synchronously instead of
  // awaiting get_vaults inside the click gesture window.

  /** Current wallet principal as text, or null when disconnected. Synchronous. */
  private static currentPrincipalText(): string | null {
    const p = get(walletStore).principal;
    return p ? p.toString() : null;
  }

/**
 * Helper for sequential operations with integrated operation tracking
 * @param operation The operation function to execute
 * @param operationId Optional ID for tracking (vaultId for vault operations)
 * @param refreshOptions Options for data refreshing
 */
static async executeSequentialOperation<T>(
  operation: () => Promise<T>, 
  operationId?: number,
  refreshOptions = { refreshBefore: true, refreshAfter: true }
): Promise<T> {
  // Wait for any previous operation to complete WITH TIMEOUT
  let waitCount = 0;
  const maxWaitAttempts = 20; // 10 seconds max wait (20 * 500ms)
  
  while (ApiClient.operationInProgress) {
    waitCount++;
    if (waitCount >= maxWaitAttempts) {
      throw new Error('Another transaction is still processing. Wait for it to finish, then refresh before trying again.');
    }
    await new Promise(resolve => setTimeout(resolve, 500));
  }
  
  // Track operation start if we have an ID
  if (operationId !== undefined) {
    ApiClient.operationTimestamps.set(operationId, Date.now());
  }
  
  try {
    // Mark that we're starting an operation
    ApiClient.operationInProgress = true;
    
    // Refresh vaults at the beginning if enabled
    // Skip for Oisy: any network await between the click and the first signer
    // call burns the browser's transient-activation window and trips
    // "Signer window should not be opened outside of click handler".
    if (refreshOptions.refreshBefore && !isOisyWallet()) {
      console.log('Refreshing vault data before operation');
      try {
        await ApiClient.refreshVaultData();
      } catch (refreshErr) {
        console.warn('Error refreshing vault data before operation:', refreshErr);
        // Continue with operation despite refresh error
      }
    }
    
    // Execute the operation
    const result = await operation();
    
    return result;
  } finally {
    // Always mark operation as complete, even if it fails
    ApiClient.operationInProgress = false;
    
    // Clear operation tracking if we were tracking
    if (operationId !== undefined) {
      ApiClient.operationTimestamps.delete(operationId);
    }
    
    // Refresh vaults at the end if enabled
    if (refreshOptions.refreshAfter) {
      console.log('Refreshing vault data after operation');
      try {
        await ApiClient.refreshVaultData();
      } catch (err) {
        console.warn('Error refreshing vault data after operation:', err);
        // Non-critical error, don't re-throw
      }
    }
  }
}
/**
 * Helper to ensure vault data is refreshed consistently
 */
private static async refreshVaultData(): Promise<void> {
  try {
    // Clear the vault cache to force fresh data
    ApiClient.clearVaultCache();
    // Reload the vaults from the backend
    await ApiClient.getUserVaults(true);
    const { vaultStore } = await import('$lib/stores/vaultStore');
    await vaultStore.loadVaults(true)
    console.log('Vault data refresh complete');
  } catch (err) {
    console.warn('Error refreshing vault data:', err);
    // Continue - this is a non-critical operation
  }
}

  /**
   * Start the stale operation cleanup interval
   */
  static startCleanupInterval(): void {
    if (this.cleanupInterval) return;
    
    this.cleanupInterval = setInterval(() => {
      this.clearAllStaleOperations();
    }, 120000); // Run every 10 seconds (more frequent checks)
    
    console.log('Started stale operation cleanup interval');
  }

    /**
   * Get an actor with the current user's identity
   */
    private static async getAuthenticatedActor(): Promise<_SERVICE> {
      if (USE_MOCK_DATA) {
        return publicActor; // Use anonymous actor for mock data
      }

      try {
        return await walletStore.getActor(CONFIG.currentCanisterId, rumi_backendIDL) as _SERVICE;
      } catch (err) {
        console.error('Failed to get authenticated actor:', err);
        throw new Error('Failed to initialize protocol actor');
      }
    }

    /** One owner-authorized claim action. Never auto-retry an uncertain payout. */
    static async vault51ClaimAction(action: 'refresh' | 'withdraw' | 'reconcile', owner: string, blockIndex?: bigint): Promise<void> {
      const wallet = get(walletStore);
      const walletType = get(currentWalletType);
      const generation = get(walletSessionGeneration);
      if (!wallet.isConnected || wallet.loading || !walletType || ApiClient.currentPrincipalText() !== owner) throw new Error('Connect the vault owner wallet.');
      const ctx: ActionBoundContext = { expectedPrincipalText: owner, assertCurrent: () => get(walletStore).isConnected && !get(walletStore).loading && get(currentWalletType) === walletType && get(walletSessionGeneration) === generation };
      const actor = await ApiClient.getBoundAuthenticatedActor(ctx);
      assertActionBoundContextCurrent(ctx);
      const method = action === 'refresh' ? 'refresh_vault51_redemption_claim' : action === 'reconcile' ? 'reconcile_vault51_icp_payout' : 'withdraw_vault51_settled_icp';
      if (action === 'reconcile' && blockIndex === undefined) throw new Error('Enter the ICP payout block.');
      const result = action === 'reconcile' ? await (actor as any)[method](blockIndex) : await (actor as any)[method]();
      assertActionBoundContextCurrent(ctx);
      if ('Err' in result) throw new Error(result.Err);
      if (!('Ok' in result)) throw new Error('Unknown result. Check the claim status before taking another action.');
    }

    /** Run or resume one exact ID-bound collateral pull through the backend journal. */
    private static async runVaultCollateralPull(
      request: VaultPullRequest,
      ctx?: ActionBoundContext,
      lifecycle?: { onApprovalMayHaveMutated?: () => void; onDispatch?: () => void },
      recoveryBlockIndex?: bigint,
      reviewedIntent?: VaultPullIntent,
    ): Promise<VaultOperationResult> {
      const owner = ApiClient.currentPrincipalText();
      if (!owner || !get(walletStore).isConnected) {
        return { success: false, error: 'Wallet not connected. Please connect your wallet and try again.' };
      }
      ctx && assertActionBoundContextCurrent(ctx);
      const actor = ctx
        ? await ApiClient.getBoundAuthenticatedActor(ctx)
        : await ApiClient.getAuthenticatedActor();
      ctx && assertActionBoundContextCurrent(ctx);
      const assertVaultOwner = () => {
        ctx && assertActionBoundContextCurrent(ctx);
        if (ApiClient.currentPrincipalText() !== owner) {
          throw new Error('Wallet identity changed during the vault operation. The saved operation remains held for its original wallet.');
        }
      };

      const collateralForRequest = async (exact: VaultPullRequest) => {
        let collateralType: string;
        let amount: bigint;
        if ('OpenVault' in exact) {
          collateralType = exact.OpenVault.collateral_type;
          amount = exact.OpenVault.amount_e8s;
        } else if ('OpenVaultAndBorrow' in exact) {
          collateralType = exact.OpenVaultAndBorrow.collateral_type;
          amount = exact.OpenVaultAndBorrow.amount_e8s;
        } else {
          amount = exact.AddMargin.amount_e8s;
          if (exact.AddMargin.vault_id > BigInt(Number.MAX_SAFE_INTEGER)) {
            throw new Error('Cannot verify collateral for this vault ID safely. The operation remains held without requesting approval.');
          }
          const vault = await ApiClient.getVaultById(Number(exact.AddMargin.vault_id));
          if (!vault?.collateralType) {
            throw new Error(`Could not verify the collateral ledger for vault ${exact.AddMargin.vault_id}. The operation remains held without requesting approval.`);
          }
          collateralType = vault.collateralType;
        }
        const info = collateralStore.getCollateralInfo(collateralType);
        if (!info?.ledgerCanisterId) {
          throw new Error(`Could not verify the collateral ledger for ${collateralType}. The operation remains held without requesting approval.`);
        }
        const ledgerId = info.ledgerCanisterId;
        const approvalAmount = amount + BigInt(info?.ledgerFee ?? 0) * 2n;
        return { collateralType, ledgerId, approvalAmount };
      };

      const completed = (view: VaultPullView): VaultOperationResult => {
        const held = heldVaultPullRecovery(view);
        if (held) return {
          success: false,
          error: `Your collateral transfer was confirmed at ledger block ${held.block_index}, but it was not added to the vault. ${held.amount} base units on ledger ${held.ledger} are recorded for recovery under reference ${held.payout_operation_id}. Do not send again. Review the collateral recovery notice or contact Rumi support with this reference.`,
          collateralRecovery: {
            vaultId: held.vault_id.toString(), blockIndex: held.block_index.toString(),
            amountRaw: held.amount.toString(), ledger: held.ledger,
            payoutOperationId: held.payout_operation_id.toString(),
          },
        };
        const result = ('Completed' in view.phase ? view.phase.Completed.result : {}) as any;
        if (result.OpenVault) {
          return {
            success: true,
            vaultId: Number(result.OpenVault.vault_id),
            blockIndex: Number(result.OpenVault.block_index),
          };
        }
        if (result.OpenVaultAndBorrow) {
          const opened = result.OpenVaultAndBorrow;
          return {
            success: true,
            vaultId: Number(opened.vault_id),
            blockIndex: Number(opened.block_index),
            message: opened.borrowed ? undefined : (opened.failure?.[0] || 'Vault opened, but the borrow did not complete.'),
          };
        }
        if (result.AddMargin) {
          return {
            success: true,
            vaultId: Number(result.AddMargin.vault_id),
            blockIndex: Number(result.AddMargin.block_index),
          };
        }
        throw new Error('Completed vault operation has an unknown result shape.');
      };

      const adapter: VaultPullAdapter<VaultOperationResult> = {
          currentOwner: () => ApiClient.currentPrincipalText(),
          assertCurrent: assertVaultOwner,
          getStatus: async () => {
            const response = await actor.get_vault_operation_status();
            if ('Err' in response) throw new Error(ApiClient.formatProtocolError(response.Err));
            return normalizeVaultPullStatus(response.Ok as any);
          },
          approve: async (exact) => {
            const { ledgerId, approvalAmount } = await collateralForRequest(exact);
            assertVaultOwner();
            if (!isOisyWallet()) {
              const allowance = ctx
                ? await walletOperations.checkCollateralAllowanceBound(ctx, CONFIG.currentCanisterId, ledgerId)
                : await walletOperations.checkCollateralAllowance(CONFIG.currentCanisterId, ledgerId);
              assertVaultOwner();
              if (allowance >= approvalAmount) return { success: true };
            }

            // Resolve the signer only after rechecking the pinned identity, and
            // do not use the legacy retrying helper: a stale actor must never
            // silently rebind an ambiguous approval to another wallet.
            assertVaultOwner();
            const ledgerIdl = ledgerId === CONFIG.currentIcpLedgerId ? CONFIG.icp_ledgerIDL : CONFIG.icusd_ledgerIDL;
            const ledgerActor = await walletStore.getActor(ledgerId, ledgerIdl) as any;
            assertVaultOwner();
            lifecycle?.onApprovalMayHaveMutated?.();
            const approvalResult = await ledgerActor.icrc2_approve({
              amount: approvalAmount,
              spender: { owner: Principal.fromText(CONFIG.currentCanisterId), subaccount: [] },
              expires_at: largeApprovalExpiry(), expected_allowance: [], memo: [], fee: [],
              from_subaccount: [], created_at_time: [],
            });
            assertVaultOwner();
            return 'Err' in approvalResult
              ? { success: false, error: 'Collateral approval failed: ' + String(Object.keys(approvalResult.Err || {})[0] || approvalResult.Err) }
              : { success: true };
          },
          dispatch: async (operationId, exact) => {
            assertVaultOwner();
            let response: any;
            if ('OpenVault' in exact) {
              response = await actor.open_vault_v2({
                operation_id: operationId,
                collateral_amount: exact.OpenVault.amount_e8s,
                collateral_type: [Principal.fromText(exact.OpenVault.collateral_type)],
              });
            } else if ('OpenVaultAndBorrow' in exact) {
              response = await actor.open_vault_and_borrow_v2({
                operation_id: operationId,
                collateral_amount: exact.OpenVaultAndBorrow.amount_e8s,
                borrow_amount: exact.OpenVaultAndBorrow.borrow_amount_e8s,
                collateral_type: [Principal.fromText(exact.OpenVaultAndBorrow.collateral_type)],
              });
            } else {
              response = await actor.add_margin_to_vault_v2({
                operation_id: operationId,
                vault_id: exact.AddMargin.vault_id,
                amount: exact.AddMargin.amount_e8s,
              });
            }
            if ('Err' in response) throw new Error(ApiClient.formatProtocolError(response.Err));
            return response.Ok;
          },
          // A successful V2 reply is the certified result of this exact request.
          // Typed errors and lost replies still reconcile through the backend journal.
          resultFromDispatch: (reply, exact) => {
            // The compound endpoint also returns Ok when only vault creation succeeded.
            // Its journal is still needed to distinguish a deferred/failed borrow.
            if (!('OpenVault' in exact)) return undefined;
            const opened = reply as { vault_id?: unknown; block_index?: unknown };
            if (typeof opened?.vault_id !== 'bigint' || typeof opened?.block_index !== 'bigint' ||
                opened.vault_id < 0n || opened.block_index < 0n ||
                opened.vault_id > BigInt(Number.MAX_SAFE_INTEGER) ||
                opened.block_index > BigInt(Number.MAX_SAFE_INTEGER)) return undefined;
            return { success: true, vaultId: Number(opened.vault_id), blockIndex: Number(opened.block_index) };
          },
          beforeDispatch: () => lifecycle?.onDispatch?.(),
          completed,
          acknowledge: async (operationId) => {
            assertVaultOwner();
            const response = await actor.ack_vault_operation({ operation_id: operationId });
            assertVaultOwner();
            if ('Err' in response) throw new Error(ApiClient.formatProtocolError(response.Err));
            return response.Ok;
          },
          reconcileFromBlock: async (operationId: bigint, blockIndex: bigint) => {
            assertVaultOwner();
            const response = await actor.reconcile_vault_collateral_pull_from_block(
              { operation_id: operationId }, blockIndex
            );
            assertVaultOwner();
            if ('Err' in response) throw new Error(ApiClient.formatProtocolError(response.Err));
          },
        };
      if (reviewedIntent) {
        return resumeSavedVaultPullOperation({ owner, intent: reviewedIntent, adapter });
      }
      if (recoveryBlockIndex !== undefined) {
        return recoverSubmittedVaultPullFromBlock<VaultOperationResult>({
          owner, blockIndex: recoveryBlockIndex, adapter,
        });
      }
      return runVaultPullOperation<VaultOperationResult>({ owner, request, adapter });
    }

    /** Pin recovery to the actual caller, wallet transport and signer session. */
    private static vaultPullRecoveryContext(expectedOwner?: string): { owner: string; ctx: ActionBoundContext } {
      const wallet = get(walletStore);
      const owner = wallet.principal?.toText();
      const walletType = get(currentWalletType);
      const generation = get(walletSessionGeneration);
      if (!wallet.isConnected || wallet.loading || !owner || !walletType || (expectedOwner && owner !== expectedOwner)) {
        throw new Error('Connect the wallet that owns the saved request.');
      }
      const ctx: ActionBoundContext = {
        expectedPrincipalText: owner,
        assertCurrent: () => get(walletStore).isConnected && !get(walletStore).loading
          && get(currentWalletType) === walletType && get(walletSessionGeneration) === generation,
      };
      assertActionBoundContextCurrent(ctx);
      return { owner, ctx };
    }

    /** Caller-scoped backend status plus this wallet's exact browser intent. */
    static async getVaultPullRecovery(): Promise<VaultPullRecoverySnapshot | null> {
      if (USE_MOCK_DATA || !get(walletStore).isConnected || get(walletStore).loading) return null;
      const { owner, ctx } = ApiClient.vaultPullRecoveryContext();
      const actor = await ApiClient.getBoundAuthenticatedActor(ctx);
      assertActionBoundContextCurrent(ctx);
      return inspectVaultPullRecovery({ owner, adapter: {
        currentOwner: () => ApiClient.currentPrincipalText(),
        assertCurrent: () => assertActionBoundContextCurrent(ctx),
        getStatus: async () => {
          assertActionBoundContextCurrent(ctx);
          const response = await actor.get_vault_operation_status();
          assertActionBoundContextCurrent(ctx);
          if ('Err' in response) throw new Error(ApiClient.formatProtocolError(response.Err));
          return normalizeVaultPullStatus(response.Ok as any);
        },
      } });
    }

    /** Explicit continuation of reviewed raw values; never reconstruct a new loan from rounded UI numbers. */
    static async resumeSavedVaultCollateralPull(intent: VaultPullIntent): Promise<VaultOperationResult> {
      // Bind the click before the queue can yield, including same-owner reconnects.
      const { ctx } = ApiClient.vaultPullRecoveryContext(intent.owner);
      return ApiClient.executeSequentialOperation(async () => {
        assertActionBoundContextCurrent(ctx);
        return ApiClient.runVaultCollateralPull(intent.request, ctx, undefined, undefined, intent);
      }, undefined, { refreshBefore: false, refreshAfter: false });
    }

    /** Receipt ACK only; the separate held collateral liability remains recorded. */
    static async acknowledgeCollateralRecovery(view: VaultPullView): Promise<bigint> {
      const { owner, ctx } = ApiClient.vaultPullRecoveryContext();
      const actor = await ApiClient.getBoundAuthenticatedActor(ctx);
      assertActionBoundContextCurrent(ctx);
      return acknowledgeHeldVaultPullRecovery({ owner, view, adapter: {
        currentOwner: () => ApiClient.currentPrincipalText(),
        assertCurrent: () => assertActionBoundContextCurrent(ctx),
        getStatus: async () => {
          const response = await actor.get_vault_operation_status();
          assertActionBoundContextCurrent(ctx);
          if ('Err' in response) throw new Error(ApiClient.formatProtocolError(response.Err));
          return normalizeVaultPullStatus(response.Ok as any);
        },
        acknowledge: async (operation_id) => {
          const response = await actor.ack_vault_operation({ operation_id });
          assertActionBoundContextCurrent(ctx);
          if ('Err' in response) throw new Error(ApiClient.formatProtocolError(response.Err));
          return response.Ok;
        },
      } });
    }

    /** Retire only an authoritative no-dispatch/no-effect operation; never an approval or transfer. */
    static async cancelSavedVaultCollateralPull(intent: VaultPullIntent): Promise<bigint> {
      const { owner, ctx } = ApiClient.vaultPullRecoveryContext(intent.owner);
      const actor = await ApiClient.getBoundAuthenticatedActor(ctx);
      assertActionBoundContextCurrent(ctx);
      return cancelSavedVaultPullOperation({ owner, intent, adapter: {
        currentOwner: () => ApiClient.currentPrincipalText(),
        assertCurrent: () => assertActionBoundContextCurrent(ctx),
        getStatus: async () => {
          assertActionBoundContextCurrent(ctx);
          const response = await actor.get_vault_operation_status();
          assertActionBoundContextCurrent(ctx);
          if ('Err' in response) throw new Error(ApiClient.formatProtocolError(response.Err));
          return normalizeVaultPullStatus(response.Ok as any);
        },
        cancel: async (operationId, exact) => {
          assertActionBoundContextCurrent(ctx);
          const request = 'OpenVault' in exact
            ? { OpenVault: { ...exact.OpenVault, collateral_type: Principal.fromText(exact.OpenVault.collateral_type) } }
            : 'OpenVaultAndBorrow' in exact
              ? { OpenVaultAndBorrow: { ...exact.OpenVaultAndBorrow, collateral_type: Principal.fromText(exact.OpenVaultAndBorrow.collateral_type) } }
              : { AddMargin: exact.AddMargin };
          const response = await actor.cancel_vault_operation({ operation_id: operationId, request });
          assertActionBoundContextCurrent(ctx);
          if ('Err' in response) throw new Error(ApiClient.formatProtocolError(response.Err));
          return response.Ok;
        },
      } });
    }

    /** Return the authenticated active Submitted operation for the active wallet. */
    static async getSubmittedVaultCollateralPull(): Promise<{ operationId: bigint; request: VaultPullRequest; confirmedWideBlockIndex: bigint | null } | null> {
      if (USE_MOCK_DATA) return null;
      const walletAtStart = get(walletStore);
      const owner = walletAtStart.principal?.toText();
      const walletType = get(currentWalletType);
      const generation = get(walletSessionGeneration);
      if (!walletAtStart.isConnected || walletAtStart.loading || !owner || !walletType) return null;
      const ctx: ActionBoundContext = {
        expectedPrincipalText: owner,
        assertCurrent: () => get(walletStore).isConnected
          && !get(walletStore).loading
          && get(currentWalletType) === walletType
          && get(walletSessionGeneration) === generation,
      };
      assertActionBoundContextCurrent(ctx);
      const actor = await ApiClient.getBoundAuthenticatedActor(ctx);
      assertActionBoundContextCurrent(ctx);
      const response = await actor.get_vault_operation_status();
      assertActionBoundContextCurrent(ctx);
      if ('Err' in response) throw new Error(ApiClient.formatProtocolError(response.Err));
      const active = normalizeVaultPullStatus(response.Ok as any).active[0];
      if (!active || !('Submitted' in active.phase)) return null;
      return {
        operationId: active.operation_id,
        request: active.request,
        confirmedWideBlockIndex: active.confirmed_wide_block_index?.[0] ?? null,
      };
    }

    /** Verify and recover the currently saved Submitted operation by exact block index. */
    static async recoverSubmittedVaultCollateralPull(blockIndex: bigint): Promise<VaultOperationResult> {
      const walletAtStart = get(walletStore);
      const owner = walletAtStart.principal?.toText();
      const walletType = get(currentWalletType);
      const generation = get(walletSessionGeneration);
      if (!walletAtStart.isConnected || walletAtStart.loading || !owner || !walletType) {
        throw new Error('Connect the wallet that owns the saved vault operation.');
      }
      const ctx: ActionBoundContext = {
        expectedPrincipalText: owner,
        assertCurrent: () => get(walletStore).isConnected
          && !get(walletStore).loading
          && get(currentWalletType) === walletType
          && get(walletSessionGeneration) === generation,
      };
      assertActionBoundContextCurrent(ctx);
      const actor = await ApiClient.getBoundAuthenticatedActor(ctx);
      assertActionBoundContextCurrent(ctx);
      const response = await actor.get_vault_operation_status();
      assertActionBoundContextCurrent(ctx);
      if ('Err' in response) throw new Error(ApiClient.formatProtocolError(response.Err));
      const active = normalizeVaultPullStatus(response.Ok as any).active[0];
      if (!active || !('Submitted' in active.phase) || !hasCompatibleVaultPullIntent(owner, active.operation_id)) {
        throw new Error('There is no matching saved Submitted vault operation to recover. Refresh the vault view.');
      }
      return ApiClient.runVaultCollateralPull(active.request, ctx, undefined, blockIndex);
    }

    /**
     * Bound sibling of getAuthenticatedActor: re-asserts ctx immediately
     * before the actor is constructed, so an actor built after an internal
     * await can never end up bound to a different session's identity than
     * the one the caller pinned at the start of the action.
     */
    private static async getBoundAuthenticatedActor(ctx: ActionBoundContext): Promise<_SERVICE> {
      assertActionBoundContextCurrent(ctx);
      try {
        return await walletStore.getActor(CONFIG.currentCanisterId, rumi_backendIDL) as _SERVICE;
      } catch (err) {
        console.error('Failed to get authenticated (bound) actor:', err);
        throw new Error('Failed to initialize protocol actor');
      }
    }

    /**
     * Extracts the vault id from a typed ProtocolError's GenericError text
     * when it proves the vault.rs open_vault_and_borrow partial-failure shape
     * ("Vault created (id=N)..."). This inspects the exact source-proven typed
     * error variant returned by the backend, NOT a lowercased/normalized
     * substring classifier — it must only ever be called on a real Err
     * received from a typed backend response, never on a message string
     * synthesized from a thrown/ambiguous transport error.
     */
    private static extractPartialZeroDebtVaultId(error: unknown): number | null {
      if (error && typeof error === 'object' && 'GenericError' in (error as any) && typeof (error as any).GenericError === 'string') {
        const m = /Vault created \(id=(\d+)\)/.exec((error as any).GenericError);
        if (m) return Number(m[1]);
      }
      return null;
    }

  /**
   * Stop the cleanup interval
   */
  static stopCleanupInterval(): void {
    if (this.cleanupInterval) {
      clearInterval(this.cleanupInterval);
      this.cleanupInterval = null;
      console.log('Stopped stale operation cleanup interval');
    }
  }

  /**
   * Verify vault ownership and existence
   */
  static async verifyVaultAccess(vaultId: number): Promise<{
    vault: any;
    actor: any;
    error?: string;
  }> {
    try {
      // Check if vault exists (uses anonymous actor for reads)
      const vault = await this.getVaultById(vaultId);
      if (!vault) {
        return { vault: null, actor: null, error: 'Vault not found' };
      }

      // Verify ownership
      const walletState = get(walletStore);
      if (vault.owner !== walletState.principal?.toString()) {
        return { vault, actor: null, error: 'You do not own this vault' };
      }

      // Only get authenticated actor after ownership verified (for update calls)
      const actor = await this.getAuthenticatedActor();
      return { vault, actor };
    } catch (error) {
      console.error('Error verifying vault access:', error);
      return {
        vault: null,
        actor: null,
        error: error instanceof Error ? error.message : 'Failed to verify vault access'
      };
    }
  }

  /**
   * Make a call to a public endpoint that doesn't require authentication
   */
  static getPublicData(method: 'get_redemption_queue'): ReturnType<_SERVICE['get_redemption_queue']>;
  static getPublicData(method: 'get_redemption_quote', amountE8s: bigint): ReturnType<_SERVICE['get_redemption_quote']>;
  static getPublicData(method: 'get_redemption_preview', amountE8s: bigint): ReturnType<_SERVICE['get_redemption_preview']>;
  static async getPublicData<T>(method: keyof typeof publicActor, ...args: any[]): Promise<T>;
  static async getPublicData<T>(
    method: keyof typeof publicActor,
    ...args: any[]
  ): Promise<T> {
    if (USE_MOCK_DATA) {
      return this.getMockData<T>(method as string, ...args);
    }

    try {
      console.log(`Calling ${String(method)} with args:`, args);
      return (await (publicActor[method] as any)(...args)) as T;
    } catch (err) {
      console.error(`Failed to fetch ${String(method)}:`, err);
      throw new Error(`Could not fetch ${String(method)}`);
    }
  }

  /**
   * Get mock data for development
   */
  static getMockData<T>(method: string, ...args: any[]): T {
    console.log(`[MOCK] Getting mock data for ${method} with args:`, args);
    
    // Protocol status mock data
    if (method === 'get_protocol_status') {
      return {
        mode: 'GeneralAvailability',
        total_icp_margin: 1000000000n,
        total_icusd_borrowed: 500000000n,
        last_icp_rate: 6.41,
        last_icp_timestamp: BigInt(Date.now()),
        total_collateral_ratio: 2.0
      } as unknown as T;
    }
    
    // Default empty response
    return {} as T;
  }

    /**
   * Manually trigger the backend to process pending transfers
   */
    static async triggerPendingTransfers(): Promise<boolean> {
        try {
          // Use anonymous actor — get_protocol_status is a public query
          await publicActor.get_protocol_status();

          // Make a second call after a short delay to help trigger the timer
          setTimeout(async () => {
            try {
              await publicActor.get_protocol_status();
            } catch (e) {
              console.error('Error in follow-up call:', e);
            }
          }, 2000);
          
          return true;
        } catch (err) {
          console.error('Error triggering pending transfers:', err);
          return false;
        }
      }
  
  /**
   * Format error messages from the protocol backend
   */
  static formatProtocolError(error: any): string {
    // Handle BigInt serialization issues
    if (error instanceof Error && error.message.includes('Do not know how to serialize a BigInt')) {
      return 'Error processing large numbers. Please try again.';
    }

    if (typeof error === 'string') {
      return error;
    }
    
    // Handle specific error types
    if ('AnonymousCallerNotAllowed' in error) {
      return 'You must connect your wallet to perform this action';
    } 
    else if ('CallerNotOwner' in error) {
      return 'You do not have permission to modify this vault';
    } 
    else if ('TemporarilyUnavailable' in error && typeof error.TemporarilyUnavailable === 'string') {
      return `Service temporarily unavailable: ${error.TemporarilyUnavailable}`;
    } 
    else if ('GenericError' in error && typeof error.GenericError === 'string') {
      // Turn the raw BorrowReservationGuard ceiling / mint-cap rejections
      // (guard.rs) into friendly copy; fall through to the raw string otherwise.
      return friendlyBorrowCapError(error.GenericError) ?? error.GenericError;
    }
    else if ('TransferError' in error) {
      const te = error.TransferError;
      if ('InsufficientFunds' in te) {
        return `Insufficient funds. Balance: ${Number(te.InsufficientFunds.balance) / E8S}`;
      }
      if ('BadFee' in te) {
        return `Unexpected fee. Expected: ${Number(te.BadFee.expected_fee)}`;
      }
      return `Transfer error: ${BigIntUtils.stringify(te)}`;
    }
    else if ('TransferFromError' in error) {
      const tfe = error.TransferFromError[0];
      if ('InsufficientAllowance' in tfe) {
        return `Insufficient allowance (have: ${Number(tfe.InsufficientAllowance.allowance) / E8S}). Please approve the tokens first.`;
      }
      if ('InsufficientFunds' in tfe) {
        return `Insufficient ${error.TransferFromError[1] ? 'token' : ''} funds. Your balance is too low for this amount.`;
      }
      if ('BadFee' in tfe) {
        return `Unexpected fee. Expected: ${Number(tfe.BadFee.expected_fee)}`;
      }
      return `Transfer error: ${BigIntUtils.stringify(tfe)}`;
    } 
    else if ('AmountTooLow' in error) {
      return `Amount too low. Minimum amount: ${Number(error.AmountTooLow.minimum_amount) / E8S} icUSD`;
    }
    else if ('AlreadyProcessing' in error) {
      return 'This operation is already in progress. Please wait.';
    }
    
    return 'An error occurred with the operation';
  }

  /**
   * Check if an error is an AlreadyProcessing error
   */
  static isAlreadyProcessingError(error: any): boolean {
    return error && (
      ('AlreadyProcessing' in error) || 
      (error instanceof Error && error.message.toLowerCase().includes('already has an ongoing operation')) ||
      (error instanceof Error && error.message.toLowerCase().includes('operation in progress'))
    );
  }

  /**
   * Check if an error is for a stale processing state
   */
  static isStaleProcessingState(error: any, timeThresholdSeconds: number = 90): boolean {
    if (error && typeof error === 'object' && 'timestamp' in error) {
      const errorTime = Number(error.timestamp);
      return Date.now() - errorTime > timeThresholdSeconds * 1000;
    }
    
    if (error instanceof Error && error.message.toLowerCase().includes('stale')) {
      return true;
    }
    
    return false;
  }

    /**
     * Open a new vault with collateral.
     * @param collateralAmount Amount of collateral in human-readable units (e.g., 2.5 ICP)
     * @param collateralTypePrincipal Optional principal text of the collateral token's ledger.
     *        If omitted, defaults to ICP.
     */
    static async openVault(collateralAmount: number, collateralTypePrincipal?: string): Promise<VaultOperationResult> {
      return ApiClient.executeSequentialOperation(async () => {
        try {
          const ctPrincipal = collateralTypePrincipal || CANISTER_IDS.ICP_LEDGER;
          const collateralInfo = collateralStore.getCollateralInfo(ctPrincipal);
          const decimals = collateralInfo?.decimals ?? 8;
          const factor = Math.pow(10, decimals);
          const symbol = collateralInfo?.symbol ?? 'ICP';
          if (!Number.isFinite(collateralAmount) || collateralAmount <= 0) {
            return { success: false, error: 'Collateral amount must be a finite positive number.' };
          }
          const amountRaw = BigInt(Math.floor(collateralAmount * factor));
          const minimum = BigInt(collateralInfo?.minCollateralDeposit ?? 0);
          if (minimum > 0n && amountRaw < minimum) {
            return { success: false, error: 'Amount too low. Minimum required: ' + Number(minimum) / factor + ' ' + symbol };
          }
          const type = Principal.fromText(ctPrincipal);
          const request: VaultPullRequest = {
            OpenVault: { amount_e8s: amountRaw, collateral_type: type.toText() },
          };
          return await ApiClient.runVaultCollateralPull(request);
        } catch (error) {
          console.error('Error opening vault:', error);
          return { success: false, error: error instanceof Error ? error.message : 'Unknown error opening vault' };
        }
      }, undefined, { refreshBefore: false, refreshAfter: true });
    }


/**
 * Compound: open vault + borrow icUSD in a single canister call.
 *
 * For Oisy wallets this sequences approval and open_vault_and_borrow_v2
 * in the signer window, with separate consent screens for each canister call.
 *
 * For non-Oisy wallets this still reduces round-trips (approve → one backend call
 * instead of approve → open_vault → borrow).
 */
static async openVaultAndBorrow(
  collateralAmount: number,
  icusdAmount: number,
  collateralTypePrincipal?: string
): Promise<VaultOperationResult> {
  return ApiClient.executeSequentialOperation(async () => {
    try {
      const ctPrincipal = collateralTypePrincipal || CANISTER_IDS.ICP_LEDGER;
      const collateralInfo = collateralStore.getCollateralInfo(ctPrincipal);
      const factor = Math.pow(10, collateralInfo?.decimals ?? 8);
      const symbol = collateralInfo?.symbol ?? 'ICP';
      if (!Number.isFinite(collateralAmount) || collateralAmount <= 0 ||
          !Number.isFinite(icusdAmount) || icusdAmount <= 0) {
        return { success: false, error: 'Collateral and borrow amounts must be finite positive numbers.' };
      }
      const amountRaw = BigInt(Math.floor(collateralAmount * factor));
      const borrowRaw = BigInt(Math.floor(icusdAmount * E8S));
      if (borrowRaw < BigInt(MIN_ICUSD_AMOUNT)) {
        return { success: false, error: 'Amount too low. Minimum borrowing amount: ' + MIN_ICUSD_AMOUNT / E8S + ' icUSD' };
      }
      const minimum = BigInt(collateralInfo?.minCollateralDeposit ?? 0);
      if (minimum > 0n && amountRaw < minimum) {
        return { success: false, error: 'Amount too low. Minimum required: ' + Number(minimum) / factor + ' ' + symbol };
      }
      const type = Principal.fromText(ctPrincipal);
      const request: VaultPullRequest = {
        OpenVaultAndBorrow: {
          amount_e8s: amountRaw,
          borrow_amount_e8s: borrowRaw,
          collateral_type: type.toText(),
        },
      };
      return await ApiClient.runVaultCollateralPull(request);
    } catch (error) {
      console.error('Error in openVaultAndBorrow:', error);
      return { success: false, error: error instanceof Error ? error.message : 'Unknown error opening vault' };
    }
  }, undefined, { refreshBefore: false, refreshAfter: true });
}


/**
 * Borrow icUSD from an existing vault
 */
static async borrowFromVault(vaultId: number, icusdAmount: number): Promise<VaultOperationResult> {
  return ApiClient.executeSequentialOperation(async () => {
    try {
      console.log(`Borrowing ${icusdAmount} icUSD from vault #${vaultId}`);
      
      // Validate input is finite before any calculations
      if (!isFinite(icusdAmount) || icusdAmount <= 0) {
        return {
          success: false,
          error: `Invalid borrowing amount: ${icusdAmount}. Amount must be a finite positive number.`
        };
      }
      
      if (icusdAmount * E8S < MIN_ICUSD_AMOUNT) { // Updated minimum validation
        return {
          success: false,
          error: `Amount too low. Minimum borrowing amount: ${MIN_ICUSD_AMOUNT / E8S} icUSD`
        };
      }
      
      // Simulate processing delay.
      // Skip for Oisy: this artificial await burns the click gesture window
      // before the first signer call and trips the popup error.
      if (!isOisyWallet()) {
        await new Promise(resolve => setTimeout(resolve, 1200));
      }

      const actor = await ApiClient.getAuthenticatedActor();
      const vaultArg = {
        vault_id: BigInt(vaultId),
        amount: BigInt(Math.floor(icusdAmount * E8S))
      };

      // Snapshot pre-borrow state for the Oisy false-negative verifier.
      // We compare RAW e8s (not the rounded human float on VaultDTO) so a
      // 0.1 icUSD borrow can't be hidden by display rounding.
      // Oisy reads the warm sync cache (no network await inside the click
      // gesture window); non-Oisy awaits a fresh snapshot.
      const before = isOisyWallet() ? ApiClient.getCachedRawBorrowedE8s(vaultId) : await ApiClient.getRawBorrowedE8s(vaultId);
      const expectedDeltaE8s = vaultArg.amount;

      const result = await callWithOisyFalseNegativeGuard(
        () => actor.borrow_from_vault(vaultArg),
        async () => {
          if (before === null) return false;
          // Allow up to 1 minute for canister state to be observable
          // post-call (interest accrual + cert propagation). 95% of the
          // borrow amount lower bound tolerates the rounding from
          // BigInt(Math.floor(amount * E8S)) on tiny amounts.
          const after = await ApiClient.getRawBorrowedE8s(vaultId);
          if (after === null) return false;
          const delta = after - before;
          return delta >= (expectedDeltaE8s * 95n) / 100n;
        },
        `borrow ${icusdAmount} icUSD from vault #${vaultId}`
      );

      if (isOisyLandedSentinel(result)) {
        return {
          success: true,
          vaultId,
          blockIndex: undefined,
          feePaid: undefined,
          oisyResilient: true,
        };
      }

      if ('Ok' in result) {
        return {
          success: true,
          vaultId,
          blockIndex: Number(result.Ok.block_index),
          feePaid: Number(result.Ok.fee_amount_paid) / E8S
        };
      } else {
        return {
          success: false,
          error: ApiClient.formatProtocolError(result.Err)
        };
      }
    } catch (err) {
      console.error('Error borrowing from vault:', err);
      return {
        success: false,
        error: err instanceof Error ? err.message : 'Unknown error borrowing from vault'
      };
    }
    // REMOVED: Don't manually track operations here - executeSequentialOperation does this
  }, vaultId); // Pass vaultId here to let executeSequentialOperation track it
}

/**
 * Bound sibling of openVaultAndBorrow (see ActionBoundContext / BoundOpenVaultAndBorrowResult
 * doc comments for the full contract). Takes RAW bigint wire amounts — no Number/float
 * round-trip, no +0.5 bias — and re-verifies ctx immediately before every actor acquisition
 * and mutating call, and immediately after every internal await, so an account switch (or a
 * same-account disconnect/reconnect, i.e. a new session with the same principal text) mid-flow
 * aborts before any further signer call rather than silently mixing identities across sub-steps.
 *
 * The backend operation journal is the recovery authority; this path does not infer success
 * from a vault-list diff. It keeps the bound-session checks while using the same cross-tab lock,
 * exact-ID persistence, and reload recovery as the unbound V2 methods.
 */
static async openVaultAndBorrowBound(
  ctx: ActionBoundContext,
  collateralAmountRaw: bigint,
  icusdAmountRaw: bigint,
  collateralTypePrincipal?: string
): Promise<BoundOpenVaultAndBorrowResult> {
  const ctPrincipal = collateralTypePrincipal || CANISTER_IDS.ICP_LEDGER;
  const collateralInfo = collateralStore.getCollateralInfo(ctPrincipal);

  const submitted = { submittedCollateralRaw: collateralAmountRaw, submittedIcusdRaw: icusdAmountRaw };
  const abort = (errorMessage: string, approvalMayHaveMutated: boolean): BoundOpenVaultAndBorrowResult => ({
    kind: 'predispatch_aborted',
    vaultId: null,
    blockIndex: null,
    partialZeroDebtVaultId: null,
    errorMessage,
    approvalMayHaveMutated,
    ...submitted,
  });
  if (collateralAmountRaw <= 0n || icusdAmountRaw <= 0n) {
    return abort('Collateral and borrowing amounts must be positive integers.', false);
  }
  if (icusdAmountRaw < BigInt(MIN_ICUSD_AMOUNT)) {
    return abort('Amount too low. Minimum borrowing amount: ' + MIN_ICUSD_AMOUNT / E8S + ' icUSD', false);
  }
  const minDeposit = collateralInfo?.minCollateralDeposit ?? 0;
  if (minDeposit > 0 && collateralAmountRaw < BigInt(minDeposit)) {
    return abort('Amount too low. Minimum required: ' + minDeposit + ' raw units', false);
  }

  const collateralType = Principal.fromText(ctPrincipal);
  const request: VaultPullRequest = {
    OpenVaultAndBorrow: {
      amount_e8s: collateralAmountRaw,
      borrow_amount_e8s: icusdAmountRaw,
      collateral_type: collateralType.toText(),
    },
  };
  let approvalMayHaveMutated = false;
  let dispatchAttempted = false;
  try {
    assertActionBoundContextCurrent(ctx);
    const result = await ApiClient.runVaultCollateralPull(request, ctx, {
      onApprovalMayHaveMutated: () => { approvalMayHaveMutated = true; },
      onDispatch: () => { dispatchAttempted = true; },
    });
    if (!result.success) {
      return abort(result.error || 'Vault operation did not complete.', approvalMayHaveMutated);
    }
    if (result.message) {
      return {
        kind: 'dispatched_err',
        vaultId: null,
        blockIndex: result.blockIndex ?? null,
        partialZeroDebtVaultId: result.vaultId ?? null,
        errorMessage: result.message,
        approvalMayHaveMutated,
        ...submitted,
      };
    }
    return {
      kind: 'dispatched_ok',
      vaultId: result.vaultId ?? null,
      blockIndex: result.blockIndex ?? null,
      partialZeroDebtVaultId: null,
      errorMessage: null,
      approvalMayHaveMutated,
      ...submitted,
    };
  } catch (error) {
    if (error instanceof StaleActionSessionError && !dispatchAttempted) {
      return abort(error.message, approvalMayHaveMutated);
    }
    return {
      kind: dispatchAttempted ? 'ambiguous_transport' : 'predispatch_aborted',
      vaultId: null,
      blockIndex: null,
      partialZeroDebtVaultId: null,
      errorMessage: error instanceof Error ? error.message : 'Vault operation failed.',
      approvalMayHaveMutated,
      ...submitted,
    };
  }
}

/**
 * Bound sibling of borrowFromVault — the "finish borrow" leg for an already-open, zero-debt
 * vault (the partial_zero_debt recovery path). Same raw-amount and ctx-recheck discipline as
 * openVaultAndBorrowBound; no separate approval sub-step exists here, so a
 * predispatch_aborted result always means nothing at all was submitted.
 */
static async borrowFromVaultBound(
  ctx: ActionBoundContext,
  vaultId: number | bigint,
  icusdAmountRaw: bigint
): Promise<BoundBorrowFromVaultResult> {
  return ApiClient.borrowFromVaultBoundInternal(ctx, vaultId, icusdAmountRaw, false);
}

  /** Bound legacy partial-withdraw call. The wallet context is checked after actor
   * creation and immediately before dispatch, so a stale UI cannot submit under a
   * newly selected session. */
  static async withdrawPartialCollateralBound(
    ctx: ActionBoundContext,
    vaultId: number | bigint,
    collateralAmountRaw: bigint,
    collateralType?: string,
  ): Promise<VaultOperationResult> {
    let dispatchAttempted = false;
    try {
      if (collateralAmountRaw <= 0n) throw new Error('Withdrawal amount must be positive.');
      assertActionBoundContextCurrent(ctx);
      const actor = await ApiClient.getBoundAuthenticatedActor(ctx);
      assertActionBoundContextCurrent(ctx);
      dispatchAttempted = true;
      const result = await actor.withdraw_partial_collateral({ vault_id: BigInt(vaultId), amount: collateralAmountRaw });
      if ('Err' in result) return { success: false, error: ApiClient.formatProtocolError(result.Err) };
      return {
        success: true,
        vaultId: Number(vaultId),
        blockIndex: isNativeXrpPrincipal(collateralType) ? undefined : Number(result.Ok),
        xrpClaimId: recordWithdrawalClaim(ctx, vaultId, collateralType, result.Ok, collateralAmountRaw),
        ...(ctx.assertCurrent() ? {} : { message: 'Withdrawal confirmed for the previous wallet session. Reconnect that wallet to refresh its vault.' }),
      };
    } catch (error) {
      return {
        success: false,
        error: dispatchAttempted
          ? 'Withdrawal submission outcome is uncertain. Refresh this vault under the initiating wallet before retrying.'
          : error instanceof Error ? error.message : 'Withdrawal failed.',
      };
    }
  }

  /** Bound legacy withdraw-and-close call, pinned to the vault owner's session. */
  static async withdrawCollateralAndCloseVaultBound(
    ctx: ActionBoundContext,
    vaultId: number | bigint,
    collateralType?: string,
  ): Promise<VaultOperationResult> {
    let dispatchAttempted = false;
    try {
      assertActionBoundContextCurrent(ctx);
      const actor = await ApiClient.getBoundAuthenticatedActor(ctx);
      assertActionBoundContextCurrent(ctx);
      dispatchAttempted = true;
      const result = await actor.withdraw_and_close_vault(BigInt(vaultId));
      if ('Err' in result) return { success: false, error: ApiClient.formatProtocolError(result.Err) };
      return {
        success: true,
        vaultId: Number(vaultId),
        blockIndex: !isNativeXrpPrincipal(collateralType) && result.Ok.length > 0 ? Number(result.Ok[0]) : undefined,
        xrpClaimId: recordWithdrawalClaim(ctx, vaultId, collateralType, result.Ok[0]),
        ...(ctx.assertCurrent() ? {} : { message: 'Vault closure confirmed for the previous wallet session. Reconnect that wallet to refresh its vault.' }),
      };
    } catch (error) {
      return {
        success: false,
        error: dispatchAttempted
          ? 'Vault close submission outcome is uncertain. Refresh this vault under the initiating wallet before retrying.'
          : error instanceof Error ? error.message : 'Vault closure failed.',
      };
    }
  }

/** Exact-journal retry: backend owner/amount checks are authoritative, so
 * changed client-side minimums or CR calculations cannot strand a reservation. */
static async retryPendingBorrowMintBound(
  ctx: ActionBoundContext,
  vaultId: bigint,
  icusdAmountRaw: bigint
): Promise<BoundBorrowFromVaultResult> {
  return ApiClient.borrowFromVaultBoundInternal(ctx, vaultId, icusdAmountRaw, true);
}

private static async borrowFromVaultBoundInternal(
  ctx: ActionBoundContext,
  vaultId: number | bigint,
  icusdAmountRaw: bigint,
  isJournalRetry: boolean
): Promise<BoundBorrowFromVaultResult> {
  // A recovery row carries a nat64 ID; converting it to Number can silently
  // change the operation identity above JavaScript's safe-integer ceiling.
  const resultVaultId = vaultId;
  const abort = (errorMessage: string): BoundBorrowFromVaultResult => ({
    kind: 'predispatch_aborted',
    vaultId: resultVaultId,
    blockIndex: null,
    feePaidRaw: null,
    errorMessage,
    submittedIcusdRaw: icusdAmountRaw,
  });

  if (icusdAmountRaw <= 0n) {
    return abort(`Invalid borrowing amount: ${icusdAmountRaw.toString()}. Amount must be a positive integer.`);
  }
  if (!isJournalRetry && icusdAmountRaw < BigInt(MIN_ICUSD_AMOUNT)) {
    return abort(`Amount too low. Minimum borrowing amount: ${MIN_ICUSD_AMOUNT / E8S} icUSD`);
  }

  let actor: _SERVICE;
  try {
    assertActionBoundContextCurrent(ctx);
    actor = await ApiClient.getBoundAuthenticatedActor(ctx);
    assertActionBoundContextCurrent(ctx);
  } catch (err) {
    return abort(err instanceof Error ? err.message : 'Unknown error before dispatch');
  }

  const vaultArg = { vault_id: typeof vaultId === 'bigint' ? vaultId : BigInt(vaultId), amount: icusdAmountRaw };

  let result: any;
  try {
    result = await actor.borrow_from_vault(vaultArg);
  } catch (dispatchErr) {
    return {
      kind: 'ambiguous_transport',
      vaultId: resultVaultId,
      blockIndex: null,
      feePaidRaw: null,
      errorMessage: dispatchErr instanceof Error ? dispatchErr.message : 'Network error after dispatch.',
      submittedIcusdRaw: icusdAmountRaw,
    };
  }

  if ('Ok' in result) {
    return {
      kind: 'dispatched_ok',
      vaultId: resultVaultId,
      blockIndex: BigInt(result.Ok.block_index) <= BigInt(Number.MAX_SAFE_INTEGER)
        ? Number(result.Ok.block_index)
        : BigInt(result.Ok.block_index),
      feePaidRaw: BigInt(result.Ok.fee_amount_paid),
      errorMessage: null,
      submittedIcusdRaw: icusdAmountRaw,
    };
  }

  return {
    kind: 'dispatched_err',
    vaultId: resultVaultId,
    blockIndex: null,
    feePaidRaw: null,
    errorMessage: ApiClient.formatProtocolError(result.Err),
    submittedIcusdRaw: icusdAmountRaw,
  };
}


/**
 * Add Margin (collateral) to a vault.
 * @param vaultId The vault to add collateral to
 * @param collateralAmount Amount in human-readable units
 * @param collateralTypePrincipal Optional: the collateral type principal. If omitted, looks up from vault data or defaults to ICP.
 */
static async addMarginToVault(vaultId: number, collateralAmount: number, collateralTypePrincipal?: string): Promise<VaultOperationResult> {
  if (!isVaultAddMarginV2Enabled()) {
    return {
      success: false,
      error: 'Adding collateral is temporarily paused while safe recovery for an in-flight vault pull is finalized. No approval or transfer was started.',
    };
  }

  let ctx: ActionBoundContext;
  try { ctx = ApiClient.vaultPullRecoveryContext().ctx; }
  catch (error) { return { success: false, error: error instanceof Error ? error.message : 'Connect the vault owner wallet.' }; }
  return ApiClient.executeSequentialOperation(async () => {
    try {
      assertActionBoundContextCurrent(ctx);
      if (!Number.isSafeInteger(vaultId) || vaultId < 0 ||
          !Number.isFinite(collateralAmount) || collateralAmount <= 0) {
        return { success: false, error: 'Vault ID and collateral amount must be valid positive values.' };
      }
      let ctPrincipal = collateralTypePrincipal;
      if (!ctPrincipal) {
        const vault = await ApiClient.getVaultById(vaultId);
        ctPrincipal = vault?.collateralType || CANISTER_IDS.ICP_LEDGER;
      }
      const collateralInfo = collateralStore.getCollateralInfo(ctPrincipal);
      if (!collateralInfo || !Number.isInteger(collateralInfo.decimals)
          || collateralInfo.decimals < 0 || collateralInfo.decimals > 255) {
        return { success: false, error: 'Collateral details could not be verified. Refresh and try again. No approval or transfer was started.' };
      }
      const factor = Math.pow(10, collateralInfo.decimals);
      const symbol = collateralInfo.symbol;
      const amountRaw = BigInt(Math.floor(collateralAmount * factor));
      const minimum = BigInt(collateralInfo.minCollateralDeposit ?? 0);
      if (minimum > 0n && amountRaw < minimum) {
        return { success: false, error: 'Amount too low. Minimum required: ' + Number(minimum) / factor + ' ' + symbol };
      }
      if (ctPrincipal === CANISTER_IDS.ICP_LEDGER && !isOisyWallet()) {
        const sufficient = await walletOperations.checkSufficientBalance(Number(amountRaw) / factor);
        if (!sufficient) return { success: false, error: 'Insufficient ' + symbol + ' balance.' };
      }
      const request: VaultPullRequest = {
        AddMargin: { vault_id: BigInt(vaultId), amount_e8s: amountRaw },
      };
      assertActionBoundContextCurrent(ctx);
      return await ApiClient.runVaultCollateralPull(request, ctx);
    } catch (error) {
      console.error('Error adding margin to vault:', error);
      return { success: false, error: error instanceof Error ? error.message : 'Unknown error adding margin' };
    }
  }, vaultId, { refreshBefore: false, refreshAfter: true });
}

/**
 * Exact, session-bound Add Margin path for UI callers. `amountRaw` is already
 * parsed from the user's original decimal string using the verified token
 * precision; it must never make a round trip through Number or floor().
 */
static async addMarginToVaultBound(
  ctx: ActionBoundContext,
  vaultId: number,
  amountRaw: bigint,
  collateralTypePrincipal: string,
): Promise<VaultOperationResult> {
  if (!isVaultAddMarginV2Enabled()) {
    return { success: false, error: 'Adding collateral is temporarily paused. No approval or transfer was started.' };
  }

  return ApiClient.executeSequentialOperation(async () => {
    try {
      assertActionBoundContextCurrent(ctx);
      if (!Number.isSafeInteger(vaultId) || vaultId < 0 || amountRaw <= 0n) {
        return { success: false, error: 'Vault ID and collateral amount must be valid positive values.' };
      }
      if (!collateralTypePrincipal) {
        return { success: false, error: 'Collateral type could not be verified. No approval or transfer was started.' };
      }
      const collateralInfo = collateralStore.getCollateralInfo(collateralTypePrincipal);
      if (!collateralInfo || collateralInfo.ledgerCanisterId !== collateralTypePrincipal ||
          !Number.isInteger(collateralInfo.decimals) || collateralInfo.decimals < 0 || collateralInfo.decimals > 255) {
        return { success: false, error: 'Collateral details could not be verified. Refresh and try again. No approval or transfer was started.' };
      }
      const minimum = BigInt(collateralInfo.minCollateralDeposit ?? 0);
      if (amountRaw < minimum) {
        return { success: false, error: `Amount too low. Minimum required: ${minimum.toString()} base units.` };
      }

      if (collateralTypePrincipal === CANISTER_IDS.ICP_LEDGER && !isOisyWallet()) {
        const rawBalance = get(walletStore).tokenBalances?.ICP?.raw;
        const required = amountRaw + BigInt(collateralInfo.ledgerFee ?? 0) * 2n;
        if (typeof rawBalance !== 'bigint' || rawBalance < required) {
          return { success: false, error: `Insufficient ${collateralInfo.symbol} balance.` };
        }
      }

      const request: VaultPullRequest = {
        AddMargin: { vault_id: BigInt(vaultId), amount_e8s: amountRaw },
      };
      assertActionBoundContextCurrent(ctx);
      return await ApiClient.runVaultCollateralPull(request, ctx);
    } catch (error) {
      console.error('Error adding exact margin to vault:', error);
      return { success: false, error: error instanceof Error ? error.message : 'Unknown error adding margin' };
    }
  }, vaultId, { refreshBefore: false, refreshAfter: false });
}

private static async executeBoundRepayment(
  vaultId: number,
  operation: () => Promise<VaultOperationResult>,
): Promise<VaultOperationResult> {
  // Bound financial actions fail closed instead of waiting through another
  // mutation. Waiting here can consume Oisy's transient user activation and
  // can also outlive the wallet session captured by the click handler.
  if (ApiClient.operationInProgress) {
    return { success: false, error: 'Another transaction is still processing. Wait for it to finish, then refresh before trying again.' };
  }
  ApiClient.operationInProgress = true;
  ApiClient.operationTimestamps.set(vaultId, Date.now());
  try {
    return await operation();
  } finally {
    ApiClient.operationInProgress = false;
    ApiClient.operationTimestamps.delete(vaultId);
  }
}

/** Route both repayment substeps through the same click-owned Oisy agent. */
private static async getBoundRepaymentActor(ctx: ActionBoundContext): Promise<_SERVICE> {
  assertActionBoundContextCurrent(ctx);
  if (!isOisyWallet()) return ApiClient.getBoundAuthenticatedActor(ctx);
  const signerAgent = getRepaymentOisySignerAgent(Principal.fromText(ctx.expectedPrincipalText));
  assertActionBoundContextCurrent(ctx);
  return createOisyActor(CONFIG.currentCanisterId, rumi_backendIDL, signerAgent) as _SERVICE;
}

private static async ensureBoundRepaymentAllowance(
  ctx: ActionBoundContext,
  ledgerId: string,
  approvalAmount: bigint,
  onApprovalDispatch: () => void,
): Promise<void> {
  assertActionBoundContextCurrent(ctx);
  if (isOisyWallet()) {
    // Reuse the action-owned signer opened by this repayment click. PNP's
    // independent legacy signer must not replace or close this channel.
    const signerAgent = getRepaymentOisySignerAgent(Principal.fromText(ctx.expectedPrincipalText));
    const ledgerActor = createOisyActor(ledgerId, CONFIG.icusd_ledgerIDL, signerAgent);
    assertActionBoundContextCurrent(ctx);
    onApprovalDispatch();
    const approval = await ledgerActor.icrc2_approve({
      amount: approvalAmount,
      spender: { owner: Principal.fromText(CONFIG.currentCanisterId), subaccount: [] },
      expires_at: largeApprovalExpiry(), expected_allowance: [], memo: [], fee: [],
      from_subaccount: [], created_at_time: [],
    });
    assertActionBoundContextCurrent(ctx);
    if (!('Ok' in approval)) {
      const detail = approval.Err && typeof approval.Err === 'object' ? Object.keys(approval.Err)[0] : String(approval.Err);
      throw new Error(`Repayment approval failed: ${detail}`);
    }
    return;
  }

  // Oisy must reach its signer without an intervening allowance query. Other
  // wallets can avoid a redundant approval when the exact large allowance is
  // already present. Both paths keep that allowance time-bounded.
  if (!isOisyWallet()) {
    const current = await walletOperations.checkCollateralAllowanceBound(
      ctx, CONFIG.currentCanisterId, ledgerId,
    );
    assertActionBoundContextCurrent(ctx);
    if (current >= approvalAmount) return;
  }

  onApprovalDispatch();
  const approval = await walletOperations.approveCollateralTransferBound(
    ctx, approvalAmount, CONFIG.currentCanisterId, ledgerId,
  );
  assertActionBoundContextCurrent(ctx);
  if (!approval.success) throw new Error(approval.error || 'Repayment approval failed');
}

/** Read-only replicated valuation: intentionally anonymous, despite being an update. */
static async getThreeUsdRepaymentQuote(vaultId: number, maximum: bigint): Promise<ThreeUsdRepaymentQuote> {
  if (!Number.isSafeInteger(vaultId) || vaultId < 0 || maximum <= 0n || maximum > NAT64_MAX) {
    throw new Error('Enter a valid vault and positive 3USD maximum.');
  }
  const result = await publicActor.get_three_usd_repayment_quote(BigInt(vaultId), maximum);
  if ('Err' in result) throw new Error(ApiClient.formatProtocolError(result.Err));
  return result.Ok;
}

static async getMyThreeUsdRepaymentBound(ctx: ActionBoundContext): Promise<ThreeUsdRepaymentReceipt | null> {
  const actor = await ApiClient.getBoundRepaymentActor(ctx);
  assertActionBoundContextCurrent(ctx);
  const result = await actor.get_my_three_usd_repayment();
  assertActionBoundContextCurrent(ctx);
  const receipt = result[0] ?? null;
  if (receipt && isThreeUsdReceiptFinal(receipt)) clearThreeUsdRepayment(ctx.expectedPrincipalText, receipt.operation_id);
  return receipt;
}

/** Retain exact arguments before any approval, including across reloads and lost replies. */
static async repayToVaultWithThreeUsdBound(
  ctx: ActionBoundContext,
  quote: ThreeUsdRepaymentQuote | null,
  resume?: SavedThreeUsdRepayment,
): Promise<VaultOperationResult & { receipt?: ThreeUsdRepaymentReceipt }> {
  const vaultId = Number(resume?.vaultId ?? quote?.vault_id);
  let receipt: ThreeUsdRepaymentReceipt | undefined;
  const result = await ApiClient.executeBoundRepayment(vaultId, async () => {
    let approvalMayHaveMutated = false;
    let repaymentDispatched = false;
    try {
      assertActionBoundContextCurrent(ctx);
      const saved = readThreeUsdRepayment(ctx.expectedPrincipalText);
      if (resume ? JSON.stringify(saved) !== JSON.stringify(resume) : saved !== null) {
        throw new Error('A saved 3USD repayment must be checked or resumed with its exact original arguments.');
      }
      if (resume && (resume.owner !== ctx.expectedPrincipalText || resume.backend !== CONFIG.currentCanisterId)) {
        throw new Error('The saved repayment belongs to another wallet or deployment.');
      }
      if (!resume) {
        if (!quote) throw new Error('Refresh the 3USD quote before repayment.');
        validateThreeUsdQuote(quote, ctx.expectedPrincipalText, vaultId, quote.max_three_usd_e8s);
      }
      const actor = await ApiClient.getBoundRepaymentActor(ctx);
      assertActionBoundContextCurrent(ctx);
      const latest = (await actor.get_my_three_usd_repayment())[0];
      assertActionBoundContextCurrent(ctx);
      if (latest && resume && latest.operation_id === BigInt(resume.operationId)) {
        if (latest.vault_id !== BigInt(resume.vaultId) || latest.ledger.toText() !== resume.ledger) throw new Error('The retained receipt does not match the saved repayment. Contact support.');
        if (isThreeUsdReceiptFinal(latest)) {
          receipt = latest;
          clearThreeUsdRepayment(ctx.expectedPrincipalText, latest.operation_id);
          return { success: 'Completed' in latest.phase, error: latest.error[0] };
        }
      } else if (latest && !isThreeUsdReceiptFinal(latest)) {
        // A different browser may have submitted it. Surface its recovery
        // controls immediately instead of leaving an apparently usable Pay button.
        receipt = latest;
        return { success: false, ambiguous: true, error: 'A retained repayment must be resolved before another payment.' };
      } else if (latest && resume && latest.operation_id >= BigInt(resume.operationId)) {
        throw new Error('A different retained repayment must be resolved before a new payment. Check the saved repayment.');
      }
      if (!resume) validateThreeUsdQuote(quote!, ctx.expectedPrincipalText, vaultId, quote!.max_three_usd_e8s);
      const request = resume ?? prepareThreeUsdRepayment(quote!, latest?.operation_id ?? 0n);
      saveThreeUsdRepayment(request);
      await ApiClient.ensureBoundRepaymentAllowance(ctx, request.ledger, BigInt(request.maxThreeUsdE8s), () => { approvalMayHaveMutated = true; });
      assertActionBoundContextCurrent(ctx);
      if (JSON.stringify(readThreeUsdRepayment(ctx.expectedPrincipalText)) !== JSON.stringify(request)) {
        throw new Error('The saved request changed or was cancelled during approval. No repayment was submitted.');
      }
      if (!resume) validateThreeUsdQuote(quote!, ctx.expectedPrincipalText, vaultId, BigInt(request.maxThreeUsdE8s));
      saveThreeUsdRepayment({ ...request, stage: 'submitted' });
      repaymentDispatched = true;
      const reply = await actor.repay_to_vault_with_three_usd({
        vault_id: BigInt(request.vaultId), operation_id: BigInt(request.operationId),
        ledger: Principal.fromText(request.ledger),
        max_three_usd_e8s: BigInt(request.maxThreeUsdE8s), min_debt_reduction_e8s: BigInt(request.minDebtReductionE8s),
      });
      repaymentDispatched = false;
      if ('Err' in reply) return { success: false, approvalMayHaveMutated, error: ApiClient.formatProtocolError(reply.Err) };
      const returned = reply.Ok;
      if (returned.operation_id !== BigInt(request.operationId) || returned.vault_id !== BigInt(request.vaultId) ||
          returned.ledger.toText() !== request.ledger || returned.three_usd_amount_e8s > BigInt(request.maxThreeUsdE8s)) {
        throw new Error('The returned receipt does not match the saved payment. Check its status before taking another action.');
      }
      receipt = returned;
      if (isThreeUsdReceiptFinal(receipt)) clearThreeUsdRepayment(ctx.expectedPrincipalText, receipt.operation_id);
      return {
        success: 'Completed' in receipt.phase,
        ambiguous: !isThreeUsdReceiptFinal(receipt), approvalMayHaveMutated,
        error: receipt.error[0],
      };
    } catch (error) {
      return { success: false, ambiguous: repaymentDispatched, approvalMayHaveMutated,
        error: error instanceof Error ? error.message : 'The repayment outcome could not be confirmed. Check its saved status.' };
    }
  });
  return { ...result, receipt };
}

/** Verify a ledger block for the retained operation; this never starts a fresh payment. */
static async reconcileThreeUsdRepaymentBound(ctx: ActionBoundContext, operationId: bigint, blockIndex: bigint): Promise<ThreeUsdRepaymentReceipt> {
  const actor = await ApiClient.getBoundRepaymentActor(ctx);
  assertActionBoundContextCurrent(ctx);
  const reply = await actor.reconcile_three_usd_repayment(operationId, blockIndex);
  assertActionBoundContextCurrent(ctx);
  if ('Err' in reply) throw new Error(ApiClient.formatProtocolError(reply.Err));
  if (reply.Ok.operation_id !== operationId) throw new Error('The reconciliation returned a different operation.');
  if (isThreeUsdReceiptFinal(reply.Ok)) clearThreeUsdRepayment(ctx.expectedPrincipalText, operationId);
  return reply.Ok;
}

/** Exact, wallet-session-bound icUSD repayment. */
static async repayToVaultBound(
  ctx: ActionBoundContext,
  vaultId: number,
  amountE8s: bigint,
): Promise<VaultOperationResult> {
  return ApiClient.executeBoundRepayment(vaultId, async () => {
    let approvalMayHaveMutated = false;
    let repaymentDispatched = false;
    try {
      assertActionBoundContextCurrent(ctx);
      if (!Number.isSafeInteger(vaultId) || vaultId < 0 || amountE8s <= 0n || amountE8s > NAT64_MAX) {
        return { success: false, error: 'Vault ID and repayment amount must be valid positive values.' };
      }
      if (vaultId !== 51 && amountE8s < MIN_REPAY_E8S) {
        return { success: false, error: `Amount too low. Minimum repayment amount: ${Number(MIN_REPAY_E8S) / E8S} icUSD` };
      }

      const actor = await ApiClient.getBoundRepaymentActor(ctx);
      assertActionBoundContextCurrent(ctx);
      await ApiClient.ensureBoundRepaymentAllowance(
        ctx,
        CONFIG.currentIcusdLedgerId,
        100_000_000_000_000_000n,
        () => { approvalMayHaveMutated = true; },
      );
      assertActionBoundContextCurrent(ctx);
      repaymentDispatched = true;
      const result = await actor.repay_to_vault({ vault_id: BigInt(vaultId), amount: amountE8s });
      // A decoded Candid result proves the transport outcome is no longer
      // ambiguous. Keep later local formatting failures out of the
      // "submitted but unknown" recovery path.
      repaymentDispatched = false;
      if ('Ok' in result) return { success: true, vaultId, blockIndex: Number(result.Ok) };
      return { success: false, error: ApiClient.formatProtocolError(result.Err), approvalMayHaveMutated };
    } catch (error) {
      const detail = error instanceof Error ? error.message : 'Unknown repayment error';
      if (repaymentDispatched) {
        return {
          success: false,
          ambiguous: true,
          approvalMayHaveMutated,
          error: `The repayment was submitted but no typed result was received. Check the vault and ledger before retrying. ${detail}`,
        };
      }
      return { success: false, approvalMayHaveMutated, error: detail };
    }
  });
}

/** Exact, wallet-session-bound compound repayment and close. */
static async repayAndCloseVaultBound(
  ctx: ActionBoundContext,
  vaultId: number,
  amountE8s: bigint,
  collateralType?: string,
): Promise<VaultOperationResult> {
  return ApiClient.executeBoundRepayment(vaultId, async () => {
    let approvalMayHaveMutated = false;
    let repaymentDispatched = false;
    try {
      assertActionBoundContextCurrent(ctx);
      if (!Number.isSafeInteger(vaultId) || vaultId < 0 || amountE8s <= 0n || amountE8s > NAT64_MAX) {
        return { success: false, error: 'Vault ID and repayment amount must be valid positive values.' };
      }
      const actor = await ApiClient.getBoundRepaymentActor(ctx);
      assertActionBoundContextCurrent(ctx);
      await ApiClient.ensureBoundRepaymentAllowance(
        ctx,
        CONFIG.currentIcusdLedgerId,
        100_000_000_000_000_000n,
        () => { approvalMayHaveMutated = true; },
      );
      assertActionBoundContextCurrent(ctx);
      repaymentDispatched = true;
      const result = await actor.repay_and_close_vault({ vault_id: BigInt(vaultId), amount: amountE8s });
      repaymentDispatched = false;
      if ('Ok' in result) {
        return {
          success: true,
          vaultId,
          blockIndex: Number(result.Ok.repay_block_index),
          xrpClaimId: recordWithdrawalClaim(ctx, vaultId, collateralType, result.Ok.collateral_return_block_index[0]),
          message: `Vault #${vaultId} closed.`,
        };
      }
      return { success: false, error: ApiClient.formatProtocolError(result.Err), approvalMayHaveMutated };
    } catch (error) {
      const detail = error instanceof Error ? error.message : 'Unknown repay-and-close error';
      if (repaymentDispatched) {
        return {
          success: false,
          ambiguous: true,
          approvalMayHaveMutated,
          error: `The repay-and-close call was submitted but no typed result was received. Check the vault and ledger before retrying. ${detail}`,
        };
      }
      return { success: false, approvalMayHaveMutated, error: detail };
    }
  });
}

/** Exact, wallet-session-bound ckUSDC/ckUSDT repayment. */
static async repayToVaultWithStableBound(
  ctx: ActionBoundContext,
  vaultId: number,
  amountE8s: bigint,
  tokenType: 'CKUSDT' | 'CKUSDC',
): Promise<VaultOperationResult> {
  return ApiClient.executeBoundRepayment(vaultId, async () => {
    let approvalMayHaveMutated = false;
    let repaymentDispatched = false;
    try {
      assertActionBoundContextCurrent(ctx);
      if (!Number.isSafeInteger(vaultId) || vaultId < 0 || amountE8s <= 0n || amountE8s > NAT64_MAX) {
        return { success: false, error: 'Vault ID and repayment amount must be valid positive values.' };
      }
      if (amountE8s % 100n !== 0n) {
        return { success: false, error: 'Stablecoin repayment supports at most 6 decimal places.' };
      }
      if (vaultId !== 51 && amountE8s < MIN_REPAY_E8S) {
        return { success: false, error: `Amount too low. Minimum repayment amount: ${Number(MIN_REPAY_E8S) / E8S}` };
      }

      const actor = await ApiClient.getBoundRepaymentActor(ctx);
      assertActionBoundContextCurrent(ctx);
      const ledgerId = CONFIG.getStableLedgerId(tokenType);
      await ApiClient.ensureBoundRepaymentAllowance(
        ctx,
        ledgerId,
        1_000_000_000_000_000n,
        () => { approvalMayHaveMutated = true; },
      );
      assertActionBoundContextCurrent(ctx);
      repaymentDispatched = true;
      const token_type = tokenType === 'CKUSDT' ? { CKUSDT: null } as const : { CKUSDC: null } as const;
      const result = await actor.repay_to_vault_with_stable({
        vault_id: BigInt(vaultId), amount: amountE8s, token_type,
      });
      repaymentDispatched = false;
      if ('Ok' in result) return { success: true, vaultId, blockIndex: Number(result.Ok) };
      return { success: false, error: ApiClient.formatProtocolError(result.Err), approvalMayHaveMutated };
    } catch (error) {
      const detail = error instanceof Error ? error.message : 'Unknown stablecoin repayment error';
      if (repaymentDispatched) {
        return {
          success: false,
          ambiguous: true,
          approvalMayHaveMutated,
          error: `The stablecoin repayment was submitted but no typed result was received. Check the vault and ledger before retrying. ${detail}`,
        };
      }
      return { success: false, approvalMayHaveMutated, error: detail };
    }
  });
}


/**
 * Repay icUSD to a vault.
 *
 * For Oisy wallets: if the icUSD allowance is insufficient, batches
 * icrc2_approve + repay_to_vault into a single ICRC-112 popup.
 */
static async repayToVault(vaultId: number, icusdAmount: number): Promise<VaultOperationResult> {
  return ApiClient.executeSequentialOperation(async () => {
    try {
      console.log(`Repaying ${icusdAmount} icUSD to vault #${vaultId}`);

      // Validate input is finite before any calculations
      if (!isFinite(icusdAmount) || icusdAmount <= 0) {
        return {
          success: false,
          error: `Invalid repayment amount: ${icusdAmount}. Amount must be a finite positive number.`
        };
      }

      if (vaultId !== 51 && Math.floor(icusdAmount * E8S) < Number(MIN_REPAY_E8S)) {
        return {
          success: false,
          error: `Amount too low. Minimum repayment amount: ${Number(MIN_REPAY_E8S) / E8S} icUSD`
        };
      }

      const amountE8s = BigInt(Math.floor(icusdAmount * E8S));
      const actor = await ApiClient.getAuthenticatedActor();
      const vaultArg = {
        vault_id: BigInt(vaultId),
        amount: amountE8s
      };

      // Snapshot pre-repay borrowed amount for the Oisy false-negative
      // verifier. Repay reduces borrowed by `amount`; interest accrual
      // (timer-driven, slow) can offset the reduction slightly so we
      // accept any directional decrease >= 50% of expected as a landed
      // op. Anything smaller would be too noisy.
      // Oisy reads the warm sync cache (no network await inside the click
      // gesture window); non-Oisy awaits a fresh snapshot.
      const beforeBorrowed = isOisyWallet() ? ApiClient.getCachedRawBorrowedE8s(vaultId) : await ApiClient.getRawBorrowedE8s(vaultId);

      const verifyRepayLanded = async () => {
        if (beforeBorrowed === null) return false;
        const after = await ApiClient.getRawBorrowedE8s(vaultId);
        if (after === null) return false;
        // Borrowed went down by at least half the requested amount.
        // (Interest accrual since the snapshot can shrink the visible
        // delta; full debt close can put `after` at 0.)
        const drop = beforeBorrowed - after;
        return drop >= (amountE8s * 50n) / 100n || after === 0n;
      };

      // ─── Oisy ICRC-112 batched path ───
      // Always batch approve+repay — skipping the allowance check eliminates an
      // async canister query that burns the browser user gesture context. The approve
      // is idempotent (overwrites with a large allowance each time).
      const signerAgent = isOisyWallet() ? await pnp.getSignerAgent() : null;
      if (signerAgent) {
        console.log(`[Oisy] Sequential icUSD approve + repay_to_vault`);
        const LARGE_APPROVAL = BigInt(100_000_000_000_000_000); // 1B icUSD in e8s
        const icusdLedgerActor = await walletStore.getActor(
          CONFIG.currentIcusdLedgerId, CONFIG.icusd_ledgerIDL
        ) as any;

        // 1) Approve icUSD (first consent screen, Tier 1 native).
        const approveResult = await icusdLedgerActor.icrc2_approve({
          amount: LARGE_APPROVAL,
          spender: { owner: Principal.fromText(CONFIG.currentCanisterId), subaccount: [] },
          expires_at: largeApprovalExpiry(), expected_allowance: [], memo: [], fee: [],
          from_subaccount: [], created_at_time: []
        });
        if (approveResult && 'Err' in approveResult) {
          return { success: false, error: `icUSD approval failed: ${JSON.stringify(approveResult.Err)}` };
        }

        // 2) repay_to_vault (second consent screen), guarded against _arr.
        const result = await callWithOisyFalseNegativeGuard(
          () => actor.repay_to_vault(vaultArg),
          verifyRepayLanded,
          `Oisy repay ${icusdAmount} icUSD to vault #${vaultId}`
        );

        if (isOisyLandedSentinel(result)) {
          return { success: true, vaultId, blockIndex: undefined, oisyResilient: true };
        }

        if ('Ok' in result) {
          return { success: true, vaultId, blockIndex: Number(result.Ok) };
        } else {
          return { success: false, error: ApiClient.formatProtocolError(result.Err) };
        }
      }

      // ─── Standard path (non-Oisy) ───
      const result = await callWithOisyFalseNegativeGuard(
        () => actor.repay_to_vault(vaultArg),
        verifyRepayLanded,
        `repay ${icusdAmount} icUSD to vault #${vaultId}`
      );

      if (isOisyLandedSentinel(result)) {
        return { success: true, vaultId, blockIndex: undefined, oisyResilient: true };
      }

      if ('Ok' in result) {
        return {
          success: true,
          vaultId,
          blockIndex: Number(result.Ok)
        };
      } else {
        return {
          success: false,
          error: ApiClient.formatProtocolError(result.Err)
        };
      }
    } catch (err) {
      console.error('Error repaying to vault:', err);
      return {
        success: false,
        error: err instanceof Error ? err.message : 'Unknown error repaying to vault'
      };
    }
  }, vaultId);
}

/**
 * Compound repay + close in a single canister call.
 *
 * Combines what would otherwise be `repay_to_vault` followed by
 * `withdraw_and_close_vault` into one call so Oisy wallets see 2 consent
 * screens (approve icUSD + this call) instead of 4. Use this when the user
 * wants to close a vault that still has outstanding debt — the backend
 * pulls the icUSD, zeroes the debt, returns all collateral, and removes
 * the vault under a single GuardPrincipal.
 *
 * Atomicity: if the repay phase fails, no state mutates. If the collateral
 * return fails after repay succeeded, the vault stays open with debt=0 and
 * the full collateral — recoverable via the existing
 * `withdrawCollateralAndCloseVault` call. The error message surfaces this.
 */
static async repayAndCloseVault(vaultId: number, icusdAmount: number): Promise<VaultOperationResult> {
  return ApiClient.executeSequentialOperation(async () => {
    try {
      console.log(`Repaying ${icusdAmount} icUSD and closing vault #${vaultId}`);

      if (!isFinite(icusdAmount) || icusdAmount <= 0) {
        return {
          success: false,
          error: `Invalid repayment amount: ${icusdAmount}. Amount must be a finite positive number.`
        };
      }

      // Explicit close retains the backend's subminimum-debt recovery path.
      if (Math.floor(icusdAmount * E8S) < 1) {
        return { success: false, error: 'Repayment must be at least one icUSD e8.' };
      }

      const amountE8s = BigInt(Math.floor(icusdAmount * E8S));
      const actor = await ApiClient.getAuthenticatedActor();
      const vaultArg = {
        vault_id: BigInt(vaultId),
        amount: amountE8s
      };

      // _arr verifier: the compound succeeded if the vault is gone. We can't
      // use the borrowed-amount snapshot (vault is removed, snapshot lookup
      // returns null) — query vault existence directly.
      const verifyRepayCloseLanded = async () => {
        const snap = await ApiClient.fetchVaultRawSnapshot(vaultId);
        if (!snap) return false;
        // Vault either fully gone, or husk with zero collateral and zero debt.
        if (!snap.exists) return true;
        return snap.collateralAmount === 0n && snap.borrowedIcusd === 0n;
      };

      // ─── Oisy path: sequential approve + repay_and_close_vault ───
      const signerAgent = isOisyWallet() ? await pnp.getSignerAgent() : null;
      if (signerAgent) {
        console.log(`[Oisy] Sequential icUSD approve + repay_and_close_vault`);
        const LARGE_APPROVAL = BigInt(100_000_000_000_000_000); // 1B icUSD in e8s
        const icusdLedgerActor = await walletStore.getActor(
          CONFIG.currentIcusdLedgerId, CONFIG.icusd_ledgerIDL
        ) as any;

        // 1) Approve icUSD (first consent screen, Tier 1 native).
        const approveResult = await icusdLedgerActor.icrc2_approve({
          amount: LARGE_APPROVAL,
          spender: { owner: Principal.fromText(CONFIG.currentCanisterId), subaccount: [] },
          expires_at: largeApprovalExpiry(), expected_allowance: [], memo: [], fee: [],
          from_subaccount: [], created_at_time: []
        });
        if (approveResult && 'Err' in approveResult) {
          return { success: false, error: `icUSD approval failed: ${JSON.stringify(approveResult.Err)}` };
        }

        // 2) repay_and_close_vault (second consent screen), guarded against _arr.
        const result = await callWithOisyFalseNegativeGuard(
          () => actor.repay_and_close_vault(vaultArg),
          verifyRepayCloseLanded,
          `Oisy repay_and_close vault #${vaultId} (${icusdAmount} icUSD)`
        );

        if (isOisyLandedSentinel(result)) {
          return {
            success: true,
            vaultId,
            message: `Vault #${vaultId} closed (confirmed on-chain after wallet error).`,
            oisyResilient: true,
          };
        }

        if ('Ok' in result) {
          return {
            success: true,
            vaultId,
            blockIndex: Number(result.Ok.repay_block_index),
            message: `Vault #${vaultId} closed. Repay block: ${result.Ok.repay_block_index}, collateral return block: ${result.Ok.collateral_return_block_index?.[0] ?? 'none'}.`,
          };
        }
        return { success: false, error: ApiClient.formatProtocolError(result.Err) };
      }

      // ─── Standard path (non-Oisy): user must have already approved icUSD ───
      const result = await callWithOisyFalseNegativeGuard(
        () => actor.repay_and_close_vault(vaultArg),
        verifyRepayCloseLanded,
        `repay_and_close vault #${vaultId} (${icusdAmount} icUSD)`
      );

      if (isOisyLandedSentinel(result)) {
        return {
          success: true,
          vaultId,
          message: `Vault #${vaultId} closed (confirmed on-chain after wallet error).`,
          oisyResilient: true,
        };
      }

      if ('Ok' in result) {
        return {
          success: true,
          vaultId,
          blockIndex: Number(result.Ok.repay_block_index),
          message: `Vault #${vaultId} closed.`,
        };
      }
      return { success: false, error: ApiClient.formatProtocolError(result.Err) };
    } catch (err) {
      console.error('Error in repay_and_close_vault:', err);
      return {
        success: false,
        error: err instanceof Error ? err.message : 'Unknown error in repay_and_close_vault'
      };
    }
  }, vaultId);
}

/**
 * Repay to vault using ckUSDT or ckUSDC (1:1 with icUSD).
 *
 * For Oisy wallets: if the stable allowance is insufficient, batches
 * icrc2_approve + repay_to_vault_with_stable into a single ICRC-112 popup.
 */
static async repayToVaultWithStable(
  vaultId: number,
  amount: number,
  tokenType: 'CKUSDT' | 'CKUSDC'
): Promise<VaultOperationResult> {
  return ApiClient.executeSequentialOperation(async () => {
    try {
      console.log(`Repaying ${amount} ${tokenType} to vault #${vaultId}`);

      // Validate input
      if (!isFinite(amount) || amount <= 0) {
        return {
          success: false,
          error: `Invalid repayment amount: ${amount}. Amount must be a finite positive number.`
        };
      }

      if (vaultId !== 51 && Math.floor(amount * E8S) < Number(MIN_REPAY_E8S)) {
        return {
          success: false,
          error: `Amount too low. Minimum repayment amount: ${Number(MIN_REPAY_E8S) / E8S}`
        };
      }

      const actor = await ApiClient.getAuthenticatedActor();
      const token_type = tokenType === 'CKUSDT' ? { 'CKUSDT' : null } as const : { 'CKUSDC' : null } as const;
      const amountE8s = BigInt(Math.floor(amount * E8S));
      const vaultArgWithToken = {
        vault_id: BigInt(vaultId),
        amount: amountE8s,
        token_type
      };

      // Pre-repay snapshot — same shape as repayToVault.
      // Oisy reads the warm sync cache (no network await inside the click
      // gesture window); non-Oisy awaits a fresh snapshot.
      const beforeBorrowed = isOisyWallet() ? ApiClient.getCachedRawBorrowedE8s(vaultId) : await ApiClient.getRawBorrowedE8s(vaultId);
      const verifyRepayLanded = async () => {
        if (beforeBorrowed === null) return false;
        const after = await ApiClient.getRawBorrowedE8s(vaultId);
        if (after === null) return false;
        const drop = beforeBorrowed - after;
        return drop >= (amountE8s * 50n) / 100n || after === 0n;
      };

      // ─── Oisy ICRC-112 batched path ───
      // Always batch approve+repay — skipping the allowance check eliminates an
      // async canister query that burns the browser user gesture context.
      const signerAgent = isOisyWallet() ? await pnp.getSignerAgent() : null;
      if (signerAgent) {
        console.log(`[Oisy] Batching ${tokenType} approve + repay_to_vault_with_stable`);
        const LARGE_APPROVAL = BigInt(1_000_000_000_000_000); // 1B in e6s
        const stableLedgerId = CONFIG.getStableLedgerId(tokenType);
        const stableLedgerActor = await walletStore.getActor(
          stableLedgerId, CONFIG.icusd_ledgerIDL
        ) as any;

        // 1) Approve stable token (first consent screen, Tier 1 native).
        const approveResult = await stableLedgerActor.icrc2_approve({
          amount: LARGE_APPROVAL,
          spender: { owner: Principal.fromText(CONFIG.currentCanisterId), subaccount: [] },
          expires_at: largeApprovalExpiry(), expected_allowance: [], memo: [], fee: [],
          from_subaccount: [], created_at_time: []
        });
        if (approveResult && 'Err' in approveResult) {
          return { success: false, error: `${tokenType} approval failed: ${JSON.stringify(approveResult.Err)}` };
        }

        // 2) repay_to_vault_with_stable (second consent screen), guarded against _arr.
        const result = await callWithOisyFalseNegativeGuard(
          () => actor.repay_to_vault_with_stable(vaultArgWithToken),
          verifyRepayLanded,
          `Oisy repay ${amount} ${tokenType} to vault #${vaultId}`
        );

        if (isOisyLandedSentinel(result)) {
          return { success: true, vaultId, blockIndex: undefined, oisyResilient: true };
        }

        if ('Ok' in result) {
          return { success: true, vaultId, blockIndex: Number(result.Ok) };
        } else {
          return { success: false, error: ApiClient.formatProtocolError(result.Err) };
        }
      }

      // ─── Standard path (non-Oisy, or Oisy with sufficient allowance) ───
      const result = await callWithOisyFalseNegativeGuard(
        () => actor.repay_to_vault_with_stable(vaultArgWithToken),
        verifyRepayLanded,
        `repay ${amount} ${tokenType} to vault #${vaultId}`
      );

      if (isOisyLandedSentinel(result)) {
        return { success: true, vaultId, blockIndex: undefined, oisyResilient: true };
      }

      if ('Ok' in result) {
        return {
          success: true,
          vaultId,
          blockIndex: Number(result.Ok)
        };
      } else {
        return {
          success: false,
          error: ApiClient.formatProtocolError(result.Err)
        };
      }
    } catch (err) {
      console.error('Error repaying with stable token:', err);
      return {
        success: false,
        error: err instanceof Error ? err.message : 'Unknown error repaying with stable token'
      };
    }
  }, vaultId);
}

  /**
   * Close a vault - with enhanced error handling for auto-removed vaults
   */
  static async closeVault(vaultId: number): Promise<VaultOperationResult> {
    return ApiClient.executeSequentialOperation(async () => {
      // REMOVE: this.operationTimestamps.set(vaultId, Date.now());

      try {
        console.log(`Closing vault #${vaultId}`);
        
        // Verify vault access first. Oisy reads the synchronous snapshot cache
        // and builds the actor directly — verifyVaultAccess does a getVaultById
        // query that would burn the gesture window and block the signer popup.
        let actor: any;
        let isEmpty: boolean;
        if (isOisyWallet()) {
          const snap = ApiClient.getCachedRawSnapshot(vaultId);
          if (!snap) {
            return {
              success: false,
              error: 'Vault state is unavailable. Refresh vault data and try again.',
              vaultId
            };
          }
          actor = await ApiClient.getAuthenticatedActor();
          isEmpty = snap.icpMargin === 0n && snap.borrowedIcusd === 0n;
        } else {
          const access = await ApiClient.verifyVaultAccess(vaultId);
          if (access.error) {
            // Special case for already closed vaults
            if (access.error === 'Vault not found') {
              return {
                success: true,
                message: `Vault #${vaultId} is already closed.`,
                vaultId
              };
            }
            return { success: false, error: access.error };
          }
          actor = access.actor;
          isEmpty = access.vault.icpMargin === 0 && access.vault.borrowedIcusd === 0;
        }

        // If vault exists but has no collateral and no debt, treat as already closed
        if (isEmpty) {
          return {
            success: true,
            message: `Vault #${vaultId} is empty and will be automatically closed.`,
            vaultId
          };
        }
  
        // Execute close operation
        // close_vault deletes the vault from canister state when it has
        // no collateral and no debt. Verifier: vault no longer present.
        type CloseVaultResult = { Ok: [] | [bigint] } | { Err: ProtocolError };
        const result = await callWithOisyFalseNegativeGuard<CloseVaultResult>(
          () => actor.close_vault(BigInt(vaultId)) as Promise<CloseVaultResult>,
          async () => {
            const snap = await ApiClient.fetchVaultRawSnapshot(vaultId);
            // Either snapshot says vault is gone, or both collateral
            // and borrowed are now zero (canister may keep a husk).
            if (!snap) return false;
            if (!snap.exists) return true;
            return snap.collateralAmount === 0n && snap.borrowedIcusd === 0n;
          },
          `close_vault #${vaultId}`
        );

        if (isOisyLandedSentinel(result)) {
          return {
            success: true,
            vaultId,
            message: `Successfully closed vault #${vaultId}`,
            oisyResilient: true,
          };
        }

        if ('Ok' in result) {
          return {
            success: true,
            vaultId,
            message: `Successfully closed vault #${vaultId}`
          };
        }

        const errorMsg = ApiClient.formatProtocolError(result.Err);
        return {
          success: false,
          error: errorMsg
        };
        
      } catch (error) {
        // Handle specific error cases
        const errorMsg = error?.toString() || '';
        if (ApiClient.isVaultNotFoundError(errorMsg)) {
          return {
            success: true,
            message: `Vault #${vaultId} has already been closed.`,
            vaultId
          };
        }
        
        return {
          success: false,
          error: error instanceof Error ? error.message : 'Unknown error closing vault'
        };
      }
      // REMOVE: The finally block with timestamp deletion
    }, vaultId); // ADD: vaultId parameter here
  }

  /**
   * Clear the vault cache to force refresh on next request
   */
  static clearVaultCache(): void {
    ApiClient.vaultCache = {
      vaults: [],
      timestamp: 0,
      loading: false
    };
    // FE-002: drop the raw snapshots backing the Oisy `_arr` verifiers too,
    // so wallet connect/disconnect (which both call this) can't leave a
    // previous wallet's pre-op state behind.
    clearRawSnapshots();
  }

  // Cache to store user vaults data with timestamp
  private static vaultCache: {
    vaults: VaultDTO[],
    timestamp: number,
    loading: boolean  // Add loading flag to prevent duplicate requests
  } = {
    vaults: [],
    timestamp: 0,
    loading: false
  };

  /**
   * Get the current user's vaults with caching and request deduplication
   */
  static async getUserVaults(forceRefresh = false): Promise<VaultDTO[]> {
    const walletState = get(walletStore);
    const userPrincipal = walletState.principal;
    
    if (!userPrincipal) {
      return [];
    }

    const principalStr = userPrincipal.toString();
    const cacheKey = `get_vaults_${principalStr}`;
    
    // Use request deduplication to prevent multiple simultaneous calls
    return RequestDeduplicator.deduplicate(cacheKey, async () => {
      try {
        const now = Date.now();
        
        // Use cache if it's less than 5 seconds old and not forcing refresh
        if (!forceRefresh && 
            !ApiClient.vaultCache.loading &&
            now - ApiClient.vaultCache.timestamp < 5000 && 
            ApiClient.vaultCache.vaults.length > 0) {
          console.log('Using cached vaults:', ApiClient.vaultCache.vaults);
          return ApiClient.vaultCache.vaults;
        }
        
        // Set loading flag to prevent duplicate requests
        ApiClient.vaultCache.loading = true;
        
        // Use anonymous actor for read-only queries — avoids Oisy signer popups
        const principalForQuery = userPrincipal || Principal.fromText(principalStr);

        console.log(`Fetching vaults for principal: ${principalStr}`);
        const canisterVaults = await publicActor.get_vaults([principalForQuery]);
        console.log('Raw canister vaults data:', canisterVaults);

        // Keep the sync raw-snapshot caches warm so the Oisy click-path
        // verifiers can read pre-op state without a network await.
        warmRawSnapshots(principalStr, canisterVaults.map((cv: any) => [Number(cv.vault_id), { collateralAmount: BigInt(cv.collateral_amount), borrowedIcusd: BigInt(cv.borrowed_icusd_amount), icpMargin: BigInt(cv.icp_margin_amount) }]));
        
        // Get protocol status for ICP price calculation
        const status = await QueryOperations.getProtocolStatus();
        const icpPrice = status.lastIcpRate;
        
        // Transform canister vaults to our frontend model
        const vaults: VaultDTO[] = [];
        
        // Sort vaults by ID to ensure consistent ordering
        const sortedVaults = [...canisterVaults].sort((a, b) => 
          Number(a.vault_id) - Number(b.vault_id)
        );
        
        for (const v of sortedVaults) {
          // Create a display-friendly ID
          const vaultId = Number(v.vault_id);

          // Resolve collateral type
          const ctRaw = v.collateral_type.toText();
          const ctPrincipal = ctRaw === '2vxsx-fae' ? CANISTER_IDS.ICP_LEDGER : ctRaw;
          const ctInfo = collateralStore.getCollateralInfo(ctPrincipal);
          const ctDecimals = ctInfo?.decimals ?? 8;
          const ctDecimalsFactor = Math.pow(10, ctDecimals);
          const ctSymbol = ctInfo?.symbol ?? collateralStore.getCollateralSymbol(ctPrincipal);

          // Convert raw amounts to human-readable
          const collateralAmount = Number(v.collateral_amount) / ctDecimalsFactor;
          const borrowedIcusd = Number(v.borrowed_icusd_amount) / E8S;

          // icpMargin kept for backward compat (same value as collateralAmount for ICP vaults)
          const icpMargin = Number(v.icp_margin_amount) / E8S;

          console.log(`Processing vault #${vaultId}: ${ctSymbol}=${collateralAmount}, icUSD=${borrowedIcusd}`);

          vaults.push({
            nicpRedemptionClaim: decodeNicpClaim((v as any).nicp_redemption_claim),
            vaultId,
            owner: v.owner.toString(),
            icpMargin,
            borrowedIcusd,
            timestamp: now,
            collateralType: ctPrincipal,
            collateralAmount,
            collateralSymbol: ctSymbol,
            collateralDecimals: ctDecimals,
            accruedInterest: Number((v as any).accrued_interest ?? 0),
          });
        }
        
        // Update cache
        ApiClient.vaultCache = {
          vaults,
          timestamp: now,
          loading: false
        };
        
        console.log('Processed vault DTOs:', vaults);
        return vaults;
      } catch (err) {
        console.error('Error getting user vaults:', err);
        // Clear loading flag on error
        ApiClient.vaultCache.loading = false;
        
        // Return cached data if available, even if it's stale
        if (ApiClient.vaultCache.vaults.length > 0) {
          console.warn('Returning stale cached vaults due to error');
          return ApiClient.vaultCache.vaults;
        }
        throw err;
      }
    });
  }

  /** Owner-authenticated list of unresolved native borrow mint operations. */
  static async getMyPendingBorrowMintsBound(ctx: ActionBoundContext): Promise<BorrowMintStatus[]> {
    assertActionBoundContextCurrent(ctx);
    const actor = await ApiClient.getBoundAuthenticatedActor(ctx);
    assertActionBoundContextCurrent(ctx);
    const result = await actor.get_my_pending_borrow_mints();
    assertActionBoundContextCurrent(ctx);
    return result;
  }

  /** Promote only a caller-supplied candidate block that proves the pinned mint tuple. */
  static async reconcilePendingBorrowMintFromBlockBound(
    ctx: ActionBoundContext,
    vaultId: bigint,
    candidateBlockIndex: bigint,
    borrowedAmountRaw: bigint
  ): Promise<BoundBorrowFromVaultResult> {
    const resultVaultId = vaultId;
    const base = {
      vaultId: resultVaultId,
      blockIndex: null,
      feePaidRaw: null,
      submittedIcusdRaw: borrowedAmountRaw,
    };
    if (candidateBlockIndex < 0n) {
      return { ...base, kind: 'predispatch_aborted', errorMessage: 'Block index must be nonnegative.' };
    }
    if (candidateBlockIndex > 18_446_744_073_709_551_615n) {
      return { ...base, kind: 'predispatch_aborted', errorMessage: 'Block index exceeds the ledger’s nat64 range.' };
    }
    let actor: _SERVICE;
    try {
      assertActionBoundContextCurrent(ctx);
      actor = await ApiClient.getBoundAuthenticatedActor(ctx);
      assertActionBoundContextCurrent(ctx);
    } catch (error) {
      return {
        ...base,
        kind: 'predispatch_aborted',
        errorMessage: error instanceof Error ? error.message : 'Wallet session changed before reconciliation.',
      };
    }
    try {
      const result = await actor.reconcile_pending_borrow_mint_from_block(vaultId, candidateBlockIndex);
      assertActionBoundContextCurrent(ctx);
      if ('Ok' in result) {
        return {
          ...base,
          kind: 'dispatched_ok',
          blockIndex: BigInt(result.Ok.block_index) <= BigInt(Number.MAX_SAFE_INTEGER)
            ? Number(result.Ok.block_index)
            : BigInt(result.Ok.block_index),
          feePaidRaw: BigInt(result.Ok.fee_amount_paid),
          errorMessage: null,
        };
      }
      return {
        ...base,
        kind: 'dispatched_err',
        errorMessage: ApiClient.formatProtocolError(result.Err),
      };
    } catch (error) {
      return {
        ...base,
        kind: 'ambiguous_transport',
        errorMessage: error instanceof Error ? error.message : 'Reconciliation outcome is unknown; refresh the pending journal.',
      };
    }
  }

  /**
   * Withdraw collateral (ICP) from a vault
   */
  static async withdrawCollateral(vaultId: number): Promise<VaultOperationResult> {
    return ApiClient.executeSequentialOperation(async () => {
      // REMOVE: this.operationTimestamps.set(vaultId, Date.now());
      
      try {
        console.log(`Withdrawing collateral from vault #${vaultId}`);

        // Get the authenticated actor
        const actor = await ApiClient.getAuthenticatedActor();

        // Snapshot for the Oisy false-negative verifier. Full withdraw
        // takes collateral to zero (and may auto-close the vault).
        // Oisy reads the warm sync cache (no network await inside the click
        // gesture window); non-Oisy awaits a fresh snapshot.
        const beforeCollateral = isOisyWallet() ? ApiClient.getCachedRawCollateralAmount(vaultId) : await ApiClient.getRawCollateralAmount(vaultId);

        const result = await callWithOisyFalseNegativeGuard(
          () => actor.withdraw_collateral(BigInt(vaultId)),
          async () => {
            // Either vault is gone (auto-closed) or collateral dropped
            // by at least 95% of the pre-call value.
            const snap = await ApiClient.fetchVaultRawSnapshot(vaultId);
            if (!snap) return false;
            if (!snap.exists) return true;
            if (beforeCollateral === null) return false;
            const drop = beforeCollateral - snap.collateralAmount;
            return drop >= (beforeCollateral * 95n) / 100n;
          },
          `withdraw_collateral from vault #${vaultId}`
        );

        if (isOisyLandedSentinel(result)) {
          return {
            success: true,
            blockIndex: undefined,
            vaultId,
            message: `Successfully withdrew collateral from vault #${vaultId}. If the vault had no debt, it may have been automatically closed.`,
            oisyResilient: true,
          };
        }

        if ('Ok' in result) {
          const blockIndex = Number(result.Ok);

          // IMPORTANT: Add a note about the vault possibly being auto-closed
          return {
            success: true,
            blockIndex,
            vaultId,
            message: `Successfully withdrew collateral from vault #${vaultId}. If the vault had no debt, it may have been automatically closed.`
          };
        } else {
          return {
            success: false,
            error: ApiClient.formatProtocolError(result.Err)
          };
        }
      } catch (err) {
        console.error('Error withdrawing collateral:', err);
        return {
          success: false,
          error: err instanceof Error ? err.message : 'Unknown error withdrawing collateral'
        };
      }
      // REMOVE: finally block with timestamp deletion
    }, vaultId); // ADD: vaultId parameter here
  }

  /**
   * Withdraw partial collateral from a vault (keeps CR above minimum)
   * @param decimals Token decimal precision (default 8 for ICP)
   */
  static async withdrawPartialCollateral(vaultId: number, icpAmount: number, decimals: number = 8): Promise<VaultOperationResult> {
    return ApiClient.executeSequentialOperation(async () => {
      try {
        const factor = Math.pow(10, decimals);
        console.log(`Withdrawing ${icpAmount} collateral (decimals=${decimals}) from vault #${vaultId}`);

        // Min amount validated by backend (per-collateral min_collateral_deposit)

        const actor = await ApiClient.getAuthenticatedActor();
        const expectedDelta = BigInt(Math.floor(icpAmount * factor));
        const vaultArg = {
          vault_id: BigInt(vaultId),
          amount: expectedDelta
        };

        // Snapshot for the Oisy false-negative verifier.
        // Oisy reads the warm sync cache (no network await inside the click
        // gesture window); non-Oisy awaits a fresh snapshot.
        const beforeCollateral = isOisyWallet() ? ApiClient.getCachedRawCollateralAmount(vaultId) : await ApiClient.getRawCollateralAmount(vaultId);

        const result = await callWithOisyFalseNegativeGuard(
          () => actor.withdraw_partial_collateral(vaultArg),
          async () => {
            if (beforeCollateral === null) return false;
            const after = await ApiClient.getRawCollateralAmount(vaultId);
            if (after === null) return false;
            const drop = beforeCollateral - after;
            return drop >= (expectedDelta * 95n) / 100n;
          },
          `withdraw_partial_collateral ${icpAmount} from vault #${vaultId}`
        );

        if (isOisyLandedSentinel(result)) {
          return {
            success: true,
            vaultId,
            blockIndex: undefined,
            oisyResilient: true,
          };
        }

        if ('Ok' in result) {
          return {
            success: true,
            vaultId,
            blockIndex: Number(result.Ok)
          };
        } else {
          return {
            success: false,
            error: ApiClient.formatProtocolError(result.Err)
          };
        }
      } catch (err) {
        console.error('Error withdrawing partial collateral:', err);
        return {
          success: false,
          error: err instanceof Error ? err.message : 'Unknown error withdrawing collateral'
        };
      }
    }, vaultId);
  }

    /**
     * Get vault history
     */
    static async getVaultHistory(vaultId: number): Promise<any[]> {
      try {
        // Use anonymous actor for read-only queries — avoids Oisy signer popups.
        // Backend returns `(global_index, event)` tuples; legacy callers want a
        // flat event list, so drop the index here.
        const history = await publicActor.get_vault_history(BigInt(vaultId));
        return (history as any[]).map((pair: any) => pair[1]);
      } catch (err) {
        console.error('Error getting vault history:', err);
        return [];
      }
    }

    /**
     * Get the dynamic interest rate for a specific vault (considers CR-based multiplier + recovery mode).
     * Returns the APR as a decimal (e.g. 0.05 = 5%).
     */
    static async getVaultInterestRate(vaultId: number): Promise<number | null> {
      try {
        const result = await publicActor.get_vault_interest_rate(BigInt(vaultId));
        if ('Ok' in result) return result.Ok;
        console.warn('get_vault_interest_rate error:', result.Err);
        return null;
      } catch (err) {
        console.error('Error getting vault interest rate:', err);
        return null;
      }
    }


    /**
     * Redeem icUSD for ckStable reserves (ckUSDT/ckUSDC).
     * Falls back to vault redemption if reserves are insufficient.
     * @param icusdAmount Amount of icUSD to redeem (human-readable)
     * @param preferredToken Optional principal of preferred ckStable ledger
     */
    static async redeemReserves(
      icusdAmount: number,
      preferredToken?: string
    ): Promise<VaultOperationResult & { stableAmountSent?: number; vaultSpillover?: number }> {
      try {
        console.log(`Redeeming ${icusdAmount} icUSD for reserves`);

        if (icusdAmount * E8S < MIN_ICUSD_AMOUNT) {
          return {
            success: false,
            error: `Amount too low, minimum is ${MIN_ICUSD_AMOUNT / E8S} icUSD`
          };
        }

        const icusdE8s = BigInt(Math.floor(icusdAmount * E8S));
        const spenderCanisterId = CONFIG.currentCanisterId;
        const bufferedAmount = icusdE8s * 105n / 100n;

        const preferredOpt: [] | [Principal] = preferredToken
          ? [Principal.fromText(preferredToken)]
          : [];

        // Pre-redeem icUSD balance for the Oisy false-negative
        // verifier: redeem burns icUSD from the caller.
        const walletState = get(walletStore);
        // Oisy: read the pre-redeem icUSD balance SYNCHRONOUSLY from the
        // already-loaded wallet store (no awaited query in the gesture window,
        // which would block the signer popup). Non-Oisy uses a fresh skipCache
        // read for max precision.
        const beforeIcusd = isOisyWallet()
          ? (walletState.tokenBalances?.ICUSD?.raw ?? null)
          : (walletState.principal
              ? await TokenService.getTokenBalance(CONFIG.currentIcusdLedgerId, walletState.principal, { skipCache: true }).catch(() => null)
              : null);
        const verifyRedeemLanded = async () => {
          if (beforeIcusd === null || !walletState.principal) return false;
          const after = await TokenService.getTokenBalance(
            CONFIG.currentIcusdLedgerId, walletState.principal, { skipCache: true }
          ).catch(() => null);
          if (after === null) return false;
          return beforeIcusd - after >= (icusdE8s * 95n) / 100n;
        };

        // ─── Oisy ICRC-112 batched path ───
        // Always batch approve+redeem — skipping the allowance check eliminates an
        // async canister query that burns the browser user gesture context.
        const signerAgent = isOisyWallet() ? await pnp.getSignerAgent() : null;
        if (signerAgent) {
          console.log(`[Oisy] Sequential icUSD approve + redeem_reserves`);
          const LARGE_APPROVAL = BigInt(100_000_000_000_000_000); // 1B icUSD in e8s
          const icusdLedgerActor = await walletStore.getActor(
            CONFIG.currentIcusdLedgerId, CONFIG.icusd_ledgerIDL
          ) as any;
          const actor = await ApiClient.getAuthenticatedActor();

          // 1) Approve icUSD (first consent screen, Tier 1 native).
          const approveResult = await icusdLedgerActor.icrc2_approve({
            amount: LARGE_APPROVAL,
            spender: { owner: Principal.fromText(spenderCanisterId), subaccount: [] },
            expires_at: largeApprovalExpiry(), expected_allowance: [], memo: [], fee: [],
            from_subaccount: [], created_at_time: []
          });
          if (approveResult && 'Err' in approveResult) {
            return { success: false, error: `icUSD approval failed: ${JSON.stringify(approveResult.Err)}` };
          }

          // 2) redeem_reserves (second consent screen), guarded against _arr.
          const result = await callWithOisyFalseNegativeGuard(
            () => actor.redeem_reserves(icusdE8s, preferredOpt),
            verifyRedeemLanded,
            `Oisy redeem_reserves ${icusdAmount} icUSD`
          );

          if (isOisyLandedSentinel(result)) {
            return {
              success: true,
              blockIndex: undefined,
              feePaid: undefined,
              oisyResilient: true,
            };
          }

          if ('Ok' in result) {
            const r = result.Ok;
            return {
              success: true,
              blockIndex: Number(r.icusd_block_index),
              feePaid: Number(r.fee_amount) / E8S,
              stableAmountSent: Number(r.stable_amount_sent),
              vaultSpillover: Number(r.vault_spillover_amount),
            };
          } else {
            return { success: false, error: ApiClient.formatProtocolError(result.Err) };
          }
        }

        // ─── Standard path (non-Oisy, or sufficient allowance) ───
        const currentAllowance = await walletOperations.checkIcusdAllowance(spenderCanisterId);
        if (currentAllowance < bufferedAmount) {
          const LARGE_APPROVAL = BigInt(100_000_000_000_000_000);
          const approvalResult = await walletOperations.approveIcusdTransfer(
            LARGE_APPROVAL, spenderCanisterId
          );
          if (!approvalResult.success) {
            return {
              success: false,
              error: approvalResult.error || 'Failed to approve icUSD transfer'
            };
          }
          await new Promise(resolve => setTimeout(resolve, 1000));
        }

        const actor = await ApiClient.getAuthenticatedActor();
        const result = await callWithOisyFalseNegativeGuard(
          () => actor.redeem_reserves(icusdE8s, preferredOpt),
          verifyRedeemLanded,
          `redeem_reserves ${icusdAmount} icUSD`
        );

        if (isOisyLandedSentinel(result)) {
          return {
            success: true,
            blockIndex: undefined,
            feePaid: undefined,
            oisyResilient: true,
          };
        }

        if ('Ok' in result) {
          const r = result.Ok;
          return {
            success: true,
            blockIndex: Number(r.icusd_block_index),
            feePaid: Number(r.fee_amount) / E8S,
            stableAmountSent: Number(r.stable_amount_sent),
            vaultSpillover: Number(r.vault_spillover_amount),
          };
        } else {
          return {
            success: false,
            error: ApiClient.formatProtocolError(result.Err)
          };
        }
      } catch (err) {
        console.error('Error redeeming reserves:', err);
        return {
          success: false,
          error: err instanceof Error ? err.message : 'Unknown error redeeming reserves'
        };
      }
    }

    /**
     * Get reserve balances (ckStable tokens held by protocol).
     * Returns array of {ledger, balance, symbol}.
     */
    static async getReserveBalances(): Promise<Array<{ ledger: string; balance: number; symbol: string }>> {
      try {
        const result = await ApiClient.getPublicData<any[]>('get_reserve_balances');
        return result.map((rb: any) => ({
          ledger: rb.ledger.toText ? rb.ledger.toText() : String(rb.ledger),
          balance: Number(rb.balance),
          symbol: rb.symbol,
        }));
      } catch (err) {
        console.error('Error getting reserve balances:', err);
        return [];
      }
    }

    /**
     * Redeem ICP by providing icUSD
     * @param icusdAmount Amount of icUSD to redeem
     */
      static async redeemIcp(icusdAmount: number): Promise<VaultOperationResult> {
      try {
        console.log(`Redeeming ${icusdAmount} icUSD for ICP`);

        if (icusdAmount * E8S < MIN_ICUSD_AMOUNT) {
          return {
            success: false,
            error: `Amount too low, minimum is ${MIN_ICUSD_AMOUNT / E8S} icUSD`
          };
        }

        const actor = await ApiClient.getAuthenticatedActor();
        const amountE8s = BigInt(Math.floor(icusdAmount * E8S));

        // Pre-redeem icUSD balance for the Oisy false-negative verifier.
        // Oisy reads it SYNCHRONOUSLY from the wallet store (no gesture-burning
        // query); non-Oisy uses a fresh skipCache read.
        const walletState = get(walletStore);
        const beforeIcusd = isOisyWallet()
          ? (walletState.tokenBalances?.ICUSD?.raw ?? null)
          : (walletState.principal
              ? await TokenService.getTokenBalance(CONFIG.currentIcusdLedgerId, walletState.principal, { skipCache: true }).catch(() => null)
              : null);

        const result = await callWithOisyFalseNegativeGuard(
          () => actor.redeem_icp(amountE8s),
          async () => {
            if (beforeIcusd === null || !walletState.principal) return false;
            const after = await TokenService.getTokenBalance(
              CONFIG.currentIcusdLedgerId, walletState.principal, { skipCache: true }
            ).catch(() => null);
            if (after === null) return false;
            return beforeIcusd - after >= (amountE8s * 95n) / 100n;
          },
          `redeem_icp ${icusdAmount} icUSD`
        );

        if (isOisyLandedSentinel(result)) {
          return {
            success: true,
            blockIndex: undefined,
            feePaid: undefined,
            oisyResilient: true,
          };
        }

        if ('Ok' in result) {
          return {
            success: true,
            blockIndex: Number(result.Ok.block_index),
            feePaid: Number(result.Ok.fee_amount_paid) / E8S
          };
        } else {
          return {
            success: false,
            error: ApiClient.formatProtocolError(result.Err)
          };
        }
      } catch (err) {
        console.error('Error redeeming ICP:', err);
        return {
          success: false,
          error: err instanceof Error ? err.message : 'Unknown error redeeming ICP'
        };
      }
    }
  
    /**
     * Redeem collateral by providing icUSD — generic version that works for any collateral type
     * @param collateralTypePrincipal Ledger canister principal text of the collateral to redeem
     * @param icusdAmount Amount of icUSD to redeem
     */
    static async redeemCollateral(collateralTypePrincipal: string, icusdAmount: number): Promise<VaultOperationResult> {
      try {
        console.log(`Redeeming ${icusdAmount} icUSD for collateral ${collateralTypePrincipal}`);

        if (icusdAmount * E8S < MIN_ICUSD_AMOUNT) {
          return {
            success: false,
            error: `Amount too low, minimum is ${MIN_ICUSD_AMOUNT / E8S} icUSD`
          };
        }

        const actor = await ApiClient.getAuthenticatedActor();
        const collateralPrincipal = Principal.fromText(collateralTypePrincipal);
        const amountE8s = BigInt(Math.floor(icusdAmount * E8S));

        // Pre-redeem icUSD balance for the Oisy false-negative
        // verifier: redeem burns icUSD from the caller.
        const walletState = get(walletStore);
        // Oisy: read the pre-redeem icUSD balance synchronously from the wallet
        // store (no gesture-burning query); non-Oisy uses a fresh skipCache read.
        const beforeIcusd = isOisyWallet()
          ? (walletState.tokenBalances?.ICUSD?.raw ?? null)
          : (walletState.principal
              ? await TokenService.getTokenBalance(CONFIG.currentIcusdLedgerId, walletState.principal, { skipCache: true }).catch(() => null)
              : null);

        const result = await callWithOisyFalseNegativeGuard(
          () => actor.redeem_collateral(collateralPrincipal, amountE8s),
          async () => {
            if (beforeIcusd === null || !walletState.principal) return false;
            const after = await TokenService.getTokenBalance(
              CONFIG.currentIcusdLedgerId, walletState.principal, { skipCache: true }
            ).catch(() => null);
            if (after === null) return false;
            return beforeIcusd - after >= (amountE8s * 95n) / 100n;
          },
          `redeem_collateral ${icusdAmount} icUSD -> ${collateralTypePrincipal}`
        );

        if (isOisyLandedSentinel(result)) {
          return {
            success: true,
            blockIndex: undefined,
            feePaid: undefined,
            oisyResilient: true,
          };
        }

        if ('Ok' in result) {
          return {
            success: true,
            blockIndex: Number(result.Ok.block_index),
            feePaid: Number(result.Ok.fee_amount_paid) / E8S
          };
        } else {
          return {
            success: false,
            error: ApiClient.formatProtocolError(result.Err)
          };
        }
      } catch (err) {
        console.error('Error redeeming collateral:', err);
        return {
          success: false,
          error: err instanceof Error ? err.message : 'Unknown error redeeming collateral'
        };
      }
    }

    /**
     * Get a specific vault by ID
     * This is a helper method that searches through all user vaults
     */
    static async getVaultById(vaultId: number): Promise<VaultDTO | null> {
      try {
        const vaults = await ApiClient.getUserVaults();
        return vaults.find(v => v.vaultId === vaultId) || null;
      } catch (err) {
        console.error('Error getting vault by ID:', err);
        return null;
      }
    }

    /**
     * Cache-bypassing snapshot of a vault's RAW (e8s / token-decimals) state.
     * Used by the Oisy false-negative verifier — needs precise BigInts, not
     * the float-rounded values on VaultDTO.
     *
     * Returns null if the wallet isn't connected or the canister query fails.
     * Returns `{ exists: false }` if the user has vaults but vaultId isn't
     * among them (e.g. closed vault, or open_vault that never landed).
     */
    static async fetchVaultRawSnapshot(vaultId: number): Promise<
      | { exists: true; collateralAmount: bigint; borrowedIcusd: bigint; icpMargin: bigint }
      | { exists: false }
      | null
    > {
      try {
        const walletState = get(walletStore);
        if (!walletState.principal) return null;

        const canisterVaults = await publicActor.get_vaults([walletState.principal]);
        const v = canisterVaults.find(cv => Number(cv.vault_id) === vaultId);
        if (!v) return { exists: false };
        // Keep the sync cache warm for the Oisy click-path verifiers.
        warmRawSnapshot(walletState.principal.toString(), Number(v.vault_id), {
          collateralAmount: BigInt(v.collateral_amount),
          borrowedIcusd: BigInt(v.borrowed_icusd_amount),
          icpMargin: BigInt(v.icp_margin_amount),
        });
        return {
          exists: true,
          collateralAmount: BigInt(v.collateral_amount),
          borrowedIcusd: BigInt(v.borrowed_icusd_amount),
          icpMargin: BigInt(v.icp_margin_amount),
        };
      } catch (err) {
        console.warn(`fetchVaultRawSnapshot(${vaultId}) failed:`, err);
        return null;
      }
    }

    /**
     * Synchronous reads of the raw-vault-snapshot cache, used by the Oisy
     * click-path verifiers to capture pre-op ("before") state WITHOUT a
     * network await (which would burn the transient-activation window).
     * The non-Oisy path keeps awaiting the fresh queries above.
     */
    static getCachedRawBorrowedE8s(vaultId: number): bigint | null { const s = getRawSnapshot(ApiClient.currentPrincipalText(), vaultId); return s ? s.borrowedIcusd : null; }
    static getCachedRawCollateralAmount(vaultId: number): bigint | null { const s = getRawSnapshot(ApiClient.currentPrincipalText(), vaultId); return s ? s.collateralAmount : null; }
    static getCachedRawSnapshot(vaultId: number): { exists: true; collateralAmount: bigint; borrowedIcusd: bigint; icpMargin: bigint } | null { const s = getRawSnapshot(ApiClient.currentPrincipalText(), vaultId); return s ? { exists: true, collateralAmount: s.collateralAmount, borrowedIcusd: s.borrowedIcusd, icpMargin: s.icpMargin } : null; }
    static getCachedUserVaultIds(): Set<number> | null { return getRawVaultIds(ApiClient.currentPrincipalText()); }

    /**
     * Convenience wrapper around fetchVaultRawSnapshot returning just
     * borrowed_icusd_amount in raw e8s. Returns null on any failure or
     * when the vault doesn't exist.
     */
    static async getRawBorrowedE8s(vaultId: number): Promise<bigint | null> {
      const snap = await ApiClient.fetchVaultRawSnapshot(vaultId);
      if (!snap || !snap.exists) return null;
      return snap.borrowedIcusd;
    }

    /**
     * Convenience wrapper around fetchVaultRawSnapshot returning just
     * collateral_amount in raw token units (per collateral decimals).
     * Returns null on any failure or when the vault doesn't exist.
     */
    static async getRawCollateralAmount(vaultId: number): Promise<bigint | null> {
      const snap = await ApiClient.fetchVaultRawSnapshot(vaultId);
      if (!snap || !snap.exists) return null;
      return snap.collateralAmount;
    }

    /**
     * Snapshot the set of vault IDs the connected user owns right now.
     * Used by the open_vault Oisy false-negative verifier (which then
     * looks for a NEW id post-call). Returns null on any failure.
     */
    static async snapshotUserVaultIds(): Promise<Set<number> | null> {
      try {
        const walletState = get(walletStore);
        if (!walletState.principal) return null;
        const canisterVaults = await publicActor.get_vaults([walletState.principal]);
        const ids = new Set(canisterVaults.map(v => Number(v.vault_id)));
        // Keep the sync vault-id cache warm for the Oisy click-path verifiers.
        warmRawVaultIds(walletState.principal.toString(), ids);
        return ids;
      } catch (err) {
        console.warn('snapshotUserVaultIds failed:', err);
        return null;
      }
    }

    /**
     * Cache-bypassing snapshot of the connected user's protocol-side
     * liquidity-pool position (the on-canister stability pool view).
     * Returns null on any failure.
     */
    static async fetchLiquidityStatusSnapshot(): Promise<
      | {
          liquidityProvided: bigint;
          availableReward: bigint;
        }
      | null
    > {
      try {
        const walletState = get(walletStore);
        if (!walletState.principal) return null;
        const status = await publicActor.get_liquidity_status(walletState.principal);
        return {
          liquidityProvided: BigInt(status.liquidity_provided),
          availableReward: BigInt(status.available_liquidity_reward),
        };
      } catch (err) {
        console.warn('fetchLiquidityStatusSnapshot failed:', err);
        return null;
      }
    }

    /**
     * Find a vault that is in the user's current set but was NOT in
     * `beforeIds`. Used by the open_vault verifier to confirm a new
     * vault landed. Returns null if no new vault is visible yet (or
     * on any query failure).
     */
    static async findNewlyOpenedVault(
      beforeIds: Set<number>
    ): Promise<{ vaultId: number; collateralAmount: bigint } | null> {
      try {
        const walletState = get(walletStore);
        if (!walletState.principal) return null;
        const canisterVaults = await publicActor.get_vaults([walletState.principal]);
        for (const v of canisterVaults) {
          const id = Number(v.vault_id);
          if (!beforeIds.has(id)) {
            return { vaultId: id, collateralAmount: BigInt(v.collateral_amount) };
          }
        }
        return null;
      } catch (err) {
        console.warn('findNewlyOpenedVault failed:', err);
        return null;
      }
    }


    static async getLiquidityStatus(principal: Principal): Promise<CanisterLiquidityStatus> {
        try {
          if (USE_MOCK_DATA) {
            return {
              liquidity_provided: 1000000000n, // 10 icUSD
              total_liquidity_provided: 5000000000n, // 50 icUSD
              liquidity_pool_share: 0.2, // 20%
              available_liquidity_reward: 500000000n, // 5 icUSD
              total_available_returns: 2500000000n // 25 ICP
            };
          }
          
          // Use anonymous actor for read-only queries — avoids Oisy signer popups
          const principalForQuery = Principal.fromText(principal.toString());
          return publicActor.get_liquidity_status(principalForQuery);
        } catch (err) {
          console.error('Error getting liquidity status:', err);
          throw new Error('Failed to get liquidity status');
        }
      }
    
      /**
       * New deposits to the legacy backend liquidity pool are closed.
       */
      static async provideLiquidity(_amount: number): Promise<VaultOperationResult> {
        return {
          success: false,
          error: 'New deposits to the legacy liquidity pool are closed. Do not retry an earlier deposit with an uncertain outcome; contact support for reconciliation.'
        };
      }

      /**
       * Withdraw liquidity from the protocol
       */
      static async withdrawLiquidity(amount: string, startNew = false): Promise<VaultOperationResult> {
        let submittedRequestId: bigint | undefined;
        try {
          console.log(`Withdrawing ${amount} icUSD from the legacy liquidity pool`);
          const amountE8s = parseIcusdAmountToE8s(amount);
          if (amountE8s <= 0n) {
            return {
              success: false,
              error: 'Amount must be greater than 0'
            };
          }

          if (USE_MOCK_DATA) {
            // Simulate processing delay
            await new Promise(resolve => setTimeout(resolve, 1500));

            return {
              success: true,
              blockIndex: Math.floor(Math.random() * 1000) + 1
            };
          }

          const walletAtStart = get(walletStore);
          const owner = walletAtStart.principal?.toText();
          const walletType = get(currentWalletType);
          const generation = get(walletSessionGeneration);
          if (!walletAtStart.isConnected || walletAtStart.loading || !owner || !walletType) throw new Error('Wait for the withdrawal owner account to finish connecting, then resume this request.');
          const actionContext: ActionBoundContext = {
            expectedPrincipalText: owner,
            assertCurrent: () => get(walletStore).isConnected
              && !get(walletStore).loading
              && get(currentWalletType) === walletType
              && get(walletSessionGeneration) === generation,
          };
          assertActionBoundContextCurrent(actionContext);
          const actor = await ApiClient.getBoundAuthenticatedActor(actionContext);
          assertActionBoundContextCurrent(actionContext);
          // The principal, not its provider, owns the backend journal. A
          // provider switch must not turn a lost reply into a fresh request.
          const storageKey = `rumi:liquidity-withdrawal:${owner}`;
          const pending = ApiClient.getFromLocalStorage<{ requestId: bigint; amountE8s: bigint }>(storageKey);
          const statusOpt = await actor.get_my_liquidity_withdrawal_status() as [] | [LiquidityWithdrawStatus];
          assertActionBoundContextCurrent(actionContext);
          const status = statusOpt[0] ?? null;
          let requestId: bigint;
          const statusTerminal = status && ('Completed' in status.phase || 'RejectedNoEffect' in status.phase);
          const savedUnresolved = pending && (!status || status.request_id < pending.requestId
            || (status.request_id === pending.requestId && !statusTerminal));
          if (savedUnresolved) {
            if (startNew) return { success: false, error: 'A saved withdrawal may still be unresolved. Resume its exact amount before starting another.' };
            if (pending.amountE8s !== amountE8s) return { success: false, error: 'A previous withdrawal is still saved for this account. Retry that exact amount first.' };
            requestId = pending.requestId;
          } else if (status && !statusTerminal) {
            if (startNew) return { success: false, error: 'A previous withdrawal is unresolved. Resume it before starting another.' };
            if (status.amount_e8s !== amountE8s) return { success: false, error: 'A previous withdrawal is unresolved. Enter its exact amount to resume it.' };
            requestId = status.request_id;
          } else if (pending && status && pending.requestId === status.request_id
            && 'Completed' in status.phase && startNew) {
            return { success: false, error: 'Your saved withdrawal has finished but has not been acknowledged here. First leave Start a new withdrawal unchecked and recover its exact amount.' };
          } else if (status && !startNew && 'Completed' in status.phase && status.amount_e8s === amountE8s) {
            // Re-reading a completed result is safe even after a lost reply,
            // reload, storage failure, or provider change.
            requestId = status.request_id;
          } else if (status && !startNew) {
            return { success: false, error: 'The latest withdrawal is finished. To withdraw again, explicitly select Start a new withdrawal.' };
          } else {
            requestId = status ? status.request_id + 1n : 1n;
          }
          // Unlike the generic best-effort storage helper, failure here must
          // stop before the mint update is sent.
          const savedAttempt = BigIntUtils.stringify({ requestId, amountE8s });
          localStorage.setItem(storageKey, savedAttempt);
          if (localStorage.getItem(storageKey) !== savedAttempt) throw new Error('Could not save the withdrawal retry identity. No mint request was sent.');
          submittedRequestId = requestId;
          assertActionBoundContextCurrent(actionContext);
          const result = await actor.withdraw_liquidity_with_id(requestId, amountE8s);
          assertActionBoundContextCurrent(actionContext);

          if ('Ok' in result) {
            localStorage.removeItem(storageKey);
            return {
              success: true,
              blockIndex: Number(result.Ok)
            };
          } else {
            const latestOpt = await actor.get_my_liquidity_withdrawal_status() as [] | [LiquidityWithdrawStatus];
            assertActionBoundContextCurrent(actionContext);
            const latest = latestOpt[0];
            if (latest && latest.request_id >= requestId) {
              localStorage.setItem(storageKey, BigIntUtils.stringify({ requestId: latest.request_id, amountE8s: latest.amount_e8s }));
              if (latest.request_id === requestId && 'RejectedNoEffect' in latest.phase) localStorage.removeItem(storageKey);
            }
            return {
              success: false,
              error: ApiClient.formatProtocolError(result.Err)
            };
          }
        } catch (err) {
          console.error('Error withdrawing liquidity:', err);
          const sessionChanged = err instanceof StaleActionSessionError;
          const suffix = sessionChanged && submittedRequestId !== undefined
            ? ` Request ${submittedRequestId} may have reached the canister; reconnect the same owner and wallet to check its status before retrying.`
            : '';
          return {
            success: false,
            error: `${err instanceof Error ? err.message : 'Unknown error withdrawing liquidity'}${suffix}`
          };
        }
      }

      /**
       * Claim liquidity returns
       */
      static async claimLiquidityReturns(): Promise<VaultOperationResult> {
        try {
          console.log('Claiming liquidity returns');

          if (USE_MOCK_DATA) {
            // Simulate processing delay
            await new Promise(resolve => setTimeout(resolve, 1500));

            return {
              success: true,
              blockIndex: Math.floor(Math.random() * 1000) + 1
            };
          }

          const actor = await ApiClient.getAuthenticatedActor();

          // Pre-claim snapshot. claim_liquidity_returns drops
          // available_liquidity_reward to 0.
          const before = await ApiClient.fetchLiquidityStatusSnapshot();

          const result = await callWithOisyFalseNegativeGuard(
            () => actor.claim_liquidity_returns(),
            async () => {
              if (!before || before.availableReward === 0n) return false;
              const after = await ApiClient.fetchLiquidityStatusSnapshot();
              if (!after) return false;
              return after.availableReward < before.availableReward;
            },
            `claim_liquidity_returns`
          );

          if (isOisyLandedSentinel(result)) {
            return {
              success: true,
              blockIndex: undefined,
              oisyResilient: true,
            };
          }

          if ('Ok' in result) {
            return {
              success: true,
              blockIndex: Number(result.Ok)
            };
          } else {
            return {
              success: false,
              error: ApiClient.formatProtocolError(result.Err)
            };
          }
        } catch (err) {
          console.error('Error claiming liquidity returns:', err);
          return {
            success: false,
            error: err instanceof Error ? err.message : 'Unknown error claiming returns'
          };
        }
      }

      /**
       * Claim a pending transfer that has been stuck
       */
      static async claimPendingTransfer(vaultId: number): Promise<VaultOperationResult> {
        try {
          console.log(`Attempting to claim pending transfer for vault #${vaultId}`);
          
          // First attempt to trigger pending transfer processing
          await ApiClient.triggerPendingTransfers();
          
          // Give some time for the backend to process
          await new Promise(resolve => setTimeout(resolve, 3000));
          
          // Now try a direct approach by querying the backend for this vault's status
          const actor = await ApiClient.getAuthenticatedActor();
          
          // For now, the backend doesn't have a specific endpoint for this,
          // so we'll simulate success if we can trigger pending transfers
          const simulatedResult = {
            success: true,
            vaultId,
            blockIndex: Date.now() // Using timestamp as a fake block index
          };
          
          return simulatedResult;
        } catch (err) {
          console.error('Error claiming pending transfer:', err);
          return {
            success: false,
            error: err instanceof Error ? err.message : 'Unknown error claiming transfer'
          };
        }
      }

      static logApiResponse(response: any): void {
        console.log('API response data:', BigIntUtils.stringify(response));
      }
    
      // When storing in localStorage:
      static saveToLocalStorage(key: string, data: any): void {
        try {
          localStorage.setItem(key, BigIntUtils.stringify(data));
        } catch (err) {
          console.error('Error saving to localStorage:', err);
        }
      }
    
      static getFromLocalStorage<T>(key: string): T | null {
        try {
          const data = localStorage.getItem(key);
          return data ? BigIntUtils.parse(data) : null;
        } catch (err) {
          console.error('Error reading from localStorage:', err);
          return null;
        }
      }
    
      // When formatting for display
      static formatAmount(amount: bigint, decimals: number = 8): string {
        return BigIntUtils.formatE8s(amount);
      }

  /**
   * Get pending transfers
   */
  static async getPendingTransfers(): Promise<any[]> {
    // For now, just return the transfers from the vault store
    const { vaultStore } = await import('$lib/stores/vaultStore');
    return get(vaultStore).pendingTransfers.map(transfer => ({
      id: `RUMI-${transfer.vaultId}-${Date.now()}`,
      amount: transfer.amount,
      timestamp: transfer.timestamp,
      completed: false
    }));
  }

  /** Read the backend's globally health-ordered, consecutive same-collateral redemption runs. */
  static async getRedemptionQueue(): Promise<RedemptionQueue> {
    return ApiClient.getPublicData('get_redemption_queue');
  }

  /** Read a cached redemption snapshot for an indicative estimate only. */
  static async getRedemptionPreview(amountE8s: bigint): Promise<RedemptionPreview> {
    return ApiClient.getPublicData('get_redemption_preview', amountE8s);
  }

  /** Refresh stale candidate prices and prepare a no-funds live offer. */
  static async prepareRedemptionOffer(amountE8s: bigint): Promise<RedemptionOfferRefreshResult> {
    return publicActor.prepare_redemption_offer(amountE8s);
  }

  /** Read the exact quote for the first currently eligible redemption run. */
  static async getRedemptionQuote(amountE8s: bigint): Promise<RedemptionQuoteResult> {
    return ApiClient.getPublicData('get_redemption_quote', amountE8s);
  }

  /**
   * Prepare fresh ICRC-2 allowance, icUSD balance, and ledger fee reads before
   * a signer gesture. Oisy callers pass this snapshot into redeemQuoted so no
   * asynchronous ledger query is needed between the click and approval.
   */
  static async getRedemptionPreflight(): Promise<RedemptionPreflight> {
    const walletState = get(walletStore);
    const principal = walletState.principal;
    const principalText = principal?.toText() ?? '';
    const expectedWalletType = get(currentWalletType);
    if (!walletState.isConnected || !principal || !principalText || !expectedWalletType) {
      throw new Error('Connect a wallet before checking redemption allowance and balance.');
    }
    const expectedOisy = expectedWalletType === WALLET_TYPES.OISY;
    const expectedSessionGeneration = get(walletSessionGeneration);
    const ctx: ActionBoundContext = {
      expectedPrincipalText: principalText,
      assertCurrent: () => get(walletStore).isConnected
        && get(currentWalletType) === expectedWalletType
        && get(walletSessionGeneration) === expectedSessionGeneration,
    };
    assertActionBoundContextCurrent(ctx);
    const ledgerId = CONFIG.currentIcusdLedgerId;
    const ledgerActor = Actor.createActor(icusd_ledgerIDL as any, {
      agent: anonymousAgent,
      canisterId: ledgerId,
    }) as any;
    const account = { owner: Principal.fromText(principalText), subaccount: [] };
    const spender = { owner: Principal.fromText(CONFIG.currentCanisterId), subaccount: [] };
    const [allowance, balance, fee] = await Promise.all([
      ledgerActor.icrc2_allowance({ account, spender }),
      ledgerActor.icrc1_balance_of(account),
      ledgerActor.icrc1_fee(),
    ]);
    assertActionBoundContextCurrent(ctx);
    return {
      principalText,
      walletType: expectedWalletType,
      sessionGeneration: expectedSessionGeneration,
      ledgerId,
      observedAtMs: Date.now(),
      allowanceRaw: BigInt(allowance.allowance),
      balanceRaw: BigInt(balance),
      feeRaw: BigInt(fee),
    };
  }

  /** Submit a quote-bound direct-vault redemption. A successful result means queued, not delivered. */
  static async redeemQuoted(
    request: RedemptionQuotedRequest,
    preparedPreflight: RedemptionPreflight | undefined,
    acceptedOffer: AcceptedRedemptionOffer,
  ): Promise<RedeemQuotedResult> {
    let submissionDispatched = false;
    let submissionReplyObserved = false;
    try {
      const walletState = get(walletStore);
      const expectedPrincipalText = walletState.principal?.toText() ?? '';
      const expectedWalletType = get(currentWalletType);
      const expectedSessionGeneration = get(walletSessionGeneration);
      const expectedOisy = expectedWalletType === WALLET_TYPES.OISY;
      if (!walletState.isConnected || !expectedPrincipalText || !expectedWalletType) {
        return { success: false, error: 'Connect a wallet before redeeming.' };
      }
      const acceptedOfferIsCurrent = () => {
        const currentWallet = get(walletStore);
        const currentWalletTypeValue = get(currentWalletType);
        const currentPrincipalText = currentWallet.principal?.toText() ?? '';
        return currentWallet.isConnected && acceptedRedemptionOfferTermsAreCurrent(
          acceptedOffer,
          request.amount_e8s,
          request.expected_collateral_type.toText(),
          request.min_net_collateral_raw,
          {
            principalText: currentPrincipalText,
            ledgerId: CONFIG.currentIcusdLedgerId,
            walletType: currentWalletTypeValue,
            sessionGeneration: get(walletSessionGeneration),
            networkKey: CONFIG.host,
          },
        );
      };
      if (!acceptedOfferIsCurrent()) {
        return { success: false, error: 'Accept a fresh live offer for this amount, asset, wallet, and network before redeeming.' };
      }
      const actionContext: ActionBoundContext = {
        expectedPrincipalText,
        assertCurrent: () => get(walletStore).isConnected
          && get(currentWalletType) === expectedWalletType
          && get(walletSessionGeneration) === expectedSessionGeneration,
      };
      assertActionBoundContextCurrent(actionContext);

      // Oisy's signer gesture cannot safely span an asynchronous allowance
      // query. Match the other Oisy flows: request an explicit, amount-bounded
      // approval, then submit the action as the next signer operation.
      const spender = Principal.fromText(CONFIG.currentCanisterId);
      const preflight = expectedOisy
        ? preparedPreflight
        : await ApiClient.getRedemptionPreflight();
      assertActionBoundContextCurrent(actionContext);
      if (!acceptedOfferIsCurrent()) {
        return { success: false, error: 'The accepted live offer expired or changed before approval. Check and accept a new offer.' };
      }
      if (!preflight
        || preflight.principalText !== expectedPrincipalText
        || preflight.walletType !== expectedWalletType
        || preflight.sessionGeneration !== expectedSessionGeneration
        || preflight.ledgerId !== CONFIG.currentIcusdLedgerId
        || !Number.isSafeInteger(preflight.observedAtMs)
        || Date.now() - preflight.observedAtMs > 30_000
        || preflight.observedAtMs > Date.now() + 1_000
        || typeof preflight.allowanceRaw !== 'bigint'
        || preflight.allowanceRaw < 0n
        || typeof preflight.balanceRaw !== 'bigint'
        || preflight.balanceRaw < 0n
        || typeof preflight.feeRaw !== 'bigint'
        || preflight.feeRaw < 0n
        || typeof request.amount_e8s !== 'bigint'
        || request.amount_e8s <= 0n) {
        return {
          success: false,
          error: expectedOisy
            ? 'The icUSD allowance, balance, and ledger fee check is missing or stale. Refresh the redemption preflight before signing.'
            : 'The icUSD allowance, balance, or ledger fee check is stale. Refresh before redeeming.',
        };
      }

      const requiredAllowance = request.amount_e8s + preflight.feeRaw;
      const needsApproval = preflight.allowanceRaw < requiredAllowance;
      const requiredBalance = request.amount_e8s + preflight.feeRaw * (needsApproval ? 2n : 1n);
      if (preflight.balanceRaw < requiredBalance) {
        return {
          success: false,
          error: needsApproval
            ? `Insufficient icUSD for this redemption and its approval/transfer fees. Required ${requiredBalance} raw units; available ${preflight.balanceRaw}.`
            : `Insufficient icUSD for this redemption and its transfer fee. Required ${requiredBalance} raw units; available ${preflight.balanceRaw}.`,
        };
      }

      if (expectedOisy) {
        await pnp.getSignerAgent();
        assertActionBoundContextCurrent(actionContext);
        if (!acceptedOfferIsCurrent()) {
          return { success: false, error: 'The accepted live offer expired while preparing the wallet. Check and accept a new offer.' };
        }
      }

      if (needsApproval) {
        assertActionBoundContextCurrent(actionContext);
        if (!acceptedOfferIsCurrent()) {
          return { success: false, error: 'The accepted live offer expired before approval. Check and accept a new offer.' };
        }
        const approvalActor = await walletStore.getActor(
          CONFIG.currentIcusdLedgerId, CONFIG.icusd_ledgerIDL
        ) as any;
        assertActionBoundContextCurrent(actionContext);
        if (!acceptedOfferIsCurrent()) {
          return { success: false, error: 'The accepted live offer expired before approval. Check and accept a new offer.' };
        }
        let approvalResult: any;
        try {
          approvalResult = await approvalActor.icrc2_approve({
            amount: requiredAllowance,
            spender: { owner: spender, subaccount: [] },
            expires_at: largeApprovalExpiry(),
            expected_allowance: [], memo: [], fee: [],
            from_subaccount: [], created_at_time: [],
          });
        } catch (err) {
          return {
            success: false,
            ambiguous: true,
            ambiguityStage: 'approval',
            error: err instanceof Error
              ? `The icUSD approval response was unclear. Check the allowance before retrying. (${err.message})`
              : 'The icUSD approval response was unclear. Check the allowance before retrying.',
          };
        }
        assertActionBoundContextCurrent(actionContext);
        if (!acceptedOfferIsCurrent()) {
          return { success: false, error: 'The approval completed, but the offer expired before redemption. No redemption was submitted; check and accept a new offer.' };
        }
        if (approvalResult && 'Err' in approvalResult) {
          return {
            success: false,
            ambiguityStage: 'approval',
            error: `icUSD approval failed: ${JSON.stringify(approvalResult.Err)}`,
          };
        }
      }

      assertActionBoundContextCurrent(actionContext);
      if (!acceptedOfferIsCurrent()) {
        return { success: false, error: 'The accepted live offer expired before redemption. Check and accept a new offer.' };
      }
      const actor = await ApiClient.getBoundAuthenticatedActor(actionContext);
      assertActionBoundContextCurrent(actionContext);
      if (!acceptedOfferIsCurrent()) {
        return { success: false, error: 'The accepted live offer expired before redemption. Check and accept a new offer.' };
      }

      let result: RedemptionResultVariant;
      submissionDispatched = true;
      try {
        result = await actor.redeem_quoted(request);
      } catch (err) {
        return {
          success: false,
          ambiguous: true,
          ambiguityStage: 'submission',
          error: err instanceof Error
            ? `The redemption request was submitted, but its reply was not received. Check the redemption queue before retrying. (${err.message})`
            : 'The redemption request was submitted, but its reply was not received. Check the redemption queue before retrying.',
        };
      }
      submissionReplyObserved = true;
      let sessionChangedAfterSubmission = false;
      try {
        assertActionBoundContextCurrent(actionContext);
      } catch (err) {
        if (!(err instanceof StaleActionSessionError)) throw err;
        sessionChangedAfterSubmission = true;
      }

      if ('Err' in result) {
        return {
          success: false,
          error: ApiClient.formatProtocolError(result.Err),
          ...(sessionChangedAfterSubmission ? { sessionChangedAfterSubmission: true } : {}),
        };
      }

      const redeemed = result.Ok;
      return {
        success: true,
        blockIndex: Number(redeemed.icusd_block_index),
        feePaid: Number(redeemed.fee_paid_e8s) / E8S,
        redemption: {
          collateralType: redeemed.collateral_type.toText(),
          symbol: redeemed.symbol,
          decimals: Number(redeemed.decimals),
          netCollateralRaw: redeemed.net_collateral_raw,
          payoutStatus: redeemed.payout_status,
        },
        ...(sessionChangedAfterSubmission
          ? {
              sessionChangedAfterSubmission: true,
              message: 'The backend confirmed this redemption for the previous wallet session. Check that wallet’s redemption queue before starting another redemption.',
            }
          : {}),
      };
    } catch (err) {
      console.error('Error submitting quoted redemption:', err);
      return {
        success: false,
        ...(submissionDispatched && !submissionReplyObserved
          ? { ambiguous: true, ambiguityStage: 'submission' as const }
          : {}),
        error: err instanceof Error ? err.message : 'Unknown error submitting quoted redemption',
      };
    }
  }

  /**
   * Step 1 of two-phase vault closing: Prepare to close vault
   */
  static async prepareCloseVault(vaultId: number): Promise<VaultOperationResult & { txHash?: string }> {
    try {
      console.log(`Preparing to close vault #${vaultId}`);
      
      // This is a two-phase implementation - in Step 1 we just validate and mark the vault
      // We don't make any blockchain changes yet
      
      // Check if the vault exists and can be closed
      const vault = await ApiClient.getVaultById(vaultId);
      
      if (!vault) {
        return {
          success: false,
          error: 'Vault not found'
        };
      }
      
      if (vault.borrowedIcusd > 0) {
        return {
          success: false,
          error: 'Cannot close vault with outstanding debt'
        };
      }
      
      // Store vault in preparation state locally
      // In a real implementation, we might lock the vault on-chain
      localStorage.setItem(`vault-closing-${vaultId}`, JSON.stringify({
        vaultId,
        icpMargin: vault.icpMargin,
        timestamp: Date.now(),
        phase: 'prepared'
      }));
      
      // Return success with a dummy transaction hash
      return {
        success: true,
        vaultId,
        txHash: `prep-${vaultId}-${Date.now().toString(36)}`
      };
    } catch (err) {
      console.error('Error preparing vault closure:', err);
      return {
        success: false,
        error: err instanceof Error ? err.message : 'Unknown error preparing vault closure'
      };
    }
  }

  /**
   * Step 2 of two-phase vault closing: Execute transfer and close vault
   */
  static async executeTransferAndClose(vaultId: number): Promise<VaultOperationResult & { txHash?: string }> {
    try {
      console.log(`Executing closure for vault #${vaultId}`);
      
      // Check if the vault was properly prepared
      const prepData = localStorage.getItem(`vault-closing-${vaultId}`);
      if (!prepData) {
        return {
          success: false,
          error: 'Vault was not properly prepared for closure'
        };
      }
      
      const prepInfo = JSON.parse(prepData);
      if (prepInfo.phase !== 'prepared') {
        return {
          success: false,
          error: 'Vault is not in the prepared state'
        };
      }
      
      // Now actually close the vault
      const result = await ApiClient.closeVault(vaultId);
      
      // Clean up preparation data
      localStorage.removeItem(`vault-closing-${vaultId}`);
      
      if (result.success) {
        return {
          ...result,
          txHash: result.blockIndex?.toString() || `close-${vaultId}-${Date.now().toString(36)}`
        };
      } else {
        return result;
      }
    } catch (err) {
      console.error('Error executing vault closure:', err);
      return {
        success: false,
        error: err instanceof Error ? err.message : 'Unknown error closing vault'
      };
    }
  }

/**
 * Withdraw collateral and close vault in one operation
 */
static async withdrawCollateralAndCloseVault(vaultId: number): Promise<VaultOperationResult> {
  return ApiClient.executeSequentialOperation(async () => {
    try {
      console.log(`Withdrawing collateral and closing vault #${vaultId} in one operation`);
      
      // First ensure the vault exists. Oisy reads the synchronous snapshot
      // cache — a getVaultById query here would burn the gesture window and
      // block the signer popup; non-Oisy queries fresh.
      let vaultExists: boolean;
      let borrowedIcusdHuman: number;
      if (isOisyWallet()) {
        const snap = ApiClient.getCachedRawSnapshot(vaultId);
        if (!snap) {
          return {
            success: false,
            error: 'Vault state is unavailable. Refresh vault data and try again.',
            vaultId
          };
        }
        vaultExists = true;
        borrowedIcusdHuman = Number(snap.borrowedIcusd) / E8S;
      } else {
        const vault = await ApiClient.getVaultById(vaultId);
        vaultExists = !!vault;
        borrowedIcusdHuman = vault ? vault.borrowedIcusd : 0;
      }

      if (!vaultExists) {
        console.log(`Vault #${vaultId} not found, it may have already been closed`);
        return {
          success: true,
          message: `Vault #${vaultId} is already closed.`,
          vaultId
        };
      }

      // Verify the vault has no debt (dust below 0.0005 icUSD is forgiven by backend)
      const DUST_THRESHOLD = 0.0005;
      if (borrowedIcusdHuman > DUST_THRESHOLD) {
        return {
          success: false,
          error: `Cannot close vault while it has outstanding debt of ${borrowedIcusdHuman} icUSD. Please repay all debt first.`
        };
      }
      
      try {
        // Call the unified backend method
        const actor = await ApiClient.getAuthenticatedActor();

        const result = await callWithOisyFalseNegativeGuard(
          () => actor.withdraw_and_close_vault(BigInt(vaultId)),
          async () => {
            // After withdraw_and_close, the vault is gone. The
            // canister may keep a husk with zeroed fields, so accept
            // either form as proof.
            const snap = await ApiClient.fetchVaultRawSnapshot(vaultId);
            if (!snap) return false;
            if (!snap.exists) return true;
            return snap.collateralAmount === 0n && snap.borrowedIcusd === 0n;
          },
          `withdraw_and_close_vault #${vaultId}`
        );

        if (isOisyLandedSentinel(result)) {
          return {
            success: true,
            vaultId,
            blockIndex: undefined,
            message: `Successfully withdrew collateral and closed vault #${vaultId}`,
            vaultClosed: true,
            oisyResilient: true,
          };
        }

        if ('Ok' in result) {
          // If we got a block index back, there was an ICP transfer
          const blockIndex = result.Ok.length > 0 ? Number(result.Ok[0]) : undefined;

          return {
            success: true,
            vaultId,
            blockIndex,
            message: `Successfully withdrew collateral and closed vault #${vaultId}`,
            vaultClosed: true
          };
        } else {
          // Check for specific error conditions
          const errorMsg = ApiClient.formatProtocolError(result.Err);
          
          // If the error indicates the vault doesn't exist, treat as success
          if (ApiClient.isVaultNotFoundError(errorMsg)) {
            return {
              success: true,
              message: `Vault #${vaultId} has already been closed.`,
              vaultId,
              vaultClosed: true
            };
          }
          
          return {
            success: false,
            error: errorMsg
          };
        }
      } catch (err) {
        console.error('Error withdrawing collateral and closing vault:', err);
        return {
          success: false,
          error: err instanceof Error ? err.message : 'Unknown error during withdraw and close operation'
        };
      }
    } catch (err) {
      console.error('Error verifying vault before withdraw and close:', err);
      return {
        success: false,
        error: err instanceof Error ? err.message : 'Unknown error verifying vault'
      };
    }
    // REMOVED: Don't manually track operations here
  }, vaultId); // Pass vaultId here to let executeSequentialOperation handle tracking
}

  /**
   * Helper to check if an error indicates vault not found
   */
  private static isVaultNotFoundError(errorMsg: string): boolean {
    const lowerMsg = errorMsg.toLowerCase();
    return lowerMsg.includes('not found') || 
           lowerMsg.includes('unknown vault') ||
           lowerMsg.includes('tried to close unknown vault');
  }

    /**
     * Page size for the cursor-based vault enumeration helpers below. The
     * backend caps each page at 500 (Wave-9a DOS-004); we ask for that ceiling
     * so a typical-size protocol comes back in a single call. Pages are
     * stitched into one array so existing call sites still see the full set.
     */
    static readonly VAULT_PAGE_SIZE = 500n;

    /**
     * Defensive ceiling on the number of paginated calls we'll chain in
     * `getLiquidatableVaults` / `getAllVaults`. At 500 vaults per page this
     * caps a single fetch at 50,000 vaults — well above any realistic TVL,
     * but it stops a buggy `next_start_id` (e.g. cursor that fails to advance)
     * from spinning forever.
     */
    static readonly VAULT_PAGE_MAX_PAGES = 100;

    static async getLiquidatableVaults(): Promise<CandidVault[]> {
      try {
        const all: CandidVault[] = [];
        let startId = 0n;
        for (let page = 0; page < ApiClient.VAULT_PAGE_MAX_PAGES; page += 1) {
          const resp = await ApiClient.getPublicData<{
            vaults: CandidVault[];
            next_start_id: [] | [bigint];
          }>('get_liquidatable_vaults_page', startId, ApiClient.VAULT_PAGE_SIZE);
          all.push(...resp.vaults);
          if (resp.next_start_id.length === 0) break;
          startId = resp.next_start_id[0];
        }
        return all;
      } catch (err) {
        console.error('Failed to get liquidatable vaults:', err);
        return [];
      }
    }

    static async getAllVaults(): Promise<CandidVault[]> {
      try {
        const all: CandidVault[] = [];
        let startId = 0n;
        for (let page = 0; page < ApiClient.VAULT_PAGE_MAX_PAGES; page += 1) {
          const resp = await ApiClient.getPublicData<{
            vaults: CandidVault[];
            next_start_id: [] | [bigint];
          }>('get_vaults_page', startId, ApiClient.VAULT_PAGE_SIZE);
          all.push(...resp.vaults);
          if (resp.next_start_id.length === 0) break;
          startId = resp.next_start_id[0];
        }
        return all;
      } catch (err) {
        console.error('Failed to get all vaults:', err);
        return [];
      }
    }
  
    /**
     * Partially liquidate a specific vault
     * @param vaultId The ID of the vault to liquidate
     * @param icusdAmount The amount of icUSD to liquidate
     */
    /** One click, one captured owner, one signer shared by approval and liquidation. */
    private static async liquidateVaultOisy(
      vaultId: number, mode: 'full' | 'partial' | 'stable', amount?: number, token?: 'CKUSDT' | 'CKUSDC'
    ): Promise<VaultOperationResult> {
      // A queued popup would lose the initiating click. Never wait and silently use another session.
      if (ApiClient.operationInProgress) return { success: false, error: 'Another operation is active. Wait for its result.' };
      let action: ReturnType<typeof beginOwnedOisyAction> | undefined;
      let owner = '';
      let mayHaveMutated = false;
      try {
        const ctx = captureActionBoundContext();
        owner = ctx.expectedPrincipalText;
        const current = () => {
          assertActionBoundContextCurrent(ctx);
          if (get(currentWalletType) !== WALLET_TYPES.OISY) throw new StaleActionSessionError('Wallet changed. Reconnect the original OISY account.');
        };
        current();
        const held = manualLiquidationReview(owner, vaultId);
        if (held) return { success: false, error: held, manualLiquidationNeedsReview: true };
        if (!Number.isSafeInteger(vaultId) || vaultId < 0 || (mode !== 'full' && (!Number.isFinite(amount) || amount! <= 0))) {
          return { success: false, error: 'Invalid liquidation amount or vault.' };
        }
        // This opens the installed transport synchronously, before any queue or network await.
        action = beginOwnedOisyAction(Principal.fromText(owner), current);
        const owned = action;
        return await ApiClient.executeSequentialOperation(async () => {
          await owned.ready;
          current();
          await owned.verifyOwner();
          current();
          const ledgerId = mode === 'stable' ? CONFIG.getStableLedgerId(token!) : CONFIG.currentIcusdLedgerId;
          // Anonymous queries need no consent and cannot borrow a stale signer identity.
          const readLedger = Actor.createActor(CONFIG.icusd_ledgerIDL, { agent: anonymousAgent, canisterId: ledgerId }) as any;
          let required: bigint;
          if (mode === 'full') {
            const vault = (await ApiClient.getLiquidatableVaults()).find(v => Number(v.vault_id) === vaultId);
            if (!vault) return { success: false, error: 'Vault not found or is not liquidatable' };
            required = BigInt(Math.floor(Number(vault.borrowed_icusd_amount) * 1.5));
          } else if (mode === 'stable') {
            const stableRaw = Math.floor(Math.floor(amount! * E8S) / 100);
            const status = await QueryOperations.getProtocolStatus();
            required = BigInt(stableRaw) + BigInt(Math.ceil(stableRaw * (status.ckstableRepayFee || 0))) + 20_000n;
          } else required = BigInt(Math.floor(amount! * 1.2 * E8S));
          current();
          const allowance = await readLedger.icrc2_allowance({
            account: { owner: Principal.fromText(owner), subaccount: [] },
            spender: { owner: Principal.fromText(CONFIG.currentCanisterId), subaccount: [] }
          });
          current();
          if (!allowance || typeof allowance.allowance !== 'bigint' || allowance.allowance < 0n) throw new Error('Could not verify token allowance. Nothing was submitted.');
          const ledger = createOisyActor(ledgerId, CONFIG.icusd_ledgerIDL, owned.agent) as any;
          const backend = createOisyActor(CONFIG.currentCanisterId, rumi_backendIDL, owned.agent) as any;
          if (allowance.allowance < required) {
            await owned.verifyOwner(); current();
            holdManualLiquidation(owner, vaultId);
            mayHaveMutated = true;
            const approved = await ledger.icrc2_approve({
              amount: mode === 'stable' ? 1_000_000_000_000_000n : 100_000_000_000_000_000n,
              spender: { owner: Principal.fromText(CONFIG.currentCanisterId), subaccount: [] },
              expires_at: largeApprovalExpiry(), expected_allowance: [], memo: [], fee: [],
              from_subaccount: [], created_at_time: []
            });
            current();
            if (approved && 'Err' in approved) {
              // A typed ledger rejection is definitive; no backend call has been made.
              clearManualLiquidationHold(owner, vaultId); mayHaveMutated = false;
              return { success: false, error: 'Token approval was rejected. No liquidation was submitted.' };
            }
            if (!approved || !('Ok' in approved) || typeof approved.Ok !== 'bigint') throw new Error('Token approval outcome is unknown.');
          }
          await owned.verifyOwner(); current();
          holdManualLiquidation(owner, vaultId);
          mayHaveMutated = true;
          const raw = mode === 'full'
            ? await backend.liquidate_vault(BigInt(vaultId))
            : mode === 'partial'
              ? await backend.liquidate_vault_partial({ vault_id: BigInt(vaultId), amount: BigInt(Math.floor(amount! * E8S)) })
              : await backend.liquidate_vault_partial_with_stable({ vault_id: BigInt(vaultId), amount: BigInt(Math.floor(amount! * E8S)), token_type: token === 'CKUSDT' ? { CKUSDT: null } : { CKUSDC: null } });
          current();
          if (raw && 'Ok' in raw && raw.Ok && typeof raw.Ok.block_index === 'bigint' &&
              typeof raw.Ok.fee_amount_paid === 'bigint') {
            const result = mapLiquidationSuccessWithFee(vaultId, raw.Ok);
            clearManualLiquidationHold(owner, vaultId); mayHaveMutated = false;
            return result;
          }
          // A backend error can follow a token pull. Reconciliation, never a blind replay.
          return { success: false, manualLiquidationNeedsReview: true,
            error: `${raw && 'Err' in raw ? ApiClient.formatProtocolError(raw.Err) : 'Liquidation outcome is unknown.'} ${MANUAL_LIQUIDATION_REVIEW}` };
        }, vaultId, { refreshBefore: false, refreshAfter: false });
      } catch (error) {
        const mismatch = error instanceof OisySwapOwnerMismatchError || isOisySenderMismatch(error);
        const detail = mismatch
          ? 'OISY is using a different account from the connected Rumi account. Reconnect the same account. No other signer was substituted.'
          : error instanceof Error ? error.message : 'Could not complete the manual liquidation.';
        return { success: false, error: mayHaveMutated ? `${detail} ${MANUAL_LIQUIDATION_REVIEW}` : detail,
          manualLiquidationNeedsReview: mayHaveMutated };
      } finally {
        try { await action?.close(); } catch { /* Cleanup must not replace the recorded action outcome. */ }
      }
    }

    static async liquidateVaultPartial(vaultId: number, icusdAmount: number): Promise<VaultOperationResult> {
      if (isOisyWallet()) return ApiClient.liquidateVaultOisy(vaultId, 'partial', icusdAmount);
      return ApiClient.executeSequentialOperation(async () => {
        try {
          console.log(`Partially liquidating vault #${vaultId} with ${icusdAmount} icUSD`);
          
          // Standard-wallet path: validate against the current liquidatable set.
          {
            const vaults = await ApiClient.getLiquidatableVaults();
            const vault = vaults.find(v => Number(v.vault_id) === vaultId);

            if (!vault) {
              return {
                success: false,
                error: "Vault not found or is not liquidatable"
              };
            }

            // Validate that partial liquidation amount is reasonable
            const totalDebt = Number(vault.borrowed_icusd_amount) / E8S;
            const maxPartialAmount = totalDebt * 0.5; // 50% maximum

            if (icusdAmount > totalDebt) {
              return {
                success: false,
                error: `Cannot liquidate more than total debt (${totalDebt.toFixed(2)} icUSD)`
              };
            }

            if (icusdAmount > maxPartialAmount) {
              return {
                success: false,
                error: `Partial liquidation limited to 50% of debt (${maxPartialAmount.toFixed(2)} icUSD maximum)`
              };
            }

            console.log(`Vault #${vaultId} partial liquidation: ${icusdAmount} icUSD of ${totalDebt} icUSD total debt`);
          }
          
          // Check and set allowance for icUSD with a 20% buffer
          const bufferedAmount = BigInt(Math.floor((icusdAmount * 1.2) * E8S));
          const spenderCanisterId = CONFIG.currentCanisterId;
          const icusdAmountE8s = BigInt(Math.floor(icusdAmount * E8S));

          const currentAllowance = await walletOperations.checkIcusdAllowance(spenderCanisterId);
          console.log(`Current icUSD allowance: ${Number(currentAllowance) / E8S}`);

          if (currentAllowance < bufferedAmount) {
            const LARGE_APPROVAL = BigInt(100_000_000_000_000_000);
            console.log(`Setting large icUSD approval (1B) to avoid future popups`);

            const approvalResult = await walletOperations.approveIcusdTransfer(
              LARGE_APPROVAL,
              spenderCanisterId
            );

            if (!approvalResult.success) {
              return {
                success: false,
                error: approvalResult.error || "Failed to approve icUSD transfer"
              };
            }

            await new Promise(resolve => setTimeout(resolve, 1000));
          }

          // Now proceed with partial liquidation
          const actor = await ApiClient.getAuthenticatedActor();
          const result = await actor.liquidate_vault_partial({ vault_id: BigInt(vaultId), amount: icusdAmountE8s });
          
          if ('Ok' in result) {
            return mapLiquidationSuccessWithFee(vaultId, result.Ok);
          } else {
            return {
              success: false,
              error: ApiClient.formatProtocolError(result.Err)
            };
          }
        } catch (err) {
          console.error('Error partially liquidating vault:', err);
          
          // Check for specific underflow error and provide a better message
          const errorMessage = err instanceof Error ? err.message : String(err);
          if (errorMessage.includes('underflow') && errorMessage.includes('numeric.rs')) {
            return {
              success: false,
              error: "Partial liquidation failed due to a calculation error. The vault may have been modified or its state has changed."
            };
          }
          
          return {
            success: false,
            error: err instanceof Error ? err.message : 'Unknown error partially liquidating vault'
          };
        }
      }, vaultId); // Pass vaultId to ensure proper operation tracking
    }

    /**
     * Partially liquidate a vault using ckUSDT or ckUSDC
     */
    static async liquidateVaultPartialWithStable(
      vaultId: number,
      icusdAmount: number,
      tokenType: 'CKUSDT' | 'CKUSDC'
    ): Promise<VaultOperationResult> {
      if (isOisyWallet()) return ApiClient.liquidateVaultOisy(vaultId, 'stable', icusdAmount, tokenType);
      return ApiClient.executeSequentialOperation(async () => {
        try {
          console.log(`Partially liquidating vault #${vaultId} with ${icusdAmount} ${tokenType}`);

          // Convert icUSD amount (e8s) to ckstable amount (e6s).
          // ICRC-2 transfer_from deducts (amount + ledger_fee) from allowance.
          const STABLE_LEDGER_FEE = BigInt(10_000); // 0.01 USDT/USDC
          const amountE8s = Math.floor(icusdAmount * E8S);
          const stableE6s = Math.floor(amountE8s / 100);
          const spenderCanisterId = CONFIG.currentCanisterId;

          // Standard-wallet path: validate and compute the existing protocol-fee buffer.
          let bufferedE6s = 0n;
          {
            const vaults = await ApiClient.getLiquidatableVaults();
            const vault = vaults.find(v => Number(v.vault_id) === vaultId);
            if (!vault) {
              return { success: false, error: "Vault not found or is not liquidatable" };
            }

            const totalDebt = Number(vault.borrowed_icusd_amount) / E8S;
            if (icusdAmount > totalDebt) {
              return { success: false, error: `Cannot liquidate more than total debt (${totalDebt.toFixed(2)} icUSD)` };
            }

            // Fetch the admin-settable repay fee rate
            const status = await QueryOperations.getProtocolStatus();
            const feeRate = status.ckstableRepayFee || 0;
            const protocolFee = BigInt(Math.ceil(stableE6s * feeRate));
            bufferedE6s = BigInt(stableE6s) + protocolFee + STABLE_LEDGER_FEE + STABLE_LEDGER_FEE;
          }

          const liq_token_type = tokenType === 'CKUSDT' ? { 'CKUSDT' : null } as const : { 'CKUSDC' : null } as const;
          const vaultArgWithToken = {
            vault_id: BigInt(vaultId),
            amount: BigInt(amountE8s),
            token_type: liq_token_type
          };

          const currentAllowance = await walletOperations.checkStableAllowance(spenderCanisterId, tokenType);
          if (currentAllowance < bufferedE6s) {
            const LARGE_APPROVAL = BigInt(1_000_000_000_000_000);
            console.log(`Setting large ${tokenType} approval (1B) to avoid future popups`);
            const approvalResult = await walletOperations.approveStableTransfer(
              LARGE_APPROVAL, spenderCanisterId, tokenType
            );
            if (!approvalResult.success) {
              return { success: false, error: approvalResult.error || `Failed to approve ${tokenType} transfer` };
            }
            await new Promise(resolve => setTimeout(resolve, 1000));
          }

          const actor = await ApiClient.getAuthenticatedActor();
          const result = await actor.liquidate_vault_partial_with_stable(vaultArgWithToken);

          if ('Ok' in result) {
            return mapLiquidationSuccessWithFee(vaultId, result.Ok);
          } else {
            return { success: false, error: ApiClient.formatProtocolError(result.Err) };
          }
        } catch (err) {
          console.error('Error liquidating with stable token:', err);
          const errorMessage = err instanceof Error ? err.message : String(err);
          if (errorMessage.includes('underflow')) {
            return { success: false, error: "Liquidation failed due to a calculation error. The vault may have been modified." };
          }
          return { success: false, error: errorMessage };
        }
      }, vaultId);
    }

    /**
     * Liquidate a specific vault (complete liquidation)
     * @param vaultId The ID of the vault to liquidate
     */
    static async liquidateVault(vaultId: number): Promise<VaultOperationResult> {
      if (isOisyWallet()) return ApiClient.liquidateVaultOisy(vaultId, 'full');
      return ApiClient.executeSequentialOperation(async () => {
        try {
          console.log(`Liquidating vault #${vaultId}`);
          
          // Standard-wallet path: validate and compute the existing allowance buffer.
          const spenderCanisterId = CONFIG.currentCanisterId;
          let bufferedDebt = 0n;
          {
            const vaults = await ApiClient.getLiquidatableVaults();
            const vault = vaults.find(v => Number(v.vault_id) === vaultId);

            if (!vault) {
              return {
                success: false,
                error: "Vault not found or is not liquidatable"
              };
            }

            // Convert debt amount from bigint to number
            const icusdDebt = Number(vault.borrowed_icusd_amount) / E8S;
            console.log(`Vault #${vaultId} has debt of ${icusdDebt} icUSD`);

            // Check and set allowance for icUSD with a 50% buffer
            bufferedDebt = BigInt(Math.floor((icusdDebt * 1.5) * E8S));
          }

          const currentAllowance = await walletOperations.checkIcusdAllowance(spenderCanisterId);
          console.log(`Current icUSD allowance: ${Number(currentAllowance) / E8S}`);

          if (currentAllowance < bufferedDebt) {
            const LARGE_APPROVAL = BigInt(100_000_000_000_000_000);
            console.log(`Setting large icUSD approval (1B) to avoid future popups`);

            const approvalResult = await walletOperations.approveIcusdTransfer(
              LARGE_APPROVAL,
              spenderCanisterId
            );

            if (!approvalResult.success) {
              return {
                success: false,
                error: approvalResult.error || "Failed to approve icUSD transfer"
              };
            }

            await new Promise(resolve => setTimeout(resolve, 1000));
          }

          // Now proceed with liquidation
          const actor = await ApiClient.getAuthenticatedActor();
          const result = await actor.liquidate_vault(BigInt(vaultId));
          
          if ('Ok' in result) {
            return mapLiquidationSuccessWithFee(vaultId, result.Ok);
          } else {
            return {
              success: false,
              error: ApiClient.formatProtocolError(result.Err)
            };
          }
        } catch (err) {
          console.error('Error liquidating vault:', err);
          
          // Check for specific underflow error and provide a better message
          const errorMessage = err instanceof Error ? err.message : String(err);
          if (errorMessage.includes('underflow') && errorMessage.includes('numeric.rs')) {
            return {
              success: false,
              error: "Liquidation failed due to a calculation error. The vault may have already been liquidated or its state has changed."
            };
          }
          
          return {
            success: false,
            error: err instanceof Error ? err.message : 'Unknown error liquidating vault'
          };
        }
      }, vaultId); // Pass vaultId to ensure proper operation tracking
    }

  /**
   * Clear all stale operation states
   */
  private static clearAllStaleOperations() {
    const now = Date.now();
    let clearedCount = 0;
    for (const [operationId, startedAt] of ApiClient.operationTimestamps) {
      if (now - startedAt > ApiClient.STALE_OPERATION_TIMEOUT) {
        ApiClient.operationTimestamps.delete(operationId);
        clearedCount++;
      }
    }
    // The active-operation lock is released only by executeSequentialOperation's
    // finally block. A periodic timeout must never admit a second mutation while
    // the first operation is still unresolved.
    if (clearedCount > 0) {
      console.log(`Cleared ${clearedCount} stale vault operation timestamps`);
    }
  }
  


}

// Add treasury service for accessing fee data
export class TreasuryService {
  private static readonly TREASURY_CANISTER_ID = CANISTER_IDS.TREASURY;
  
  // Get treasury status and balances
  static async getTreasuryStatus(): Promise<{
    totalDeposits: number;
    balances: { [key: string]: number };
    controller: string;
    isPaused: boolean;
  }> {
    try {
      // Create anonymous actor for treasury queries
      const treasuryActor = Actor.createActor(treasuryIDL as any, {
        agent: new HttpAgent({ host: CONFIG.host }),
        canisterId: this.TREASURY_CANISTER_ID
      }) as any; // Type as 'any' to handle the treasury service interface
      
      const status = await treasuryActor.get_status();
      
      // Convert the balances array to a more usable object format
      const balances: { [key: string]: number } = {};
      if (status.balances) {
        for (const [assetType, assetBalance] of status.balances) {
          let assetKey = 'UNKNOWN';
          if ('ICUSD' in assetType) assetKey = 'ICUSD';
          else if ('ICP' in assetType) assetKey = 'ICP';
          else if ('CKBTC' in assetType) assetKey = 'CKBTC';
          
          balances[assetKey] = Number(assetBalance.total || 0) / E8S;
        }
      }
      
      return {
        totalDeposits: Number(status.total_deposits || 0),
        balances,
        controller: status.controller?.toString() || '',
        isPaused: Boolean(status.is_paused)
      };
    } catch (error) {
      console.error('Error getting treasury status:', error);
      throw error;
    }
  }
  
  // Get fee history (deposit records)
  static async getFeeHistory(start?: number, limit: number = 100): Promise<Array<{
    id: number;
    feeType: string;
    assetType: string;
    amount: number;
    blockIndex: number;
    timestamp: Date;
    memo: string | null;
  }>> {
    try {
      const treasuryActor = Actor.createActor(treasuryIDL as any, {
        agent: new HttpAgent({ host: CONFIG.host }),
        canisterId: this.TREASURY_CANISTER_ID
      }) as any;
      
      const deposits = await treasuryActor.get_deposits(
        start ? [BigInt(start)] : [], 
        [limit]
      );
      
      return deposits.map((deposit: any) => {
        // Parse the deposit type
        let feeType = 'Unknown';
        if (deposit.deposit_type && typeof deposit.deposit_type === 'object') {
          if ('MintingFee' in deposit.deposit_type) feeType = 'MintingFee';
          else if ('RedemptionFee' in deposit.deposit_type) feeType = 'RedemptionFee';
          else if ('LiquidationSurplus' in deposit.deposit_type) feeType = 'LiquidationSurplus';
          else if ('StabilityFee' in deposit.deposit_type) feeType = 'StabilityFee';
        }
        
        // Parse the asset type
        let assetType = 'Unknown';
        if (deposit.asset_type && typeof deposit.asset_type === 'object') {
          if ('ICUSD' in deposit.asset_type) assetType = 'ICUSD';
          else if ('ICP' in deposit.asset_type) assetType = 'ICP';
          else if ('CKBTC' in deposit.asset_type) assetType = 'CKBTC';
        }
        
        return {
          id: Number(deposit.id || 0),
          feeType,
          assetType,
          amount: Number(deposit.amount || 0) / E8S,
          blockIndex: Number(deposit.block_index || 0),
          timestamp: new Date(Number(deposit.timestamp || 0) / 1000000), // Convert from nanos
          memo: deposit.memo && deposit.memo.length > 0 ? deposit.memo[0] : null
        };
      });
    } catch (error) {
      console.error('Error getting fee history:', error);
      throw error;
    }
  }
  
  // Get total fees collected by type
  static async getFeesByType(): Promise<{ [key: string]: number }> {
    try {
      const history = await this.getFeeHistory();
      const feesByType: { [key: string]: number } = {};
      
      for (const deposit of history) {
        const key = `${deposit.feeType}_${deposit.assetType}`;
        feesByType[key] = (feesByType[key] || 0) + deposit.amount;
      }
      
      return feesByType;
    } catch (error) {
      console.error('Error calculating fees by type:', error);
      throw error;
    }
  }

  // One durable journal entry is exposed at a time so controllers can reconcile
  // an update whose reply may have been lost.
  static async getWithdrawalIntentStatus(requestId: bigint): Promise<any | null> {
    const treasuryActor = await walletStore.getActor(this.TREASURY_CANISTER_ID, treasuryIDL) as any;
    if (typeof treasuryActor.get_withdrawal_intent_status !== 'function') {
      throw new Error('This Treasury canister does not expose withdrawal status. Do not retry an uncertain withdrawal.');
    }
    const result = await treasuryActor.get_withdrawal_intent_status(requestId);
    if ('Err' in result) throw new Error(result.Err || 'Unable to read withdrawal status');
    return result.Ok?.[0] ?? null;
  }

  static async getActiveWithdrawalIntentStatus(): Promise<any | null> {
    const treasuryActor = await walletStore.getActor(this.TREASURY_CANISTER_ID, treasuryIDL) as any;
    if (typeof treasuryActor.get_active_withdrawal_intent_status !== 'function') {
      throw new Error('This Treasury canister cannot prove that no unresolved withdrawal exists. New withdrawals are disabled.');
    }
    const result = await treasuryActor.get_active_withdrawal_intent_status();
    if ('Err' in result) throw new Error(result.Err || 'Unable to check for an active withdrawal');
    return result.Ok?.[0] ?? null;
  }

  // Withdraw funds from treasury (controller only). The caller must retain and
  // reuse requestId for every retry of the same exact payload.
  static async withdrawFromTreasury(
    assetType: 'ICUSD' | 'ICP' | 'CKBTC',
    amountE8s: bigint,
    to: string,
    requestId: bigint,
    ownerPrincipal: string,
    memo?: string
  ): Promise<{ success: boolean; blockIndex?: string; error?: string }> {
    try {
      // Get authenticated actor (must be controller)
      const treasuryActor = await walletStore.getActor(this.TREASURY_CANISTER_ID, treasuryIDL) as any;
      if (get(walletStore).principal?.toString() !== ownerPrincipal) {
        throw new Error('Wallet identity changed before the Treasury withdrawal was sent');
      }
      
      // Create the asset type object in the format expected by the treasury canister
      const assetTypeObj: any = {};
      assetTypeObj[assetType] = null;
      
      const withdrawArgs = {
        asset_type: assetTypeObj,
        amount: amountE8s,
        to: Principal.fromText(to),
        memo: memo ? [memo] : [],
        request_id: [requestId]
      };
      
      const result = await treasuryActor.withdraw(withdrawArgs);
      
      if ('Ok' in result) {
        return {
          success: true,
          blockIndex: result.Ok.block_index.toString()
        };
      } else {
        return {
          success: false,
          error: result.Err || 'Unknown withdrawal error'
        };
      }
    } catch (error) {
      console.error('Error withdrawing from treasury:', error);
      return {
        success: false,
        error: error instanceof Error ? error.message : 'Unknown error'
      };
    }
  }
  
  // Check if current user is treasury controller
  static async isController(): Promise<boolean> {
    try {
      const treasuryActor = await walletStore.getActor(this.TREASURY_CANISTER_ID, treasuryIDL) as any;
      if (typeof treasuryActor.is_caller_controller !== 'function') return false;
      return Boolean(await treasuryActor.is_caller_controller());
    } catch (error) {
      console.error('Error checking controller status:', error);
      return false;
    }
  }
  
  // Get treasury withdrawal history
  static async getWithdrawalHistory(limit: number = 50): Promise<any[]> {
    try {
      const treasuryActor = Actor.createActor(treasuryIDL as any, {
        agent: new HttpAgent({ host: CONFIG.host }),
        canisterId: this.TREASURY_CANISTER_ID
      }) as any;
      
      // Get all deposits and filter for withdrawals (negative amounts or specific types)
      const deposits = await treasuryActor.get_deposits([], [limit * 2]);
      
      // In a full implementation, you'd have withdrawal events
      // For now, we return the deposit history as reference
      return deposits.map((deposit: any) => {
        // Parse deposit type
        let feeType = 'Unknown';
        if (deposit.deposit_type && typeof deposit.deposit_type === 'object') {
          if ('MintingFee' in deposit.deposit_type) feeType = 'MintingFee';
          else if ('RedemptionFee' in deposit.deposit_type) feeType = 'RedemptionFee';
          else if ('LiquidationSurplus' in deposit.deposit_type) feeType = 'LiquidationSurplus';
          else if ('StabilityFee' in deposit.deposit_type) feeType = 'StabilityFee';
        }
        
        // Parse asset type
        let assetType = 'Unknown';
        if (deposit.asset_type && typeof deposit.asset_type === 'object') {
          if ('ICUSD' in deposit.asset_type) assetType = 'ICUSD';
          else if ('ICP' in deposit.asset_type) assetType = 'ICP';
          else if ('CKBTC' in deposit.asset_type) assetType = 'CKBTC';
        }
        
        return {
          id: Number(deposit.id || 0),
          type: 'deposit', // In future: 'withdrawal'
          feeType,
          assetType,
          amount: Number(deposit.amount || 0) / E8S,
          blockIndex: Number(deposit.block_index || 0),
          timestamp: new Date(Number(deposit.timestamp || 0) / 1000000),
          memo: deposit.memo && deposit.memo.length > 0 ? deposit.memo[0] : null
        };
      });
    } catch (error) {
      console.error('Error getting withdrawal history:', error);
      throw error;
    }
  }
}

// Add Treasury Management Component for controller UI
export class TreasuryManagementService {
  // Get summary of all collected fees
  static async getFeeSummary(): Promise<{
    totalByAsset: { [key: string]: number };
    totalByType: { [key: string]: number };
    recentActivity: any[];
  }> {
    try {
      const [status, history] = await Promise.all([
        TreasuryService.getTreasuryStatus(),
        TreasuryService.getFeeHistory()
      ]);
      
      // Calculate totals by asset type
      const totalByAsset = {
        ICUSD: status.balances.ICUSD || 0,
        ICP: status.balances.ICP || 0,
        CKBTC: status.balances.CKBTC || 0
      };
      
      // Calculate totals by fee type
      const totalByType: { [key: string]: number } = {};
      history.forEach(fee => {
        const key = `${fee.feeType}_${fee.assetType}`;
        totalByType[key] = (totalByType[key] || 0) + fee.amount;
      });
      
      // Get recent activity (last 10 items)
      const recentActivity = history.slice(0, 10);
      
      return {
        totalByAsset,
        totalByType,
        recentActivity
      };
    } catch (error) {
      console.error('Error getting fee summary:', error);
      throw error;
    }
  }
  
  // Estimate protocol revenue in USD
  static async getRevenueEstimate(icpPrice: number): Promise<{
    totalUSD: number;
    breakdown: { [key: string]: number };
  }> {
    try {
      const summary = await this.getFeeSummary();
      
      // Convert to USD values (assuming icUSD = $1)
      const icusdUSD = summary.totalByAsset.ICUSD * 1.0;  // 1:1 with USD
      const icpUSD = summary.totalByAsset.ICP * icpPrice;
      const ckbtcUSD = summary.totalByAsset.CKBTC * 50000; // Rough BTC price estimate
      
      return {
        totalUSD: icusdUSD + icpUSD + ckbtcUSD,
        breakdown: {
          icUSD: icusdUSD,
          ICP: icpUSD,
          ckBTC: ckbtcUSD
        }
      };
    } catch (error) {
      console.error('Error calculating revenue estimate:', error);
      throw error;
    }
  }
}
