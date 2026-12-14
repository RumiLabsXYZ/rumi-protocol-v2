import { mount, unmount, tick } from 'svelte';
import { writable } from 'svelte/store';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { Principal } from '@dfinity/principal';
vi.mock('$lib/services/auth',async()=>{const {writable}=await import('svelte/store');return {currentWalletType:writable('plug'),walletSessionGeneration:writable(0),WALLET_TYPES:{OISY:'oisy'}};});
vi.mock('$lib/services/oisySigner',()=>({openOisySignerChannel:fx.openChannel}));
vi.mock('$lib/services/repaymentOisySigner',()=>({beginRepaymentOisyAction:fx.beginOwned}));
const fx = vi.hoisted(() => ({ status: vi.fn(), repay: vi.fn(), close: vi.fn(), stable: vi.fn(), add: vi.fn(), openChannel: vi.fn(), beginOwned:vi.fn(), closeOwned:vi.fn(), toastError:vi.fn(), toastInfo:vi.fn(), refreshVaults:vi.fn(), withdraw:vi.fn(), withdrawAndClose:vi.fn(), borrow:vi.fn(), threeQuote:vi.fn(), threePay:vi.fn(), threeLatest:vi.fn(), threeReconcile:vi.fn() }));
vi.mock('../../stores/wallet', async () => {
  const { writable } = await import('svelte/store');
  return { walletStore: Object.assign(writable({principal:null,tokenBalances:{}}), {refreshBalance:vi.fn()}) };
});
vi.mock('../../stores/collateralStore', () => ({ collateralStore: {getCollateralInfo:()=>({symbol:'ICP',decimals:8,price:10,minVaultDebt:10000000,interestRateApr:0,ledgerFee:10000})} }));
vi.mock('../../stores/vaultStore', () => ({vaultStore:{refreshVault:vi.fn(),refreshVaults:fx.refreshVaults}}));
vi.mock('../../stores/toast', () => ({toastStore:{success:vi.fn(),error:fx.toastError,info:fx.toastInfo}}));
vi.mock('../../stores/appDataStore', async () => {
  const {writable}=await import('svelte/store');
  return {appDataStore:{fetchProtocolStatus:async()=>{},fetchCollateralTotals:async()=>{}},protocolStatus:writable({}),collateralTotals:writable({})};
});
vi.mock('../../stores/seasonStore', async () => {
  const {writable}=await import('svelte/store');
  return {seasonStore:{ensureLoaded:()=>{}},earningActive:writable(false)};
});
vi.mock('../../services/protocol', () => ({protocolService:{getProtocolStatus:fx.status,addMarginToVaultBound:fx.add,repayToVaultBound:fx.repay,repayAndCloseVaultBound:fx.close,repayToVaultWithStableBound:fx.stable,withdrawPartialCollateralBound:fx.withdraw,withdrawCollateralAndCloseVaultBound:fx.withdrawAndClose,borrowFromVaultBound:fx.borrow,getThreeUsdRepaymentQuote:fx.threeQuote,repayToVaultWithThreeUsdBound:fx.threePay,getMyThreeUsdRepaymentBound:fx.threeLatest,reconcileThreeUsdRepaymentBound:fx.threeReconcile}}));
vi.mock('../../services/ProtocolManager', () => ({protocolManager:{repayToVault:fx.repay,repayAndCloseVault:fx.close}}));
vi.mock('../../services/protocol/apiClient', () => ({
  ApiClient:{getVaultInterestRate:async()=>0},
  parseIcusdAmountToE8s:(value:string)=>{
    if(!/^(?:\d+(?:\.\d{0,8})?|\.\d{1,8})$/.test(value))throw new Error('Enter an icUSD amount with up to 8 decimal places');
    const [whole='0',fraction='']=value.split('.');
    return BigInt(whole||'0')*100_000_000n+BigInt((fraction+'00000000').slice(0,8));
  }
}));
vi.mock('../../services/tokenService', () => ({TokenService:{getTokenBalance:async()=>0n}}));
vi.mock('../../config', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../config')>();
  return { ...actual, CANISTER_IDS: { ...actual.CANISTER_IDS, ICP_LEDGER: 'ryjl3-tyaaa-aaaaa-aaaba-cai' } };
});
vi.mock('$lib/protocol', () => ({MINIMUM_CR:1.5,LIQUIDATION_CR:1.33,E8S:100000000,getMinimumCR:()=>1.5,getLiquidationCR:()=>1.33}));
vi.mock('../points/MultiplierBadge.svelte',async()=>({default:(await import('../../../tests/vault-recovery-fixtures/Quiet.svelte')).default}));
vi.mock('./XrpExistingDeposit.svelte',async()=>({default:(await import('../../../tests/vault-recovery-fixtures/Quiet.svelte')).default}));
import Harness from '../../../tests/vault-recovery-fixtures/RepayCard.svelte';
import {walletStore} from '../../stores/wallet';
import {currentWalletType,walletSessionGeneration} from '$lib/services/auth';
import { CONFIG } from '../../config';
import { prepareThreeUsdRepayment, saveThreeUsdRepayment } from '../../services/threeUsdRepayment';
let component:ReturnType<typeof mount>|null=null,target:HTMLDivElement;
const base={vaultId:33,owner:'rrkah-fqaaa-aaaaa-aaaaq-cai',borrowedIcusd:303.9384,icpMargin:200,collateralAmount:200,collateralType:'ryjl3-tyaaa-aaaaa-aaaba-cai'};
type TestVault = typeof base & { collateralSymbol?: string; collateralDecimals?: number };
let vaultInput=writable<TestVault>({...base});
const input=()=>target.querySelector<HTMLInputElement>('.action-input-repay')!;
const max=()=>[...target.querySelectorAll<HTMLButtonElement>('button')].find(b=>b.textContent?.trim().startsWith('Max:'))!;
const submit=()=>target.querySelector<HTMLButtonElement>('.btn-submit-debt')!;
async function show(balance=30393000000n){
  (walletStore as any).set({isConnected:true,loading:false,principal:Principal.fromText('rrkah-fqaaa-aaaaa-aaaaq-cai'),tokenBalances:{ICUSD:{raw:balance,formatted:String(Number(balance)/1e8)},CKUSDC:{raw:2000000n,formatted:'2.0'},THREEUSD:{raw:10_000_000_000n,formatted:'100'}}});
  component=mount(Harness,{target,props:{vaultInput}});await tick();await tick();
  [...target.querySelectorAll<HTMLButtonElement>('.pill-debt')].find(b=>b.textContent?.trim()==='Repay')!.click();await tick();
}
beforeEach(()=>{fx.status.mockReset().mockResolvedValue({minIcusdAmount:500000000,ckstableRepayFee:0.01});localStorage.clear(); fx.threePay.mockReset();fx.threeLatest.mockReset().mockResolvedValue(null);fx.threeReconcile.mockReset();fx.threeQuote.mockReset().mockImplementation(async (id:number,max:bigint)=>makeThreeQuote(id,max));fx.withdraw.mockReset().mockReturnValue(new Promise(() => {}));fx.withdrawAndClose.mockReset().mockReturnValue(new Promise(() => {}));fx.borrow.mockReset().mockReturnValue(new Promise(() => {}));target=document.createElement('div');document.body.append(target);vaultInput=writable<TestVault>({...base});fx.repay.mockReset();fx.close.mockReset();fx.stable.mockReset().mockResolvedValue({success:true});fx.add.mockReset().mockResolvedValue({success:true});fx.openChannel.mockReset().mockResolvedValue(undefined);fx.closeOwned.mockReset().mockResolvedValue(undefined);fx.beginOwned.mockReset().mockImplementation((owner:Principal,assertCurrent:()=>void)=>({ready:fx.openChannel(owner).then(assertCurrent),close:fx.closeOwned}));fx.toastError.mockReset();fx.toastInfo.mockReset();fx.refreshVaults.mockReset().mockResolvedValue(undefined);currentWalletType.set('plug');walletSessionGeneration.set(0);});
afterEach(async()=>{if(component)await unmount(component);component=null;target.remove();});
it.each(['Withdraw & close', 'Keep vault open'])('keeps %s available after the debt changes', async (choice) => {
 vaultInput.set({...base, borrowedIcusd:60.01298575});
 const method = choice === 'Withdraw & close' ? fx.close : fx.repay;
 method.mockReturnValue(new Promise(() => {}));
 await show();
 expect(max().textContent?.trim()).toBe('Max: 60.01299');
 max().click();await tick();
 const option = () => [...target.querySelectorAll<HTMLButtonElement>('[role="radio"]')]
   .find(button => button.textContent?.trim() === choice)!;
 option().click();await tick();
 for (const debt of [60.01298587, 60.01298431, 60.013001]) {
   vaultInput.set({...base, borrowedIcusd:debt});await tick();
   expect(option().getAttribute('aria-checked')).toBe('true');
   expect(input().value).toBe('60.01299');
   expect(submit().disabled).toBe(false);
 }
 submit().click();await tick();
 const context = expect.objectContaining({assertCurrent:expect.any(Function)});
 if (choice === 'Withdraw & close') expect(method).toHaveBeenCalledWith(context, 33, 6_001_299_000n, base.collateralType);
 else expect(method).toHaveBeenCalledWith(context, 33, 6_001_299_000n);
 expect(choice === 'Withdraw & close' ? fx.repay : fx.close).not.toHaveBeenCalled();
});

