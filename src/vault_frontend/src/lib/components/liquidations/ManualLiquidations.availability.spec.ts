import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { mount, tick, unmount } from 'svelte';

vi.hoisted(() => { Object.defineProperty(window, 'matchMedia', { configurable: true, value: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }) }); });
const fx = vi.hoisted(() => ({ queue: vi.fn(), status: vi.fn(), liquidate: vi.fn(), partial: vi.fn(), stable: vi.fn(), approve: vi.fn(), allowance: vi.fn(), oisy: vi.fn() }));
vi.mock('$lib/services/protocol', () => ({ protocolService: {
  getLiquidatableVaults: fx.queue, getAllVaults: vi.fn().mockResolvedValue([]),
  getProtocolStatus: vi.fn().mockResolvedValue({ lastIcpRate: 2 }),
  liquidateVault: fx.liquidate, partialLiquidateVault: fx.partial, partialLiquidateVaultWithStable: fx.stable,
} }));
vi.mock('$lib/services/protocol/apiClient', () => ({ ApiClient: { getPublicData: fx.status } }));
vi.mock('$lib/services/protocol/walletOperations', () => ({ walletOperations: { checkIcusdAllowance: fx.allowance, approveIcusdTransfer: fx.approve }, isOisyWallet: fx.oisy }));
vi.mock('$lib/services/auth', async () => ({ walletSessionGeneration: (await import('svelte/store')).writable(0) }));
vi.mock('$lib/stores/wallet', async () => {
  const { writable } = await import('svelte/store');
  return { walletStore: Object.assign(writable({ isConnected: true, principal: { toText: () => 'owner' }, tokenBalances: { ICUSD: { formatted: '1000' } } }), { refreshBalance: vi.fn().mockResolvedValue(undefined) }) };
});
vi.mock('$lib/stores/collateralStore', () => ({ collateralStore: {
  fetchSupportedCollateral: vi.fn().mockResolvedValue([]), getCollateralInfo: () => ({ decimals: 8, price: 2, symbol: 'ICP' }), getCollateralColor: () => '#a78bfa',
} }));
vi.mock('$lib/protocol', () => ({ getLiquidationCR: () => 1.33, getMinimumCR: () => 1.5 }));
vi.mock('$lib/services/xrpVaultService', () => ({ XrpVaultService: {} }));
import Page from './ManualLiquidations.svelte';
import { walletStore } from '$lib/stores/wallet';
import { walletSessionGeneration } from '$lib/services/auth';
let target: HTMLElement;
let component: ReturnType<typeof mount>;
const vault = { vault_id: 202, owner: 'owner', borrowed_icusd_amount: 10_000_000_000, collateral_amount: 5_000_000_000, icp_margin_amount: 5_000_000_000, collateral_type: 'ryjl3-tyaaa-aaaaa-aaaba-cai', accrued_interest: 0 };
const liquidate = () => target.querySelector('.btn-liquidate') as HTMLButtonElement;
const refresh = () => (target.querySelector('.summary-refresh') as HTMLButtonElement).click();
async function ready() { await vi.waitFor(() => expect(target.querySelector('.liq-card')).toBeTruthy()); await tick(); }
async function amount() { const input=target.querySelector('.liq-input') as HTMLInputElement; input.value='5';input.dispatchEvent(new Event('input',{bubbles:true}));await tick(); }
beforeEach(() => {
  vi.clearAllMocks(); fx.oisy.mockReturnValue(true); walletSessionGeneration.set(0); walletStore.set({ isConnected: true, principal: { toText: () => 'owner' }, tokenBalances: { ICUSD: { formatted: '1000' } } } as never); fx.queue.mockResolvedValue([vault]);fx.status.mockResolvedValue([]);fx.partial.mockResolvedValue({success:false,error:'Vault #202 is locked — bot liquidation in progress'});
  target=document.createElement('div');document.body.append(target);
});
afterEach(async () => { if(component) await unmount(component);target.remove(); });

