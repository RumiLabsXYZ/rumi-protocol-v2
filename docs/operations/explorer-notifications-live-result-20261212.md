# Explorer overview notification filter — live result, December 12, 2026

The isolated notification filter is deployed at https://app.rumiprotocol.com/explorer, version **1797116933052**. Recurring Stability Pool LiquidationNotification records are excluded only from the all-source overview before sorting/trimming. Actual LiquidationExecuted successes and failures, the Stability Pool lens and full activity history remain available. No other Explorer candidate or SP/XRP payout change is included.

## Source and verification

Source `bec4145874f31bd937a0610f6973a20cb6f75c64`, tree `f1fd0df16047f24fc8211e63ab25d25b2a9afb67`, differs from predecessor main `edc09a37abb50c61a8f92926ef1bfdd79f778a0d` only in LensActivityPanel and its spec. Those blobs equal the original passing 8fddd369 source. One file/two mocked component cases passed, covering newest eligible overview rows, the SP view and full-history link; actual retained output was independently recovered, not rerun.

One current-source production build passed with auth/discovery postbuild checks. Required CI [49038746761](https://github.com/RumiLabsXYZ/rumi-protocol-v2/actions/runs/49038746761), attempt1, passed its sole standard public frontend job. Actual checkout 3b3afcda45a521cf37a6ba1dbe136deb6b48fc1e has ordered parents [edc09a37,bec41458] and exact candidate tree. [PR683](https://github.com/RumiLabsXYZ/rumi-protocol-v2/pull/683) merged as `473878c6177ce49d4508d8d01288c42960394eae`.

The frozen build contains 763 files, 11,398,036bytes and 490 verified compression pairs. Artifact manifest SHA256 `d962293fb1f1a55992e42ef839a4fb082c501774d0fbff24c788ce9c69d5f366`; dispatch plan SHA256 `a92df4c61757c2ed0bdea8261c84ffc9df48084b9815206d718fa0b766ae4a39`; new entry SHA256 `8900f2a42edbbd2c4449a60436f700550f0c4259225728c5a718c5e4de797d98`.

The actual Explorer bundle is `/_app/immutable/nodes/26.Bd31a2HV.js`, SHA256 `878579514295a188080d7f71758c49378eca3d163c5021dd567a64ce0e24005d`. The shared layout's generated import edge changes its filename to `0.Dd-j2_R7.js`; direct comparison proves unchanged header logic apart from that generated edge and its store bridge. Header CSS and the XRP signer node remain byte-identical. An initial whole-layout hash assumption was corrected before publication/readback; no rebuild occurred.

## Publication and preservation

The existing publisher's Commit role, certified module/controllers and live header-version 1797112919613 baseline were rechecked. Six exact predecessor entry encodings were privately archived. Stage batch 732 created 31 immutable keys and set 93 encodings, 897,501bytes; actual typed inputs and returned chunk IDs were checked against frozen files. After full stage preservation/content verification passed, activation batch 733 set only six index/version encodings, 5,865bytes. No deletion,property change,permission grant,reinstall or rollback occurred.

Final owner verification passed 99 stored content encodings and 38 HTTP checks. All 2,693 old keys,properties and unplanned encodings are preserved; final inventory is 2,724 keys / 5,353 encodings. Module/controllers and protected auth/domain/discovery files remain unchanged. Nine owner public body checks bind actual app-manifest routes to the overview predicate,new layout and preserved XRP node.

Independent public verification matched 10 TLS-verified anonymous bodies, including Explorer,full history,Vaults,version,app-manifest and feature files. Proof SHA256 `ceaff0d93651dfb1a4c2fe4a755e82e1f62683408ce3f46a3cd73f7736aba45d`. Independent retained certified-inventory recomputation passed separately, SHA256 `dec80d7e5580d52ed6e7c7d52146df3980ee83da98362111ae58b3e087a12882`. Both proof files are included unchanged.

## Authority and limits

The originating software approval was separate from private coordination. Automatic review rejected the newer private handoff, then rejected merge because it would not accept cross-chat approval evidence. Both raw rejections remain retained; no alternate sender/executor/route was used. Rob directly approved Explorer coordination here, then directly approved the exact merge/deployment [packet 15608ec2](https://github.com/RumiLabsXYZ/rumi-protocol-v2/blob/15608ec21925c50e121800516f53b8717831424f/docs/operations/explorer-notifications-deployment-scope-20261212.md). The same guarded merge executor ran only after that direct reply. No build/test/CI replay or update to the open PR head was needed.

Software,compiled filtering and public route reachability are verified. No signed-in account or live event interaction was exercised; component inputs were synthetic. No wallet,private customer data,funds,backend/SP deployment,liquidation retry,unpause,paid fallback or access change occurred. Separate SP/XRP work remains preparation only. The existing case is updated; live Lookout publication is not claimed where scoped access is unavailable.

[Finite evidence index](evidence/explorer-notifications-live-20261212/evidence-index.json). Raw receipts,failed approval attempts,frozen output and rollback bodies remain privately retained. No further Explorer build,test,CI or publication is needed.
