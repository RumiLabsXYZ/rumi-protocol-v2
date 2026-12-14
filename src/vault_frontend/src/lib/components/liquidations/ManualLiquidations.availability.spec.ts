import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { mount, tick, unmount } from 'svelte';

vi.hoisted(() => { Object.defineProperty(window, 'matchMedia', { configurable: true, value: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }) }); });
const fx = vi.hoisted(() => ({ queue: vi.fn(), status: vi.fn(), liquidate: vi.fn(), partial: vi.fn(), stable: vi.fn(), approve: vi.fn(), allowance: vi.fn(), current: vi.fn() }));
vi.mock('$lib/services/protocol', () => ({ protocolService: {
  getLiquidatableVaults: fx.queue, getAllVaults: vi.fn().mockResolvedValue([]),
  getProtocolStatus: vi.fn().mockResolvedValue({ lastIcpRate: 2 }),
  liquidateVault: fx.liquidate, partialLiquidateVault: fx.partial, partialLiquidateVaultWithStable: fx.stable,
} }));
vi.mock('$lib/services/protocol/apiClient', () => ({ ApiClient: { getPublicData: fx.status } }));
vi.mock('$lib/services/protocol/walletOperations', () => ({ walletOperations: { checkIcusdAllowance: fx.allowance, approveIcusdTransfer: fx.approve }, isOisyWallet: () => true, captureActionBoundContext: () => ({ expectedPrincipalText: "owner", assertCurrent: fx.current }), assertActionBoundContextCurrent: () => { if (!fx.current()) throw new Error("Wallet session changed"); } }));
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
let target: HTMLElement;
let component: ReturnType<typeof mount>;
const vault = { vault_id: 202, owner: 'owner', borrowed_icusd_amount: 10_000_000_000, collateral_amount: 5_000_000_000, icp_margin_amount: 5_000_000_000, collateral_type: 'ryjl3-tyaaa-aaaaa-aaaba-cai', accrued_interest: 0 };
const liquidate = () => target.querySelector('.btn-liquidate') as HTMLButtonElement;
const refresh = () => (target.querySelector('.summary-refresh') as HTMLButtonElement).click();
async function ready() { await vi.waitFor(() => expect(target.querySelector('.liq-card')).toBeTruthy()); await tick(); }
async function amount() { const input=target.querySelector('.liq-input') as HTMLInputElement; input.value='5';input.dispatchEvent(new Event('input',{bubbles:true}));await tick(); }
beforeEach(() => {
  localStorage.clear();vi.clearAllMocks();fx.current.mockReturnValue(true);fx.queue.mockResolvedValue([vault]);fx.status.mockResolvedValue([]);fx.partial.mockResolvedValue({success:false,error:'Vault #202 is locked — bot liquidation in progress'});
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

it('keeps signer feedback visible after refreshing availability', async () => {
  fx.partial.mockResolvedValueOnce({success:false,error:'OISY is using a different account from the connected Rumi account.'});
  component=mount(Page,{target});await ready();await amount();liquidate().click();
  await vi.waitFor(()=>expect(target.querySelector('[role="alert"]')?.textContent).toContain('different account'));
  refresh();await vi.waitFor(()=>expect(fx.status).toHaveBeenCalledTimes(2));await tick();
  expect(target.querySelector('[role="alert"]')?.textContent).toContain('different account');
  expect(fx.partial).toHaveBeenCalledOnce();
});
it('keeps an uncertain outcome disabled across refresh without submitting another action', async () => {
  fx.partial.mockResolvedValueOnce({success:false,manualLiquidationNeedsReview:true,error:'Approval outcome unknown. Check the original account.'});
  component=mount(Page,{target});await ready();await amount();liquidate().click();
  await vi.waitFor(()=>expect(target.textContent).toContain('Approval outcome unknown'));
  expect(liquidate().disabled).toBe(true);
  refresh();await vi.waitFor(()=>expect(fx.status).toHaveBeenCalledTimes(2));await tick();
  expect(liquidate().disabled).toBe(true);expect(target.textContent).toContain('Approval outcome unknown');
  liquidate().click();expect(fx.partial).toHaveBeenCalledOnce();expect(fx.approve).not.toHaveBeenCalled();
});
it('does not report success or start follow-up actions after a session changes in flight', async () => {
  let resolve!: (r: unknown) => void;
  fx.partial.mockImplementationOnce(()=>new Promise(done=>{resolve=done;}));
  component=mount(Page,{target});await ready();await amount();liquidate().click();
  await vi.waitFor(()=>expect(fx.partial).toHaveBeenCalledOnce());
  fx.current.mockReturnValue(false);resolve({success:true});
  await vi.waitFor(()=>expect(target.textContent).toContain('Wallet session changed'));
  expect(target.querySelector('.msg-success')).toBeNull();expect(fx.partial).toHaveBeenCalledOnce();
  expect(liquidate().disabled).toBe(true);
  expect(localStorage.getItem('rumi_manual_liquidation_review_v1:owner:202')).toBe('pending');
  // The original account must remain stopped after a real component remount.
  await unmount(component);fx.current.mockReturnValue(true);
  component=mount(Page,{target});await ready();await amount();
  expect((target.querySelector('.liq-input') as HTMLInputElement).disabled).toBe(true);
  expect(liquidate().disabled).toBe(true);
  expect(target.textContent).toContain('Previous liquidation outcome needs review');
  expect(fx.partial).toHaveBeenCalledOnce();expect(fx.approve).not.toHaveBeenCalled();
});
