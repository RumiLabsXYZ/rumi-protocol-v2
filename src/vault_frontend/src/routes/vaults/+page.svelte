<script lang="ts">
  import { onMount } from 'svelte';
  import { appDataStore, userVaults, isLoadingVaults } from '$lib/stores/appDataStore';
  import { walletStore, isConnected, principal } from '$lib/stores/wallet';
  import { permissionStore } from '$lib/stores/permissionStore';
  import VaultCard from '$lib/components/vault/VaultCard.svelte';
  import XrpWithdrawalClaims from '$lib/components/vault/XrpWithdrawalClaims.svelte';
  import XrpWithdrawalReceiptCard from '$lib/components/vault/XrpWithdrawalReceipt.svelte';
  import { getXrpWithdrawalReceipts, xrpWithdrawalReceiptRevision, type XrpWithdrawalReceipt } from '$lib/services/xrpWithdrawalReceipts';
  import { walletSessionGeneration } from '$lib/services/auth';
  import { isNativeXrpPrincipal } from '$lib/services/xrpPayoutHelpers';
  import XrplIcusdPanel from '$lib/components/vault/XrplIcusdPanel.svelte';
  import { isDevelopment, CANISTER_IDS } from '$lib/config';
  import { developerAccess } from '$lib/stores/developer';
  import { collateralStore } from '$lib/stores/collateralStore';
  import { LIQUIDATION_CR } from '$lib/protocol';
  import type { CollateralInfo } from '$lib/services/types';

  let icpPrice = 0;
  let expandedVaultId: number | null = null;
  let claimPanel: XrpWithdrawalClaims;
  const emptyClaimState = { sessionKey: '', busy: false, checkedOwner: false, outstandingIds: [] as string[] };
  let claimState = emptyClaimState;
  $: sessionKey = $isConnected && $principal ? `${$principal.toText()}:${$walletSessionGeneration}` : '';
  $: currentClaimState = claimState.sessionKey === sessionKey ? claimState : emptyClaimState;
  function claimStateChanged(event: CustomEvent<typeof emptyClaimState>) {
    if (event.detail.sessionKey === sessionKey) claimState = event.detail;
  }
  let claimsLink = false;
  let receipts: XrpWithdrawalReceipt[] = [];
  $: if ($xrpWithdrawalReceiptRevision >= 0) {
    receipts = $isConnected && $principal ? getXrpWithdrawalReceipts($principal.toText()) : [];
  }
  function updateClaimsLink() {
    claimsLink = window.location.hash === '#xrp-claims';
  }

  // Subscribe to collateral store so sort re-runs when configs load
  $: collateralState = $collateralStore;

  // XRPL icUSD (borrow into / repay from an XRPL wallet) is offered only for
  // native-XRP vaults; every other collateral keeps its existing UI untouched.
  let xrplFocusVaultId: number | null = null;
  let xrplSection: HTMLElement | null = null;

  function handleXrplRepay(e: CustomEvent<{ vaultId: number }>) {
    xrplFocusVaultId = e.detail.vaultId;
    xrplSection?.scrollIntoView?.({ behavior: 'smooth', block: 'start' });
  }

  function handleToggle(e: CustomEvent<{ vaultId: number }>) {
    expandedVaultId = expandedVaultId === e.detail.vaultId ? null : e.detail.vaultId;
  }

  $: canViewVaults = isDevelopment || $developerAccess || $isConnected
    || ($permissionStore.initialized && $permissionStore.canViewVaults);

  // Look up collateral info from the subscribed store state (reactive)
  function getInfoFromState(principalText: string): CollateralInfo | undefined {
    return collateralState.collaterals.find(c => c.principal === principalText);
  }

  $: xrpVaults = $userVaults.filter(
    (v) => getInfoFromState(v.collateralType || CANISTER_IDS.ICP_LEDGER)?.custodyKind === 'NativeXrp'
  );

  // Health score = CR / liquidation_ratio. A score of 1.0 means at liquidation threshold.
  // Sort by health score ascending so the most at-risk vaults appear first.
  $: sortedVaults = [...$userVaults].sort((a, b) => {
    const ctA = a.collateralType || CANISTER_IDS.ICP_LEDGER;
    const ctB = b.collateralType || CANISTER_IDS.ICP_LEDGER;
    const infoA = getInfoFromState(ctA);
    const infoB = getInfoFromState(ctB);
    const priceA = infoA?.price || (ctA === CANISTER_IDS.ICP_LEDGER ? icpPrice : 0);
    const priceB = infoB?.price || (ctB === CANISTER_IDS.ICP_LEDGER ? icpPrice : 0);
    const liqA = infoA?.liquidationCr ?? LIQUIDATION_CR;
    const liqB = infoB?.liquidationCr ?? LIQUIDATION_CR;
    const amountA = a.collateralAmount ?? a.icpMargin;
    const amountB = b.collateralAmount ?? b.icpMargin;
    const crA = a.borrowedIcusd > 0 && priceA > 0
      ? (amountA * priceA) / a.borrowedIcusd : Infinity;
    const crB = b.borrowedIcusd > 0 && priceB > 0
      ? (amountB * priceB) / b.borrowedIcusd : Infinity;
    const healthA = a.nicpRedemptionClaim ? Infinity : crA === Infinity ? Infinity : (liqA > 0 ? crA / liqA : Infinity);
    const healthB = b.nicpRedemptionClaim ? Infinity : crB === Infinity ? Infinity : (liqB > 0 ? crB / liqB : Infinity);
    if (healthA !== healthB) return healthA - healthB;
    return a.vaultId - b.vaultId;
  });

  // Auto-load on wallet connect
  $: if ($isConnected && $principal && !$isLoadingVaults) {
    loadUserVaults();
  }

  async function loadUserVaults() {
    if (!$principal) return;
    try {
      const protocolStatus = await appDataStore.fetchProtocolStatus();
      if (protocolStatus) icpPrice = protocolStatus.lastIcpRate;
      // Refresh per-collateral debt totals so each card's borrow "Max" reflects
      // the live debt-ceiling headroom.
      appDataStore.fetchCollateralTotals(true).catch(() => {});
      await appDataStore.fetchUserVaults($principal);
    } catch (error) {
      console.error('Error loading vaults:', error);
    }
  }

  onMount(() => {
    updateClaimsLink();
    window.addEventListener('hashchange', updateClaimsLink);
    // Load collateral configs for per-collateral vault info; cached, so cheap if already
    // fetched elsewhere.
    collateralStore.fetchSupportedCollateral().catch((e) => console.warn('collateral load failed', e));
    return () => window.removeEventListener('hashchange', updateClaimsLink);
  });
