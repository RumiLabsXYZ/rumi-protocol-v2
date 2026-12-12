<!-- src/vault_frontend/src/lib/components/layout/PositionStrip.svelte -->
<script lang="ts">
  import { stabilityPoolService } from '$lib/services/stabilityPoolService';
  import { threePoolService } from '$lib/services/threePoolService';
  import type { Principal } from '@dfinity/principal';
  import { onMount, onDestroy } from 'svelte';
  import { walletSessionGeneration } from '$lib/services/auth';
  import { loadPoolPositionValues, netPositionValue } from './positionPools';
  import { appDataStore, userVaults, isLoadingVaults } from '$lib/stores/appDataStore';
  import { isConnected, principal } from '$lib/stores/wallet';
  import { permissionStore } from '$lib/stores/permissionStore';
  import { collateralStore } from '$lib/stores/collateralStore';
  import { isDevelopment } from '$lib/config';
  import { developerAccess } from '$lib/stores/developer';
  import { aggregatePosition } from './positionSummary';

  const STORAGE_KEY = 'rumi:positionStrip:expanded';

  let expanded = false;

  onMount(() => {
    try {
      expanded = localStorage.getItem(STORAGE_KEY) === '1';
    } catch {
      // localStorage may be blocked; fall back to collapsed.
      expanded = false;
    }
    return () => {
      // Reset the CSS variable when the component unmounts.
      if (typeof document !== 'undefined') {
        document.documentElement.style.setProperty('--rumi-strip-height', '0px');
      }
    };
  });

  let loadId = 0;
  let poolLoading = false;
  let poolError = false;
  onDestroy(() => { loadId++; vaultLoadId++; });
  let poolValue: number | null = null;
  let directValue: number | null = null;
  async function loadPools(owner: Principal | null, _session?: number) {
    const id = ++loadId;
    poolValue = directValue = null;
    poolLoading = poolError = false;
    if (!owner) return;
    poolLoading = true;
    const values = await loadPoolPositionValues(owner, stabilityPoolService, threePoolService);
    if (id !== loadId) return;
    poolValue = values.stabilityPool;
    directValue = values.walletLp;
    poolLoading = false;
    poolError = poolValue === null || directValue === null;
  }
  $: void loadPools($isConnected ? $principal : null, $walletSessionGeneration);
  $: netValue = vaultReady && !vaultLoading && !$isLoadingVaults ? netPositionValue(summary, poolValue, directValue) : null;

  function toggle() {
    expanded = !expanded;
    if (expanded) void loadPools($principal);
    try {
      localStorage.setItem(STORAGE_KEY, expanded ? '1' : '0');
    } catch {
      // Ignore storage errors.
    }
  }

  // Gate visibility by connection + view permission (same rules as /vaults).
  $: canView = isDevelopment || $developerAccess || $isConnected
    || ($permissionStore.initialized && $permissionStore.canViewVaults);

  // Keep the vault-read result tied to the same wallet session as pool values.
  // A failed read is unavailable, never evidence of an empty account.
  let vaultLoadId = 0;
  let vaultLoading = false;
  let vaultReady = false;
  let vaultError = false;
  async function loadVaults(owner: Principal | null, _session?: number, force = false) {
    const id = ++vaultLoadId;
    vaultReady = vaultError = vaultLoading = false;
    if (!owner) return;
    vaultLoading = true;
    try {
      await appDataStore.fetchUserVaults(owner, force);
      if (id === vaultLoadId) vaultReady = true;
    } catch {
      if (id === vaultLoadId) vaultError = true;
    } finally {
      if (id === vaultLoadId) vaultLoading = false;
    }
  }
  $: void loadVaults($isConnected ? $principal : null, $walletSessionGeneration);

  function refreshPosition() {
    void loadVaults($principal, $walletSessionGeneration, true);
    void loadPools($principal);
  }

  $: summary = aggregatePosition($userVaults, $collateralStore.collaterals);
  $: hasPosition = $userVaults.length > 0;
  $: showSkeleton = $isConnected && $userVaults.length === 0 && vaultLoading;

  // Expose the rendered height as a CSS variable on <html> so main-content
  // padding can compensate. Bound to the outer wrapper so it stays 0 when
  // the component renders nothing (e.g., disconnected).
  let stripHeight = 0;
  $: if (typeof document !== 'undefined') {
    document.documentElement.style.setProperty('--rumi-strip-height', `${stripHeight}px`);
  }

  // Formatters
  const fmtUsd = (n: number) => n.toLocaleString('en-US', { style: 'currency', currency: 'USD', maximumFractionDigits: 2 });
  const fmtIcusd = (n: number) => n.toLocaleString('en-US', { maximumFractionDigits: 2 });
  const fmtAmount = (n: number, decimals: number) => n.toLocaleString('en-US', { maximumFractionDigits: decimals });
  const fmtCr = (cr: number) => Number.isFinite(cr) ? `${Math.round(cr * 100)}%` : '—';

  // Decimals for breakdown display: BTC-like assets deserve more precision.
  function displayDecimals(symbol: string): number {
    if (/btc/i.test(symbol)) return 4;
    if (/eth/i.test(symbol)) return 4;
    if (/xaut/i.test(symbol)) return 3;
    return 2;
  }

  function healthLabel(tier: string): string {
    switch (tier) {
      case 'safe': return 'Healthy';
      case 'caution': return 'Caution';
      case 'danger': return 'At risk';
      case 'no-debt': return 'No debt';
      default: return '';
    }
  }
