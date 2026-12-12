import { readable, writable } from 'svelte/store';
import { CONFIG } from '$lib/config';
import type { XrpClaimView } from './xrpVaultService';
import { readXrpWithdrawalPayment } from './xrpWithdrawalPayment';

export interface XrpWithdrawalReceipt {
  claimId: string;
  vaultId: number;
  grossDrops?: string;
  state: 'awaiting-address' | 'submitted' | 'needs-check' | 'delivered' | 'on-hold';
  hash?: string;
  destination?: string;
  destinationTag?: number | null;
  deliveredDrops?: string;
  feeDrops?: string;
}

// Store each withdrawal separately so two tabs handling different claims can't overwrite each other.
const prefix = 'rumi.xrp.withdrawal.v1:';
const memory = new Map<string, XrpWithdrawalReceipt>();
const revision = writable(0);
function changed() { revision.update(n => n + 1); }
export const xrpWithdrawalReceiptRevision = readable(0, set => {
  const unsubscribe = revision.subscribe(set);
  function receive(event: StorageEvent) {
    if (!event.key || event.key.startsWith(prefix)) changed();
  }
  if (typeof window !== 'undefined') window.addEventListener('storage', receive);
  return () => {
    unsubscribe();
    if (typeof window !== 'undefined') window.removeEventListener('storage', receive);
  };
});

function ownerPrefix(owner: string) {
  return `${prefix}${CONFIG.currentCanisterId}:${encodeURIComponent(owner)}:`;
}
const digits = /^(0|[1-9]\d*)$/;
const hashPattern = /^[0-9a-f]{64}$/i;
const states = new Set(['awaiting-address', 'submitted', 'needs-check', 'delivered', 'on-hold']);

function read(key: string): XrpWithdrawalReceipt | undefined {
  const fallback = memory.get(key);
  if (fallback) return fallback;
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return;
    const r = JSON.parse(raw) as XrpWithdrawalReceipt;
    if (!r || typeof r.claimId !== 'string' || !digits.test(r.claimId) || !key.endsWith(':' + r.claimId)
      || !Number.isSafeInteger(r.vaultId) || r.vaultId < 0 || !states.has(r.state)
      || (r.hash != null && (typeof r.hash !== 'string' || !hashPattern.test(r.hash)))
      || [r.grossDrops, r.deliveredDrops, r.feeDrops].some(n => n != null && (typeof n !== 'string' || !digits.test(n)))
      || (r.destination != null && typeof r.destination !== 'string')
      || (r.destinationTag != null && (!Number.isInteger(r.destinationTag) || r.destinationTag < 0 || r.destinationTag > 0xffffffff))) return;
    if (r.state === 'delivered' && (!r.hash || !r.destination || !r.deliveredDrops || !r.feeDrops)) return;
    return r;
  } catch { return undefined; }
}

function save(owner: string, receipt: XrpWithdrawalReceipt) {
  if (!owner || !digits.test(receipt.claimId) || !Number.isSafeInteger(receipt.vaultId)) return;
  const key = ownerPrefix(owner) + receipt.claimId;
  const encoded = JSON.stringify(receipt);
  if (JSON.stringify(read(key)) === encoded) return;
  try {
    localStorage.setItem(key, encoded);
    memory.delete(key);
  } catch {
    // The withdrawal still exists when the browser cannot persist its local copy.
    memory.set(key, receipt);
  }
  changed();
}

export function getXrpWithdrawalReceipts(owner: string): XrpWithdrawalReceipt[] {
  if (!owner) return [];
  const scope = ownerPrefix(owner);
  const keys = new Set([...memory.keys()].filter(key => key.startsWith(scope)));
  try {
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i);
      if (key?.startsWith(scope)) keys.add(key);
    }
  } catch { /* In-memory receipts remain usable when storage is disabled. */ }
  return [...keys].flatMap(key => read(key) ?? [])
    .sort((a, b) => b.claimId.length - a.claimId.length || b.claimId.localeCompare(a.claimId));
}

export function rememberXrpWithdrawal(owner: string, vaultId: number, claimId: string, drops?: bigint) {
  const prior = read(ownerPrefix(owner) + claimId);
  if (prior) return;
  save(owner, { vaultId, claimId, grossDrops: drops?.toString(), state: 'awaiting-address' });
}

