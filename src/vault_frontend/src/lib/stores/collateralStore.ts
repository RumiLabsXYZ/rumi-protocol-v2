import { CKDOGE_COLLATERAL_PRINCIPAL } from '../components/stability-pool/sunsetCollateralPolicy';
import { writable, derived, get } from 'svelte/store';
import type { CollateralInfo } from '../services/types';
import { decodeRustDecimal } from '../utils/decimalUtils';
import { TokenService } from '../services/tokenService';
import { ICRC1_IDL } from '../idls/ledger.idl';

/**
 * Extract a display-friendly status string from the Candid CollateralStatus variant.
 */
function parseCollateralStatus(status: any): string {
  if (!status || typeof status !== 'object') return 'Unknown';
  if ('Active' in status) return 'Active';
  if ('Paused' in status) return 'Paused';
  if ('Frozen' in status) return 'Frozen';
  if ('Sunset' in status) return 'Sunset';
  if ('Deprecated' in status) return 'Deprecated';
  return 'Unknown';
}

interface CollateralStoreState {
  collaterals: CollateralInfo[];
  loading: boolean;
  error: string | null;
  lastFetch: number;
}

const INITIAL_STATE: CollateralStoreState = {
  collaterals: [],
  loading: false,
  error: null,
  lastFetch: 0,
};

const CACHE_DURATION = 30_000; // 30 seconds

