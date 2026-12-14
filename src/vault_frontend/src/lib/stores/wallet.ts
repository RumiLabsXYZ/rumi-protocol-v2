import { writable, derived, get } from 'svelte/store';
import { createPNP, type PNP } from '@windoge98/plug-n-play';
import type { Principal } from '@dfinity/principal';
import { CONFIG, CANISTER_IDS, LOCAL_CANISTER_IDS } from '../config';
import { pnp, canisterIDLs } from '../services/pnp';
import { TokenService } from '../services/tokenService';
import { auth, beginWalletSessionTransition, walletSessionGeneration, WALLET_TYPES } from '../services/auth';
import { RequestDeduplicator } from '../services/RequestDeduplicator';
import { getThreeUsdPrice } from '../services/threeUsdPrice';
import { appDataStore } from './appDataStore';

// Define our own wallet list for icons
const walletsList = [
  { id: 'plug', name: 'Plug', icon: '/wallets/plug.svg' },
  { id: 'ii', name: 'Internet Identity', icon: '/wallets/ii.svg' },
  { id: 'stoic', name: 'Stoic', icon: '/wallets/stoic.svg' },
  { id: 'nfid', name: 'NFID', icon: '/wallets/nfid.svg' },
  { id: 'oisy', name: 'Oisy', icon: '/wallets/oisy.svg' },
];

interface TokenBalance {
  raw: bigint;
  formatted: string;
  usdValue: number | null;
}

interface WalletState {
  isConnected: boolean;
  principal: Principal | null;
  balance: bigint | null;
  error: string | null;
  loading: boolean;
  icon: string;
  tokenBalances: Record<string, TokenBalance>;
}

interface ActionBoundBalanceContext {
  expectedPrincipalText: string;
  assertCurrent: () => boolean;
}

// Helper to extract the proper Principal value.
function getOwner(principal: any): Principal {
  return principal?.owner ? principal.owner : principal;
}

async function fetchIcpPrice(): Promise<number | null> {
  const { ProtocolService } = await import('../services/protocol');
  const icpPrice = await ProtocolService.getICPPrice();
  return typeof icpPrice === 'number' ? icpPrice : null;
}

async function clearVaultCache(isCurrent = () => true): Promise<void> {
  const { ApiClient } = await import('../services/protocol/apiClient');
  if (isCurrent()) ApiClient.clearVaultCache();
}

function syncAppDataWalletState(connected: boolean, principal: Principal | null): void {
  appDataStore.setWalletState(connected, principal, get(walletSessionGeneration));
}

/**
 * Fetch balances for all active collateral types (except ICP which is handled separately).
 * Returns a Record keyed by token symbol (e.g., "ckBTC", "ckXAUT").
 */
async function fetchCollateralBalances(
  ownerPrincipal: Principal,
  collateralPrices: Record<string, number>,
  opts?: { skipCache?: boolean },
): Promise<Record<string, TokenBalance>> {
  const { collateralStore } = await import('./collateralStore');
  const collaterals = await collateralStore.fetchSupportedCollateral();
  const balances: Record<string, TokenBalance> = {};

  // Fetch all non-ICP collateral balances in parallel
  const nonIcp = collaterals.filter(c =>
    c.ledgerCanisterId !== CANISTER_IDS.ICP_LEDGER && c.ledgerCanisterId !== CANISTER_IDS.CKDOGE_LEDGER
  );
  const results = await Promise.allSettled(
    nonIcp.map(async (c) => {
      const raw = await TokenService.getTokenBalance(c.ledgerCanisterId, ownerPrincipal, opts);
      const value = Number(raw) / Math.pow(10, c.decimals);
      const displayDecimals = c.decimals > 6 ? 8 : 6;
      const factor = Math.pow(10, displayDecimals);
      const formatted = (Math.floor(value * factor) / factor).toFixed(displayDecimals);
      const price = collateralPrices[c.symbol] ?? c.price ?? 0;
      return { symbol: c.symbol, raw, formatted, usdValue: parseFloat(formatted) * price };
    })
  );

  for (const result of results) {
    if (result.status === 'fulfilled') {
      const { symbol, raw, formatted, usdValue } = result.value;
      balances[symbol] = { raw, formatted, usdValue };
    }
  }

  return balances;
}

