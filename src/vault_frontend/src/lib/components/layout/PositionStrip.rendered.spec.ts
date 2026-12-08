import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { mount, tick, unmount } from 'svelte';
import { Principal } from '@dfinity/principal';
const fx = vi.hoisted(() => ({ sp: vi.fn(), lp: vi.fn(), price: vi.fn(), fetch: vi.fn() }));
vi.mock('$lib/services/stabilityPoolService', () => ({ stabilityPoolService: { getUserPosition: fx.sp } }));
vi.mock('$lib/services/threePoolService', () => ({ threePoolService: { getLpBalance: fx.lp, getPoolStatus: fx.price } }));
vi.mock('$lib/stores/wallet', async () => { const { writable } = await import('svelte/store'); return { isConnected: writable(true), principal: writable(null) }; });
vi.mock('$lib/services/auth', async () => ({ walletSessionGeneration: (await import('svelte/store')).writable(0) }));
vi.mock('$lib/stores/appDataStore', async () => { const { writable } = await import('svelte/store'); return { userVaults: writable([]), isLoadingVaults: writable(false), appDataStore: { fetchUserVaults: fx.fetch } }; });
vi.mock('$lib/stores/collateralStore', async () => ({ collateralStore: (await import('svelte/store')).writable({ collaterals: [] }) }));
vi.mock('$lib/stores/permissionStore', async () => ({ permissionStore: (await import('svelte/store')).writable({ initialized: true, canViewVaults: true }) }));
vi.mock('$lib/stores/developer', async () => ({ developerAccess: (await import('svelte/store')).writable(false) }));
vi.mock('$lib/config', () => ({ isDevelopment: false, CANISTER_IDS: { ICP_LEDGER: 'aaaaa-aa' } }));
import Strip from './PositionStrip.svelte';
import { principal, isConnected } from '$lib/stores/wallet';
import { walletSessionGeneration } from '$lib/services/auth';
import { userVaults, isLoadingVaults } from '$lib/stores/appDataStore';
import { collateralStore } from '$lib/stores/collateralStore';
let target: HTMLElement, instance: ReturnType<typeof mount>;
const settle = async () => { await tick(); await Promise.resolve(); await tick(); };
beforeEach(async () => {
  vi.stubGlobal('ResizeObserver', class { observe() {} unobserve() {} disconnect() {} });
  vi.resetAllMocks(); isConnected.set(true); isLoadingVaults.set(false); localStorage.setItem('rumi:positionStrip:expanded', '1');
  fx.sp.mockResolvedValue({ total_usd_value_e8s: 125_00000000n }); fx.lp.mockResolvedValue(10_00000000n);
  fx.price.mockResolvedValue({ virtual_price: 1_200_000_000_000_000_000n }); fx.fetch.mockResolvedValue(undefined);
  principal.set(Principal.fromUint8Array(Uint8Array.of(1))); walletSessionGeneration.set(0);
  userVaults.set([{ vaultId: 1, collateralType: 'aaaaa-aa', collateralAmount: 1000, borrowedIcusd: 110.29 }] as never);
  collateralStore.set({ collaterals: [{ principal: 'aaaaa-aa', symbol: 'ICP', price: 3, minimumCr: 1.5 }] } as never);
  target = document.createElement('div'); document.body.append(target); instance = mount(Strip, { target }); await settle();
});
afterEach(async () => { await unmount(instance); target.remove(); });
it('shows one net total and no added explanatory row, even with the old expanded preference', async () => {
  await vi.waitFor(() => expect(target.querySelector('.net-value')?.textContent).toBe('$3,026.71'));
  expect(target.textContent?.match(/Net position/g)).toHaveLength(1);
  for (const text of ['Vault equity', 'Stability Pool deposits', '3Pool (wallet-held', 'Net =', 'Some position values']) expect(target.textContent).not.toContain(text);
  expect(target.querySelector('#position-breakdown')).toBeNull();
  expect(target.querySelector('[aria-controls="position-breakdown"]')?.getAttribute('aria-expanded')).toBe('false');
  for (const label of ['Collateral', 'Borrowed', 'Overall CR', 'Healthy']) expect(target.textContent).toContain(label);
});
it('withholds net after a failed pool read and retains inline recovery without an extra row', async () => {
  fx.sp.mockRejectedValue(Error('offline')); walletSessionGeneration.set(1); await settle();
  await vi.waitFor(() => expect(target.querySelector('[aria-label="Refresh position"]')).not.toBeNull());
  expect(target.querySelector('.net-value')?.textContent).toBe('—');
  expect(target.textContent).not.toContain('$3,026.71');
  expect(target.querySelector('#position-breakdown')).toBeNull();
});
it('ignores late pool balances from a previous wallet session', async () => {
  let resolve!: (v: unknown) => void; fx.sp.mockReturnValueOnce(new Promise(r => { resolve = r; }));
  walletSessionGeneration.set(1); await settle();
  fx.sp.mockResolvedValue({ total_usd_value_e8s: 0n }); fx.lp.mockResolvedValue(0n);
  walletSessionGeneration.set(2); principal.set(Principal.fromUint8Array(Uint8Array.of(2))); await settle();
  resolve({ total_usd_value_e8s: 999_00000000n }); await settle();
  await vi.waitFor(() => expect(target.querySelector('.net-value')?.textContent).toBe('$2,889.71'));
  expect(target.textContent).not.toContain('$999.00');
});

