import { PostMessageTransport } from '@icp-sdk/signer/web';
import { mount, tick, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import MyVaults from '../../../routes/vaults/+page.svelte';
import { currentWalletType, walletSessionGeneration } from '$lib/services/auth';
import { Principal } from '@dfinity/principal';
import type { Writable } from 'svelte/store';
import { userVaults } from '$lib/stores/appDataStore';
import { isConnected, principal } from '$lib/stores/wallet';
import { rememberXrpWithdrawal } from '$lib/services/xrpWithdrawalReceipts';

const mocks = vi.hoisted(() => ({
  capture: vi.fn(),
  read: vi.fn(),
  settle: vi.fn(),
  payment: vi.fn(),
  context: { expectedPrincipalText: 'aaaaa-aa', assertCurrent: () => true },
}));

vi.mock('$lib/services/xrpVaultService', () => ({
  XrpVaultService: { readMyClaims: mocks.read, settleXrpClaim: mocks.settle },
}));
vi.mock('$lib/services/xrpWithdrawalPayment', async () => ({
  ...(await vi.importActual<typeof import('$lib/services/xrpWithdrawalPayment')>('$lib/services/xrpWithdrawalPayment')),
  readXrpWithdrawalPayment: mocks.payment,
}));
vi.mock('$lib/services/protocol/walletOperations', () => ({
  captureActionBoundContext: mocks.capture,
}));
vi.mock('$lib/stores/wallet', async () => {
  const { writable } = await import('svelte/store');
  const { Principal } = await import('@dfinity/principal');
  const owner = Principal.fromText('aaaaa-aa');
  return {
    walletStore: writable({ isConnected: true, loading: false, principal: owner }),
    isConnected: writable(true),
    principal: writable(owner),
  };
});
vi.mock('$lib/services/auth', async () => {
  const { writable } = await import('svelte/store');
  return { walletSessionGeneration: writable(1), currentWalletType: writable('internet-identity'), WALLET_TYPES: { OISY: 'oisy', INTERNET_IDENTITY: 'internet-identity', PLUG: 'plug' } };
});
vi.mock('$lib/stores/appDataStore', async () => {
  const { writable } = await import('svelte/store');
  return {
    userVaults: writable([]),
    isLoadingVaults: writable(false),
    appDataStore: {
      fetchProtocolStatus: async () => null,
      fetchCollateralTotals: async () => {},
      fetchUserVaults: async () => {},
    },
  };
});
vi.mock('$lib/stores/collateralStore', async () => {
  const { writable } = await import('svelte/store');
  return { collateralStore: Object.assign(writable({ collaterals: [] }), { fetchSupportedCollateral: async () => {} }) };
});
vi.mock('$lib/stores/permissionStore', async () => {
  const { writable } = await import('svelte/store');
  return { permissionStore: writable({ initialized: false }) };
});
vi.mock('$lib/stores/developer', async () => {
  const { writable } = await import('svelte/store');
  return { developerAccess: writable(false) };
});
vi.mock('$lib/config', () => ({ isDevelopment: false, CANISTER_IDS: {}, CONFIG: { currentCanisterId: 'backend', isLocal: false } }));
vi.mock('$lib/components/vault/VaultCard.svelte', () => ({ default: vi.fn() }));
vi.mock('$lib/components/vault/XrplIcusdPanel.svelte', () => ({ default: vi.fn() }));

const claim = {
  claimId: '20', vaultId: 208, custodyNonce: 208, drops: 275174474n, xrp: 275.174474,
  inFlight: false, inFlightTxHash: null, quarantineReason: null, createdAtMs: 0,
};
const address = 'rPEPPER7kfTD9w2To4CQk6UCfuHM9c6GDY';
let target: HTMLElement;
let page: ReturnType<typeof mount>;

function button(name: string) {
  return Array.from(target.querySelectorAll('button')).find(button => button.textContent?.trim() === name);
}

async function checkClaims() {
  await vi.waitFor(() => expect(button('Check XRP claims')?.disabled).toBe(false));
  button('Check XRP claims')!.click();
  await tick();
}

async function fill(input: HTMLInputElement, value: string) {
  input.value = value;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  await tick();
}

beforeEach(async () => {
  localStorage.clear();
  mocks.context.assertCurrent = () => true;
  mocks.capture.mockReset().mockImplementation(() => mocks.context);
  history.replaceState({}, '', '/vaults');
  currentWalletType.set('oisy');
  (principal as Writable<Principal | null>).set(Principal.fromText(mocks.context.expectedPrincipalText));
  walletSessionGeneration.set(1);
  (userVaults as unknown as Writable<unknown[]>).set([]);
  (isConnected as Writable<boolean>).set(true);
  mocks.payment.mockReset().mockRejectedValue(new Error('Awaiting validation'));
  mocks.read.mockReset().mockResolvedValue([claim]);
  mocks.settle.mockReset().mockResolvedValue({ success: true, data: { txHash: 'A'.repeat(64) } });
  target = document.createElement('main');
  document.body.append(target);
  page = mount(MyVaults, { target });
  await tick();
});
afterEach(async () => {
  await unmount(page);
  target.remove();
});

describe('XRP withdrawal claims on My Vaults', () => {
  it('offers claim recovery even when there are no active vaults and never submits on lookup', async () => {
    expect(target.textContent).toContain('No vaults yet');
    const empty = target.querySelector('.empty-state')!;
    expect(empty.compareDocumentPosition(target.querySelector('#xrp-claims')!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(mocks.read).not.toHaveBeenCalled();
    await checkClaims();
    await vi.waitFor(() => expect(target.textContent).toContain('275.174474'));
    expect(target.textContent).toContain('#20');
    expect(mocks.settle).not.toHaveBeenCalled();
  });

  it('places claim recovery after every sorted vault while keeping existing claim access', async () => {
    (userVaults as unknown as Writable<unknown[]>).set([
      { vaultId: 210, owner: mocks.context.expectedPrincipalText, collateralType: 'ICP' },
      { vaultId: 208, owner: mocks.context.expectedPrincipalText, collateralType: '5zjma-7dsov-wwsll-yojyc-23tbo-ruxmz-i' },
      { vaultId: 209, owner: mocks.context.expectedPrincipalText, collateralType: 'ICP' },
    ]);
    await tick();
    const panel = target.querySelector('#xrp-claims')!;
    const vaults = [...target.querySelectorAll('[data-vault-id]')];
    expect(vaults.map(vault => vault.getAttribute('data-vault-id'))).toEqual(['208', '209', '210']);
    for (const vault of vaults) {
      expect(vault.compareDocumentPosition(panel) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    }
    expect(button('Show XRP withdrawals')).toBeDefined();
    expect(button('Check XRP claims')).toBeDefined();
    expect(mocks.read).not.toHaveBeenCalled();
    expect(mocks.settle).not.toHaveBeenCalled();
  });

  it('rejects an invalid tag, submits the entered address and zero tag, and confirms the same claim', async () => {
    await checkClaims();
    await vi.waitFor(() => expect(button('Settle claim')).toBeDefined());
    const [destination, tag] = target.querySelectorAll<HTMLInputElement>('input');
    await fill(destination, address);
    await fill(tag, '4294967296');
    button('Settle claim')!.click();
    await tick();
    expect(mocks.settle).not.toHaveBeenCalled();
    expect(target.querySelector('[data-claim-feedback="20"]')?.getAttribute('role')).toBe('alert');
    expect(target.querySelector('#withdrawal-claim-20 [data-claim-feedback]')?.textContent).toContain('Destination tag must be');
    await fill(tag, '0');
    button('Settle claim')!.click();
    await vi.waitFor(() => expect(mocks.settle).toHaveBeenCalledWith('20', address, 0, mocks.context));

    await vi.waitFor(() => expect(button('Settle claim')).toBeUndefined());
    expect(mocks.settle).toHaveBeenCalledOnce();
    mocks.read.mockResolvedValue([{ ...claim, inFlight: true, inFlightTxHash: 'A'.repeat(64) }]);
    await checkClaims();
    await vi.waitFor(() => expect(button('Confirm settlement')).toBeDefined());
    expect(button('Settle claim')).toBeUndefined();
    button('Confirm settlement')!.click();
    await vi.waitFor(() => expect(mocks.settle).toHaveBeenLastCalledWith('20', '', undefined, mocks.context));

    await vi.waitFor(() => expect(button('Confirm settlement')).toBeUndefined());
    mocks.read.mockResolvedValue([]);
    await checkClaims();
    await vi.waitFor(() => expect(target.textContent).toContain('Withdrawal status needs checking'));
    expect(target.textContent).not.toContain('Delivered on the XRP Ledger');
    expect(mocks.settle).toHaveBeenCalledTimes(2);
  });

  it('requires a fresh read after a lost response before another payout action', async () => {
    mocks.settle.mockRejectedValueOnce(new Error('Wallet response lost'));
    await checkClaims();
    await vi.waitFor(() => expect(button('Settle claim')).toBeDefined());
    await fill(target.querySelector('input')!, address);
    button('Settle claim')!.click();
    await vi.waitFor(() => expect(target.textContent).toContain('Wallet response lost'));
    expect(button('Settle claim')).toBeUndefined();
    expect(button('Confirm settlement')).toBeUndefined();
    expect(mocks.settle).toHaveBeenCalledWith('20', address, undefined, mocks.context);

    mocks.read.mockResolvedValue([{ ...claim, inFlight: true, inFlightTxHash: 'B'.repeat(64) }]);
    await checkClaims();
    await vi.waitFor(() => expect(target.textContent).toContain('B'.repeat(64)));
    expect(button('Confirm settlement')).toBeDefined();
    expect(target.querySelector('input')).toBeNull();
    expect(mocks.settle).toHaveBeenCalledOnce();
  });

  it('shows read errors and keeps quarantined claims out of settlement', async () => {
    mocks.read.mockRejectedValueOnce(new Error('Backend unavailable'));
    await checkClaims();
    await vi.waitFor(() => expect(target.textContent).toContain('Backend unavailable'));
    mocks.read.mockResolvedValue([{ ...claim, quarantineReason: 'Operator reconciliation' }]);
    await checkClaims();
    await vi.waitFor(() => expect(target.textContent).toContain('#20'));
    expect(button('Settle claim')?.disabled ?? true).toBe(true);
    expect(button('Confirm settlement')?.disabled ?? true).toBe(true);
    expect(mocks.settle).not.toHaveBeenCalled();
  });
});

it('loads existing claims without a signer prompt for Internet Identity and restores exact claim recovery beside its vault', async () => {
  const sibling = { ...claim, claimId: '21', drops: 100n };
  mocks.read.mockResolvedValue([claim, sibling]);
  (userVaults as unknown as Writable<unknown[]>).set([{ vaultId: 208, owner: mocks.context.expectedPrincipalText, collateralType: 'XRP' }]);
  currentWalletType.set('internet-identity');
  await vi.waitFor(() => expect(mocks.read).toHaveBeenCalledOnce());
  const vault = target.querySelector('[data-vault-id="208"]')!;
  const receipt = await vi.waitFor(() => {
    const item = vault.querySelector<HTMLElement>('[aria-label="Withdrawal receipt for claim #20"]');
    expect(item).not.toBeNull();
    return item!;
  });
  expect(receipt.textContent).toContain('275.174474');
  expect(receipt.querySelector('h3')?.textContent).toBe('275.174474 XRP awaiting a receiving address');
  expect(receipt.textContent).toContain('Your XRP is still held for you. Enter the address where you want to receive it.');
  expect(receipt.textContent).toContain('Vault 208 · Withdrawal #20');
  expect(target.querySelector('#xrp-claims input')).toBeNull();
  receipt.querySelector('button')!.click();
  await vi.waitFor(() => expect(document.activeElement).toBe(target.querySelector('#withdrawal-claim-20 input')));
  expect(target.querySelector('#withdrawal-claim-21')).toBeNull();
  expect(mocks.read).toHaveBeenCalledTimes(2);
  expect(mocks.settle).not.toHaveBeenCalled();
});

it('displays a saved receipt on reload and never substitutes a sibling withdrawal for a missing claim', async () => {
  rememberXrpWithdrawal(mocks.context.expectedPrincipalText, 208, '20', claim.drops);
  await unmount(page);
  page = mount(MyVaults, { target });
  await vi.waitFor(() => expect(button('Continue withdrawal')).toBeDefined());
  expect(mocks.read).not.toHaveBeenCalled();
  expect(target.textContent).toContain('Last known status');
  expect(target.textContent).not.toContain('Your XRP is still held for you');
  mocks.read.mockResolvedValue([{ ...claim, claimId: '21' }]);
  button('Continue withdrawal')!.click();
  await vi.waitFor(() => expect(target.textContent).toContain('Claim #20 is no longer outstanding'));
  expect(target.querySelector('input')).toBeNull();
  expect(mocks.settle).not.toHaveBeenCalled();
});

it('retains the verified delivered amount, receiving address, zero tag, and ledger link after the claim is cleared', async () => {
  const hash = 'A'.repeat(64);
  mocks.payment.mockResolvedValue({ hash, destination: address, destinationTag: 0, deliveredDrops: '275174454', feeDrops: '20' });
  mocks.read.mockResolvedValue([{ ...claim, inFlight: true, inFlightTxHash: hash,
    settlementDestination: address, settlementDestinationTag: 0 }]);
  await checkClaims();
  await vi.waitFor(() => expect(target.textContent).toContain('Delivered on the XRP Ledger'));
  mocks.read.mockResolvedValue([]);
  await checkClaims();
  const receipt = target.querySelector('[aria-label="Withdrawal receipt for claim #20"]')!;
  expect(receipt.textContent).toContain('275.174454 XRP');
  expect(receipt.textContent).toContain(address);
  expect(receipt.textContent).toContain('Destination tag 0');
  expect(receipt.querySelector('a')?.href).toBe('https://xrpscan.com/tx/' + hash);
  expect(mocks.settle).not.toHaveBeenCalled();
});

it('explains the direct receipt link while signed out without reading claim data', async () => {
  history.replaceState({}, '', '/vaults#xrp-claims');
  window.dispatchEvent(new Event('hashchange'));
  (isConnected as Writable<boolean>).set(false);
  await vi.waitFor(() => expect(target.querySelector('#xrp-claims')?.textContent).toContain('Connect the same wallet'));
  expect(mocks.read).not.toHaveBeenCalled();
  expect(mocks.settle).not.toHaveBeenCalled();
});

it('lets an Oisy borrower discover an uncached legacy withdrawal on a zero-collateral XRP vault', async () => {
  (userVaults as unknown as Writable<unknown[]>).set([
    { vaultId: 208, owner: mocks.context.expectedPrincipalText, collateralType: '5zjma-7dsov-wwsll-yojyc-23tbo-ruxmz-i', collateralAmount: 0 },
    { vaultId: 210, owner: mocks.context.expectedPrincipalText, collateralType: 'ICP' },
  ]);
  await vi.waitFor(() => expect(button('Show XRP withdrawals')).toBeDefined());
  expect(mocks.read).not.toHaveBeenCalled();
  expect(target.querySelector('[data-vault-id="210"] button')).toBeNull();
  button('Show XRP withdrawals')!.click();
  await vi.waitFor(() => expect(document.activeElement?.id).toBe('xrp-receipt-20'));
  const receipt = target.querySelector('[data-vault-id="208"] #xrp-receipt-20')!;
  expect(receipt.textContent).toContain('275.174474 XRP awaiting a receiving address');
  expect(receipt.textContent).not.toContain('Last known status');
  receipt.querySelector('button')!.click();
  await vi.waitFor(() => expect(document.activeElement).toBe(target.querySelector('#withdrawal-claim-20 input')));
  expect(mocks.read).toHaveBeenCalledTimes(2);
  expect(mocks.settle).not.toHaveBeenCalled();
});

it('refreshes a newly submitted payment on the public ledger without repeating the signed lookup or payout', async () => {
  const hash = 'A'.repeat(64);
  mocks.payment.mockRejectedValueOnce(new Error('Not validated yet')).mockResolvedValue({
    hash, destination: address, destinationTag: null, deliveredDrops: '275174454', feeDrops: '20',
  });
  await checkClaims();
  await vi.waitFor(() => expect(button('Settle claim')).toBeDefined());
  await fill(target.querySelector('input')!, address);
  vi.useFakeTimers();
  try {
    button('Settle claim')!.click();
    await vi.advanceTimersByTimeAsync(0);
    expect(mocks.payment).toHaveBeenCalledOnce();
    expect(target.textContent).toContain('Payment awaiting XRP Ledger confirmation');
    await vi.advanceTimersByTimeAsync(6000);
    await tick();
    expect(target.textContent).toContain('Delivered on the XRP Ledger');
    expect(target.textContent).toContain('Destination tag None');
    expect(button('Finish confirmation')).toBeDefined();
    expect(target.textContent).toContain('Completed receipts are saved in this browser.');
    expect(mocks.payment).toHaveBeenCalledTimes(2);
    expect(mocks.read).toHaveBeenCalledOnce();
    expect(mocks.settle).toHaveBeenCalledOnce();
  } finally {
    vi.useRealTimers();
  }
});

it('isolates checked state, busy state and late lookup replies between owner sessions', async () => {
  const collateralType = '5zjma-7dsov-wwsll-yojyc-23tbo-ruxmz-i';
  const original = mocks.context.expectedPrincipalText;
  (userVaults as unknown as Writable<unknown[]>).set([{ vaultId: 208, owner: original, collateralType }]);
  await checkClaims();
  await vi.waitFor(() => expect(target.querySelector('#xrp-receipt-20')).not.toBeNull());
  let finishOld!: (rows: typeof claim[]) => void;
  mocks.read.mockImplementationOnce(() => new Promise(resolve => { finishOld = resolve; }));
  await checkClaims();
  expect(button('Check XRP claims')?.disabled).toBe(true);

  const nextOwner = Principal.selfAuthenticating(new Uint8Array([7]));
  walletSessionGeneration.set(2);
  (principal as Writable<Principal | null>).set(nextOwner);
  (userVaults as unknown as Writable<unknown[]>).set([{ vaultId: 209, owner: nextOwner.toText(), collateralType }]);
  await vi.waitFor(() => expect(button('Show XRP withdrawals')?.disabled).toBe(false));
  expect(target.querySelector('#xrp-receipt-20')).toBeNull();
  let finishNew!: (rows: typeof claim[]) => void;
  mocks.read.mockImplementationOnce(() => new Promise(resolve => { finishNew = resolve; }));
  button('Show XRP withdrawals')!.click();
  await tick();
  expect(button('Check XRP claims')?.disabled).toBe(true);
  finishOld([claim]);
  await tick();
  expect(button('Check XRP claims')?.disabled).toBe(true);
  expect(target.querySelector('#xrp-receipt-20')).toBeNull();
  finishNew([]);
  await vi.waitFor(() => expect(button('Check XRP claims')?.disabled).toBe(false));
  expect(target.textContent).toContain('No outstanding XRP withdrawals for vault 209');
  expect(mocks.settle).not.toHaveBeenCalled();
});


it('accepts an untouched optional tag and keeps pending and lost-response feedback beside the form', async () => {
  let reject!: (reason: Error) => void;
  mocks.settle.mockImplementationOnce(() => new Promise((_resolve, fail) => { reject = fail; }));
  await checkClaims();
  await vi.waitFor(() => expect(button('Settle claim')).toBeDefined());
  await fill(target.querySelector('input')!, address);
  button('Settle claim')!.click();
  await vi.waitFor(() => expect(mocks.settle).toHaveBeenCalledWith('20', address, undefined, mocks.context));
  const local = target.querySelector('#withdrawal-claim-20 [data-claim-feedback="20"]')!;
  expect(local.getAttribute('role')).toBe('status');
  expect(local.textContent).toContain('Submitting settlement');
  expect(button('Submitting…')?.disabled).toBe(true);
  button('Submitting…')!.click();
  expect(mocks.settle).toHaveBeenCalledOnce();
  reject(new Error('Synthetic signer response lost'));
  await vi.waitFor(() => expect(target.querySelector('[data-claim-feedback="20"]')?.textContent).toContain('Synthetic signer response lost'));
  const feedback = target.querySelector('[aria-label="Settlement status for claim #20"]')!;
  expect(feedback.querySelector('[role="alert"]')?.textContent).toContain('Check XRP claims before trying again');
  expect(button('Settle claim')).toBeUndefined();
  expect(button('Confirm settlement')).toBeUndefined();
  expect(feedback.querySelector('button')?.textContent).toBe('Check claim status');
  mocks.read.mockResolvedValue([{ ...claim, inFlight: true, inFlightTxHash: 'C'.repeat(64) }]);
  feedback.querySelector('button')!.click();
  await vi.waitFor(() => expect(button('Confirm settlement')).toBeDefined());
  expect(mocks.settle).toHaveBeenCalledOnce();
  expect(target.querySelector('input')).toBeNull();
});

it('shows a failed status recheck locally without allowing settlement replay', async () => {
  mocks.settle.mockResolvedValueOnce({ success: false, error: 'Synthetic unavailable result' });
  await checkClaims();
  await vi.waitFor(() => expect(button('Settle claim')).toBeDefined());
  await fill(target.querySelector('input')!, address);
  button('Settle claim')!.click();
  await vi.waitFor(() => expect(button('Check claim status')).toBeDefined());
  mocks.read.mockRejectedValueOnce(new Error('Synthetic lookup unavailable'));
  button('Check claim status')!.click();
  await vi.waitFor(() => expect(target.querySelector('[data-claim-feedback="20"]')?.textContent).toContain('Synthetic lookup unavailable'));
  expect(target.querySelector('[data-claim-feedback="20"]')?.getAttribute('role')).toBe('alert');
  expect(button('Settle claim')).toBeUndefined();
  expect(mocks.settle).toHaveBeenCalledOnce();
});

it('keeps owner-check failures next to the claim and never calls settlement', async () => {
  await checkClaims();
  await vi.waitFor(() => expect(button('Settle claim')).toBeDefined());
  await fill(target.querySelector('input')!, address);
  mocks.capture.mockImplementationOnce(() => { throw new Error('Connect the vault owner wallet'); });
  button('Settle claim')!.click();
  await vi.waitFor(() => expect(target.querySelector('[data-claim-feedback="20"]')?.textContent).toContain('Connect the vault owner wallet'));
  expect(mocks.settle).not.toHaveBeenCalled();
  expect(button('Settle claim')).toBeUndefined();
});

it('keeps a successful reply without a hash uncertain and requires a fresh claim read', async () => {
  mocks.settle.mockResolvedValueOnce({ success: true, data: { txHash: '' } });
  await checkClaims();
  await vi.waitFor(() => expect(button('Settle claim')).toBeDefined());
  await fill(target.querySelector('input')!, address);
  button('Settle claim')!.click();
  await vi.waitFor(() => expect(target.querySelector('[data-claim-feedback="20"]')?.textContent).toContain('did not return a transaction ID'));
  expect(target.textContent).not.toContain('Delivered on the XRP Ledger');
  expect(button('Settle claim')).toBeUndefined();
  expect(mocks.payment).not.toHaveBeenCalled();
  expect(mocks.settle).toHaveBeenCalledWith('20', address, undefined, mocks.context);
});

it('does not expose an old owner settlement result after the wallet session changes', async () => {
  let resolve!: (result: { success: boolean; data: { txHash: string } }) => void;
  mocks.settle.mockImplementationOnce(() => new Promise(finish => { resolve = finish; }));
  await checkClaims();
  await vi.waitFor(() => expect(button('Settle claim')).toBeDefined());
  await fill(target.querySelector('input')!, address);
  button('Settle claim')!.click();
  await vi.waitFor(() => expect(button('Submitting…')).toBeDefined());
  const nextOwner = Principal.selfAuthenticating(new Uint8Array([17]));
  walletSessionGeneration.set(2);
  (principal as Writable<Principal | null>).set(nextOwner);
  mocks.context.assertCurrent = () => false;
  await tick();
  resolve({ success: true, data: { txHash: 'D'.repeat(64) } });
  await tick();
  await vi.waitFor(() => expect(button('Check XRP claims')?.disabled).toBe(false));
  expect(target.querySelector('[data-claim-feedback]')).toBeNull();
  expect(target.textContent).not.toContain('D'.repeat(64));
  expect(mocks.payment).not.toHaveBeenCalled();
});

it('reaches the signer popup inside the click and keeps a blocked popup behind a fresh check', async () => {
  const open = vi.fn(() => null);
  const transport = new PostMessageTransport({
    url: 'https://signer.invalid', window: { open } as unknown as Window,
  });
  mocks.settle.mockImplementationOnce(() => transport.establishChannel());
  await checkClaims();
  await vi.waitFor(() => expect(button('Settle claim')).toBeDefined());
  await fill(target.querySelector('input')!, address);
  button('Settle claim')!.click();
  expect(open).toHaveBeenCalledOnce();
  await vi.waitFor(() => expect(button('Check claim status')).toBeDefined());
  expect(target.textContent?.match(/Couldn’t open the wallet window/g)).toHaveLength(1);
  expect(button('Settle claim')).toBeUndefined();
  expect(mocks.settle).toHaveBeenCalledOnce();
});

it('keeps the signer diagnostic and developer link out of the claim and status error', async () => {
  const error = new Error('Signer window should not be opened outside of click handler, see: https://github.com/slide-computer/signer-js');
  mocks.settle.mockRejectedValueOnce(error);
  await checkClaims();
  await vi.waitFor(() => expect(button('Settle claim')).toBeDefined());
  await fill(target.querySelector('input')!, address);
  button('Settle claim')!.click();
  await vi.waitFor(() => expect(button('Check claim status')).toBeDefined());
  expect(target.textContent).not.toContain('github.com/slide-computer');
  mocks.read.mockRejectedValueOnce(error);
  button('Check claim status')!.click();
  await vi.waitFor(() => expect(target.textContent).toContain('Could not check XRP claims'));
  expect(target.textContent).not.toContain('click handler');
  expect(target.textContent?.match(/Couldn’t open the wallet window/g)).toHaveLength(1);
  expect(mocks.settle).toHaveBeenCalledOnce();
});
