import { CONFIG } from '../config';
import { Principal } from '@dfinity/principal';
import type { ThreeUsdRepaymentQuote, ThreeUsdRepaymentReceipt } from '$declarations/rumi_protocol_backend/rumi_protocol_backend.did';

export type { ThreeUsdRepaymentQuote, ThreeUsdRepaymentReceipt };
export const THREE_USD_SLIPPAGE_BPS = 100n;
const NAT64_MAX = (1n << 64n) - 1n;

export interface SavedThreeUsdRepayment {
  owner: string;
  backend: string;
  ledger: string;
  vaultId: string;
  operationId: string;
  maxThreeUsdE8s: string;
  minDebtReductionE8s: string;
  stage: 'prepared' | 'submitted';
}

const key = (owner: string) => `rumi:three-usd-repayment:${CONFIG.currentCanisterId}:${owner}`;
const validNat64 = (value: unknown) => typeof value === 'string' && /^\d+$/.test(value) && BigInt(value) <= NAT64_MAX;

/** An unreadable record remains a lock; it must never silently permit a new debit. */
export function readThreeUsdRepayment(owner: string): SavedThreeUsdRepayment | null {
  const raw = localStorage.getItem(key(owner));
  if (raw === null) return null;
  try {
    const saved = JSON.parse(raw) as SavedThreeUsdRepayment;
    // Historical submitted requests retain their original ledger even if a later
    // frontend configuration points new payments at another pool.
    if (saved.owner === owner && saved.backend === CONFIG.currentCanisterId && Principal.fromText(saved.ledger).toText() === saved.ledger &&
        [saved.vaultId, saved.operationId, saved.maxThreeUsdE8s, saved.minDebtReductionE8s].every(validNat64) &&
        BigInt(saved.operationId) > 0n && BigInt(saved.maxThreeUsdE8s) > 0n && BigInt(saved.minDebtReductionE8s) > 0n &&
        ['prepared', 'submitted'].includes(saved.stage)) return saved;
  } catch { /* Preserve damaged evidence. */ }
  throw new Error('The saved 3USD repayment cannot be read safely. Do not submit another payment; contact support.');
}

export function saveThreeUsdRepayment(saved: SavedThreeUsdRepayment): void {
  localStorage.setItem(key(saved.owner), JSON.stringify(saved));
  if (JSON.stringify(readThreeUsdRepayment(saved.owner)) !== JSON.stringify(saved)) {
    throw new Error('Could not save the repayment safely. No new payment should be submitted.');
  }
}

export function clearThreeUsdRepayment(owner: string, operationId: bigint): void {
  const saved = readThreeUsdRepayment(owner);
  if (saved && BigInt(saved.operationId) === operationId) localStorage.removeItem(key(owner));
}

/** Only a record that never reached the repayment dispatch can be cancelled locally. */
export function cancelPreparedThreeUsdRepayment(owner: string): void {
  const saved = readThreeUsdRepayment(owner);
  if (saved?.stage === 'submitted') throw new Error('This repayment was submitted. Check its receipt; it cannot be cancelled locally.');
  if (saved) clearThreeUsdRepayment(owner, BigInt(saved.operationId));
}

export function threeUsdReceiptPhase(receipt: ThreeUsdRepaymentReceipt): string {
  return Object.keys(receipt.phase)[0];
}

export function isThreeUsdReceiptFinal(receipt: ThreeUsdRepaymentReceipt): boolean {
  return 'Completed' in receipt.phase || 'Rejected' in receipt.phase;
}

export function formatThreeUsdE8s(raw: bigint): string {
  const fraction = (raw % 100_000_000n).toString().padStart(8, '0').replace(/0+$/, '');
  return `${raw / 100_000_000n}${fraction ? `.${fraction}` : ''}`;
}

export function parseThreeUsdE8s(value: string): bigint {
  if (!/^(?:\d+(?:\.\d{0,8})?|\.\d{1,8})$/.test(value)) throw new Error('Enter a 3USD amount with up to 8 decimal places.');
  const [whole, fraction = ''] = value.split('.');
  const raw = BigInt(whole || '0') * 100_000_000n + BigInt(fraction.padEnd(8, '0'));
  if (raw <= 0n || raw > NAT64_MAX) throw new Error('Enter a positive 3USD amount within the supported range.');
  return raw;
}

export function nextThreeUsdOperationId(previous: bigint = 0n): bigint {
  // Nanosecond-shaped IDs stay exact and monotonic even across browser reloads.
  const clock = BigInt(Date.now()) * 1_000_000n;
  const next = clock > previous ? clock : previous + 1n;
  if (next > NAT64_MAX) throw new Error('The repayment operation sequence is exhausted.');
  return next;
}

export function validateThreeUsdQuote(quote: ThreeUsdRepaymentQuote, owner: string, vaultId: number, maximum: bigint): void {
  if (quote.owner.toText() !== owner || quote.vault_id !== BigInt(vaultId) ||
      quote.ledger.toText() !== CONFIG.threePoolCanisterId || quote.max_three_usd_e8s !== maximum ||
      maximum <= 0n || maximum > NAT64_MAX || quote.three_usd_amount_e8s <= 0n || quote.three_usd_amount_e8s > maximum ||
      quote.debt_reduction_e8s <= 0n || quote.debt_reduction_e8s > quote.debt_e8s ||
      quote.virtual_price_e18 <= 0n || quote.ledger_fee_e8s !== 0n ||
      quote.expires_at_ns <= BigInt(Date.now()) * 1_000_000n) {
    throw new Error('The 3USD quote is expired or does not match this wallet, vault and amount. Refresh the quote.');
  }
}

export function prepareThreeUsdRepayment(quote: ThreeUsdRepaymentQuote, previousOperationId = 0n): SavedThreeUsdRepayment {
  return {
    owner: quote.owner.toText(), backend: CONFIG.currentCanisterId, ledger: quote.ledger.toText(),
    vaultId: quote.vault_id.toString(), operationId: nextThreeUsdOperationId(previousOperationId).toString(),
    maxThreeUsdE8s: quote.max_three_usd_e8s.toString(),
    minDebtReductionE8s: ((quote.debt_reduction_e8s * (10_000n - THREE_USD_SLIPPAGE_BPS) + 9_999n) / 10_000n).toString(),
    stage: 'prepared',
  };
}