it('discloses only preexisting per-token details and leaves net in the first row', async () => {
  await vi.waitFor(() => expect(target.querySelector('.net-value')?.textContent).toBe('$3,026.71'));
  const button = target.querySelector<HTMLButtonElement>('[aria-controls="position-breakdown"]')!;
  expect(button.getAttribute('aria-expanded')).toBe('false');
  button.click(); await settle();
  expect(button.getAttribute('aria-expanded')).toBe('true');
  const details = target.querySelector('#position-breakdown')!;
  expect(details.textContent).toContain('ICP');
  expect(details.textContent).toContain('$3,000.00');
  expect(details.textContent).not.toContain('Net position');
  expect(details.textContent).not.toContain('Vault equity');
  expect(target.querySelector('.net-value')?.textContent).toBe('$3,026.71');
  button.click(); await settle();
  expect(target.querySelector('#position-breakdown')).toBeNull();
});
it.each([
  ['SP only', 125_00000000n, 0n, '$125.00'],
  ['wallet 3USD only', 0n, 10_00000000n, '$12.00'],
  ['SP and directly held 3USD', 125_00000000n, 10_00000000n, '$137.00'],
  ['confirmed empty account', 0n, 0n, '$0.00'],
])('includes %s without requiring a vault', async (_label, sp, lp, expected) => {
  userVaults.set([]);
  fx.sp.mockResolvedValue({ total_usd_value_e8s: sp }); fx.lp.mockResolvedValue(lp);
  walletSessionGeneration.set(1); await settle();
  await vi.waitFor(() => expect(target.querySelector('.net-cell')?.textContent).toContain(expected));
  expect(target.querySelector('.strip')).not.toBeNull();
  expect(target.querySelector('[aria-controls="position-breakdown"]')).toBeNull();
  expect(target.querySelector('#position-breakdown')).toBeNull();
});
it('keeps missing collateral prices unavailable instead of showing a partial net', async () => {
  collateralStore.set({ collaterals: [] } as never); await settle();
  expect(target.querySelector('.net-cell')?.textContent).toContain('—');
  expect(target.textContent).not.toContain('Vault equity');
});
it('recovers a failed vault read through the inline refresh', async () => {
  fx.fetch.mockRejectedValueOnce(Error('vaults offline'));
  walletSessionGeneration.set(1); await settle();
  await vi.waitFor(() => expect(target.querySelector('[aria-label="Refresh position"]')).not.toBeNull());
  expect(target.querySelector('.net-cell')?.textContent).toContain('—');
  const refresh = target.querySelector<HTMLButtonElement>('[aria-label="Refresh position"]')!;
  refresh.click(); await settle();
  await vi.waitFor(() => expect(target.querySelector('.net-cell')?.textContent).toContain('$3,026.71'));
  expect(fx.fetch).toHaveBeenLastCalledWith(Principal.fromUint8Array(Uint8Array.of(1)), true);
});
it('cannot show the previous total while the new wallet is loading', async () => {
  let resolve!: (value: unknown) => void;
  fx.sp.mockReturnValueOnce(new Promise(r => { resolve = r; }));
  userVaults.set([]); principal.set(Principal.fromUint8Array(Uint8Array.of(2)));
  walletSessionGeneration.set(1); await settle();
  expect(target.querySelector('.net-cell')?.textContent).toContain('—');
  expect(target.textContent).not.toContain('$3,026.71');
  resolve({ total_usd_value_e8s: 200_00000000n }); await settle();
  await vi.waitFor(() => expect(target.querySelector('.net-cell')?.textContent).toContain('$212.00'));
});
it('hides all position values on disconnect', async () => {
  isConnected.set(false); principal.set(null); await settle();
  expect(target.querySelector('.strip')).toBeNull();
  expect(target.querySelector('#position-breakdown')).toBeNull();
});
