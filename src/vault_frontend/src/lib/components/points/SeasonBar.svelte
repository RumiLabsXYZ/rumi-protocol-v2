<script lang="ts">
  import { POINTS_ENABLED } from '$lib/config';
</script>

{#if POINTS_ENABLED}
  <a class="season-bar" href="/points">
    <span class="season-dot" aria-hidden="true"></span>
    <span><strong>Season 2 airdrop</strong> · Join in</span>
    <span aria-hidden="true">→</span>
  </a>
{/if}

<style>
  .season-bar {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: .5rem;
    margin-bottom: 1rem;
    padding: .375rem .625rem;
    border: 1px solid rgba(52, 211, 153, .4);
    border-radius: .5rem;
    background: rgba(16, 185, 129, .14);
    color: #6ee7b7;
    font-size: .8125rem;
    line-height: 1.25rem;
    text-decoration: none;
    white-space: nowrap;
    transition: background .15s, border-color .15s;
  }
  .season-bar:hover {
    background: rgba(16, 185, 129, .24);
    border-color: #34d399;
  }
  .season-bar:focus-visible {
    outline: 2px solid #6ee7b7;
    outline-offset: 3px;
  }
  .season-dot {
    width: .375rem;
    height: .375rem;
    flex-shrink: 0;
    border-radius: 50%;
    background: #34d399;
  }
</style>
