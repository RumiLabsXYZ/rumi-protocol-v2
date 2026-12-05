<script lang="ts">
  import { createEventDispatcher, onDestroy } from 'svelte';
  import { walletStore } from '../../stores/wallet';
  import { ammService, AMM_SWAP_V2_READY, AMM_TOKENS, parseTokenAmount, formatTokenAmount, type AmmToken } from '../../services/ammService';
  import type { AmmOperation } from '../../services/ammOperationStore';
  import {
    resolveRoute, executeRoute, preWarmOisySigner, preWarmOisyFees,
    checkIcpswapUnusedBalances, recoverIcpswapBalance, preWarmRecovery,
    AMM1_ROUTING_PAUSED, type SwapRoute, type IcpswapUnusedBalance,
  } from '../../services/swapRouter';
  import { fetchLedgerFee, getCachedLedgerFee } from '../../services/ledgerFeeService';
  import { CANISTER_IDS } from '../../config';
  import {
    callWithOisyFalseNegativeGuard,
    isOisyLandedSentinel,
    isOisyArrFalseNegative,
  } from '../../services/protocol/oisyResilience';
  import { TokenService } from '../../services/tokenService';
  import { walletSessionGeneration } from '../../services/auth';
  import { quoteSwapPriceImpact, formatSwapPriceImpact, swapPriceImpactWarning } from './swapPriceImpact';
  import { routeVenueLabel } from './routePresentation';
  import { get } from 'svelte/store';
  import OisyAccountCheck from './OisyAccountCheck.svelte';

  // The 3USD/ICP market is temporarily paused. Keep 3USD in AMM_TOKENS for
  // balances and liquidity-position handling, but do not offer it in swaps.
  const SWAP_TOKENS = AMM_TOKENS.filter((token) => !AMM1_ROUTING_PAUSED || !token.is3USD);

  function ammTokenRef(token: AmmToken) {
    return { ledgerId: token.ledgerId, decimals: token.decimals, symbol: token.symbol };
  }

  const dispatch = createEventDispatcher();

  let fromIdx = 0; // Index into SWAP_TOKENS
  let toIdx = 1;
  let amount = '';
  let loading = false;
  let quoting = false;
  let error = '';
  let notice = '';
  let currentRoute: SwapRoute | null = null;
  let priceImpactValue: number | null = null;
  let quoteGeneration = 0;
  let destroyed = false;
  onDestroy(() => { destroyed = true; quoteGeneration++; if (quoteTimer) clearTimeout(quoteTimer); });
  let slippageBps = 50;
  let showSlippage = false;
  // User-picked venue (RouteOption id); null = router default (best quote).
  let venueOverride: string | null = null;
  let showVenuePicker = false;
  let showFromDropdown = false;
  let showToDropdown = false;

  let quoteTimer: ReturnType<typeof setTimeout> | null = null;

  // ICPswap unused-deposit recovery state
  let unusedBalances: IcpswapUnusedBalance[] = [];
  let recovering = false;
  let recoveryMessage = '';
  let heldAmmOperations: AmmOperation[] = [];
  let ammStatusLoading = '';
  let ammStatusMessage = '';

  // Pre-quote snapshot of destination-token balance.
  //
  // The Oisy `_arr` false-negative verifier needs the destination balance
  // BEFORE the swap to compare against the balance AFTER. We must NOT await
  // this query inside the click handler — it burns the browser's user-gesture
  // window and trips Oisy's "Signer window should not be opened outside of
  // click handler" guard.
  //
  // Captured during `fetchQuote()` (already an async context, no popup gate
  // yet). Reset on token-switch / form-clear so a stale snapshot never
  // carries across a different `toToken`.
  let beforeToBalanceSnapshot: bigint | null = null;

  $: isConnected = $walletStore.isConnected;
  $: if ($walletStore.principal) heldAmmOperations = ammService.getHeldOperations();
  $: fromToken = SWAP_TOKENS[fromIdx];
  $: toToken = SWAP_TOKENS[toIdx];
  $: multiHopRecoveryHold = currentRoute?.type === 'stable_to_icp' || currentRoute?.type === 'icp_to_stable';

  // Wallet balance for "from" token
  $: walletBalance = (() => {
    if (!$walletStore.tokenBalances) return 0n;
    const key = fromToken.balanceKey;
    if (!key) return 0n;
    return $walletStore.tokenBalances[key]?.raw ?? 0n;
  })();

  $: walletBalanceFormatted = formatTokenAmount(walletBalance, fromToken.decimals);

  // Check ICPswap pools for stuck deposits when wallet connects
  $: if (isConnected && $walletStore.principal) {
    checkIcpswapUnusedBalances($walletStore.principal).then(res => {
      unusedBalances = res;
      // Pre-warm signer agent + fee cache so the Recover button's
      // click handler stays synchronous (required by Oisy signer-web)
      if (res.length > 0) preWarmRecovery(res).catch(() => {});
    }).catch(() => {});
  }

  function formatE8s(amount: bigint, decimals: number): string {
    const divisor = 10 ** decimals;
    return (Number(amount) / divisor).toFixed(4);
  }

  async function handleRecover(balance: IcpswapUnusedBalance) {
    recovering = true;
    recoveryMessage = '';
    error = '';
    try {
      const result = await recoverIcpswapBalance(balance);
      const parts: string[] = [];
      if (result.token0Recovered > 0n) parts.push(`${formatE8s(result.token0Recovered, balance.token0.decimals)} ${balance.token0.symbol}`);
      if (result.token1Recovered > 0n) parts.push(`${formatE8s(result.token1Recovered, balance.token1.decimals)} ${balance.token1.symbol}`);
      recoveryMessage = parts.length > 0
        ? `Recovered ${parts.join(' and ')} from ${balance.poolLabel}`
        : 'Recovery submitted (check your balances)';
      // Re-check balances
      if ($walletStore.principal) {
        unusedBalances = await checkIcpswapUnusedBalances($walletStore.principal).catch(() => []);
      }
      // Skip TokenService's 30s cache — recovery moves real funds and the user
      // is staring at the balance to confirm it.
      walletStore.refreshBalance({ skipCache: true });
    } catch (err: any) {
      error = `Recovery failed: ${err.message}`;
    } finally {
      recovering = false;
      // Always re-check unused balances so the banner updates even after
      // partial success or _arr false-negatives
      if ($walletStore.principal) {
        unusedBalances = await checkIcpswapUnusedBalances($walletStore.principal).catch(() => []);
        if (unusedBalances.length > 0) preWarmRecovery(unusedBalances).catch(() => {});
      }
      walletStore.refreshBalance({ skipCache: true });
    }
  }

  async function checkAmmOperation(requestId: number[]) {
    ammStatusLoading = requestId.join(',');
    ammStatusMessage = '';
    try {
      const status = await ammService.checkOperation(requestId);
      ammStatusMessage = JSON.stringify(status, (_key, value) => typeof value === 'bigint' ? value.toString() : value);
      heldAmmOperations = ammService.getHeldOperations();
    } catch (err: any) {
      ammStatusMessage = err.message || 'Status check failed';
    } finally {
      ammStatusLoading = '';
    }
  }

  // Warm the live ledger-fee cache for the selected `from` token so MAX and
  // validation use the freshest value. Audit ICRC-005 (frontend half).
  $: void fetchLedgerFee(ammTokenRef(fromToken));

  // Formatted output
  $: outputFormatted = currentRoute
    ? formatTokenAmount(currentRoute.estimatedOutput, toToken.decimals)
    : '';

  // Effective rate
  $: effectiveRate = (() => {
    if (!currentRoute || !amount || parseFloat(amount) <= 0) return null;
    const inputValue = parseFloat(amount);
    const outputValue = Number(currentRoute.estimatedOutput) / Math.pow(10, toToken.decimals);
    return (outputValue / inputValue).toFixed(6);
  })();

  $: priceImpact = formatSwapPriceImpact(priceImpactValue);
  // Favorable execution is not an adverse-impact warning or confirmation.
  $: impactLevel = swapPriceImpactWarning(priceImpactValue);

  $: routeVenue = currentRoute ? routeVenueLabel(currentRoute) : null;

  // Bind route, comparison and balance snapshot to one form/wallet generation.
  $: scheduleQuote(amount, fromToken, toToken, venueOverride,
    $walletStore.principal?.toText() ?? null, $walletSessionGeneration, $walletStore.isConnected);

  function scheduleQuote(value: string | number, from: AmmToken, to: AmmToken,
    venue: string | null, _owner: string | null, _session: number, _connected: boolean) {
    const generation = ++quoteGeneration;
    if (quoteTimer) clearTimeout(quoteTimer);
    currentRoute = null;
    priceImpactValue = null;
    beforeToBalanceSnapshot = null;
    quoting = false;
    if (Number(value) > 0) {
      quoteTimer = setTimeout(() => fetchQuote(generation, String(value), from, to, venue), 400);
    }
  }

  async function fetchQuote(generation: number, value: string, from: AmmToken, to: AmmToken, venue: string | null) {
    const isCurrent = () => !destroyed && generation === quoteGeneration;
    if (!isCurrent()) return;
    try {
      quoting = true;
      error = '';
      const amountRaw = parseTokenAmount(value, from.decimals);
      const walletState = get(walletStore);
      // Preserve existing pre-warm behavior outside the signing click path.
      const [route, , , snapshot] = await Promise.all([
        resolveRoute(from, to, amountRaw, { venue: venue ?? undefined }),
        preWarmOisySigner(),
        preWarmOisyFees(),
        walletState.principal
          ? TokenService.getTokenBalance(to.ledgerId, walletState.principal, { skipCache: true }).catch(() => null)
          : Promise.resolve(null),
      ]);
      if (!isCurrent()) return;
      const impact = await quoteSwapPriceImpact(from, to, amountRaw, route, resolveRoute);
      if (!isCurrent()) return;
      currentRoute = route;
      priceImpactValue = impact;
      beforeToBalanceSnapshot = snapshot as bigint | null;
    } catch (err: any) {
      if (!isCurrent()) return;
      currentRoute = null;
      priceImpactValue = null;
      beforeToBalanceSnapshot = null;
      error = `Quote failed: ${err.message}`;
      console.warn('Quote failed:', err.message, err);
    } finally {
      if (isCurrent()) quoting = false;
    }
  }

  function flipTokens() {
    const tmp = fromIdx;
    fromIdx = toIdx;
    toIdx = tmp;
    amount = '';
    venueOverride = null;
    showVenuePicker = false;
    currentRoute = null;
    beforeToBalanceSnapshot = null;
    error = '';
  }

  function selectFrom(index: number) {
    if (index === toIdx) toIdx = fromIdx;
    fromIdx = index;
    showFromDropdown = false;
    amount = '';
    venueOverride = null;
    showVenuePicker = false;
    currentRoute = null;
    beforeToBalanceSnapshot = null;
    error = '';
  }

  function selectTo(index: number) {
    if (index === fromIdx) fromIdx = toIdx;
    toIdx = index;
    showToDropdown = false;
    venueOverride = null;
    showVenuePicker = false;
    currentRoute = null;
    beforeToBalanceSnapshot = null;
    error = '';
  }

  function setMax() {
    const totalFees = getCachedLedgerFee(ammTokenRef(fromToken)) * 2n;
    const adjusted = walletBalance > totalFees ? walletBalance - totalFees : 0n;
    const divisor = Math.pow(10, fromToken.decimals);
    amount = (Number(adjusted) / divisor).toFixed(fromToken.decimals);
  }

  function pickVenue(id: string) {
    showVenuePicker = false;
    if (id === currentRoute?.selectedVenue) return;
    venueOverride = id;
    currentRoute = null;

  }

  function setSlippage(bps: number) {
    slippageBps = bps;
  }

  async function handleSwap() {
    if (!amount || parseFloat(amount) <= 0) {
      error = 'Enter a valid amount';
      return;
    }
    if (!currentRoute) {
      error = 'Waiting for quote';
      return;
    }

    // Red warning gate at 5%
    if (impactLevel === 'danger') {
      const confirmed = confirm(`Price impact is ${priceImpact}%. Are you sure you want to proceed?`);
      if (!confirmed) return;
    }

    try {
      loading = true;
      error = '';
      notice = '';
      const amountRaw = parseTokenAmount(String(amount), fromToken.decimals);

      // Pre-flight balance check using the cached live fee. The reactive
      // `void fetchLedgerFee(...)` above and `preWarmOisyFees()` keep this
      // warm; awaiting here would burn the click-handler gesture window
      // and trip Oisy's "Signer window should not be opened outside of click
      // handler" guard. Backend ledgers also enforce the balance check.
      const liveFee = getCachedLedgerFee(ammTokenRef(fromToken));
      const totalFees = liveFee * 2n;
      if (amountRaw + totalFees > walletBalance) {
        error = 'Insufficient balance (amount + fees)';
        return;
      }

      // Oisy false-negative resilience: read the pre-swap destination
      // balance synchronously from the snapshot captured during fetchQuote().
      // Awaiting a balance query here would burn the gesture window — the
      // verifier compares against this snapshot if Oisy returns its `_arr`
      // error.
      const walletState = get(walletStore);
      const beforeToBalance = beforeToBalanceSnapshot;

      const swapResult = await callWithOisyFalseNegativeGuard(
        () => executeRoute(currentRoute!, fromToken, toToken, amountRaw, slippageBps),
        async () => {
          if (beforeToBalance === null || !walletState.principal) return false;
          const after = await TokenService.getTokenBalance(
            toToken.ledgerId, walletState.principal, { skipCache: true }
          ).catch(() => null);
          if (after === null) return false;
          // Destination balance should grow by at least 50% of the
          // route's quoted output (slippage + ledger fees can shave it).
          const minDelta = (currentRoute!.estimatedOutput * 50n) / 100n;
          return after - beforeToBalance >= minDelta;
        },
        `swap ${fromToken.symbol} -> ${toToken.symbol} amount=${amountRaw}`
      );
      const oisyResilient = isOisyLandedSentinel(swapResult);
      dispatch('success', { action: 'swap', oisyResilient });
      if (oisyResilient) {
        error = '';
        notice = 'Swap confirmed on-chain. (Wallet returned an error but the operation succeeded.)';
      }
      amount = '';
      currentRoute = null;
    } catch (err: any) {
      // If the Oisy _arr false-negative fired but the outer verifier didn't
      // confirm the swap landed, funds may be stuck in an ICPswap pool.
      // Auto-check and surface the recovery banner immediately.
      if (isOisyArrFalseNegative(err) && $walletStore.principal) {
        const stuck = await checkIcpswapUnusedBalances($walletStore.principal).catch(() => []);
        if (stuck.length > 0) {
          unusedBalances = stuck;
          preWarmRecovery(stuck).catch(() => {});
          error = '';
          notice = 'Swap was interrupted by a wallet error, but your funds are safe. Use the Recover button above to retrieve them.';
        } else {
          error = err.message || 'Swap failed';
        }
      } else {
        error = err.message || 'Swap failed';
      }
    } finally {
      loading = false;
      heldAmmOperations = ammService.getHeldOperations();
      // Always refresh wallet balances and check for stuck deposits after swap.
      // skipCache bypasses TokenService's 30s cache so the destination balance
      // reflects the just-completed swap immediately instead of showing the
      // pre-swap value until the cache expires.
      walletStore.refreshBalance({ skipCache: true });
      if ($walletStore.principal) {
        const stuck = await checkIcpswapUnusedBalances($walletStore.principal).catch(() => []);
        if (stuck.length > 0) {
          unusedBalances = stuck;
          preWarmRecovery(stuck).catch(() => {});
        } else if (!error) {
          unusedBalances = [];
        }
      }
    }
  }

  function closeDropdowns() {
    showFromDropdown = false;
    showToDropdown = false;
  }