it('keeps partial repayment when the balance cannot cover debt and approval',async()=>{
 await show(30393939999n); // one e8 below debt + approval fee
 max().click();await tick();
 expect(input().valueAsNumber).toBeLessThan(base.borrowedIcusd);
 expect(submit().textContent?.trim()).toBe('Repay with icUSD');
 expect(target.querySelector('[role="radiogroup"]')).toBeNull();
});
it('never raises an untouched Max selection when the safe cap grows',async()=>{
 await show();max().click();await tick();const selected=input().value;
 vaultInput.set({...base,borrowedIcusd:304});await tick();
 expect(input().value).toBe(selected);expect(submit().disabled).toBe(false);
});
it('freezes the entered amount and Max while a repayment request is pending',async()=>{
 fx.repay.mockReturnValue(new Promise(()=>{}));
 await show();max().click();await tick();const selected=input().value;
 submit().click();await tick();
 expect(fx.repay).toHaveBeenCalledOnce();
 vaultInput.set({...base,borrowedIcusd:300});await tick();
 expect(input().value).toBe(selected);expect(input().disabled).toBe(true);expect(max().disabled).toBe(true);
 max().click();expect(fx.repay).toHaveBeenCalledOnce();expect(fx.close).not.toHaveBeenCalled();
});
it('offers full repay and close when the wallet covers the exact debt and approval fee', async () => {
 vaultInput.set({...base, borrowedIcusd:10.00003});
 await show(1_000_103_000n);max().click();await tick();
 expect(input().value).toBe('10.00003');
 expect(submit().textContent?.trim()).toBe('Repay & Close');
});
it('refreshes and gives recovery guidance when repay succeeds but compound close returns an error',async()=>{
 fx.close.mockResolvedValue({success:false,error:'Collateral transfer failed'});
 fx.refreshVaults.mockImplementation(async () => vaultInput.set({...base, borrowedIcusd:0}));
 await show(30393940000n);max().click();await tick();
 expect(submit().textContent?.trim()).toBe('Repay & Close');
 submit().click();
 await vi.waitFor(()=>expect(fx.refreshVaults).toHaveBeenCalledOnce());
 expect(fx.toastInfo).toHaveBeenCalledWith(expect.stringContaining('If its debt is now zero, use Withdraw & Close'),12000);
 expect(fx.toastError).not.toHaveBeenCalled();
 expect(max()).toBeUndefined();
 expect(submit().disabled).toBe(true);
});
it('does not show the previous account recovery hint after the wallet session changes during refresh',async()=>{
 let release!:()=>void;
 fx.close.mockResolvedValue({success:false,error:'Collateral transfer failed'});
 fx.refreshVaults.mockImplementation(()=>new Promise<void>(resolve=>{release=resolve;}));
 await show(30393940000n);max().click();await tick();submit().click();
 await vi.waitFor(()=>expect(fx.refreshVaults).toHaveBeenCalledOnce());
 walletSessionGeneration.set(1);release();
 await vi.waitFor(()=>expect(fx.toastInfo).toHaveBeenCalledWith(expect.stringContaining('Reconnect the submitting wallet'),12000));
 expect(fx.toastInfo).not.toHaveBeenCalledWith(expect.stringContaining('If its debt is now zero'),12000);
});

