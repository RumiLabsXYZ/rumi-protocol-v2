import { Principal } from '@dfinity/principal';
import { threePoolService, POOL_TOKENS } from './threePoolService';
import { ammService, AMM_TOKENS, approvalAmount, tokenFeeCached, type AmmToken } from './ammService';
import { CANISTER_IDS, CONFIG } from '../config';
import { isOisyWallet } from './protocol/walletOperations';
import { getOisySignerAgent, createOisyActor } from './oisySigner';
import { canisterIDLs } from './pnp';
import { walletStore } from '../stores/wallet';
import { get } from 'svelte/store';
import { RumiAmmProvider } from './providers/rumiAmmProvider';
import { IcpswapProvider } from './providers/icpswapProvider';
import { ProviderRegistry } from './providers/providerRegistry';
import { fetchLedgerFee, getCachedLedgerFee } from './ledgerFeeService';
import type { ProviderQuote } from './providers/types';
import { providerLabel } from '../components/swap/routePresentation';
import { isOisyLandedSentinel, type OisyLandedSentinel } from './protocol/oisyResilience';

// ──────────────────────────────────────────────────────────────
// Provider registry for the 3USD <-> ICP hop.
// Quotes Rumi AMM and ICPswap 3USD/ICP in parallel and picks the winner.
// ──────────────────────────────────────────────────────────────

const _threeUsdIcpRegistryFull = new ProviderRegistry([
  new RumiAmmProvider(),
  new IcpswapProvider({
    id: 'icpswap_3usd_icp',
    poolCanisterId: CANISTER_IDS.ICPSWAP_3USD_ICP_POOL,
    token0LedgerId: CANISTER_IDS.THREEPOOL,
    token1LedgerId: CANISTER_IDS.ICP_LEDGER,
    feeBps: 30,
  }),
]);

const _threeUsdIcpRegistryIcpswapOnly = new ProviderRegistry([
  new IcpswapProvider({
    id: 'icpswap_3usd_icp',
    poolCanisterId: CANISTER_IDS.ICPSWAP_3USD_ICP_POOL,
    token0LedgerId: CANISTER_IDS.THREEPOOL,
    token1LedgerId: CANISTER_IDS.ICP_LEDGER,
    feeBps: 30,
  }),
]);

// Rumi-only fallback used when the ICPswap kill switch is off.
const _threeUsdIcpRegistryRumiOnly = new ProviderRegistry([new RumiAmmProvider()]);

// AMM1 is deliberately unavailable for new swaps while its liquidity is
// paused. Keep this routing guard beside the provider registries so a hidden
// fallback cannot send a user through AMM1 even if another UI entry point
// supplies a 3USD route directly.
export const AMM1_ROUTING_PAUSED = true;

// Dedicated registry for the direct icUSD/ICP pool on ICPswap (Task 11).
// Only ICPswap currently hosts this pair; if a Rumi AMM icUSD/ICP pool is
// added later, wire in RumiAmmProvider here too.
const _icUsdIcpRegistry = new ProviderRegistry([
  new IcpswapProvider({
    id: 'icpswap_icusd_icp',
    poolCanisterId: CANISTER_IDS.ICPSWAP_ICUSD_ICP_POOL,
    token0LedgerId: CANISTER_IDS.ICP_LEDGER,
    token1LedgerId: CANISTER_IDS.ICUSD_LEDGER,
    feeBps: 30,
  }),
]);

// Registry for direct ICPswap stablecoin <-> stablecoin pools. These are
// alternative venues to the Rumi 3pool for Case 1 (icUSD/ckUSDT/ckUSDC
// swaps): the 3pool quote is always fetched, and if ICPswap strictly beats
// it, the router sends the user there instead. One registry covers all
// three pairs -- bestQuote() already filters candidates via supports(), so
// a single registry is correct and simpler than one per pair.
const _stableIcpswapRegistry = new ProviderRegistry([
  new IcpswapProvider({
    id: 'icpswap_ckusdt_icusd',
    poolCanisterId: CANISTER_IDS.ICPSWAP_CKUSDT_ICUSD_POOL,
    token0LedgerId: CANISTER_IDS.CKUSDT_LEDGER,
    token1LedgerId: CANISTER_IDS.ICUSD_LEDGER,
    feeBps: 30,
    // icUSD (token1) is registered ICRC1 on this pool; ckUSDT (token0) is
    // ICRC2. Omitting token0Standard defaults it to ICRC2, which is correct.
    // Net effect (see IcpswapProvider.supports): this pool serves
    // ckUSDT -> icUSD but not icUSD -> ckUSDT (falls back to the 3pool).
    token1Standard: 'ICRC1',
  }),
  new IcpswapProvider({
    id: 'icpswap_icusd_ckusdc',
    poolCanisterId: CANISTER_IDS.ICPSWAP_ICUSD_CKUSDC_POOL,
    token0LedgerId: CANISTER_IDS.ICUSD_LEDGER,
    token1LedgerId: CANISTER_IDS.CKUSDC_LEDGER,
    feeBps: 30,
    // Both legs are ICRC2 on this pool (unlike the ckUSDT/icUSD pool above,
    // icUSD is registered ICRC2 here) -- no standard override needed.
  }),
  new IcpswapProvider({
    id: 'icpswap_ckusdt_ckusdc',
    poolCanisterId: CANISTER_IDS.ICPSWAP_CKUSDT_CKUSDC_POOL,
    token0LedgerId: CANISTER_IDS.CKUSDT_LEDGER,
    token1LedgerId: CANISTER_IDS.CKUSDC_LEDGER,
    feeBps: 30,
    // Both legs are ICRC2 -- no standard override needed.
  }),
]);

// ──────────────────────────────────────────────────────────────
// ICPswap routing kill switch
//
// Mirrors the backend `icpswap_routing_enabled` admin flag. When false (the
// default), the router skips every ICPswap provider and behaves as if only
// Rumi AMM + the 3pool existed. Fetched on app boot via
// `initIcpswapRoutingFlag()`; a page reload picks up admin flips. The default
// is intentionally off so a stale frontend never routes through ICPswap
// unless the backend has explicitly opted in.
// ──────────────────────────────────────────────────────────────

let _icpswapEnabled = false;

export function setIcpswapRoutingEnabled(enabled: boolean): void {
  _icpswapEnabled = enabled;
}

export function isIcpswapRoutingEnabled(): boolean {
  return _icpswapEnabled;
}

/**
 * Fetch the ICPswap routing kill switch from the backend and apply it.
 * Called once on app boot from the root layout. Errors are swallowed — a
 * failed fetch leaves the flag at its default (off), which is the safe
 * fallback.
 */
export async function initIcpswapRoutingFlag(): Promise<void> {
  try {
    const { publicActor } = await import('./protocol/apiClient');
    const enabled = await (publicActor as any).get_icpswap_routing_enabled();
    _icpswapEnabled = Boolean(enabled);
    console.log(`[swapRouter] initIcpswapRoutingFlag: ${_icpswapEnabled}`);
  } catch (err) {
    console.warn('[swapRouter] Failed to fetch icpswap_routing_enabled, defaulting to off:', err);
    _icpswapEnabled = false;
  }
}

function threeUsdIcpRegistry(): ProviderRegistry {
  if (AMM1_ROUTING_PAUSED && !_icpswapEnabled) {
    throw new Error('No route available while AMM1 routing is paused.');
  }
  if (AMM1_ROUTING_PAUSED) return _threeUsdIcpRegistryIcpswapOnly;
  return _icpswapEnabled ? _threeUsdIcpRegistryFull : _threeUsdIcpRegistryRumiOnly;
}

// ──────────────────────────────────────────────────────────────
// Route types
// ──────────────────────────────────────────────────────────────

export type RouteType =
  | 'three_pool_swap'       // Stablecoin <-> Stablecoin (direct 3pool)
  | 'icpswap_stable_direct' // Stablecoin <-> Stablecoin (direct ICPswap pool, beats 3pool)
  | 'three_pool_deposit'    // Stablecoin -> 3USD (mint via 3pool)
  | 'three_pool_redeem'     // 3USD -> Stablecoin (redeem via 3pool)
  | 'amm_swap'              // 3USD <-> ICP (direct AMM)
  | 'stable_to_icp'         // Stablecoin -> ICP (3pool deposit + AMM swap)
  | 'icp_to_stable'         // ICP -> Stablecoin (AMM swap + 3pool redeem)
  | 'stable_to_icp_via_icusd' // Stablecoin -> icUSD (3pool) -> ICP (ICPswap)
  | 'icp_to_stable_via_icusd' // ICP -> icUSD (ICPswap) -> Stablecoin (3pool)
  | 'icusd_icp_direct';     // icUSD <-> ICP (direct ICPswap icUSD/ICP pool)

/**
 * A venue the user can pick for a route. Only offered where two independent
 * venues can each carry the whole swap (currently stablecoin <-> stablecoin:
 * Rumi 3pool vs the best direct ICPswap pool).
 */
export interface RouteOption {
  /** 'three_pool' or the ICPswap ProviderId */
  id: string;
  /** Venue label shown in the picker */
  label: string;
  /** Net estimated output (raw units of the output token) */
  estimatedOutput: bigint;
}

export interface RouteOptions {
  /** Force a venue (a RouteOption id). Ignored if that venue has no quote. */
  venue?: string;
}

export interface SwapRoute {
  type: RouteType;
  /** Venues the user may switch between, when more than one can quote. */
  alternatives?: RouteOption[];
  /** id of the RouteOption this route uses (present with `alternatives`). */
  selectedVenue?: string;
  /** Human-readable path, e.g. "ckUSDC -> 3USD -> ICP" */
  pathDisplay: string;
  /** Number of on-chain hops */
  hops: number;
  /**
   * Estimated receive amount in raw units of the output token, NET of the
   * output ledger fee (FE-003). The 3pool and Rumi AMM pay out
   * `amount - ledger_fee` and enforce min_dy / min_amount_out against that
   * net amount (PR #230); ICPswap's withdraw step deducts the same fee. This
   * is what the UI displays and what the user-intent min bound derives from.
   */
  estimatedOutput: bigint;
  /**
   * Raw (gross) pool output of the final hop, before the output ledger fee.
   * Used for mid-market-rate / price-impact math and for ICPswap's
   * amountOutMinimum, which the pool checks against the GROSS in-pool output.
   */
  grossOutput: bigint;
  /** Exact swap fee in final-output raw units, when returned by the venue.
   * Display math only; grossOutput remains after swap fees and before ledger payout fees. */
  swapFeeOutput?: bigint;
  /** Combined fee display (percentage) */
  feeDisplay: string;
  /** For multi-hop routes: intermediate output (e.g. 3USD amount between hops) */
  intermediateOutput?: bigint;
  /**
   * Cached Rumi AMM pool ID. Populated when the 3USD/ICP hop resolves to
   * Rumi AMM so the Oisy batched executor can reuse it without an extra
   * canister query.
   */
  poolId?: string;
  /**
   * Winning provider quote for single-hop `amm_swap` routes. Populated for
   * Case 4 (3USD <-> ICP). Passed back to the provider during execution.
   */
  providerQuote?: ProviderQuote;
  /**
   * Winning provider quote for the 3USD/ICP leg of a two-hop route
   * (Cases 5/6: stable <-> ICP).
   */
  hopProviderQuote?: ProviderQuote;
}

// The 3USD/ICP pool ID — cached after first lookup
let _cachedPoolId: string | null = null;