</script>

<!-- Outer wrapper is always rendered (so stripHeight stays bound) but is
     empty when there's nothing to show. position:fixed places it flush
     below the fixed top bar (height 3.5rem). -->
<div class="strip-outer" bind:clientHeight={stripHeight}>
  {#if !$isConnected || !canView}
    <!-- Disconnected or no permission -> render nothing (height stays 0). -->
  {:else if showSkeleton}
    <div class="strip skeleton" aria-hidden="true">
      <div class="sk-cell"></div>
      <div class="sk-div"></div>
      <div class="sk-cell"></div>
      <div class="sk-div"></div>
      <div class="sk-cell"></div>
    </div>
  {:else}
    <section class="strip-wrapper" class:is-expanded={expanded}>
      <button
        type="button"
        class="strip interactive"
        class:is-expanded={expanded}
        aria-expanded={expanded}
        aria-controls="position-breakdown"
        on:click={toggle}
      >
        <span class="cell net-cell" aria-live="polite">
          <span class="cell-label">Net position</span>
          <span class="cell-val">{netValue === null ? '—' : fmtUsd(netValue)}</span>
        </span>
        <span class="divider" aria-hidden="true"></span>
        <span class="cell">
          <span class="cell-label label-full">Collateral</span>
          <span class="cell-label label-short">Coll</span>
          <span class="cell-val">{summary.hasAnyMissingPrice ? '≈' : ''}{fmtUsd(summary.totalCollateralUsd)}</span>
        </span>
        <span class="divider" aria-hidden="true"></span>
        <span class="cell">
          <span class="cell-label label-full">Borrowed</span>
          <span class="cell-label label-short">Borr</span>
          <span class="cell-val">{fmtIcusd(summary.totalBorrowed)}<span class="cell-unit"> icUSD</span></span>
        </span>
        <span class="divider" aria-hidden="true"></span>
        <span class="cell">
          <span class="cell-label label-full">Overall CR</span>
          <span class="cell-label label-short">CR</span>
          <span class="cell-val health-{summary.healthTier}">{fmtCr(summary.overallCr)}</span>
        </span>
        {#if summary.healthTier !== 'unknown'}
          <span class="health-label health-{summary.healthTier}">{healthLabel(summary.healthTier)}</span>
        {/if}
        <span class="caret" aria-hidden="true">
          <span class="caret-full">{expanded ? 'Hide ▴' : 'Show breakdown ▾'}</span>
          <span class="caret-short">{expanded ? '▴' : '▾'}</span>
        </span>
      </button>

      {#if expanded}
        <div class="breakdown" id="position-breakdown">
          <div class="pill"><strong>Net position</strong> {netValue === null ? '—' : fmtUsd(netValue)}</div>
          <div class="pill">Vault equity {summary.hasAnyMissingPrice || !vaultReady || vaultLoading || $isLoadingVaults ? '—' : fmtUsd(summary.totalCollateralUsd - summary.totalBorrowed)}</div>
          <div class="pill">Stability Pool deposits {poolValue === null ? '—' : fmtUsd(poolValue)}</div>
          <div class="pill">3Pool (wallet-held 3USD) {directValue === null ? '—' : fmtUsd(directValue)}</div>
          {#if poolLoading || vaultLoading}<div class="pill">Refreshing position…</div>{/if}
          {#if poolError || vaultError}<div class="pill" role="status">Some position values are unavailable. <button on:click={refreshPosition}>Refresh balances</button></div>{/if}
          {#if !hasPosition && vaultReady && poolValue === 0 && directValue === 0}
            <div class="pill">No active position. <a class="cta-link" href="/">Open your first vault →</a></div>
          {/if}
          <div class="pill">Net = vault equity + Stability Pool deposits + wallet-held 3USD. Deposited 3USD is counted in the Stability Pool only.</div>
          {#each summary.perCollateral as asset (asset.principal)}
            <div class="pill">
              <span class="pill-symbol">{asset.symbol}</span>
              <span class="pill-amount">{fmtAmount(asset.nativeAmount, displayDecimals(asset.symbol))}</span>
              {#if asset.hasPrice}
                <span class="pill-usd">{fmtUsd(asset.usdValue)}</span>
              {:else}
                <span class="pill-usd pill-nopx">no price</span>
              {/if}
            </div>
          {/each}
        </div>
      {/if}
    </section>
  {/if}
</div>

<style>
  /* The top bar is position:fixed; height 3.5rem; z-index 100. The pending
     XRP recovery banner, when present, owns the first row below the header; the
     strip sits below that dynamic height. Its height is bound reactively to the
     --rumi-strip-height CSS variable, and .main-content's padding-top
     compensates via calc() (see +layout.svelte). */
  .strip-outer {
    position: fixed;
    top: calc(3.5rem + var(--rumi-xrp-recovery-height, 0px));
    left: 0;
    right: 0;
    z-index: 98;  /* below top-bar and pending XRP recovery, above page content */
    overflow-x: hidden;  /* belt-and-suspenders against mobile overflow */
  }
  /* Only draw border/background when something is actually rendered.
     :not(:empty) keeps the outer invisible when the disconnected branch
     renders no DOM. */
  .strip-outer:not(:empty) {
    background: var(--rumi-bg-surface1);
    border-bottom: 1px solid var(--rumi-border);
  }
  .strip-wrapper {
    background: linear-gradient(180deg, rgba(167,139,250,0.05), rgba(52,211,153,0.02));
  }
  .strip {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: 1.25rem;
    padding: 0.5rem 1.5rem;
    font-size: 0.8125rem;
    min-height: 2.25rem;
    box-sizing: border-box;
  }
  .strip.interactive {
    width: 100%;
    background: none;
    border: none;
    color: inherit;
    cursor: pointer;
    font: inherit;
    text-align: left;
  }
  .strip.interactive:hover { background: rgba(167,139,250,0.04); }
  .strip.interactive:focus-visible {
    outline: 2px solid var(--rumi-action);
    outline-offset: -2px;
  }

  .cell { display: inline-flex; align-items: baseline; gap: 0.5rem; white-space: nowrap; }
  .cell-label {
    color: var(--rumi-text-muted);
    font-size: 0.6875rem;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    white-space: nowrap;
  }
  /* Desktop shows full labels, hides short; mobile flips (see @media below). */
  .label-short { display: none; }
  .caret-short { display: none; }
  .cell-val {
    color: var(--rumi-text-primary);
    font-weight: 600;
    font-size: 0.9375rem;
  }
  .cell-unit { color: var(--rumi-text-muted); font-weight: 500; font-size: 0.75rem; }

  .divider { width: 1px; height: 1.125rem; background: var(--rumi-border); }

  .health-safe { color: var(--rumi-safe); }
  .health-caution { color: #d9a53c; }
  .health-danger { color: var(--rumi-danger); }
  .health-no-debt { color: var(--rumi-text-secondary); }
  .health-unknown { color: var(--rumi-text-muted); }

  .health-label {
    font-size: 0.6875rem;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    padding: 0.125rem 0.4375rem;
    border-radius: 999px;
    background: rgba(255,255,255,0.04);
  }

  .caret {
    color: var(--rumi-text-muted);
    font-size: 0.75rem;
  }

  /* Breakdown row */
  .breakdown {
    padding: 0 1.5rem 0.625rem;
    justify-content: center;
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
  }
  .pill {
    display: inline-flex;
    align-items: baseline;
    gap: 0.375rem;
    padding: 0.25rem 0.625rem;
    background: rgba(20,26,46,0.6);
    border: 1px solid var(--rumi-border);
    border-radius: 0.375rem;
    font-size: 0.75rem;
  }
  .pill-symbol { color: var(--rumi-text-secondary); font-weight: 500; }
  .pill-amount { color: var(--rumi-text-primary); font-weight: 600; }
  .pill-usd { color: var(--rumi-text-muted); font-size: 0.6875rem; }
  .pill-nopx { font-style: italic; }

  .cta-link { color: var(--rumi-action); text-decoration: none; font-weight: 500; }
  .cta-link:hover { text-decoration: underline; }

  /* Skeleton */
  .strip.skeleton { pointer-events: none; }
  .sk-cell {
    width: 7rem; height: 0.9375rem; border-radius: 4px;
    background: linear-gradient(90deg, rgba(255,255,255,0.04), rgba(255,255,255,0.08), rgba(255,255,255,0.04));
    background-size: 200% 100%;
    animation: sk-shimmer 1.2s ease-in-out infinite;
  }
  .sk-div { width: 1px; height: 1.125rem; background: var(--rumi-border); }
  @keyframes sk-shimmer { 0% { background-position: 200% 0; } 100% { background-position: -200% 0; } }

  /* Mobile */
  @media (max-width: 768px) {
    .strip { padding: 0.375rem 0.5rem; gap: 0.5rem; font-size: 0.75rem; }
    .divider { display: none; }
    .net-cell { flex-basis: 100%; justify-content: center; }
    .cell { gap: 0.25rem; }
    .cell-label { font-size: 0.625rem; }
    .label-full { display: none; }
    .label-short { display: inline; }
    .cell-val { font-size: 0.8125rem; }
    .cell-unit { display: none; } /* "Borrowed 1,500" without " icUSD" suffix on mobile */
    .caret { font-size: 0.8125rem; }
    .caret-full { display: none; }
    .caret-short { display: inline; }
    .health-label { display: none; } /* color alone carries meaning on mobile */
    .breakdown { padding: 0 0.75rem 0.5rem; gap: 0.375rem; }
    .pill { padding: 0.1875rem 0.5rem; font-size: 0.6875rem; }
  }
</style>
