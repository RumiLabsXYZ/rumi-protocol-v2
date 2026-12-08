<script lang="ts">
  import { POINTS_ENABLED } from '$lib/config';
</script>

{#if POINTS_ENABLED}
  <a class="season-bar" href="/points">
    <span class="season-title">Season 2 airdrop</span>
    <span class="season-cta">Join in <span aria-hidden="true">→</span></span>
  </a>
{/if}

<style>
  .season-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: .25rem 1rem;
    min-height: 2.75rem;
    margin-bottom: 1rem;
    padding: .625rem 1rem;
    border: 1px solid rgba(52, 211, 153, .14);
    border-radius: .5rem;
    background: var(--rumi-action-dim);
    color: var(--rumi-text-primary);
    font-size: .9375rem;
    line-height: 1.25rem;
    text-decoration: none;
    white-space: nowrap;
    transition: background .15s, border-color .15s;
  }
  .season-bar:hover {
    background: rgba(52, 211, 153, .16);
    border-color: var(--rumi-border-accent);
  }
  .season-bar:focus-visible {
    outline: 2px solid var(--rumi-action-bright);
    outline-offset: 3px;
  }
  .season-title { font-weight: 600; }
  .season-cta {
    display: inline-flex;
    align-items: center;
    gap: .375rem;
    color: var(--rumi-action-bright);
    font-size: .875rem;
    font-weight: 600;
  }
  .season-bar:hover .season-cta { text-decoration: underline; text-underline-offset: .1875rem; }
</style>
