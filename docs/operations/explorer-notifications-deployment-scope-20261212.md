# Explorer notification filter — exact merge and frontend publication scope

Recommendation: approve merging PR [#683](https://github.com/RumiLabsXYZ/rumi-protocol-v2/pull/683) through ordinary required-green checks and publishing only the frozen frontend artifact below if the fresh live baseline still matches.

The overview currently fills with recurring Stability Pool LiquidationNotification records. This two-file change excludes those records only when scope is all, before sorting/trimming the latest rows. Actual LiquidationExecuted successes/failures, the SP lens and full history remain available. No other Explorer candidate is included.

## Exact inputs and checks

- Source `bec4145874f31bd937a0610f6973a20cb6f75c64`, tree `f1fd0df16047f24fc8211e63ab25d25b2a9afb67`, base current main `edc09a37abb50c61a8f92926ef1bfdd79f778a0d`.
- Only LensActivityPanel.svelte and its spec differ from main. Both blobs equal the original passing source8fddd369; every other source path preserves the live header and XRP signer correction.
- Actual retained one-file/two-case Vitest output passed. Current-source production build passed once, including auth/discovery checks; no tests or build replay requested.
- Required frontend CI [49038746761](https://github.com/RumiLabsXYZ/rumi-protocol-v2/actions/runs/49038746761), attempt1, passed its sole standard public-runner job. Actual checkout3b3afcda45a521cf37a6ba1dbe136deb6b48fc1e has ordered parents[edc09a37,bec41458] and exact candidate tree.
- Frozen763 files /11,398,036bytes /490 compression pairs, version1797116933052. Artifact manifest SHA256 `d962293fb1f1a55992e42ef839a4fb082c501774d0fbff24c788ce9c69d5f366`.
- New index SHA256 `8900f2a42edbbd2c4449a60436f700550f0c4259225728c5a718c5e4de797d98`. Exact additive plan SHA256 `a92df4c61757c2ed0bdea8261c84ffc9df48084b9815206d718fa0b766ae4a39`.

## Publication and rollback

Target existing frontend asset canister`tcfua-yaaaa-aaaap-qrd7q-cai`, mainnet, app.rumiprotocol.com, existing rumi_identity publisher with explicit Commit permission. Module04e565b3425fe7510ee16b02adcfe3f01abc9a2725c82a21cb08969241debd62 and controller/permission sets must remain unchanged.

Fresh predecessor readback is header version1797112919613, indexb0a37ef7b90ed7b490fb368c0d7adbeed6d5fad164b2cdd42b5faa7510beae90,2693keys/5260encodings. Stage only31 new immutable keys/93 encodings, verify every old key/property/unplanned encoding and actual uploaded hashes, then activate exactly six index/version encodings. Projected final2724keys/5353encodings,903,366uploaded bytes,three chunk calls. No deletion,unset,property change,permission grant or reinstall. Generated layout import filenames change; header logic and its stylesheet are preserved. XRP signer node remains byte-identical.

Six exact predecessor entry bodies are privately archived. If a known committed activation fails verification, restore only those six entry/version encodings, retaining immutable additions. Stop and reconcile unknown outcomes before any retry. Verify public root,Explorer,full-history and Vaults route graphs/bodies against frozen content, followed by independent public/preservation checks.

## Authority boundary and current hold

Originating Rob approval in Merritt explicitly covered testing,merging and deploying this filter. Automatic approval review nevertheless rejected the merge here: it accepts only a trusted approval in this transcript and treats cross-chat approval evidence as untrusted. A later direct approval here covered private Cody coordination only. No merge command or publication call ran. PR683 is ready and green; this documentation-only approval branch does not update that PR or trigger another CI run.

The requested direct approval is only ordinary green merge of this exact PR and guarded publication/conditional narrow rollback of this exact frozen frontend artifact. No wallet,private customer data,funds,backend/SP deployment,liquidation retry,unpause,paid fallback or access change. Separate SP/XRP work remains testing,investigation and release preparation only.

[Exact artifact,dispatch and CI evidence](evidence/explorer-notifications-approval-20261212/).