</script>

<svelte:window on:click={closeDropdowns} />

<div class="swap-panel">
  {#if !isConnected}
    <div class="connect-gate">
      <div class="gate-icon">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">
          <path d="M17 1l4 4-4 4"/>
          <path d="M3 11V9a4 4 0 0 1 4-4h14"/>
          <path d="M7 23l-4-4 4-4"/>
          <path d="M21 13v2a4 4 0 0 1-4 4H3"/>
        </svg>
      </div>
      <p class="gate-text">Connect your wallet to swap tokens</p>
    </div>
  {:else}
    <!-- ICPswap stuck deposit recovery banner -->
    {#each unusedBalances as balance}
      <div class="recovery-banner">
        <div class="recovery-icon">&#9888;</div>
        <div class="recovery-info">
          <div class="recovery-title">Recoverable funds on {balance.poolLabel}</div>
          <div class="recovery-amounts">
            {#if balance.token0.amount > 100_000n}
              <span>{formatE8s(balance.token0.amount, balance.token0.decimals)} {balance.token0.symbol}</span>
            {/if}
            {#if balance.token0.amount > 100_000n && balance.token1.amount > 100_000n}
              <span class="recovery-sep">+</span>
            {/if}
            {#if balance.token1.amount > 100_000n}
              <span>{formatE8s(balance.token1.amount, balance.token1.decimals)} {balance.token1.symbol}</span>
            {/if}
          </div>
        </div>
        <button
          class="recovery-btn"
          disabled={recovering}
          on:click={() => handleRecover(balance)}
        >
          {recovering ? 'Recovering...' : 'Recover'}
        </button>
      </div>
    {/each}

    {#if recoveryMessage}
      <div class="notice-bar">{recoveryMessage}</div>
    {/if}

    <!-- FROM section -->
    <div class="section-label">From</div>
    <div class="balance-row">
      <span class="balance-label">Available</span>
      <span class="balance-value">
        {walletBalanceFormatted}
        <span class="balance-symbol">{fromToken.symbol}</span>
      </span>
    </div>
    <div class="input-wrapper">
      <input
        type="number"
        step="any"
        min="0"
        placeholder="0.00"
        bind:value={amount}
        disabled={loading}
        class="amount-input"
        class:has-value={amount && parseFloat(amount) > 0}
      />
      <div class="input-actions">
        <button class="token-selector"
          on:click|stopPropagation={() => { showFromDropdown = !showFromDropdown; showToDropdown = false; }}>
          <span class="token-dot" style="background:{fromToken.color}"></span>
          {fromToken.symbol}
          <svg class="token-chevron" width="10" height="6" viewBox="0 0 10 6" fill="none">
            <path d="M1 1l4 4 4-4" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
          </svg>
        </button>
        <button class="max-btn" on:click={setMax} disabled={loading}>MAX</button>
      </div>

      {#if showFromDropdown}
        <div class="token-dropdown" on:click|stopPropagation>
          {#each SWAP_TOKENS as token, i}
            <button class="token-option" class:token-option-active={fromIdx === i}
              on:click={() => selectFrom(i)}>
              <span class="token-dot" style="background:{token.color}"></span>
              {token.symbol}
            </button>
          {/each}
        </div>
      {/if}
    </div>

    <!-- Flip button -->
    <div class="flip-row">
      <button class="flip-btn" on:click={flipTokens} disabled={loading} title="Swap direction">
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
          <path d="M7 16V4M7 4L3 8M7 4l4 4"/>
          <path d="M17 8v12m0 0l4-4m-4 4l-4-4"/>
        </svg>
      </button>
    </div>

    <!-- TO section -->
    <div class="section-label">To (estimated)</div>
    <div class="input-wrapper">
      <div class="output-display" class:has-value={currentRoute !== null}>
        {#if quoting}
          <span class="quoting-text">Fetching quote…</span>
        {:else if currentRoute !== null}
          {outputFormatted}
        {:else}
          <span class="placeholder-text">0.00</span>
        {/if}
      </div>
      <div class="input-actions">
        <button class="token-selector"
          on:click|stopPropagation={() => { showToDropdown = !showToDropdown; showFromDropdown = false; }}>
          <span class="token-dot" style="background:{toToken.color}"></span>
          {toToken.symbol}
          <svg class="token-chevron" width="10" height="6" viewBox="0 0 10 6" fill="none">
            <path d="M1 1l4 4 4-4" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
          </svg>
        </button>
      </div>

      {#if showToDropdown}
        <div class="token-dropdown" on:click|stopPropagation>
          {#each SWAP_TOKENS as token, i}
            <button class="token-option" class:token-option-active={toIdx === i}
              on:click={() => selectTo(i)}>
              <span class="token-dot" style="background:{token.color}"></span>
              {token.symbol}
            </button>
          {/each}
        </div>
      {/if}
    </div>

    <!-- Rate & impact info -->
    {#if effectiveRate !== null}
      <div class="info-rows">
        <div class="info-row">
          <span class="info-label">Rate</span>
          <span class="info-value">1 {fromToken.symbol} = {effectiveRate} {toToken.symbol}</span>
        </div>
        <div class="info-row">
          <span class="info-label">Swap fee</span>
          <span class="info-value">{currentRoute?.feeDisplay ?? '—'}</span>
        </div>
        <div class="info-row">
            <span class="info-label" title={currentRoute?.type === 'three_pool_swap' ? 'Compared with a small quote on the same route, excluding swap and transfer fees.' : 'Compared with a small quote on the same route, excluding transfer fees.'}>Price impact</span>
            <span class="info-value"
              class:impact-warn={impactLevel === 'warn'}
              class:impact-danger={impactLevel === 'danger'}
              class:impact-favorable={priceImpactValue !== null && priceImpactValue < 0}>{priceImpact === null ? 'Unavailable' : `${priceImpact}%`}</span>
          </div>
        {#if currentRoute && routeVenue}
          <div class="info-row">
            <span class="info-label">Route</span>
            <span class="route-cell">
              <span class="info-value route-path">{currentRoute.pathDisplay}</span>
              {#if currentRoute.alternatives && currentRoute.alternatives.length > 1}
                <button class="provider-pill provider-pill-btn" disabled={loading}
                  on:click|stopPropagation={() => { showVenuePicker = !showVenuePicker; }}
                  title="Choose a different venue">
                  {routeVenue}
                  <svg class="token-chevron" width="8" height="5" viewBox="0 0 10 6" fill="none">
                    <path d="M1 1l4 4 4-4" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
                  </svg>
                </button>
              {:else}
                <span class="provider-pill">{routeVenue}</span>
              {/if}
            </span>
          </div>
          {#if showVenuePicker && currentRoute.alternatives}
            <div class="venue-picker">
              {#each currentRoute.alternatives as opt}
                {@const best = currentRoute.alternatives.every(o => opt.estimatedOutput >= o.estimatedOutput)}
                <button class="venue-option" class:active={opt.id === currentRoute.selectedVenue}
                  on:click|stopPropagation={() => pickVenue(opt.id)}>
                  <span>{opt.label}{#if best} <span class="venue-best">best</span>{/if}</span>
                  <span class="venue-out">{formatTokenAmount(opt.estimatedOutput, toToken.decimals)} {toToken.symbol}</span>
                </button>
              {/each}
            </div>
          {/if}
        {/if}
        <div class="info-row">
          <span class="info-label">Slippage tolerance</span>
          <button class="slippage-toggle" on:click|stopPropagation={() => { showSlippage = !showSlippage; }}>
            {(slippageBps / 100).toFixed(1)}%
            <svg class="token-chevron" width="8" height="5" viewBox="0 0 10 6" fill="none">
              <path d="M1 1l4 4 4-4" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
            </svg>
          </button>
        </div>
      </div>
    {/if}

    {#if showSlippage}
      <div class="slippage-bar">
        <button class="slip-btn" class:active={slippageBps === 10} on:click={() => setSlippage(10)}>0.1%</button>
        <button class="slip-btn" class:active={slippageBps === 50} on:click={() => setSlippage(50)}>0.5%</button>
        <button class="slip-btn" class:active={slippageBps === 100} on:click={() => setSlippage(100)}>1%</button>
      </div>
    {/if}

    <!-- Swap button -->
    <button
      class="submit-btn"
      on:click={handleSwap}
      disabled={loading || !amount || parseFloat(amount) <= 0 || currentRoute === null || multiHopRecoveryHold || (currentRoute?.type === 'amm_swap' && !AMM_SWAP_V2_READY)}
    >
      {#if loading}
        <span class="spinner"></span>
        Swapping…
      {:else}
        Swap {fromToken.symbol} → {toToken.symbol}
      {/if}
    </button>

    {#if multiHopRecoveryHold}
      <div class="notice-bar" role="status">
        This two-canister route is temporarily unavailable while durable recovery for both legs is completed. No funds have been submitted.
      </div>
    {/if}
    {#if currentRoute?.type === 'amm_swap' && !AMM_SWAP_V2_READY}
      <div class="notice-bar" role="status">
        Direct AMM swaps are temporarily unavailable until durable request-receipt support is ready. No approval or AMM mutation will be started.
      </div>
    {/if}

    {#if error}
      <div class="error-bar">
        <svg viewBox="0 0 16 16" fill="currentColor" width="14" height="14">
          <path d="M8 1a7 7 0 1 0 0 14A7 7 0 0 0 8 1zm0 10.5a.75.75 0 1 1 0-1.5.75.75 0 0 1 0 1.5zM8.75 8a.75.75 0 0 1-1.5 0V5a.75.75 0 0 1 1.5 0v3z"/>
        </svg>
        {error}
      </div>
    {/if}
    <!-- Optional collapsed wallet help; account inspection still requires its own click. -->
    <OisyAccountCheck />
    {#if notice}
      <div class="notice-bar">{notice}</div>
    {/if}
    {#if heldAmmOperations.length > 0}
      <div class="notice-bar" role="status">
        <strong>AMM operation held for recovery.</strong> Keep its request ID; do not start a replacement swap for that pool.
        {#each heldAmmOperations as operation}
          <p>{operation.state === 'prepared'
            ? 'The request is saved, but no approval or AMM call started. Retry only this exact request when the request-receipt endpoint is available.'
            : operation.state === 'unavailable'
              ? operation.message
              : 'Approval or dispatch may have started. Check status before taking another action.'}</p>
          <div class="amm-held-row">
            <span>{operation.request.operation === 'swap' ? 'Swap' : 'Add liquidity'} · {operation.poolId} · ID {operation.requestId.map((byte) => byte.toString(16).padStart(2, '0')).join('')}</span>
            <button type="button" disabled={ammStatusLoading === operation.requestId.join(',')} on:click={() => checkAmmOperation(operation.requestId)}>
              {ammStatusLoading === operation.requestId.join(',') ? 'Checking…' : 'Check status'}
            </button>
          </div>
          {#if ammStatusMessage}<pre>{ammStatusMessage}</pre>{/if}
        {/each}
      </div>
    {/if}
  {/if}
</div>

<style>
  .swap-panel {
    width: 100%;
  }

  /* ── Section labels ── */
  .section-label {
    font-size: 0.75rem;
    font-weight: 500;
    color: var(--rumi-text-muted);
    margin-bottom: 0.5rem;
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }

  /* ── Connect gate ── */
  .connect-gate {
    text-align: center;
    padding: 2.5rem 1rem;
  }

  .gate-icon {
    width: 2.5rem;
    height: 2.5rem;
    color: var(--rumi-text-muted);
    margin: 0 auto 1rem;
  }

  .gate-text {
    font-size: 0.8125rem;
    color: var(--rumi-text-secondary);
    line-height: 1.5;
    max-width: 280px;
    margin: 0 auto;
  }

  /* ── Balance row ── */
  .balance-row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 0.5rem;
  }

  .balance-label {
    font-size: 0.75rem;
    color: var(--rumi-text-muted);
  }

  .balance-value {
    font-size: 0.8125rem;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    color: var(--rumi-text-primary);
  }

  .balance-symbol {
    color: var(--rumi-text-secondary);
    font-weight: 400;
  }

  /* ── Input ── */
  .input-wrapper {
    position: relative;
    margin-bottom: 0.25rem;
  }

  .amount-input {
    width: 100%;
    padding: 0.875rem 1rem;
    padding-right: 10rem;
    background: var(--rumi-bg-surface2);
    border: 1px solid var(--rumi-border);
    border-radius: 0.5rem;
    color: var(--rumi-text-primary);
    font-family: 'Inter', sans-serif;
    font-size: 1.125rem;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    transition: border-color 0.2s ease, box-shadow 0.2s ease;
    -moz-appearance: textfield;
    appearance: textfield;
  }

  .amount-input::-webkit-inner-spin-button,
  .amount-input::-webkit-outer-spin-button {
    -webkit-appearance: none;
    margin: 0;
  }

  .amount-input::placeholder {
    color: var(--rumi-text-muted);
    font-weight: 400;
  }

  .amount-input:focus {
    outline: none;
    border-color: var(--rumi-teal);
    box-shadow: 0 0 0 2px rgba(45, 212, 191, 0.1);
  }

  .amount-input.has-value {
    border-color: var(--rumi-border-hover);
  }

  /* ── Output display (non-editable) ── */
  .output-display {
    width: 100%;
    padding: 0.875rem 1rem;
    padding-right: 7rem;
    background: var(--rumi-bg-surface2);
    border: 1px solid var(--rumi-border);
    border-radius: 0.5rem;
    color: var(--rumi-text-muted);
    font-family: 'Inter', sans-serif;
    font-size: 1.125rem;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
    min-height: 3.125rem;
    display: flex;
    align-items: center;
  }

  .output-display.has-value {
    color: var(--rumi-text-primary);
  }

  .quoting-text {
    color: var(--rumi-text-muted);
    font-size: 0.875rem;
    font-weight: 400;
  }

  .placeholder-text {
    color: var(--rumi-text-muted);
    font-weight: 400;
  }

  .input-actions {
    position: absolute;
    right: 0.75rem;
    top: 50%;
    transform: translateY(-50%);
    display: flex;
    align-items: center;
    gap: 0.5rem;
  }

  /* ── Token selector ── */
  .token-selector {
    display: flex;
    align-items: center;
    gap: 0.375rem;
    background: var(--rumi-bg-surface2);
    border: 1px solid var(--rumi-border);
    border-radius: 0.375rem;
    padding: 0.25rem 0.5rem;
    font-size: 0.8125rem;
    font-weight: 600;
    color: var(--rumi-text-primary);
    cursor: pointer;
    transition: border-color 0.15s;
  }

  .token-selector:hover { border-color: #2DD4BF; }

  .token-dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    flex-shrink: 0;
    display: inline-block;
  }

  .token-chevron {
    color: var(--rumi-text-secondary);
    flex-shrink: 0;
  }

  .token-dropdown {
    position: absolute;
    right: 3rem;
    top: calc(50% + 1.25rem);
    background: var(--rumi-bg-surface2);
    border: 1px solid var(--rumi-border);
    border-radius: 0.5rem;
    padding: 0.25rem;
    z-index: 10;
    box-shadow: 0 4px 12px rgba(0,0,0,0.3);
    min-width: 120px;
  }

  .token-option {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    width: 100%;
    padding: 0.5rem 0.625rem;
    border: none;
    background: transparent;
    color: var(--rumi-text-secondary);
    font-size: 0.8125rem;
    font-weight: 500;
    cursor: pointer;
    border-radius: 0.375rem;
    transition: background 0.1s;
  }

  .token-option:hover { background: var(--rumi-bg-surface3); }
  .token-option-active { color: var(--rumi-text-primary); font-weight: 600; }

  .max-btn {
    padding: 0.25rem 0.5rem;
    background: var(--rumi-teal-dim);
    border: 1px solid var(--rumi-border-teal);
    border-radius: 0.25rem;
    color: var(--rumi-teal);
    font-size: 0.6875rem;
    font-weight: 700;
    letter-spacing: 0.04em;
    cursor: pointer;
    transition: all 0.15s ease;
  }

  .max-btn:hover:not(:disabled) { background: rgba(45, 212, 191, 0.15); }
  .max-btn:disabled { opacity: 0.4; cursor: not-allowed; }

  /* ── Flip button ── */
  .flip-row {
    display: flex;
    justify-content: center;
    padding: 0.25rem 0;
  }

  .flip-btn {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 2rem;
    height: 2rem;
    background: var(--rumi-bg-surface2);
    border: 1px solid var(--rumi-border);
    border-radius: 0.5rem;
    color: var(--rumi-text-secondary);
    cursor: pointer;
    transition: all 0.15s ease;
  }

  .flip-btn:hover:not(:disabled) {
    border-color: var(--rumi-teal);
    color: var(--rumi-teal);
  }

  .flip-btn:disabled { opacity: 0.4; cursor: not-allowed; }

  /* ── Info rows ── */
  .info-rows {
    margin-top: 0.75rem;
    padding: 0.625rem 0.75rem;
    background: var(--rumi-bg-surface2);
    border: 1px solid var(--rumi-border);
    border-radius: 0.5rem;
  }

  .info-row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 0.25rem 0;
  }

  .info-label {
    font-size: 0.75rem;
    color: var(--rumi-text-muted);
  }

  .info-value {
    font-size: 0.75rem;
    font-weight: 500;
    color: var(--rumi-text-secondary);
    font-variant-numeric: tabular-nums;
  }

  .info-value.impact-warn {
    color: #fbbf24;
  }

  .info-value.impact-danger {
    color: var(--rumi-danger);
    font-weight: 600;
  }

  .info-value.impact-favorable {
    color: var(--rumi-safe);
  }

  .route-path {
    font-family: 'SF Mono', 'Fira Code', monospace;
    letter-spacing: -0.01em;
  }

  .route-cell {
    display: inline-flex;
    align-items: center;
    gap: 0.375rem;
    flex-wrap: wrap;
    justify-content: flex-end;
  }

  .provider-pill {
    display: inline-flex;
    align-items: center;
    padding: 0.125rem 0.4375rem;
    background: var(--rumi-bg-surface3);
    border: 1px solid var(--rumi-border);
    border-radius: 0.25rem;
    font-size: 0.6875rem;
    font-weight: 500;
    color: var(--rumi-text-secondary);
    white-space: nowrap;
  }

  .provider-pill-btn {
    cursor: pointer;
    gap: 0.3rem;
    color: var(--rumi-teal);
    border-color: var(--rumi-teal);
  }
  .provider-pill-btn:disabled { opacity: 0.5; cursor: not-allowed; }

  .venue-picker {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    margin: 0.25rem 0 0.5rem;
  }
  .venue-option {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 0.5rem;
    padding: 0.4rem 0.6rem;
    background: var(--rumi-bg-surface3);
    border: 1px solid var(--rumi-border);
    border-radius: 0.375rem;
    font-size: 0.75rem;
    color: var(--rumi-text-secondary);
    cursor: pointer;
  }
  .venue-option.active { border-color: var(--rumi-teal); color: var(--rumi-text-primary); }
  .venue-best { color: var(--rumi-safe); font-size: 0.6875rem; margin-left: 0.25rem; }
  .venue-out { font-family: 'SF Mono', 'Fira Code', monospace; }

  /* ── Slippage ── */
  .slippage-toggle {
    display: inline-flex;
    align-items: center;
    gap: 0.25rem;
    background: none;
    border: none;
    font-size: 0.75rem;
    font-weight: 500;
    color: var(--rumi-teal);
    cursor: pointer;
    padding: 0;
  }

  .slippage-bar {
    display: flex;
    gap: 0.375rem;
    margin-top: 0.5rem;
    justify-content: center;
  }

  .slip-btn {
    padding: 0.25rem 0.75rem;
    background: var(--rumi-bg-surface2);
    border: 1px solid var(--rumi-border);
    border-radius: 0.375rem;
    font-size: 0.75rem;
    font-weight: 500;
    color: var(--rumi-text-secondary);
    cursor: pointer;
    transition: all 0.15s;
  }

  .slip-btn:hover { border-color: var(--rumi-teal); color: var(--rumi-teal); }
  .slip-btn.active {
    background: var(--rumi-teal-dim);
    border-color: var(--rumi-border-teal);
    color: var(--rumi-teal);
    font-weight: 600;
  }

  /* ── Submit button ── */
  .submit-btn {
    width: 100%;
    padding: 0.875rem;
    margin-top: 1rem;
    background: var(--rumi-action);
    color: var(--rumi-bg-primary);
    border: none;
    border-radius: 0.5rem;
    font-family: 'Circular Std', 'Inter', sans-serif;
    font-size: 0.9375rem;
    font-weight: 600;
    cursor: pointer;
    transition: all 0.2s ease;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 0.5rem;
  }

  .submit-btn:hover:not(:disabled) {
    background: var(--rumi-action-bright);
    box-shadow: 0 0 20px rgba(52, 211, 153, 0.15);
  }

  .submit-btn:disabled { opacity: 0.4; cursor: not-allowed; }

  /* ── Spinner ── */
  .spinner {
    width: 1rem;
    height: 1rem;
    border: 2px solid transparent;
    border-top-color: currentColor;
    border-radius: 50%;
    animation: spin 0.8s linear infinite;
  }

  @keyframes spin { to { transform: rotate(360deg); } }

  /* ── Error ── */
  .error-bar {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    margin-top: 0.75rem;
    padding: 0.625rem 0.75rem;
    background: rgba(224, 107, 159, 0.08);
    border: 1px solid rgba(224, 107, 159, 0.2);
    border-radius: 0.375rem;
    color: var(--rumi-danger);
    font-size: 0.8125rem;
  }

  .amm-held-row { display: flex; align-items: center; justify-content: space-between; gap: 0.5rem; margin-top: 0.4rem; }
  .amm-held-row span { overflow-wrap: anywhere; font-size: 0.75rem; }
  .amm-held-row button { border: 1px solid currentColor; border-radius: 0.35rem; padding: 0.25rem 0.5rem; white-space: nowrap; }
  .notice-bar pre { white-space: pre-wrap; overflow-wrap: anywhere; }

  /* ── Notice (Oisy resilient success / informational) ── */
  .notice-bar {
    margin-top: 0.75rem;
    padding: 0.625rem 0.75rem;
    background: rgba(94, 234, 212, 0.08);
    border: 1px solid rgba(94, 234, 212, 0.25);
    border-radius: 0.375rem;
    color: var(--rumi-safe, #5eead4);
    font-size: 0.8125rem;
  }

  /* ── ICPswap stuck deposit recovery ── */
  .recovery-banner {
    display: flex;
    align-items: center;
    gap: 0.75rem;
    margin-bottom: 1rem;
    padding: 0.75rem 1rem;
    background: rgba(251, 191, 36, 0.08);
    border: 1px solid rgba(251, 191, 36, 0.3);
    border-radius: 0.5rem;
  }
  .recovery-icon {
    font-size: 1.25rem;
    flex-shrink: 0;
  }
  .recovery-info {
    flex: 1;
    min-width: 0;
  }
  .recovery-title {
    font-size: 0.8125rem;
    font-weight: 600;
    color: #fbbf24;
  }
  .recovery-amounts {
    font-size: 0.875rem;
    font-weight: 700;
    color: #fde68a;
    margin-top: 0.125rem;
  }
  .recovery-sep {
    margin: 0 0.25rem;
    font-weight: 400;
    opacity: 0.6;
  }
  .recovery-btn {
    flex-shrink: 0;
    padding: 0.5rem 1rem;
    background: #fbbf24;
    color: #1e1e2e;
    border: none;
    border-radius: 0.375rem;
    font-weight: 600;
    font-size: 0.8125rem;
    cursor: pointer;
    transition: background 0.15s;
  }
  .recovery-btn:hover:not(:disabled) {
    background: #f59e0b;
  }
  .recovery-btn:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }
</style>
