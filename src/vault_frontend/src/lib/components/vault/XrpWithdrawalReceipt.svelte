<script lang="ts">
  import type { XrpWithdrawalReceipt } from '$lib/services/xrpWithdrawalReceipts';
  import { xrpWithdrawalTxUrl } from '$lib/services/xrpWithdrawalPayment';
  import { formatBigintWithDecimals } from '$lib/utils/bigint';

  export let receipt: XrpWithdrawalReceipt;
  export let busy: boolean;
  export let outstanding: boolean;
  export let resume: (receipt: XrpWithdrawalReceipt) => void;

  const statuses = {
    'awaiting-address': 'XRP awaiting a receiving address',
    submitted: 'Payment awaiting XRP Ledger confirmation',
    'needs-check': 'Withdrawal status needs checking',
    delivered: 'Delivered on the XRP Ledger',
    'on-hold': 'Held for review',
  };
  $: headline = receipt.state === 'awaiting-address' && receipt.grossDrops
    ? formatBigintWithDecimals(BigInt(receipt.grossDrops), 6) + ' ' + statuses[receipt.state]
    : statuses[receipt.state];
  $: txUrl = receipt.hash ? xrpWithdrawalTxUrl(receipt.hash) : null;
</script>

<article class="withdrawal-receipt" id={`xrp-receipt-${receipt.claimId}`} tabindex="-1" aria-label={`Withdrawal receipt for claim #${receipt.claimId}`}>
  {#if !outstanding && receipt.state !== 'delivered'}<p class="meta">Last known status</p>{/if}
  <h3>{headline}</h3>
  <p class="meta">Vault {receipt.vaultId} · Withdrawal #{receipt.claimId}</p>
  {#if receipt.state === 'awaiting-address'}
    {#if outstanding}
      <p>Your XRP is still held for you. Enter the address where you want to receive it.</p>
    {:else}
      <p>Continue to check this withdrawal and enter a receiving address if one is still needed.</p>
    {/if}
  {:else if receipt.state === 'delivered' && receipt.deliveredDrops}
    <p>Delivered <strong>{formatBigintWithDecimals(BigInt(receipt.deliveredDrops), 6)} XRP</strong></p>
    {#if receipt.feeDrops && /^\d+$/.test(receipt.feeDrops)}<p>Network fee {formatBigintWithDecimals(BigInt(receipt.feeDrops), 6)} XRP</p>{/if}
  {:else if receipt.grossDrops}
    <p>{formatBigintWithDecimals(BigInt(receipt.grossDrops), 6)} XRP before the network fee</p>
  {/if}
  {#if receipt.destination}<p>Receiving address <code>{receipt.destination}</code></p>{/if}
  {#if receipt.destinationTag !== undefined}<p>Destination tag {receipt.destinationTag ?? 'None'}</p>{/if}
  {#if txUrl}
    <p><a href={txUrl} target="_blank" rel="noreferrer">View XRP Ledger transaction</a> <code>{receipt.hash}</code></p>
  {/if}
  {#if receipt.state !== 'on-hold' && (receipt.state !== 'delivered' || outstanding)}
    <button type="button" class="btn-secondary" disabled={busy} on:click={() => resume(receipt)}>
      {receipt.state === 'delivered' ? 'Finish confirmation' : 'Continue withdrawal'}
    </button>
  {/if}
</article>

<style>
  .withdrawal-receipt { padding: .85rem 1rem; border: 1px solid var(--rumi-border); border-radius: .5rem; background: var(--rumi-bg-surface-1); }
  h3 { font-size: 1rem; margin: 0; }
  .meta { color: var(--rumi-text-secondary); font-size: .85rem; }
  p { margin: .35rem 0; overflow-wrap: anywhere; }
  button { margin-top: .45rem; }
  a { text-decoration: underline; }
</style>