it('shows a bot-reserved row without offering a manual approval or liquidation', async () => {
  fx.status.mockResolvedValue(BigUint64Array.from([202n]));
  component=mount(Page,{target});await ready();await amount();
  expect(target.textContent).toContain('Reserved for bot liquidation');
  expect(liquidate().disabled).toBe(true);
  expect((target.querySelector('.liq-input') as HTMLInputElement).disabled).toBe(true);
  expect(fx.status).toHaveBeenCalledWith('get_bot_claim_vault_ids');
  expect(fx.approve).not.toHaveBeenCalled();expect(fx.partial).not.toHaveBeenCalled();
});
it('fails closed when public claim availability cannot be read', async () => {
  fx.status.mockRejectedValue(new Error('offline'));
  component=mount(Page,{target});await ready();await amount();
  expect(target.textContent).toContain('Could not verify liquidation availability');
  expect(liquidate().disabled).toBe(true);expect(fx.approve).not.toHaveBeenCalled();expect(fx.partial).not.toHaveBeenCalled();
});
it('keeps a fresh unlocked row usable and disables it after a later backend lock rejection', async () => {
  component=mount(Page,{target});await ready();await amount();
  expect(liquidate().disabled).toBe(false);liquidate().click();
  await vi.waitFor(()=>expect(fx.partial).toHaveBeenCalledOnce());
  await vi.waitFor(()=>expect(target.textContent).toContain('Reserved for bot liquidation'));
  expect(liquidate().disabled).toBe(true);
  liquidate().click();expect(fx.partial).toHaveBeenCalledOnce();
  refresh();await vi.waitFor(()=>expect(fx.status).toHaveBeenCalledTimes(2));
  await vi.waitFor(()=>expect(liquidate().disabled).toBe(false));
});
it('keeps manual actions disabled while refreshing availability', async () => {
  component=mount(Page,{target});await ready();await amount();
  let resolve!: (ids: bigint[]) => void;
  fx.status.mockImplementationOnce(()=>new Promise<bigint[]>(done=>{resolve=done;}));
  refresh();await tick();expect(liquidate().disabled).toBe(true);
  expect(target.textContent).toContain('Checking liquidation availability');
  resolve([]);await vi.waitFor(()=>expect(liquidate().disabled).toBe(false));
});
it('does not let an older in-flight read clear a newer backend lock rejection', async () => {
  let rejectAction!: (result: unknown) => void;
  fx.partial.mockImplementationOnce(()=>new Promise(done=>{rejectAction=done;}));
  component=mount(Page,{target});await ready();await amount();liquidate().click();
  await vi.waitFor(()=>expect(fx.partial).toHaveBeenCalledOnce());
  let resolveStatus!: (ids: bigint[]) => void;
  fx.status.mockImplementationOnce(()=>new Promise<bigint[]>(done=>{resolveStatus=done;}));
  refresh();await vi.waitFor(()=>expect(fx.status).toHaveBeenCalledTimes(2));
  expect(liquidate().textContent).toContain('Liquidating…');
  rejectAction({success:false,error:'Vault #202 is locked — bot liquidation in progress'});
  await vi.waitFor(()=>expect(target.textContent).toContain('Reserved for bot liquidation'));
  resolveStatus([]);await tick();await tick();
  expect(liquidate().disabled).toBe(true);expect(target.textContent).toContain('Reserved for bot liquidation');
});