async function getAmmPoolId(): Promise<string> {
  if (_cachedPoolId) return _cachedPoolId;
  const pools = await ammService.getPools();
  const threeUsdPrincipal = CANISTER_IDS.THREEPOOL;
  const icpPrincipal = CANISTER_IDS.ICP_LEDGER;
  const pool = pools.find(p => {
    const a = p.token_a.toText();
    const b = p.token_b.toText();
    return (a === threeUsdPrincipal && b === icpPrincipal) ||
           (a === icpPrincipal && b === threeUsdPrincipal);
  });
  if (!pool) throw new Error('3USD/ICP AMM pool not found');
  _cachedPoolId = pool.pool_id;
  return _cachedPoolId;
}

/** Reset cached pool ID (e.g. when pools change) */
export function clearPoolIdCache() {
  _cachedPoolId = null;
}

// ──────────────────────────────────────────────────────────────
// Route resolver
// ──────────────────────────────────────────────────────────────

function isStablecoin(token: AmmToken): boolean {
  return token.threePoolIndex >= 0;
}

function is3USD(token: AmmToken): boolean {
  return token.is3USD;
}

function isICP(token: AmmToken): boolean {
  return token.symbol === 'ICP';
}

/**
 * FE-003: convert a GROSS pool output into the NET amount the user receives.
 * Quotes from every provider are gross, but the payout transfer deducts one
 * output-ledger fee, and the 3pool / Rumi AMM enforce their min bounds
 * against that net amount (PR #230). Awaiting the live fee here (quote
 * phase) also warms the fee cache for the synchronous click-path executors.
 */
async function netOfOutputLedgerFee(grossOut: bigint, to: AmmToken): Promise<bigint> {
  const fee = await fetchLedgerFee({ ledgerId: to.ledgerId, decimals: to.decimals, symbol: to.symbol });
  return grossOut > fee ? grossOut - fee : 0n;
}

function noRouteWhileAmm1Paused(): Error {
  return new Error(
    'No route available while AMM1 routing is paused. ICPswap routing must be enabled and the icUSD/ICP pool must be available.',
  );
}

function threePoolFeeDisplay(feeBps: number, isRebalancing: boolean): string {
  return `${(feeBps / 100).toFixed(2)}%${isRebalancing ? ' (rebalancing)' : ''}`;
}

/**
 * Determine the swap route and fetch a combined quote.
 */
export async function resolveRoute(
  from: AmmToken,
  to: AmmToken,
  amountIn: bigint,
  options: RouteOptions = {},
): Promise<SwapRoute> {

  // Case 1: Stablecoin <-> Stablecoin. The 3pool and ICPswap's direct pools
  // (see _stableIcpswapRegistry) are genuinely independent venues here: both
  // are quoted concurrently via Promise.allSettled, and either one alone can
  // carry the route if the other is down, paused, or too thin for this pair
  // (the 3pool's calc_swap_output can throw InsufficientLiquidity, and the
  // pool itself can be paused, so it must not be allowed to take the
  // ICPswap fallback down with it). Running the two independent canister
  // queries in parallel also cuts quote latency versus quoting them serially.
  if (isStablecoin(from) && isStablecoin(to)) {
    const [threePoolResult, icpswapResult] = await Promise.allSettled([
      threePoolService.quoteSwap(from.threePoolIndex, to.threePoolIndex, amountIn),
      _icpswapEnabled ? _stableIcpswapRegistry.bestQuote(from, to, amountIn) : Promise.resolve(null),
    ]);

    const threePoolQuote = threePoolResult.status === 'fulfilled' ? threePoolResult.value : null;
    const icpswapQuote = icpswapResult.status === 'fulfilled' ? icpswapResult.value : null;

    if (icpswapResult.status === 'rejected') {
      // No ICPswap pool supports this direction (see the ICRC1 gate in
      // IcpswapProvider.supports), or every supporting pool is offline /
      // too thin. Not fatal on its own -- log it so the failure stays
      // visible instead of being silently lost, consistent with how
      // ProviderRegistry.quoteAll logs its own per-provider failures.
      console.warn('[swapRouter] ICPswap stable quote failed:', icpswapResult.reason);
    }

    if (!threePoolQuote && !icpswapQuote) {
      // Both venues failed. Surface the 3pool's error: it is the primary,
      // first-party venue and its message is the more actionable one (the
      // ICPswap failure was already logged above).
      throw threePoolResult.status === 'rejected'
        ? threePoolResult.reason
        : new Error(`No route found for ${from.symbol} → ${to.symbol}`);
    }

    // Compare GROSS outputs when both quotes succeeded. Both paths pull one
    // input-ledger fee via transfer_from/depositFrom on the way in and pay
    // one output-ledger fee on the way out, so gross-vs-gross is an
    // apples-to-apples comparison; netOfOutputLedgerFee is applied below to
    // whichever side wins. The 3pool wins ties: it is first-party and one
    // less external dependency, so ICPswap must strictly beat it to be
    // selected. If only one venue produced a quote, that venue carries the
    // route alone. A user-picked venue (options.venue) overrides the default
    // whenever that venue actually has a quote.
    const defaultIcpswap = !!icpswapQuote && (!threePoolQuote || icpswapQuote.amountOut > threePoolQuote.amount_out);
    const useIcpswap =
      options.venue === 'three_pool' && threePoolQuote ? false
      : options.venue && icpswapQuote && options.venue === icpswapQuote.provider ? true
      : defaultIcpswap;

    const alternatives: RouteOption[] = [];
    if (threePoolQuote) {
      alternatives.push({
        id: 'three_pool',
        label: 'Rumi 3pool',
        estimatedOutput: await netOfOutputLedgerFee(threePoolQuote.amount_out, to),
      });
    }
    if (icpswapQuote) {
      alternatives.push({
        id: icpswapQuote.provider,
        label: providerLabel(icpswapQuote.provider),
        estimatedOutput: await netOfOutputLedgerFee(icpswapQuote.amountOut, to),
      });
    }

    if (useIcpswap && icpswapQuote) {
      return {
        type: 'icpswap_stable_direct',
        pathDisplay: icpswapQuote.label,
        hops: 1,
        estimatedOutput: await netOfOutputLedgerFee(icpswapQuote.amountOut, to),
        grossOutput: icpswapQuote.amountOut,
        feeDisplay: icpswapQuote.feeDisplay,
        providerQuote: icpswapQuote,
        alternatives,
        selectedVenue: icpswapQuote.provider,
      };
    }

    return {
      type: 'three_pool_swap',
      pathDisplay: `${from.symbol} → ${to.symbol}`,
      hops: 1,
      estimatedOutput: await netOfOutputLedgerFee(threePoolQuote!.amount_out, to),
      grossOutput: threePoolQuote!.amount_out,
      ...(typeof threePoolQuote!.fee_native === 'bigint' ? { swapFeeOutput: threePoolQuote!.fee_native } : {}),
      feeDisplay: threePoolFeeDisplay(threePoolQuote!.fee_bps, threePoolQuote!.is_rebalancing),
      alternatives,
      selectedVenue: 'three_pool',
    };
  }

  // Case 2: Stablecoin -> 3USD (3pool deposit)
  if (isStablecoin(from) && is3USD(to)) {
    const amounts = [0n, 0n, 0n];
    amounts[from.threePoolIndex] = amountIn;
    const output = await threePoolService.calcAddLiquidity(amounts);
    // No net adjustment: add_liquidity mints 3USD directly to the caller's
    // balance (no ledger transfer fee) and checks min_lp against the gross mint.
    return {
      type: 'three_pool_deposit',
      pathDisplay: `${from.symbol} → 3USD`,
      hops: 1,
      estimatedOutput: output,
      grossOutput: output,
      feeDisplay: '~0%',
    };
  }

  // Case 3: 3USD -> Stablecoin (3pool redeem)
  if (is3USD(from) && isStablecoin(to)) {
    const output = await threePoolService.calcRemoveOneCoin(amountIn, to.threePoolIndex);
    return {
      type: 'three_pool_redeem',
      pathDisplay: `3USD → ${to.symbol}`,
      hops: 1,
      estimatedOutput: await netOfOutputLedgerFee(output, to),
      grossOutput: output,
      feeDisplay: '~0%',
    };
  }

  // Case 4: 3USD <-> ICP (best of Rumi AMM and ICPswap 3USD/ICP)
  if ((is3USD(from) && isICP(to)) || (isICP(from) && is3USD(to))) {
    const quote = await threeUsdIcpRegistry().bestQuote(from, to, amountIn);
    return {
      type: 'amm_swap',
      pathDisplay: quote.label,
      hops: 1,
      estimatedOutput: await netOfOutputLedgerFee(quote.amountOut, to),
      grossOutput: quote.amountOut,
      feeDisplay: quote.feeDisplay,
      providerQuote: quote,
      // Keep poolId populated when Rumi AMM wins so the Oisy helper can
      // reuse it without an extra canister query.
      poolId: quote.provider === 'rumi_amm' ? (quote.meta.poolId as string) : undefined,
    };
  }

  // Case 5a: icUSD <-> ICP. While AMM1 is paused this pair must use its
  // direct ICPswap pool or fail closed; it must never fall back through 3USD.
  // icUSD is a stablecoin, so this MUST sit before Case 5 to take precedence.
  // Direct wins on ties (one fewer fee, simpler execution).
  const isIcUsd = (t: AmmToken) => t.symbol === 'icUSD';
  if ((isIcUsd(from) && isICP(to)) || (isICP(from) && isIcUsd(to))) {
    console.log(`[swapRouter] Case 5a: icUSD<->ICP, _icpswapEnabled=${_icpswapEnabled}`);
    if (AMM1_ROUTING_PAUSED) {
      if (!_icpswapEnabled) throw noRouteWhileAmm1Paused();
      try {
        const directQuote = await _icUsdIcpRegistry.bestQuote(from, to, amountIn);
        return {
          type: 'icusd_icp_direct',
          pathDisplay: directQuote.label,
          hops: 1,
          estimatedOutput: await netOfOutputLedgerFee(directQuote.amountOut, to),
          grossOutput: directQuote.amountOut,
          feeDisplay: directQuote.feeDisplay,
          providerQuote: directQuote,
        };
      } catch {
        throw noRouteWhileAmm1Paused();
      }
    }

    // Option A: direct via ICPswap icUSD/ICP.
    let directQuote: ProviderQuote | null = null;
    if (_icpswapEnabled) {
      try {
        directQuote = await _icUsdIcpRegistry.bestQuote(from, to, amountIn);
      } catch {
        // Pool too thin / offline; continue with 2-hop only
      }
    }

    // Option B: 2-hop via 3pool + best-of(3USD/ICP)
    const threeUsdToken = AMM_TOKENS.find(t => t.is3USD)!;
    let twoHopOutput: bigint;
    let twoHopIntermediate: bigint;
    let twoHopQuote: ProviderQuote;

    if (isIcUsd(from)) {
      const amounts = [0n, 0n, 0n];
      amounts[from.threePoolIndex] = amountIn;
      twoHopIntermediate = await threePoolService.calcAddLiquidity(amounts);
      twoHopQuote = await threeUsdIcpRegistry().bestQuote(threeUsdToken, to, twoHopIntermediate);
      twoHopOutput = twoHopQuote.amountOut;
    } else {
      twoHopQuote = await threeUsdIcpRegistry().bestQuote(from, threeUsdToken, amountIn);
      twoHopIntermediate = twoHopQuote.amountOut;
      twoHopOutput = await threePoolService.calcRemoveOneCoin(twoHopIntermediate, to.threePoolIndex);
    }

    // Direct wins on ties (one fewer fee). Compare gross outputs: both
    // options end in the same output token, so the net adjustment cancels.
    if (directQuote && directQuote.amountOut >= twoHopOutput) {
      return {
        type: 'icusd_icp_direct',
        pathDisplay: directQuote.label,
        hops: 1,
        estimatedOutput: await netOfOutputLedgerFee(directQuote.amountOut, to),
        grossOutput: directQuote.amountOut,
        feeDisplay: directQuote.feeDisplay,
        providerQuote: directQuote,
      };
    }

    // Fall back to 2-hop (reuses existing stable_to_icp / icp_to_stable execution)
    return {
      type: isIcUsd(from) ? 'stable_to_icp' : 'icp_to_stable',
      pathDisplay: isIcUsd(from)
        ? `icUSD → 3USD → ICP`
        : `ICP → 3USD → icUSD`,
      hops: 2,
      estimatedOutput: await netOfOutputLedgerFee(twoHopOutput, to),
      grossOutput: twoHopOutput,
      feeDisplay: twoHopQuote.feeDisplay,
      intermediateOutput: twoHopIntermediate,
      hopProviderQuote: twoHopQuote,
      poolId: twoHopQuote.provider === 'rumi_amm' ? (twoHopQuote.meta.poolId as string) : undefined,
    };
  }

  // Case 5: Stablecoin -> ICP (two-hop: 3pool deposit + best 3USD->ICP swap)
  if (isStablecoin(from) && isICP(to)) {
    if (AMM1_ROUTING_PAUSED) {
      if (!_icpswapEnabled) throw noRouteWhileAmm1Paused();
      const icUsdToken = AMM_TOKENS.find(t => t.symbol === 'icUSD');
      if (!icUsdToken) throw new Error('icUSD token configuration is missing');

      const threePoolQuote = await threePoolService.quoteSwap(from.threePoolIndex, icUsdToken.threePoolIndex, amountIn);
      const icUsdReceived = await netOfOutputLedgerFee(threePoolQuote.amount_out, icUsdToken);
      try {
        const hopQuote = await _icUsdIcpRegistry.bestQuote(icUsdToken, to, icUsdReceived);
        return {
          type: 'stable_to_icp_via_icusd',
          pathDisplay: `${from.symbol} → icUSD → ICP`,
          hops: 2,
          estimatedOutput: await netOfOutputLedgerFee(hopQuote.amountOut, to),
          grossOutput: hopQuote.amountOut,
          feeDisplay: `3pool ${threePoolFeeDisplay(threePoolQuote.fee_bps, threePoolQuote.is_rebalancing)} + ICPswap ${hopQuote.feeDisplay}`,
          intermediateOutput: icUsdReceived,
          hopProviderQuote: hopQuote,
        };
      } catch {
        throw noRouteWhileAmm1Paused();
      }
    }

    const amounts = [0n, 0n, 0n];
    amounts[from.threePoolIndex] = amountIn;
    const threeUsdOut = await threePoolService.calcAddLiquidity(amounts);

    const threeUsdToken = AMM_TOKENS.find(t => t.is3USD)!;
    const hopQuote = await threeUsdIcpRegistry().bestQuote(threeUsdToken, to, threeUsdOut);

    return {
      type: 'stable_to_icp',
      pathDisplay: `${from.symbol} → 3USD → ICP`,
      hops: 2,
      estimatedOutput: await netOfOutputLedgerFee(hopQuote.amountOut, to),
      grossOutput: hopQuote.amountOut,
      feeDisplay: hopQuote.feeDisplay,
      intermediateOutput: threeUsdOut,
      hopProviderQuote: hopQuote,
      poolId: hopQuote.provider === 'rumi_amm' ? (hopQuote.meta.poolId as string) : undefined,
    };
  }

  // Case 6: ICP -> Stablecoin (two-hop: best ICP->3USD swap + 3pool redeem)
  if (isICP(from) && isStablecoin(to)) {
    if (AMM1_ROUTING_PAUSED) {
      if (!_icpswapEnabled) throw noRouteWhileAmm1Paused();
      const icUsdToken = AMM_TOKENS.find(t => t.symbol === 'icUSD');
      if (!icUsdToken) throw new Error('icUSD token configuration is missing');

      try {
        const hopQuote = await _icUsdIcpRegistry.bestQuote(from, icUsdToken, amountIn);
        const icUsdReceived = await netOfOutputLedgerFee(hopQuote.amountOut, icUsdToken);
        const threePoolQuote = await threePoolService.quoteSwap(icUsdToken.threePoolIndex, to.threePoolIndex, icUsdReceived);
        return {
          type: 'icp_to_stable_via_icusd',
          pathDisplay: `ICP → icUSD → ${to.symbol}`,
          hops: 2,
          estimatedOutput: await netOfOutputLedgerFee(threePoolQuote.amount_out, to),
          grossOutput: threePoolQuote.amount_out,
          feeDisplay: `ICPswap ${hopQuote.feeDisplay} + 3pool ${threePoolFeeDisplay(threePoolQuote.fee_bps, threePoolQuote.is_rebalancing)}`,
          intermediateOutput: icUsdReceived,
          hopProviderQuote: hopQuote,
        };
      } catch {
        throw noRouteWhileAmm1Paused();
      }
    }

    const threeUsdToken = AMM_TOKENS.find(t => t.is3USD)!;
    const hopQuote = await threeUsdIcpRegistry().bestQuote(from, threeUsdToken, amountIn);

    const stableOut = await threePoolService.calcRemoveOneCoin(hopQuote.amountOut, to.threePoolIndex);

    return {
      type: 'icp_to_stable',
      pathDisplay: `ICP → 3USD → ${to.symbol}`,
      hops: 2,
      estimatedOutput: await netOfOutputLedgerFee(stableOut, to),
      grossOutput: stableOut,
      feeDisplay: hopQuote.feeDisplay,
      intermediateOutput: hopQuote.amountOut,
      hopProviderQuote: hopQuote,
      poolId: hopQuote.provider === 'rumi_amm' ? (hopQuote.meta.poolId as string) : undefined,
    };
  }

  throw new Error(`No route found for ${from.symbol} → ${to.symbol}`);
}