export function markXrpWithdrawalUncertain(owner: string, claimId: string) {
  const prior = read(ownerPrefix(owner) + claimId);
  if (prior && prior.state !== 'delivered' && prior.state !== 'on-hold') {
    save(owner, { ...prior, state: 'needs-check' });
  }
}

/** Replace pending status only from a successful authenticated borrower-claim lookup. */
export function syncXrpWithdrawalClaims(owner: string, claims: XrpClaimView[], atReadStart?: XrpWithdrawalReceipt[]) {
  const startingRows = atReadStart && new Map(atReadStart.map(row => [row.claimId, JSON.stringify(row)]));
  const changedDuringRead = (id: string, row?: XrpWithdrawalReceipt) =>
    startingRows !== undefined && startingRows.get(id) !== JSON.stringify(row);
  const outstanding = new Set(claims.map(c => c.claimId));
  for (const claim of claims) {
    const prior = read(ownerPrefix(owner) + claim.claimId);
    if (prior?.state === 'delivered' || changedDuringRead(claim.claimId, prior)) continue;
    const hash = claim.inFlightTxHash?.toUpperCase();
    const samePayment = !!hash && prior?.hash === hash;
    const row: XrpWithdrawalReceipt = {
      claimId: claim.claimId, vaultId: claim.vaultId, grossDrops: claim.drops.toString(),
      state: claim.quarantineReason != null ? 'on-hold' : claim.inFlight ? 'submitted' : 'awaiting-address'
    };
    if (hash && hashPattern.test(hash)) {
      row.hash = hash;
      row.destination = claim.settlementDestination ?? (samePayment ? prior?.destination : undefined);
      row.destinationTag = claim.settlementDestinationTag === undefined && samePayment
        ? prior?.destinationTag : claim.settlementDestinationTag;
    } else if (prior?.hash) {
      // Even a successful owner query may predate another tab's submission.
      // Retain the last bound hash until the ledger or a newer settlement resolves it.
      row.hash = prior.hash;
      row.destination = prior.destination;
      row.destinationTag = prior.destinationTag;
      if (row.state === 'awaiting-address') row.state = 'needs-check';
    }
    save(owner, row);
  }
  for (const row of getXrpWithdrawalReceipts(owner)) {
    if (!outstanding.has(row.claimId) && row.state !== 'delivered' && !changedDuringRead(row.claimId, row)) {
      save(owner, { ...row, state: 'needs-check' });
    }
  }
}

/** Capture the exact hash returned by settlement before a later confirmation removes the claim. */
export function rememberXrpWithdrawalSubmission(owner: string, claim: XrpClaimView, hash: string, hashAtStart?: string) {
  if (!hashPattern.test(hash)) {
    markXrpWithdrawalUncertain(owner, claim.claimId);
    return;
  }
  const prior = read(ownerPrefix(owner) + claim.claimId);
  const canonical = hash.toUpperCase();
  if (prior?.state === 'delivered' || (prior?.hash && prior.hash !== canonical && prior.hash !== hashAtStart)) return;
  // A stale form can return the hash of a payment another tab already sent.
  // A typed recipient is intent. Only the backend's matching settlement or the ledger proves where it went.
  const observed = claim.inFlightTxHash?.toUpperCase() === canonical ? claim : undefined;
  const same = prior?.hash === canonical ? prior : undefined;
  save(owner, {
    claimId: claim.claimId, vaultId: claim.vaultId, grossDrops: claim.drops.toString(),
    state: 'submitted', hash: canonical, destination: observed?.settlementDestination ?? same?.destination,
    destinationTag: observed?.settlementDestinationTag !== undefined ? observed.settlementDestinationTag : same?.destinationTag
  });
}

/** Claim disappearance and a successful submit response are insufficient to mark XRP delivered. */
export async function verifyXrpWithdrawalReceipt(owner: string, claimId: string): Promise<boolean> {
  const key = ownerPrefix(owner) + claimId;
  const before = read(key);
  if (!before?.hash || before.state === 'on-hold') return false;
  if (before.state === 'delivered') return true;
  try {
    const payment = await readXrpWithdrawalPayment(before.hash, {
      destination: before.destination, destinationTag: before.destinationTag, grossDrops: before.grossDrops
    });
    const now = read(key);
    if (now?.hash !== before.hash || now.state === 'on-hold') return false;
    save(owner, { ...now, ...payment, state: 'delivered' });
    return true;
  } catch { return false; }
}
