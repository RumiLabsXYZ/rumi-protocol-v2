import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { mount, tick, unmount } from 'svelte';
import { Principal } from '@dfinity/principal';
const fx = vi.hoisted(() => ({ save: vi.fn(), pending: vi.fn() }));
vi.mock('../../services/stabilityPoolService', () => ({ stabilityPoolService: { setXrpPayoutPreference: fx.save, getMyNativeXrpPayouts: fx.pending }, formatTokenAmount: () => '0' }));
vi.mock('../../services/xrpVaultService', () => ({ XrpVaultService: {} }));
vi.mock('../../stores/wallet', async () => ({ walletStore: (await import('svelte/store')).writable({ principal: null }) }));
vi.mock('../../services/auth', async () => ({ walletSessionGeneration: (await import('svelte/store')).writable(0) }));
import Routing from './XrpPayoutRouting.svelte';
import { walletStore } from '../../stores/wallet';
import { walletSessionGeneration } from '../../services/auth';
import { XRP_NATIVE_PRINCIPAL_TEXT } from '../../services/xrpPayoutHelpers';
const xrp = Principal.fromText(XRP_NATIVE_PRINCIPAL_TEXT);
const old = 'r4DD8ANjzQhJUj7iLfWQFK4pKuLDP3Bnsb';
const next = 'rHb9CJAWyB4rj91VRWn96DkukG4bwdtyTh';
const position = (address?: string, tag?: number) => ({ stablecoin_balances: [[Principal.anonymous(), 1n]], native_payout_addresses: [address ? [[xrp, address]] : []], native_payout_destination_tags: [tag === undefined ? [] : [[xrp, tag]]] });
let target: HTMLElement, instance: ReturnType<typeof mount>;
const button = (label: string) => [...target.querySelectorAll('button')].find(b => b.textContent?.trim() === label)!;
const input = (placeholder: string, value: string) => { const el = target.querySelector(`input[placeholder="${placeholder}"]`) as HTMLInputElement; el.value = value; el.dispatchEvent(new Event('input', { bubbles: true })); };
beforeEach(async () => {
  vi.clearAllMocks(); fx.pending.mockResolvedValue([]); walletSessionGeneration.set(0);
  walletStore.set({ principal: Principal.fromUint8Array(Uint8Array.of(1)) } as never);
  target = document.createElement('div'); document.body.append(target);
  instance = mount(Routing, { target, props: { collateralRegistry: [{ ledger_id: xrp }] as never, userPosition: position(old, 42) as never, isConnected: true } }); await tick();
});
afterEach(async () => { await unmount(instance); target.remove(); });
it('lets a user clear a draft, cancel it and restore the saved address without submitting', async () => {
  button('Edit address').click(); await tick(); input('XRPL payout address', ''); await tick();
  expect((target.querySelector('input') as HTMLInputElement).value).toBe('');
  button('Cancel').click(); await tick(); button('Edit address').click(); await tick();
  expect((target.querySelector('input') as HTMLInputElement).value).toBe(old);
  expect(fx.save).not.toHaveBeenCalled();
});
it('renders the verified updated address and zero tag, then the verified disabled state', async () => {
  fx.save.mockResolvedValueOnce(position(next, 0)).mockResolvedValueOnce(position());
  button('Edit address').click(); await tick(); input('XRPL payout address', next); input('Tag', '0');
  button('Update').click(); await vi.waitFor(() => expect(target.textContent).toContain('routing saved'));
  expect(target.textContent).toContain(next); expect(target.textContent).toContain('Tag 0');
  expect(fx.save).toHaveBeenNthCalledWith(1, xrp, next, 0);
  button('Disable').click(); await vi.waitFor(() => expect(target.textContent).toContain('routing disabled'));
  expect(target.textContent).toContain('Not enabled'); expect(target.textContent).not.toContain(next);
  expect(fx.save).toHaveBeenNthCalledWith(2, xrp, null);
});
it('preserves the edit and saved details after a busy rejection', async () => {
  fx.save.mockRejectedValue(Error('System is busy, try again'));
  button('Edit address').click(); await tick(); input('XRPL payout address', next); button('Update').click();
  await vi.waitFor(() => expect(target.textContent).toContain('No preference change was confirmed'));
  expect((target.querySelector('input') as HTMLInputElement).value).toBe(next);
  expect(target.textContent).not.toContain('routing saved'); button('Cancel').click(); await tick();
  expect(target.textContent).toContain(old);
});
it('does not apply a late success or retain a draft after a wallet session transition', async () => {
  let resolve!: (v: unknown) => void; fx.save.mockReturnValue(new Promise(r => { resolve = r; }));
  button('Edit address').click(); await tick(); input('XRPL payout address', next); button('Update').click(); await tick();
  walletSessionGeneration.set(1); await tick(); resolve(position(next)); await tick(); await tick();
  expect(target.textContent).not.toContain('routing saved'); expect(target.querySelector('input')).toBeNull();
  expect(target.textContent).not.toContain(next);
});
