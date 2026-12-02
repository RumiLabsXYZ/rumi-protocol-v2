<script lang="ts">
  export let userPosition: any = null;
</script>
<div>{userPosition?.native_payout_addresses?.[0]?.[0]?.[1] ?? 'No position loaded'}</div>
