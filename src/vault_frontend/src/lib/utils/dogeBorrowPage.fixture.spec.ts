import { describe, expect, it, vi } from 'vitest';
import { mount, unmount, flushSync } from 'svelte';
import { writable } from 'svelte/store';
import { Principal } from '@dfinity/principal';
import { dogeWithdrawalKey } from './dogeMinterRecovery';
import { createInitialIntent, storageKeyForPrincipal } from './dogeBorrowWizard';
import { liquidationPreferenceCollaterals, gainCollaterals } from '../components/stability-pool/sunsetCollateralPolicy';
import { get } from 'svelte/store';
import { activeCollateralTypes, collateralStore } from '../stores/collateralStore';
import Minter from '../../routes/doge/+page.svelte';
import Borrow from '../../routes/doge/borrow/+page.svelte';

const fx = vi.hoisted(() => ({
  ledger: 'efmc5-wyaaa-aaaar-qb3wa-cai',
  minter: 'eqltq-xqaaa-aaaar-qb3vq-cai',
  ledgerActor: vi.fn(),
}));
vi.mock('$lib/stores/wallet', async () => {
  const { writable } = await import('svelte/store');
  return { isConnected: writable(true), principal: writable(null) };
});
vi.mock('$lib/config', () => ({
  CONFIG: { isLocal: false }, CANISTER_IDS: { CKDOGE_LEDGER: fx.ledger, CKDOGE_MINTER: fx.minter }
}));
vi.mock('$lib/services/tokenService', () => ({ TokenService: { createAnonymousActor: fx.ledgerActor } }));
vi.mock('$lib/utils/decimalUtils', () => ({ decodeRustDecimal: () => 0 }));
vi.mock('$lib/services/protocol/apiClient', () => ({
  publicActor: {
    get_supported_collateral_types: async () => [[Principal.fromText(fx.ledger), { Active: null }]],
    get_collateral_config: async () => [{
      ledger_canister_id: Principal.fromText(fx.ledger), decimals: 8, price_source: {},
      last_price: [], last_price_timestamp: [],
    }],
  }
}));
import { principal } from '$lib/stores/wallet';

describe('ckDOGE retirement', () => {
  it('keeps exit metadata without ledger polling or active selectors even for a stale Active registry', async () => {
    await collateralStore.fetchSupportedCollateral(true, { strict: true });
    expect(get(activeCollateralTypes)).toEqual([]);
    expect(collateralStore.getCollateralInfo(fx.ledger)).toMatchObject({ symbol: 'ckDOGE', decimals: 8, status: 'Sunset' });
    expect(fx.ledgerActor).not.toHaveBeenCalled();
    const entry = { ledger_id: Principal.fromText(fx.ledger), symbol: 'ckDOGE', decimals: 8, status: { Active: null } };
    expect(liquidationPreferenceCollaterals([entry], new Set())).toEqual([]);
    expect(gainCollaterals([entry])).toEqual([entry]);
  });

  it.each([Minter, Borrow])('keeps saved records wallet-bound and read-only on a legacy URL', async (Page) => {
    const owner = 'rrkah-fqaaa-aaaaa-aaaaq-cai';
    const wallet = principal as ReturnType<typeof writable<Principal | null>>;
    wallet.set(Principal.fromText(owner));
    const key = dogeWithdrawalKey(owner, fx.minter);
    const receipt = JSON.stringify({ version: 1, owner, minter: fx.minter, id: 'saved', address: 'a', amount: '1', createdAt: 1, phase: 'accepted', burnBlock: '365' });
    localStorage.setItem(key, receipt);
    const intent = JSON.stringify({ ...createInitialIntent(owner, 1, 0, 1), vaultId: 203 });
    localStorage.setItem(storageKeyForPrincipal(owner), intent);
    const target = document.createElement('div');
    const page = mount(Page, { target });
    flushSync();
    expect(target.textContent).toContain('Vault #203');
    expect(target.textContent).toContain('Burn block: 365');
    expect(target.querySelector('button, input, form')).toBeNull();
    expect(target.querySelector('a')?.getAttribute('href')).toBe('/vaults');
    wallet.set(Principal.fromText('aaaaa-aa'));
    flushSync();
    expect(target.textContent).not.toContain('365');
    expect(target.textContent).not.toContain('203');
    expect(localStorage.getItem(key)).toBe(receipt);
    expect(localStorage.getItem(storageKeyForPrincipal(owner))).toBe(intent);
    await unmount(page);
    localStorage.clear();
  });
});
