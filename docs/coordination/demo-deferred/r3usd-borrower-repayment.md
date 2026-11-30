# R3USD borrower repayment: deferred proof and limits

Owners: Adrian (backend/combined release) and Ellis (frontend), existing R3USD-01/02.

Implemented, focused-tested and built. Deployment, funded payment and merge remain held for Rob's separate decision on `docs/operations/three-usd-repayment-deployment-20261129.md`.

Not established: a real canister upgrade with existing production state, actual wallet consent, direct live ICRC-2/ICRC-3 settlement and refreshed customer debt/balances. UI suites mock wallet/backend responses; built route checks establish code reachability only. Before calling this accepted for client money, gather those separate proofs under exact authority. The 34 pre-existing frontend check errors / 67 warnings remain unchanged; production build and focused tests pass.

Optional improvements deferred: archived-block recovery, automatic negative-proof cancellation/unlock, wider harnesses, additional audit rounds and redundant rebuilds. Direct positive-proof recovery and exact tuple retry are implemented; unresolved evidence remains held. Do not manufacture those optional features as a deployment gate.

At the next priority decision compare actual borrower consent and debt reduction with the goal of avoiding a separate manual conversion; keep any unresolved outcome in this existing case. No deployment or funded action is implied by this record.