it('keeps manual repayment disabled when the safe maximum falls to zero',async()=>{
 await show();input().value='1';input().dispatchEvent(new Event('input',{bubbles:true}));await tick();
 (walletStore as any).update((w:any)=>({...w,tokenBalances:{ICUSD:{raw:0n,formatted:'0'}}}));await tick();
 expect(input().value).toBe('1');expect(submit().disabled).toBe(true);
 expect(fx.repay).not.toHaveBeenCalled();
});

it('uses a wallet-limited near-full payment without closing or showing dust copy',async()=>{
 vaultInput.set({...base,borrowedIcusd:2});
 fx.repay.mockReturnValue(new Promise(()=>{}));
 await show(199600000n);max().click();await tick();
 expect(input().valueAsNumber).toBe(1.995);
 expect(submit().textContent?.trim()).toBe('Repay with icUSD');
 expect(target.textContent).not.toContain('Estimated forgiveness:');
 expect(target.textContent).not.toContain('Max reserves');
 submit().click();await tick();
 expect(fx.repay).toHaveBeenCalledWith(expect.objectContaining({expectedPrincipalText:expect.any(String),assertCurrent:expect.any(Function)}),33,199_500_000n);
 expect(fx.close).not.toHaveBeenCalled();
});
it('floors a ckUSDC Max to six decimals and dispatches the exact debt e8s',async()=>{
 await show();
 target.querySelector<HTMLButtonElement>('.token-selector')!.click();await tick();
 [...target.querySelectorAll<HTMLButtonElement>('.token-option')].find(b=>b.textContent?.includes('ckUSDC'))!.click();await tick();
 max().click();await tick();
 expect(input().value).toMatch(/^\d+\.\d{1,6}$/);
 expect(input().step).toBe('0.000001');
 const [whole,fraction='']=input().value.split('.');
 const raw=(BigInt(whole)*1_000_000n+BigInt((fraction+'000000').slice(0,6)))*100n;
 submit().click();await tick();
 expect(fx.stable).toHaveBeenCalledWith(expect.objectContaining({assertCurrent:expect.any(Function)}),33,raw,'CKUSDC');
});
it('opens the Oisy signer channel before starting a bound repayment',async()=>{
 currentWalletType.set('oisy');fx.repay.mockResolvedValue({success:true});
 await show();input().value='0.12500002';input().dispatchEvent(new Event('input',{bubbles:true}));await tick();
 expect(submit().disabled).toBe(false);
 submit().click();
 await tick();
 expect(fx.toastError).not.toHaveBeenCalled();
 await vi.waitFor(()=>expect(fx.openChannel).toHaveBeenCalledOnce());
 expect(fx.repay).toHaveBeenCalledWith(expect.objectContaining({assertCurrent:expect.any(Function)}),33,12_500_002n);
 expect(fx.openChannel.mock.invocationCallOrder[0]).toBeLessThan(fx.repay.mock.invocationCallOrder[0]);
 await vi.waitFor(()=>expect(fx.closeOwned).toHaveBeenCalledOnce(),{timeout:2000});
});

