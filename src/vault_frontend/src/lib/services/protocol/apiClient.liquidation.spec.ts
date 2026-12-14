import { afterEach, beforeEach, expect, it, vi } from 'vitest';
const fx = vi.hoisted(() => ({
  approve: vi.fn(), full: vi.fn(), partial: vi.fn(), stable: vi.fn(), allowance: vi.fn(),
  directActor: vi.fn(), begin: vi.fn(), verify: vi.fn(), close: vi.fn(), cached: vi.fn(), pnp: vi.fn(),
  agent: {}, live: true, provider: 'oisy', owner: 'aaaaa-aa'
}));
vi.mock('@dfinity/agent', () => ({ HttpAgent: class {}, Actor: { createActor: () => ({ icrc2_allowance: fx.allowance }) } }));
vi.mock('../../config', () => ({ CANISTER_IDS: {}, LOCAL_CANISTER_IDS: {}, CONFIG: {
  host: 'https://invalid.example', icusd_ledgerIDL: {}, currentCanisterId: 'rrkah-fqaaa-aaaaa-aaaaq-cai',
  currentIcusdLedgerId: 'ryjl3-tyaaa-aaaaa-aaaba-cai', getStableLedgerId: () => 'xevnm-gaaaa-aaaar-qafnq-cai'
} }));
vi.mock('../../stores/wallet', async () => { const { writable } = await import('svelte/store'); return { walletStore: Object.assign(writable({}), { getActor: fx.cached }) }; });
vi.mock('./walletOperations', () => ({ walletOperations: {}, isOisyWallet: () => true, largeApprovalExpiry: () => [],
  captureActionBoundContext: () => ({ expectedPrincipalText: fx.owner, assertCurrent: () => fx.live }),
  assertActionBoundContextCurrent: (ctx: any) => { if (!ctx.assertCurrent()) throw new Error('Wallet session changed'); },
  StaleActionSessionError: class extends Error {}
}));
vi.mock('../pnp', () => ({ pnp: { getSignerAgent: fx.pnp } }));
vi.mock('./queryOperations', () => ({ QueryOperations: { getProtocolStatus: async () => ({ ckstableRepayFee: 0.01 }) } }));
vi.mock('../auth', async () => { const { readable } = await import('svelte/store'); return { currentWalletType: readable('oisy'), walletSessionGeneration: readable(0), WALLET_TYPES: { OISY: 'oisy' } }; });
vi.mock('../PermissionManager', () => ({ permissionManager: {} }));
vi.mock('../../stores/collateralStore', () => ({ collateralStore: {} }));
vi.mock('../tokenService', () => ({ TokenService: {} }));
vi.mock('./vaultOperationJournal', () => ({}));
vi.mock('./oisyResilience', () => ({ callWithOisyFalseNegativeGuard: (fn: () => unknown) => fn(), isOisyArrFalseNegative: () => false, isOisyLandedSentinel: () => false }));
vi.mock('../repaymentOisySigner', () => ({ getRepaymentOisySignerAgent: vi.fn() }));
vi.mock('../oisySigner', () => ({ createOisyActor: fx.directActor }));
vi.mock('../swapOisySigner', () => ({ beginSwapOisyAction: fx.begin, OisySwapOwnerMismatchError: class extends Error {},
  isOisySenderMismatch: (e: any) => e?.code === 502 && e?.message === 'The sender must match the owner of the signer.' }));
