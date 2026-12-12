<script lang="ts">
  import { createEventDispatcher, onMount, tick } from 'svelte';
  import { currentWalletType, WALLET_TYPES } from '$lib/services/auth';
  import {
    getXrpWithdrawalReceipts, markXrpWithdrawalUncertain, rememberXrpWithdrawalSubmission,
    syncXrpWithdrawalClaims, verifyXrpWithdrawalReceipt, type XrpWithdrawalReceipt,
  } from '$lib/services/xrpWithdrawalReceipts';
  import XrpWithdrawalReceiptCard from './XrpWithdrawalReceipt.svelte';
  import { captureActionBoundContext } from '$lib/services/protocol/walletOperations';
  import { isValidXrplClassicAddress, validateXrpPayoutInput } from '$lib/services/xrpPayoutHelpers';
  import { XrpVaultService, type XrpClaimView } from '$lib/services/xrpVaultService';
  import { formatBigintWithDecimals } from '$lib/utils/bigint';

  let claims: XrpClaimView[] | null = null;
  let addresses: Record<string, string> = {};
  let tags: Record<string, string> = {};
  export let owner: string;
  export let receipts: XrpWithdrawalReceipt[] = [];
  export let listedVaultIds: number[] = [];
  export let sessionKey: string;
  let busy = false;
  let outstandingIds: string[] = [];
  let checkedOwner = false;
  const dispatch = createEventDispatcher<{
    claimstate: { sessionKey: string; busy: boolean; outstandingIds: string[]; checkedOwner: boolean };
  }>();
  $: if (mounted) dispatch('claimstate', { sessionKey, busy, outstandingIds, checkedOwner });
  let mounted = false;
  let checkedAutomatically = false;
  // A new XRPL transaction normally needs a few seconds to validate.
  const retryDelaysMs = [6000, 9000];
  const checks = new Map<string, ReturnType<typeof setTimeout> | null>();
  let statusLine: HTMLElement;

  onMount(() => {
    mounted = true;
    verifyKnownPayments();
    return () => {
      mounted = false;
      for (const timer of checks.values()) if (timer != null) clearTimeout(timer);
      checks.clear();
    };
  });
  $: if (mounted && !checkedAutomatically && $currentWalletType === WALLET_TYPES.INTERNET_IDENTITY) {
    checkedAutomatically = true;
    void checkClaims(undefined, false);
  }
  // Public XRPL reads can verify a saved hash even after the backend clears the claim.
  function verifyKnownPayments(claimId?: string) {
    for (const receipt of getXrpWithdrawalReceipts(owner)) {
      if (!receipt.hash || receipt.state === 'delivered' || (claimId && receipt.claimId !== claimId)) continue;
      const key = receipt.claimId + ':' + receipt.hash;
      if (checks.has(key)) continue;
      checks.set(key, null);
      void checkPayment(receipt.claimId, receipt.hash, key, 0);
    }
  }

  async function checkPayment(claimId: string, hash: string, key: string, attempt: number) {
    const current = getXrpWithdrawalReceipts(owner).find(row => row.claimId === claimId);
    if (mounted && current?.hash === hash && current.state !== 'delivered' && current.state !== 'on-hold') {
      const delivered = await verifyXrpWithdrawalReceipt(owner, claimId).catch(() => false);
      if (mounted && !delivered && attempt < retryDelaysMs.length) {
        checks.set(key, setTimeout(() => void checkPayment(claimId, hash, key, attempt + 1), retryDelaysMs[attempt]));
        return;
      }
    }
    checks.delete(key);
  }

  export function continueWithdrawal(receipt: XrpWithdrawalReceipt) {
    return checkClaims(receipt, true);
  }
  function claimError(err: unknown, suffix = ''): string {
    const detail = err instanceof Error ? err.message : String(err);
    if (/Signer window should not be opened outside of click handler/i.test(detail)) {
      return 'Couldn’t open the wallet window. Select Check XRP claims to refresh the withdrawal status.';
    }
    if (/Signer window could not be opened/i.test(detail)) {
      return 'Couldn’t open the wallet window. Allow pop-ups for Rumi and check claim status.';
    }
    return detail + suffix;
  }

  let message = '';
  let feedback: {
    claimId: string; vaultId: number; state: 'pending' | 'error' | 'notice'; message: string;
  } | null = null;

  export function showVaultWithdrawals(vaultId: number) {
    return checkClaims(undefined, false, vaultId);
  }

  async function checkClaims(selected?: XrpWithdrawalReceipt, showForms = true, vaultId?: number) {
    if (busy) return;
    busy = true;
    claims = null;
    message = '';
    if (feedback) feedback = { ...feedback, state: 'pending', message: 'Checking claim status…' };
    let focus: string | null = null;
    let focusReceipt: string | null = null;
    try {
      const ctx = captureActionBoundContext(owner);
      const priorRows = getXrpWithdrawalReceipts(owner);
      const rows = await XrpVaultService.readMyClaims(ctx);
      if (!mounted || !ctx.assertCurrent()) return;
      syncXrpWithdrawalClaims(owner, rows, priorRows);
      outstandingIds = rows.map(row => row.claimId);
      checkedOwner = true;
      feedback = null;
      verifyKnownPayments(selected?.claimId);
      if (selected) {
        const row = rows.find(row => row.claimId === selected.claimId && row.vaultId === selected.vaultId);
        if (row) {
          claims = [row];
          focus = row.claimId;
        } else {
          message = `Claim #${selected.claimId} is no longer outstanding for this wallet. Check its receipt for delivery status.`;
        }
      } else if (vaultId !== undefined) {
        const matches = rows.filter(row => row.vaultId === vaultId);
        if (matches.length === 1) focusReceipt = matches[0].claimId;
        else if (matches.length > 1) message = `Found ${matches.length} XRP withdrawals for vault ${vaultId}. Choose the withdrawal you want to continue.`;
        else message = `No outstanding XRP withdrawals for vault ${vaultId}.`;
      } else if (showForms) {
        claims = rows;
      }
    } catch (err) {
      if (mounted) {
        message = `Could not check XRP claims. ${claimError(err)}`;
        if (feedback) feedback = { ...feedback, state: 'error', message };
      }
    } finally {
      busy = false;
    }
    if ((selected || vaultId !== undefined) && mounted) {
      await tick();
      const control = focus ? document.getElementById(`withdrawal-claim-${focus}`) : null;
      const receipt = focusReceipt ? document.getElementById(`xrp-receipt-${focusReceipt}`) : null;
      const target = control?.querySelector<HTMLElement>('input, button') ?? control ?? receipt ?? statusLine;
      target?.focus();
      target?.scrollIntoView?.({ block: 'nearest' });
    }
  }

  async function settle(claim: XrpClaimView) {
    if (busy || claim.quarantineReason != null) return;
    let destination = '';
    let tag: number | undefined;
    if (!claim.inFlight) {
      const payout = validateXrpPayoutInput(addresses[claim.claimId] ?? '', tags[claim.claimId]);
      if (!payout.ok || !payout.address || !isValidXrplClassicAddress(payout.address)) {
        message = payout.error ?? 'Enter a valid XRPL classic address beginning with r.';
        feedback = { claimId: claim.claimId, vaultId: claim.vaultId, state: 'error', message };
        return;
      }
      destination = payout.address;
      tag = payout.destinationTag;
    }
    busy = true;
    message = '';
    feedback = { claimId: claim.claimId, vaultId: claim.vaultId, state: 'pending',
      message: claim.inFlight ? 'Checking the settlement result…' : 'Submitting settlement. Approve in your wallet if prompted.' };
    let keepOutstanding = false;
    try {
      const ctx = captureActionBoundContext(owner);
      const hashAtStart = getXrpWithdrawalReceipts(owner).find(row => row.claimId === claim.claimId)?.hash;
      const result = await XrpVaultService.settleXrpClaim(claim.claimId, destination, tag, ctx);
      if (!mounted || !ctx.assertCurrent()) return;
      if (!result.success) throw new Error(result.error ?? 'The wallet did not return a result.');
      const hash = result.data?.txHash;
      if (hash) {
        rememberXrpWithdrawalSubmission(owner, claim, hash, hashAtStart);
        keepOutstanding = !claim.inFlight;
        verifyKnownPayments(claim.claimId);
      } else {
        markXrpWithdrawalUncertain(owner, claim.claimId);
      }
      message = !hash
        ? 'The wallet did not return a transaction ID. Check claim status before trying again.'
        : claim.inFlight
          ? 'Check XRP claims again to see whether settlement is complete.'
          : 'Check XRP claims again after the payment validates, then select Confirm settlement.';
      feedback = { claimId: claim.claimId, vaultId: claim.vaultId, state: 'notice', message };
    } catch (err) {
      markXrpWithdrawalUncertain(owner, claim.claimId);
      if (mounted) {
        message = claimError(err, ' Check XRP claims before trying again.');
        feedback = { claimId: claim.claimId, vaultId: claim.vaultId, state: 'error', message };
      }
    } finally {
      // A lost response can follow a real payment. Re-read the owner's claim before another action.
      claims = null;
      if (!keepOutstanding) outstandingIds = outstandingIds.filter(id => id !== claim.claimId);
      busy = false;
    }
  }
