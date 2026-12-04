import { expect, it } from 'vitest';
import { manualLiquidationHold } from './manualLiquidationHold';
it('distinguishes a matching vault pool hold from bot reservation and unrelated failures', () => {
  expect(manualLiquidationHold(215, 'Vault #215 has an unresolved stability-pool liquidation; retry that exact request')).toBe('pool');
  expect(manualLiquidationHold(215, 'Vault #215 is locked — bot liquidation in progress')).toBe('bot');
  expect(manualLiquidationHold(215, 'Vault #215 has an unresolved icUSD mint')).toBeNull();
  expect(manualLiquidationHold(215, 'Vault #2150 has an unresolved stability-pool liquidation')).toBeNull();
  expect(manualLiquidationHold(215, 'Vault #216 has an unresolved stability-pool liquidation')).toBeNull();
});
