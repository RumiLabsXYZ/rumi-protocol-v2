import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { CONFIG } from '$lib/config';
import * as wallet from './xrplWalletService';
import { readXrpWithdrawalPayment, xrpWithdrawalTxUrl } from './xrpWithdrawalPayment';

const hash = 'A1'.repeat(32);
const source = 'rHb9CJAWyB4rj91VRWn96DkukG4bwdtyTh';
const destination = 'rPEPPER7kfTD9w2To4CQk6UCfuHM9c6GDY';
const expected = { source, destination, destinationTag: 0, grossDrops: '275174474' };
const tx = { TransactionType: 'Payment', Account: source, Destination: destination, DestinationTag: 0,
  DeliverMax: '275174454', Fee: '20', Flags: 0 };
const result = { hash, validated: true, tx_json: tx, meta: { TransactionResult: 'tesSUCCESS', delivered_amount: '275174454' } };
const response = (result: unknown) => new Response(JSON.stringify({ result }), { status: 200 });

beforeEach(() => { vi.spyOn(CONFIG, 'isLocal', 'get').mockReturnValue(false); });
afterEach(() => { vi.restoreAllMocks(); });

describe('XRP withdrawal payment receipt', () => {
  it('looks up the exact mainnet hash, preserves zero tags, and returns ledger-delivered drops', async () => {
    const request = vi.fn(async () => response(result));
    await expect(readXrpWithdrawalPayment(hash.toLowerCase(), expected, request)).resolves.toEqual({
      hash, destination, destinationTag: 0, deliveredDrops: '275174454', feeDrops: '20',
    });
    expect(request).toHaveBeenCalledWith('https://xrplcluster.com', expect.objectContaining({
      method: 'POST', signal: expect.any(AbortSignal),
      body: JSON.stringify({ method: 'tx', params: [{ transaction: hash, binary: false, api_version: 2 }] }),
    }));
  });

  it('falls back on missing archive history and verifies v1 flat fields with no tag', async () => {
    const { DestinationTag, DeliverMax, ...fields } = tx;
    const request = vi.fn().mockResolvedValueOnce(response({ error: 'txnNotFound' })).mockResolvedValueOnce(
      response({ ...fields, validated: true, hash, Amount: DeliverMax, meta: result.meta }));
    await expect(readXrpWithdrawalPayment(hash, { destination, destinationTag: null }, request))
      .resolves.toMatchObject({ destination, destinationTag: null, deliveredDrops: DeliverMax });
    expect(request.mock.calls.map(([endpoint]) => endpoint)).toEqual(['https://xrplcluster.com', 'https://s1.ripple.com:51234']);
  });

  it('accepts a fee consumed by a prior failed attempt, retaining exact integer arithmetic', async () => {
    const exact = '9007199254740993';
    const request = vi.fn(async () => response({ ...result, tx_json: { ...tx, DeliverMax: exact },
      meta: { ...result.meta, delivered_amount: exact } }));
    await expect(readXrpWithdrawalPayment(hash, { ...expected, grossDrops: '9007199254741033' }, request))
      .resolves.toMatchObject({ deliveredDrops: exact, feeDrops: '20' });
  });

  it.each([
    ['wrong hash', { ...result, hash: 'BB'.repeat(32) }],
    ['contradictory hash', { ...result, tx_json: { ...tx, hash: 'BB'.repeat(32) } }],
    ['unvalidated', { ...result, validated: false }],
    ['failed', { ...result, meta: { ...result.meta, TransactionResult: 'tecFAILED' } }],
    ['another transaction type', { ...result, tx_json: { ...tx, TransactionType: 'TrustSet' } }],
    ['missing delivered amount', { ...result, meta: { TransactionResult: 'tesSUCCESS' } }],
    ['issued currency', { ...result, meta: { ...result.meta, delivered_amount: { currency: 'USD', value: '1' } } }],
    ['partial payment', { ...result, tx_json: { ...tx, Flags: 0x20000 } }],
    ['wrong nominal amount', { ...result, tx_json: { ...tx, DeliverMax: '275174455' } }],
    ['self payment', { ...result, tx_json: { ...tx, Destination: source } }],
    ['missing zero tag', { ...result, tx_json: { ...tx, DestinationTag: undefined } }],
    ['invalid destination tag', { ...result, tx_json: { ...tx, DestinationTag: '0' } }],
    ['invalid fee', { ...result, tx_json: { ...tx, Fee: '0.1' } }],
  ])('rejects %s', async (_, candidate) => {
    await expect(readXrpWithdrawalPayment(hash, expected, async () => response(candidate))).rejects.toThrow('could not be verified');
  });

  it.each([{ source: destination }, { destination: source }, { destinationTag: null },
    { grossDrops: '275174473' }, { grossDrops: '275174475' }])('rejects conflicting claim evidence %j', async (mismatch) => {
    await expect(readXrpWithdrawalPayment(hash, { ...expected, ...mismatch }, async () => response(result))).rejects.toThrow();
  });

  it('bounds each stalled endpoint and reports unavailable evidence', async () => {
    vi.useFakeTimers();
    try {
      const request = vi.fn((_url: RequestInfo | URL, options?: RequestInit) =>
        new Promise<Response>((_resolve, reject) => {
          options!.signal!.addEventListener('abort', () => reject(new Error('Timeout')), { once: true });
        }));
      const verification = expect(readXrpWithdrawalPayment(hash, expected, request)).rejects.toThrow('could not be verified');
      await vi.runAllTimersAsync();
      await verification;
      expect(request).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it('selects the local fixture explorer and never looks up malformed hashes', async () => {
    const request = vi.fn();
    expect(xrpWithdrawalTxUrl(hash)).toBe(`https://xrpscan.com/tx/${hash}`);
    expect(xrpWithdrawalTxUrl('../')).toBeNull();
    await expect(readXrpWithdrawalPayment('00', expected, request)).rejects.toThrow('Invalid XRP');
    expect(request).not.toHaveBeenCalled();
    vi.spyOn(CONFIG, 'isLocal', 'get').mockReturnValue(true);
    const network = vi.spyOn(wallet, 'expectedXrplNetwork').mockReturnValue('testnet');
    expect(xrpWithdrawalTxUrl(hash)).toBe(`https://testnet.xrpl.org/transactions/${hash}`);
    network.mockReturnValue('devnet');
    expect(xrpWithdrawalTxUrl(hash)).toBe(`https://devnet.xrpl.org/transactions/${hash}`);
  });
});