// ──────────────────────────────────────────────────────────────
// Route execution
// ──────────────────────────────────────────────────────────────

/**
 * Execute a resolved route.
 * For two-hop routes, splits slippage budget across both hops.
 * @returns The final output amount received
 */
export async function executeRoute(
  route: SwapRoute,
  from: AmmToken,
  to: AmmToken,
  amountIn: bigint,
  slippageBps: number,
): Promise<bigint | OisyLandedSentinel> {
  // FE-003: estimatedOutput is NET of the output ledger fee, so this bound is
  // exactly what the user expects to receive. The 3pool (min_dy / min_amount)
  // and Rumi AMM (min_amount_out) enforce their bounds against the NET payout
  // (PR #230), so it is passed through unchanged on those paths. ICPswap
  // checks amountOutMinimum against the GROSS in-pool output, so its branches
  // derive the bound from the gross provider quote instead.
  const minOutput = route.estimatedOutput * BigInt(10000 - slippageBps) / 10000n;

  // Kill-switch guard: a route quoted while ICPswap routing was enabled must
  // not execute if the admin flag has since been flipped off. Re-quote instead
  // of silently sending the user down a disabled path.
  if (!_icpswapEnabled) {
    const winner = route.providerQuote?.provider ?? route.hopProviderQuote?.provider;
    if (
      (winner && isIcpswapProvider(winner)) ||
      route.type === 'icusd_icp_direct' ||
      route.type === 'icpswap_stable_direct'
    ) {
      throw new Error(
        'ICPswap routing is currently disabled. Please refresh the quote and try again.',
      );
    }
  }

  if (AMM1_ROUTING_PAUSED) {
    const winner = route.providerQuote?.provider ?? route.hopProviderQuote?.provider;
    if (winner === 'rumi_amm') {
      throw new Error('AMM1 routing is currently paused. Please refresh the quote and try again.');
    }
  }

  if (route.type === 'stable_to_icp' || route.type === 'icp_to_stable') {
    throw new Error('This multi-hop swap is temporarily held while durable recovery for both canister legs is completed. Your funds were not submitted.');
  }

  // The multi-hop variants are rejected above. Keep their legacy handlers
  // typed for the recovery implementation that will replace this hold.
  switch (route.type as RouteType) {
    case 'three_pool_swap': {
      return await threePoolService.swap(
        from.threePoolIndex, to.threePoolIndex, amountIn, minOutput
      );
    }

    case 'three_pool_deposit': {
      const amounts = [0n, 0n, 0n];
      amounts[from.threePoolIndex] = amountIn;
      return await threePoolService.addLiquidity(amounts, minOutput);
    }

    case 'three_pool_redeem': {
      return await threePoolService.removeOneCoin(amountIn, to.threePoolIndex, minOutput);
    }

    case 'amm_swap': {
      const quote = route.providerQuote;
      if (!quote) throw new Error('amm_swap route missing providerQuote');

      // Oisy + ICPswap needs the batched executor: ICPswap's deposit -> swap
      // -> withdraw flow has to land in one signer popup. Rumi AMM works with
      // Oisy through the standard provider.swap path because ammService.swap
      // already routes through the signer agent. Plain II also uses
      // provider.swap for both providers.
      if (isOisyWallet() && isIcpswapProvider(quote.provider)) {
        return await executeIcpswapDirectOisy(route, from, to, amountIn, slippageBps);
      }

      const provider = threeUsdIcpRegistry().get(quote.provider);

      // RumiAmmProvider handles approval internally via ammService.swap.
      // ICPswap needs an explicit ICRC-2 approval to the pool canister before
      // the provider's depositFrom can pull funds.
      if (isIcpswapProvider(quote.provider)) {
        const poolCanisterId = quote.meta.poolCanisterId as string | undefined;
        if (typeof poolCanisterId !== 'string') {
          throw new Error('amm_swap: ICPswap quote missing meta.poolCanisterId');
        }
        await approveIcpswapPool(from, amountIn, poolCanisterId);
      }

      // ICPswap's amountOutMinimum is a GROSS in-pool bound; Rumi AMM's
      // min_amount_out is a NET payout bound. Hand each the bound it expects.
      const providerMinOut = isIcpswapProvider(quote.provider)
        ? quote.amountOut * BigInt(10000 - slippageBps) / 10000n
        : minOutput;
      const result = await provider.swap(from, to, amountIn, providerMinOut, quote);
      return result.amountOut;
    }

    case 'stable_to_icp': {
      if (isOisyWallet()) {
        return await executeStableToIcpOisy(route, from, amountIn, slippageBps);
      }
      const hopQuote = route.hopProviderQuote;
      if (!hopQuote) throw new Error('stable_to_icp route missing hopProviderQuote');

      // Hop 1: stablecoin -> 3USD (3pool deposit)
      const amounts = [0n, 0n, 0n];
      amounts[from.threePoolIndex] = amountIn;
      const threeUsdEstimate = await threePoolService.calcAddLiquidity(amounts);
      const threeUsdMinOutput = threeUsdEstimate * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
      const hop1Result = await threePoolService.addLiquidity(amounts, threeUsdMinOutput);
      // Non-Oisy path: sentinel is unreachable (Oisy case exits above), but
      // guard the type for safety.
      if (isOisyLandedSentinel(hop1Result)) return hop1Result;
      const threeUsdReceived = hop1Result;

      // Hop 2: 3USD -> ICP via winning provider. Re-quote with actual received
      // amount so the slippage budget reflects what we really have.
      const threeUsdToken = AMM_TOKENS.find(t => t.is3USD)!;
      const provider = threeUsdIcpRegistry().get(hopQuote.provider);
      const freshQuote = await provider.quote(threeUsdToken, to, threeUsdReceived);

      // ICPswap needs an explicit ICRC-2 approval to the pool canister; Rumi
      // AMM handles its own approval via ammService.swap.
      if (isIcpswapProvider(freshQuote.provider)) {
        const poolCanisterId = freshQuote.meta.poolCanisterId as string | undefined;
        if (typeof poolCanisterId !== 'string') {
          throw new Error('stable_to_icp: ICPswap quote missing meta.poolCanisterId');
        }
        await approveIcpswapPool(threeUsdToken, threeUsdReceived, poolCanisterId);
      }

      // Rumi AMM enforces min_amount_out against the NET payout (PR #230);
      // ICPswap checks the GROSS in-pool output. Non-Oisy path, awaits are fine.
      const icpHopEstimate = isIcpswapProvider(freshQuote.provider)
        ? freshQuote.amountOut
        : await netOfOutputLedgerFee(freshQuote.amountOut, to);
      const icpMinOutput = icpHopEstimate * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
      const result = await provider.swap(threeUsdToken, to, threeUsdReceived, icpMinOutput, freshQuote);
      return result.amountOut;
    }

    case 'icp_to_stable': {
      if (isOisyWallet()) {
        return await executeIcpToStableOisy(route, to, amountIn, slippageBps);
      }
      const hopQuote = route.hopProviderQuote;
      if (!hopQuote) throw new Error('icp_to_stable route missing hopProviderQuote');

      // Hop 1: ICP -> 3USD via winning provider
      const threeUsdToken = AMM_TOKENS.find(t => t.is3USD)!;
      const provider = threeUsdIcpRegistry().get(hopQuote.provider);

      // ICPswap needs an explicit ICRC-2 approval to the pool canister; Rumi
      // AMM handles its own approval via ammService.swap.
      if (isIcpswapProvider(hopQuote.provider)) {
        const poolCanisterId = hopQuote.meta.poolCanisterId as string | undefined;
        if (typeof poolCanisterId !== 'string') {
          throw new Error('icp_to_stable: ICPswap quote missing meta.poolCanisterId');
        }
        await approveIcpswapPool(from, amountIn, poolCanisterId);
      }

      // Rumi AMM enforces its bound against the NET 3USD payout (PR #230);
      // ICPswap checks the GROSS in-pool output.
      const threeUsdHopEstimate = isIcpswapProvider(hopQuote.provider)
        ? hopQuote.amountOut
        : await netOfOutputLedgerFee(hopQuote.amountOut, threeUsdToken);
      const threeUsdMinOutput = threeUsdHopEstimate * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
      const hop1 = await provider.swap(from, threeUsdToken, amountIn, threeUsdMinOutput, hopQuote);

      // The caller holds the NET 3USD from hop 1, not the gross provider amountOut.
      // Rumi AMM's swap pays out `amount_out - ledger_fee` (transfer_to_user), so
      // the caller's 3USD balance grew by one ledger fee less than hop1.amountOut.
      // remove_one_coin burns the caller's LP directly and rejects with
      // InsufficientLiquidity when lp_burn exceeds the held balance, so hop 2 must
      // burn the NET amount. ICPswap's withdraw already nets the fee, so its
      // returned amountOut is the held amount as-is.
      const threeUsdReceived = isIcpswapProvider(hopQuote.provider)
        ? hop1.amountOut
        : await netOfOutputLedgerFee(hop1.amountOut, threeUsdToken);

      // Hop 2: 3USD -> stablecoin (3pool redeem). remove_one_coin enforces
      // min_amount against the NET stable payout, so bound from net.
      const stableEstimate = await threePoolService.calcRemoveOneCoin(threeUsdReceived, to.threePoolIndex);
      const stableNetEstimate = await netOfOutputLedgerFee(stableEstimate, to);
      const stableMinOutput = stableNetEstimate * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
      return await threePoolService.removeOneCoin(threeUsdReceived, to.threePoolIndex, stableMinOutput);
    }

    case 'stable_to_icp_via_icusd': {
      if (isOisyWallet()) {
        return await executeStableToIcpViaIcUsdOisy(route, from, amountIn, slippageBps);
      }
      const hopQuote = route.hopProviderQuote;
      const icUsdToken = AMM_TOKENS.find(t => t.symbol === 'icUSD');
      if (!hopQuote) throw new Error('stable_to_icp_via_icusd route missing hopProviderQuote');
      if (!icUsdToken) throw new Error('icUSD token configuration is missing');

      const firstQuote = await threePoolService.quoteSwap(from.threePoolIndex, icUsdToken.threePoolIndex, amountIn);
      const icUsdMinOutput = (await netOfOutputLedgerFee(firstQuote.amount_out, icUsdToken))
        * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
      const icUsdReceived = await threePoolService.swap(
        from.threePoolIndex, icUsdToken.threePoolIndex, amountIn, icUsdMinOutput,
      );

      const provider = _icUsdIcpRegistry.get(hopQuote.provider);
      const freshQuote = await provider.quote(icUsdToken, to, icUsdReceived);
      const poolCanisterId = freshQuote.meta.poolCanisterId as string | undefined;
      if (typeof poolCanisterId !== 'string') {
        throw new Error('stable_to_icp_via_icusd: ICPswap quote missing meta.poolCanisterId');
      }
      await approveIcpswapPool(icUsdToken, icUsdReceived, poolCanisterId);
      const grossMinOutput = freshQuote.amountOut * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
      const result = await provider.swap(icUsdToken, to, icUsdReceived, grossMinOutput, freshQuote);
      return result.amountOut;
    }

    case 'icp_to_stable_via_icusd': {
      if (isOisyWallet()) {
        return await executeIcpToStableViaIcUsdOisy(route, from, to, amountIn, slippageBps);
      }
      const hopQuote = route.hopProviderQuote;
      const icUsdToken = AMM_TOKENS.find(t => t.symbol === 'icUSD');
      if (!hopQuote) throw new Error('icp_to_stable_via_icusd route missing hopProviderQuote');
      if (!icUsdToken) throw new Error('icUSD token configuration is missing');

      const poolCanisterId = hopQuote.meta.poolCanisterId as string | undefined;
      if (typeof poolCanisterId !== 'string') {
        throw new Error('icp_to_stable_via_icusd: ICPswap quote missing meta.poolCanisterId');
      }
      await approveIcpswapPool(from, amountIn, poolCanisterId);
      const provider = _icUsdIcpRegistry.get(hopQuote.provider);
      const icUsdGrossMinOutput = hopQuote.amountOut * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
      const hop1 = await provider.swap(from, icUsdToken, amountIn, icUsdGrossMinOutput, hopQuote);

      const finalQuote = await threePoolService.quoteSwap(icUsdToken.threePoolIndex, to.threePoolIndex, hop1.amountOut);
      const finalMinOutput = (await netOfOutputLedgerFee(finalQuote.amount_out, to))
        * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
      return await threePoolService.swap(icUsdToken.threePoolIndex, to.threePoolIndex, hop1.amountOut, finalMinOutput);
    }

    case 'icusd_icp_direct': {
      const q = route.providerQuote;
      if (!q) throw new Error('icusd_icp_direct route missing providerQuote');

      if (isOisyWallet()) {
        return await executeIcpswapDirectOisy(route, from, to, amountIn, slippageBps);
      }

      // Non-Oisy: pre-approve input token to the ICPswap pool, then call provider.swap
      // (the provider does depositFrom -> swap -> withdraw internally).
      const poolCanisterId = q.meta.poolCanisterId as string | undefined;
      if (typeof poolCanisterId !== 'string') {
        throw new Error('icusd_icp_direct route has invalid meta.poolCanisterId');
      }

      await approveIcpswapPool(from, amountIn, poolCanisterId);

      // ICPswap checks amountOutMinimum against the GROSS in-pool output.
      const provider = _icUsdIcpRegistry.get(q.provider);
      const grossMinOut = q.amountOut * BigInt(10000 - slippageBps) / 10000n;
      const result = await provider.swap(from, to, amountIn, grossMinOut, q);
      return result.amountOut;
    }

    case 'icpswap_stable_direct': {
      const q = route.providerQuote;
      if (!q) throw new Error('icpswap_stable_direct route missing providerQuote');

      if (isOisyWallet()) {
        return await executeIcpswapDirectOisy(route, from, to, amountIn, slippageBps);
      }

      // Non-Oisy: pre-approve input token to the ICPswap pool, then call
      // provider.swap (the provider does depositFrom -> swap -> withdraw
      // internally). ICPswap checks amountOutMinimum against the GROSS
      // in-pool output.
      const poolCanisterId = q.meta.poolCanisterId as string | undefined;
      if (typeof poolCanisterId !== 'string') {
        throw new Error('icpswap_stable_direct route has invalid meta.poolCanisterId');
      }

      await approveIcpswapPool(from, amountIn, poolCanisterId);

      const provider = _stableIcpswapRegistry.get(q.provider);
      const grossMinOut = q.amountOut * BigInt(10000 - slippageBps) / 10000n;
      const result = await provider.swap(from, to, amountIn, grossMinOut, q);
      return result.amountOut;
    }

    default:
      throw new Error(`Unknown route type: ${route.type}`);
  }
}

