import fs from 'node:fs';
import assert from 'node:assert/strict';
import { reachableRoute } from './reachable.mjs';
const check = (route, name, values) => {
  const keys = [...reachableRoute(route)].filter(key => values.every(value => fs.readFileSync(new URL('./frozen-dist' + key, import.meta.url), 'utf8').includes(value)));
  assert.ok(keys.length, `Missing reachable ${name}: ${values.join(', ')}`);
  return { route, name, values, keys };
};
const checks = [
  check('/vaults', 'quoted 3USD repayment controls', ['Repay with 3USD', 'Maximum 3USD to pay', 'Minimum coverage at execution']),
  check('/vaults', 'saved exact-request recovery', ['Check saved repayment', 'Retry saved request only', 'Verify payment block']),
  check('/vaults', 'funded credit wording', ['icUSD applied to debt']),
  check('/vaults', 'runtime quote and repayment interface', ['get_three_usd_repayment_quote', 'repay_to_vault_with_three_usd', 'reconcile_three_usd_repayment', 'get_my_three_usd_repayment']),
  check('/points', 'already-served current season UI', ['Season 2 status', 'Season 1 totals are shown separately']),
];
const existing = JSON.parse(fs.readFileSync('/private/tmp/rumi-xrp-receipt-publication-20261128/receipt-markers.json'));
for (const marker of existing) checks.push(check('/vaults', 'preserved XRP ' + marker.name, marker.values));
fs.writeFileSync(new URL('route-markers.json', import.meta.url), JSON.stringify({ frozenOnly: true, liveWalletOrFinancialAction: false, checks }, null, 2) + '\n', { flag: 'wx' });
console.log(JSON.stringify({ checks: checks.length, routes: ['/vaults', '/points'], result: 'pass', servedOrTransacted: false }));
