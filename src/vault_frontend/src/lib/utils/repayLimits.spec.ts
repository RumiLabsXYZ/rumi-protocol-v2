import { describe, expect, it } from 'vitest';
import { computeSafeCkStableRepayCapacity, computeSafeIcusdRepayMax, quoteFullIcusdRepayment, repaymentPreview, normalizedRepaymentE8s } from './repayLimits';

describe('repayment authorization and settlement estimates', () => {
  it('uses the spendable balance without increasing a near-full payment', () => {
    const max = computeSafeIcusdRepayMax(199_600_000n, 200_000_259n, 100_000n);
    expect(max).toBe(199_500_000n);
    expect(repaymentPreview(200_000_259n, max)).toEqual({
      paidE8s: 199_500_000n, forgivenE8s: 500_259n, remainingE8s: 0n,
    });
  });

  it('caps payment at debt and reserves one approval fee', () => {
    expect(computeSafeIcusdRepayMax(200_100_000n, 200_000_000n, 100_000n)).toBe(200_000_000n);
    expect(computeSafeIcusdRepayMax(100_000n, 200_000_000n, 100_000n)).toBe(0n);
    expect(computeSafeIcusdRepayMax(500_000n, 0n, 100_000n)).toBe(0n);
  });

  it('forgives strictly below 0.1, retaining exactly 0.1 and above', () => {
    expect(repaymentPreview(109_999_999n, 100_000_000n).forgivenE8s).toBe(9_999_999n);
    expect(repaymentPreview(110_000_000n, 100_000_000n)).toEqual({
      paidE8s: 100_000_000n, forgivenE8s: 0n, remainingE8s: 10_000_000n,
    });
    expect(repaymentPreview(110_000_001n, 100_000_000n).remainingE8s).toBe(10_000_001n);
  });

  it('does not project forgiveness without a positive payment', () => {
    expect(repaymentPreview(1n, 0n)).toEqual({ paidE8s: 0n, forgivenE8s: 0n, remainingE8s: 1n });
    expect(repaymentPreview(1n, -1n).remainingE8s).toBe(1n);
    expect(repaymentPreview(1n, 10n)).toEqual({ paidE8s: 1n, forgivenE8s: 0n, remainingE8s: 0n });
  });
});

describe('claim repayment maximum', () => {
  it('includes a bounded cushion without exceeding spendable funds', async () => {
    const { claimRepayMaximum } = await import('./repayLimits');
    expect(claimRepayMaximum(0.05, 0.1, 0.05)).toBeCloseTo(0.06);
    expect(claimRepayMaximum(0.05, 0.055, 0.05)).toBe(0.055);
    expect(claimRepayMaximum(0.05, 0.03, 0.02)).toBe(0.02);
    expect(claimRepayMaximum(0, 1, 0)).toBe(0);
  });
});

describe('stable repayment precision', () => {
  it('retains the exact threshold after stable truncation, unlike icUSD', () => {
    expect(repaymentPreview(110_000_000n, normalizedRepaymentE8s(100_000_001n, true)).remainingE8s).toBe(10_000_000n);
    expect(repaymentPreview(110_000_000n, normalizedRepaymentE8s(100_000_001n)).forgivenE8s).toBe(9_999_999n);
    expect(normalizedRepaymentE8s(5_000_001n, true)).toBeLessThan(5_000_001n);
  });
});

describe('full repayment quote', () => {
  it('rounds up to five decimals and never exceeds available funds', () => {
    expect(quoteFullIcusdRepayment(6_001_298_575n, 7_000_000_000n)).toBe(6_001_299_000n);
    expect(quoteFullIcusdRepayment(6_001_298_575n, 6_001_298_600n)).toBe(6_001_298_600n);
    expect(quoteFullIcusdRepayment(6_001_299_000n, 7_000_000_000n)).toBe(6_001_299_000n);
  });
});

describe('ckStable capacity including fresh approval', () => {
  it('reproduces the reported amounts with an explicitly synthetic balance', () => {
    // Verified public 1% rate; this is not evidence of the actual wallet balance.
    const balance = 400_531_464n;
    expect(Math.floor((Number(balance) / 1e6 - 0.01) / 1.01 * 1e6)).toBe(396_555_904);
    const entered = 396_555_900n;
    // Backend floors the surcharge; approval and transfer cost 10,000 each.
    const debit = entered + entered / 100n + 20_000n;
    expect(debit).toBe(400_541_459n);
    expect(debit - balance).toBe(9_995n);
    const cap = computeSafeCkStableRepayCapacity(balance, 0.01);
    expect(cap).toBe(39_654_600_300n);
    const base = cap / 100n;
    expect(base + base / 100n + 20_000n).toBeLessThanOrEqual(balance);
  });

  it.each([0, 0.0005, 0.01, 1e-7])('bounds rounded surcharge plus two fees at rate %s', rate => {
    const base = computeSafeCkStableRepayCapacity(2_000_000n, rate) / 100n;
    expect(Number(base) + Math.ceil(Number(base) * rate) + 20_000).toBeLessThanOrEqual(2_000_000);
    expect(Number(base + 1n) + Math.ceil(Number(base + 1n) * rate) + 20_000).toBeGreaterThan(2_000_000);
  });

  it('retains raw-unit boundaries above Number safe-integer precision', () => {
    expect(computeSafeCkStableRepayCapacity(9_007_199_254_760_993n, 0)).toBe(900_719_925_474_099_300n);
    expect(computeSafeCkStableRepayCapacity(20_001n, 0)).toBe(100n);
    expect(computeSafeCkStableRepayCapacity(20_000n, 0)).toBe(0n);
    expect(computeSafeCkStableRepayCapacity(19_999n, 0)).toBe(0n);
  });

  it.each([null, NaN, Infinity, -0.01])('has no capacity without a valid loaded fee: %s', rate => {
    expect(computeSafeCkStableRepayCapacity(1_000_000n, rate)).toBe(0n);
  });
});
