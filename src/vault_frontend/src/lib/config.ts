import { idlFactory as rumi_backendIDL } from '$declarations/rumi_protocol_backend/rumi_protocol_backend.did.js';
import { idlFactory as icp_ledgerIDL } from '$declarations/icp_ledger/icp_ledger.did.js';
import { idlFactory as icusd_ledgerIDL } from '$declarations/icusd_ledger/icusd_ledger.did.js';
import { idlFactory as threePoolIDL } from '$declarations/rumi_3pool/rumi_3pool.did.js';
import { idlFactory as rumiAmmIDL } from '$declarations/rumi_amm/rumi_amm.did.js';
import { idlFactory as icusdIndexIDL } from '$declarations/icusd_index/icusd_index.did.js';
import { idlFactory as analyticsIDL } from '$declarations/rumi_analytics/rumi_analytics.did.js';
import { canisterId as cycleSentinelCanisterId } from '$declarations/rumi_cycle_sentinel';
import { idlFactory as icpswapPoolIDL } from '$declarations/icpswap_pool/icpswap_pool.did.js';
import { LOCAL_IC_HOST } from './localNetwork';

// Canister IDs for production (Rumi Protocol v2 - mainnet)
export const CANISTER_IDS = {
  PROTOCOL: "tfesu-vyaaa-aaaap-qrd7a-cai",
  ICP_LEDGER: "ryjl3-tyaaa-aaaaa-aaaba-cai",
  ICUSD_LEDGER: "t6bor-paaaa-aaaap-qrd5q-cai",
  TREASURY: "tlg74-oiaaa-aaaap-qrd6a-cai",
  STABILITY_POOL: "tmhzi-dqaaa-aaaap-qrd6q-cai",
  // ckUSDT and ckUSDC ledgers on ICP mainnet
  CKUSDT_LEDGER: "cngnf-vqaaa-aaaar-qag4q-cai",
  CKUSDC_LEDGER: "xevnm-gaaaa-aaaar-qafnq-cai",
  // icUSD index canister for transaction history queries
  ICUSD_INDEX: "6niqu-siaaa-aaaap-qrjeq-cai",
  // Rumi 3pool (StableSwap for icUSD/ckUSDT/ckUSDC)
  THREEPOOL: "fohh4-yyaaa-aaaap-qtkpa-cai",
  // Rumi AMM (3USD/ICP constant-product pool)
  RUMI_AMM: "ijlzs-2yaaa-aaaap-quaaq-cai",
  // Liquidation Bot (automated CDP liquidator with on-chain event log)
  LIQUIDATION_BOT: "nygob-3qaaa-aaaap-qttcq-cai",
  // Rumi Analytics (time-series data, protocol metrics)
  ANALYTICS: "dtlu2-uqaaa-aaaap-qugcq-cai",
  // The generated declaration may be populated by a legacy build variable.
  // Keep the deployed mainnet identity as the fallback so the operator console
  // remains wired when an asset-canister build does not provide that variable.
  CYCLE_SENTINEL: cycleSentinelCanisterId?.trim() || "joh3a-5aaaa-aaaap-quy6a-cai",
  // ICPswap pools (external DEX for routing)
  ICPSWAP_3USD_ICP_POOL: "mu2zw-6iaaa-aaaar-qb56q-cai",
  ICPSWAP_ICUSD_ICP_POOL: "nqxwe-hiaaa-aaaar-qb5yq-cai",
  // ICPswap direct stablecoin <-> stablecoin pools (alternative venues to the
  // Rumi 3pool for icUSD/ckUSDT/ckUSDC swaps). token0/token1 and fee tier
  // per pool metadata() are documented beside their use in swapRouter.ts.
  ICPSWAP_CKUSDT_ICUSD_POOL: "jogrm-gqaaa-aaaar-qcg2a-cai",
  ICPSWAP_ICUSD_CKUSDC_POOL: "eb25l-dyaaa-aaaar-qb4lq-cai",
  ICPSWAP_CKUSDT_CKUSDC_POOL: "heq6n-fyaaa-aaaag-qkcpq-cai",
  // Rumi Points (airdrop accrual engine). Live on mainnet 2026-06-09; setting
  // this id flips POINTS_ENABLED true so the /points section renders.
  RUMI_POINTS: "bfnu3-6aaaa-aaaab-qhanq-cai", // Historical Season 1 totals only.
  RUMI_POINTS_SEASON2: "2cvsh-3aaaa-aaaaj-qspga-cai",
  // Official ckSOL mainnet deployment: dfinity/cksol (9 decimal lamports).
  CKSOL_MINTER: "lh22c-kyaaa-aaaar-qb5nq-cai",
  CKSOL_LEDGER: "ls5lp-lqaaa-aaaar-qb5oa-cai",
  CYCLES_LEDGER: "um5iw-rqaaa-aaaaq-qaaba-cai",
  // ckDOGE minter and ledger on ICP mainnet
  CKDOGE_MINTER: "eqltq-xqaaa-aaaar-qb3vq-cai",
  CKDOGE_LEDGER: "efmc5-wyaaa-aaaar-qb3wa-cai",
  // DFINITY ckBTC minter and ledger on ICP mainnet
  CKBTC_MINTER: "mqygn-kiaaa-aaaar-qaadq-cai",
  CKBTC_LEDGER: "mxzaz-hqaaa-aaaar-qaada-cai",
  // DFINITY ckETH minter also operates the ckERC20 rails (including ckUSDC).
  CKERC20_MINTER: "sv3dd-oaaaa-aaaar-qacoa-cai",
  CKETH_LEDGER: "ss2fx-dyaaa-aaaar-qacoq-cai",
  // Rumi icUSD <-> Base bridge canister (rumi_icusd_bridge). Empty until the
  // canister is deployed; filling it in flips BRIDGE_ENABLED true so /bridge
  // and its nav links appear.
  ICUSD_BRIDGE: "",
  // Rumi icUSD <-> Solana bridge canister (rumi_icusd_sol_bridge). Empty: the Solana destination stays a disabled
  // row, no actor is created and no wallet is asked. Only a configured, initialized instance can enable it.
  ICUSD_SOL_BRIDGE: "",
  // Rumi icUSD <-> Sui bridge canister (rumi_icusd_sui_bridge). Empty: the Sui destination stays a disabled row, no actor
  // is created and no wallet is asked. Only a configured instance whose own answers pass every identity check can enable it.
  ICUSD_SUI_BRIDGE: "",
} as const;