/** True when the provider id points at any ICPswap pool. Used by non-Oisy
 *  branches to decide whether an explicit ICRC-2 approval is required before
 *  dispatching to provider.swap(). Every ICPswap provider id carries the
 *  `icpswap_` prefix (see ProviderId in types.ts) -- match on that instead of
 *  an enumerated list so a newly added ICPswap pool id is covered
 *  automatically instead of silently skipping its approval + kill-switch
 *  guard. */
function isIcpswapProvider(providerId: string): boolean {
  return providerId.startsWith('icpswap_');
}

/**
 * Approve an arbitrary ICPswap pool canister to pull `amountIn` of `from`
 * via ICRC-2 depositFrom. Mirrors the non-Oisy approval pattern in
 * threePoolService.swap (walletStore.getActor + icrc2_approve + ledger sync
 * delay) and reuses the `approvalAmount(amountIn, fromToken)` helper so the
 * fee buffer stays consistent with the rest of the codebase.
 */
async function approveIcpswapPool(
  fromToken: AmmToken,
  amountIn: bigint,
  poolCanisterId: string,
): Promise<void> {
  const approveAmt = await approvalAmount(amountIn, fromToken);
  const ledgerActor = await walletStore.getActor(
    fromToken.ledgerId, CONFIG.icusd_ledgerIDL
  ) as any;

  const approveResult = await ledgerActor.icrc2_approve({
    amount: approveAmt,
    spender: { owner: Principal.fromText(poolCanisterId), subaccount: [] },
    expires_at: [], expected_allowance: [], memo: [], fee: [],
    from_subaccount: [], created_at_time: [],
  });

  if (approveResult && 'Err' in approveResult) {
    throw new Error(`${fromToken.symbol} approval failed: ${JSON.stringify(approveResult.Err)}`);
  }

  // Small delay for ledger sync (matches threePoolService.swap non-Oisy path).
  await new Promise(r => setTimeout(r, 2000));
}

// ──────────────────────────────────────────────────────────────
// Oisy signer agent pre-warming
// ──────────────────────────────────────────────────────────────

/**
 * Pre-warm the Oisy signer agent so it's cached and ready when the
 * user clicks "Swap". Call this during the quote phase for Oisy wallets.
 * This does NOT open a popup — only execute() does.
 */
export async function preWarmOisySigner(): Promise<void> {
  const wallet = get(walletStore);
  if (!wallet.principal) return;
  if (!isOisyWallet()) return;
  await getOisySignerAgent(wallet.principal);
}

