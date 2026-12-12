import type { Principal } from '@dfinity/principal';
import type { PositionSummary } from './positionSummary';

export async function loadPoolPositionValues(owner: Principal,
  sp: { getUserPosition(owner: Principal): Promise<{ total_usd_value_e8s: bigint } | null> },
  pool: { getLpBalance(owner: Principal): Promise<bigint>; getPoolStatus(): Promise<{ virtual_price: bigint }> }
): Promise<{ stabilityPool: number | null; walletLp: number | null }> {
  const [deposit, wallet] = await Promise.allSettled([
    sp.getUserPosition(owner).then(position => Number(position?.total_usd_value_e8s ?? 0n) / 1e8),
    pool.getLpBalance(owner).then(async balance => {
      if (balance === 0n) return 0;
      const price = (await pool.getPoolStatus()).virtual_price;
      if (price <= 0n) throw new Error('3USD valuation unavailable');
      return Number(balance * price / 1_000_000_000_000_000_000n) / 1e8;
    })
  ]);
  return {
    stabilityPool: deposit.status === 'fulfilled' ? deposit.value : null,
    walletLp: wallet.status === 'fulfilled' ? wallet.value : null
  };
}

export function netPositionValue(summary: Pick<PositionSummary,
  'totalCollateralUsd' | 'totalBorrowed' | 'hasAnyMissingPrice'>,
  stabilityPool: number | null, walletLp: number | null): number | null {
  if (summary.hasAnyMissingPrice || stabilityPool === null || walletLp === null) return null;
  const net = summary.totalCollateralUsd - summary.totalBorrowed + stabilityPool + walletLp;
  return Number.isFinite(net) ? net : null;
}
