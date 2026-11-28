/**
 * Native-XRP collateral service (P5).
 *
 * Wraps the backend's XRP CDP endpoints behind clean, UI-friendly types. The flow a
 * native-XRP vault goes through:
 *
 *   1. openXrpVault()      -> reserves a vault id + derives a per-vault XRPL custody
 *                             address (threshold Ed25519). No collateral yet.
 *   2. user sends XRP to that custody address from any XRPL wallet (off-chain).
 *   3. confirmXrpDeposit() -> the protocol verifies the on-chain balance and credits
 *                             the vault; from here it is a normal CDP vault (borrow /
 *                             repay / withdraw use the generic vault endpoints).
 *   4. withdraw / close / liquidation produces an XrpClaim (XRP owed back out of the
 *      custody address). settleXrpClaim() signs + broadcasts the XRPL Payment.
 *
 * Mutations go through `ApiClient.executeSequentialOperation` (single in-flight
 * protocol op) and `callWithOisyFalseNegativeGuard` (Oisy signer false-negative
 * resilience), mirroring the ICP vault path in apiClient.ts. Reads use the
 * AUTHENTICATED actor because `get_my_xrp_*` filter by caller.
 */

import type { _SERVICE, XrpClaim } from '$declarations/rumi_protocol_backend/rumi_protocol_backend.did';
import { idlFactory as rumi_backendIDL } from '$declarations/rumi_protocol_backend/rumi_protocol_backend.did.js';
import { browser } from '$app/environment';
import { get } from 'svelte/store';
import { CONFIG } from '../config';
import { walletStore } from '../stores/wallet';
import { currentWalletType, WALLET_TYPES } from './auth';
import { createOisyActor, getOisySignerAgent, openOisySignerChannel } from './oisySigner';
import { assertActionBoundContextCurrent, type ActionBoundContext } from './protocol/walletOperations';
import { ApiClient } from './protocol/apiClient';
import { callWithOisyFalseNegativeGuard, isOisyLandedSentinel } from './protocol/oisyResilience';
import { mapOptionalXrpClaimId, xrpClaimIdToBigInt, type XrpClaimId } from './xrpPayoutHelpers';

/** 1 XRP = 1,000,000 drops (XRPL native, 6 decimals). */
export const DROPS_PER_XRP = 1_000_000;

/** Convert drops (the on-wire integer unit) to a whole-XRP number for display. */
export function dropsToXrp(drops: bigint | number): number {
  return Number(drops) / DROPS_PER_XRP;
}

// ─── UI-friendly view types ──────────────────────────────────────────────────

export interface XrpVaultOpenView {
  /** Reserved vault id (also the threshold-derivation nonce). */
  vaultId: number;
  /** The per-vault XRPL classic custody address (starts with `r`). */
  custodyAddress: string;
  /** XRPL reserve base fetched by the backend when the custody address was prepared. */
  reserveBaseDrops: bigint;
}

export interface XrpPendingDepositView {
  vaultId: number;
  custodyAddress: string;
  openedAtMs: number;
  reserveBaseDrops: bigint;
}

export interface XrpClaimView {
  claimId: XrpClaimId;
  /** XRP owed to the claimant, in drops. */
  drops: bigint;
  /** XRP owed, as a whole-XRP number (display). */
  xrp: number;
  createdAtMs: number;
  /** Custody nonce used by native-XRP vault claims; matches vault id for manual recovery. */
  custodyNonce: number;
  vaultId: number;
  /** True once a settlement Payment has been signed + submitted (awaiting confirm). */
  inFlight: boolean;
  /** The in-flight Payment's local tx hash, if any. */
  inFlightTxHash: string | null;
  settlementDestination?: string;
  settlementDestinationTag?: number | null;
  quarantineReason: string | null;
}

export interface XrpOpResult<T> {
  success: boolean;
  data?: T;
  error?: string;
  /** Set when the Oisy false-negative guard confirmed the op landed despite a signer error. */
  oisyResilient?: boolean;
}

/**
 * Tri-state read of the caller's pending deposits: a failed read is NOT the
 * same as "no pending deposits" (see {@link XrpVaultService.readMyPendingDeposits}).
 */
