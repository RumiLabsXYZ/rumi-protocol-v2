import { expect, it, vi } from 'vitest';
import { Principal } from '@dfinity/principal';
import { loadPoolPositionValues, netPositionValue } from './positionPools';
const owner = Principal.anonymous();
it('adds SP deposit value once and values only directly wallet-held LP at virtual price', async () => {
  const sp = { getUserPosition: vi.fn().mockResolvedValue({ total_usd_value_e8s: 125_00000000n }) };
  const pool = { getLpBalance: vi.fn().mockResolvedValue(10_00000000n), getPoolStatus: vi.fn().mockResolvedValue({ virtual_price: 1_200_000_000_000_000_000n }) };
  const values = await loadPoolPositionValues(owner, sp, pool);
  expect(values).toEqual({ stabilityPool: 125, walletLp: 12 });
  expect(pool.getLpBalance).toHaveBeenCalledWith(owner);
  expect(netPositionValue({ totalCollateralUsd: 3000, totalBorrowed: 110.29, hasAnyMissingPrice: false }, values.stabilityPool, values.walletLp)).toBeCloseTo(3026.71);
});
it('keeps failed reads unknown and accepts confirmed empty positions without a price query', async () => {
  const pool = { getLpBalance: vi.fn().mockResolvedValue(0n), getPoolStatus: vi.fn() };
  expect(await loadPoolPositionValues(owner, { getUserPosition: vi.fn().mockResolvedValue(null) }, pool)).toEqual({ stabilityPool: 0, walletLp: 0 });
  expect(pool.getPoolStatus).not.toHaveBeenCalled();
  expect(await loadPoolPositionValues(owner, { getUserPosition: vi.fn().mockRejectedValue(Error()) }, pool)).toEqual({ stabilityPool: null, walletLp: 0 });
  expect(netPositionValue({ totalCollateralUsd: 3000, totalBorrowed: 100, hasAnyMissingPrice: false }, null, 0)).toBeNull();
});
it('withholds net for missing collateral or LP price and allows negative equity', async () => {
  const result = await loadPoolPositionValues(owner, { getUserPosition: vi.fn().mockResolvedValue(null) }, { getLpBalance: vi.fn().mockResolvedValue(1n), getPoolStatus: vi.fn().mockResolvedValue({ virtual_price: 0n }) });
  expect(result.walletLp).toBeNull();
  expect(netPositionValue({ totalCollateralUsd: 0, totalBorrowed: 100, hasAnyMissingPrice: true }, 1, 2)).toBeNull();
  expect(netPositionValue({ totalCollateralUsd: 0, totalBorrowed: 100, hasAnyMissingPrice: false }, 1, 2)).toBe(-97);
});
