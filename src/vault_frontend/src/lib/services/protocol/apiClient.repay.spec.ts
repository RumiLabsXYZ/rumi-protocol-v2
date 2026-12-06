import { beforeEach, afterEach, expect, it, vi } from 'vitest';
const fx = vi.hoisted(() => ({ repay:vi.fn(), close:vi.fn(), stable:vi.fn(), oisy:false, directAgent:{}, directActor:vi.fn(), directApprove:vi.fn(), ownedSigner:vi.fn(), three:vi.fn(), latest:vi.fn(), quote:vi.fn(), reconcile:vi.fn() }));
vi.mock('@dfinity/agent',()=>({HttpAgent:class {fetchRootKey(){return Promise.resolve();}},Actor:{createActor:()=>({get_three_usd_repayment_quote:fx.quote})}}));
vi.mock('../../config',()=>({CANISTER_IDS:{},LOCAL_CANISTER_IDS:{},CONFIG:{host:'https://icp-api.io',icusd_ledgerIDL:{},currentCanisterId:'aaaaa-aa',currentIcusdLedgerId:'ryjl3-tyaaa-aaaaa-aaaba-cai',threePoolCanisterId:'fohh4-yyaaa-aaaap-qtkpa-cai',getStableLedgerId:(token:string)=>token==='CKUSDC'?'xevnm-gaaaa-aaaar-qafnq-cai':'cngnf-vqaaa-aaaar-qag4q-cai'}}));
vi.mock('../../stores/wallet',async()=>{const {writable}=await import('svelte/store');return {walletStore:writable({})};});
vi.mock('./walletOperations',()=>({walletOperations:{checkCollateralAllowanceBound:vi.fn().mockResolvedValue(1_000_000_000_000_000_000n),approveCollateralTransferBound:vi.fn().mockResolvedValue({success:true})},isOisyWallet:()=>fx.oisy,largeApprovalExpiry:()=>[],assertActionBoundContextCurrent:(ctx:any)=>{if(!ctx.assertCurrent())throw new Error('wallet session changed');},StaleActionSessionError:class extends Error {}}));
vi.mock('../pnp',()=>({pnp:{}}));
vi.mock('./queryOperations',()=>({QueryOperations:{}}));
vi.mock('../auth',async()=>{const {writable}=await import('svelte/store');return {currentWalletType:writable(null),walletSessionGeneration:writable(0),WALLET_TYPES:{}};});
vi.mock('../PermissionManager',()=>({permissionManager:{}}));
vi.mock('../../stores/collateralStore',()=>({collateralStore:{}}));
vi.mock('../tokenService',()=>({TokenService:{}}));
vi.mock('./vaultOperationJournal',()=>({}));
vi.mock('./oisyResilience',()=>({callWithOisyFalseNegativeGuard:(fn:()=>unknown)=>fn(),isOisyArrFalseNegative:()=>false,isOisyLandedSentinel:()=>false}));
vi.mock('../repaymentOisySigner',()=>({getRepaymentOisySignerAgent:fx.ownedSigner}));
vi.mock('../oisySigner',()=>({createOisyActor:fx.directActor}));
import { XRP_NATIVE_PRINCIPAL_TEXT } from '../xrpPayoutHelpers';
import { getXrpWithdrawalReceipts } from '../xrpWithdrawalReceipts';
import { ApiClient, updateMinIcusdAmount } from './apiClient';
import { Principal } from '@dfinity/principal';
import { readThreeUsdRepayment, saveThreeUsdRepayment, prepareThreeUsdRepayment } from '../threeUsdRepayment';
import { walletOperations } from './walletOperations';
import { computeSafeCkStableRepayCapacity } from '../../utils/repayLimits';
const ctx={expectedPrincipalText:'aaaaa-aa',assertCurrent:()=>true};
beforeEach(()=>{
 localStorage.clear();
 fx.latest.mockReset().mockResolvedValue([]); fx.three.mockReset(); fx.quote.mockReset(); fx.reconcile.mockReset();
 fx.oisy=false;
 fx.ownedSigner.mockReset().mockReturnValue(fx.directAgent);
 fx.directApprove.mockReset().mockResolvedValue({Ok:1n});
 fx.directActor.mockReset().mockImplementation((id:string)=>id==='aaaaa-aa'?{repay_to_vault:fx.repay,repay_and_close_vault:fx.close,repay_to_vault_with_stable:fx.stable,repay_to_vault_with_three_usd:fx.three,get_my_three_usd_repayment:fx.latest,reconcile_three_usd_repayment:fx.reconcile}:{icrc2_approve:fx.directApprove});
 vi.spyOn(ApiClient,'executeSequentialOperation').mockImplementation((fn:any)=>fn());
 vi.spyOn(ApiClient as any,'getAuthenticatedActor').mockResolvedValue({repay_to_vault:fx.repay,repay_and_close_vault:fx.close,repay_to_vault_with_stable:fx.stable,repay_to_vault_with_three_usd:fx.three,get_my_three_usd_repayment:fx.latest,reconcile_three_usd_repayment:fx.reconcile});
 vi.spyOn(ApiClient as any,'getBoundAuthenticatedActor').mockResolvedValue({repay_to_vault:fx.repay,repay_and_close_vault:fx.close,repay_to_vault_with_stable:fx.stable,repay_to_vault_with_three_usd:fx.three,get_my_three_usd_repayment:fx.latest,reconcile_three_usd_repayment:fx.reconcile});
 vi.spyOn(ApiClient as any,'getRawBorrowedE8s').mockResolvedValue(20000000n);
 fx.repay.mockReset().mockResolvedValue({Ok:1n});
 fx.close.mockReset().mockResolvedValue({Ok:{repay_block_index:1n,collateral_return_block_index:[]}});
 fx.stable.mockReset().mockResolvedValue({Ok:1n});
 vi.mocked(walletOperations.checkCollateralAllowanceBound).mockReset().mockResolvedValue(1_000_000_000_000_000_000n);
 vi.mocked(walletOperations.approveCollateralTransferBound).mockReset().mockResolvedValue({success:true});
 updateMinIcusdAmount(500000000);
});
afterEach(()=>{vi.restoreAllMocks();updateMinIcusdAmount(10000000);});
it('dispatches ordinary 0.1 independent of the borrowing minimum on both rails',async()=>{
 expect((await ApiClient.repayToVault(33,0.1)).success).toBe(true);
 expect(fx.repay).toHaveBeenCalledWith({vault_id:33n,amount:10000000n});
 expect((await ApiClient.repayToVaultWithStable(33,0.1,'CKUSDC')).success).toBe(true);
 expect(fx.stable).toHaveBeenCalledWith({vault_id:33n,amount:10000000n,token_type:{CKUSDC:null}});
});
it('rejects subminimum ordinary payment before dispatch but permits explicit close',async()=>{
 expect((await ApiClient.repayToVault(33,0.05)).success).toBe(false);
 expect((await ApiClient.repayToVaultWithStable(33,0.05,'CKUSDT')).success).toBe(false);
 expect(fx.repay).not.toHaveBeenCalled();expect(fx.stable).not.toHaveBeenCalled();
 expect((await ApiClient.repayAndCloseVault(33,0.05)).success).toBe(true);
 expect(fx.close).toHaveBeenCalledWith({vault_id:33n,amount:5000000n});
});
it('does not dispatch a zero-unit or nonfinite explicit close payment',async()=>{
 for(const amount of [0,-1,NaN,Infinity,0.000000001])expect((await ApiClient.repayAndCloseVault(33,amount)).success).toBe(false);
 expect(fx.close).not.toHaveBeenCalled();
});
it('dispatches exact raw repayment units without a Number round trip',async()=>{
 const result=await ApiClient.repayToVaultBound(ctx,33,12_500_002n);
 expect(result.success).toBe(true);
 expect(fx.repay).toHaveBeenCalledWith({vault_id:33n,amount:12_500_002n});
});
it('dispatches exact six-decimal stable input as debt-denominated e8s',async()=>{
 const result=await ApiClient.repayToVaultWithStableBound(ctx,33,12_500_000n,'CKUSDC');
 expect(result.success).toBe(true);
 expect(fx.stable).toHaveBeenCalledWith({vault_id:33n,amount:12_500_000n,token_type:{CKUSDC:null}});
});
it('covers the approval and backend pull fees at the corrected ckUSDC Max through the OISY path', async()=>{
 fx.oisy=true;
 let balance=400_531_464n; // Synthetic reconstruction, not a live wallet read.
 fx.directApprove.mockImplementationOnce(async()=>{balance-=10_000n;return {Ok:1n};});
 fx.stable.mockImplementationOnce(async({amount}:{amount:bigint})=>{
   const base=amount/100n;
   const debit=base+base/100n+10_000n;
   expect(debit).toBeLessThanOrEqual(balance);
   balance-=debit;
   return {Ok:2n};
 });
 const max=computeSafeCkStableRepayCapacity(balance,0.01);
 expect((await ApiClient.repayToVaultWithStableBound(ctx,51,max,'CKUSDC')).success).toBe(true);
 expect(max).toBe(39_654_600_300n);
 expect(balance).toBe(1n);
 expect(fx.directApprove).toHaveBeenCalledOnce();
 expect(fx.directApprove.mock.calls[0][0].amount).toBeGreaterThan(400_521_463n);
 expect(fx.directApprove.mock.invocationCallOrder[0]).toBeLessThan(fx.stable.mock.invocationCallOrder[0]);
 expect(walletOperations.checkCollateralAllowanceBound).not.toHaveBeenCalled();
 expect(fx.stable).toHaveBeenCalledWith({vault_id:51n,amount:max,token_type:{CKUSDC:null}});
});
it('keeps a sufficient non-OISY allowance without another approval at the conservative Max', async()=>{
 const max=computeSafeCkStableRepayCapacity(400_531_464n,0.01);
 expect((await ApiClient.repayToVaultWithStableBound(ctx,51,max,'CKUSDC')).success).toBe(true);
 expect(walletOperations.checkCollateralAllowanceBound).toHaveBeenCalledOnce();
 expect(walletOperations.approveCollateralTransferBound).not.toHaveBeenCalled();
 expect(fx.directApprove).not.toHaveBeenCalled();
 expect(fx.stable).toHaveBeenCalledWith({vault_id:51n,amount:max,token_type:{CKUSDC:null}});
});
it('rejects stable precision the backend would otherwise truncate',async()=>{
 const result=await ApiClient.repayToVaultWithStableBound(ctx,33,12_500_002n,'CKUSDC');
 expect(result.success).toBe(false);
 expect(result.error).toContain('6 decimal places');
 expect(fx.stable).not.toHaveBeenCalled();
});
it('marks a lost bound repayment reply ambiguous instead of inviting a blind replay',async()=>{
 fx.repay.mockRejectedValueOnce(new Error('transport lost'));
 const result=await ApiClient.repayToVaultBound(ctx,33,12_500_002n);
 expect(result.success).toBe(false);
 expect(result.ambiguous).toBe(true);
 expect(result.error).toContain('Check the vault and ledger before retrying');
});
it('does not dispatch after the wallet session changes while allowance is loading',async()=>{
 let live=true;let release!:(value:bigint)=>void;
 vi.mocked(walletOperations.checkCollateralAllowanceBound).mockReturnValueOnce(new Promise(resolve=>{release=resolve;}));
 const action=ApiClient.repayToVaultBound({expectedPrincipalText:'aaaaa-aa',assertCurrent:()=>live},33,12_500_002n);
 await vi.waitFor(()=>expect(walletOperations.checkCollateralAllowanceBound).toHaveBeenCalledOnce());
 live=false;release(0n);
 const result=await action;
 expect(result.success).toBe(false);
 expect(fx.repay).not.toHaveBeenCalled();
 expect(walletOperations.approveCollateralTransferBound).not.toHaveBeenCalled();
});
it('reports a possibly changed allowance but does not repay after a post-approval session change',async()=>{
 let live=true;let release!:(value:{success:boolean})=>void;
 vi.mocked(walletOperations.checkCollateralAllowanceBound).mockResolvedValueOnce(0n);
 vi.mocked(walletOperations.approveCollateralTransferBound).mockReturnValueOnce(new Promise(resolve=>{release=resolve;}));
 const action=ApiClient.repayToVaultBound({expectedPrincipalText:'aaaaa-aa',assertCurrent:()=>live},33,12_500_002n);
 await vi.waitFor(()=>expect(walletOperations.approveCollateralTransferBound).toHaveBeenCalledOnce());
 live=false;release({success:true});
 const result=await action;
 expect(result.success).toBe(false);
 expect(result.approvalMayHaveMutated).toBe(true);
 expect(fx.repay).not.toHaveBeenCalled();
});
it('keeps the Oisy click path free of an allowance query before approval and exact dispatch',async()=>{
 fx.oisy=true;
 const result=await ApiClient.repayToVaultBound(ctx,33,12_500_002n);
 expect(result.success).toBe(true);
 expect(walletOperations.checkCollateralAllowanceBound).not.toHaveBeenCalled();
 expect(walletOperations.approveCollateralTransferBound).not.toHaveBeenCalled();
 expect(fx.directApprove).toHaveBeenCalledWith(expect.objectContaining({amount:100_000_000_000_000_000n,spender:expect.objectContaining({owner:expect.anything()})}));
 expect(fx.repay).toHaveBeenCalledWith({vault_id:33n,amount:12_500_002n});
});