export type XrpPendingDepositsRead =
  | {
      ok: true;
      deposits: XrpPendingDepositView[];
      source: 'backend' | 'cache';
      /**
       * True when the answer cannot be trusted as "nothing pending": a cache-sourced
       * EMPTY list (gesture-gated signer, no backend read possible) only means this
       * browser has not seen a pending deposit, not that the backend has none.
       */
      unknown?: boolean;
    }
  | { ok: false; error: string };

interface CachedXrpPendingDeposit extends XrpPendingDepositView {
  updatedAtMs: number;
}

/**
 * On-disk shape of {@link CachedXrpPendingDeposit}. `JSON.stringify` throws
 * "Do not know how to serialize a BigInt", so drops are persisted as a decimal
 * string and revived by {@link toDropsBigInt}.
 */
interface StoredXrpPendingDeposit extends Omit<CachedXrpPendingDeposit, 'reserveBaseDrops'> {
  reserveBaseDrops: string;
}

interface XrpReadOptions {
  /**
   * Oisy calls route through the popup signer. Passive UI refreshes must keep
   * this false; explicit user-triggered refreshes can opt in.
   */
  allowSigner?: boolean;
}

const XRP_PENDING_CACHE_PREFIX = 'rumi_xrp_pending_deposits:';
const XRP_HIDDEN_PENDING_PREFIX = 'rumi_xrp_hidden_pending_deposits:';
export const XRP_PENDING_DEPOSITS_CHANGED = 'rumi:xrp-pending-deposits-changed';

function currentPrincipalText(): string | null {
  return get(walletStore).principal?.toText?.() ?? null;
}

function isOisySignerWallet(): boolean {
  return get(currentWalletType) === WALLET_TYPES.OISY;
}

function pendingCacheKey(owner: string): string {
  return `${XRP_PENDING_CACHE_PREFIX}${owner}`;
}

function hiddenPendingCacheKey(owner: string): string {
  return `${XRP_HIDDEN_PENDING_PREFIX}${owner}`;
}

/** Revive persisted drops (decimal string, or a legacy number) as a bigint. */
function toDropsBigInt(value: unknown): bigint {
  if (typeof value === 'bigint') return value;
  if (typeof value === 'number') return Number.isFinite(value) ? BigInt(Math.trunc(value)) : 0n;
  if (typeof value === 'string' && /^\d+$/.test(value.trim())) return BigInt(value.trim());
  return 0n;
}

/**
 * The pending-deposit cache is a best-effort convenience for Oisy passive reads.
 * A failed write (quota, private mode, BigInt) must never surface as a failed
 * vault open: the on-chain pending deposit is authoritative and re-readable.
 */
function persist(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch (e) {
    console.warn('xrp pending-deposit cache write failed (non-fatal):', e);
  }
}

function readHiddenPendingIds(owner = currentPrincipalText()): Set<number> {
  if (!browser || !owner) return new Set();
  try {
    const raw = localStorage.getItem(hiddenPendingCacheKey(owner));
    if (!raw) return new Set();
    const parsed = JSON.parse(raw) as number[];
    if (!Array.isArray(parsed)) return new Set();
    return new Set(parsed.filter((id) => Number.isFinite(id)));
  } catch {
    return new Set();
  }
}

function writeHiddenPendingIds(ids: Set<number>, owner = currentPrincipalText()) {
  if (!browser || !owner) return;
  persist(hiddenPendingCacheKey(owner), JSON.stringify([...ids].sort((a, b) => a - b)));
}

function emitPendingDepositsChanged() {
  if (browser) window.dispatchEvent(new CustomEvent(XRP_PENDING_DEPOSITS_CHANGED));
}

function visiblePendingDeposits(pending: XrpPendingDepositView[], owner = currentPrincipalText()): XrpPendingDepositView[] {
  const hidden = readHiddenPendingIds(owner);
  return pending.filter((p) => !hidden.has(p.vaultId));
}

