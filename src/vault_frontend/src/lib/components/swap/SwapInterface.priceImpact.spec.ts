import { mount, unmount, tick } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { Principal } from '@dfinity/principal';
import type { SwapRoute } from '../../services/swapRouter';
const fx = vi.hoisted(() => ({ quote: vi.fn(), execute: vi.fn() }));
vi.mock('../../services/auth', async () => {
  const { writable } = await import('svelte/store');
  return { currentWalletType: writable('oisy'), walletSessionGeneration: writable(0) };
});
vi.mock('../../stores/wallet', async () => {
  const { writable } = await import('svelte/store');
  return { walletStore: Object.assign(writable({ isConnected: true, principal: null, tokenBalances: {} }), { refreshBalance: vi.fn() }) };
});
vi.mock('../../services/ammService', () => ({
  AMM_SWAP_V2_READY: false,
  AMM_TOKENS: [
    { ledgerId: 'icUSD', symbol: 'icUSD', decimals: 8, balanceKey: 'ICUSD' },
    { ledgerId: 'ckUSDC', symbol: 'ckUSDC', decimals: 6, balanceKey: 'CKUSDC' },
    { ledgerId: 'ckUSDT', symbol: 'ckUSDT', decimals: 6, balanceKey: 'CKUSDT' }
  ],
  ammService: { getHeldOperations: () => [] },
  parseTokenAmount: (value: string, decimals: number) => { const [whole, fraction = ''] = value.split('.'); return BigInt(whole) * 10n ** BigInt(decimals) + BigInt(fraction.padEnd(decimals, '0').slice(0, decimals)); },
  formatTokenAmount: (value: bigint, decimals: number) => (Number(value) / 10 ** decimals).toFixed(decimals)
}));
vi.mock('../../services/swapRouter', () => ({ resolveRoute: fx.quote, executeRoute: fx.execute,
  preWarmOisySigner: vi.fn().mockResolvedValue(undefined), preWarmOisyFees: vi.fn().mockResolvedValue(undefined),
  checkIcpswapUnusedBalances: vi.fn().mockResolvedValue([]), recoverIcpswapBalance: vi.fn(), preWarmRecovery: vi.fn(), AMM1_ROUTING_PAUSED: true }));
