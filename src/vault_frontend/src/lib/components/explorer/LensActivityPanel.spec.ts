import { mount, unmount } from 'svelte';
import { expect, it, vi } from 'vitest';
import LensActivityPanel from './LensActivityPanel.svelte';
import type { DisplayEvent } from '$utils/displayEvent';

const { table } = vi.hoisted(() => ({ table: vi.fn() }));
vi.mock('./MixedEventsTable.svelte', () => ({ default: table }));
vi.mock('$services/explorer/explorerService', () => ({
  fetchEvents: async () => ({ total: 0n, events: [] }),
  fetchAllVaults: async () => [],
  fetchThreePoolSwapEventsCombined: async () => [],
  fetch3PoolLiquidityEventsCombined: async () => [],
  fetchAmmSwapEventCount: async () => 0n,
  fetchAmmLiquidityEventCount: async () => 0n,
  fetchAmmAdminEventCount: async () => 0n,
  fetch3PoolAdminEventCount: async () => 0n,
  fetchAmmSwapEvents: async () => [],
  fetchAmmLiquidityEvents: async () => [],
  fetchAmmAdminEvents: async () => [],
  fetch3PoolAdminEvents: async () => [],
  fetchStabilityPoolEventCount: async () => 25n,
  fetchStabilityPoolEvents: async () => Array.from({ length: 25 }, (_, id) => ({
    id, timestamp: id + 1,
    event_type: id >= 13 ? { LiquidationNotification: { vault_count: 1 } }
      : id === 12 ? { InterestReceived: {} }
      : { LiquidationExecuted: { success: id % 2 === 0 } },
  })),
}));

it.each(['all', 'stability_pool'] as const)('selects the latest eligible rows for %s', async scope => {
  table.mockClear();
  const target = document.createElement('div');
  const component = mount(LensActivityPanel, { target, props: { scope } });
  try {
    await vi.waitFor(() => expect(table).toHaveBeenCalled());
    const events: DisplayEvent[] = table.mock.calls[0][1].events;
    const newest = scope === 'all' ? 11 : 24;
    expect(events.map(e => Number(e.globalIndex))).toEqual(Array.from({ length: 12 }, (_, i) => newest - i));
    expect(target.querySelector('a')?.getAttribute('href')).toBe('/explorer/activity');
  } finally {
    await unmount(component);
  }
});