/** Exported for tests: the localStorage round-trip must survive bigint drops. */
export function readCachedPendingDeposits(owner = currentPrincipalText()): XrpPendingDepositView[] {
  if (!browser || !owner) return [];
  try {
    const raw = localStorage.getItem(pendingCacheKey(owner));
    if (!raw) return [];
    const parsed = JSON.parse(raw) as StoredXrpPendingDeposit[];
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((p) => Number.isFinite(p.vaultId) && typeof p.custodyAddress === 'string')
      .map((p) => ({
        vaultId: p.vaultId,
        custodyAddress: p.custodyAddress,
        openedAtMs: Number.isFinite(p.openedAtMs) ? p.openedAtMs : p.updatedAtMs,
        reserveBaseDrops: toDropsBigInt(p.reserveBaseDrops),
      }));
  } catch {
    return [];
  }
}

/** Exported for tests: see {@link readCachedPendingDeposits}. */
export function writeCachedPendingDeposits(pending: XrpPendingDepositView[], owner = currentPrincipalText()) {
  if (!browser || !owner) return;
  const deduped = new Map<number, CachedXrpPendingDeposit>();
  for (const p of pending) {
    deduped.set(p.vaultId, {
      ...p,
      updatedAtMs: Date.now(),
    });
  }
  const stored: StoredXrpPendingDeposit[] = [...deduped.values()].map((p) => ({
    ...p,
    reserveBaseDrops: toDropsBigInt(p.reserveBaseDrops).toString(),
  }));
  persist(pendingCacheKey(owner), JSON.stringify(stored));
}

function rememberPendingDeposit(pending: XrpPendingDepositView, owner = currentPrincipalText()) {
  const existing = readCachedPendingDeposits(owner).filter((p) => p.vaultId !== pending.vaultId);
  writeCachedPendingDeposits([...existing, pending], owner);
  const hidden = readHiddenPendingIds(owner);
  hidden.delete(pending.vaultId);
  writeHiddenPendingIds(hidden, owner);
  emitPendingDepositsChanged();
}

function forgetPendingDeposit(vaultId: number, owner = currentPrincipalText()) {
  writeCachedPendingDeposits(
    readCachedPendingDeposits(owner).filter((p) => p.vaultId !== vaultId),
    owner
  );
  const hidden = readHiddenPendingIds(owner);
  hidden.delete(vaultId);
  writeHiddenPendingIds(hidden, owner);
  emitPendingDepositsChanged();
}

function normalizeXrpError(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error);
  const lower = message.toLowerCase();
  if (lower.includes('xrp account_info failed') && lower.includes('network is unreachable')) {
    return 'Could not reach the XRP Ledger to verify this deposit. Your XRP is not lost; wait a minute and try Confirm again.';
  }
  if (lower.includes('xrp account_info failed')) {
    return 'Could not verify the XRP deposit right now. The custody address is still yours; try Confirm again in a minute.';
  }
  if (lower.includes('xrp custody account is unfunded')) {
    return 'No XRP has reached this custody address yet. If you just sent it, wait for the XRPL transaction to settle and try again.';
  }
  return message;
}

// ─── Service ─────────────────────────────────────────────────────────────────

function toClaimView([claimId, c]: [bigint, XrpClaim]): XrpClaimView {
  const settlement = c.settlement.length > 0 ? c.settlement[0] : null;
  const custodyNonce = Number(c.custody_nonce);
  return {
    claimId: mapOptionalXrpClaimId([claimId]) ?? claimId.toString(),
    drops: c.drops,
    xrp: dropsToXrp(c.drops),
    createdAtMs: Number(c.created_at_ns / 1_000_000n),
    custodyNonce,
    vaultId: custodyNonce,
    inFlight: settlement !== null,
    inFlightTxHash: settlement ? settlement.tx_hash : null,
    settlementDestination: settlement?.destination?.[0],
    settlementDestinationTag: settlement?.destination?.[0] !== undefined ? settlement.destination_tag?.[0] ?? null : undefined,
    quarantineReason: c.quarantine_reason.length > 0 ? c.quarantine_reason[0] ?? null : null,
  };
}

export class XrpVaultService {
  private static async actor(): Promise<_SERVICE> {
    return (await walletStore.getActor(CONFIG.currentCanisterId, rumi_backendIDL)) as _SERVICE;
  }

