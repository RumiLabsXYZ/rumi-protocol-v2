# Net position subheader — source validation, December 5, 2026

**The accepted source-validation work passed: 42 targeted tests and 18 responsive browser observations.** The collapsed subheader shows Net position in dollars; the expanded breakdown reconciles vault equity, Stability Pool deposits and directly wallet-held 3USD without counting SP-held LP twice. Pool-only users remain visible. This is a local real-component fixture result, not a production deployment or a verified customer account balance.

Rob's original Merritt reply `01a249ad-7cb8-77c3-9f90-7643b36a71ef` approved the specifically named Cody–Ellis correction/allocation/results exchange. Cody independently read it. The original denied message/request and all subsequent native failures were retained. Separate build, merge, publication and wallet authority were preserved.

## Source and actual tests

Product source remains `e5dd077057ebe0ce38b76010e5d23f095837a569`, tree `62ece361ad69049ec7c2d6a535c5ef0d633cce7e`; implementation is `35a498c85ecfa6a218b0233cdf6b6075aa85b029`. No product code changed during this validation. Installed canonical SvelteKit sync ran once to supply the missing generated configuration, then exactly three existing files ran once with one Vitest worker:

| File | Passing cases |
| --- | ---: |
| `PositionStrip.rendered.spec.ts` | 12 |
| `positionPools.spec.ts` | 3 |
| `positionSummary.spec.ts` | 27 |
| Total | 42 |

There were zero failed or pending tests. The component cases cover collapsed/expanded visibility, SP-only, wallet-LP-only, combined pools, confirmed empty balances, unavailable balances/prices, visible recovery, old-session results, wallet switching and disconnect. Pool arithmetic verifies direct LP valuation at virtual price and counts SP-held LP only inside the Stability Pool value. [Test summary](evidence/net-position-validation-20261205/test-summary.json).

## Browser result and inspected screenshots

The real `PositionStrip` component ran locally with synthetic read-only balances in a fresh disposable Chrome profile. All **18** combinations passed: widths **1280, 375 and 320**, mixed/pool-only/unavailable states, each collapsed and expanded. Exact fixture totals were $3,026.71, $137.00 and unavailable, respectively. Geometry checked visible totals, horizontal overflow, expanded breakdown and the existing clientHeight-based header compensation. Browser driver exit was 0, with no runtime/console errors. All 42 earlier test passes were reused; no Kit or Vitest replay occurred.

I visually inspected these captured mobile and desktop states. They show the total on the mobile first line, the corresponding expanded components and a pool-only total without a vault. The fixture header is synthetic; this does not establish the complete authenticated production layout.

![375px collapsed mixed position](evidence/net-position-validation-20261205/375-mixed-collapsed.png)

![375px expanded mixed position](evidence/net-position-validation-20261205/375-mixed-expanded.png)

![1280px expanded pool-only position](evidence/net-position-validation-20261205/1280-pool-only-expanded.png)

[All 18 saved observations](evidence/net-position-validation-20261205/browser-observations.json).

## Harness failures retained and resolved

The first monitor expected 38 literal cases and missed four parameterized renderer cases. Native Vitest had passed 42; the post-test count assertion stopped the driver before Chrome. That monitor failure was preserved, and the 42 passes were reused.

The first browser continuation stopped on a fixture measurement mismatch: the component publishes `clientHeight`, while the fixture compared it with the border-inclusive bounding-box height. The next fixture compares the intended clientHeight contract, boundedly waits for the ResizeObserver binding and retains failure measurements. All dollar, clipping, overflow and expansion assertions and all 18 scenarios remained unchanged. Recorded final geometry confirms 36px compensation/clientHeight36 versus border-box37 on desktop, and 265px/clientHeight265 versus border-box266 in the narrow expanded unavailable state. No product defect or product change was required.

The final browser driver passed all 18 observations, but its wrapper's final tuple comparison still rejected DOM strings `"true"`/`"false"` where it expected booleans. Raw wrapper `pass:false` and failure records remain unchanged. A separate **offline saved-evidence verifier** normalized only that serialization and rechecked every unchanged coverage, amount, geometry, resource and closure predicate. No browser rerun was needed. Cody independently reached the same conclusion and released LOCAL. This is reconciled native browser success, not a falsely relabelled raw wrapper pass. [History](evidence/net-position-validation-20261205/validation-history.json), [offline proof](evidence/net-position-validation-20261205/offline-final-verification.json), [independent root proof](evidence/net-position-validation-20261205/independent-final-closure.json).

Each run used bounded source/tool pins, its own empty profile/output namespace, record-only signal handling and cleanup of observed PID+start identities across process groups. Independent full-system censuses confirmed all owned groups and exact profile processes absent. Other user browsers and Clara's separately supervised service were untouched. Final browser runtime was 8.256 seconds, peak owned RSS1,421,787,136 bytes, physical growth7,643,136 bytes, within the issued limits. [Owner closure](evidence/net-position-validation-20261205/owner-independent-closure.json), [evidence index](evidence/net-position-validation-20261205/evidence-index.json).

## Remaining authority and delivery grade

Implemented source, 42 native test passes, 18 synthetic responsive observations, screenshot inspection and independent process/resource closure are established. No hosted CI, production build, merge, asset publication, real wallet read/signing or financial transaction was performed for net position.

The source predates the separately delivered swap correction. Future release preparation must preserve the then-current served frontend when composing a production artifact; this tested source checkout is not itself a publication payload. The next separately authorized step is build/release preparation, not a repeated validation campaign. Existing case/readiness records are updated; a live Lookout update is not claimed here. XRP/backend, pool, recovery and other financial/release holds remain separate.