async function deposit(){
 [...target.querySelectorAll<HTMLButtonElement>('.pill-collateral')].find(b=>b.textContent?.trim()==='Deposit')!.click();await tick();
 const field=target.querySelector<HTMLInputElement>('.action-input')!;field.value='13.01909';field.dispatchEvent(new Event('input',{bubbles:true}));await tick();
 return target.querySelector<HTMLButtonElement>('.btn-submit-collateral')!;
}
it('opens the Oisy channel in the top-up click before starting the requested deposit',async()=>{
 currentWalletType.set('oisy');await show();const button=await deposit();expect(button.disabled).toBe(false);
 button.click();await tick();await tick();
 expect(fx.openChannel).toHaveBeenCalledOnce();expect(fx.add).toHaveBeenCalledWith(expect.objectContaining({expectedPrincipalText:expect.any(String),assertCurrent:expect.any(Function)}),33,1_301_909_000n,base.collateralType);
 expect(fx.openChannel.mock.invocationCallOrder[0]).toBeLessThan(fx.add.mock.invocationCallOrder[0]);
 expect(target.textContent).not.toContain('Depositing collateral is temporarily paused');
});
it('does not deposit after the same wallet reconnects while its signer opens',async()=>{
 currentWalletType.set('oisy');let release!:()=>void;fx.openChannel.mockImplementation(()=>new Promise<void>(r=>release=r));
 await show();(await deposit()).click();walletSessionGeneration.set(1);await tick();release();await tick();await tick();
 expect(fx.add).not.toHaveBeenCalled();
});

it('retains the repayment-owned channel while the exact repayment is pending, then closes once',async()=>{
 currentWalletType.set('oisy');let release!:(result:any)=>void;fx.repay.mockImplementation(()=>new Promise(r=>release=r));
 vaultInput.set({...base,vaultId:197,borrowedIcusd:1102.99248062});
 await show();input().value='149.99';input().dispatchEvent(new Event('input',{bubbles:true}));await tick();submit().click();
 await vi.waitFor(()=>expect(fx.repay).toHaveBeenCalledWith(expect.objectContaining({assertCurrent:expect.any(Function)}),197,14_999_000_000n));
 expect(fx.closeOwned).not.toHaveBeenCalled();expect(fx.close).not.toHaveBeenCalled();
 release({success:false,error:'typed refusal'});await vi.waitFor(()=>expect(fx.closeOwned).toHaveBeenCalledOnce());
});
it('closes its channel without submitting after the same owner reconnects during opening',async()=>{
 currentWalletType.set('oisy');let release!:()=>void;fx.openChannel.mockImplementation(()=>new Promise<void>(r=>release=r));
 await show();input().value='149.99';input().dispatchEvent(new Event('input',{bubbles:true}));await tick();submit().click();
 walletSessionGeneration.set(1);release();await vi.waitFor(()=>expect(fx.closeOwned).toHaveBeenCalledOnce());
 expect(fx.repay).not.toHaveBeenCalled();expect(fx.close).not.toHaveBeenCalled();
});
it('closes a failed popup action and shows its error before any repayment call',async()=>{
 currentWalletType.set('oisy');fx.openChannel.mockRejectedValueOnce(new Error('Channel handshake failed'));
 await show();input().value='149.99';input().dispatchEvent(new Event('input',{bubbles:true}));await tick();submit().click();
 await vi.waitFor(()=>expect(fx.closeOwned).toHaveBeenCalledOnce());
 expect(fx.toastError).toHaveBeenCalledWith('Channel handshake failed',8000);expect(fx.repay).not.toHaveBeenCalled();
});