function createCollateralStore() {
  const { subscribe, set, update } = writable<CollateralStoreState>(INITIAL_STATE);

  return {
    subscribe,

    /**
     * Fetch all supported collateral types and their configs from the backend.
     * Caches for CACHE_DURATION ms unless forceRefresh is true.
     */
    async fetchSupportedCollateral(forceRefresh = false, options?: { strict?: boolean }): Promise<CollateralInfo[]> {
      const state = get({ subscribe });
      const now = Date.now();

      // Use cache if still fresh
      if (!forceRefresh && state.collaterals.length > 0 && now - state.lastFetch < CACHE_DURATION) {
        return state.collaterals;
      }

      update(s => ({ ...s, loading: true, error: null }));

      try {
        // Dynamic imports to avoid circular deps
        const { publicActor } = await import('../services/protocol/apiClient');

        // 1. Fetch supported types: Vec<(Principal, CollateralStatus)>
        const supportedTypes = await publicActor.get_supported_collateral_types();

        // 2. For each active type, fetch its CollateralConfig
        const collaterals: CollateralInfo[] = [];

        for (const [principal, status] of supportedTypes) {
          const statusStr = parseCollateralStatus(status);

          // Fetch config for this collateral type
          const configOpt = await publicActor.get_collateral_config(principal);
          if (!configOpt || configOpt.length === 0) {
            console.warn(`No config found for collateral ${principal.toText()}`);
            continue;
          }

          const config = configOpt[0];
          const principalText = principal.toText();
          const ledgerId = config.ledger_canister_id.toText();

          // How the collateral is custodied. Absent (legacy) => IcrcLedger.
          // NativeXrp is held off-chain on the XRP Ledger: its `ledger_canister_id`
          // is a SYNTHETIC key, not a real canister, so it has no icrc1_symbol.
          const ck = config.custody_kind?.[0];
          const custodyKind: 'IcrcLedger' | 'NativeXrp' =
            ck && 'NativeXrp' in ck ? 'NativeXrp' : 'IcrcLedger';
          const isNativeXrp = custodyKind === 'NativeXrp';

          // Symbol: native-XRP is fixed (no ledger to query); everything else reads
          // icrc1_symbol off its ledger.
          let symbol = principalText.substring(0, 5).toUpperCase();
          // Keep vault and explorer metadata available even if the ledger goes offline.
          const retired = principalText === CKDOGE_COLLATERAL_PRINCIPAL || ledgerId === CKDOGE_COLLATERAL_PRINCIPAL;
          if (retired) {
            symbol = 'ckDOGE';
          } else if (isNativeXrp) {
            symbol = 'XRP';
          } else {
            try {
              const ledgerActor = await TokenService.createAnonymousActor(ledgerId, ICRC1_IDL);
              symbol = await (ledgerActor as any).icrc1_symbol();
            } catch (err) {
              console.warn(`Failed to fetch icrc1_symbol for ${ledgerId}:`, err);
            }
          }

          // Read display_color from backend config; fall back to an XRP-ish blue for
          // native-XRP, neutral gray otherwise.
          const displayColor = config.display_color?.[0];
          const color = displayColor ?? (isNativeXrp ? '#4A90D9' : '#94A3B8');

          // Decode blob fields using Rust Decimal decoder
          const liquidationCr = decodeRustDecimal(config.liquidation_ratio);
          const minimumCr = decodeRustDecimal(config.borrow_threshold_ratio);
          const borrowingFee = decodeRustDecimal(config.borrowing_fee);
          const liquidationBonus = decodeRustDecimal(config.liquidation_bonus);
          const recoveryTargetCr = decodeRustDecimal(config.recovery_target_cr);
          const interestRateApr = config.interest_rate_apr ? decodeRustDecimal(config.interest_rate_apr) : 0;

          const price = config.last_price.length > 0 ? Number(config.last_price[0]) : 0;
          const priceTimestamp = config.last_price_timestamp.length > 0 ? Number(config.last_price_timestamp[0]) : 0;

          collaterals.push({
            principal: principalText,
            lstHaircut: 'LstWrapped' in config.price_source ? config.price_source.LstWrapped.haircut : undefined,
            symbol,
            decimals: Number(config.decimals),
            ledgerCanisterId: ledgerId,
            price,
            priceTimestamp,
            minimumCr,
            liquidationCr,
            borrowingFee,
            liquidationBonus,
            recoveryTargetCr,
            interestRateApr,
            debtCeiling: Number(config.debt_ceiling),
            minVaultDebt: Number(config.min_vault_debt),
            minCollateralDeposit: Number(config.min_collateral_deposit),
            ledgerFee: Number(config.ledger_fee),
            color,
            status: retired && statusStr === 'Active' ? 'Sunset' : statusStr,
            custodyKind,
          });
        }

        update(s => ({
          ...s,
          collaterals,
          loading: false,
          error: null,
          lastFetch: Date.now(),
        }));

        return collaterals;
      } catch (err) {
        const errorMsg = err instanceof Error ? err.message : 'Failed to fetch collateral types';
        console.error('Error fetching collateral types:', err);
        update(s => ({ ...s, loading: false, error: errorMsg }));

        // Strict callers (money-moving consent gates) must distinguish a fresh
        // successful response from the normal cached fallback used by display
        // surfaces. Preserve the legacy fallback for every existing caller.
        if (options?.strict) throw err;

        // Return cached data if available
        const cached = get({ subscribe }).collaterals;
        return cached.length > 0 ? cached : [];
      }
    },

    /**
     * Get CollateralInfo for a specific collateral type by its principal text.
     * Returns undefined if not loaded or not found.
     */
    getCollateralInfo(principalText: string): CollateralInfo | undefined {
      const state = get({ subscribe });
      return state.collaterals.find(c => c.principal === principalText);
    },

    /**
     * Get price for a specific collateral type. Falls back to 0 if unknown.
     */
    getCollateralPrice(principalText: string): number {
      const info = this.getCollateralInfo(principalText);
      return info?.price ?? 0;
    },

    /**
     * Get symbol for a collateral type. Falls back to abbreviated principal.
     */
    getCollateralSymbol(principalText: string): string {
      const info = this.getCollateralInfo(principalText);
      return info?.symbol ?? principalText.substring(0, 5);
    },

    /**
     * Get decimals for a collateral type. Falls back to 8 (ICP default).
     */
    getCollateralDecimals(principalText: string): number {
      const info = this.getCollateralInfo(principalText);
      return info?.decimals ?? 8;
    },

    /**
     * Get the color for a collateral type's UI badge.
     */
    getCollateralColor(principalText: string): string {
      const info = this.getCollateralInfo(principalText);
      return info?.color ?? '#94A3B8';
    },

    /**
     * Reset the store (e.g., on wallet disconnect).
     */
    reset() {
      set(INITIAL_STATE);
    },
  };
}

export const collateralStore = createCollateralStore();

/**
 * Preferred display order for collateral tokens.
 * Tokens not in this list appear at the end, sorted alphabetically.
 */
export const COLLATERAL_DISPLAY_ORDER: string[] = [
  'ICP', 'XRP', 'ckBTC', 'ckETH', 'ckSOL', 'ckXAUT', 'nICP', 'BOB', 'EXE',
];

/**
 * Derived store: only Active collateral types (for dropdowns, etc.)
 * Sorted in the preferred display order defined above.
 */
export const activeCollateralTypes = derived(
  collateralStore,
  $store => {
    const active = $store.collaterals.filter(c => c.status === 'Active');
    return active.sort((a, b) => {
      const ai = COLLATERAL_DISPLAY_ORDER.indexOf(a.symbol);
      const bi = COLLATERAL_DISPLAY_ORDER.indexOf(b.symbol);
      const ao = ai === -1 ? COLLATERAL_DISPLAY_ORDER.length : ai;
      const bo = bi === -1 ? COLLATERAL_DISPLAY_ORDER.length : bi;
      if (ao !== bo) return ao - bo;
      return a.symbol.localeCompare(b.symbol);
    });
  }
);

/**
 * Derived store: loading state
 */
export const collateralLoading = derived(
  collateralStore,
  $store => $store.loading
);
