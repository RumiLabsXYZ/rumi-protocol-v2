import type { AmmToken } from '../../services/ammService';
import type { SwapRoute, resolveRoute } from '../../services/swapRouter';

function routeKey(route: SwapRoute): string {
  const provider = (q: SwapRoute['providerQuote']) => q ? [q.provider, q.meta.poolCanisterId ?? q.meta.poolId ?? ''] : null;
  return JSON.stringify([route.type, route.selectedVenue ?? (route.type === 'three_pool_swap' ? 'three_pool' : ''), route.poolId ?? '', provider(route.providerQuote), provider(route.hopProviderQuote)]);
}

function comparisonOutput(route: SwapRoute): bigint | null {
  if (route.grossOutput <= 0n) return null;
  if (route.type !== 'three_pool_swap') return route.grossOutput;
  // The 3pool returns an exact output-denominated fee. Add it back on BOTH
  // sides; never derive financial math from rounded presentation strings.
  if (typeof route.swapFeeOutput !== 'bigint' || route.swapFeeOutput < 0n) return null;
  return route.grossOutput + route.swapFeeOutput;
}

export function compareSwapPriceImpact(amount: bigint, route: SwapRoute,
  referenceAmount: bigint, reference: SwapRoute): number | null {
  if (amount <= 0n || referenceAmount <= 0n || routeKey(route) !== routeKey(reference)) return null;
  const output = comparisonOutput(route), referenceOutput = comparisonOutput(reference);
  // Below this bound, native-unit truncation can dominate a two-decimal
  // percentage. Report unavailable rather than amplify a tiny rounded quote.
  if (output === null || referenceOutput === null || referenceOutput < 100_000n) return null;
  const denominator = referenceOutput * amount;
  const difference = denominator - output * referenceAmount;
  return Number(difference * 100_000_000n / denominator) / 1_000_000;
}

export async function quoteSwapPriceImpact(from: AmmToken, to: AmmToken, amount: bigint,
  route: SwapRoute, quote: typeof resolveRoute): Promise<number | null> {
  if (amount <= 0n) return null;
  // Up to one input token, instead of a fixed 0.01-token quote. The actual
  // raw input below is used in the ratio; no hard-coded x100 scaling.
  const wholeToken = 10n ** BigInt(from.decimals);
  const referenceAmount = amount > wholeToken ? wholeToken : amount / 10n;
  if (referenceAmount <= 0n) return null;
  const venue = route.selectedVenue ?? (route.type === 'three_pool_swap' ? 'three_pool' : route.providerQuote?.provider);
  try {
    const reference = await quote(from, to, referenceAmount, { venue });
    // Router venue hints can fall back. Never compare that fallback with the
    // selected route, including provider or pool changes within a route type.
    return compareSwapPriceImpact(amount, route, referenceAmount, reference);
  } catch { return null; }
}

export function formatSwapPriceImpact(value: number | null): string | null {
  if (value === null || !Number.isFinite(value)) return null;
  return Math.abs(value) < 0.005 ? '0.00' : value.toFixed(2);
}

export function swapPriceImpactWarning(value: number | null): 'none' | 'warn' | 'danger' {
  const display = formatSwapPriceImpact(value);
  if (display === null) return 'none';
  const shown = Number(display);
  return shown >= 5 ? 'danger' : shown >= 2 ? 'warn' : 'none';
}