import { ApiClient } from './apiClient';
import { OisySwapOwnerMismatchError } from '../swapOisySigner';
const ok = { Ok: { block_index: 9n, fee_amount_paid: 0n, debt_liquidated_e8s: [100_000_000n], xrp_claim_id: [] } };
beforeEach(() => {
  vi.clearAllMocks(); localStorage.clear(); fx.live = true; fx.owner = 'aaaaa-aa';
  fx.approve.mockReset().mockResolvedValue({ Ok: 1n });
  for (const call of [fx.full, fx.partial, fx.stable]) call.mockReset().mockResolvedValue(ok);
  fx.allowance.mockReset().mockResolvedValue({ allowance: 0n, expires_at: [] });
  fx.verify.mockReset().mockResolvedValue(undefined); fx.close.mockReset().mockResolvedValue(undefined);
  fx.begin.mockReset().mockReturnValue({ agent: fx.agent, ready: Promise.resolve(), verifyOwner: fx.verify, close: fx.close });
  fx.directActor.mockReset().mockImplementation((id: string) => id === 'rrkah-fqaaa-aaaaa-aaaaq-cai'
    ? { liquidate_vault: fx.full, liquidate_vault_partial: fx.partial, liquidate_vault_partial_with_stable: fx.stable }
    : { icrc2_approve: fx.approve });
  vi.spyOn(ApiClient, 'getLiquidatableVaults').mockResolvedValue([{ vault_id: 303n, borrowed_icusd_amount: 100_000_000n }] as any);
  vi.spyOn(ApiClient as any, 'refreshVaultData').mockResolvedValue(undefined);
  (ApiClient as any).operationInProgress = false;
});
afterEach(() => { vi.restoreAllMocks(); (ApiClient as any).operationInProgress = false; });
it('opens on the click before any await and pins both actors to that owner and signer', async () => {
  const pending = ApiClient.liquidateVault(303);
  expect(fx.begin).toHaveBeenCalledOnce(); expect(fx.allowance).not.toHaveBeenCalled();
  expect((await pending).success).toBe(true);
  expect(fx.begin.mock.calls[0][0].toText()).toBe('aaaaa-aa');
  expect(fx.directActor).toHaveBeenCalledWith('ryjl3-tyaaa-aaaaa-aaaba-cai', expect.anything(), fx.agent);
  expect(fx.directActor).toHaveBeenCalledWith('rrkah-fqaaa-aaaaa-aaaaq-cai', expect.anything(), fx.agent);
  expect(fx.allowance.mock.calls[0][0].account.owner.toText()).toBe('aaaaa-aa');
  expect(fx.full).toHaveBeenCalledExactlyOnceWith(303n);
  expect(fx.approve.mock.invocationCallOrder[0]).toBeLessThan(fx.full.mock.invocationCallOrder[0]);
  expect(fx.cached).not.toHaveBeenCalled(); expect(fx.pnp).not.toHaveBeenCalled(); expect(fx.close).toHaveBeenCalledOnce();
});
it('stops a different signer account before any approval or liquidation and never substitutes it', async () => {
  fx.verify.mockRejectedValueOnce(new OisySwapOwnerMismatchError());
  const r = await ApiClient.liquidateVault(303);
  expect(r.success).toBe(false); expect(r.error).toContain('different account');
  expect(fx.approve).not.toHaveBeenCalled(); expect(fx.full).not.toHaveBeenCalled(); expect(fx.cached).not.toHaveBeenCalled();
  expect(fx.close).toHaveBeenCalledOnce();
});
it('stops a changed session after approval and holds the original account against another approval', async () => {
  fx.approve.mockImplementationOnce(async () => { fx.live = false; return { Ok: 1n }; });
  const r = await ApiClient.liquidateVault(303);
  expect(r.manualLiquidationNeedsReview).toBe(true); expect(fx.full).not.toHaveBeenCalled();
  fx.live = true;
  expect((await ApiClient.liquidateVault(303)).manualLiquidationNeedsReview).toBe(true);
  expect(fx.approve).toHaveBeenCalledOnce(); expect(fx.begin).toHaveBeenCalledOnce();
});
it('holds a lost approval response without dispatching or automatically retrying', async () => {
  fx.approve.mockRejectedValueOnce(new Error('connection lost'));
  expect((await ApiClient.liquidateVault(303)).manualLiquidationNeedsReview).toBe(true);
  expect((await ApiClient.liquidateVault(303)).manualLiquidationNeedsReview).toBe(true);
  expect(fx.approve).toHaveBeenCalledOnce(); expect(fx.full).not.toHaveBeenCalled();
});
it('holds a lost liquidation response across another invocation without another approval or liquidation', async () => {
  fx.full.mockRejectedValueOnce(new Error('response lost'));
  expect((await ApiClient.liquidateVault(303)).manualLiquidationNeedsReview).toBe(true);
  expect((await ApiClient.liquidateVault(303)).manualLiquidationNeedsReview).toBe(true);
  expect(fx.full).toHaveBeenCalledOnce(); expect(fx.approve).toHaveBeenCalledOnce();
});
it('uses an already sufficient allowance without repeating an approval', async () => {
  fx.allowance.mockResolvedValue({ allowance: 1_000_000_000n, expires_at: [] });
  expect((await ApiClient.liquidateVault(303)).success).toBe(true);
  expect(fx.approve).not.toHaveBeenCalled(); expect(fx.full).toHaveBeenCalledOnce();
});
it('fails closed when allowance cannot be verified', async () => {
  fx.allowance.mockRejectedValueOnce(new Error('allowance unavailable'));
  expect((await ApiClient.liquidateVault(303)).success).toBe(false);
  expect(fx.approve).not.toHaveBeenCalled(); expect(fx.full).not.toHaveBeenCalled();
});
it('does not fall through after a malformed approval response', async () => {
  fx.approve.mockResolvedValueOnce({});
  expect((await ApiClient.liquidateVault(303)).manualLiquidationNeedsReview).toBe(true);
  expect(fx.full).not.toHaveBeenCalled();
});
it('does not queue a popup behind another operation', async () => {
  (ApiClient as any).operationInProgress = true;
  expect((await ApiClient.liquidateVault(303)).success).toBe(false);
  expect(fx.begin).not.toHaveBeenCalled(); expect(fx.approve).not.toHaveBeenCalled();
});
it('keeps partial icUSD and stable dispatches on the same owner-bound signer', async () => {
  expect((await ApiClient.liquidateVaultPartial(303, 0.25)).success).toBe(true);
  expect(fx.partial).toHaveBeenCalledExactlyOnceWith({ vault_id: 303n, amount: 25_000_000n });
  expect((await ApiClient.liquidateVaultPartialWithStable(304, 0.5, 'CKUSDC')).success).toBe(true);
  expect(fx.stable).toHaveBeenCalledExactlyOnceWith({ vault_id: 304n, amount: 50_000_000n, token_type: { CKUSDC: null } });
  expect(fx.cached).not.toHaveBeenCalled(); expect(fx.pnp).not.toHaveBeenCalled();
});
it('does not lose a confirmed result when closing the signer channel fails', async () => {
  fx.close.mockRejectedValueOnce(new Error('channel already closed'));
  expect((await ApiClient.liquidateVault(303)).success).toBe(true);
  expect(fx.full).toHaveBeenCalledOnce();
});
it('does not label a malformed backend response settled and blocks another submission', async () => {
  fx.full.mockResolvedValueOnce({ Ok: {} });
  expect((await ApiClient.liquidateVault(303)).manualLiquidationNeedsReview).toBe(true);
  expect((await ApiClient.liquidateVault(303)).manualLiquidationNeedsReview).toBe(true);
  expect(fx.full).toHaveBeenCalledOnce(); expect(fx.approve).toHaveBeenCalledOnce();
});
it('does not dispatch either mutation when its stop marker cannot be saved', async () => {
  vi.spyOn(Storage.prototype, 'setItem').mockImplementationOnce(() => { throw new Error('Storage unavailable'); });
  expect((await ApiClient.liquidateVault(303)).success).toBe(false);
  expect(fx.approve).not.toHaveBeenCalled(); expect(fx.full).not.toHaveBeenCalled();
});