  /** The shared Oisy signer is pre-warmed by the root layout. Open it from the click
   * before queueing or awaiting an actor so the claimed owner authenticates the read or write. */
  private static async borrowerClaimActor(ctx: ActionBoundContext): Promise<_SERVICE> {
    assertActionBoundContextCurrent(ctx);
    if (isOisySignerWallet()) {
      const owner = get(walletStore).principal!;
      await openOisySignerChannel(owner);
      assertActionBoundContextCurrent(ctx);
      const agent = await getOisySignerAgent(owner);
      assertActionBoundContextCurrent(ctx);
      return createOisyActor(CONFIG.currentCanisterId, rumi_backendIDL, agent);
    }
    const actor = await this.actor();
    assertActionBoundContextCurrent(ctx);
    return actor;
  }

  /**
   * Open a native-XRP vault: reserves a vault id and returns the XRPL custody
   * address the user must fund. No collateral is credited and no icUSD is minted
   * until {@link confirmXrpDeposit}.
   */
  static async openXrpVault(): Promise<XrpOpResult<XrpVaultOpenView>> {
    return ApiClient.executeSequentialOperation(async () => {
      try {
        const actor = await this.actor();
        const result = await callWithOisyFalseNegativeGuard(
          () => actor.open_xrp_vault(),
          // Verifier: a fresh pending deposit now exists for this caller.
          async () => {
            const pending = await actor.get_my_xrp_pending_deposits();
            return pending.length > 0;
          },
          'open_xrp_vault'
        );
        // Oisy guard confirmed it landed but we don't have the reply: re-read the
        // newest pending deposit so the UI still gets the custody address.
        if (isOisyLandedSentinel(result)) {
          const pending = await actor.get_my_xrp_pending_deposits();
          if (pending.length === 0) {
            return { success: false, error: 'Vault opened but no pending deposit found; refresh and retry.' };
          }
          const [vaultId, dep] = pending[pending.length - 1];
          const view = {
            vaultId: Number(vaultId),
            custodyAddress: dep.custody_address,
            openedAtMs: Number(dep.opened_at_ns / 1_000_000n),
            reserveBaseDrops: dep.reserve_base_drops,
          };
          rememberPendingDeposit(view);
          return {
            success: true,
            oisyResilient: true,
            data: {
              vaultId: Number(vaultId),
              custodyAddress: dep.custody_address,
              reserveBaseDrops: dep.reserve_base_drops,
            },
          };
        }
        if ('Ok' in result) {
          rememberPendingDeposit({
            vaultId: Number(result.Ok.vault_id),
            custodyAddress: result.Ok.custody_address,
            openedAtMs: Date.now(),
            reserveBaseDrops: result.Ok.reserve_base_drops,
          });
          return {
            success: true,
            data: {
              vaultId: Number(result.Ok.vault_id),
              custodyAddress: result.Ok.custody_address,
              reserveBaseDrops: result.Ok.reserve_base_drops,
            },
          };
        }
        return { success: false, error: normalizeXrpError(ApiClient.formatProtocolError(result.Err)) };
      } catch (e) {
        return { success: false, error: normalizeXrpError(e) };
      }
    });
  }

  /**
   * Verify the user's deposit landed on the custody address and credit the vault.
   * Returns the credited collateral in drops. NOT idempotent: a successful confirm
   * removes the pending deposit on the backend, so a repeat call errors with
   * "No pending XRP deposit for this vault". (The Oisy verifier below relies on this:
   * pending-deposit-gone === confirmed.)
   */
  static async confirmXrpDeposit(vaultId: number): Promise<XrpOpResult<{ creditedDrops: bigint }>> {
    return ApiClient.executeSequentialOperation(async () => {
      try {
        const actor = await this.actor();
        const result = await callWithOisyFalseNegativeGuard(
          () => actor.confirm_xrp_deposit(BigInt(vaultId)),
          // Verifier: the pending deposit for this vault is gone (it was confirmed).
          async () => {
            const pending = await actor.get_my_xrp_pending_deposits();
            return !pending.some(([id]) => Number(id) === vaultId);
          },
          `confirm_xrp_deposit #${vaultId}`
        );
        if (isOisyLandedSentinel(result)) {
          forgetPendingDeposit(vaultId);
          return { success: true, oisyResilient: true, data: { creditedDrops: 0n } };
        }
        if ('Ok' in result) {
          forgetPendingDeposit(vaultId);
          return { success: true, data: { creditedDrops: result.Ok } };
        }
        return { success: false, error: normalizeXrpError(ApiClient.formatProtocolError(result.Err)) };
      } catch (e) {
        return { success: false, error: normalizeXrpError(e) };
      }
    });
  }

