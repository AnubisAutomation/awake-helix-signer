// The only door to the Rust backend. Every command is listed here with the
// shapes the backend (src-tauri/src/views.rs) sends; tests and the browser
// preview swap the transport with setTransport().
import type { CustomizeRequest, EditorPlan } from "./editor";
import { getLanguage } from "./i18n";

/** A message of the core or the backend: a stable code, its values and the
 * English text the command line prints (the page translates `core.<code>`). */
export interface Msg {
  code: string;
  params: Record<string, string | Msg>;
  text: string;
  /** For code `website`: what the website answered. */
  site?: SiteText;
}

/** A website error answer: its own code and params (newer websites), its
 * Traditional Chinese text and its English text. */
export interface SiteText {
  status: number;
  code: string;
  params: Record<string, unknown>;
  zh: string;
  en: string;
}

/** A swap's tokens and price floor, or the floor of a New Turbo rule. */
export interface FloorSummary {
  tokenIn: string;
  tokenInName: string;
  tokenOut: string;
  tokenOutName: string;
  priceFloor: string;
}

/** The verified summary as data (helix_signer_core::Summary). Method names
 * repeat across kinds (participate 1/10, activate 5/11, claim 14/18): a rule
 * is shown with its target and handled by its kind, never by its name. */
export interface RuleSummary {
  index: number;
  kind: number;
  method: string;
  target: string;
  targetName: string;
  spender: string | null;
  spenderName: string;
  /** Kinds 3 and 4: the swap's tokens and price floor. */
  swap: FloorSummary | null;
  /** Kinds 10-12 (New Turbo participate, activate, sell): the floor's tokens and value. */
  floor: FloorSummary | null;
  /** DAI, LGNS, aiLGNS, "lock IDs" or "calls". */
  unit: string;
  decimals: number;
  maxPerCall: string;
  maxPerDay: string;
  /** The caps count calls (one per call; the daily cap is calls per UTC day). */
  counted: boolean;
  activationDai: string | null;
  deadlineSeconds: number | null;
  /** The call names a recipient, always the owner's own account (kinds 25 and 26). */
  paysOwner: boolean;
}

/** A restore: delegate the account to the plan's Diamond again. */
export interface RestoreSummary {
  delegate: string;
  /** Its version (2 or 3). */
  delegateVersion: number;
  codeHashVerified: boolean;
  /** The account's delegation now. */
  from: "plain" | "v1" | "v2" | "v3" | "other" | "contract";
  /** The version of our Diamond it is on now, 0 for none. */
  fromVersion: number;
  /** Its target ("" for none). */
  previous: string;
  /** Another platform's contract: replaced after the owner ticks the box. */
  replacesForeign: boolean;
  /** Already on the plan's Diamond: nothing to sign. */
  alreadyConnected: boolean;
}

/** What one grant installs. */
export interface GrantSummary {
  delegates: boolean;
  /** The Diamond the plan names. */
  delegate: string;
  /** Its version (2 or 3). */
  delegateVersion: number;
  /** The older Diamond the account moves from in the same transaction, or null. */
  movesFrom: string | null;
  /** Its version, 0 for none. */
  movesFromVersion: number;
  /** Another platform's contract the transaction replaces (after the owner ticks the box), or null. */
  replaces?: string | null;
  /** A rule is of an Origin kind (10-26). */
  originRules: boolean;
  codeHashVerified: boolean;
  sessionKey: string;
  botScript: string | null;
  botId: string;
  grantId: string;
  validAfter: number;
  validUntil: number;
  remainingCalls: number;
  rules: RuleSummary[];
  customized: string[];
}

/** An old grant a bundle revokes right after its grants (a running bot's
 * settings changed: its new grant takes over first). */
export interface BundleRevokeSummary {
  /** `revokePolicyGrant(bytes32)` or `revokeGrant(bytes32)`. */
  method: string;
  grantId: string;
  grantKind: "policy" | "session";
  /** The bot's script name from the website (display only). */
  botScript: string | null;
}

/** The limits an auto top-up signs (amounts in DAI wei, as decimal strings). */
export interface TopUpConfigView {
  gasWallet: string;
  amount: string;
  belowBalance: string;
  dailyCap: string;
  weeklyCap: string;
  totalCap: string;
  validUntil: number;
}

