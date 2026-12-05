import { expect, it, vi } from 'vitest';
import type { SwapRoute } from '../../services/swapRouter';
import type { ProviderQuote } from '../../services/providers/types';
import type { AmmToken } from '../../services/ammService';
import { compareSwapPriceImpact, quoteSwapPriceImpact, formatSwapPriceImpact, swapPriceImpactWarning } from './swapPriceImpact';
const route = (out: bigint, fee: bigint): SwapRoute => ({ type: 'three_pool_swap', selectedVenue: 'three_pool', pathDisplay: 'icUSD → ckUSDC', hops: 1, grossOutput: out, estimatedOutput: out - 10000n, swapFeeOutput: fee, feeDisplay: '0.33% (rebalancing)' });
const from = { ledgerId: 'icUSD', symbol: 'icUSD', decimals: 8 } as AmmToken;
const to = { ledgerId: 'ckUSDC', symbol: 'ckUSDC', decimals: 6 } as AmmToken;
const input = 25_110_580_216n;
it('reproduces Rob’s supplied 251.10580216 quote as 0.01%, without the 4.23% warning', () => {
  const impact = compareSwapPriceImpact(input, route(250213100n, 828437n), 100000000n, route(996626n, 3199n));
  expect(impact).toBeCloseTo(0.008094, 6);
  expect(formatSwapPriceImpact(impact)).toBe('0.01');
  expect(swapPriceImpactWarning(impact)).toBe('none');
});
it('pins the reference to the actual winning 3pool venue with one-token raw input', async () => {
  const quote = vi.fn().mockResolvedValue(route(996626n, 3199n));
  await quoteSwapPriceImpact(from, to, input, route(250213100n, 828437n), quote);
  expect(quote).toHaveBeenCalledWith(from, to, 100000000n, { venue: 'three_pool' });
});
it('rejects a router fallback to a different venue instead of mixing reference prices', async () => {
  const quote = vi.fn().mockResolvedValue({ ...route(1040000n, 0n), type: 'icpswap_stable_direct', selectedVenue: 'icpswap_icusd_ckusdc' });
  expect(await quoteSwapPriceImpact(from, to, input, route(250213100n, 828437n), quote)).toBeNull();
});
it('uses gross amounts and exact quoted fees on both sides, ignoring net ledger fees and display strings', () => {
  const a = { ...route(99000000n, 1000000n), estimatedOutput: 1n, feeDisplay: 'unparseable label' };
  const ref = { ...route(980000n, 20000n), estimatedOutput: 0n, feeDisplay: 'different dynamic fee' };
  expect(compareSwapPriceImpact(10000000000n, a, 100000000n, ref)).toBe(0);
});
it('rejects missing exact pool fees and rounded tiny-output probes', () => {
  const missing = { ...route(990000n, 0n), swapFeeOutput: undefined };
  expect(compareSwapPriceImpact(100000000n, missing, 100000000n, route(990000n, 0n))).toBeNull();
  expect(compareSwapPriceImpact(input, route(250213100n, 828437n), 1000000n, route(1n, 0n))).toBeNull();
});
it('treats failed/zero probes as unavailable, never NaN or an invented zero', async () => {
  expect(await quoteSwapPriceImpact(from, to, input, route(1n, 0n), vi.fn().mockRejectedValue(Error('offline')))).toBeNull();
  expect(await quoteSwapPriceImpact(from, to, 1n, route(1n, 0n), vi.fn())).toBeNull();
  expect(formatSwapPriceImpact(Number.NaN)).toBeNull();
});
it('uses the actual reference input for sub-token trades and decimal differences', async () => {
  const quote = vi.fn().mockResolvedValue(route(100000n, 0n));
  expect(await quoteSwapPriceImpact(from, to, 100000000n, route(1000000n, 0n), quote)).toBe(0);
  expect(quote).toHaveBeenCalledWith(from, to, 10000000n, { venue: 'three_pool' });
});
it('compares provider routes consistently after swap fees and rejects changed pools', () => {
  const providerQuote: ProviderQuote = { provider: 'icpswap_icusd_ckusdc', label: 'ICPswap', feeDisplay: '0.30%', priceImpactBps: 0, amountOut: 990000n, meta: { poolCanisterId: 'pool-a' } };
  const ref = { ...route(990000n, 0n), type: 'icpswap_stable_direct', selectedVenue: 'icpswap_icusd_ckusdc', providerQuote } as SwapRoute;
  const actual = { ...ref, grossOutput: 99000000n };
  expect(compareSwapPriceImpact(10000000000n, actual, 100000000n, ref)).toBe(0);
  expect(compareSwapPriceImpact(10000000000n, actual, 100000000n, { ...ref, providerQuote: { ...providerQuote, meta: { poolCanisterId: 'pool-b' } } })).toBeNull();
});
it('binds warning thresholds to displayed adverse impact; favorable impact never warns', () => {
  expect(swapPriceImpactWarning(1.996)).toBe('warn');
  expect(swapPriceImpactWarning(4.996)).toBe('danger');
  expect(swapPriceImpactWarning(-8)).toBe('none');
  expect(formatSwapPriceImpact(-0.001)).toBe('0.00');
  expect(swapPriceImpactWarning(null)).toBe('none');
});