/**
 * Pre-warm the live ICRC-1 fee cache for every AMM token so the Oisy executors
 * can read fees synchronously via `tokenFeeCached` / `getCachedLedgerFee`.
 *
 * The Oisy executors must not `await` between the user's click and the first
 * Oisy consent screen or the browser blocks the popup with a
 * "Signer window should not be opened outside of click handler" error. By
 * fetching every relevant fee during the quote phase (5-min cache TTL), the
 * click-handler path stays fully synchronous.
 *
 * No-op for non-Oisy wallets; the standard ICRC-2 paths can `await` freely.
 */
export async function preWarmOisyFees(): Promise<void> {
  if (!isOisyWallet()) return;
  await Promise.all(
    AMM_TOKENS.map(t => fetchLedgerFee({
      ledgerId: t.ledgerId,
      decimals: t.decimals,
      symbol: t.symbol,
    })),
  );
}

// ──────────────────────────────────────────────────────────────
// Oisy sequential multi-hop execution (v5: no batch concept)
//
// Each hop becomes its own Oisy consent screen. The user sees one popup
// per `await` against an actor created via `createOisyActor`. We preserve
// the pre-warming + pre-computed-estimate discipline because the FIRST
// popup still has to land inside the browser's click-handler gesture
// window — any pre-popup `await` would burn that window and trip Oisy's
// "Signer window should not be opened outside of click handler" guard.
//
// CRITICAL: These functions must NOT make any async canister calls
// before the first Oisy consent screen. All estimates and pool IDs come
// pre-computed from resolveRoute() (stored on the SwapRoute object). The
// signer agent is pre-warmed during the quote phase.
// ──────────────────────────────────────────────────────────────

const THREEPOOL_ID = CANISTER_IDS.THREEPOOL;
const AMM_ID = CANISTER_IDS.RUMI_AMM;
const ICP_LEDGER_ID = CANISTER_IDS.ICP_LEDGER;

/**
 * Stablecoin → ICP (Oisy sequential, v5):
 * 1. Approve stablecoin → 3pool
 * 2. Approve 3USD → AMM (pre-approve estimated amount)
 * 3. 3pool.add_liquidity
 * 4. AMM.swap (using estimated 3USD amount)
 *
 * Each step is its own Oisy consent screen. All estimates come from
 * route.intermediateOutput / route.estimatedOutput which were computed
 * during resolveRoute(). No canister queries here before the first popup.
 */
async function executeStableToIcpOisy(
  route: SwapRoute,
  from: AmmToken,
  amountIn: bigint,
  slippageBps: number,
): Promise<bigint> {
  const wallet = get(walletStore);
  if (!wallet.principal) throw new Error('Wallet not connected');

  const hopQuote = route.hopProviderQuote;
  if (!hopQuote) throw new Error('stable_to_icp Oisy route missing hopProviderQuote');

  if (hopQuote.provider === 'icpswap_3usd_icp') {
    return await executeStableToIcpOisyIcpswap(route, from, amountIn, slippageBps, hopQuote);
  }

  // All values pre-computed during resolveRoute (no canister calls).
  // min_lp is checked against the gross LP mint; the AMM's min_amount_out is
  // checked against the NET ICP payout, which estimatedOutput already is (FE-003).
  const poolId = route.poolId!;
  const threeUsdEstimate = route.intermediateOutput!;
  const threeUsdMinOutput = threeUsdEstimate * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
  const icpMinOutput = route.estimatedOutput * BigInt(10000 - slippageBps) / 10000n;
  const fromPoolToken = POOL_TOKENS[from.threePoolIndex];

  const amounts: [bigint, bigint, bigint] = [0n, 0n, 0n];
  amounts[from.threePoolIndex] = amountIn;

  // Read live ICRC-1 fee from cache. preWarmOisyFees() warmed it during quote.
  const fromFee = tokenFeeCached(from);

  // Signer agent was pre-warmed during quote phase — cached, no popup
  console.log('[Oisy] Sequential stable→ICP route (3pool + AMM) via @icp-sdk/signer v5');
  const signerAgent = await getOisySignerAgent(wallet.principal);

  const stableLedger = createOisyActor(fromPoolToken.ledgerId, CONFIG.icusd_ledgerIDL, signerAgent);
  const threeUsdLedger = createOisyActor(THREEPOOL_ID, canisterIDLs.three_pool, signerAgent);
  const ammActor = createOisyActor(AMM_ID, canisterIDLs.rumi_amm, signerAgent);

  // Step 1: Approve stablecoin → 3pool (first consent screen, Tier 1 native)
  const r1 = await stableLedger.icrc2_approve({
    amount: amountIn + fromFee * 2n,
    spender: { owner: Principal.fromText(THREEPOOL_ID), subaccount: [] },
    expires_at: [], expected_allowance: [], memo: [], fee: [],
    from_subaccount: [], created_at_time: [],
  });
  if (r1 && 'Err' in r1) throw new Error(`Stablecoin approval failed: ${JSON.stringify(r1.Err)}`);

  // Step 2: Approve 3USD → AMM (generous: estimate + 1% buffer)
  const threeUsdApprovalAmt = threeUsdEstimate * 101n / 100n;
  const r2 = await threeUsdLedger.icrc2_approve({
    amount: threeUsdApprovalAmt,
    spender: { owner: Principal.fromText(AMM_ID), subaccount: [] },
    expires_at: [], expected_allowance: [], memo: [], fee: [],
    from_subaccount: [], created_at_time: [],
  });
  if (r2 && 'Err' in r2) throw new Error(`3USD approval failed: ${JSON.stringify(r2.Err)}`);

  // Step 3: 3pool deposit (mints 3USD into caller's account)
  const r3 = await threeUsdLedger.add_liquidity(amounts, threeUsdMinOutput);
  if ('Err' in r3) throw new Error(`3pool deposit failed: ${JSON.stringify(r3.Err)}`);

  // Step 4: AMM swap (use estimated 3USD amount — slippage protection via minOutput)
  const r4 = await ammService.swap(poolId, Principal.fromText(THREEPOOL_ID), threeUsdEstimate, icpMinOutput, AMM_TOKENS.find(t => t.is3USD)!);
  return r4.amount_out;
}

/**
 * ICP → Stablecoin (Oisy sequential, v5):
 * 1. Approve ICP → AMM
 * 2. AMM.swap ICP → 3USD
 * 3. 3pool.remove_one_coin (burns 3USD LP, no approval needed)
 *
 * Each step is its own Oisy consent screen. All estimates come from
 * route.intermediateOutput / route.estimatedOutput. No canister queries
 * before the first popup.
 */
async function executeIcpToStableOisy(
  route: SwapRoute,
  to: AmmToken,
  amountIn: bigint,
  slippageBps: number,
): Promise<bigint> {
  const wallet = get(walletStore);
  if (!wallet.principal) throw new Error('Wallet not connected');

  const hopQuote = route.hopProviderQuote;
  if (!hopQuote) throw new Error('icp_to_stable Oisy route missing hopProviderQuote');

  if (hopQuote.provider === 'icpswap_3usd_icp') {
    return await executeIcpToStableOisyIcpswap(route, to, amountIn, slippageBps, hopQuote);
  }

  // All values pre-computed during resolveRoute (no canister calls).
  // stableMinOutput targets remove_one_coin's NET min_amount check, which
  // estimatedOutput already is (FE-003). The AMM's min for the 3USD hop is
  // also a NET bound, so subtract the 3USD ledger fee from the gross estimate
  // (sync cache read, warmed by preWarmOisyFees during the quote phase).
  const poolId = route.poolId!;
  const threeUsdEstimate = route.intermediateOutput!;
  const icpToken = AMM_TOKENS.find(t => t.symbol === 'ICP')!;
  const threeUsdFee = getCachedLedgerFee({ ledgerId: THREEPOOL_ID, decimals: 8, symbol: '3USD' });
  const threeUsdNetEstimate = threeUsdEstimate > threeUsdFee ? threeUsdEstimate - threeUsdFee : 0n;
  const threeUsdMinOutput = threeUsdNetEstimate * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
  const stableMinOutput = route.estimatedOutput * BigInt(10000 - slippageBps) / 10000n;

  // Read live ICRC-1 fee from cache. preWarmOisyFees() warmed it during quote.
  const icpFee = tokenFeeCached(icpToken);

  // Signer agent was pre-warmed during quote phase — cached, no popup
  console.log('[Oisy] Sequential ICP→stable route (AMM + 3pool) via @icp-sdk/signer v5');
  const signerAgent = await getOisySignerAgent(wallet.principal);

  const icpLedger = createOisyActor(ICP_LEDGER_ID, CONFIG.icusd_ledgerIDL, signerAgent);
  const ammActor = createOisyActor(AMM_ID, canisterIDLs.rumi_amm, signerAgent);
  const poolActor = createOisyActor(THREEPOOL_ID, canisterIDLs.three_pool, signerAgent);

  // Step 1: Approve ICP → AMM (first consent screen, Tier 1 native)
  const r1 = await icpLedger.icrc2_approve({
    amount: amountIn + icpFee * 2n,
    spender: { owner: Principal.fromText(AMM_ID), subaccount: [] },
    expires_at: [], expected_allowance: [], memo: [], fee: [],
    from_subaccount: [], created_at_time: [],
  });
  if (r1 && 'Err' in r1) throw new Error(`ICP approval failed: ${JSON.stringify(r1.Err)}`);

  // Step 2: AMM swap ICP → 3USD
  const r2 = await ammService.swap(poolId, Principal.fromText(ICP_LEDGER_ID), amountIn, threeUsdMinOutput, icpToken);

  // Step 3: 3pool redeem 3USD → stablecoin (no approval: burns caller's LP tokens).
  // Burn the NET 3USD the AMM actually paid out (gross - ledger_fee). Burning the
  // gross threeUsdEstimate would exceed the caller's balance and trip
  // remove_one_coin's InsufficientLiquidity check (or silently eat prior 3USD dust).
  const r3 = await poolActor.remove_one_coin(threeUsdNetEstimate, to.threePoolIndex, stableMinOutput);
  if ('Err' in r3) throw new Error(`3pool redeem failed: ${JSON.stringify(r3.Err)}`);
  return r3.Ok;
}

/**
 * Stablecoin → ICP via ICPswap (Oisy sequential, v5):
 * 1. Approve stablecoin → 3pool (for add_liquidity)
 * 2. 3pool.add_liquidity (burns stablecoin, mints 3USD)
 * 3. Approve 3USD → ICPswap pool (for depositFrom)
 * 4. ICPswap.depositFrom 3USD
 * 5. ICPswap.swap 3USD → ICP
 * 6. ICPswap.withdraw ICP to caller
 *
 * Each step is its own Oisy consent screen.
 *
 * Known limitation: ICPswap withdraw amount is pre-committed to `icpMinOutput`
 * to keep behavior identical to the v4 fake-batched path. Any positive
 * slippage (pool pays more than minimum) stays on the pool's internal
 * subaccount and can be recovered manually via recoverIcpswapBalance.
 */
