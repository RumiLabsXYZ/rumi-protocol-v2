import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { XrpClaimView } from './xrpVaultService';
import { readXrpWithdrawalPayment } from './xrpWithdrawalPayment';
import {
  getXrpWithdrawalReceipts, markXrpWithdrawalUncertain, rememberXrpWithdrawal,
  rememberXrpWithdrawalSubmission, syncXrpWithdrawalClaims, verifyXrpWithdrawalReceipt
} from './xrpWithdrawalReceipts';

vi.mock('./xrpWithdrawalPayment', () => ({ readXrpWithdrawalPayment: vi.fn() }));
const hash = 'A'.repeat(64);
const dest = 'rDestination';
const claim: XrpClaimView = { claimId: '9007199254740993', vaultId: 208, custodyNonce: 208,
  drops: 275174474n, xrp: 275.174474, createdAtMs: 50, inFlight: false, inFlightTxHash: null, quarantineReason: null };
const payment = {hash, destination: dest, destinationTag: 0, deliveredDrops: '275174454', feeDrops: '20'};
const owner = 'owner-test';
const rows = () => getXrpWithdrawalReceipts(owner);
beforeEach(() => { localStorage.clear(); vi.resetAllMocks(); });

describe('XRP withdrawal receipts', () => {
  it('restores existing claims at their exact ID, and keeps different owners separate', () => {
    rememberXrpWithdrawal(owner, 208, claim.claimId);
    syncXrpWithdrawalClaims(owner, [claim]);
    expect(rows()).toMatchObject([{vaultId: 208, claimId: '9007199254740993', grossDrops: '275174474', state: 'awaiting-address'}]);
    expect(getXrpWithdrawalReceipts('different')).toEqual([]);
    expect(localStorage.length).toBe(1);
  });

  it('requires successful ledger evidence even after the authenticated claim disappears', async () => {
    const inflight = {...claim, inFlight: true, inFlightTxHash: hash, settlementDestination: dest, settlementDestinationTag: 0};
    syncXrpWithdrawalClaims(owner, [inflight]);
    syncXrpWithdrawalClaims(owner, []);
    vi.mocked(readXrpWithdrawalPayment).mockRejectedValueOnce(new Error('temporarily unavailable'));
    expect(await verifyXrpWithdrawalReceipt(owner, claim.claimId)).toBe(false);
    expect(rows()[0]).toMatchObject({state:'needs-check', hash});
    vi.mocked(readXrpWithdrawalPayment).mockResolvedValue(payment);
    expect(await verifyXrpWithdrawalReceipt(owner, claim.claimId)).toBe(true);
    expect(readXrpWithdrawalPayment).toHaveBeenLastCalledWith(hash, {destination:dest, destinationTag:0, grossDrops:'275174474'});
    syncXrpWithdrawalClaims(owner, []);
    markXrpWithdrawalUncertain(owner, claim.claimId);
    expect(rows()[0]).toMatchObject({...payment, state: 'delivered'});
  });

  it('discards a late proof for a replaced transaction', async () => {
    rememberXrpWithdrawalSubmission(owner, claim, hash);
    let finish!: (result: typeof payment) => void;
    vi.mocked(readXrpWithdrawalPayment).mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    const pending = verifyXrpWithdrawalReceipt(owner, claim.claimId);
    const replacement = 'B'.repeat(64);
    rememberXrpWithdrawalSubmission(owner, claim, replacement, hash);
    finish(payment);
    expect(await pending).toBe(false);
    expect(rows()[0]).toMatchObject({state:'submitted', hash:replacement});
  });

  it('ignores a delayed settlement reply after another tab replaced the transaction', () => {
    const replacement = 'C'.repeat(64);
    rememberXrpWithdrawalSubmission(owner, claim, hash);
    rememberXrpWithdrawalSubmission(owner, claim, replacement, hash);
    syncXrpWithdrawalClaims(owner, []);
    rememberXrpWithdrawalSubmission(owner, claim, hash);
    expect(rows()[0]).toMatchObject({hash:replacement, state:'needs-check'});
  });

  it('preserves a newer bound hash and its recipient when a stale tab checks or confirms', async () => {
    syncXrpWithdrawalClaims(owner, [claim]);
    const atReadStart = rows();
    const settled = {...claim, inFlight: true, inFlightTxHash: hash, settlementDestination: dest, settlementDestinationTag: 0};
    syncXrpWithdrawalClaims(owner, [settled]);
    syncXrpWithdrawalClaims(owner, [claim], atReadStart);
    expect(rows()[0]).toMatchObject({state:'submitted', hash, destination:dest});
    syncXrpWithdrawalClaims(owner, [claim]);
    expect(rows()[0]).toMatchObject({state:'needs-check', hash, destination:dest});
    rememberXrpWithdrawalSubmission(owner, claim, hash);
    expect(rows()[0]).toMatchObject({state:'submitted', hash, destination:dest, destinationTag:0});
    vi.mocked(readXrpWithdrawalPayment).mockResolvedValue(payment);
    expect(await verifyXrpWithdrawalReceipt(owner, claim.claimId)).toBe(true);
    expect(rows()[0]).toMatchObject({state:'delivered', destination:dest, destinationTag:0});
  });

  it('retains separate withdrawals from one vault and marks a disappeared claim with no hash as unknown', async () => {
    syncXrpWithdrawalClaims(owner, [claim, {...claim, claimId:'21'}]);
    syncXrpWithdrawalClaims(owner, [claim]);
    const missing = rows().find(r => r.claimId === '21');
    expect(missing?.state).toBe('needs-check');
    expect(await verifyXrpWithdrawalReceipt(owner,'21')).toBe(false);
    expect(readXrpWithdrawalPayment).not.toHaveBeenCalled();
  });

  it('ignores damaged records and does not invent a destination for an authorization without a hash', () => {
    rememberXrpWithdrawal(owner, 208, claim.claimId, claim.drops);
    rememberXrpWithdrawalSubmission(owner, claim, '');
    expect(rows()[0]).toMatchObject({state:'needs-check'});
    expect(rows()[0].destination).toBeUndefined();
    const key = localStorage.key(0)!;
    localStorage.setItem(key, JSON.stringify({...rows()[0], feeDrops:'garbage'}));
    expect(rows()).toHaveLength(0);
  });
});