  /**
   * Settle an XRP claim: sign + broadcast the XRPL Payment to `destination`. This is
   * a two-phase, anti-double-pay flow on the backend — the first call signs+submits
   * (the claim stays until the Payment validates), a follow-up call confirms it and
   * clears the claim. Pass `destinationTag` for exchange-hosted accounts that need
   * one; ordinary self-custody addresses continue through the legacy untagged
   * endpoint. The UI should call this again (or rely on polling) until the claim
   * disappears from {@link getMyClaims}. Returns the (local) tx hash.
   */
  static async settleXrpClaim(
    claimId: XrpClaimId | number | bigint,
    destination: string,
    destinationTag?: number,
    ctx?: ActionBoundContext
  ): Promise<XrpOpResult<{ txHash: string }>> {
    try {
      const claimIdBig = xrpClaimIdToBigInt(claimId);
      const claimIdText = claimIdBig.toString();
      if (
        destinationTag !== undefined &&
        (!Number.isInteger(destinationTag) || destinationTag < 0 || destinationTag > 0xffffffff)
      ) {
        return { success: false, error: 'Destination tag must be a whole number from 0 to 4294967295.' };
      }
      const boundActor = ctx ? await this.borrowerClaimActor(ctx) : undefined;
      return await ApiClient.executeSequentialOperation(async () => {
        const actor = boundActor ?? await this.actor();
        if (ctx) assertActionBoundContextCurrent(ctx);
        const operation =
          destinationTag === undefined
            ? () => actor.settle_xrp_claim(claimIdBig, destination)
            : () => actor.settle_xrp_claim_with_tag(claimIdBig, destination, destinationTag);
        const result = await callWithOisyFalseNegativeGuard(
          operation,
          // Verifier: the first settle phase records `claim.settlement` BEFORE the
          // submit outcall (backend vault.rs), so if the canister executed at all the
          // claim is now either gone (validated + removed) or carries a settlement.
          // Either way the Payment is on its way — treat it as landed so an Oisy
          // false-negative isn't reported as a hard failure.
          async () => {
            if (ctx) assertActionBoundContextCurrent(ctx);
            const claims = await actor.get_my_xrp_claims();
            if (ctx) assertActionBoundContextCurrent(ctx);
            const entry = claims.find(([id]) => id.toString() === claimIdText);
            return !entry || entry[1].settlement.length > 0;
          },
          destinationTag === undefined ? `settle_xrp_claim #${claimIdText}` : `settle_xrp_claim_with_tag #${claimIdText}`
        );
        if (ctx) assertActionBoundContextCurrent(ctx);
        if (isOisyLandedSentinel(result)) {
          return { success: true, oisyResilient: true, data: { txHash: '' } };
        }
        if ('Ok' in result) {
          return { success: true, data: { txHash: result.Ok } };
        }
        return { success: false, error: ApiClient.formatProtocolError(result.Err) };
      });
    } catch (e) {
      return { success: false, error: e instanceof Error ? e.message : String(e) };
    }
  }

  /**
   * Does the caller's vault list (a public QUERY, never a signer call) contain
   * this vault? Used after `confirm_xrp_deposit` reports "No pending XRP deposit":
   * a consumed pending deposit means the vault was created by an earlier confirm,
   * which is success, not a failed deposit. The backend list is the authority.
   */
  static async ownsVault(vaultId: number): Promise<boolean> {
    const vaults = await ApiClient.getUserVaults(true);
    return vaults.some((v) => v.vaultId === vaultId);
  }

  static async hasOutstandingClaim(claimId: XrpClaimId | number | bigint): Promise<boolean> {
    const claimIdText = xrpClaimIdToBigInt(claimId).toString();
    const actor = await this.actor();
    const claims = await actor.get_my_xrp_claims();
    return claims.some(([id]) => id.toString() === claimIdText);
  }