it('closes the owned popup when its card is destroyed during opening and never submits',async()=>{
 currentWalletType.set('oisy');let release!:()=>void;
 fx.openChannel.mockImplementation(()=>new Promise<void>(r=>release=r));
 await show();input().value='149.99';input().dispatchEvent(new Event('input',{bubbles:true}));await tick();submit().click();
 await unmount(component!);component=null;
 expect(fx.closeOwned).toHaveBeenCalledOnce();
 release();await vi.waitFor(()=>expect(fx.toastError).toHaveBeenCalledWith(expect.stringContaining('vault view closed'),8000));
 expect(fx.repay).not.toHaveBeenCalled();
});


async function selectVaultAction(action: string) {
 const buttons = [...target.querySelectorAll<HTMLButtonElement>('.pill')];
 buttons.find(button => button.textContent?.trim() === action)!.click();
 await tick();
}

function enterVaultAmount(amount: string) {
 const field = target.querySelector<HTMLInputElement>('.action-input')!;
 field.value = amount;
 field.dispatchEvent(new Event('input', { bubbles: true }));
}

it.each(['0.049407', '0.049906', '0.000001'])(
 'submits a typed %s ckXAUT withdrawal without closing the vault',
 async amount => {
   vaultInput.set({...base, vaultId:40, borrowedIcusd:0, collateralAmount:0.049907,
     collateralSymbol:'ckXAUT', collateralDecimals:6});
   await show();
   await selectVaultAction('Withdraw');
   enterVaultAmount(amount);
   await tick();
   const button = target.querySelector<HTMLButtonElement>('.btn-submit-collateral')!;
   expect(button.textContent?.trim()).toBe('Withdraw ckXAUT');
   button.click();
   await tick();
   expect(fx.withdraw).toHaveBeenCalledWith(
     expect.objectContaining({assertCurrent:expect.any(Function)}), 40, BigInt(amount.slice(2)), base.collateralType);
   expect(fx.withdrawAndClose).not.toHaveBeenCalled();
 }
);

it('routes the displayed Max to Withdraw & Close when the vault has no debt', async () => {
 vaultInput.set({...base, vaultId:40, borrowedIcusd:0, collateralAmount:0.049907,
   collateralSymbol:'ckXAUT', collateralDecimals:6});
 await show();
 await selectVaultAction('Withdraw');
 max().click();
 await tick();
 const button = target.querySelector<HTMLButtonElement>('.btn-submit-collateral')!;
 expect(button.textContent?.trim()).toBe('Withdraw & Close');
 button.click();
 await tick();
 expect(fx.withdrawAndClose).toHaveBeenCalledWith(expect.objectContaining({assertCurrent:expect.any(Function)}), 40, base.collateralType);
 expect(fx.withdraw).not.toHaveBeenCalled();
});

it('submits a typed borrow amount at exact icUSD precision', async () => {
 vaultInput.set({...base, borrowedIcusd:0});
 await show();
 await selectVaultAction('Borrow');
 enterVaultAmount('25.12345678');
 await tick();
 submit().click();
 await tick();
 expect(fx.borrow).toHaveBeenCalledWith(expect.objectContaining({assertCurrent:expect.any(Function)}), 33, 2_512_345_678n);
});

it('explains the receiving-address step before withdrawing from a native XRP vault', async () => {
  vaultInput.set({...base, vaultId: 208, borrowedIcusd: 0, collateralType: '5zjma-7dsov-wwsll-yojyc-23tbo-ruxmz-i', collateralAmount: 275.174474,
    collateralSymbol: 'XRP', collateralDecimals: 6});
  await show();
  await selectVaultAction('Withdraw');
  expect(target.textContent).toContain('After withdrawing, choose the XRP receiving address for your claim.');
  enterVaultAmount('25.123456');
  await tick();
  target.querySelector<HTMLButtonElement>('.btn-submit-collateral')!.click();
  await tick();
  expect(fx.withdraw).toHaveBeenCalledWith(expect.objectContaining({assertCurrent: expect.any(Function)}), 208, 25_123_456n, '5zjma-7dsov-wwsll-yojyc-23tbo-ruxmz-i');
});

