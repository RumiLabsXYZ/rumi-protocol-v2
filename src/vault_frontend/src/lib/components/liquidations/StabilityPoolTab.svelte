<script lang="ts" context="module">
  import type { PoolStatus, UserPosition, LiquidationRecord } from '../../services/stabilityPoolService';

  let _poolStatus: PoolStatus | null = null;
  let _protocolStatus: any = null;
  let _userPosition: UserPosition | null = null;
  let _liquidationHistory: LiquidationRecord[] = [];
  let _cachedForPrincipal: string | null = null;
</script>

<script lang="ts">
  import { onDestroy } from 'svelte';
  import { get } from 'svelte/store';
  import { walletSessionGeneration } from '../../services/auth';
  import { walletStore } from '../../stores/wallet';
  import { stabilityPoolService } from '../../services/stabilityPoolService';
  import { QueryOperations } from '../../services/protocol/queryOperations';
  import DepositInterface from '../stability-pool/DepositInterface.svelte';
  import EarnInfoCard from '../stability-pool/EarnInfoCard.svelte';
  import LiquidationHistoryCard from '../stability-pool/LiquidationHistoryCard.svelte';
  import LoadingSpinner from '../common/LoadingSpinner.svelte';
  import { liveSpApyPct } from '../../utils/liveApy';

  // The Earn tab bar above `/stability-pool` already shows this same rate as
  // a badge; suppress this component's own badge there to avoid showing the
  // same number twice between the tabs and the deposit form. `/liquidations`
  // (which has no such tab bar) keeps the badge by leaving this at its default.
  export let showApyBadge = true;

  let hasCachedData = _poolStatus !== null;
  let loading = !hasCachedData;
  let error = '';
  let poolStatus: PoolStatus | null = _poolStatus;
  let protocolStatus: any = _protocolStatus;
  let userPosition: UserPosition | null = _userPosition;
  let liquidationHistory: LiquidationRecord[] = _liquidationHistory;

  $: isConnected = $walletStore.isConnected;
  $: principal = $walletStore.principal;

  // Advertised rate = what a new icUSD depositor earns. Single-sourced from
  // liveSpApyPct so the badge, the nav pill and the explorer lenses cannot drift.
  $: poolApyPct = liveSpApyPct(protocolStatus, poolStatus);
  $: poolApy = poolApyPct === null ? null : poolApyPct.toFixed(2);

  let showApyTooltip = false;

  let loadGeneration = 0;
  onDestroy(() => { loadGeneration++; });
  async function loadAllData() {
    const generation = ++loadGeneration;
    const wallet = get(walletStore);
    const owner = wallet.isConnected && !wallet.loading ? wallet.principal : null;
    const session = get(walletSessionGeneration);
    const current = () => generation === loadGeneration && session === get(walletSessionGeneration);
    try {
      if (!hasCachedData) {
        loading = true;
      }
      error = '';

      const [pool, proto] = await Promise.all([
        stabilityPoolService.getPoolStatus(),
        QueryOperations.getProtocolStatus().catch(() => null),
      ]);
      if (!current()) return;
      poolStatus = pool;
      protocolStatus = proto;

      _poolStatus = pool;
      _protocolStatus = proto;

      if (owner) {
        const [position, history] = await Promise.all([
          // Log rather than silently swallow: a candid decode skew (frontend
          // declarations ahead of the deployed SP canister) surfaces here as a
          // throw, and silently returning null hides every depositor's position.
          stabilityPoolService.getUserPosition(owner).catch((err) => {
            console.error('[StabilityPool] getUserPosition failed; hiding position:', err);
            return null;
          }),
          stabilityPoolService.getLiquidationHistory(50).catch((err) => {
            console.error('[StabilityPool] getLiquidationHistory failed:', err);
            return [];
          }),
        ]);
        if (!current()) return;
        userPosition = position;
        liquidationHistory = history;

        _userPosition = position;
        _liquidationHistory = history;
        _cachedForPrincipal = owner.toString();
      } else {
        userPosition = null;
        liquidationHistory = [];
        _userPosition = null;
        _liquidationHistory = [];
        _cachedForPrincipal = null;
      }

      hasCachedData = true;
    } catch (err: any) {
      if (!current()) return;
      console.error('Failed to load stability pool data:', err);
      if (!hasCachedData) {
        error = err.message || 'Failed to load stability pool data';
      }
    } finally {
      if (current()) loading = false;
    }
  }

  let previousSession = '';
  $: sessionKey = `${isConnected}:${principal?.toText() ?? ''}:${$walletSessionGeneration}:${$walletStore.loading}`;
  $: if (sessionKey !== previousSession) {
    previousSession = sessionKey;
    _userPosition = null;
    _liquidationHistory = [];
    _cachedForPrincipal = null;
    userPosition = null;
    liquidationHistory = [];
    loadAllData();
  }

  function handleSuccess() {
    loadAllData();
    walletStore.refreshBalance({ skipCache: true });
  }
</script>

