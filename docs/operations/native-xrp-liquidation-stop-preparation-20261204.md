# Native-XRP liquidation-only stop — source prepared, validation held

Rob requested temporary native-XRP liquidation ineligibility. The narrow backend source is prepared at **`a98c04b870302e92769bb1e9b1502d2632718a7f`** on `codex/native-xrp-liquidation-stop-20261204`. It is **not compiled, tested, built or deployed**. There is no candidate artifact hash and no production approval request yet.

Rob subsequently explicitly approved `Frozen` as a temporary bridge in Merritt's original chat, human message `01a2446c-4dd6-7921-8611-49877dde3bf6`: “yeah, freeze xrp. i don't want anyone getting liquidated”. Merritt's one status update returned `Ok`; this owner's fresh public read also shows native-XRP custody and `Frozen`. **That approved live freeze remains in place.** It blocks borrower operations too; this source preparation does not lift it, silently override it or claim borrowers are currently unblocked.

## Source and intended behavior

Base is the served-source commit `3f637be76d28a97996b497071ed5231ac72eee93`, whose backend tree `9b262a85f7b721b6b70a10e0e8b2345451b446c8` exactly matches deployed build source `c57968ba`. Fresh certified metadata at December 4, 8:33 PM PST reports backend `tfesu-vyaaa-aaaap-qrd7a-cai`, module `157cb8321100b7656106a50254c7629a0b08916e928a5d9a9b5e54a584edbc21`. [Baseline](evidence/native-xrp-liquidation-stop-20261204/certified-backend-baseline.json).

Existing status `Paused` still allows liquidation; `Frozen` is the broader emergency brake. No existing equivalent liquidation-only control was found. This candidate adds a **temporary source-bound admission gate**, classified by canonical XRP collateral principal or native-XRP custody. It adds no stable fields, Candid methods, dependencies or runtime permissions. Removing this compiled stop would require another explicitly approved backend release; it has no automatic expiry or new admin toggle.

The gate covers:

- **Manual full and partial liquidation:** all four existing core routes use the new liquidation-only guard before any incoming token pull or XRP claim creation. This covers icUSD, ckUSDC and ckUSDT, including full repayment through the partial stable route.
- **Ordinary SP admission:** fresh preparation and an old prepared request's first unattempted/unproven payment are gated. Already-attempted or proven payment tuples and post-accounting payout settlement keep their original paths.
- **Native-XRP SP admission:** the public preflight wrapper rejects before creating or reusing a burn admission. Existing proven-burn submission against its retained preflight, cached absorb results, status, burn-refund and XRP claim settlement are unchanged. An unproved SP intent must preflight again before burning; rejection does not clear an already-attempted burn. Existing exact-proof recovery remains the route for a lost burn reply. See the unchanged SP flow at `src/stability_pool/src/liquidation.rs:2196-2235`, `2280-2293` and its existing regression `ambiguous_native_xrp_burn_survives_retry_preflight_error_and_never_reburns`.
- **Bot and generic SP/3USD rails:** these already reject native-XRP custody before money movement. They retain those gates; neither bot collateral scope nor pool readiness changes.
- **Eligibility:** legacy/paginated manual discovery, SP point quotes and bot/SP notification payloads exclude the stopped collateral. The unhealthy scan and routing-prune inputs are deliberately unchanged: stopping liquidation must not make an unresolved claim look recovered.

Borrower entry points, collateral status rules, settlement/reconciliation constructors, ownership, balances, pending requests and ledgers are unchanged. Other collateral keeps its existing admission rules. The proposed gate does not clear the separate 175 bot claim or 215 SP journal, bypass existing global/per-vault holds or restart the pool.

These are source-level preservation claims. The current approved `Frozen` status still restricts borrower operations and may independently restrict old workflows. **Restoring native XRP to `Active` is excluded from this handoff.** A future approval may explicitly pair verified installation with that narrow status restoration if Rob wants borrower functionality back while this independent liquidation stop remains. Installation alone would not restore it.

## Verification completed and missing