function makeThreeQuote(id:number,max:bigint) {
 const amount=max<500_000_000n?max:500_000_000n;
 return {vault_id:BigInt(id),owner:Principal.fromText(base.owner),ledger:Principal.fromText(CONFIG.threePoolCanisterId),
 max_three_usd_e8s:max,three_usd_amount_e8s:amount,debt_reduction_e8s:amount*2n,debt_e8s:1_000_000_000n,
 virtual_price_e18:2_000_000_000_000_000_000n,ledger_fee_e8s:0n,expires_at_ns:BigInt(Date.now()+60000)*1_000_000n};
}
async function chooseThree() {
 target.querySelector<HTMLButtonElement>('.token-selector')!.click();await tick();
 [...target.querySelectorAll<HTMLButtonElement>('.token-option')].find(b=>b.textContent?.trim()==='3USD')!.click();await tick();await tick();
}
const threeButton=(label:string)=>[...target.querySelectorAll<HTMLButtonElement>('.three-usd-repayment button')].find(b=>b.textContent?.trim()===label)!;
async function threeInput(value:string){const field=target.querySelector<HTMLInputElement>('[aria-label="Maximum 3USD to pay"]')!;field.value=value;field.dispatchEvent(new Event('input',{bubbles:true}));await tick();}
it('offers a 3USD rail and renders LP input separately from quoted icUSD coverage',async()=>{
 await show();await chooseThree();await threeInput('0.12500002');threeButton('Preview repayment').click();
 await vi.waitFor(()=>expect(target.textContent).toContain('0.25000004 icUSD'));
 expect(fx.threeQuote).toHaveBeenCalledWith(33,12_500_002n);
 expect(target.textContent).toContain('0.12500002 3USD');expect(target.textContent).toContain('Wallet balance: 100 3USD');
 expect(target.querySelector('[role="radiogroup"]')).toBeNull();expect(target.querySelector('.btn-submit-debt')).toBeNull();
 expect(threeButton('Repay with 3USD').disabled).toBe(false);
});
it('MAX uses a small LP buffer capped by the raw wallet balance and never the wallet USD valuation',async()=>{
 await show();await chooseThree();threeButton('MAX').click();
 await vi.waitFor(()=>expect(target.querySelector<HTMLInputElement>('[aria-label="Maximum 3USD to pay"]')?.value).toBe('5.01'));
 await vi.waitFor(()=>expect(threeButton('Repay with 3USD').disabled).toBe(false));
 expect(fx.threeQuote).toHaveBeenNthCalledWith(1,33,10_000_000_000n);expect(fx.threeQuote).toHaveBeenNthCalledWith(2,33,501_000_000n);
 expect(target.textContent).toContain('5 3USD');expect(target.textContent).toContain('10 icUSD');
});
it('requires a fresh preview after input changes or quote expiry',async()=>{
 await show();await chooseThree();await threeInput('1');threeButton('Preview repayment').click();
 await vi.waitFor(()=>expect(threeButton('Repay with 3USD').disabled).toBe(false));
 await threeInput('2');expect(threeButton('Repay with 3USD').disabled).toBe(true);
 fx.threeQuote.mockImplementationOnce(async (id,max)=>({...makeThreeQuote(id,max),expires_at_ns:1n}));
 threeButton('Preview repayment').click();await vi.waitFor(()=>expect(target.textContent).toContain('expired'));
 expect(threeButton('Repay with 3USD').disabled).toBe(true);expect(fx.threePay).not.toHaveBeenCalled();
});
it('opens its owned OISY channel before 3USD payment and keeps pending separate from confirmed debt reduction',async()=>{
 currentWalletType.set('oisy');fx.threePay.mockResolvedValue({success:false,receipt:{operation_id:5n,vault_id:33n,ledger:Principal.fromText(CONFIG.threePoolCanisterId),three_usd_amount_e8s:100_000_000n,debt_reduction_e8s:200_000_000n,phase:{Submitted:null},block_index:[],error:[]}});
 await show();await chooseThree();await threeInput('1');threeButton('Preview repayment').click();
 await vi.waitFor(()=>expect(threeButton('Repay with 3USD').disabled).toBe(false));threeButton('Repay with 3USD').click();
 await vi.waitFor(()=>expect(fx.threePay).toHaveBeenCalledOnce());
 expect(fx.openChannel.mock.invocationCallOrder[0]).toBeLessThan(fx.threePay.mock.invocationCallOrder[0]);
 await vi.waitFor(()=>expect(target.textContent).toContain('pending'));
 expect(target.textContent).not.toContain('Repayment confirmed:');expect(threeButton('Repay with 3USD').disabled).toBe(true);
 expect(fx.close).not.toHaveBeenCalled();expect(fx.repay).not.toHaveBeenCalled();
});
it('restores a submitted 3USD request after remount and offers only its exact retry',async()=>{
 const q=makeThreeQuote(33,100_000_000n);const saved={...prepareThreeUsdRepayment(q),stage:'submitted' as const};saveThreeUsdRepayment(saved);
 await show();await chooseThree();expect(target.textContent).toContain(`Saved request #${saved.operationId}`);
 expect(threeButton('Repay with 3USD').disabled).toBe(true);expect(threeButton('Cancel unsubmitted request')).toBeUndefined();
 fx.threePay.mockResolvedValue({success:false,error:'still pending'});threeButton('Retry saved request only').click();
 await vi.waitFor(()=>expect(fx.threePay).toHaveBeenCalledWith(expect.objectContaining({assertCurrent:expect.any(Function)}),null,saved));
});
it('does not submit 3USD after the wallet reconnects during popup opening',async()=>{
 currentWalletType.set('oisy');let release!:()=>void;fx.openChannel.mockImplementationOnce(()=>new Promise<void>(r=>release=r));
 await show();await chooseThree();await threeInput('1');threeButton('Preview repayment').click();
 await vi.waitFor(()=>expect(threeButton('Repay with 3USD').disabled).toBe(false));threeButton('Repay with 3USD').click();
 walletSessionGeneration.set(1);await tick();release();await vi.waitFor(()=>expect(fx.closeOwned).toHaveBeenCalledOnce());
 expect(fx.threePay).not.toHaveBeenCalled();
});

