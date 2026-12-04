/** Public backend rejection categories; pool recovery is not a bot reservation. */
export function manualLiquidationHold(vaultId: number, message: string): 'pool' | 'bot' | null {
  if (message.includes(`Vault #${vaultId} has an unresolved stability-pool liquidation`)) return 'pool';
  if (message.includes(`Vault #${vaultId} is locked — bot liquidation in progress`)) return 'bot';
  return null;
}

export const POOL_LIQUIDATION_HOLD_MESSAGE = 'This vault has an unresolved Stability Pool liquidation. Manual liquidation is unavailable while Rumi reconciles the existing operation.';