/** The /points airdrop section is shown only once the rumi_points canister id
 *  is configured above. Flip on by filling RUMI_POINTS at deploy time. */
export const POINTS_ENABLED: boolean = CANISTER_IDS.RUMI_POINTS !== "";

/** The /bridge page (icUSD between the Internet Computer and another network) is shown once ANY supported bridge
 *  instance is configured above: the Base one, the Solana one or the Sui one. An empty id is "not configured" and makes
 *  no request. The string casts keep the comparison valid whether an id is empty or filled in. A native-only
 *  deployment (Sui configured, Base not) therefore still gets the page. */
export const BRIDGE_ENABLED: boolean =
  (CANISTER_IDS.ICUSD_BRIDGE as string) !== "" ||
  (CANISTER_IDS.ICUSD_SOL_BRIDGE as string) !== "" ||
  (CANISTER_IDS.ICUSD_SUI_BRIDGE as string) !== "";

/**
 * AMM1 (3USD/ICP) liquidity deposits are paused (2026-07-23): the pool card is
 * greyed out and new deposits are blocked (withdrawals stay open). One flag so
 * every surface that gates or advertises AMM1 liquidity agrees: the swap
 * page's deposit tab, the points "ways to earn" lists, and /docs/points.
 * Distinct from swapRouter's AMM1_ROUTING_PAUSED (swap routing), which flips
 * independently.
 */
export const AMM1_LIQUIDITY_PAUSED = true;

/**
 * Wallet principals allowed into the /points/admin console, IN ADDITION to the
 * on-chain PointsConfig.admin. Needed because the canister admin is the CLI
 * deploy identity (rumi_identity), which no browser wallet can present: Oisy
 * and Internet Identity connect with their own principals. Add the operator's
 * app-wallet principal(s) here — the wall on /points/admin shows the connected
 * principal with a copy button, paste it into this list and redeploy.
 *
 * UI wall only, NOT access control: every panel on that page reads public
 * canister queries that anyone can make directly.
 */
export const ADMIN_VIEW_PRINCIPALS: string[] = [
  // rumi_identity (CLI deploy identity; listed for completeness — a browser
  // wallet will never present this principal):
  "fd7h3-mgmok-dmojz-awmxl-k7eqn-37mcv-jjkxp-parnt-ehngl-l2z3m-kae",
  // Rob's app-wallet principal (zegjz):
  "zegjz-jpi6k-qkand-c2bgf-qw6za-xk4si-nz3gx-qzzia-fk6fg-snepb-tae",
];

// Canister IDs for local development
export const LOCAL_CANISTER_IDS = {
  PROTOCOL: "tfesu-vyaaa-aaaap-qrd7a-cai",
  ICP_LEDGER: "ryjl3-tyaaa-aaaaa-aaaba-cai",
  ICUSD_LEDGER: "t6bor-paaaa-aaaap-qrd5q-cai",
  TREASURY: "tlg74-oiaaa-aaaap-qrd6a-cai",
  STABILITY_POOL: "tmhzi-dqaaa-aaaap-qrd6q-cai",
  INTERNET_IDENTITY: "rdmx6-jaaaa-aaaaa-aaadq-cai", // Local II canister
  CYCLE_SENTINEL: "",
  ICUSD_BRIDGE: "",
  ICUSD_SOL_BRIDGE: "",
  ICUSD_SUI_BRIDGE: "",
} as const;