  /** The caller's native-XRP vaults still awaiting their on-chain deposit. */
  static async getMyPendingDeposits(options: XrpReadOptions = {}): Promise<XrpPendingDepositView[]> {
    if (isOisySignerWallet() && !options.allowSigner) {
      return visiblePendingDeposits(readCachedPendingDeposits());
    }

    try {
      const actor = await this.actor();
      const pending = await actor.get_my_xrp_pending_deposits();
      const views = pending.map(([vaultId, dep]) => ({
        vaultId: Number(vaultId),
        custodyAddress: dep.custody_address,
        openedAtMs: Number(dep.opened_at_ns / 1_000_000n),
        reserveBaseDrops: dep.reserve_base_drops,
      }));
      writeCachedPendingDeposits(views);
      return visiblePendingDeposits(views);
    } catch (e) {
      console.error('getMyPendingDeposits failed:', e);
      return isOisySignerWallet() ? visiblePendingDeposits(readCachedPendingDeposits()) : [];
    }
  }

  /**
   * Like {@link getMyPendingDeposits} but a failed read is observable and the
   * list is NOT filtered by user-hidden ids. Used before opening a new vault so
   * a transient error or a dismissed banner can never lead to a second vault.
   * A gesture-gated signer (Oisy) without `allowSigner` gets the local cache
   * (`source: 'cache'`) because a backend read would need a signer popup.
   */
  static async readMyPendingDeposits(options: XrpReadOptions = {}): Promise<XrpPendingDepositsRead> {
    if (isOisySignerWallet() && !options.allowSigner) {
      const cached = readCachedPendingDeposits();
      return { ok: true, deposits: cached, source: 'cache', ...(cached.length === 0 ? { unknown: true } : {}) };
    }
    try {
      const actor = await this.actor();
      const pending = await actor.get_my_xrp_pending_deposits();
      const views = pending.map(([vaultId, dep]) => ({
        vaultId: Number(vaultId),
        custodyAddress: dep.custody_address,
        openedAtMs: Number(dep.opened_at_ns / 1_000_000n),
        reserveBaseDrops: dep.reserve_base_drops,
      }));
      writeCachedPendingDeposits(views);
      return { ok: true, deposits: views, source: 'backend' };
    } catch (e) {
      console.error('readMyPendingDeposits failed:', e);
      return { ok: false, error: e instanceof Error ? e.message : String(e) };
    }
  }

  static getHiddenPendingDeposits(): XrpPendingDepositView[] {
    const hidden = readHiddenPendingIds();
    return readCachedPendingDeposits().filter((p) => hidden.has(p.vaultId));
  }

  static hidePendingDeposit(vaultId: number) {
    const hidden = readHiddenPendingIds();
    hidden.add(vaultId);
    writeHiddenPendingIds(hidden);
    emitPendingDepositsChanged();
  }

  static restorePendingDeposit(vaultId: number) {
    const hidden = readHiddenPendingIds();
    hidden.delete(vaultId);
    writeHiddenPendingIds(hidden);
    emitPendingDepositsChanged();
  }

  /** Withdrawal form for the owner's own vaults. A failed lookup must stay distinguishable
   * from a successful read with no remaining claims. Other vaults' liquidation payouts have
   * their own address and settlement flows. */
  static async readMyClaims(ctx: ActionBoundContext): Promise<XrpClaimView[]> {
    const actor = await this.borrowerClaimActor(ctx);
    assertActionBoundContextCurrent(ctx);
    const claims = await actor.get_my_xrp_claims();
    assertActionBoundContextCurrent(ctx);
    return claims
      .filter(([, claim]) => claim.claimant.toText() === ctx.expectedPrincipalText &&
        claim.custody_owner.toText() === ctx.expectedPrincipalText)
      .map(toClaimView);
  }

  /** The caller's outstanding native-XRP claims (XRP owed back to them). */
  static async getMyClaims(options: XrpReadOptions = {}): Promise<XrpClaimView[]> {
    if (isOisySignerWallet() && !options.allowSigner) {
      return [];
    }

    try {
      const actor = await this.actor();
      const claims = await actor.get_my_xrp_claims();
      return claims.map(toClaimView);
    } catch (e) {
      console.error('getMyClaims failed:', e);
      return [];
    }
  }
}
