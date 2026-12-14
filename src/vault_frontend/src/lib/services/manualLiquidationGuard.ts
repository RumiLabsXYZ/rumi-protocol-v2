/** A local stop marker, never permission to resume or replay a payment. */
export const MANUAL_LIQUIDATION_REVIEW = 'A previous manual liquidation or approval needs review. Check its wallet and ledger outcome before another attempt. No automatic retry was made.';
const key = (owner: string, vaultId: number) => `rumi_manual_liquidation_review_v1:${owner}:${vaultId}`;
export function manualLiquidationReview(owner: string, vaultId: number): string {
  try { return localStorage.getItem(key(owner, vaultId)) ? MANUAL_LIQUIDATION_REVIEW : ''; }
  catch { return 'Cannot verify the previous manual-liquidation outcome. Restore browser storage before continuing.'; }
}
export function holdManualLiquidation(owner: string, vaultId: number): void {
  const name = key(owner, vaultId);
  localStorage.setItem(name, 'pending');
  if (localStorage.getItem(name) !== 'pending') throw new Error('Cannot save the manual-liquidation stop marker. Nothing was submitted.');
}
export function clearManualLiquidationHold(owner: string, vaultId: number): void {
  localStorage.removeItem(key(owner, vaultId));
}