/** What an account's auto top-up holds on chain (amounts in DAI wei). */
export interface TopUpChainView {
  routed: number;
  on: boolean;
  gasWallet: string | null;
  amount: string;
  belowBalance: string;
  dailyCap: string;
  weeklyCap: string;
  totalCap: string;
  validUntil: number;
  /** Everything ever sent. */
  sent: string;
  /** Topped up in the last 24 hours. */
  usedDay: string;
  /** Topped up in the last 168 hours. */
  usedWeek: string;
  countWeek: number;
}

/** The app's Auto top-up section: an account's auto top-up on chain. */
export interface TopUpStatusView extends TopUpChainView {
  owner: string;
  /** Platform fees the gas wallet may hold (DAI wei): the facet's threshold adds them. */
  feeHoldCap: string;
}

/** What the owner typed in the Auto top-up section (DAI wei, decimal strings). */
export interface TopUpEditView {
  remaining: string;
  dailyCap: string;
  weeklyCap: string;
  threshold: string;
  amount: string;
}

/** An auto top-up plan: what it does, what the account holds, the worst case. */
export interface TopUpSummary {
  action: "enable" | "update" | "off";
  /** The website's plan, or the owner's own change in the app. */
  source: "website" | "app";
  facet: string;
  codeHashVerified: boolean;
  config: TopUpConfigView | null;
  current: TopUpChainView;
  /** DAI wei still allowed in all after signing. */
  room: string;
  /** A website plan raises the daily / weekly limit. */
  raisesDaily: boolean;
  raisesWeekly: boolean;
  /** The weekly limit is more than 8 top-ups can send. */
  eightBound: boolean;
  /** One type-4 transaction that also connects the account (delegates it to `delegate`). */
  connects?: boolean;
  /** The pinned Diamond the account uses afterwards. */
  delegate?: string;
  /** Its version (2 or 3). */
  delegateVersion?: number;
  /** The older Diamond the account moves from (its grants are kept). */
  movesFrom?: string | null;
  /** Its version, 0 for none. */
  movesFromVersion?: number;
  /** Another platform's contract whose delegation this replaces (after the box is ticked). */
  replaces?: string | null;
}

export interface Summary {
  kind: "grant" | "revoke" | "restore" | "bundle" | "topup";
  signerVersion: string;
  website: string | null;
  officialWebsite: boolean;
  chainId: number;
  rpcUrl: string;
  development: boolean;
  owner: string;
  transaction: string;
  balance: string;
  /** A bundle: every grant, in the order they are sent (each like `grant`). */
  bundle?: GrantSummary[];
  /** A bundle: the old grants revoked right after its grants, in order. */
  bundleRevokes?: BundleRevokeSummary[];
  grant: GrantSummary | null;
  revoke: {
    method: string;
    grantId: string;
    grantKind: "policy" | "session";
    delegation: string;
    redelegates: boolean;
    delegate: string;
    delegateName: string;
  } | null;
  restore?: RestoreSummary | null;
  /** Auto top-up of the gas wallet. */
  topUp?: TopUpSummary | null;
}

export interface AppInfo {
  version: string;
  os: "windows" | "macos" | "linux" | "android" | "ios";
  arch: string;
  mobile: boolean;
  chainId: number;
  rpc: string;
  defaultApi: string;
  development: boolean;
  /** Started with --selftest: run the packaging self-test and report. */
  selftest: boolean;
  /** Started only to answer an install check (close when done on desktop). */
  launchedForPing: boolean;
}

export interface LinkView {
  action: "sign" | "revoke" | "restore" | "ping" | "grants";
  api: string;
  official: boolean;
}

export type KeySource =
  | { kind: "keystore"; path?: string; json?: string; password: string }
  | { kind: "privateKey"; secret: string };

export interface KeyView {
  address: string;
  source: "keystore" | "privateKey";
  derivationPath: string | null;
}

/** How a remembered key is unlocked: its password (desktop) or biometrics (phones). */
export type VaultMethod = "password" | "biometric";

export interface RememberedView {
  address: string;
  method: VaultMethod;
}

export interface VaultView {
  /** How a key would be remembered here; null on a phone without biometrics. */
  method: VaultMethod | null;
  /** "face", "fingerprint" or "" (phones). */
  biometry: string;
  remembered: RememberedView | null;
}

/** The system biometric prompt's texts (phones). */
export interface BiometricPrompt {
  title: string;
  subtitle: string;
  cancel: string;
}