it('keeps a confirmed 3USD repayment confirmed when display refresh fails',async()=>{
 const {vaultStore}=await import('../../stores/vaultStore');
 vi.mocked(vaultStore.refreshVault).mockRejectedValueOnce(new Error('refresh unavailable'));
 fx.threePay.mockResolvedValue({success:true,receipt:{operation_id:6n,vault_id:33n,ledger:Principal.fromText(CONFIG.threePoolCanisterId),three_usd_amount_e8s:100_000_000n,debt_reduction_e8s:200_000_000n,phase:{Completed:null},block_index:[90n],error:[]}});
 await show();await chooseThree();await threeInput('1');threeButton('Preview repayment').click();
 await vi.waitFor(()=>expect(threeButton('Repay with 3USD').disabled).toBe(false));threeButton('Repay with 3USD').click();
 await vi.waitFor(()=>expect(target.textContent).toContain('Repayment confirmed: 1 3USD paid; 2 icUSD applied to debt.'));
 await vi.waitFor(()=>expect(target.textContent).toContain('Do not submit the financial action again.'));
 expect(fx.threePay).toHaveBeenCalledOnce();expect(fx.close).not.toHaveBeenCalled();
});
it('lets the owner cancel only an unsubmitted saved request and explains the remaining allowance',async()=>{
 const saved=prepareThreeUsdRepayment(makeThreeQuote(33,100_000_000n));saveThreeUsdRepayment(saved);
 await show();await chooseThree();threeButton('Cancel unsubmitted request').click();await tick();
 expect(target.textContent).toContain('Any token allowance remains; no repayment was sent.');
 expect(target.textContent).not.toContain('Saved request #');expect(fx.threePay).not.toHaveBeenCalled();
});
it('discarding a stale preview while editing does not leave quoting permanently disabled',async()=>{
 let release!:(value:any)=>void;fx.threeQuote.mockImplementationOnce(()=>new Promise(r=>release=r));
 await show();await chooseThree();await threeInput('1');threeButton('Preview repayment').click();await tick();
 await threeInput('2');release(makeThreeQuote(33,100_000_000n));await tick();await tick();
 expect(threeButton('Preview repayment').disabled).toBe(false);expect(threeButton('Repay with 3USD').disabled).toBe(true);
 threeButton('Preview repayment').click();await vi.waitFor(()=>expect(threeButton('Repay with 3USD').disabled).toBe(false));
 expect(fx.threeQuote).toHaveBeenLastCalledWith(33,200_000_000n);
});

it('shows held-transfer proof recovery and verifies that block without starting another payment',async()=>{
 const receipt={operation_id:7n,vault_id:33n,ledger:Principal.fromText(CONFIG.threePoolCanisterId),three_usd_amount_e8s:100_000_000n,debt_reduction_e8s:200_000_000n,phase:{NeedsReconciliation:null},block_index:[],error:['Proof required']};
 fx.threeLatest.mockResolvedValue(receipt);fx.threeReconcile.mockResolvedValue({...receipt,phase:{Completed:null},block_index:[90n],error:[]});
 await show();await chooseThree();threeButton('Check saved repayment').click();
 await vi.waitFor(()=>expect(target.textContent).toContain('A transfer proof is needed.'));
 expect(threeButton('Repay with 3USD').disabled).toBe(true);expect(threeButton('Retry saved request only')).toBeUndefined();
 const proof=target.querySelector<HTMLInputElement>('#three-usd-block-33')!;proof.value='90';proof.dispatchEvent(new Event('input',{bubbles:true}));await tick();
 threeButton('Verify payment block').click();await vi.waitFor(()=>expect(fx.threeReconcile).toHaveBeenCalledWith(expect.objectContaining({assertCurrent:expect.any(Function)}),7n,90n));
 await vi.waitFor(()=>expect(target.textContent).toContain('Repayment confirmed:'));
 expect(fx.threePay).not.toHaveBeenCalled();
});


