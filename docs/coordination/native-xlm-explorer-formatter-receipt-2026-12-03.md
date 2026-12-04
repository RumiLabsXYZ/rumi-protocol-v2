# Native XLM Explorer formatter verification

On December 3, 2026 Pacific, the single retained case `formats native XLM in stroops using the backend synthetic principal` passed against exact source commit `c3e665dd45c7d2bfa69a7e733726455d13636fa7`.

Input: synthetic native XLM collateral and `12_345_678n` stroops. The original test checks the backend-derived synthetic principal and requires the resulting summary to contain `1.2345678 XLM`; both assertions passed. Vitest 2.1.9 reported one passed, four unrelated cases skipped, native exit 0, duration 522 ms. No other tests ran.

The disposable workspace is `/private/tmp/xlm-formatter-c3e665dd-n1rm3s6a`. Source and declarations were extracted from that commit. Installed dependencies were reused read-only from the existing cksol live-deploy worktree; root lockfile and frontend manifest matched byte-for-byte. An isolated Node-environment Vitest config supplied only path aliases, one worker and a workspace-local cache; it omitted the unrelated Svelte/jsdom setup. No dependency install, service, full build, compiler batch or live call occurred. The donor was not edited.

Retained evidence: `preflight.json`, `result.log`, `native-exit.txt` in the disposable workspace. Log SHA256: `e1853090489396cc5911979abee0efe694e37b992a9181de94522c14f4093fc3`.

This is focused local formatter evidence. Inclusion in served frontend bytes remains unverified. Supported XLM deposit, withdrawal and claim flows and overall integration remain open; Frozen state and all signing, provider, testnet, funds and deployment holds remain unchanged.

WP5 closeout: Mara is the single accountable owner; stale unrun wording was replaced with the dated result above. Lookout advanced 77 to 78, source revision `7f621933e95dbe7cceb36118da6e9ccfefbe1c5c61076117f4c7338aa547c232`; final canonical publisher dry-run read back board, presentation, Plain English summary, priorities and repository association unchanged. Initial publication encountered Candid Nat inference, then presentation type inference errors; these were data errors, not automatic-review denials. A temporary adapter invoked the same publisher with its checked-in backend Candid interface and explicit revision Nat through the same manifest/identity; partial board success was reconciled before finishing sidecars, with no duplicate board update. Historical action denials and integration holds remain preserved.