const poolHold = 'Vault #202 has an unresolved stability-pool liquidation; retry that exact request';
it.each(['partial', 'full', 'stable', 'thrown'] as const)('blocks a pool-held vault after a %s rejection without suggesting a pool replay', async (kind) => {
  const result = { success: false, error: poolHold };
  fx.partial.mockResolvedValue(result); fx.liquidate.mockResolvedValue(result); fx.stable.mockResolvedValue(result);
  if (kind === 'thrown') fx.partial.mockRejectedValueOnce(Error(poolHold));
  component = mount(Page, { target }); await ready();
  if (kind === 'stable') {
    walletStore.update(w => ({ ...w, tokenBalances: { ...w.tokenBalances, CKUSDC: { formatted: '1000' } } } as never));
    const select = target.querySelector<HTMLSelectElement>('.token-select')!;
    select.value = 'CKUSDC'; select.dispatchEvent(new Event('change', { bubbles: true })); await tick();
  }
  await amount();
  if (kind === 'full') { (target.querySelector('.max-text') as HTMLButtonElement).click(); await tick(); }
  liquidate().click();
  await vi.waitFor(() => expect(target.textContent).toContain('Pool recovery pending'));
  expect(liquidate().disabled).toBe(true);
  expect((target.querySelector('.liq-input') as HTMLInputElement).disabled).toBe(true);
  expect((target.querySelector('.max-text') as HTMLButtonElement).disabled).toBe(true);
  expect((target.querySelector('.token-select') as HTMLSelectElement).disabled).toBe(true);
  expect(target.textContent).toContain('Manual liquidation is unavailable while Rumi reconciles the existing operation');
  expect(target.textContent).not.toContain('retry that exact request');
  expect(target.textContent).not.toContain('Reserved for bot liquidation');
  const calls = fx.partial.mock.calls.length + fx.liquidate.mock.calls.length + fx.stable.mock.calls.length;
  liquidate().click(); await tick();
  expect(fx.partial.mock.calls.length + fx.liquidate.mock.calls.length + fx.stable.mock.calls.length).toBe(calls);
  refresh(); await vi.waitFor(() => expect(fx.status).toHaveBeenCalledTimes(2)); await tick();
  expect(liquidate().disabled).toBe(true); expect(target.textContent).toContain('Pool recovery pending');
});
it('does not let an older bot-only read clear a newer pool hold', async () => {
  let finish!: (v: unknown) => void; fx.partial.mockReturnValueOnce(new Promise(r => { finish = r; }));
  component = mount(Page, { target }); await ready(); await amount(); liquidate().click();
  await vi.waitFor(() => expect(fx.partial).toHaveBeenCalledOnce());
  let read!: (ids: bigint[]) => void; fx.status.mockReturnValueOnce(new Promise(r => { read = r; }));
  refresh(); await vi.waitFor(() => expect(fx.status).toHaveBeenCalledTimes(2));
  finish({ success: false, error: poolHold });
  await vi.waitFor(() => expect(target.textContent).toContain('Pool recovery pending'));
  read([]); await tick(); await tick();
  expect(liquidate().disabled).toBe(true); expect(target.textContent).not.toContain('retry that exact request');
});
it('does not render an old session error after the wallet session changes', async () => {
  let finish!: (v: unknown) => void; fx.partial.mockReturnValueOnce(new Promise(r => { finish = r; }));
  component = mount(Page, { target }); await ready(); await amount(); liquidate().click();
  await vi.waitFor(() => expect(fx.partial).toHaveBeenCalledOnce());
  walletSessionGeneration.set(1); await tick();
  finish({ success: false, error: 'old-session failure' }); await tick(); await tick();
  expect(target.textContent).not.toContain('old-session failure');
});
it('stops before an allowance approval when the wallet changes during its check', async () => {
  fx.oisy.mockReturnValue(false);
  let allowance!: (v: bigint) => void; fx.allowance.mockReturnValueOnce(new Promise(r => { allowance = r; }));
  component = mount(Page, { target }); await ready(); await amount(); liquidate().click();
  await vi.waitFor(() => expect(fx.allowance).toHaveBeenCalledOnce());
  walletSessionGeneration.set(1); allowance(0n); await tick(); await tick();
  expect(fx.approve).not.toHaveBeenCalled(); expect(fx.partial).not.toHaveBeenCalled();
});
