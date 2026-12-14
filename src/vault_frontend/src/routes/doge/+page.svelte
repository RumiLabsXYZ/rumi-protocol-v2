<script lang="ts">
  import { isConnected, principal } from '$lib/stores/wallet';
  import { CANISTER_IDS, CONFIG } from '$lib/config';
  import { isValidIntentRecord, storageKeyForPrincipal } from '$lib/utils/dogeBorrowWizard';
  import { readDogeWithdrawal } from '$lib/utils/dogeMinterRecovery';

  function savedRecords(owner: string) {
    // Never expire, clear or resume an old intent when following a bookmark.
    const records: string[] = [];
    try {
      const raw = localStorage.getItem(storageKeyForPrincipal(owner, CONFIG.isLocal ? 'local' : 'mainnet'));
      if (raw !== null) {
        const intent = JSON.parse(raw);
        if (!isValidIntentRecord(intent) || intent.principal !== owner) throw new Error();
        if (intent.vaultId !== null) records.push(`Vault #${intent.vaultId}`);
        if (intent.pendingAction) records.push('A saved borrowing request needs verification.');
        if (intent.mintedBlockIndices.length) records.push(`Mint blocks: ${intent.mintedBlockIndices.join(', ')}`);
      }
    } catch {
      records.push('Could not verify the saved borrowing record.');
    }
    try {
      const receipt = readDogeWithdrawal(localStorage, owner, CANISTER_IDS.CKDOGE_MINTER);
      if (receipt) {
        records.push(`Withdrawal stage: ${receipt.phase}`);
        if (receipt.approveBlock) records.push(`Approval block: ${receipt.approveBlock}`);
        if (receipt.burnBlock) records.push(`Burn block: ${receipt.burnBlock}`);
        if (receipt.txid) records.push(`Transaction ID: ${receipt.txid}`);
      }
    } catch {
      records.push('Could not verify the saved withdrawal record.');
    }
    return records;
  }

  $: records = $isConnected && $principal ? savedRecords($principal.toText()) : [];
</script>

<svelte:head><title>ckDOGE retired | Rumi</title></svelte:head>
<section class="mx-auto max-w-xl space-y-4 px-6 py-12">
  <h1 class="text-2xl font-semibold">Rumi has retired ckDOGE</h1>
  <p>Minting and borrowing are closed. Do not send DOGE to a previously generated deposit address.</p>
  <p><a class="underline" href="/vaults">View your vaults</a> to review an existing position or withdraw collateral.</p>
  {#if records.length}
    <h2 class="font-semibold">Saved on this device</h2>
    <ul class="break-all">{#each records as record}<li>{record}</li>{/each}</ul>
    <p>These records may be out of date. Check the transaction history before taking any further action.</p>
  {:else if !$isConnected}
    <p>Connect the original wallet to check for records saved in this browser.</p>
  {/if}
</section>