vi.mock('../../services/ledgerFeeService', () => ({ fetchLedgerFee: vi.fn(), getCachedLedgerFee: () => 10n }));
vi.mock('../../config', () => ({ CANISTER_IDS: {} }));
vi.mock('../../services/protocol/oisyResilience', () => ({ callWithOisyFalseNegativeGuard: vi.fn(), isOisyLandedSentinel: () => false, isOisyArrFalseNegative: () => false }));
vi.mock('../../services/tokenService', () => ({ TokenService: { getTokenBalance: vi.fn().mockResolvedValue(0n) } }));
vi.mock('../../services/swapOisySigner', () => ({ inspectOisySwapAccount: vi.fn() }));
import SwapInterface from './SwapInterface.svelte';
import { walletStore } from '../../stores/wallet';
import { walletSessionGeneration } from '../../services/auth';
const route = (gross = 250213100n, fee = 828437n): SwapRoute => ({ type: 'three_pool_swap', selectedVenue: 'three_pool', pathDisplay: 'icUSD → ckUSDC', hops: 1, grossOutput: gross, estimatedOutput: gross - 10000n, swapFeeOutput: fee, feeDisplay: '0.33%' });
const ref = () => route(996626n, 3199n);
let target: HTMLDivElement, component: ReturnType<typeof mount>;
const settle = async () => { await tick(); await Promise.resolve(); await tick(); };
const amount = async (value: string) => { const input = target.querySelector<HTMLInputElement>('.amount-input')!; input.value = value; input.dispatchEvent(new Event('input', { bubbles: true })); await tick(); };
const advance = async () => { await vi.advanceTimersByTimeAsync(450); await settle(); };
const impact = () => [...target.querySelectorAll('.info-row')].find(row => row.querySelector('.info-label')?.textContent === 'Price impact')?.querySelector('.info-value');
beforeEach(async () => {
  vi.useFakeTimers(); vi.clearAllMocks(); walletSessionGeneration.set(0);
  walletStore.set({ isConnected: true, principal: Principal.fromUint8Array(Uint8Array.of(1)), tokenBalances: {} } as never);
  fx.quote.mockImplementation(async (_from, _to, input) => input === 100000000n ? ref() : route());
  target = document.createElement('div'); document.body.append(target); component = mount(SwapInterface, { target }); await settle();
});
afterEach(async () => { await unmount(component); target.remove(); vi.useRealTimers(); });
it('renders the exact customer quote as 0.01% without warning and preserves net receive', async () => {
  await amount('251.10580216'); await advance();
  expect(target.querySelector('.output-display')?.textContent).toContain('250.203100');
  expect(impact()?.textContent).toBe('0.01%');
  expect(impact()?.classList.contains('impact-warn')).toBe(false);
  expect(impact()?.classList.contains('impact-danger')).toBe(false);
  expect(fx.quote.mock.calls[1][3]).toEqual({ venue: 'three_pool' });
  expect(fx.execute).not.toHaveBeenCalled();
});
it('shows unavailable if the router silently falls back to a different reference venue', async () => {
  fx.quote.mockImplementation(async (_from, _to, input) => input === 100000000n ? { ...ref(), type: 'icpswap_stable_direct', selectedVenue: 'icpswap_icusd_ckusdc' } : route());
  await amount('251.10580216'); await advance();
  expect(impact()?.textContent).toBe('Unavailable');
  expect(impact()?.classList.contains('impact-warn')).toBe(false);
});
it('ignores a late reference when the amount has changed', async () => {
  let oldReference!: (v: SwapRoute) => void;
  fx.quote.mockImplementationOnce(async () => route()).mockImplementationOnce(() => new Promise(r => { oldReference = r; }));
  await amount('251.10580216'); await advance();
  fx.quote.mockImplementation(async (_from, _to, input) => input === 100000000n ? route(997000n, 3000n) : route(498500000n, 1500000n));
  await amount('500'); await advance();
  expect(impact()?.textContent).toBe('0.00%');
  oldReference(route(1040000n, 0n)); await settle();
  expect(impact()?.textContent).toBe('0.00%');
  expect(target.querySelector('.output-display')?.textContent).toContain('498.490000');
});
it('does not publish a late reference after a same-owner session change', async () => {
  let oldReference!: (v: SwapRoute) => void;
  fx.quote.mockImplementationOnce(async () => route()).mockImplementationOnce(() => new Promise(r => { oldReference = r; }));
  await amount('251.10580216'); await advance();
  walletSessionGeneration.set(1); await settle();
  oldReference(ref()); await settle();
  expect(impact()).toBeUndefined();
  await advance(); expect(impact()?.textContent).toBe('0.01%');
});
it('requotes a changed destination without letting the old destination reference win', async () => {
  let oldReference!: (v: SwapRoute) => void;
  fx.quote.mockImplementationOnce(async () => route()).mockImplementationOnce(() => new Promise(r => { oldReference = r; }));
  await amount('251.10580216'); await advance();
  (target.querySelectorAll('.token-selector')[1] as HTMLButtonElement).click(); await tick();
  const option = [...target.querySelectorAll<HTMLButtonElement>('.token-option')].find(b => b.textContent?.includes('ckUSDT'))!;
  option.click(); await tick(); await advance();
  expect(fx.quote.mock.calls.at(-1)?.[1].symbol).toBe('ckUSDT');
  expect(impact()?.textContent).toBe('0.01%');
  oldReference(route(1040000n, 0n)); await settle();
  expect(impact()?.textContent).toBe('0.01%');
});
it('keeps the current request loading when an older quote fails', async () => {
  let oldFail!: (e: Error) => void, currentResolve!: (v: SwapRoute) => void;
  fx.quote.mockImplementationOnce(() => new Promise((_r, reject) => { oldFail = reject; }));
  await amount('251.10580216'); await advance();
  fx.quote.mockImplementationOnce(() => new Promise(r => { currentResolve = r; }));
  await amount('500'); await advance();
  oldFail(Error('old quote failure')); await settle();
  expect(target.textContent).not.toContain('old quote failure');
  expect(target.querySelector('.output-display')?.textContent).toContain('Fetching quote');
  currentResolve(route(498500000n, 1500000n));
  await vi.waitFor(() => expect(impact()?.textContent).toBe('-0.02%'));
});
it('does not mark favorable execution as an adverse impact warning', async () => {
  fx.quote.mockImplementation(async (_from, _to, input) => input === 100000000n ? ref() : route(275000000n, 0n));
  await amount('251.10580216'); await advance();
  expect(impact()?.classList.contains('impact-favorable')).toBe(true);
  expect(impact()?.classList.contains('impact-danger')).toBe(false);
  expect(impact()?.classList.contains('impact-warn')).toBe(false);
  expect(fx.execute).not.toHaveBeenCalled();
});

it('binds a user-selected venue and its reference to the same provider', async () => {
  const provider = 'icpswap_icusd_ckusdc';
  const alternatives = [{ id: 'three_pool', label: 'Rumi 3pool', estimatedOutput: 250203100n }, { id: provider, label: 'ICPswap icUSD/ckUSDC', estimatedOutput: 261140034n }];
  fx.quote.mockImplementation(async (_from, _to, input, options) => {
    if (options?.venue === provider) {
      const gross = input === 100000000n ? 1040000n : 261150034n;
      return { ...route(gross, 0n), type: 'icpswap_stable_direct', selectedVenue: provider, alternatives,
        providerQuote: { provider, label: 'ICPswap', amountOut: gross, feeDisplay: '0.30%', priceImpactBps: 0, meta: { poolCanisterId: 'pool-a' } } };
    }
    return input === 100000000n ? ref() : { ...route(), alternatives };
  });
  await amount('251.10580216'); await advance();
  (target.querySelector('.provider-pill-btn') as HTMLButtonElement).click(); await tick();
  const option = [...target.querySelectorAll<HTMLButtonElement>('.venue-option')].find(b => b.textContent?.includes('ICPswap'))!;
  option.click(); await tick(); await advance();
  expect(fx.quote.mock.calls.at(-2)?.[3]).toEqual({ venue: provider });
  expect(fx.quote.mock.calls.at(-1)?.[3]).toEqual({ venue: provider });
  expect(impact()?.textContent).toBe('0.00%');
  expect(fx.execute).not.toHaveBeenCalled();
});