async function executeStableToIcpOisyIcpswap(
  route: SwapRoute,
  from: AmmToken,
  amountIn: bigint,
  slippageBps: number,
  hopQuote: ProviderQuote,
): Promise<bigint> {
  const wallet = get(walletStore);
  if (!wallet.principal) throw new Error('Wallet not connected');

  const icpswapPoolId = hopQuote.meta.poolCanisterId as string | undefined;
  const zeroForOne = hopQuote.meta.zeroForOne;
  if (typeof icpswapPoolId !== 'string') {
    throw new Error('ICPswap hopQuote missing meta.poolCanisterId');
  }
  if (typeof zeroForOne !== 'boolean') {
    throw new Error('ICPswap hopQuote has invalid meta.zeroForOne (expected boolean)');
  }

  const threeUsdEstimate = route.intermediateOutput!;
  const threeUsdMinOutput = threeUsdEstimate * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
  // ICPswap checks amountOutMinimum against the GROSS in-pool output (and the
  // pre-committed withdraw below reuses the same figure), so bound from gross.
  const icpMinOutput = route.grossOutput * BigInt(10000 - slippageBps) / 10000n;
  const fromPoolToken = POOL_TOKENS[from.threePoolIndex];

  const amounts: [bigint, bigint, bigint] = [0n, 0n, 0n];
  amounts[from.threePoolIndex] = amountIn;

  // Read live ICRC-1 fees from cache. preWarmOisyFees() warmed them during quote.
  const fromFee = tokenFeeCached(from);
  const threeUsdFee = getCachedLedgerFee({ ledgerId: CANISTER_IDS.THREEPOOL, decimals: 8, symbol: '3USD' });
  const icpFee = getCachedLedgerFee({ ledgerId: CANISTER_IDS.ICP_LEDGER, decimals: 8, symbol: 'ICP' });

  console.log('[Oisy] Sequential stable→ICP via ICPswap (6 hops) via @icp-sdk/signer v5');
  const signerAgent = await getOisySignerAgent(wallet.principal);

  const stableLedger = createOisyActor(fromPoolToken.ledgerId, CONFIG.icusd_ledgerIDL, signerAgent);
  const threeUsdLedger = createOisyActor(THREEPOOL_ID, canisterIDLs.three_pool, signerAgent);
  const icpswapPool = createOisyActor(icpswapPoolId, canisterIDLs.icpswap_pool, signerAgent);

  // Step 1: approve stablecoin → 3pool (first consent screen, Tier 1 native)
  const r1 = await stableLedger.icrc2_approve({
    amount: amountIn + fromFee * 2n,
    spender: { owner: Principal.fromText(THREEPOOL_ID), subaccount: [] },
    expires_at: [], expected_allowance: [], memo: [], fee: [],
    from_subaccount: [], created_at_time: [],
  });
  if (r1 && 'Err' in r1) throw new Error(`Stablecoin approval failed: ${JSON.stringify(r1.Err)}`);

  // Step 2: 3pool deposit (burns stablecoin, mints 3USD)
  const r2 = await threeUsdLedger.add_liquidity(amounts, threeUsdMinOutput);
  if ('Err' in r2) throw new Error(`3pool deposit failed: ${JSON.stringify(r2.Err)}`);

  // Step 3: approve 3USD → ICPswap pool (depositFrom is ICRC-2 pull)
  const threeUsdApprovalAmt = threeUsdEstimate * 101n / 100n;
  const r3 = await threeUsdLedger.icrc2_approve({
    amount: threeUsdApprovalAmt,
    spender: { owner: Principal.fromText(icpswapPoolId), subaccount: [] },
    expires_at: [], expected_allowance: [], memo: [], fee: [],
    from_subaccount: [], created_at_time: [],
  });
  if (r3 && 'Err' in r3) throw new Error(`3USD approval failed: ${JSON.stringify(r3.Err)}`);

  // Step 4: ICPswap depositFrom (pulls 3USD via ICRC-2)
  const r4 = await icpswapPool.depositFrom({
    token: CANISTER_IDS.THREEPOOL,
    amount: threeUsdEstimate,
    fee: threeUsdFee,
  });
  if ('err' in r4) throw new Error(`ICPswap depositFrom failed: ${JSON.stringify(r4.err)}`);

  // Step 5: ICPswap swap (uses pre-committed 3USD amount; slippage via amountOutMinimum)
  const r5 = await icpswapPool.swap({
    amountIn: threeUsdEstimate.toString(),
    zeroForOne,
    amountOutMinimum: icpMinOutput.toString(),
  });
  if ('err' in r5) throw new Error(`ICPswap swap failed: ${JSON.stringify(r5.err)}`);

  // Step 6: ICPswap withdraw to caller's ICP ledger account.
  // Pre-committed amount (matches the v4 fake-batch behavior; recoverIcpswapBalance
  // is used to claim any positive slippage stranded on the pool's subaccount).
  const r6 = await icpswapPool.withdraw({
    token: CANISTER_IDS.ICP_LEDGER,
    amount: icpMinOutput,
    fee: icpFee,
  });
  if ('err' in r6) throw new Error(`ICPswap withdraw failed: ${JSON.stringify(r6.err)}`);
  return (r6 as { ok: bigint }).ok;
}

/**
 * ICP → Stablecoin via ICPswap (Oisy sequential, v5):
 * 1. Approve ICP → ICPswap pool (for depositFrom)
 * 2. ICPswap.depositFrom ICP
 * 3. ICPswap.swap ICP → 3USD
 * 4. ICPswap.withdraw 3USD to caller
 * 5. 3pool.remove_one_coin (burns caller's LP, no allowance needed)
 *
 * Each step is its own Oisy consent screen.
 *
 * Same withdraw-amount limitation as the stable→ICP case: we pass
 * threeUsdMinFromSwap as the withdraw amount (matches v4 fake-batch
 * behavior). Positive slippage stays on the pool's internal subaccount
 * for manual recovery via recoverIcpswapBalance.
 */
async function executeIcpToStableOisyIcpswap(
  route: SwapRoute,
  to: AmmToken,
  amountIn: bigint,
  slippageBps: number,
  hopQuote: ProviderQuote,
): Promise<bigint> {
  const wallet = get(walletStore);
  if (!wallet.principal) throw new Error('Wallet not connected');

  const icpswapPoolId = hopQuote.meta.poolCanisterId as string | undefined;
  const zeroForOne = hopQuote.meta.zeroForOne;
  if (typeof icpswapPoolId !== 'string') {
    throw new Error('ICPswap hopQuote missing meta.poolCanisterId');
  }
  if (typeof zeroForOne !== 'boolean') {
    throw new Error('ICPswap hopQuote has invalid meta.zeroForOne (expected boolean)');
  }

  const icpToken = AMM_TOKENS.find(t => t.symbol === 'ICP')!;
  const threeUsdEstimate = route.intermediateOutput!;
  const threeUsdMinFromSwap = threeUsdEstimate * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
  // remove_one_coin enforces min_amount against the NET stable payout, which
  // estimatedOutput already is (FE-003).
  const stableMinOutput = route.estimatedOutput * BigInt(10000 - slippageBps) / 10000n;

  // Read live ICRC-1 fees from cache. preWarmOisyFees() warmed them during quote.
  const icpFee = tokenFeeCached(icpToken);
  const threeUsdFee = getCachedLedgerFee({ ledgerId: CANISTER_IDS.THREEPOOL, decimals: 8, symbol: '3USD' });

  console.log('[Oisy] Sequential ICP→stable via ICPswap (5 hops) via @icp-sdk/signer v5');
  const signerAgent = await getOisySignerAgent(wallet.principal);

  const icpLedger = createOisyActor(ICP_LEDGER_ID, CONFIG.icusd_ledgerIDL, signerAgent);
  const icpswapPool = createOisyActor(icpswapPoolId, canisterIDLs.icpswap_pool, signerAgent);
  const poolActor = createOisyActor(THREEPOOL_ID, canisterIDLs.three_pool, signerAgent);

  // Step 1: approve ICP → ICPswap pool (first consent screen, Tier 1 native)
  const r1 = await icpLedger.icrc2_approve({
    amount: amountIn + icpFee * 2n,
    spender: { owner: Principal.fromText(icpswapPoolId), subaccount: [] },
    expires_at: [], expected_allowance: [], memo: [], fee: [],
    from_subaccount: [], created_at_time: [],
  });
  if (r1 && 'Err' in r1) throw new Error(`ICP approval failed: ${JSON.stringify(r1.Err)}`);

  // Step 2: ICPswap depositFrom (pulls ICP)
  const r2 = await icpswapPool.depositFrom({
    token: ICP_LEDGER_ID,
    amount: amountIn,
    fee: icpFee,
  });
  if ('err' in r2) throw new Error(`ICPswap depositFrom failed: ${JSON.stringify(r2.err)}`);

  // Step 3: ICPswap swap ICP → 3USD
  const r3 = await icpswapPool.swap({
    amountIn: amountIn.toString(),
    zeroForOne,
    amountOutMinimum: threeUsdMinFromSwap.toString(),
  });
  if ('err' in r3) throw new Error(`ICPswap swap failed: ${JSON.stringify(r3.err)}`);

  // Step 4: ICPswap withdraw 3USD to caller
  const r4 = await icpswapPool.withdraw({
    token: CANISTER_IDS.THREEPOOL,
    amount: threeUsdMinFromSwap,
    fee: threeUsdFee,
  });
  if ('err' in r4) throw new Error(`ICPswap withdraw failed: ${JSON.stringify(r4.err)}`);

  // Step 5: 3pool remove_one_coin (3USD → target stablecoin)
  // remove_one_coin burns the caller's LP directly (no ICRC-2 allowance required).
  // We pass threeUsdMinFromSwap (conservative) to match the withdraw amount.
  const r5 = await poolActor.remove_one_coin(threeUsdMinFromSwap, to.threePoolIndex, stableMinOutput);
  if ('Err' in r5) throw new Error(`3pool redeem failed: ${JSON.stringify(r5.Err)}`);
  return r5.Ok;
}

/**
 * Stablecoin → ICP through the paused-AMM-safe bridge:
 * stablecoin → icUSD in the 3pool, then icUSD → ICP on ICPswap.
 *
 * This is intentionally an explicit Oisy sequence instead of chaining the
 * two service helpers: both steps need the same signer and the icUSD amount
 * returned by the first swap must be the input to the ICPswap deposit.
 */