async function selectStable(token: 'ckUSDC' | 'ckUSDT') {
 target.querySelector<HTMLButtonElement>('.token-selector')!.click(); await tick();
 [...target.querySelectorAll<HTMLButtonElement>('.token-option')].find(b=>b.textContent?.includes(token))!.click(); await tick();
}
it.each(['ckUSDC', 'ckUSDT'] as const)('uses raw %s funds, reserves both fees, and submits the affordable Max', async token => {
 fx.status.mockResolvedValue({minIcusdAmount:500000000,ckstableRepayFee:0.01});
 vaultInput.set({...base,vaultId:51,borrowedIcusd:2769.9595,nicpRedemptionClaim:{stage:"ClaimConfirmed",icpAmount:1942.83}} as any);
 await show();
 (walletStore as any).update((w:any)=>({...w,tokenBalances:{...w.tokenBalances,[token==='ckUSDC'?'CKUSDC':'CKUSDT']:{raw:400_531_464n,formatted:'400.54'}}}));
 await tick(); await selectStable(token);
 expect(target.textContent).toContain('Liquidation suspended');
 expect(max().textContent?.trim()).toBe('Max: 396.546003');
 input().value='396.55590'; input().dispatchEvent(new Event('input',{bubbles:true})); await tick();
 expect(submit().disabled).toBe(true);
 max().click(); await tick();
 expect(input().value).toBe('396.546003');
 expect(submit().disabled).toBe(false);
 submit().click(); await tick();
 expect(fx.stable).toHaveBeenCalledWith(expect.objectContaining({assertCurrent:expect.any(Function)}),51,39_654_600_300n,token==='ckUSDC'?'CKUSDC':'CKUSDT');
 expect(fx.close).not.toHaveBeenCalled();
});
it('disables stable submission until the fee loads and then honors a legitimate zero fee', async()=>{
 let resolve!:(value:any)=>void;
 fx.status.mockReturnValue(new Promise(r=>resolve=r));
 await show(); await selectStable('ckUSDC');
 expect(max()).toBeUndefined();
 input().value='1'; input().dispatchEvent(new Event('input',{bubbles:true})); await tick();
 expect(submit().disabled).toBe(true);
 resolve({minIcusdAmount:500000000,ckstableRepayFee:0}); await tick(); await tick();
 expect(max().textContent?.trim()).toBe('Max: 1.98');
 expect(submit().disabled).toBe(false);
});

it.each([false, true])('preserves the stable debt cap and claim interest cushion: claim=%s', async claim=>{
 vaultInput.set({...base,borrowedIcusd:0.50000003,...(claim?{nicpRedemptionClaim:{stage:'ClaimConfirmed',icpAmount:1}}:{})} as any);
 await show(); await selectStable('ckUSDC'); max().click(); await tick();
 expect(input().value).toBe(claim?'0.51':'0.5');
 submit().click(); await tick();
 expect(fx.stable).toHaveBeenCalledWith(expect.anything(),33,claim?51_000_000n:50_000_000n,'CKUSDC');
 expect(fx.close).not.toHaveBeenCalled();
});
it('rejects one raw stable unit above Max even when Number cannot distinguish it', async()=>{
 vaultInput.set({...base,borrowedIcusd:10_000_000_000});
 await show();
 (walletStore as any).update((w:any)=>({...w,tokenBalances:{...w.tokenBalances,CKUSDC:{raw:9_007_199_254_761_000n,formatted:'9007199254.761'}}}));
 await tick(); await selectStable('ckUSDC');
 expect(max().textContent?.trim()).toBe('Max: 8918019064.1');
 expect(Number('8918019064.1')).toBe(Number('8918019064.100001'));
 input().value='8918019064.100001'; input().dispatchEvent(new Event('input',{bubbles:true})); await tick();
 expect(submit().disabled).toBe(true);
 submit().dispatchEvent(new MouseEvent('click',{bubbles:true})); await tick();
 expect(fx.stable).not.toHaveBeenCalled();
 max().click(); await tick();
 expect(input().value).toBe('8918019064.1');
 expect(submit().disabled).toBe(false);
 submit().click(); await tick();
 expect(fx.stable).toHaveBeenCalledWith(expect.anything(),33,891_801_906_410_000_000n,'CKUSDC');
});

it('keeps a debt-free ckDOGE vault exit available without offering deposit or borrow', async () => {
 const ledger = 'efmc5-wyaaa-aaaar-qb3wa-cai';
 vaultInput.set({...base, vaultId:203, borrowedIcusd:0, collateralAmount:1, collateralType:ledger,
   collateralSymbol:'ckDOGE', collateralDecimals:8});
 await show();
 expect([...target.querySelectorAll('.pill')].map(button => button.textContent?.trim())).toEqual(['Withdraw', 'Repay']);
 await selectVaultAction('Withdraw');
 max().click();
 await tick();
 const button = target.querySelector<HTMLButtonElement>('.btn-submit-collateral')!;
 expect(button.textContent?.trim()).toBe('Withdraw & Close');
 button.click();
 await tick();
 expect(fx.withdrawAndClose).toHaveBeenCalledWith(expect.objectContaining({assertCurrent:expect.any(Function)}), 203, ledger);
 expect(fx.withdraw).not.toHaveBeenCalled();
});