it('uses one click-owned signer for vault197 approval and149.99icUSD repayment, never the legacy PNP actor',async()=>{
 fx.oisy=true;
 vi.mocked((ApiClient as any).getBoundAuthenticatedActor).mockRejectedValue(new Error('legacy PNP actor must not be used'));
 const result=await ApiClient.repayToVaultBound(ctx,197,14_999_000_000n);
 expect(result.success).toBe(true);
 expect((ApiClient as any).getBoundAuthenticatedActor).not.toHaveBeenCalled();
 expect(walletOperations.approveCollateralTransferBound).not.toHaveBeenCalled();
 expect(fx.directActor).toHaveBeenCalledWith('aaaaa-aa',expect.anything(),fx.directAgent);
 expect(fx.directActor).toHaveBeenCalledWith('ryjl3-tyaaa-aaaaa-aaaba-cai',expect.anything(),fx.directAgent);
 expect(fx.directApprove).toHaveBeenCalledOnce();
 expect(fx.repay).toHaveBeenCalledWith({vault_id:197n,amount:14_999_000_000n});
 expect(fx.directApprove.mock.invocationCallOrder[0]).toBeLessThan(fx.repay.mock.invocationCallOrder[0]);
});

it('uses the same owned signer for explicit close and each six-decimal stable ledger',async()=>{
 fx.oisy=true;
 expect((await ApiClient.repayAndCloseVaultBound(ctx,197,14_999_000_000n)).success).toBe(true);
 expect(fx.close).toHaveBeenCalledWith({vault_id:197n,amount:14_999_000_000n});
 for(const token of ['CKUSDC','CKUSDT'] as const){
   expect((await ApiClient.repayToVaultWithStableBound(ctx,197,14_999_000_000n,token)).success).toBe(true);
   expect(fx.directActor).toHaveBeenCalledWith(token==='CKUSDC'?'xevnm-gaaaa-aaaar-qafnq-cai':'cngnf-vqaaa-aaaar-qag4q-cai',expect.anything(),fx.directAgent);
   expect(fx.stable).toHaveBeenCalledWith({vault_id:197n,amount:14_999_000_000n,token_type:{[token]:null}});
 }
 expect(fx.directApprove).toHaveBeenCalledTimes(3);
 expect((ApiClient as any).getBoundAuthenticatedActor).not.toHaveBeenCalled();
});
it('stops after an OISY approval when the captured wallet or view becomes stale',async()=>{
 fx.oisy=true;let live=true;let release!:(value:any)=>void;
 fx.directApprove.mockImplementationOnce(()=>new Promise(r=>release=r));
 const action=ApiClient.repayToVaultBound({...ctx,assertCurrent:()=>live},197,14_999_000_000n);
 await vi.waitFor(()=>expect(fx.directApprove).toHaveBeenCalledOnce());live=false;release({Ok:1n});
 const result=await action;
 expect(result.success).toBe(false);expect(result.approvalMayHaveMutated).toBe(true);
 expect(fx.repay).not.toHaveBeenCalled();
});
it('does not repay after a typed approval refusal or an unknown approval reply',async()=>{
 fx.oisy=true;
 fx.directApprove.mockResolvedValueOnce({Err:{InsufficientFunds:{balance:0n}}});
 const refused=await ApiClient.repayToVaultBound(ctx,197,14_999_000_000n);
 expect(refused.success).toBe(false);expect(refused.error).toContain('InsufficientFunds');
 fx.directApprove.mockRejectedValueOnce(new Error('approval response lost'));
 const lost=await ApiClient.repayToVaultBound(ctx,197,14_999_000_000n);
 expect(lost.success).toBe(false);expect(lost.approvalMayHaveMutated).toBe(true);
 expect(fx.repay).not.toHaveBeenCalled();
});
it('retains the unknown-outcome guard after the OISY repayment dispatch',async()=>{
 fx.oisy=true;fx.repay.mockRejectedValueOnce(new Error('OISY repayment response lost'));
 const result=await ApiClient.repayToVaultBound(ctx,197,14_999_000_000n);
 expect(result.ambiguous).toBe(true);expect(result.approvalMayHaveMutated).toBe(true);
 expect(result.error).toContain('Check the vault and ledger before retrying');
 expect(fx.repay).toHaveBeenCalledOnce();expect(fx.directApprove).toHaveBeenCalledOnce();
});

