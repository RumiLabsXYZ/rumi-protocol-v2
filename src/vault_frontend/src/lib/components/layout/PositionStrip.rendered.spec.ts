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
  expect(target.textContent?.match(/Net Position/g)).toHaveLength(1);
  for (const text of ['Vault equity', 'Stability Pool deposits', '3Pool (wallet-held', 'Net =', 'Some position values']) expect(target.textContent).not.toContain(text);
  expect(target.querySelector('#position-breakdown')).toBeNull();
  expect(target.querySelector('[aria-controls="position-details"]')?.getAttribute('aria-expanded')).toBe('false');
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

const detailsButton = () => target.querySelector<HTMLButtonElement>('[aria-controls="position-details"]')!;
const details = () => target.querySelector<HTMLElement>('#position-details');
it('opens only the three dynamic net components beside the info trigger', async () => {
  await vi.waitFor(() => expect(target.querySelector('.net-value')?.textContent).toBe('$3,026.71'));
  expect(details()).toBeNull();
  detailsButton().click(); await settle();
  await vi.waitFor(() => expect(details()?.textContent).toContain('$125.00'));
  expect(detailsButton().getAttribute('aria-expanded')).toBe('true');
  expect(details()?.getAttribute('role')).toBe('region');
  expect([...details()!.querySelectorAll('dt')].map(x => x.textContent)).toEqual(['Vault equity', 'Stability Pool', '3USD in wallet']);
  expect([...details()!.querySelectorAll('dd')].map(x => x.textContent)).toEqual(['$2,889.71', '$125.00', '$12.00']);
  expect(target.querySelector('.net-value')?.textContent).toBe('$3,026.71');
  expect(target.querySelector('.breakdown,.pill,#position-breakdown')).toBeNull();
  expect(target.textContent).not.toContain('Show breakdown');
  expect(target.textContent).not.toContain('Net =');
  detailsButton().click(); await settle(); expect(details()).toBeNull();
});
it('dismisses the overlay on Escape and returns focus to its trigger', async () => {
  detailsButton().focus(); detailsButton().click(); await settle();
  window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })); await settle();
  expect(details()).toBeNull(); expect(detailsButton().getAttribute('aria-expanded')).toBe('false');
  expect(document.activeElement).toBe(detailsButton());
});
it('dismisses outside clicks but retains the overlay when its contents are clicked', async () => {
  detailsButton().click(); await settle(); details()!.click(); await settle(); expect(details()).not.toBeNull();
  document.body.click(); await settle(); expect(details()).toBeNull();
});
it('dismisses when keyboard focus moves outside', async () => {
  detailsButton().click(); await settle();
  const outside = document.createElement('button'); document.body.append(outside);
  try { outside.focus(); await settle(); expect(details()).toBeNull(); } finally { outside.remove(); }
});
it('closes old-owner details on session change and ignores a late pool read', async () => {
  detailsButton().click(); await settle();
  let resolve!: (v: unknown) => void; fx.sp.mockReturnValueOnce(new Promise(r => { resolve = r; }));
  walletSessionGeneration.set(1); await settle(); expect(details()).toBeNull();
  fx.sp.mockResolvedValue({ total_usd_value_e8s: 0n }); fx.lp.mockResolvedValue(0n);
  principal.set(Principal.fromUint8Array(Uint8Array.of(2))); walletSessionGeneration.set(2); await settle();
  resolve({ total_usd_value_e8s: 999_00000000n }); await settle();
  detailsButton().click(); await settle();
  await vi.waitFor(() => expect(details()?.querySelectorAll('dd')[1]?.textContent).toBe('$0.00'));
  expect(details()?.textContent).not.toContain('$999.00');
});
it('preserves the minus sign and visible risk warning without changing net accounting', async () => {
  userVaults.set([{ vaultId: 1, collateralType: 'aaaaa-aa', collateralAmount: 1000, borrowedIcusd: 5000 }] as never); await settle();
  await vi.waitFor(() => expect(target.querySelector('.net-value')?.textContent).toBe('-$1,863.00'));
  expect(target.querySelector('.health-danger')?.textContent).toBe('At risk');
  detailsButton().click(); await settle(); expect(details()?.textContent).toContain('-$2,000.00');
});
it('shows unavailable only for the missing component and never substitutes zero', async () => {
  fx.sp.mockRejectedValue(Error('offline')); walletSessionGeneration.set(1); await settle();
  detailsButton().click(); await settle();
  await vi.waitFor(() => expect(target.querySelector('[aria-label="Refresh position"]')).not.toBeNull());
  expect([...details()!.querySelectorAll('dd')].map(x => x.textContent)).toEqual(['$2,889.71', '—', '$12.00']);
  expect(target.querySelector('.net-value')?.textContent).toBe('—');
});
it('withholds old vault metrics and health while a refreshed vault read is unresolved', async () => {
  let resolve!: (v: unknown) => void; fx.fetch.mockReturnValueOnce(new Promise(r => { resolve = r; }));
  walletSessionGeneration.set(1); await settle();
  expect(target.querySelector('.net-value')?.textContent).toBe('—');
  expect(target.querySelector('.health-label')).toBeNull();
  expect([...target.querySelectorAll('.supporting-cell .cell-val')].map(x => x.childNodes[0].textContent)).toEqual(['—', '—']);
  detailsButton().click(); await settle(); expect(details()!.querySelector('dd')?.textContent).toBe('—');
  resolve(undefined); await settle(); await vi.waitFor(() => expect(target.querySelector('.net-value')?.textContent).toBe('$3,026.71'));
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
  expect(detailsButton()).not.toBeNull();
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
