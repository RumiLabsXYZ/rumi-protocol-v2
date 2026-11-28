import { DEFAULT_XRPL_RPC_ENDPOINTS } from '$lib/components/borrow/xrpDepositFlow';
import { CONFIG } from '$lib/config';
import { expectedXrplNetwork, type XrplNetworkName } from './xrplWalletService';
import { isValidXrplClassicAddress } from './xrpPayoutHelpers';

export interface XrpWithdrawalPayment {
  hash: string;
  destination: string;
  destinationTag: number | null;
  deliveredDrops: string;
  feeDrops: string;
}

export interface ExpectedXrpWithdrawal {
  source?: string;
  destination?: string;
  destinationTag?: number | null;
  grossDrops?: string;
}

const TX_HASH = /^[0-9a-f]{64}$/i;
const TX_EXPLORERS: Record<XrplNetworkName, string> = {
  mainnet: 'https://xrpscan.com/tx/',
  testnet: 'https://testnet.xrpl.org/transactions/',
  devnet: 'https://devnet.xrpl.org/transactions/',
};

function withdrawalNetwork(): XrplNetworkName {
  // Production collateral settlement requires the mainnet signing key. The Xaman
  // wallet's default test network applies only when running a local fixture here.
  return CONFIG.isLocal ? expectedXrplNetwork() : 'mainnet';
}

export function xrpWithdrawalTxUrl(hash: string): string | null {
  return TX_HASH.test(hash) ? TX_EXPLORERS[withdrawalNetwork()] + hash.toUpperCase() : null;
}

function object(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new Error('Incomplete XRP Ledger transaction.');
  }
  return value as Record<string, unknown>;
}

function drops(value: unknown): string {
  if (typeof value !== 'string' || !/^[1-9]\d{0,17}$/.test(value) || BigInt(value) > 100_000_000_000_000_000n) {
    throw new Error('Expected a positive native XRP amount in drops.');
  }
  return value;
}

function paymentFromResponse(data: unknown, hash: string, expected: ExpectedXrpWithdrawal): XrpWithdrawalPayment {
  const result = object(object(data).result);
  const tx = result.tx_json === undefined ? result : object(result.tx_json);
  const meta = object(result.meta);
  // rippled v1 returns flat transaction fields. In v2 the hash is outside tx_json.
  const returnedHash = result.hash ?? tx.hash;
  if (typeof returnedHash !== 'string' || returnedHash.toUpperCase() !== hash ||
      (tx.hash !== undefined && (typeof tx.hash !== 'string' || tx.hash.toUpperCase() !== hash)) ||
      result.error || result.validated !== true || meta.TransactionResult !== 'tesSUCCESS' ||
      tx.TransactionType !== 'Payment') throw new Error('No validated successful payment for this hash.');

  const flags = tx.Flags ?? 0;
  const deliveredDrops = drops(meta.delivered_amount);
  if (typeof flags !== 'number' || !Number.isInteger(flags) || flags < 0 || flags > 0xffffffff ||
      (flags & 0x00020000) !== 0 || tx.Paths !== undefined || tx.SendMax !== undefined ||
      (tx.DeliverMax ?? tx.Amount) !== deliveredDrops) throw new Error('Expected a direct native XRP payment.');

  const { Account: source, Destination: destination } = tx;
  const tag = tx.DestinationTag;
  if (typeof source !== 'string' || !isValidXrplClassicAddress(source) ||
      typeof destination !== 'string' || !isValidXrplClassicAddress(destination) || source === destination ||
      (tag !== undefined && (typeof tag !== 'number' || !Number.isInteger(tag) || tag < 0 || tag > 0xffffffff))) {
    throw new Error('Invalid XRP payout accounts or destination tag.');
  }
  const destinationTag = tag === undefined ? null : tag;
  if ((expected.source !== undefined && source !== expected.source) ||
      (expected.destination !== undefined && destination !== expected.destination) ||
      (expected.destinationTag !== undefined && expected.destinationTag !== destinationTag)) {
    throw new Error('Payout details do not match this claim.');
  }

  const feeDrops = drops(tx.Fee);
  if (expected.grossDrops !== undefined) {
    // A failed prior attempt can consume one fee from the recorded gross claim.
    const remaining = BigInt(drops(expected.grossDrops)) - BigInt(deliveredDrops) - BigInt(feeDrops);
    if (remaining < 0n || remaining % BigInt(feeDrops) !== 0n) {
      throw new Error('Payout amount does not match this claim.');
    }
  }
  return { hash, destination, destinationTag, deliveredDrops, feeDrops };
}

/** Read only the settlement hash already associated with the selected claim. */
export async function readXrpWithdrawalPayment(
  hash: string, expected: ExpectedXrpWithdrawal, fetchImpl: typeof fetch = fetch,
): Promise<XrpWithdrawalPayment> {
  if (!TX_HASH.test(hash)) throw new Error('Invalid XRP settlement transaction hash.');
  const canonical = hash.toUpperCase();
  const body = JSON.stringify({ method: 'tx', params: [{ transaction: canonical, binary: false, api_version: 2 }] });
  for (const endpoint of DEFAULT_XRPL_RPC_ENDPOINTS[withdrawalNetwork()]) {
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 6500);
    try {
      const response = await fetchImpl(endpoint, {
        method: 'POST', headers: { 'Content-Type': 'application/json' }, body,
        credentials: 'omit', redirect: 'error', signal: controller.signal,
      });
      if (response.ok) return paymentFromResponse(await response.json(), canonical, expected);
    } catch {
      // An endpoint may lack this ledger's history or the matching validated result.
    } finally {
      clearTimeout(timeout);
    }
  }
  throw new Error('The XRP Ledger payment could not be verified. Check its transaction in the explorer or try again later.');
}
