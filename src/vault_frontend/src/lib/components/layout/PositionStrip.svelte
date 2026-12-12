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

  let infoOpen = false;
  let infoAnchor: HTMLElement;
  let infoTrigger: HTMLButtonElement;
  function closeForSession(_owner: string | null, _session: number) { infoOpen = false; }
  $: closeForSession($isConnected ? $principal?.toText() ?? null : null, $walletSessionGeneration);
  function dismissOutside(event: Event) {
    if (infoOpen && event.target instanceof Node && !infoAnchor?.contains(event.target)) infoOpen = false;
  }
  function dismissWithEscape(event: KeyboardEvent) {
    if (infoOpen && event.key === 'Escape') {
      event.preventDefault();
      infoOpen = false;
      infoTrigger?.focus();
    }
  }

  onMount(() => {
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
  $: vaultValuesReady = vaultReady && !vaultLoading && !$isLoadingVaults;
  $: netValue = vaultValuesReady ? netPositionValue(summary, poolValue, directValue) : null;
  $: vaultEquity = vaultValuesReady && !summary.hasAnyMissingPrice ? summary.totalCollateralUsd - summary.totalBorrowed : null;

  function toggleInfo() {
    infoOpen = !infoOpen;
    if (infoOpen) void loadPools($principal);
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
  const fmtCr = (cr: number) => Number.isFinite(cr) ? `${Math.round(cr * 100)}%` : '—';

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

<svelte:window on:click={dismissOutside} on:focusin={dismissOutside} on:keydown={dismissWithEscape} />

<div class="strip-outer" bind:clientHeight={stripHeight}>
  {#if !$isConnected || !canView}
    <!-- Keep the fixed header height at zero when disconnected. -->
  {:else if showSkeleton}
    <div class="strip skeleton" aria-hidden="true"><span></span><span></span><span></span></div>
  {:else}
    <section class="strip-wrapper" aria-label="Position summary">
      <div class="strip">
        <div class="cell net-cell" bind:this={infoAnchor}>
          <span class="cell-label net-label">Net Position</span>
          <strong class="net-value" aria-live="polite">{netValue === null ? '—' : fmtUsd(netValue)}</strong>
          <button type="button" class="info-trigger" aria-label="Net position details" aria-expanded={infoOpen} aria-controls="position-details" aria-haspopup="dialog" bind:this={infoTrigger} on:click={toggleInfo}>
            <svg viewBox="0 0 20 20" width="17" height="17" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><circle cx="10" cy="10" r="7.5" /><path d="M10 9v5M10 5.5v1" /></svg>
          </button>
          {#if infoOpen}
            <div class="position-info" id="position-details" role="dialog" aria-label="Net position details">
              <dl>
                <div><dt>Vault equity</dt><dd>{vaultEquity === null ? '—' : fmtUsd(vaultEquity)}</dd></div>
                <div><dt>Stability Pool</dt><dd>{poolValue === null ? '—' : fmtUsd(poolValue)}</dd></div>
                <div><dt>3USD in wallet</dt><dd>{directValue === null ? '—' : fmtUsd(directValue)}</dd></div>
              </dl>
            </div>
          {/if}
        </div>
        <span class="divider" aria-hidden="true"></span>
        <span class="cell supporting-cell"><span class="cell-label">Collateral</span><span class="cell-val">{!vaultValuesReady ? '—' : `${summary.hasAnyMissingPrice ? '≈' : ''}${fmtUsd(summary.totalCollateralUsd)}`}</span></span>
        <span class="cell supporting-cell"><span class="cell-label">Borrowed</span><span class="cell-val">{vaultValuesReady ? fmtIcusd(summary.totalBorrowed) : '—'}<span class="cell-unit"> icUSD</span></span></span>
        <span class="cell cr-cell"><span class="cell-label">Overall CR</span><span class="cell-val">{vaultValuesReady && !summary.hasAnyMissingPrice ? fmtCr(summary.overallCr) : '—'}</span>
          {#if vaultValuesReady && !summary.hasAnyMissingPrice && summary.healthTier !== 'unknown'}<span class="health-label health-{summary.healthTier}">{healthLabel(summary.healthTier)}</span>{/if}
        </span>
        {#if poolError || vaultError}
          <button class="refresh-position" type="button" aria-label="Refresh position" title="Refresh position" on:click={refreshPosition}><svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="M16 8a6 6 0 1 0 0 4M16 3v5h-5" /></svg></button>
        {/if}
      </div>
    </section>
  {/if}
</div>

<style>
  .strip-outer { position:fixed;top:calc(3.5rem + var(--rumi-xrp-recovery-height, 0px));left:0;right:0;z-index:98; }
  .strip-outer:not(:empty) { background:var(--rumi-bg-surface1);border-bottom:1px solid var(--rumi-border); }
  .strip-wrapper { background:linear-gradient(180deg,rgba(167,139,250,.05),rgba(52,211,153,.02)); }
  .strip { display:flex;flex-wrap:wrap;align-items:center;justify-content:center;gap:.25rem 1.5rem;padding:.3125rem 1rem;box-sizing:border-box;min-height:3.375rem; }
  .cell { display:inline-flex;align-items:baseline;gap:.5rem;min-width:0; }
  .cell-label { color:var(--rumi-text-muted);font-size:.625rem;text-transform:uppercase;letter-spacing:.065em;white-space:nowrap; }
  .cell-val { color:var(--rumi-text-secondary);font-size:.8125rem;font-weight:500;font-variant-numeric:tabular-nums;overflow-wrap:anywhere; }
  .net-cell { position:relative;align-items:center;gap:.5rem; }
  .net-label { color:var(--rumi-action-bright);font-weight:650; }
  .net-value { color:var(--rumi-text-primary);font-size:1.375rem;font-weight:750;letter-spacing:-.025em;line-height:1.2;font-variant-numeric:tabular-nums;overflow-wrap:anywhere;min-width:0; }
  .cell-unit { color:var(--rumi-text-muted);font-size:.6875rem; }
  .divider { height:1.375rem;width:1px;background:var(--rumi-border); }
  .info-trigger,.refresh-position { display:inline-flex;align-items:center;justify-content:center;flex-shrink:0;min-width:2rem;min-height:2.75rem;padding:0;border:0;background:none;color:var(--rumi-text-muted);cursor:pointer; }
  .info-trigger:hover,.refresh-position:hover { color:var(--rumi-text-primary); }
  .info-trigger:focus-visible,.refresh-position:focus-visible { outline:2px solid var(--rumi-action);outline-offset:2px;border-radius:.25rem; }
  .position-info { position:absolute;top:calc(100% + .375rem);left:0;z-index:1;width:min(18.125rem,calc(100vw - 2rem));box-sizing:border-box;padding:.75rem 1.125rem;border:1px solid var(--rumi-border-accent);border-radius:.875rem;background:var(--rumi-bg-surface2,#1a1d30);box-shadow:0 .75rem 1.875rem #0008; }
  .position-info dl { margin:0; }
  .position-info dl>div { display:flex;justify-content:space-between;align-items:baseline;gap:1rem;padding:.5rem 0; }
  .position-info dt { color:var(--rumi-text-secondary);font-size:.8125rem; }
  .position-info dd { margin:0;color:var(--rumi-text-primary);font-size:.8125rem;font-weight:650;overflow-wrap:anywhere;text-align:right;font-variant-numeric:tabular-nums; }
  .health-label { font-size:.6875rem;white-space:nowrap;border-radius:1rem;padding:.25rem .5rem; }
  .health-safe { color:var(--rumi-safe);background:rgba(52,211,153,.08); }
  .health-caution { color:#d9a53c;background:rgba(217,165,60,.1); }
  .health-danger { color:var(--rumi-danger);background:rgba(250,112,150,.1); }
  .health-no-debt { color:var(--rumi-text-secondary); }
  .skeleton span { width:7rem;height:1rem;border-radius:.25rem;background:rgba(255,255,255,.05); }
  @media(max-width:820px) {
    .strip { display:grid;grid-template-columns:minmax(0,1fr) minmax(0,1fr);gap:.375rem .75rem;padding:.3125rem .75rem .625rem; }
    .net-cell { grid-column:1/-1;justify-content:center; }
    .divider { display:none; }
    .supporting-cell { justify-content:center;gap:.375rem; }
    .cr-cell { grid-column:1/-1;justify-content:center;flex-wrap:wrap; }
    .refresh-position { position:absolute;right:.5rem;top:.3125rem;min-width:1.5rem; }
    .net-cell:has(~ .refresh-position) { padding-inline:1.5rem; }
    .cell-label { font-size:.5625rem; }
    .cell-val { font-size:.75rem; }
    .cell-unit { display:none; }
    .position-info { left:50%;transform:translateX(-50%); }
  }
</style>
