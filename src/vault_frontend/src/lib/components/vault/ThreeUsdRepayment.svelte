<script lang="ts">
  import { createEventDispatcher, onDestroy } from 'svelte';
  import { walletStore } from '../../stores/wallet';
  import { currentWalletType, walletSessionGeneration, WALLET_TYPES } from '../../services/auth';
  import { protocolService } from '../../services/protocol';
  import { captureActionBoundContext, type ActionBoundContext } from '../../services/protocol/walletOperations';
  import { beginRepaymentOisyAction, type RepaymentOisyAction } from '../../services/repaymentOisySigner';
  import { vaultStore } from '../../stores/vaultStore';
  import { appDataStore } from '../../stores/appDataStore';
  import { runConfirmedActionRefresh } from '../../services/protocol/postActionRefresh';
  import {
    readThreeUsdRepayment, cancelPreparedThreeUsdRepayment, validateThreeUsdQuote,
    formatThreeUsdE8s as format, parseThreeUsdE8s as parse, threeUsdReceiptPhase,
    type SavedThreeUsdRepayment, type ThreeUsdRepaymentQuote, type ThreeUsdRepaymentReceipt,
  } from '../../services/threeUsdRepayment';

  export let vaultId: number;
  export let owner: string;
  export let busy = false;
  const dispatch = createEventDispatcher<{ updated: void }>();
  let amount = '';
  let quote: ThreeUsdRepaymentQuote | null = null;
  let saved: SavedThreeUsdRepayment | null = null;
  let receipt: ThreeUsdRepaymentReceipt | null = null;
  let message = '';
  let quoteLoading = false;
  let quoteGeneration = 0;
  let storageError = false;
  let block = '';
  let active = true;
  let action: RepaymentOisyAction | null = null;
  let now = Date.now();
  const timer = setInterval(() => { now = Date.now(); }, 1000);
  onDestroy(() => { active = false; quoteGeneration++; busy = false; clearInterval(timer); void action?.close().catch(() => {}); });

  $: walletOwner = $walletStore.principal?.toText() ?? '';
  $: connected = $walletStore.isConnected && !$walletStore.loading && !!$currentWalletType && walletOwner === owner;
  $: balance = $walletStore.tokenBalances?.THREEUSD?.raw ?? 0n;
  $: walletKey = `${walletOwner}:${$currentWalletType}:${$walletSessionGeneration}:${vaultId}`;
  $: resetWallet(walletKey);
  $: amountRaw = (() => { try { return parse(amount); } catch { return 0n; } })();
  $: quoteCurrent = !!quote && quote.max_three_usd_e8s === amountRaw && amountRaw <= balance &&
    quote.owner.toText() === walletOwner && quote.vault_id === BigInt(vaultId) && quote.expires_at_ns > BigInt(now) * 1_000_000n;
  $: held = !!saved || (!!receipt && !('Completed' in receipt.phase) && !('Rejected' in receipt.phase));
  $: canQuote = !busy && !quoteLoading && !held && !storageError && connected && amountRaw > 0n && amountRaw <= balance;

  function loadSaved() {
    try { saved = walletOwner ? readThreeUsdRepayment(walletOwner) : null; storageError = false; }
    catch (error) { storageError = true; message = String((error as Error).message); }
  }
  function resetWallet(_key: string) {
    quoteGeneration++; quote = null; quoteLoading = false; receipt = null; amount = ''; message = ''; block = '';
    loadSaved();
  }
  function edit(value: string) { amount = value; quote = null; quoteGeneration++; quoteLoading = false; }

  async function getQuote(useMax = false) {
    if (busy || held || storageError || !connected || balance <= 0n) return;
    const generation = ++quoteGeneration;
    const ctx = captureActionBoundContext(owner);
    const id = vaultId;
    quoteLoading = true; quote = null; message = '';
    try {
      const maximum = useMax ? balance : parse(amount);
      if (maximum > balance) throw new Error('The 3USD maximum exceeds your wallet balance.');
      let response = await protocolService.getThreeUsdRepaymentQuote(id, maximum);
      if (!active || generation !== quoteGeneration || !ctx.assertCurrent()) return;
      validateThreeUsdQuote(response, owner, id, maximum);
      if (useMax) {
        // A small LP-denominated authorization buffer covers accrued interest.
        // The backend still caps the actual debit at the debt's live LP ceiling.
        const buffer = response.three_usd_amount_e8s / 1000n > 1_000_000n ? response.three_usd_amount_e8s / 1000n : 1_000_000n;
        const buffered = response.three_usd_amount_e8s + buffer;
        const capped = buffered < maximum ? buffered : maximum;
        amount = format(capped);
        if (capped !== maximum) response = await protocolService.getThreeUsdRepaymentQuote(id, capped);
        if (!active || generation !== quoteGeneration || !ctx.assertCurrent()) return;
        validateThreeUsdQuote(response, owner, id, capped);
      }
      quote = response;
    } catch (error) {
      if (active && generation === quoteGeneration && ctx.assertCurrent()) message = (error as Error).message;
    } finally { if (active && generation === quoteGeneration) quoteLoading = false; }
  }

  async function showReceipt(value: ThreeUsdRepaymentReceipt | null, ctx: ActionBoundContext) {
    if (!ctx.assertCurrent()) { message = 'Reconnect the wallet that submitted this repayment and check its status.'; return; }
    receipt = value; loadSaved();
    if (!value) {
      message = saved ? 'No backend receipt was found. Keep this request and retry only its saved arguments.' : 'No retained 3USD repayment was found.';
    } else if ('Completed' in value.phase) {
      message = `Repayment confirmed: ${format(value.three_usd_amount_e8s)} 3USD paid; ${format(value.debt_reduction_e8s)} icUSD applied to debt. The vault and collateral remain open.`;
      quote = null; amount = '';
      await runConfirmedActionRefresh('3USD repayment', ctx, async () => {
        await vaultStore.refreshVault(Number(value.vault_id), ctx);
        if (ctx.assertCurrent()) await walletStore.refreshBalance({ skipCache: true }, ctx);
      }, warning => { message = `${message} ${warning}`; });
      appDataStore.fetchCollateralTotals(true).catch(() => {});
      dispatch('updated');
    } else if ('Rejected' in value.phase) {
      message = `Repayment rejected: ${value.error[0] ?? 'No debt reduction was confirmed.'} Refresh the quote before a new request.`;
      quote = null;
    } else {
      message = value.error[0] ?? 'The repayment is pending. Check its status before making another payment.';
    }
  }

  // The wallet channel is created synchronously by the click, before any await.
  async function run(kind: 'pay' | 'check' | 'resume' | 'reconcile') {
    if (busy || storageError) return;
    let owned: RepaymentOisyAction | null = null;
    try {
      const captured = captureActionBoundContext(owner);
      const id = vaultId;
      const ctx = { ...captured, assertCurrent: () => active && vaultId === id && captured.assertCurrent() };
      const chosenQuote = quote;
      const chosenSaved = saved;
      if (kind === 'pay') {
        if (!quoteCurrent || !chosenQuote || held) throw new Error('Refresh the 3USD quote before repayment.');
        validateThreeUsdQuote(chosenQuote, owner, id, parse(amount));
      }
      if (kind === 'resume' && (!chosenSaved || BigInt(chosenSaved.vaultId) !== BigInt(id))) throw new Error('Open the vault for the saved repayment before resuming it.');
      const operationId = receipt?.operation_id ?? (chosenSaved ? BigInt(chosenSaved.operationId) : null);
      const proof = kind === 'reconcile' && /^\d+$/.test(block) ? BigInt(block) : null;
      if (kind === 'reconcile' && (operationId === null || proof === null)) throw new Error('Enter the ledger block index for this saved repayment.');
      busy = true; message = '';
      if ($currentWalletType === WALLET_TYPES.OISY) { owned = beginRepaymentOisyAction($walletStore.principal!, () => { if (!ctx.assertCurrent()) throw new Error('Wallet session changed.'); }); action = owned; await owned.ready; }
      if (!ctx.assertCurrent()) throw new Error('Wallet session changed before submission.');
      if (kind === 'check') await showReceipt(await protocolService.getMyThreeUsdRepaymentBound(ctx), ctx);
      else if (kind === 'reconcile') await showReceipt(await protocolService.reconcileThreeUsdRepaymentBound(ctx, operationId!, proof!), ctx);
      else {
        const result = await protocolService.repayToVaultWithThreeUsdBound(ctx, kind === 'pay' ? chosenQuote : null, kind === 'resume' ? chosenSaved! : undefined);
        if (!ctx.assertCurrent()) { message = 'Reconnect the submitting wallet and check the saved repayment before retrying.'; return; }
        loadSaved();
        if (result.receipt) await showReceipt(result.receipt, ctx);
        else message = `${result.error ?? 'The repayment was not confirmed.'}${result.approvalMayHaveMutated ? ' The allowance may have changed.' : ''} Check the saved repayment before retrying.`;
      }
    } catch (error) { if (active) message = (error as Error).message; }
    finally { await owned?.close().catch(() => {}); if (action === owned) action = null; if (active) { busy = false; loadSaved(); } }
  }

  function cancelPrepared() {
    try { cancelPreparedThreeUsdRepayment(walletOwner); loadSaved(); message = 'The unsubmitted request was cancelled. Any token allowance remains; no repayment was sent.'; }
    catch (error) { message = (error as Error).message; }
  }