function createWalletStore() {
  const { subscribe, set, update } = writable<WalletState>({
    isConnected: false,
    principal: null,
    balance: null,
    error: null,
    loading: false,
    icon: String(),
    tokenBalances: {}
  });

  let authenticatedActor: any = null;

  // Add interval tracking
  let refreshInterval: ReturnType<typeof setInterval> | null = null;
  let balanceRefreshGeneration = 0;

  // Add approval tracking to prevent race conditions
  let lastApproval = {
    timestamp: 0,
    amount: 0n
  };

  // Add method to track approvals
  async function trackApproval(amount: bigint) {
    lastApproval = {
      timestamp: Date.now(),
      amount
    };
  }

  // Add method to check recent approvals
  function hasRecentApproval(amount: bigint): boolean {
    const now = Date.now();
    return (
      now - lastApproval.timestamp < 5000 && // Within last 5 seconds
      lastApproval.amount >= amount
    );
  }

  async function initializeAllPermissions(ownerPrincipal: Principal) {
    try {
      console.log('Permissions already granted during connection - skipping individual requests');
      
      const protocolId = CONFIG.isLocal ? LOCAL_CANISTER_IDS.PROTOCOL : CANISTER_IDS.PROTOCOL;
      const icpId = CONFIG.isLocal ? LOCAL_CANISTER_IDS.ICP_LEDGER : CANISTER_IDS.ICP_LEDGER;
      const icusdId = CONFIG.isLocal ? LOCAL_CANISTER_IDS.ICUSD_LEDGER : CANISTER_IDS.ICUSD_LEDGER;

      const [protocolActor, icpActor, icusdActor] = await Promise.all([
        pnp.getActor(protocolId, canisterIDLs.rumi_backend),
        pnp.getActor(icpId, canisterIDLs.icp_ledger),
        pnp.getActor(icusdId, canisterIDLs.icusd_ledger)
      ]);

      authenticatedActor = protocolActor;

      return [icpActor, icusdActor];
    } catch (err) {
      console.error('Failed to get actors (permissions should already be granted):', err);
      throw err;
    }
  }

  async function initializeWallet(principal: Principal) {
    try {
      console.log('Initializing wallet for:', principal.toText());
      
      const [icpBalance, icusdBalance] = await Promise.all([
        TokenService.getTokenBalance(CONFIG.currentIcpLedgerId, principal),
        TokenService.getTokenBalance(CONFIG.currentIcusdLedgerId, principal)
      ]);
      
      const icpPriceValue = await fetchIcpPrice();
      
      return {
        balance: icpBalance,
        tokenBalances: {
          ICP: {
            raw: icpBalance,
            formatted: TokenService.formatBalance(icpBalance),
            usdValue: icpPriceValue !== null ? Number(TokenService.formatBalance(icpBalance)) * icpPriceValue : null
          },
          ICUSD: {
            raw: icusdBalance,
            formatted: TokenService.formatBalance(icusdBalance),
            usdValue: Number(TokenService.formatBalance(icusdBalance))
          }
        }
      };
    } catch (error) {
      console.error('Wallet initialization failed:', error);
      throw error; // Propagate error to handle in UI
    }
  }

  async function refreshBalance(
    opts?: { skipCache?: boolean },
    ctx?: ActionBoundBalanceContext,
  ) {
    let ownsRefresh = () => false;
    let staleSession = false;
    try {
      const state = get(walletStore);
      if (!state.principal || !state.isConnected) {
        console.log('Wallet not ready for balance refresh');
        return;
      }

      const ownerText = state.principal.toText();
      const sessionGeneration = get(walletSessionGeneration);
      const requestGeneration = ++balanceRefreshGeneration;
      ownsRefresh = () => {
        const live = get(walletStore);
        return requestGeneration === balanceRefreshGeneration &&
          get(walletSessionGeneration) === sessionGeneration &&
          live.isConnected && live.principal?.toText() === ownerText &&
          (!ctx || (ctx.expectedPrincipalText === ownerText && ctx.assertCurrent()));
      };
      const appDataRequestIsCurrent = () => {
        const live = get(walletStore);
        return get(walletSessionGeneration) === sessionGeneration &&
          live.isConnected && live.principal?.toText() === ownerText &&
          (!ctx || (requestGeneration === balanceRefreshGeneration &&
            ctx.expectedPrincipalText === ownerText && ctx.assertCurrent()));
      };
      const assertCurrent = () => {
        if (!ownsRefresh()) {
          staleSession = true;
          throw new Error('Wallet session changed during balance refresh');
        }
      };

      const { icpBalance, icusdBalance } = await appDataStore.fetchBalances(
        state.principal, true, opts, appDataRequestIsCurrent,
        ctx ? `bound:${sessionGeneration}:${requestGeneration}` : undefined,
      );
      assertCurrent();
      const protocolStatus = await appDataStore.fetchProtocolStatus();
      assertCurrent();
      const icpPriceValue = protocolStatus?.lastIcpRate || 0;

      // Fetch ckUSDT/ckUSDC/3USD balances
      let ckusdtBalance = 0n;
      let ckusdcBalance = 0n;
      let threeUsdBalance = 0n;
      try {
        [ckusdtBalance, ckusdcBalance, threeUsdBalance] = await Promise.all([
          TokenService.getTokenBalance(CONFIG.ckusdtLedgerId, state.principal, opts),
          TokenService.getTokenBalance(CONFIG.ckusdcLedgerId, state.principal, opts),
          TokenService.getTokenBalance(CONFIG.threePoolCanisterId, state.principal, opts),
        ]);
      } catch (e) {
        assertCurrent();
        console.warn('Failed to fetch stablecoin balances:', e);
      }
      assertCurrent();

      // 3USD is the 3pool LP token: its USD value is the pool virtual price, not $1.
      const threeUsdPriceValue = await getThreeUsdPrice();
      assertCurrent();

      const formatStable6 = (raw: bigint) => {
        const value = Number(raw) / 1_000_000;
        return (Math.floor(value * 1_000_000) / 1_000_000).toFixed(6);
      };

      // Fetch collateral token balances (ckBTC, ckXAUT, etc.)
      let collateralBalances: Record<string, TokenBalance> = {};
      try {
        collateralBalances = await fetchCollateralBalances(state.principal, {}, opts);
      } catch (e) {
        assertCurrent();
        console.warn('Failed to fetch collateral balances:', e);
      }
      assertCurrent();

      update(state => {
        assertCurrent();
        return {
          ...state,
          balance: icpBalance,
          tokenBalances: {
            ICP: {
              raw: icpBalance,
              formatted: TokenService.formatBalance(icpBalance),
              usdValue: icpPriceValue !== null ? Number(TokenService.formatBalance(icpBalance)) * icpPriceValue : null
            },
            ICUSD: {
              raw: icusdBalance,
              formatted: TokenService.formatBalance(icusdBalance),
              usdValue: Number(TokenService.formatBalance(icusdBalance))
            },
            CKUSDT: {
              raw: ckusdtBalance,
              formatted: formatStable6(ckusdtBalance),
              usdValue: Number(formatStable6(ckusdtBalance))
            },
            CKUSDC: {
              raw: ckusdcBalance,
              formatted: formatStable6(ckusdcBalance),
              usdValue: Number(formatStable6(ckusdcBalance))
            },
            THREEUSD: {
              raw: threeUsdBalance,
              formatted: TokenService.formatBalance(threeUsdBalance),
              usdValue: Number(TokenService.formatBalance(threeUsdBalance)) * threeUsdPriceValue
            },
            ...collateralBalances
          },
          error: null
        };
      });

      return { icpBalance, icusdBalance };
    } catch (err) {
      // The request-specific predicate also fences ordinary network failures:
      // a request that became stale before rejecting must not publish its error
      // over a newer wallet's state.
      if (staleSession || !ownsRefresh()) return;
      console.error('Balance refresh failed:', err);
      update(current => {
        if (!ownsRefresh()) return current;
        return { ...current, error: err instanceof Error ? err.message : 'Failed to fetch balance' };
      });
      if (ctx) {
        // Bound post-action callers must see refresh failure separately from
        // the already-confirmed mutation, so their refresh classifier can
        // report a reconnect/refresh issue without suggesting a retry.
        throw err;
      }
      // Preserve the legacy unbound refresh behavior: background refreshes
      // report through walletStore.error and do not create unhandled rejections.
      return;
    }
  }

  function startBalanceRefresh() {
    if (!refreshInterval) {
      refreshBalance().catch(() => {});
      refreshInterval = setInterval(() => { refreshBalance().catch(() => {}); }, 30000);
    }
  }

  function stopBalanceRefresh() {
    if (refreshInterval) {
      clearInterval(refreshInterval);
      refreshInterval = null;
    }
  }

  async function clearPendingOperations() {
    try {
      console.log('Clearing any pending wallet operations');
      
      if (typeof window !== 'undefined' && window.ic?.plug) {
        const abortController = new AbortController();
        const dummyPromise = window.ic.plug.requestBalance();
        abortController.abort();
        (dummyPromise as Promise<any>).catch(() => {});
      }
      
      await new Promise(resolve => setTimeout(resolve, 300));
      
      return true;
    } catch (err) {
      console.warn('Error clearing pending operations:', err);
      return false;
    }
  }

  async function cleanupPendingOperations() {
    try {
      console.log('Cleaning up any stale operations for newly connected wallet');

      if (typeof window !== 'undefined' && window.ic?.plug) {
        if (window.ic.plug.agent && typeof window.ic.plug.agent.getPrincipal === 'function') {
          try {
            const dummyPromise = window.ic.plug.agent.getPrincipal() as Promise<unknown>;
            dummyPromise.catch(() => {});
          } catch (e) {
            console.warn('Error during getPrincipal call:', e);
          }
        } else if (typeof window.ic.plug.requestBalance === 'function') {
          try {
            const dummyPromise = window.ic.plug.requestBalance() as Promise<unknown>;
            dummyPromise.catch(() => {});
          } catch (e) {
            console.warn('Error during requestBalance call:', e);
          }
        }
      }
      
      await new Promise(resolve => setTimeout(resolve, 500));
      
      return true;
    } catch (err) {
      console.warn('Error cleaning up pending operations:', err);
      return false;
    }
  }

  async function refreshWallet() {
    console.log('Attempting to refresh wallet connection...');
    const currentWalletId = localStorage.getItem('rumi_last_wallet');
    
    if (!currentWalletId || !pnp) {
      console.warn('No wallet to refresh');
      return;
    }

    // A refresh disconnects and replaces the provider session. Invalidate any
    // financial action synchronously before the first await, and make new
    // actions fail closed until the refreshed owner is published.
    beginWalletSessionTransition();
    authenticatedActor = null;
    update(s => ({ ...s, loading: true, error: null }));

    try {
      await clearPendingOperations();

      await pnp.disconnect();
      console.log('Disconnected from wallet');
    } catch (e) {
      console.warn('Disconnect failed:', e);
    }
  
    await new Promise(resolve => setTimeout(resolve, 1000));
    
    try {
      update(s => ({ ...s, loading: true, error: null }));
      
      const connected = await pnp.connect(currentWalletId);
      if (!connected) {
        throw new Error('Wallet reconnect failed');
      }
      console.log('Successfully reconnected to wallet');

      const refreshedPrincipal = getOwner(connected.owner);
      syncAppDataWalletState(true, refreshedPrincipal);
      update(s => ({
        ...s,
        isConnected: true,
        principal: refreshedPrincipal,
        balance: null,
        tokenBalances: {},
        loading: false,
        error: null,
        icon: currentWalletId === WALLET_TYPES.INTERNET_IDENTITY
          ? '/wallets/01InfinityMarkHEX.svg'
          : walletsList.find(w => w.id === currentWalletId)?.icon ?? ''
      }));

      await refreshBalance();
      
      return true;
    } catch (e) {
      authenticatedActor = null;
      stopBalanceRefresh();
      syncAppDataWalletState(false, null);
      set({
        isConnected: false,
        principal: null,
        balance: null,
        tokenBalances: {},
        error: e instanceof Error ? e.message : 'Unknown error',
        loading: false,
        icon: String(),
      });
      console.error('Wallet refresh failed:', e);
      throw e;
    }
  }

  function debugWalletState() {
    const state = get(walletStore);
    console.log('Current wallet state:', state);
    
    if (state.tokenBalances?.ICP) {
      console.log('ICP balance details:', {
        raw: state.tokenBalances.ICP.raw.toString(),
        formatted: state.tokenBalances.ICP.formatted,
        usdValue: state.tokenBalances.ICP.usdValue
      });
    }
    
    return state;
  }

  return {
    subscribe,
    pnp,
    getAuthenticatedActor: () => authenticatedActor,

    // Initialize and sync wallet state from auth service (for auto-reconnect).
    // Publishes the visible connected state as soon as auth confirms a valid
    // persisted delegation/session — it must never wait on balance, price,
    // protocol-status, or collateral network calls, and a failure in any of
    // those must not revert the visible wallet back to "Connect Wallet".
    async initialize() {
      try {
        await auth.initialize();

        const authState = get(auth);

        if (authState.isConnected && authState.account?.owner) {
          const principal = authState.account.owner;

          syncAppDataWalletState(true, principal);

          let icon = '';
          if (authState.walletType === WALLET_TYPES.INTERNET_IDENTITY) {
            icon = '/wallets/01InfinityMarkHEX.svg';
          } else if (authState.walletType === WALLET_TYPES.PLUG) {
            icon = '/wallets/plug.svg';
          } else if (authState.walletType === WALLET_TYPES.OISY) {
            icon = '/wallets/oisy.svg';
          }

          update(s => ({
            ...s,
            isConnected: true,
            principal,
            loading: false,
            icon
          }));

          // Data population happens in the background via refreshBalance's
          // own fallback/error handling — a failure here surfaces as an
          // `error` on the store, not a lost connection.
          startBalanceRefresh();
          return true;
        }

        return false;
      } catch (err) {
        console.error('WalletStore initialize failed:', err);
        return false;
      }
    },

    // Publishes the visible connected walletStore/appDataStore state as soon
    // as auth.connect + getOwner succeed — it must not wait on (or be
    // reverted by) balance, price, protocol-status, or collateral network
    // calls. Those run as best-effort background work via
    // startBalanceRefresh()/refreshBalance(), whose own error handling keeps
    // a failure from ever un-connecting the wallet.
    async connect(walletId: string) {
      try {
        beginWalletSessionTransition();
        update(s => ({ ...s, loading: true, error: null }));

        await cleanupPendingOperations();

        // CRITICAL: Clear the vault cache before connecting a new wallet
        // This ensures we don't show stale vaults from a previous wallet session
        await clearVaultCache();

        const account = await auth.connect(walletId);

        if (!account) throw new Error('No account returned from wallet');

        const ownerPrincipal = getOwner(account);
        console.log('Connected principal:', ownerPrincipal.toText());

        syncAppDataWalletState(true, ownerPrincipal);

        update(s => ({
          ...s,
          isConnected: true,
          principal: ownerPrincipal,
          loading: false,
          icon: walletId === WALLET_TYPES.INTERNET_IDENTITY
            ? '/wallets/01InfinityMarkHEX.svg'
            : walletsList.find(w => w.id === walletId)?.icon ?? ''
        }));

        startBalanceRefresh();

        debugWalletState();

        return true;
      } catch (err) {
        console.error('Connection failed:', err);
        authenticatedActor = null;
        syncAppDataWalletState(false, null);
        update(s => ({
          ...s,
          error: err instanceof Error ? err.message : 'Failed to connect wallet',
          loading: false
        }));
        throw err;
      }
    },

    async disconnect() {
      let disconnectGeneration: number | undefined;
      try {
        beginWalletSessionTransition();
        // auth.disconnect advances the generation synchronously, before awaiting
        // provider retirement. Capture that generation, not the wrapper's prior one.
        const pending = auth.disconnect();
        disconnectGeneration = get(walletSessionGeneration);
        await pending;
        const current = () => get(walletSessionGeneration) === disconnectGeneration;
        if (!current()) return;

        authenticatedActor = null;
        stopBalanceRefresh();

        // The lazy import can yield to another explicit connection. Fence both
        // the cache mutation itself and the visible state publication afterward.
        await clearVaultCache(current);
        if (!current()) return;

        syncAppDataWalletState(false, null);

        set({
          isConnected: false,
          principal: null,
          balance: null,
          error: null,
          loading: false,
          icon: String(),
          tokenBalances: {}
        });
      } catch (err) {
        if (disconnectGeneration !== undefined && get(walletSessionGeneration) !== disconnectGeneration) return;
        console.error('Disconnection failed:', err);
        update(s => ({
          ...s,
          error: err instanceof Error ? err.message : 'Failed to disconnect wallet'
        }));
        throw err;
      }
    },

    refreshBalance, 
    refreshWallet,
    debugWalletState,

    async getActor(canisterId: string, idl: any) {
      try {
        // Use auth.getActor which properly handles both Plug and Internet Identity
        return await auth.getActor(canisterId, idl);
      } catch (err) {
        console.error('Failed to get actor:', err);
        throw err;
      }
    }
  };
}

export const walletStore = createWalletStore();
export const isConnected = derived(walletStore, $wallet => $wallet.isConnected);
export const principal = derived(walletStore, $wallet => $wallet.principal);
export const balance = derived(walletStore, $wallet => $wallet.balance);
export const icon = derived(walletStore, $wallet => $wallet.icon);