async function executeStableToIcpViaIcUsdOisy(
  route: SwapRoute,
  from: AmmToken,
  amountIn: bigint,
  slippageBps: number,
): Promise<bigint> {
  const wallet = get(walletStore);
  if (!wallet.principal) throw new Error('Wallet not connected');

  const hopQuote = route.hopProviderQuote;
  const icUsdToken = AMM_TOKENS.find(t => t.symbol === 'icUSD');
  if (!hopQuote) throw new Error('stable_to_icp_via_icusd Oisy route missing hopProviderQuote');
  if (!icUsdToken) throw new Error('icUSD token configuration is missing');

  const icpswapPoolId = hopQuote.meta.poolCanisterId as string | undefined;
  const zeroForOne = hopQuote.meta.zeroForOne;
  if (typeof icpswapPoolId !== 'string' || typeof zeroForOne !== 'boolean') {
    throw new Error('stable_to_icp_via_icusd Oisy route has invalid ICPswap metadata');
  }

  const icUsdEstimate = route.intermediateOutput;
  if (icUsdEstimate === undefined) {
    throw new Error('stable_to_icp_via_icusd Oisy route missing intermediateOutput');
  }
  const icUsdMinOutput = icUsdEstimate * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
  const icpGrossMinOutput = route.grossOutput * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
  const fromFee = tokenFeeCached(from);
  const icUsdFee = tokenFeeCached(icUsdToken);
  const icpToken = AMM_TOKENS.find(t => t.symbol === 'ICP')!;
  const icpFee = tokenFeeCached(icpToken);

  console.log('[Oisy] Sequential stable→icUSD→ICP route (3pool + ICPswap)');
  const signerAgent = await getOisySignerAgent(wallet.principal);
  const fromLedger = createOisyActor(from.ledgerId, CONFIG.icusd_ledgerIDL, signerAgent);
  const icUsdLedger = createOisyActor(icUsdToken.ledgerId, CONFIG.icusd_ledgerIDL, signerAgent);
  const threePoolActor = createOisyActor(THREEPOOL_ID, canisterIDLs.three_pool, signerAgent);
  const icpswapPool = createOisyActor(icpswapPoolId, canisterIDLs.icpswap_pool, signerAgent);

  const r1 = await fromLedger.icrc2_approve({
    amount: amountIn + fromFee * 2n,
    spender: { owner: Principal.fromText(THREEPOOL_ID), subaccount: [] },
    expires_at: [], expected_allowance: [], memo: [], fee: [],
    from_subaccount: [], created_at_time: [],
  });
  if (r1 && 'Err' in r1) throw new Error(`${from.symbol} approval failed: ${JSON.stringify(r1.Err)}`);

  const r2 = await threePoolActor.swap(from.threePoolIndex, icUsdToken.threePoolIndex, amountIn, icUsdMinOutput);
  if ('Err' in r2) throw new Error(`3pool swap failed: ${JSON.stringify(r2.Err)}`);
  const icUsdReceived = r2.Ok;

  const r3 = await icUsdLedger.icrc2_approve({
    amount: icUsdReceived + icUsdFee * 2n,
    spender: { owner: Principal.fromText(icpswapPoolId), subaccount: [] },
    expires_at: [], expected_allowance: [], memo: [], fee: [],
    from_subaccount: [], created_at_time: [],
  });
  if (r3 && 'Err' in r3) throw new Error(`icUSD approval failed: ${JSON.stringify(r3.Err)}`);

  const r4 = await icpswapPool.depositFrom({ token: icUsdToken.ledgerId, amount: icUsdReceived, fee: icUsdFee });
  if ('err' in r4) throw new Error(`ICPswap depositFrom failed: ${JSON.stringify(r4.err)}`);

  const r5 = await icpswapPool.swap({
    amountIn: icUsdReceived.toString(),
    zeroForOne,
    amountOutMinimum: icpGrossMinOutput.toString(),
  });
  if ('err' in r5) throw new Error(`ICPswap swap failed: ${JSON.stringify(r5.err)}`);

  const r6 = await icpswapPool.withdraw({ token: ICP_LEDGER_ID, amount: icpGrossMinOutput, fee: icpFee });
  if ('err' in r6) throw new Error(`ICPswap withdraw failed: ${JSON.stringify(r6.err)}`);
  return (r6 as { ok: bigint }).ok;
}

/**
 * ICP → Stablecoin through the paused-AMM-safe bridge:
 * ICP → icUSD on ICPswap, then icUSD → the target stablecoin in the 3pool.
 */
async function executeIcpToStableViaIcUsdOisy(
  route: SwapRoute,
  from: AmmToken,
  to: AmmToken,
  amountIn: bigint,
  slippageBps: number,
): Promise<bigint> {
  const wallet = get(walletStore);
  if (!wallet.principal) throw new Error('Wallet not connected');

  const hopQuote = route.hopProviderQuote;
  const icUsdToken = AMM_TOKENS.find(t => t.symbol === 'icUSD');
  if (!hopQuote) throw new Error('icp_to_stable_via_icusd Oisy route missing hopProviderQuote');
  if (!icUsdToken) throw new Error('icUSD token configuration is missing');

  const icpswapPoolId = hopQuote.meta.poolCanisterId as string | undefined;
  const zeroForOne = hopQuote.meta.zeroForOne;
  if (typeof icpswapPoolId !== 'string' || typeof zeroForOne !== 'boolean') {
    throw new Error('icp_to_stable_via_icusd Oisy route has invalid ICPswap metadata');
  }

  const icUsdGrossMinOutput = hopQuote.amountOut * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
  const stableMinOutput = route.estimatedOutput * BigInt(10000 - Math.ceil(slippageBps / 2)) / 10000n;
  const fromFee = tokenFeeCached(from);
  const icUsdFee = tokenFeeCached(icUsdToken);

  console.log('[Oisy] Sequential ICP→icUSD→stable route (ICPswap + 3pool)');
  const signerAgent = await getOisySignerAgent(wallet.principal);
  const fromLedger = createOisyActor(from.ledgerId, CONFIG.icusd_ledgerIDL, signerAgent);
  const icUsdLedger = createOisyActor(icUsdToken.ledgerId, CONFIG.icusd_ledgerIDL, signerAgent);
  const icpswapPool = createOisyActor(icpswapPoolId, canisterIDLs.icpswap_pool, signerAgent);
  const threePoolActor = createOisyActor(THREEPOOL_ID, canisterIDLs.three_pool, signerAgent);

  const r1 = await fromLedger.icrc2_approve({
    amount: amountIn + fromFee * 2n,
    spender: { owner: Principal.fromText(icpswapPoolId), subaccount: [] },
    expires_at: [], expected_allowance: [], memo: [], fee: [],
    from_subaccount: [], created_at_time: [],
  });
  if (r1 && 'Err' in r1) throw new Error(`${from.symbol} approval failed: ${JSON.stringify(r1.Err)}`);

  const r2 = await icpswapPool.depositFrom({ token: from.ledgerId, amount: amountIn, fee: fromFee });
  if ('err' in r2) throw new Error(`ICPswap depositFrom failed: ${JSON.stringify(r2.err)}`);

  const r3 = await icpswapPool.swap({
    amountIn: amountIn.toString(),
    zeroForOne,
    amountOutMinimum: icUsdGrossMinOutput.toString(),
  });
  if ('err' in r3) throw new Error(`ICPswap swap failed: ${JSON.stringify(r3.err)}`);

  const r4 = await icpswapPool.withdraw({ token: icUsdToken.ledgerId, amount: icUsdGrossMinOutput, fee: icUsdFee });
  if ('err' in r4) throw new Error(`ICPswap withdraw failed: ${JSON.stringify(r4.err)}`);
  const icUsdReceived = (r4 as { ok: bigint }).ok;

  const r5 = await icUsdLedger.icrc2_approve({
    amount: icUsdReceived + icUsdFee * 2n,
    spender: { owner: Principal.fromText(THREEPOOL_ID), subaccount: [] },
    expires_at: [], expected_allowance: [], memo: [], fee: [],
    from_subaccount: [], created_at_time: [],
  });
  if (r5 && 'Err' in r5) throw new Error(`icUSD approval failed: ${JSON.stringify(r5.Err)}`);

  const r6 = await threePoolActor.swap(icUsdToken.threePoolIndex, to.threePoolIndex, icUsdReceived, stableMinOutput);
  if ('Err' in r6) throw new Error(`3pool swap failed: ${JSON.stringify(r6.Err)}`);
  return r6.Ok;
}

/**
 * Direct ICPswap pool swap (Oisy sequential, v5). Used by both
 * `icusd_icp_direct` (icUSD <-> ICP) and `amm_swap` (3USD <-> ICP) when
 * ICPswap wins the quote.
 *
 * 1. Approve input token -> ICPswap pool
 * 2. ICPswap.depositFrom (pulls input via ICRC-2)
 * 3. ICPswap.swap
 * 4. ICPswap.withdraw (output to caller)
 *
 * Each step is its own Oisy consent screen. Same withdraw-amount
 * limitation as the other ICPswap Oisy helpers: withdraw amount is
 * pre-committed to minOut; positive slippage stays on the pool's
 * internal subaccount until recovered via recoverIcpswapBalance.
 */
async function executeIcpswapDirectOisy(
  route: SwapRoute,
  from: AmmToken,
  to: AmmToken,
  amountIn: bigint,
  slippageBps: number,
): Promise<bigint> {
  const wallet = get(walletStore);
  if (!wallet.principal) throw new Error('Wallet not connected');

  const q = route.providerQuote;
  if (!q) throw new Error('ICPswap direct Oisy route missing providerQuote');

  const icpswapPoolId = q.meta.poolCanisterId as string | undefined;
  const zeroForOne = q.meta.zeroForOne;
  if (typeof icpswapPoolId !== 'string') {
    throw new Error('ICPswap direct route missing meta.poolCanisterId');
  }
  if (typeof zeroForOne !== 'boolean') {
    throw new Error('ICPswap direct route has invalid meta.zeroForOne (expected boolean)');
  }

  // ICPswap checks amountOutMinimum against the GROSS in-pool output, so
  // bound from gross. The withdraw below uses the actual swap output
  // (r3.ok), not this floor -- see step 4.
  const minOut = route.grossOutput * BigInt(10000 - slippageBps) / 10000n;

  // Read live ICRC-1 fees from cache. preWarmOisyFees() warmed them during quote.
  const fromFee = tokenFeeCached(from);
  const toFee = tokenFeeCached(to);

  console.log('[Oisy] Sequential ICPswap direct swap (4 hops) via @icp-sdk/signer v5');
  const signerAgent = await getOisySignerAgent(wallet.principal);

  const fromLedger = createOisyActor(from.ledgerId, CONFIG.icusd_ledgerIDL, signerAgent);
  const icpswapPool = createOisyActor(icpswapPoolId, canisterIDLs.icpswap_pool, signerAgent);

  // Step 1: approve input -> ICPswap pool (first consent screen, Tier 1 native)
  const r1 = await fromLedger.icrc2_approve({
    amount: amountIn + fromFee * 2n,
    spender: { owner: Principal.fromText(icpswapPoolId), subaccount: [] },
    expires_at: [], expected_allowance: [], memo: [], fee: [],
    from_subaccount: [], created_at_time: [],
  });
  if (r1 && 'Err' in r1) throw new Error(`${from.symbol} approval failed: ${JSON.stringify(r1.Err)}`);

  // Step 2: ICPswap depositFrom
  const r2 = await icpswapPool.depositFrom({
    token: from.ledgerId,
    amount: amountIn,
    fee: fromFee,
  });
  if ('err' in r2) throw new Error(`ICPswap depositFrom failed: ${JSON.stringify(r2.err)}`);

  // Step 3: ICPswap swap
  const r3 = await icpswapPool.swap({
    amountIn: amountIn.toString(),
    zeroForOne,
    amountOutMinimum: minOut.toString(),
  });
  if ('err' in r3) throw new Error(`ICPswap swap failed: ${JSON.stringify(r3.err)}`);

  // Step 4: ICPswap withdraw. Withdraw the actual swap output (r3.ok), NOT
  // the slippage floor minOut -- withdrawing minOut would strand any
  // positive slippage (the amount the pool paid above the floor) as an
  // unused balance on the pool's internal subaccount instead of returning
  // it to the caller.
  const r4 = await icpswapPool.withdraw({
    token: to.ledgerId,
    amount: r3.ok,
    fee: toFee,
  });
  if ('err' in r4) throw new Error(`ICPswap withdraw failed: ${JSON.stringify(r4.err)}`);
  return (r4 as { ok: bigint }).ok;
}

// ──────────────────────────────────────────────────────────────
// ICPswap unused-deposit recovery
//
// When the Oisy _arr bug interrupts a batched swap midway,
// tokens can be left as "unused deposits" on the ICPswap pool.
// These helpers detect and recover them.
// ──────────────────────────────────────────────────────────────

/** One pool's stuck balances, enriched with human-readable info. */
export interface IcpswapUnusedBalance {
  poolId: string;
  poolLabel: string;
  token0: { canisterId: string; symbol: string; amount: bigint; decimals: number };
  token1: { canisterId: string; symbol: string; amount: bigint; decimals: number };
}