</script>

<svelte:head><title>Vaults | Rumi Protocol</title></svelte:head>

<div class="page-container">
  <div class="page-header">
    <h1 class="page-title">My Vaults</h1>
    {#if $isConnected}
      <button class="btn-secondary btn-compact" on:click={loadUserVaults}
        disabled={$isLoadingVaults}>
        {$isLoadingVaults ? 'Refreshing…' : 'Refresh'}
      </button>
    {/if}
  </div>

  {#if !canViewVaults}
    <div class="empty-state glass-card">
      <p class="empty-text">Connect your wallet to view vaults.</p>
    </div>
  {:else if !$isConnected}
    <div class="empty-state glass-card">
      <p class="empty-text">Connect your wallet to view your vaults.</p>
      <p class="empty-sub">Use the wallet button in the top right corner.</p>
    </div>
  {:else if $isLoadingVaults && $userVaults.length === 0}
    <div class="empty-state">
      <div class="spinner"></div>
    </div>
  {:else if $userVaults.length === 0}
    <div class="empty-state glass-card">
      <p class="empty-text">No vaults yet.</p>
      <a href="/" class="btn-primary">Create Your First Vault</a>
    </div>
  {:else}
    <div class="vault-list">
      {#each sortedVaults as vault (vault.vaultId)}
        <div class="vault-with-receipts" data-vault-id={vault.vaultId}>
          <VaultCard {vault} {icpPrice} {expandedVaultId} on:updated={loadUserVaults} on:toggle={handleToggle} on:xrplrepay={handleXrplRepay} />
          {#if vault.owner === $principal?.toText() && isNativeXrpPrincipal(vault.collateralType) && !currentClaimState.checkedOwner && !receipts.some(row => row.vaultId === vault.vaultId)}
            <button type="button" class="btn-secondary show-withdrawals" disabled={currentClaimState.busy}
              on:click={() => claimPanel.showVaultWithdrawals(vault.vaultId)}>Show XRP withdrawals</button>
          {/if}
          {#each receipts.filter(row => row.vaultId === vault.vaultId && vault.owner === $principal?.toText()) as receipt (receipt.claimId)}
            <XrpWithdrawalReceiptCard {receipt} busy={currentClaimState.busy} outstanding={currentClaimState.outstandingIds.includes(receipt.claimId)}
              resume={(row) => claimPanel.continueWithdrawal(row)} />
          {/each}
        </div>
      {/each}
    </div>
    {#if xrpVaults.length > 0}
      <section class="xrpl-icusd-section" id="xrpl-icusd" bind:this={xrplSection}>
        {#key $principal?.toText?.() ?? ''}
          <XrplIcusdPanel vaults={xrpVaults} focusVaultId={xrplFocusVaultId} />
        {/key}
      </section>
    {/if}
  {/if}

  {#if $isConnected && $principal}
    {#key sessionKey}
      <XrpWithdrawalClaims owner={$principal.toText()} {receipts} listedVaultIds={sortedVaults.filter(v => v.owner === $principal?.toText()).map(v => v.vaultId)}
        bind:this={claimPanel} {sessionKey} on:claimstate={claimStateChanged} />
    {/key}
  {:else if claimsLink}
    <section class="glass-card signed-out-claims" id="xrp-claims">
      <h2>XRP withdrawal receipts</h2>
      <p>Connect the same wallet you used to withdraw your XRP to see your claim and continue the withdrawal.</p>
    </section>
  {/if}
</div>

<style>
  .page-container { max-width: 800px; margin: 0 auto; }
  .xrpl-icusd-section { margin-top: 1.5rem; }
  .show-withdrawals { justify-self: start; }
  .vault-with-receipts { display: grid; gap: .3rem; }
  .signed-out-claims { padding: 1rem; margin-bottom: 1rem; }
  .signed-out-claims h2 { font-size: 1rem; margin: 0 0 .5rem; }
  .page-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 1.25rem;
  }
  .btn-compact {
    padding: 0.375rem 0.875rem;
    font-size: 0.75rem;
  }

  .vault-list {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }

  .empty-state {
    text-align: center;
    padding: 3rem 1.5rem;
  }
  .empty-text {
    font-size: 0.9375rem;
    color: var(--rumi-text-secondary);
    margin-bottom: 0.75rem;
  }
  .empty-sub {
    font-size: 0.8125rem;
    color: var(--rumi-text-muted);
  }

  .spinner {
    width: 1.5rem;
    height: 1.5rem;
    border: 2px solid var(--rumi-border-hover);
    border-top-color: var(--rumi-action);
    border-radius: 50%;
    animation: spin 0.8s linear infinite;
    margin: 0 auto;
  }
  @keyframes spin { to { transform: rotate(360deg); } }
</style>