</script>

<section class="glass-card claims" id="xrp-claims" aria-label="XRP withdrawal claims">
  <div class="claims-heading">
    <h2>XRP withdrawal claims</h2>
    <button type="button" class="btn-secondary" disabled={busy} on:click={() => checkClaims()}>Check XRP claims</button>
  </div>
  <p class="receipt-storage">Completed receipts are saved in this browser.</p>
  {#if busy}<p role="status">Waiting for your wallet…</p>{/if}
  <div role="status" tabindex="-1" bind:this={statusLine}>{#if message && !feedback}<p>{message}</p>{/if}</div>
  {#each receipts.filter(row => !listedVaultIds.includes(row.vaultId)) as receipt (receipt.claimId)}
    <XrpWithdrawalReceiptCard {receipt} {busy} outstanding={outstandingIds.includes(receipt.claimId)} resume={continueWithdrawal} />
  {/each}
  {#if claims?.length === 0}<p role="status">No outstanding XRP withdrawal claims for this wallet.</p>{/if}
  {#each claims ?? [] as claim (claim.claimId)}
    <div class="claim" id={`withdrawal-claim-${claim.claimId}`} tabindex="-1" aria-busy={busy && feedback?.claimId === claim.claimId}>
      <h3>Claim #{claim.claimId} · Vault #{claim.vaultId}</h3>
      <p><strong>{formatBigintWithDecimals(claim.drops, 6)} XRP</strong> before the XRP Ledger fee.</p>
      {#if claim.quarantineReason != null}
        <p>This claim is on hold for review.</p>
      {:else if claim.inFlight}
        {#if claim.inFlightTxHash}<p class="tx">Transaction <code>{claim.inFlightTxHash}</code></p>{/if}
        <p>Confirm after the payment validates. If it expired or failed, Rumi can retry using the saved payout details.</p>
        <button type="button" class="btn-primary" disabled={busy} on:click={() => settle(claim)}>{busy && feedback?.claimId === claim.claimId ? 'Checking…' : 'Confirm settlement'}</button>
      {:else}
        <form on:submit|preventDefault aria-describedby={feedback?.claimId === claim.claimId ? `withdrawal-status-${claim.claimId}` : undefined}>
          <label>XRP receiving address
            <input type="text" bind:value={addresses[claim.claimId]} placeholder="r…" required
              autocomplete="off" autocapitalize="none" spellcheck="false" disabled={busy} />
          </label>
          <label>Destination tag (if your recipient requires one)
            <input type="text" inputmode="numeric" bind:value={tags[claim.claimId]}
              autocomplete="off" disabled={busy} />
          </label>
          <!-- The signer checks for a click. Native Enter also clicks the submit button. -->
          <button type="submit" class="btn-primary" disabled={busy}
            on:click|preventDefault={(event) => {
              if (event.currentTarget.form?.reportValidity()) void settle(claim);
            }}>{busy && feedback?.claimId === claim.claimId ? 'Submitting…' : 'Settle claim'}</button>
        </form>
      {/if}
      {#if feedback?.claimId === claim.claimId}
        <p id={`withdrawal-status-${claim.claimId}`} data-claim-feedback={claim.claimId} class:feedback-error={feedback.state === 'error'} role={feedback.state === 'error' ? 'alert' : 'status'}>{feedback.message}</p>
      {/if}
    </div>
  {/each}
  {#if feedback && !claims?.some(claim => claim.claimId === feedback?.claimId)}
    <div class="claim" aria-label={`Settlement status for claim #${feedback.claimId}`}>
      <h3>Claim #{feedback.claimId} · Vault #{feedback.vaultId}</h3>
      <p data-claim-feedback={feedback.claimId} class:feedback-error={feedback.state === 'error'} role={feedback.state === 'error' ? 'alert' : 'status'}>{feedback.message}</p>
      {#if feedback.state !== 'pending'}
        <button type="button" class="btn-secondary" disabled={busy} on:click={() => checkClaims()}>Check claim status</button>
      {/if}
    </div>
  {/if}
</section>

<style>
  .claims { padding: 1rem; margin-bottom: 1rem; }
  .claims-heading { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: .75rem; }
  h2, h3 { font-size: 1rem; font-weight: 600; margin: 0; }
  p { margin: .65rem 0; }
  .claim { border-top: 1px solid var(--rumi-border); margin-top: 1rem; padding-top: 1rem; }
  form, label { display: grid; gap: .4rem; }
  form { gap: .75rem; }
  input { width: 100%; padding: .55rem; color: var(--rumi-text-primary); background: var(--rumi-bg-surface-1); border: 1px solid var(--rumi-border-hover); border-radius: .4rem; }
  form button { justify-self: start; }
  .tx, [data-claim-feedback] { overflow-wrap: anywhere; }
  .feedback-error { color: var(--rumi-danger); }
  .receipt-storage { color: var(--rumi-text-secondary); font-size: .85rem; }
  .claim :is(input, button):focus-visible { outline: 2px solid var(--rumi-action); outline-offset: 2px; }
</style>