/**
 * Minimum raw-unit balance to bother showing or recovering (ignore dust
 * below 0.001 tokens). This used to be a flat e8s constant, which was
 * correct while every ICPswap pool held only 8-decimal tokens (100_000n raw
 * units == 0.001 tokens at 8 decimals), but the ckUSDT/ckUSDC stable pools
 * use 6 decimals, where the same flat constant means 0.1 tokens, 100x too
 * coarse. That gap hides genuinely recoverable stranded balances from the
 * self-service recovery UI. Compute the raw-unit equivalent of 0.001 tokens
 * for the token's own decimals instead of hardcoding it.
 */
export function dustThreshold(decimals: number): bigint {
  // 0.001 tokens == 10^(decimals - 3) raw units. Guard against a
  // nonsensical decimals value (negative, fractional, or too small to
  // express 0.001 tokens as a whole raw unit) by clamping the exponent at 0
  // instead of computing 10n ** a negative BigInt, which throws.
  const exponent = Number.isInteger(decimals) ? Math.max(decimals - 3, 0) : 0;
  return 10n ** BigInt(exponent);
}

const ICPSWAP_POOLS = [
  {
    poolId: CANISTER_IDS.ICPSWAP_ICUSD_ICP_POOL,
    label: 'ICPswap icUSD/ICP',
    token0: { canisterId: CANISTER_IDS.ICP_LEDGER, symbol: 'ICP', decimals: 8 },
    token1: { canisterId: CONFIG.currentIcusdLedgerId, symbol: 'icUSD', decimals: 8 },
  },
  {
    poolId: CANISTER_IDS.ICPSWAP_3USD_ICP_POOL,
    label: 'ICPswap 3USD/ICP',
    token0: { canisterId: CANISTER_IDS.THREEPOOL, symbol: '3USD', decimals: 8 },
    token1: { canisterId: CANISTER_IDS.ICP_LEDGER, symbol: 'ICP', decimals: 8 },
  },
  {
    poolId: CANISTER_IDS.ICPSWAP_CKUSDT_ICUSD_POOL,
    label: 'ICPswap ckUSDT/icUSD',
    token0: { canisterId: CANISTER_IDS.CKUSDT_LEDGER, symbol: 'ckUSDT', decimals: 6 },
    token1: { canisterId: CONFIG.currentIcusdLedgerId, symbol: 'icUSD', decimals: 8 },
  },
  {
    poolId: CANISTER_IDS.ICPSWAP_ICUSD_CKUSDC_POOL,
    label: 'ICPswap icUSD/ckUSDC',
    token0: { canisterId: CONFIG.currentIcusdLedgerId, symbol: 'icUSD', decimals: 8 },
    token1: { canisterId: CANISTER_IDS.CKUSDC_LEDGER, symbol: 'ckUSDC', decimals: 6 },
  },
  {
    poolId: CANISTER_IDS.ICPSWAP_CKUSDT_CKUSDC_POOL,
    label: 'ICPswap ckUSDT/ckUSDC',
    token0: { canisterId: CANISTER_IDS.CKUSDT_LEDGER, symbol: 'ckUSDT', decimals: 6 },
    token1: { canisterId: CANISTER_IDS.CKUSDC_LEDGER, symbol: 'ckUSDC', decimals: 6 },
  },
];

/**
 * Query a single ICPswap pool for a principal's unused balance.
 * Used for on-chain verification after Oisy _arr false-negative errors.
 */
async function queryPoolUnusedBalance(
  poolId: string,
  principal: Principal,
): Promise<{ balance0: bigint; balance1: bigint } | null> {
  try {
    const { HttpAgent, Actor } = await import('@dfinity/agent');
    const agent = new HttpAgent({ host: CONFIG.host });
    const actor = Actor.createActor(canisterIDLs.icpswap_pool, { agent, canisterId: poolId }) as any;
    const resp = await actor.getUserUnusedBalance(principal);
    if ('ok' in resp) return resp.ok;
    return null;
  } catch {
    return null;
  }
}

/**
 * Check all ICPswap pools we route through for unused deposits belonging
 * to the given principal. Returns only pools with non-dust balances.
 */
export async function checkIcpswapUnusedBalances(
  principal: Principal,
): Promise<IcpswapUnusedBalance[]> {
  const { HttpAgent, Actor } = await import('@dfinity/agent');
  const agent = new HttpAgent({ host: CONFIG.host });

  const results: IcpswapUnusedBalance[] = [];

  for (const pool of ICPSWAP_POOLS) {
    try {
      const actor = Actor.createActor(canisterIDLs.icpswap_pool, {
        agent,
        canisterId: pool.poolId,
      }) as any;

      const resp = await actor.getUserUnusedBalance(principal);
      if ('ok' in resp) {
        const { balance0, balance1 } = resp.ok;
        if (balance0 > dustThreshold(pool.token0.decimals) || balance1 > dustThreshold(pool.token1.decimals)) {
          results.push({
            poolId: pool.poolId,
            poolLabel: pool.label,
            token0: { ...pool.token0, amount: balance0 },
            token1: { ...pool.token1, amount: balance1 },
          });
        }
      }
    } catch (err) {
      console.warn(`checkIcpswapUnusedBalances: ${pool.label} query failed:`, err);
    }
  }

  return results;
}

/**
 * Pre-warm the Oisy signer agent and ledger fee cache for the tokens in
 * the given unused balances. Call this as soon as recovery banners render,
 * NOT on the Recover click. This ensures the click-handler path is fully
 * synchronous (signer agent cached, fees cached) so the browser doesn't
 * block the signer popup.
 */
export async function preWarmRecovery(balances: IcpswapUnusedBalance[]): Promise<void> {
  if (!isOisyWallet()) return;
  const wallet = get(walletStore);
  if (!wallet.principal) return;

  // Pre-warm signer agent (cached for subsequent calls)
  await getOisySignerAgent(wallet.principal);

  // Pre-warm ledger fees for all tokens in all pools
  const ledgerIds = new Set<string>();
  for (const b of balances) {
    if (b.token0.amount > dustThreshold(b.token0.decimals)) ledgerIds.add(b.token0.canisterId);
    if (b.token1.amount > dustThreshold(b.token1.decimals)) ledgerIds.add(b.token1.canisterId);
  }
  await Promise.all(
    [...ledgerIds].map(id =>
      fetchLedgerFee({ ledgerId: id } as any).catch(() => {}),
    ),
  );
}

/**
 * Withdraw all non-dust unused balances from an ICPswap pool back to the
 * caller's wallet. Works with both Oisy (signer agent) and II (regular actor).
 *
 * For Oisy, the signer agent and fees MUST be pre-warmed via preWarmRecovery()
 * before this is called, so the click-handler path stays synchronous.
 */
export async function recoverIcpswapBalance(
  balance: IcpswapUnusedBalance,
): Promise<{ token0Recovered: bigint; token1Recovered: bigint }> {
  const wallet = get(walletStore);
  if (!wallet.principal) throw new Error('Wallet not connected');

  let token0Recovered = 0n;
  let token1Recovered = 0n;

  if (isOisyWallet() && wallet.principal) {
    // Oisy path: signer agent + fees are pre-warmed by preWarmRecovery(),
    // so these calls resolve from cache synchronously (no real await).
    console.log('[Oisy] Sequential ICPswap recovery withdraws via @icp-sdk/signer v5');
    const signerAgent = await getOisySignerAgent(wallet.principal);

    // Synchronous fee reads from cache (pre-warmed, with hardcoded fallback)
    const fee0 = balance.token0.amount > dustThreshold(balance.token0.decimals)
      ? getCachedLedgerFee({ ledgerId: balance.token0.canisterId, decimals: balance.token0.decimals, symbol: balance.token0.symbol })
      : 0n;
    const fee1 = balance.token1.amount > dustThreshold(balance.token1.decimals)
      ? getCachedLedgerFee({ ledgerId: balance.token1.canisterId, decimals: balance.token1.decimals, symbol: balance.token1.symbol })
      : 0n;
    const poolActor = createOisyActor(balance.poolId, canisterIDLs.icpswap_pool, signerAgent);

    const willRecoverToken0 = balance.token0.amount > dustThreshold(balance.token0.decimals);
    const willRecoverToken1 = balance.token1.amount > dustThreshold(balance.token1.decimals);

    if (willRecoverToken0 || willRecoverToken1) {
      try {
        if (willRecoverToken0) {
          // First consent screen: withdraw token0
          const r0 = await poolActor.withdraw({
            token: balance.token0.canisterId,
            amount: balance.token0.amount,
            fee: fee0,
          });
          if (r0 && 'ok' in r0) token0Recovered = r0.ok;
          else if (r0 && 'err' in r0) console.error('token0 withdraw error:', r0.err);
        }
        if (willRecoverToken1) {
          // Second consent screen (if token0 also queued): withdraw token1
          const r1 = await poolActor.withdraw({
            token: balance.token1.canisterId,
            amount: balance.token1.amount,
            fee: fee1,
          });
          if (r1 && 'ok' in r1) token1Recovered = r1.ok;
          else if (r1 && 'err' in r1) console.error('token1 withdraw error:', r1.err);
        }
      } catch (executeErr: any) {
        // Oisy _arr false-negative: the on-chain call often succeeds even
        // though the signer returns an error. Detect it and verify on-chain.
        const msg = String(executeErr?.message ?? executeErr ?? '');
        if (msg.includes('_arr')) {
          console.warn('Recovery: Oisy _arr error detected, verifying on-chain...');
          // Re-query unused balances to see if the withdraw actually landed
          const after = await queryPoolUnusedBalance(balance.poolId, wallet.principal!);
          if (after) {
            // If balance dropped, the withdrawal succeeded
            if (willRecoverToken0 && after.balance0 < balance.token0.amount) {
              token0Recovered = balance.token0.amount - after.balance0;
            }
            if (willRecoverToken1 && after.balance1 < balance.token1.amount) {
              token1Recovered = balance.token1.amount - after.balance1;
            }
          }
          // If balances didn't change, the withdrawal genuinely failed
          if (token0Recovered === 0n && token1Recovered === 0n) {
            throw new Error('Withdrawal failed (Oisy _arr error, verified on-chain)');
          }
          console.log(`Recovery verified on-chain: token0=${token0Recovered}, token1=${token1Recovered}`);
        } else {
          throw executeErr;
        }
      }
    }
  } else {
    // Non-Oisy path: sequential withdrawals
    const fee0 = balance.token0.amount > dustThreshold(balance.token0.decimals)
      ? await fetchLedgerFee({ ledgerId: balance.token0.canisterId } as any).catch(() => 10_000n)
      : 0n;
    const fee1 = balance.token1.amount > dustThreshold(balance.token1.decimals)
      ? await fetchLedgerFee({ ledgerId: balance.token1.canisterId } as any).catch(() => 10_000n)
      : 0n;

    const poolActor = await walletStore.getActor(
      balance.poolId, canisterIDLs.icpswap_pool,
    ) as any;

    if (balance.token0.amount > dustThreshold(balance.token0.decimals)) {
      const r = await poolActor.withdraw({
        token: balance.token0.canisterId,
        amount: balance.token0.amount,
        fee: fee0,
      });
      if (r && 'ok' in r) token0Recovered = r.ok;
      else if (r && 'err' in r) throw new Error(`Withdraw ${balance.token0.symbol} failed: ${JSON.stringify(r.err)}`);
    }
    if (balance.token1.amount > dustThreshold(balance.token1.decimals)) {
      const r = await poolActor.withdraw({
        token: balance.token1.canisterId,
        amount: balance.token1.amount,
        fee: fee1,
      });
      if (r && 'ok' in r) token1Recovered = r.ok;
      else if (r && 'err' in r) throw new Error(`Withdraw ${balance.token1.symbol} failed: ${JSON.stringify(r.err)}`);
    }
  }

  return { token0Recovered, token1Recovered };
}