export interface SessionView {
  kind: "grant" | "revoke" | "restore" | "bundle" | "topup";
  confirmWord: string;
  /** English text (as the command line prints it). */
  summary: string;
  /** The same summary as data: rendered in the selected language. */
  summaryData: Summary;
  editor: EditorPlan | null;
  /** Another platform's contract the account is connected to: signing replaces
   * it only after the owner ticks the box (sent as `replaceForeign`). */
  foreignDelegation?: string | null;
  /** A restore of an account already connected: nothing to sign. */
  nothingToSign?: boolean;
}

export interface SignResult {
  txHash: string;
  block: number;
  reported: boolean;
  reportMessage: string;
  kind?: "grant" | "revoke" | "restore" | "bundle" | "topup";
  owner?: string;
  /** A bundle: each grant's transaction, in order, then each old grant's
   * revocation (`revoked`: the grant it revoked). */
  items?: { txHash: string; block: number; reported: boolean; revoked?: string }[];
}

/** One account checked for another platform's delegation. */
export interface WatchEntry {
  address: string;
  /** "ours": connected to Anubis Automation; "lost": another platform took it (or it has no connection). */
  state: "ours" | "lost";
  /** When lost: the contract it is connected to now, or "". */
  target: string;
  checked: number;
}

export interface WatchView {
  enabled: boolean;
  /** Checked in the background while the app is closed (phones). */
  background: boolean;
  entries: WatchEntry[];
  /** Auto top-ups the last check saw (DAI wei), told once. */
  topUps?: { address: string; amount: string }[];
}

export interface GrantRow {
  grantId: string;
  kind: string;
  status: string;
  key: string;
  keyOrigin: string;
  bot: string;
  /** "none", "unknown", "deleted", "running" or "stopped". */
  botState: string;
  botScript: string;
  botId: string;
  validUntil: number | null;
  remainingCalls: number | null;
  revocable: boolean;
  active: boolean;
  /** "helix", "none" or "other": the account's code when it was read. */
  delegation: string;
  /** "otherDelegation" when a stored grant cannot be revoked here, else "". */
  notRevocableReason: string;
}

export interface Listing {
  owner: string;
  rows: GrantRow[];
  scanComplete: boolean;
  scanPercent: number;
  truncated: boolean;
  /** The website's cached copy while it re-reads the chain (statuses may be a
   * few seconds old); the page reads the list again shortly. Revocation never
   * relies on it (the revocation call is read fresh). */
  refreshing?: boolean;
}

export interface Pending {
  count: number;
  summaries: string[];
  summaryData: Summary[];
}

export interface RevokeOutcome {
  done: number;
  total: number;
  cancelled: boolean;
  listing: Listing;
  lines: Msg[];
}

export interface SetupView {
  os: AppInfo["os"];
  mobile: boolean;
  handler: string | null;
  command: string | null;
  canRegister: boolean;
  canInstallCli: boolean;
  cliPlaces: string[];
  firstRun: boolean;
}

export interface PingView {
  version: string;
  os: string;
  arch: string;
  api: string;
}

/** A refusal or error from a command. */
export interface CommandError {
  kind: "refused" | "error" | "customize" | "busy" | "cancelled" | "nokey";
  /** English text. */
  message: string;
  /** What the page shows (translated by its code). */
  msg?: Msg;
}

export interface LogEvent {
  scope: "request" | "grants";
  line: string;
  msg?: Msg;
}

/** A message without a code of its own (shown as a headline of its kind and the text). */
export function plainMsg(code: string, text: string): Msg {
  return { code, params: {}, text };
}

/** The message of a command error (older shapes carry only the text). */
export function errorMsg(error: CommandError): Msg {
  return error.msg ?? plainMsg(error.kind === "error" ? "io" : "plan", error.message);
}

export interface Transport {
  invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  listen<T>(event: string, handler: (payload: T) => void): Promise<() => void>;
}

let transport: Transport | null = null;

/** Use another transport (tests, browser preview). */
export function setTransport(value: Transport | null): void {
  transport = value;
}

async function tauriTransport(): Promise<Transport> {
  const [{ invoke }, { listen }] = await Promise.all([import("@tauri-apps/api/core"), import("@tauri-apps/api/event")]);
  return {
    invoke: (command, args) => invoke(command, args),
    listen: async (event, handler) => listen(event, (message) => handler(message.payload as never)),
  };
}

async function current(): Promise<Transport> {
  if (!transport) transport = await tauriTransport();
  return transport;
}