<div class="pool-container">
  {#if poolApy !== null && showApyBadge}
    <div class="apy-row">
      <!-- svelte-ignore a11y-mouse-events-have-key-events -->
      <div
        class="apy-badge"
        on:mouseover={() => { showApyTooltip = true; }}
        on:mouseleave={() => { showApyTooltip = false; }}
      >
        {poolApy}% APY<span class="apy-asterisk">*</span>

        {#if showApyTooltip}
          <div class="apy-tooltip">
            <div class="apy-tooltip-caret"></div>
            <p><strong>Interest APY</strong> applies to <strong>icUSD</strong> deposits only. icUSD depositors earn a share of all borrowing interest paid by vault owners.</p>
            <div class="apy-tooltip-divider"></div>
            <p><strong>ckUSDC</strong> and <strong>ckUSDT</strong> deposits don't earn interest, but get <em>first</em> priority in liquidations — they're consumed before icUSD and 3USD, giving them earliest access to discounted collateral.</p>
            <p><strong>3USD</strong> deposits sit at the same priority as icUSD for liquidations. They don't earn interest in the pool, but 3USD LP tokens earn yield from swap fees and interest donations in the 3pool itself.</p>
          </div>
        {/if}
      </div>
    </div>
    <!-- Footnote for the badge asterisk. On the page, not only in the hover
         tooltip: hover does not exist on touch devices. -->
    <p class="apy-scope-note">Interest is paid on icUSD deposits only.</p>
  {/if}

  {#if loading}
    <div class="loading-state">
      <LoadingSpinner />
      <p class="loading-text">Loading pool data…</p>
    </div>
  {:else if error}
    <div class="error-state">
      <div class="error-icon">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">
          <circle cx="12" cy="12" r="10"/>
          <line x1="12" y1="8" x2="12" y2="12"/>
          <line x1="12" y1="16" x2="12.01" y2="16"/>
        </svg>
      </div>
      <p class="error-text">{error}</p>
      <button class="btn-primary" on:click={loadAllData}>Try Again</button>
    </div>
  {:else}
    <div class="page-layout">
      <div class="stats-column">
        <EarnInfoCard {poolStatus} {userPosition} {protocolStatus} {isConnected} on:success={handleSuccess} />
      </div>

      <div class="action-column">
        <DepositInterface {poolStatus} {userPosition} on:success={handleSuccess} />
        <div class="liq-section">
          <LiquidationHistoryCard {poolStatus} {liquidationHistory} />
        </div>
      </div>
    </div>
  {/if}
</div>

<style>
  .pool-container { max-width: 820px; margin: 0 auto; }

  .apy-scope-note {
    margin: 0.375rem 0 1rem;
    text-align: left;
    font-size: 0.75rem;
    line-height: 1.45;
    color: #94a3b8;
  }

  .apy-row {
    display: flex;
    align-items: center;
    position: relative;
    z-index: 10;
  }

  .apy-asterisk {
    margin-left: 0.0625rem;
    align-self: flex-start;
    font-size: 0.7em;
  }

  .apy-badge {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: 0.3125rem;
    padding: 0.25rem 0.75rem;
    background: rgba(74, 222, 128, 0.1);
    border: 1px solid rgba(74, 222, 128, 0.3);
    border-radius: 1.25rem;
    font-size: 0.8125rem;
    font-weight: 600;
    color: #4ade80;
    cursor: default;
    white-space: nowrap;
  }


  .apy-tooltip {
    position: absolute;
    top: calc(100% + 0.625rem);
    left: 50%;
    transform: translateX(-50%);
    z-index: 50;
    width: 17rem;
    padding: 0.75rem 0.875rem;
    background: #1e293b;
    border: 1px solid rgba(255, 255, 255, 0.08);
    border-radius: 0.5rem;
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.5);
    font-size: 0.6875rem;
    font-weight: 400;
    line-height: 1.5;
    color: #94a3b8;
    cursor: default;
    white-space: normal;
    word-wrap: break-word;
    overflow-wrap: break-word;
    animation: tooltipFade 0.15s ease-out;
  }

  @keyframes tooltipFade {
    from { opacity: 0; transform: translateX(-50%) translateY(4px); }
    to { opacity: 1; transform: translateX(-50%) translateY(0); }
  }

  .apy-tooltip-caret {
    position: absolute;
    top: -5px;
    left: 50%;
    transform: translateX(-50%) rotate(45deg);
    width: 10px;
    height: 10px;
    background: #1e293b;
    border-top: 1px solid rgba(255, 255, 255, 0.08);
    border-left: 1px solid rgba(255, 255, 255, 0.08);
  }

  .apy-tooltip p { margin: 0; }
  .apy-tooltip strong { color: #cbd5e1; font-weight: 600; }
  .apy-tooltip em { font-style: italic; }

  .apy-tooltip-divider {
    height: 1px;
    background: rgba(255, 255, 255, 0.06);
    margin: 0.5rem 0;
  }

  .page-layout {
    display: grid;
    grid-template-columns: 280px 1fr;
    gap: 1.5rem;
    align-items: start;
  }

  .stats-column { position: sticky; top: 5rem; }

  .action-column {
    min-width: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 1rem;
  }

  .action-column > :global(*) { width: 100%; max-width: 420px; }
  .liq-section { width: 100%; max-width: 420px; }

  .loading-state {
    display: flex;
    flex-direction: column;
    align-items: center;
    padding: 5rem;
    color: var(--rumi-text-secondary);
  }

  .loading-text {
    margin-top: 1rem;
    font-size: 0.875rem;
  }

  .error-state {
    text-align: center;
    padding: 4rem 1rem;
  }

  .error-icon {
    width: 2.5rem;
    height: 2.5rem;
    color: var(--rumi-danger);
    margin: 0 auto 1rem;
  }

  .error-text {
    font-size: 0.875rem;
    color: var(--rumi-danger);
    margin-bottom: 1.5rem;
  }

  @media (max-width: 768px) {
    .page-layout { grid-template-columns: 1fr; }
    .stats-column { position: static; order: 2; }
    .action-column { order: 1; }
  }

  @media (max-width: 520px) {
    .pool-container {
      padding-left: 0.5rem;
      padding-right: 0.5rem;
    }

    .apy-tooltip {
      left: 0;
      transform: none;
      width: calc(100vw - 2rem);
    }

    .apy-tooltip-caret {
      left: 2rem;
      transform: rotate(45deg);
    }
  }
</style>