- `git diff --check`: pass.
- `rustfmt --check --edition 2021` on the new regression file: pass.
- Two reused independent reviewers inspected route coverage and settlement preservation: pass, source-only. Neither executed tests or builds.
- Six focused Rust regressions are written for native/canonical classification, rejection before mutation, borrower/claim guard preservation, other-collateral/SP quote eligibility and unfunded-versus-attempted/proven payment admission. **None ran.**
- The existing 26 backend native-SP contract tests and the one existing SP ambiguous-burn/preflight-error regression are selected for the same bounded validation; no new harness or broad audit is proposed.
- Checked-in Candid/declarations and stable-state field shapes have no diff. Compiled interface/artifact identity, executable-code size and production-marker checks still require the build.

[Source coverage and boundary evidence](evidence/native-xrp-liquidation-stop-20261204/source-coverage-and-boundary.json). Source inspection is not a passing compile, runtime proof or release approval.

## Exact validation request and current boundary

[Prepared request](evidence/native-xrp-liquidation-stop-20261204/PREPARED-VALIDATION-REQUEST.json), SHA256 **`97feee84ecde7f685b7706c9ea2bfa4532e1fa2c684253716c93d078968f3fde`**. It pins the exact source/tree and all build/test/config inputs.

The requested included-capacity LOCAL sequence is: six new backend regressions; 26 existing native-SP contract tests; the one existing lost-burn/preflight-error regression; then exactly one canonical `icp build rumi_protocol_backend -e mainnet-live`. One Cargo worker, offline dependencies, source-matched owned warm cache, no dependency/toolchain installation and no extra workers. Proposed envelope: 3,600 seconds including 90 seconds closure, 8 GiB owned RSS, 16 GiB physical growth, 8 MiB log, 20 GiB free-space floor. These are **unissued proposal limits**, not an allocation. The existing scheduler must source-bind its accepted runner/cache before admitting execution.

The shared record currently has `heavyAllowed=false`, no LOCAL allocation and no LOCAL owner. [Observation](evidence/native-xrp-liquidation-stop-20261204/resource-admission-observation.json). No Cargo test/check/build or Wasm optimization was started, and no allocation was self-issued. The prior frontend allocation cannot be reused.

Cody remains the existing scheduler. Direct human authorization to share this new private XRP source/build request with Cody is not established by a peer delegation alone; the retained Adrian–Cody consent in this chat is scoped to Vault 208. No new message, alternate sender/route or automatic-review retry was attempted. The existing central owner should verify applicable direct coverage or obtain one bounded authorization for this exact request, then obtain fresh LOCAL admission. No additional credit-funded capacity is requested.

## Later release scope, held until actual artifact proof

Recommendation: retain the approved live `Frozen` bridge while finishing normal validation. If green, freeze the actual artifact and return the final publication/upgrade decision with its hashes. The prospective production scope is **one backend upgrade only** on `tfesu-vyaaa-aaaap-qrd7a-cai`; no frontend, bot, SP, pool, ledger, permissions or controller deployment/config changes.

Use the unchanged canonical shrink/optimize/gzip/mainnet-marker pipeline. Record the compressed install-file SHA256 separately from decompressed Wasm content SHA256, size/code budget, Candid identity, native exits and owned-process closure. Use the existing source-matched backup/drain/upgrade process only under subsequent exact approval; upgrade args must preserve the existing SP liquidation pause and protocol mode. Current XRP `Frozen` status and incident journals must be retained/read back. No snapshot/private-state export is authorized by this preparation.

No upgrade, config lift, rollback, payout, liquidation replay, reserve spend or journal clearance is approved here. An old-module rollback would remove this independent stop, so it must not be presented as an automatic contingency. The final executable scope and any explicit Frozen-to-Active decision must wait for actual validation/artifact results.

The prior ckStable frontend preparation and both incident evidence directories remain preserved. Session inventory showed 6% free; guarded cleanup found zero eligible worktrees and removed zero. Optional broad suites, new fault-injection frameworks and repeated review rounds are deferred under demo-first policy. Actual build/test omissions remain above, rather than being represented as a release-ready result.