/** Normalise anything a command threw into a CommandError. */
export function asError(error: unknown): CommandError {
  if (error && typeof error === "object" && "kind" in error && "message" in error) return error as CommandError;
  const message = error instanceof Error ? error.message : String(error);
  return { kind: "error", message, msg: plainMsg("io", message) };
}

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await (await current()).invoke<T>(command, args);
  } catch (error) {
    throw asError(error);
  }
}

export async function on<T>(event: string, handler: (payload: T) => void): Promise<() => void> {
  return (await current()).listen<T>(event, handler);
}

export const api = {
  appInfo: () => call<AppInfo>("app_info"),
  initialLink: () => call<string | null>("initial_link"),
  openLink: (url: string) => call<LinkView>("open_link", { url }),
  closeRequest: () => call<void>("close_request"),
  loadKey: (source: KeySource) => call<KeyView>("load_key", { source }),
  keyStatus: () => call<KeyView | null>("key_status"),
  forgetKey: () => call<void>("forget_key"),
  /** What this device offers for "remember this key" and what it remembers. */
  vaultStatus: () => call<VaultView>("vault_status"),
  /** Remember the loaded key (desktop: a new password, or null for a keystore; phones: biometrics). */
  rememberKey: (password: string | null, prompt: BiometricPrompt) => call<RememberedView>("remember_key", { password, prompt }),
  /** Unlock the remembered key with its password (desktop) or the device's biometrics (phones). */
  unlockRemembered: (password: string | null, prompt: BiometricPrompt) => call<KeyView>("unlock_remembered", { password, prompt }),
  forgetRemembered: () => call<void>("forget_remembered"),
  prepareRequest: () => call<SessionView>("prepare_request"),
  customize: (request: CustomizeRequest | Record<string, never>) => call<SessionView>("customize", { request }),
  /** Sign the verified plan: after the typed word, or (`biometric`, phones) after `confirmBiometric`. */
  // language: the website's alerts pushed to this device use it (bots.app_push).
  sign: (word: string, replaceForeign = false, biometric = false) => call<SignResult>("sign", { word, replaceForeign, biometric, language: getLanguage() }),
  /** Stop the signing in progress at its next step (false: nothing is being signed). */
  cancelSign: () => call<boolean>("cancel_sign"),
  /** An account's auto top-up (null: never added). */
  topUpStatus: (owner?: string) => call<TopUpStatusView | null>("top_up_status", { owner }),
  /** The owner's own change of the auto top-up limits, ready to sign. */
  topUpEdit: (edit: TopUpEditView) => call<SessionView>("top_up_edit", { edit }),
  /** Phones: the system biometric prompt that stands in for the typed word of the next signature. */
  confirmBiometric: (prompt: BiometricPrompt) => call<void>("confirm_biometric", { prompt }),
  /** The accounts checked for another platform's delegation. */
  watchStatus: () => call<WatchView>("watch_status"),
  /** Read the watched accounts' delegation now (start, focus, foreground). */
  watchCheck: () => call<WatchView>("watch_check"),
  watchSetEnabled: (enabled: boolean) => call<WatchView>("watch_set_enabled", { enabled }),
  watchRemove: (address: string) => call<WatchView>("watch_remove", { address }),
  /** The background notification's texts in the page's language ({address} is filled in). */
  watchTexts: (title: string, body: string, topUpTitle: string, topUpBody: string) =>
    call<void>("watch_texts", { title, body, topUpTitle, topUpBody }),
  /** Ask for permission to notify (phones); true when allowed. */
  watchPermission: () => call<boolean>("watch_permission"),
  /** Open the website's My bots page in the browser. */
  openDashboard: () => call<void>("open_dashboard"),
  grantsLoad: () => call<Listing>("grants_load"),
  grantsPrepare: (grantIds: string[] | null) => call<Pending>("grants_prepare", { grantIds }),
  grantsConfirm: (word: string, biometric = false) => call<RevokeOutcome>("grants_confirm", { word, biometric }),
  grantsCancel: () => call<void>("grants_cancel"),
  setupStatus: () => call<SetupView>("setup_status"),
  registerLinks: () => call<Msg>("register_links"),
  installCli: () => call<Msg>("install_cli"),
  markFirstRun: () => call<void>("mark_first_run"),
  ping: (url: string) => call<PingView>("ping", { url }),
  touch: () => call<void>("touch"),
  selftestDone: (ok: boolean, detail: string) => call<void>("selftest_done", { ok, detail }),
  /** The window title in the selected language. */
  setTitle: (title: string) => call<void>("set_title", { title }),
  quit: () => call<void>("quit"),
};