</script>

<section class="three-usd-repayment" aria-label="Repay with 3USD">
  <div class="amount-header"><label for={`three-usd-${vaultId}`}>Maximum 3USD to pay</label><button type="button" on:click={() => getQuote(true)} disabled={busy || quoteLoading || held || storageError || balance <= 0n || walletOwner !== owner}>MAX</button></div>
  <div class="lp-input"><input id={`three-usd-${vaultId}`} aria-label="Maximum 3USD to pay" type="text" inputmode="decimal" value={amount} on:input={event => edit(event.currentTarget.value)} disabled={busy || held || storageError} placeholder="0.00" /><slot /></div>
  <div class="lp-caption">
    <span>{quoteCurrent && quote ? `Repays ${format(quote.debt_reduction_e8s)} icUSD` : ''}</span>
    <button type="button" on:click={() => getQuote()} disabled={!canQuote}>{quoteLoading ? 'Quoting…' : 'Preview repayment'}</button>
  </div>
  <button type="button" class="pay-three-usd" on:click={() => run('pay')} disabled={busy || held || storageError || !quoteCurrent}>{busy ? 'Processing…' : 'Repay with 3USD'}</button>
  <p>Wallet balance: {format(balance)} 3USD</p>
  {#if amountRaw > balance}<p role="alert">The maximum exceeds your 3USD wallet balance.</p>{/if}
  {#if quote}
    <dl><dt>Quoted 3USD payment</dt><dd>{format(quote.three_usd_amount_e8s)} 3USD</dd><dt>Estimated debt covered</dt><dd>{format(quote.debt_reduction_e8s)} icUSD</dd><dt>Maximum authorized</dt><dd>{format(quote.max_three_usd_e8s)} 3USD</dd><dt>Minimum coverage at execution</dt><dd>{format((quote.debt_reduction_e8s * 9900n + 9999n) / 10000n)} icUSD, or remaining debt if lower</dd></dl>
    <p>3USD uses the pool’s live value. Coverage may decrease by up to 1% at execution; the payment stays within your maximum. No extra repayment fee. Full repayment keeps your vault and collateral open.</p>
    {#if !quoteCurrent}<p role="status">The quote expired or your wallet balance changed. Preview again.</p>{/if}
  {/if}

  {#if saved}<p>Saved request #{saved.operationId} for vault #{saved.vaultId}. Maximum: {format(BigInt(saved.maxThreeUsdE8s))} 3USD. Check it before starting another payment.</p>{/if}
  {#if receipt}<p>Operation #{receipt.operation_id.toString()}, vault #{receipt.vault_id.toString()} — {threeUsdReceiptPhase(receipt)}{receipt.block_index.length ? ` · ledger block ${receipt.block_index[0]}` : ''}</p>{/if}
  <button type="button" on:click={() => run('check')} disabled={busy || storageError || walletOwner !== owner}>Check saved repayment</button>
  {#if saved && BigInt(saved.vaultId) === BigInt(vaultId) && !(receipt && 'NeedsReconciliation' in receipt.phase)}<button type="button" on:click={() => run('resume')} disabled={busy || storageError}>Retry saved request only</button>{/if}
  {#if saved?.stage === 'prepared'}<button type="button" on:click={cancelPrepared} disabled={busy}>Cancel unsubmitted request</button>{/if}
  {#if receipt && 'NeedsReconciliation' in receipt.phase}
    <p>A transfer proof is needed. Use the 3USD ledger block for this operation, or contact support. A pending payment is not a completed repayment.</p>
    <label for={`three-usd-block-${vaultId}`}>3USD ledger block index</label><input id={`three-usd-block-${vaultId}`} inputmode="numeric" bind:value={block} disabled={busy} />
    <button type="button" on:click={() => run('reconcile')} disabled={busy || !/^\d+$/.test(block)}>Verify payment block</button>
  {/if}
  {#if message}<p role="status" class="status">{message}</p>{/if}
</section>

<style>
  .three-usd-repayment { display: grid; gap: .375rem; font-size: .75rem; }
  .lp-input { position: relative; }
  .lp-input input { box-sizing: border-box; width: 100%; height: 2.15rem; padding-right: 5.5rem; }
  .lp-caption button { padding: 0 .25rem; border: 0; text-decoration: underline; }
  .lp-caption { display: flex; justify-content: space-between; align-items: center; height: 1rem; white-space: nowrap; color: var(--rumi-text-muted); }
  .amount-header button { padding: 0; }
  .amount-header { min-height: 1.25rem; display: flex; justify-content: space-between; align-items: center; }
  p { margin: 0; color: var(--rumi-text-secondary); line-height: 1.5; }
  input, button { font: inherit; padding: .6rem; border-radius: .4rem; border: 1px solid var(--rumi-border); background: var(--rumi-bg-surface1); color: inherit; min-width: 0; }
  button { cursor: pointer; } button:disabled { opacity: .5; cursor: default; }
  .pay-three-usd { min-height: 2rem; padding: .375rem .75rem; background: var(--rumi-accent, #a78bfa); color: #111827; font-weight: 600; }
  dl { display: grid; grid-template-columns: 1fr 1fr; gap: .4rem; margin: 0; } dd { margin: 0; text-align: right; overflow-wrap: anywhere; }
  .status { border-left: 2px solid var(--rumi-accent, #a78bfa); padding-left: .6rem; }
</style>