export const isCycleSentinelConfigured = CANISTER_IDS.CYCLE_SENTINEL.trim().length > 0;

// Frontend canister ID
export const vault_frontend = "tcfua-yaaaa-aaaap-qrd7q-cai";

// Add this to your config file if it doesn't exist
export const isDevelopment = process.env.NODE_ENV === 'development' || import.meta.env.DEV;

// Configuration for the application
export const CONFIG = {
  // Get the current canister ID from environment or use local default
  currentCanisterId: CANISTER_IDS.PROTOCOL,
  
  // Improved network detection - check multiple environment indicators
  get isLocal() {
    // Client-side: check hostname at runtime (not build-time flags that get constant-folded)
    if (typeof window !== 'undefined') {
      const host = window.location?.hostname ?? '';
      return host === 'localhost' || host === '127.0.0.1';
    }
    // SSR/build-time: default to production
    return false;
  },
  
  // Use proper ICP ledger ID based on network
  get currentIcpLedgerId() {
    return this.isLocal ? LOCAL_CANISTER_IDS.ICP_LEDGER : CANISTER_IDS.ICP_LEDGER;
  },
  
  // Use proper icUSD ledger ID based on network
  get currentIcusdLedgerId() {
    return this.isLocal ? LOCAL_CANISTER_IDS.ICUSD_LEDGER : CANISTER_IDS.ICUSD_LEDGER;
  },

  // Treasury canister ID
  get treasuryCanisterId() {
    return CANISTER_IDS.TREASURY;
  },

  // Stability pool canister ID
  get stabilityPoolCanisterId() {
    return CANISTER_IDS.STABILITY_POOL;
  },

  // ckUSDT and ckUSDC ledger IDs (mainnet only — no local equivalents)
  get ckusdtLedgerId() {
    return CANISTER_IDS.CKUSDT_LEDGER;
  },

  get ckusdcLedgerId() {
    return CANISTER_IDS.CKUSDC_LEDGER;
  },

  // ckDOGE minter and ledger IDs (mainnet only — no local equivalents)
  get ckdogeMinterCanisterId() {
    return CANISTER_IDS.CKDOGE_MINTER;
  },

  get ckdogeLedgerCanisterId() {
    return CANISTER_IDS.CKDOGE_LEDGER;
  },

  get threePoolCanisterId() {
    return CANISTER_IDS.THREEPOOL;
  },

  get ammCanisterId() {
    return CANISTER_IDS.RUMI_AMM;
  },

  get liquidationBotCanisterId() {
    return CANISTER_IDS.LIQUIDATION_BOT;
  },

  get icpswap3UsdIcpPoolId() {
    return CANISTER_IDS.ICPSWAP_3USD_ICP_POOL;
  },

  get icpswapIcUsdIcpPoolId() {
    return CANISTER_IDS.ICPSWAP_ICUSD_ICP_POOL;
  },

  get icpswapCkusdtIcusdPoolId() {
    return CANISTER_IDS.ICPSWAP_CKUSDT_ICUSD_POOL;
  },

  get icpswapIcusdCkusdcPoolId() {
    return CANISTER_IDS.ICPSWAP_ICUSD_CKUSDC_POOL;
  },

  get icpswapCkusdtCkusdcPoolId() {
    return CANISTER_IDS.ICPSWAP_CKUSDT_CKUSDC_POOL;
  },

  getStableLedgerId(tokenType: 'CKUSDT' | 'CKUSDC'): string {
    return tokenType === 'CKUSDT' ? CANISTER_IDS.CKUSDT_LEDGER : CANISTER_IDS.CKUSDC_LEDGER;
  },

  // Configure the host based on environment
  get host() {
    if (this.isLocal) {
      return LOCAL_IC_HOST;
    }
    return 'https://icp0.io'; // Fixed: Use standard IC endpoint
  },
  
  // Flag for development mode
  devMode: import.meta.env.DEV,
  
  // Network configurations
  networks: {
    local: {
      host: LOCAL_IC_HOST,
    },
    ic: {
      host: 'https://icp0.io',
    }
  },
  
  // Application settings
  settings: {
    minCollateralRatio: 130, // 130%
    targetCollateralRatio: 175, // 175%
    liquidationThreshold: 125, // 125%
  },

  // Export IDLs through config for convenience
  rumi_backendIDL,
  icp_ledgerIDL,
  icusd_ledgerIDL,
  threePoolIDL,
  rumiAmmIDL,
  icusdIndexIDL,
  analyticsIDL,
  icpswapPoolIDL,
};