it('records only the XRP collateral claim from a compound repayment and withdrawal', async () => {
  localStorage.clear();
  const claim = 18_446_744_073_709_551_615n;
  fx.close.mockResolvedValue({Ok: {repay_block_index: 123n, collateral_return_block_index: [claim]}});
  const result = await ApiClient.repayAndCloseVaultBound(ctx, 208, 12_500_000n, XRP_NATIVE_PRINCIPAL_TEXT);
  expect(result).toMatchObject({success: true, blockIndex: 123, xrpClaimId: claim.toString()});
  expect(getXrpWithdrawalReceipts(ctx.expectedPrincipalText).map(r => r.claimId)).toEqual([claim.toString()]);
  fx.close.mockResolvedValue({Ok: {repay_block_index: 124n, collateral_return_block_index: []}});
  expect((await ApiClient.repayAndCloseVaultBound(ctx, 208, 12_500_000n, XRP_NATIVE_PRINCIPAL_TEXT)).xrpClaimId).toBeUndefined();
  expect(getXrpWithdrawalReceipts(ctx.expectedPrincipalText)).toHaveLength(1);
});

const threeLedger = Principal.fromText('fohh4-yyaaa-aaaap-qtkpa-cai');
function threeQuote(maximum=12_500_002n) {
 return {vault_id:33n,owner:Principal.fromText('aaaaa-aa'),ledger:threeLedger,max_three_usd_e8s:maximum,
   three_usd_amount_e8s:maximum,debt_reduction_e8s:maximum*2n,debt_e8s:100_000_000_000n,
   virtual_price_e18:2_000_000_000_000_000_000n,ledger_fee_e8s:0n,expires_at_ns:BigInt(Date.now()+60000)*1_000_000n};
}
function threeReceipt(args:any,phase:any={Completed:null}) {
 return {operation_id:args.operation_id,vault_id:args.vault_id,ledger:threeLedger,three_usd_amount_e8s:args.max_three_usd_e8s,
   debt_reduction_e8s:args.max_three_usd_e8s*2n,phase,block_index:[9n],error:[]};
}
it('gets a replicated 3USD quote through the anonymous actor without wallet signing',async()=>{
 const quote=threeQuote();fx.quote.mockResolvedValue({Ok:quote});
 expect(await ApiClient.getThreeUsdRepaymentQuote(33,12_500_002n)).toEqual(quote);
 expect(fx.quote).toHaveBeenCalledWith(33n,12_500_002n);
 expect(fx.ownedSigner).not.toHaveBeenCalled();expect(fx.directApprove).not.toHaveBeenCalled();
});
it('pays exact LP units through the owned OISY agent and reports only Completed as success',async()=>{
 fx.oisy=true;fx.three.mockImplementation(async args=>({Ok:threeReceipt(args)}));
 const result=await ApiClient.repayToVaultWithThreeUsdBound(ctx,threeQuote());
 expect(result.success).toBe(true);expect(result.receipt?.debt_reduction_e8s).toBe(25_000_004n);
 expect(fx.directApprove).toHaveBeenCalledWith(expect.objectContaining({amount:12_500_002n}));
 expect(fx.directActor).toHaveBeenCalledWith(threeLedger.toText(),expect.anything(),fx.directAgent);
 expect(fx.three).toHaveBeenCalledWith(expect.objectContaining({vault_id:33n,ledger:threeLedger,max_three_usd_e8s:12_500_002n,min_debt_reduction_e8s:24_750_004n}));
 expect(fx.repay).not.toHaveBeenCalled();expect(fx.close).not.toHaveBeenCalled();expect(readThreeUsdRepayment('aaaaa-aa')).toBeNull();
});
it('retains lost-reply arguments across reload and reuses their exact ID rather than allocating a new payment',async()=>{
 fx.three.mockRejectedValueOnce(new Error('response lost'));
 const first=await ApiClient.repayToVaultWithThreeUsdBound(ctx,threeQuote());
 expect(first.success).toBe(false);expect(first.ambiguous).toBe(true);
 const saved=readThreeUsdRepayment('aaaaa-aa')!;expect(saved.stage).toBe('submitted');
 const args=fx.three.mock.calls[0][0];
 expect((await ApiClient.repayToVaultWithThreeUsdBound(ctx,threeQuote())).success).toBe(false);
 expect(fx.three).toHaveBeenCalledTimes(1);
 fx.latest.mockResolvedValue([threeReceipt(args,{Submitted:null})]);
 fx.three.mockImplementation(async input=>({Ok:threeReceipt(input)}));
 expect((await ApiClient.repayToVaultWithThreeUsdBound(ctx,null,saved)).success).toBe(true);
 expect(fx.three.mock.calls[1][0]).toEqual(args);
});
it('checks a completed retained receipt before retry and never pays twice',async()=>{
 const saved=prepareThreeUsdRepayment(threeQuote());saveThreeUsdRepayment({...saved,stage:'submitted'});
 const args={operation_id:BigInt(saved.operationId),vault_id:33n,max_three_usd_e8s:BigInt(saved.maxThreeUsdE8s)};
 fx.latest.mockResolvedValue([threeReceipt(args)]);
 expect((await ApiClient.repayToVaultWithThreeUsdBound(ctx,null,readThreeUsdRepayment('aaaaa-aa')!)).success).toBe(true);
 expect(fx.three).not.toHaveBeenCalled();expect(walletOperations.approveCollateralTransferBound).not.toHaveBeenCalled();
});
it.each(['Submitted','NeedsReconciliation'])('does not report %s as settlement or clear its saved lock',async phase=>{
 fx.three.mockImplementation(async args=>({Ok:threeReceipt(args,{[phase]:null})}));
 const result=await ApiClient.repayToVaultWithThreeUsdBound(ctx,threeQuote());
 expect(result.success).toBe(false);expect(result.ambiguous).toBe(true);expect(readThreeUsdRepayment('aaaaa-aa')?.stage).toBe('submitted');
});
it('does not approve a foreign-owner, nonzero-fee or expired 3USD quote',async()=>{
 for(const q of [{...threeQuote(),owner:Principal.fromText('2vxsx-fae')},{...threeQuote(),ledger_fee_e8s:1n},{...threeQuote(),expires_at_ns:1n}]) {
   expect((await ApiClient.repayToVaultWithThreeUsdBound(ctx,q)).success).toBe(false);
 }
 expect(fx.three).not.toHaveBeenCalled();expect(walletOperations.approveCollateralTransferBound).not.toHaveBeenCalled();
});
it('keeps allowance uncertainty separate and stops 3USD dispatch after a wallet switch during approval',async()=>{
 fx.oisy=true;let live=true;let release!:(value:any)=>void;
 fx.directApprove.mockImplementationOnce(()=>new Promise(r=>release=r));
 const action=ApiClient.repayToVaultWithThreeUsdBound({...ctx,assertCurrent:()=>live},threeQuote());
 await vi.waitFor(()=>expect(fx.directApprove).toHaveBeenCalledOnce());live=false;release({Ok:1n});
 const result=await action;expect(result.success).toBe(false);expect(result.approvalMayHaveMutated).toBe(true);expect(fx.three).not.toHaveBeenCalled();
 expect(readThreeUsdRepayment('aaaaa-aa')?.stage).toBe('prepared');
});
it('fails closed when persistent storage cannot retain a new repayment',async()=>{
 vi.spyOn(Storage.prototype,'setItem').mockImplementation(()=>{throw new Error('storage unavailable');});
 expect((await ApiClient.repayToVaultWithThreeUsdBound(ctx,threeQuote())).success).toBe(false);
 expect(fx.three).not.toHaveBeenCalled();expect(walletOperations.approveCollateralTransferBound).not.toHaveBeenCalled();
});
it('does not expose a mismatched completed receipt as successful settlement',async()=>{
 fx.three.mockImplementation(async args=>({Ok:{...threeReceipt(args),vault_id:99n}}));
 const result=await ApiClient.repayToVaultWithThreeUsdBound(ctx,threeQuote());
 expect(result.success).toBe(false);expect(result.receipt).toBeUndefined();expect(readThreeUsdRepayment('aaaaa-aa')).not.toBeNull();
});

