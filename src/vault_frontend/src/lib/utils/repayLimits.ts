/** Fixed ordinary repayment minimum and strict post-payment forgiveness boundary. */
export const MIN_REPAY_E8S = 10_000_000n;

/**
 * Debt-denominated e8 capacity of a six-decimal ckStable wallet. Reserve an
 * approval and an incoming transfer fee, even when an allowance might exist:
 * OISY always approves on the click-owned signer path. Use raw units throughout.
 *
 * Divide by the decimal surcharge using integer arithmetic. This covers a
 * ceiling-rounded surcharge (the backend truncates it), leaving at most one
 * extra raw unit rather than promising funds that rounding could overspend.
 * A missing/invalid status is not a zero surcharge.
 */
export function computeSafeCkStableRepayCapacity(
  balanceE6s: bigint,
  feeRate: number | null,
  ledgerFeeE6s = 10_000n,
): bigint {
  if (feeRate === null || !Number.isFinite(feeRate) || feeRate < 0 || ledgerFeeE6s < 0n) return 0n;
  const spendable = balanceE6s - 2n * ledgerFeeE6s;
  if (spendable <= 0n) return 0n;
  // Number#toString can use exponent notation for small configured rates.
  const [mantissa, exponent = '0'] = feeRate.toString().split('e');
  const [whole, fraction = ''] = mantissa.split('.');
  const scale = fraction.length - Number(exponent);
  const coefficient = BigInt(whole + fraction);
  const numerator = scale < 0 ? coefficient * 10n ** BigInt(-scale) : coefficient;
  const denominator = scale > 0 ? 10n ** BigInt(scale) : 1n;
  return spendable * denominator / (denominator + numerator) * 100n;
}

/** Format an already quantized stable authorization without a float roundtrip. */
export function formatStableRepayMax(amountE8s: bigint): string | undefined {
  const raw = amountE8s / 100n;
  if (raw <= 0n) return undefined;
  const fraction = (raw % 1_000_000n).toString().padStart(6, '0').replace(/0+$/, '');
  return `${raw / 1_000_000n}.${fraction || '0'}`;
}

/** Largest authorized icUSD payment after reserving the approval fee. */
export function computeSafeIcusdRepayMax(
  balanceE8s: bigint,
  debtE8s: bigint,
  approvalFeeE8s: bigint,
): bigint {
  if (balanceE8s <= approvalFeeE8s || debtE8s <= 0n) return 0n;
  const spendableE8s = balanceE8s - approvalFeeE8s;
  return spendableE8s < debtE8s ? spendableE8s : debtE8s;
}

/** Match the backend's stable-token authorization precision before debt capping. */
export function normalizedRepaymentE8s(authorizedE8s: bigint, stable = false): bigint {
  const amount = authorizedE8s > 0n ? authorizedE8s : 0n;
  return stable ? amount - amount % 100n : amount;
}

/** Estimate settlement after a successful payment; accrued interest can change it. */
export function repaymentPreview(debtE8s: bigint, authorizedE8s: bigint) {
  const debt = debtE8s > 0n ? debtE8s : 0n;
  const authorized = authorizedE8s > 0n ? authorizedE8s : 0n;
  const paidE8s = authorized < debt ? authorized : debt;
  const residual = debt - paidE8s;
  const forgivenE8s = paidE8s > 0n && residual < MIN_REPAY_E8S ? residual : 0n;
  return { paidE8s, forgivenE8s, remainingE8s: residual - forgivenE8s };
}

/** Maximum signed amount for a full claim repayment, bounded by spendable balance. */
export function claimRepayMaximum(debt: number, spendable: number, safePartial: number): number {
  if (!Number.isFinite(debt) || !Number.isFinite(spendable) || debt <= 0 || spendable <= 0) return 0;
  if (spendable < debt) return Math.min(safePartial, spendable);
  return Math.min(spendable, debt + Math.max(0.01, debt * 0.001));
}

/** Round a full-debt authorization up to 0.00001 icUSD, capped by funds. */
export function quoteFullIcusdRepayment(debtE8s: bigint, spendableE8s: bigint): bigint {
  if (debtE8s <= 0n || spendableE8s <= 0n) return 0n;
  const rounded = ((debtE8s + 999n) / 1000n) * 1000n;
  return rounded < spendableE8s ? rounded : spendableE8s;
}