it('does not dispatch a request cancelled in another view during approval',async()=>{
 fx.oisy=true;let release!:(value:any)=>void;
 fx.directApprove.mockImplementationOnce(()=>new Promise(r=>release=r));
 const payment=ApiClient.repayToVaultWithThreeUsdBound(ctx,threeQuote());
 await vi.waitFor(()=>expect(fx.directApprove).toHaveBeenCalledOnce());localStorage.clear();release({Ok:1n});
 expect((await payment).success).toBe(false);expect(fx.three).not.toHaveBeenCalled();
});
it('will not start a new ID while the backend retains another unresolved repayment',async()=>{
 fx.latest.mockResolvedValue([threeReceipt({operation_id:9n,vault_id:33n,max_three_usd_e8s:1n},{NeedsReconciliation:null})]);
 const result=await ApiClient.repayToVaultWithThreeUsdBound(ctx,threeQuote());
 expect(result.success).toBe(false);expect(result.receipt?.phase).toEqual({NeedsReconciliation:null});
 expect(fx.three).not.toHaveBeenCalled();expect(walletOperations.approveCollateralTransferBound).not.toHaveBeenCalled();
});

it('reconciles only the chosen operation and proof through its bound signer, without another debit',async()=>{
 fx.oisy=true;const saved=prepareThreeUsdRepayment(threeQuote());saveThreeUsdRepayment({...saved,stage:'submitted'});
 const operation=BigInt(saved.operationId);
 fx.reconcile.mockResolvedValue({Ok:threeReceipt({operation_id:operation,vault_id:33n,max_three_usd_e8s:12_500_002n})});
 const receipt=await ApiClient.reconcileThreeUsdRepaymentBound(ctx,operation,90n);
 expect(receipt.phase).toEqual({Completed:null});expect(fx.reconcile).toHaveBeenCalledWith(operation,90n);
 expect(fx.three).not.toHaveBeenCalled();expect(fx.directApprove).not.toHaveBeenCalled();expect(readThreeUsdRepayment('aaaaa-aa')).toBeNull();
});

it('recovers an older retained ledger using its stored token rather than current pool configuration',async()=>{
 const oldLedger=Principal.fromText('xevnm-gaaaa-aaaar-qafnq-cai');
 const saved={...prepareThreeUsdRepayment(threeQuote()),ledger:oldLedger.toText(),stage:'submitted' as const};saveThreeUsdRepayment(saved);
 fx.latest.mockResolvedValue([{...threeReceipt({operation_id:BigInt(saved.operationId),vault_id:33n,max_three_usd_e8s:12_500_002n},{Submitted:null}),ledger:oldLedger}]);
 fx.three.mockImplementation(async args=>({Ok:{...threeReceipt(args),ledger:oldLedger}}));
 const result=await ApiClient.repayToVaultWithThreeUsdBound(ctx,null,readThreeUsdRepayment('aaaaa-aa')!);
 expect(result.success).toBe(true);expect(fx.three).toHaveBeenCalledWith(expect.objectContaining({ledger:oldLedger}));
});
