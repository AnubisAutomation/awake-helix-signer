// The app's state and actions. Views render `store` and call these actions;
// every decision about what is safe to sign happens in the backend and the
// core library, this only sequences the commands and shows their results.
import { api, errorMsg, on, plainMsg, type AppInfo, type BiometricPrompt, type CommandError, type KeySource, type KeyView, type LinkView, type LogEvent, type Msg, type PingView, type SessionView, type SetupView, type VaultView, type WatchView, type TopUpStatusView, type TopUpEditView } from "./api";
import { buildRequest, EditError, fieldsOf, isDirty, LOCAL, type CustomizeRequest, type Fields } from "./editor";
import { autoCalls, durationOf, durationRequest, DURATION_DEBOUNCE_MS, untilOf, type DurationWindow } from "./duration";
import { classify, firstLink, tokenLink } from "./links";
import {
  grantsBusy,
  grantsReducer,
  initialGrants,
  initialRequest,
  pollReason,
  requestBusy,
  requestReducer,
  foreignOf,
  selectedRows,
  wordMatches,
  wouldDiscard,
  type GrantsEvent,
  type GrantsState,
  type Note,
  type RequestEvent,
  type RequestState,
} from "./machines";
import { confirmDialog } from "./dom";
import { en } from "./i18n/en";
import { onLanguage, t } from "./i18n";
import { msgNote, type LogEntry } from "./views/common";

/** The window's three sections (top to bottom), and "app" for the rest
 * (settings, install check): where a status line is shown. */
export type Area = "key" | "plan" | "grants" | "app";
export type KeyKind = KeySource["kind"];

export interface KeyForm {
  source: KeyKind;
  /** Desktop keystore path. */
  path: string;
  /** Mobile keystore text (encrypted JSON). */
  json: string;
  fileName: string;
  /** "Remember this key on this device" is ticked. */
  remember: boolean;
  /** Use the remembered key (false: the user chose another key). */
  useRemembered: boolean;
}

export interface PingState {
  phase: "sending" | "linked" | "failed";
  api: string;
  result?: PingView;
  message?: Msg;
  countdown?: number;
}

export interface Store {
  info: AppInfo | null;
  settingsOpen: boolean;
  /** The plan code field (filled by a link from the website, a paste or a QR code). */
  planCode: string;
  /** The camera is scanning a QR code (phones). */
  scanning: boolean;
  /** The website asked for grant management: load the grants once the key is loaded. */
  grantsWanted: boolean;
  /** A section to bring into view (a counter so the same one can be asked again). */
  focus: { area: Area; serial: number } | null;
  /** The remembered key and what this device offers (null until read). */
  vault: VaultView | null;
  link: LinkView | null;
  key: KeyView | null;
  keyBusy: boolean;
  /** Cancel was pressed while signing: the signing stops at its next step. */
  signCancelling: boolean;
  /** The loaded (or last shown) account's auto top-up; null hides its section. */
  topUp: TopUpStatusView | null;
  /** The Auto top-up section is preparing a change. */
  topUpBusy: boolean;
  /** Auto top-ups the account check saw, shown until closed. */
  topUpNotices: { address: string; amount: string }[];
  keyForm: KeyForm;
  request: RequestState;
  grants: GrantsState;
  editor: {
    fields: Fields | null;
    zone: string;
    error: Note | null;
    refused: CustomizeRequest | null;
    /** When the verified plan arrived (device seconds): the website's clock moves on from its `bounds.now`. */
    receivedAt: number;
    /** The owner set the call count by hand: it no longer follows the days. */
    callsManual: boolean;
    /** That count was above the maximum for the days chosen and was lowered to it. */
    callsClamped: number | null;
  };
  /** The "how long" slider: the days chosen and not yet in a verified plan (null: the plan's), and
   * whether a re-plan is waiting or running (Sign waits for it). */
  duration: { days: number | null; pending: boolean };
  logs: { request: LogEntry[]; grants: LogEntry[] };
  status: Note | null;
  /** The section the status line belongs to. */
  statusArea: Area;
  /** A note in the key section (whether the key was remembered). */
  notice: Note | null;
  setup: SetupView | null;
  ping: PingState | null;
  /** The owner ticked "remove the other platform's connection" for the verified plan. */
  replaceForeign: boolean;
  /** The accounts checked for another platform's delegation (null until read). */
  watch: WatchView | null;
}

export const SCAN_POLL_MS = 5000;
/** Pause before reading the list again while the website refreshes it from the chain. */
export const REFRESH_POLL_MS = 3000;
export const PING_CLOSE_SECONDS = 5;

export const store: Store = {
  info: null,
  settingsOpen: false,
  planCode: "",
  scanning: false,
  grantsWanted: false,
  focus: null,
  vault: null,
  link: null,
  key: null,
  keyBusy: false,
  signCancelling: false,
  topUp: null,
  topUpBusy: false,
  topUpNotices: [],
  keyForm: { source: "keystore", path: "", json: "", fileName: "", remember: false, useRemembered: true },
  request: initialRequest,
  grants: initialGrants,
  editor: { fields: null, zone: LOCAL, error: null, refused: null, receivedAt: 0, callsManual: false, callsClamped: null },
  duration: { days: null, pending: false },
  logs: { request: [], grants: [] },
  status: null,
  statusArea: "app",
  notice: null,
  setup: null,
  ping: null,
  replaceForeign: false,
  watch: null,
};

type Listener = () => void;
const listeners = new Set<Listener>();
export function subscribe(listener: Listener): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}
export function changed(): void {
  listeners.forEach((listener) => listener());
}

/** Secret inputs are read from the DOM at use and cleared at once; they never enter `store`. */
export interface Typed {
  password: string;
  privateKey: string;
  /** The new password of a key being remembered (desktop, private key), twice. */
  newPassword: string;
  repeatPassword: string;
  /** The password of the remembered key (desktop). */
  rememberedPassword: string;
}
export interface SecretInputs {
  read(): Typed;
  clear(): void;
}
const NO_SECRETS: Typed = { password: "", privateKey: "", newPassword: "", repeatPassword: "", rememberedPassword: "" };
let secrets: SecretInputs = { read: () => ({ ...NO_SECRETS }), clear: () => {} };
export function useSecrets(value: SecretInputs): void {
  secrets = value;
}

function note(key: string, params?: Note["params"], tone?: Note["tone"]): Note {
  return { key, params, tone };
}

function errorNote(error: CommandError): Note {
  return note(error.kind === "error" ? "status.error" : "status.refused", { message: errorMsg(error) }, "error");
}

/** A refusal found here (not by the backend), shown with one of the page's own texts. */
export function uiError(key: keyof typeof en): CommandError {
  return { kind: "nokey", message: en[key], msg: { code: `ui:${key}`, params: {}, text: en[key] } };
}

/** Show a status line in a section. */
export function say(status: Note | null, area: Area): void {
  store.status = status;
  store.statusArea = area;
}

function focus(area: Area): void {
  store.focus = { area, serial: (store.focus?.serial ?? 0) + 1 };
}

function dispatchRequest(event: RequestEvent): void {
  const before = foreignOf(store.request);
  store.request = requestReducer(store.request, event);
  // The box is ticked for the connection shown: a new plan (or none) asks again.
  if (foreignOf(store.request) !== before || !("session" in store.request)) store.replaceForeign = false;
  if ("message" in store.request && store.request.message) say(store.request.message, "plan");
  changed();
}

function dispatchGrants(event: GrantsEvent): void {
  store.grants = grantsReducer(store.grants, event);
  if (store.grants.message) say(store.grants.message, "grants");
  changed();
}

export function openSettings(open: boolean): void {
  store.settingsOpen = open;
  if (open) {
    void refreshSetup();
    void refreshVault();
    void refreshWatch();
  }
  changed();
}

export function log(scope: "request" | "grants", entry: LogEntry): void {
  store.logs[scope] = [...store.logs[scope], entry].slice(-500);
  changed();
}

// ------------------------------------------------------------- plan codes

/** A plan code from the OS (a link from the website, a second instance), the
 * field or a QR code: a sign or revoke plan opens in New grant and is fetched
 * and verified at once (no key needed); a grant-management code brings Grant
 * management into view; an install check answers in an overlay. */
export async function handleUrl(url: string, options: { verify?: boolean } = {}): Promise<void> {
  const input = classify(url);
  if (input.kind === "invalid") {
    say(note(`link.invalid.${input.reason}`, {}, "error"), "plan");
    focus("plan");
    changed();
    return;
  }
  const target = input.kind === "token" ? tokenLink(input.token) : input.url;
  const action = input.kind === "token" ? "sign" : input.action;
  if (action === "ping") {
    await runPing(target);
    return;
  }
  if (action !== "grants") {
    if (requestBusy(store.request)) {
      say(note("request.busy", {}, "error"), "plan");
      changed();
      return;
    }
    if (wouldDiscard(store.request) && !(await confirmDialog(() => t("request.discard"), () => t("common.yes"), () => t("common.no")))) return;
  }
  try {
    const link = await api.openLink(target);
    store.link = link;
    if (link.action === "grants") {
      store.grantsWanted = true;
      focus("grants");
      if (store.key) await loadGrants();
      else {
        say(note("grants.needKey"), "grants");
        changed();
      }
      return;
    }
    store.planCode = url.trim();
    store.logs.request = [];
    resetEditor();
    focus("plan");
    dispatchRequest({ type: "open", link });
  } catch (error) {
    dispatchRequest({ type: "refusedLink", message: errorMsg(error as CommandError) });
    return;
  }
  // The selftest opens sample plan codes without fetching them.
  if (options.verify !== false) await verify();
}

/** The plan code field changed (typed or pasted; nothing is opened yet). */
export function setPlanCode(value: string): void {
  store.planCode = value;
}

/** Open what the plan code field holds. */
export async function openPlanCode(): Promise<void> {
  await handleUrl(store.planCode);
}

/** Phones: scan a plan code's QR code with the camera (the page turns
 * transparent over the camera; Cancel stops). */
export async function scanPlanCode(): Promise<void> {
  if (store.scanning) return;
  const scanner = await import("@tauri-apps/plugin-barcode-scanner");
  try {
    let permission = await scanner.checkPermissions();
    if (permission !== "granted") permission = await scanner.requestPermissions();
    if (permission !== "granted") {
      say(note("scan.denied", {}, "error"), "plan");
      changed();
      return;
    }
    store.scanning = true;
    changed();
    const result = await scanner.scan({ windowed: true, formats: [scanner.Format.QRCode] });
    store.scanning = false;
    changed();
    store.planCode = result.content.trim();
    await handleUrl(store.planCode);
  } catch (error) {
    const cancelled = /cancel/i.test(String((error as Error)?.message ?? error));
    if (!cancelled) say(note("scan.failed", { message: plainMsg("io", String((error as Error)?.message ?? error)) }, "error"), "plan");
  } finally {
    store.scanning = false;
    changed();
  }
}

export async function cancelScan(): Promise<void> {
  const scanner = await import("@tauri-apps/plugin-barcode-scanner");
  await scanner.cancel().catch(() => undefined);
  store.scanning = false;
  changed();
}

/** Close the plan in New grant (and empty the field). */
export async function closeRequest(): Promise<void> {
  if (requestBusy(store.request)) return;
  await api.closeRequest().catch(() => undefined);
  resetEditor();
  store.planCode = "";
  dispatchRequest({ type: "close" });
  if (store.statusArea === "plan") say(null, "plan");
  changed();
}

// -------------------------------------------------------------------- key

export function keySource(): KeySource {
  const form = store.keyForm;
  const typed = secrets.read();
  if (form.source === "keystore") {
    if (!form.path && !form.json) throw uiError("key.needFile");
    return form.path
      ? { kind: "keystore", path: form.path, password: typed.password }
      : { kind: "keystore", json: form.json, password: typed.password };
  }
  // No mnemonic (recovery phrase): the app signs with one account's key, it is not a wallet app (2026-12-04).
  if (!typed.privateKey.trim()) throw uiError("key.needSecret");
  return { kind: "privateKey", secret: typed.privateKey };
}

/** The system prompt's texts (phones): unlocking or remembering a key, or confirming a signature. */
export function biometricPrompt(action: "unlock" | "remember" | "sign", word = ""): BiometricPrompt {
  const title = action === "sign" ? t("bio.sign", { word }) : t(action === "unlock" ? "bio.unlock" : "bio.remember");
  return { title, subtitle: t("app.title"), cancel: t("common.cancel") };
}

/** Phones with a fingerprint or Face ID set up: a signature can be confirmed with it instead of the typed word. */
export function biometricSigning(): boolean {
  return !!store.info?.mobile && store.vault?.method === "biometric";
}

/** The button that signs with biometrics, named after the device's kind. */
export function biometricSignKey(): string {
  const kind = store.vault?.biometry;
  return kind === "face" ? "sign.bio.face" : kind === "fingerprint" ? "sign.bio.fingerprint" : "sign.bio.any";
}

/** The system prompt for confirming a signature; false (and said) when it was cancelled or refused. */
async function confirmedByBiometrics(word: string, scope: "plan" | "grants"): Promise<boolean> {
  try {
    await api.confirmBiometric(biometricPrompt("sign", word));
    return true;
  } catch (error) {
    say(errorNote(error as CommandError), scope);
    changed();
    return false;
  }
}

/** Whether the key form uses the remembered key. */
export function usingRemembered(): boolean {
  return !!store.vault?.remembered && store.keyForm.useRemembered;
}

/** Whether a newly typed key will be remembered (the box is ticked and this device can). */
export function rememberRequested(): boolean {
  return store.keyForm.remember && !usingRemembered() && !!store.vault?.method;
}

/** Whether remembering the typed key needs a new password (desktop, not a keystore). */
export function rememberNeedsPassword(): boolean {
  return rememberRequested() && store.vault?.method === "password" && store.keyForm.source !== "keystore";
}

/** Load the key (Key section): from the form, or the remembered key. Once
 * loaded, a verified plan can be signed and the grants can be managed. */
export async function loadKey(): Promise<void> {
  if (store.key || store.keyBusy) return;
  try {
    await unlock("request");
  } catch (error) {
    say(errorNote(error as CommandError), "key");
    changed();
    return;
  }
  say(null, "key");
  changed();
  void refreshTopUp();
  if (store.grantsWanted) await loadGrants();
}

// ------------------------------------------------------------ auto top-up

/** Read the auto top-up of the loaded account (or the one last shown). */
export async function refreshTopUp(): Promise<void> {
  const owner = store.key?.address ?? store.topUp?.owner;
  if (!owner) return;
  store.topUp = await api.topUpStatus(owner).catch(() => store.topUp);
  changed();
}

/** DAI typed by the owner ("12.5") as wei, or null when it is not an amount. */
export function daiToWei(text: string): string | null {
  const match = /^\s*(\d{1,24})(?:[.,](\d{0,18}))?\s*$/.exec(text);
  if (!match) return null;
  return (BigInt(match[1]) * 10n ** 18n + BigInt((match[2] ?? "").padEnd(18, "0") || "0")).toString();
}

/** Wei as the DAI an input shows ("12.5"; no grouping). */
export function weiToDai(wei: string): string {
  const value = /^\d+$/.test(wei) ? BigInt(wei) : 0n;
  const whole = value / 10n ** 18n;
  const fraction = (value % 10n ** 18n).toString().padStart(18, "0").replace(/0+$/, "");
  return fraction ? `${whole}.${fraction}` : `${whole}`;
}

/** The owner's own change in the Auto top-up section: checked against the
 * chain, then shown above like a plan, to sign with AUTHORIZE. */
export async function editTopUp(values: { remaining: string; dailyCap: string; weeklyCap: string; threshold: string; amount: string }): Promise<boolean> {
  if (!store.key) {
    say(note("topup.needKey", {}, "error"), "plan");
    changed();
    return false;
  }
  if (requestBusy(store.request) || store.topUpBusy) return false;
  const edit: Record<string, string> = {};
  for (const [field, text] of Object.entries(values)) {
    const wei = daiToWei(text);
    if (wei === null) {
      say(note("topup.badAmount", {}, "error"), "plan");
      changed();
      return false;
    }
    edit[field] = wei;
  }
  store.topUpBusy = true;
  changed();
  try {
    const session = await api.topUpEdit(edit as unknown as TopUpEditView);
    resetEditor();
    dispatchRequest({ type: "local", session });
    say(note("topup.review"), "plan");
    focus("plan");
    return true;
  } catch (error) {
    say(errorNote(error as CommandError), "plan");
    return false;
  } finally {
    store.topUpBusy = false;
    changed();
  }
}

/** Whether the loaded key is the account of the verified plan (the core checks it again when it signs). */
export function keyMatchesPlan(): boolean {
  const state = store.request;
  if (!store.key || !("session" in state)) return true;
  return store.key.address.toLowerCase() === state.session.summaryData.owner.toLowerCase();
}

/** The loaded key, unlocking it from the form (or the remembered key) when needed. */
async function unlock(scope: "request" | "grants"): Promise<KeyView> {
  if (store.key) return store.key;
  // The secrets are read once and leave the page at once.
  const typed = secrets.read();
  if (usingRemembered()) {
    const method = store.vault!.remembered!.method;
    const password = method === "password" ? typed.rememberedPassword : null;
    secrets.clear();
    if (method === "password" && !password) throw uiError("key.needPassword");
    try {
      return await unlockWith(scope, () => api.unlockRemembered(password, biometricPrompt("unlock")));
    } catch (error) {
      // An invalidated remembered key is deleted by the backend: show the key form again.
      await refreshVault();
      throw error;
    }
  }
  let source: KeySource;
  try {
    source = keySource();
  } catch (error) {
    secrets.clear();
    throw error;
  }
  const remember = rememberRequested();
  let newPassword: string | null = null;
  if (rememberNeedsPassword()) {
    const problem = typed.newPassword.length < 8 ? "key.passwordShort" : typed.newPassword !== typed.repeatPassword ? "key.passwordMismatch" : null;
    if (problem) {
      secrets.clear();
      throw uiError(problem);
    }
    newPassword = typed.newPassword;
  }
  secrets.clear();
  const key = await unlockWith(scope, () => api.loadKey(source));
  if (remember) await rememberLoaded(scope, newPassword);
  return key;
}

async function unlockWith(scope: "request" | "grants", load: () => Promise<KeyView>): Promise<KeyView> {
  store.keyBusy = true;
  changed();
  try {
    const key = await load();
    store.key = key;
    log(scope, note("key.loaded", { address: key.address }));
    return key;
  } finally {
    store.keyBusy = false;
    changed();
  }
}

/** Remember the key just loaded; a failure is reported and the request goes on. */
async function rememberLoaded(scope: "request" | "grants", password: string | null): Promise<void> {
  store.keyBusy = true;
  changed();
  try {
    const remembered = await api.rememberKey(password, biometricPrompt("remember"));
    store.vault = { ...(store.vault ?? { method: remembered.method, biometry: "" }), remembered };
    store.keyForm.remember = false;
    store.keyForm.useRemembered = true;
    store.notice = note("key.rememberedNow", { address: remembered.address }, "ok");
    log(scope, store.notice);
  } catch (error) {
    store.notice = errorNote(error as CommandError);
    log(scope, store.notice);
  } finally {
    store.keyBusy = false;
    changed();
  }
}

/** Read what this device remembers (and offers). */
export async function refreshVault(): Promise<void> {
  store.vault = await api.vaultStatus().catch(() => null);
  if (!store.vault?.remembered) store.keyForm.useRemembered = true;
  changed();
}

/** Delete the remembered key after asking. */
export async function forgetRemembered(): Promise<void> {
  if (!(await confirmDialog(() => t("settings.forgetConfirm"), () => t("common.yes"), () => t("common.no")))) return;
  try {
    await api.forgetRemembered();
    say(note("settings.forgotten", {}, "ok"), "app");
  } catch (error) {
    say(errorNote(error as CommandError), "app");
  }
  await refreshVault();
}

/** Ask before wiping the key in memory. */
export async function confirmForgetKey(): Promise<void> {
  if (await confirmDialog(() => t("key.forgetConfirm"), () => t("common.yes"), () => t("common.no"))) await forgetKey();
}

/** Use the remembered key, or another one. */
export function chooseRemembered(use: boolean): void {
  store.keyForm.useRemembered = use;
  if (use) store.keyForm.remember = false;
  changed();
}

export async function syncKey(): Promise<void> {
  store.key = await api.keyStatus().catch(() => null);
  if (!store.key) {
    store.grants = grantsReducer(store.grants, { type: "forget" });
    store.request = requestReducer(store.request, { type: "keyForgotten" });
  }
  changed();
}

export async function forgetKey(): Promise<void> {
  await api.forgetKey().catch(() => undefined);
  store.key = null;
  secrets.clear();
  stopPolling();
  store.grants = grantsReducer(store.grants, { type: "forget" });
  say(note("key.forgotten"), "key");
  changed();
}

export function keyWiped(): void {
  store.key = null;
  stopPolling();
  store.grants = grantsReducer(store.grants, { type: "forget" });
  say(note("key.wiped"), "key");
  changed();
}

// ---------------------------------------------------------------- request

function resetEditor(): void {
  store.editor = { fields: null, zone: store.editor.zone, error: null, refused: null, receivedAt: 0, callsManual: false, callsClamped: null };
  stopDuration();
}

/** Load the editor fields of a verified session (before it is rendered). */
function showSession(session: SessionView): void {
  store.editor.fields = session.editor ? fieldsOf(session.editor, store.editor.zone) : null;
  store.editor.error = null;
  store.editor.receivedAt = Date.now() / 1000;
}

export async function verify(): Promise<void> {
  const state = store.request;
  if (state.phase !== "ready") return;
  dispatchRequest({ type: "verify" });
  say(note("status.working"), "plan");
  changed();
  try {
    // Fetched and verified without the key; the key is checked when it signs.
    const session = await api.prepareRequest();
    store.editor.refused = null;
    showSession(session);
    dispatchRequest({ type: "verified", session });
    log("request", { summary: session.summaryData });
    changed();
  } catch (error) {
    await requestFailed(error as CommandError);
  }
}

async function requestFailed(error: CommandError): Promise<void> {
  resetEditor();
  dispatchRequest({ type: "failed", message: errorMsg(error), kind: error.kind });
  log("request", errorNote(error));
  await syncKey();
}

export function editorChanged(fields: Fields): void {
  store.editor.fields = fields;
  store.editor.error = null;
}

export function editorDirty(): boolean {
  const state = store.request;
  if (state.phase !== "verified" || !state.session.editor || !store.editor.fields) return false;
  return isDirty(state.session.editor, store.editor.fields);
}

/** Send the edited values to the website (via the backend) and verify the new plan. */
export async function applyEdit(): Promise<void> {
  const state = store.request;
  if (state.phase !== "verified" || !state.session.editor || !store.editor.fields || !editorDirty()) return;
  let request: CustomizeRequest;
  try {
    request = buildRequest(state.session.editor, store.editor.fields);
  } catch (error) {
    if (error instanceof EditError) {
      store.editor.error = note(error.key, error.params, "error");
      changed();
      return;
    }
    throw error;
  }
  // A call count the owner did not set follows the expiry: the website sets the recommended one.
  if (autoCalls(state.session.editor) && !store.editor.callsManual) delete request.remainingCalls;
  if (store.editor.refused && JSON.stringify(store.editor.refused) === JSON.stringify(request)) return;
  await customize(request);
}

export async function editorDefaults(): Promise<void> {
  if (store.request.phase !== "verified" || !store.request.session.editor) return;
  store.editor.callsManual = false;
  stopDuration();
  await customize({});
}

/** The owner typed a call count: it stops following the days. */
export function markCallsManual(): void {
  store.editor.callsClamped = null;
  if (store.editor.callsManual) return;
  store.editor.callsManual = true;
  changed();
}

/** "Use the recommended value": the call count follows the days again (the website re-plans it). */
export async function recommendedCalls(): Promise<void> {
  const state = store.request;
  if (state.phase !== "verified" || !state.session.editor) return;
  store.editor.callsManual = false;
  const plan = state.session.editor;
  await customize(durationRequest(plan, store.editor.fields, plan.validUntil, false));
}

// -------------------------------------------------------- how long (slider)

let durationTimer: ReturnType<typeof setTimeout> | null = null;
/** The slider moved while a re-plan was running: send the latest days when it ends. */
let durationQueued = false;
/** A slider re-plan is being sent (it handles a queued move itself). */
let durationRunning = false;

function stopDuration(): void {
  if (durationTimer) clearTimeout(durationTimer);
  durationTimer = null;
  durationQueued = false;
  store.duration = { days: null, pending: false };
}

/** The slider of the verified plan (null: no plan, or a website without the clock). */
export function durationWindow(): DurationWindow | null {
  const state = store.request;
  if (!("session" in state)) return null;
  return durationOf(state.session.editor, store.editor.receivedAt, Date.now() / 1000);
}

/** The slider moved: show the days at once, re-plan after a pause (Sign waits for it). */
export function setDuration(days: number): void {
  const phase = store.request.phase;
  if (phase !== "verified" && phase !== "applying") return;
  store.duration = { days, pending: true };
  if (durationTimer) clearTimeout(durationTimer);
  durationTimer = setTimeout(() => {
    durationTimer = null;
    void applyDuration();
  }, DURATION_DEBOUNCE_MS);
  changed();
}

/** Ask the website for the plan of the chosen days (the call count follows unless set by hand). */
async function applyDuration(): Promise<void> {
  const state = store.request;
  if (state.phase === "applying") {
    durationQueued = true;
    return;
  }
  durationRunning = true;
  try {
    await replanDuration();
  } finally {
    durationRunning = false;
  }
}

async function replanDuration(): Promise<void> {
  const state = store.request;
  const days = store.duration.days;
  const window = durationWindow();
  if (state.phase !== "verified" || days === null || !window || !state.session.editor) {
    stopDuration();
    changed();
    return;
  }
  const plan = state.session.editor;
  const until = untilOf(days, window);
  // A call count set by hand stays; above the new days' maximum it is lowered to it.
  if (until !== plan.validUntil) await customize(durationRequest(plan, store.editor.fields, until, store.editor.callsManual), true);
  if (durationTimer) return; // moved again: that pause sends it
  if (durationQueued) {
    durationQueued = false;
    await replanDuration();
    return;
  }
  // The verified plan has the days now (or the website refused them): the slider follows the plan.
  store.duration = { days: null, pending: false };
  changed();
}

/** The maximum a refused hand-set call count must come down to (the website's
 * bounds.calls answer), or null when the refusal is about something else. */
export function callsMaximum(error: CommandError, request: CustomizeRequest | Record<string, never>): number | null {
  const site = error.msg?.site;
  const asked = (request as CustomizeRequest).remainingCalls;
  if (error.kind !== "customize" || asked === undefined || error.msg?.code !== "website" || site?.code !== "bounds.calls") return null;
  const max = Number(site.params.max);
  return Number.isSafeInteger(max) && max > 0 && max < asked ? max : null;
}

/** Ask the website to re-plan; `clampCalls`: a hand-set call count above the
 * maximum for the new expiry is lowered to it (and the owner is told). */
async function customize(request: CustomizeRequest | Record<string, never>, clampCalls = false): Promise<void> {
  dispatchRequest({ type: "apply" });
  say(note("editor.applying"), "plan");
  changed();
  try {
    let session: SessionView;
    let clamped: number | null = null;
    try {
      session = await api.customize(request);
    } catch (error) {
      const max = clampCalls ? callsMaximum(error as CommandError, request) : null;
      if (max === null) throw error;
      clamped = max;
      session = await api.customize({ ...(request as CustomizeRequest), remainingCalls: max });
    }
    store.editor.refused = null;
    showSession(session);
    store.editor.callsClamped = clamped;
    dispatchRequest({ type: "applied", session });
    log("request", { summary: session.summaryData });
    changed();
  } catch (error) {
    const problem = error as CommandError;
    if (problem.kind === "customize") {
      store.editor.refused = "validUntil" in request ? (request as CustomizeRequest) : null;
      dispatchRequest({ type: "editRefused", message: errorMsg(problem) });
      store.editor.error = note("status.refused", { message: errorMsg(problem) }, "error");
      changed();
    } else {
      await requestFailed(problem);
    }
  } finally {
    // The slider moved during another re-plan (an edit, the defaults): send its days now.
    if (durationQueued && !durationRunning) {
      durationQueued = false;
      void applyDuration();
    }
  }
}

/** Tick (or untick) "remove the other platform's connection and use Anubis Automation". */
export function setReplaceForeign(value: boolean): void {
  store.replaceForeign = value;
  changed();
}

/** Sign the verified plan after the typed word, or (`biometric`, phones) after the system's biometric prompt. */
export async function sign(word: string, biometric = false): Promise<boolean> {
  const state = store.request;
  if (state.phase !== "verified" || editorDirty() || state.session.nothingToSign) return false;
  // What is signed is what is shown: wait for the re-plan of the chosen days.
  if (store.duration.pending) {
    say(note("duration.wait", {}, "error"), "plan");
    changed();
    return false;
  }
  if (!store.key) {
    say(note("sign.needKey", {}, "error"), "plan");
    focus("key");
    changed();
    return false;
  }
  if (!keyMatchesPlan()) {
    say(note("core.flow.wrongKey", { key: store.key.address, owner: state.session.summaryData.owner }, "error"), "plan");
    changed();
    return false;
  }
  if (!biometric && !wordMatches(word, state.session.confirmWord)) {
    say(note("sign.mustType", { word: state.session.confirmWord }, "error"), "plan");
    changed();
    return false;
  }
  const replaceForeign = !!state.session.foreignDelegation && store.replaceForeign;
  if (state.session.foreignDelegation && !replaceForeign) {
    say(note("foreign.mustConfirm", {}, "error"), "plan");
    changed();
    return false;
  }
  if (biometric) {
    const session = state.session;
    if (!(await confirmedByBiometrics(session.confirmWord, "plan"))) return false;
    // The plan may have changed while the prompt was up: sign only the one confirmed.
    if (store.request.phase !== "verified" || store.request.session !== session || editorDirty() || store.duration.pending) return false;
  }
  dispatchRequest({ type: "sign" });
  store.signCancelling = false;
  say(note("sign.signing"), "plan");
  changed();
  try {
    // The canonical word: the typed one may be full-width or lower case.
    const result = await api.sign(state.session.confirmWord, replaceForeign, biometric);
    dispatchRequest({ type: "signed", result });
    resetEditor();
    log("request", note("result.done", { tx: result.txHash, block: result.block }, "ok"));
    log("request", note(result.reported ? "result.reported" : "result.onChain"));
    say({ key: "result.done", params: { tx: result.txHash, block: result.block }, tone: "ok" }, "plan");
    await syncKey();
    // The backend now checks this account: show it, and on a phone ask once to notify.
    if (state.session.kind !== "revoke") await watchedAfterSigning();
    if (state.session.kind === "topup") void refreshTopUp();
    return true;
  } catch (error) {
    await requestFailed(error as CommandError);
    return false;
  } finally {
    store.signCancelling = false;
    changed();
  }
}

/** Cancel the signing in progress: it stops when its current step ends (before the
 * broadcast nothing is sent; after it the receipt is no longer awaited). */
export async function cancelSigning(): Promise<void> {
  if (store.request.phase !== "signing" || store.signCancelling) return;
  store.signCancelling = true;
  say(note("sign.cancelling"), "plan");
  changed();
  await api.cancelSign().catch(() => false);
}

// ----------------------------------------------------------------- grants

let pollTimer: ReturnType<typeof setTimeout> | null = null;
/** Reads made because the website sent its cached list (reset by a load). */
let refreshes = 0;

function stopPolling(): void {
  if (pollTimer) clearTimeout(pollTimer);
  pollTimer = null;
}

/** Read the list again later while the website scans the install history or
 * refreshes its cached copy; the list shown stays until the new one comes. */
function schedulePoll(fresh = false): void {
  stopPolling();
  if (fresh) refreshes = 0;
  const reason = pollReason(store.grants, refreshes);
  if (!reason) return;
  pollTimer = setTimeout(async () => {
    pollTimer = null;
    const now = pollReason(store.grants, refreshes);
    if (!now) return;
    if (now === "refresh") refreshes += 1;
    try {
      dispatchGrants({ type: "listed", listing: await api.grantsLoad(), quiet: true });
      schedulePoll();
    } catch (error) {
      log("grants", errorNote(error as CommandError));
    }
  }, reason === "scan" ? SCAN_POLL_MS : REFRESH_POLL_MS);
}

/** Grant management: list the account's grants (needs the loaded key). */
export async function loadGrants(): Promise<void> {
  if (grantsBusy(store.grants)) return;
  if (!store.key) {
    say(note("grants.needKey"), "grants");
    focus("key");
    changed();
    return;
  }
  store.grantsWanted = false;
  dispatchGrants({ type: "load" });
  try {
    dispatchGrants({ type: "listed", listing: await api.grantsLoad() });
    schedulePoll(true);
  } catch (error) {
    grantsFailed(error as CommandError);
    await syncKey();
  }
}

function grantsFailed(error: CommandError): void {
  log("grants", errorNote(error));
  dispatchGrants({ type: "failed", message: errorMsg(error), kind: error.kind });
}

export function toggleGrant(grantId: string): void {
  dispatchGrants({ type: "toggle", grantId });
}

export async function prepareRevoke(all: boolean): Promise<void> {
  const state = store.grants;
  const ids = all ? null : selectedRows(state).map((row) => row.grantId);
  if (ids && !ids.length) return;
  stopPolling();
  dispatchGrants({ type: "prepare" });
  try {
    const pending = await api.grantsPrepare(ids);
    pending.summaryData.forEach((summary) => log("grants", { summary }));
    dispatchGrants({ type: "prepared", pending });
    if (pending.count === 0) await loadGrants();
  } catch (error) {
    grantsFailed(error as CommandError);
  }
}

/** Revoke the chosen grants after the typed REVOKE, or (`biometric`, phones) after the system's biometric prompt. */
export async function confirmRevoke(word: string, biometric = false): Promise<boolean> {
  if (store.grants.phase !== "pending") return false;
  if (!biometric && !wordMatches(word, "REVOKE")) {
    say(note("grants.mustType", {}, "error"), "grants");
    changed();
    return false;
  }
  if (biometric && (!(await confirmedByBiometrics("REVOKE", "grants")) || store.grants.phase !== "pending")) return false;
  dispatchGrants({ type: "confirm" });
  try {
    const outcome = await api.grantsConfirm("REVOKE", biometric);
    outcome.lines.forEach((line) => log("grants", msgNote(line)));
    dispatchGrants({ type: "finished", outcome });
    log("grants", note(outcome.done < outcome.total ? "grants.finishedCancelled" : "grants.finished", { done: outcome.done, total: outcome.total }));
    schedulePoll(true);
    return true;
  } catch (error) {
    grantsFailed(error as CommandError);
    return false;
  }
}

export function grantsProgress(done: number, total: number): void {
  dispatchGrants({ type: "progress", done, total });
}

export async function cancelRevoke(): Promise<void> {
  const phase = store.grants.phase;
  if (phase !== "pending" && phase !== "revoking") return;
  await api.grantsCancel().catch(() => undefined);
  if (phase === "pending") log("grants", note("grants.cancelled"));
  dispatchGrants({ type: "cancel" });
}

// ------------------------------------------------------ watched accounts

/** Read again at most this often on focus / foreground. */
export const WATCH_CHECK_MS = 60_000;
let lastWatchCheck = 0;
const NOTIFY_ASKED = "anubisauto-signer.notify-asked";

/** Read the watch list (no chain reads). */
export async function refreshWatch(): Promise<void> {
  store.watch = await api.watchStatus().catch(() => store.watch);
  changed();
}

/** Read the watched accounts' connection now (start, focus, foreground); a
 * account another platform took shows a notice. */
export async function checkWatch(force = false): Promise<void> {
  const now = Date.now();
  if (!force && now - lastWatchCheck < WATCH_CHECK_MS) return;
  lastWatchCheck = now;
  store.watch = await api.watchCheck().catch(() => store.watch);
  // Each auto top-up the check saw (read on chain, not from the website): told once.
  const seen = store.watch?.topUps ?? [];
  if (seen.length) {
    store.topUpNotices = [...store.topUpNotices, ...seen];
    void refreshTopUp();
  }
  changed();
}

/** Close an auto top-up notice. */
export function dismissTopUp(index: number): void {
  store.topUpNotices = store.topUpNotices.filter((_, at) => at !== index);
  changed();
}

/** The accounts another platform took (connection changed), shown as notices. */
export function lostAccounts(): string[] {
  const watch = store.watch;
  if (!watch?.enabled) return [];
  return watch.entries.filter((entry) => entry.state === "lost").map((entry) => entry.address);
}

/** After a grant or restore: the account is checked from now on; a phone asks
 * once (here, not at start) whether the app may notify. */
async function watchedAfterSigning(): Promise<void> {
  await refreshWatch();
  if (!store.info?.mobile || !store.watch?.enabled) return;
  let asked = false;
  try {
    asked = localStorage.getItem(NOTIFY_ASKED) === "1";
  } catch {
    // Not remembered: ask again next time.
  }
  if (asked) return;
  await api.watchPermission().catch(() => false);
  try {
    localStorage.setItem(NOTIFY_ASKED, "1");
  } catch {
    // Not remembered.
  }
}

export async function setWatchEnabled(enabled: boolean): Promise<void> {
  try {
    store.watch = await api.watchSetEnabled(enabled);
    if (enabled && store.info?.mobile) await api.watchPermission().catch(() => false);
  } catch (error) {
    say(errorNote(error as CommandError), "app");
  }
  changed();
}

/** Stop checking an account (after asking). */
export async function stopWatching(address: string): Promise<void> {
  if (!(await confirmDialog(() => t("watch.stopConfirm", { address }), () => t("common.yes"), () => t("common.no")))) return;
  try {
    store.watch = await api.watchRemove(address);
  } catch (error) {
    say(errorNote(error as CommandError), "app");
  }
  changed();
}

/** Open the website's My bots page, where a taken account is reconnected. */
export async function openDashboard(): Promise<void> {
  try {
    await api.openDashboard();
  } catch (error) {
    say(errorNote(error as CommandError), "app");
    changed();
  }
}

/** The background notification's texts follow the page's language. */
function syncWatchTexts(): void {
  void api.watchTexts(t("watch.alertTitle"), t("watch.alertBody"), t("watch.topUpTitle"), t("watch.topUpBody")).catch(() => undefined);
}

// --------------------------------------------------------------- computer

export async function refreshSetup(): Promise<void> {
  try {
    store.setup = await api.setupStatus();
  } catch {
    store.setup = null;
  }
  changed();
}

export async function registerLinks(): Promise<void> {
  try {
    say(msgNote(await api.registerLinks(), "ok"), "app");
  } catch (error) {
    say(errorNote(error as CommandError), "app");
  }
  await refreshSetup();
}

export async function installCli(): Promise<void> {
  const places = store.setup?.cliPlaces.join(" / ") ?? "~/.local/bin";
  if (!(await confirmDialog(() => t("computer.installCliConfirm", { places }), () => t("common.yes"), () => t("common.no")))) return;
  try {
    say(msgNote(await api.installCli(), "ok"), "app");
  } catch (error) {
    say(errorNote(error as CommandError), "app");
  }
  await refreshSetup();
}

/** AppImage first run: offer to register links and the command once. */
export async function firstRun(): Promise<void> {
  await refreshSetup();
  if (!store.setup?.firstRun) return;
  await api.markFirstRun().catch(() => undefined);
  if (!(await confirmDialog(() => t("computer.firstRun"), () => t("common.yes"), () => t("common.no")))) return;
  await registerLinks();
  if (store.setup?.canInstallCli) {
    try {
      say(msgNote(await api.installCli(), "ok"), "app");
    } catch (error) {
      say(errorNote(error as CommandError), "app");
    }
    await refreshSetup();
  }
}

// ------------------------------------------------------------------- ping

export async function runPing(url: string): Promise<void> {
  const shown: PingState = { phase: "sending", api: "" };
  store.ping = shown;
  changed();
  try {
    const result = await api.ping(url);
    store.ping = { phase: "linked", api: result.api, result };
    changed();
    if (store.info?.launchedForPing && !store.info.mobile) countdown();
  } catch (error) {
    store.ping = { phase: "failed", api: "", message: errorMsg(error as CommandError) };
    changed();
  }
}

function countdown(): void {
  let remaining = PING_CLOSE_SECONDS;
  const tick = () => {
    if (!store.ping) return;
    if (remaining <= 0) {
      void api.quit();
      return;
    }
    store.ping = { ...store.ping, countdown: remaining };
    remaining -= 1;
    changed();
    setTimeout(tick, 1000);
  };
  tick();
}

export function closePing(): void {
  const launched = store.info?.launchedForPing && !store.info.mobile && store.ping?.phase === "linked";
  store.ping = null;
  changed();
  if (launched) void api.quit();
}

// ------------------------------------------------------------------- boot

let titleFollows = false;

/** The window title follows the selected language. */
function syncTitle(): void {
  if (store.info) void api.setTitle(`${t("app.title")} ${store.info.version}`).catch(() => undefined);
}

export async function start(): Promise<void> {
  store.info = await api.appInfo();
  syncTitle();
  if (!titleFollows) onLanguage(syncTitle);
  if (!titleFollows) onLanguage(syncWatchTexts);
  titleFollows = true;
  document.documentElement.dataset.os = store.info.os;
  await on<string>("signer://link", (url) => void handleUrl(url));
  await on<LogEvent>("signer://log", (event) => log(event.scope, msgNote(event.msg ?? plainMsg("log", event.line))));
  await on<{ done: number; total: number }>("signer://progress", (event) => grantsProgress(event.done, event.total));
  await on<null>("signer://key-wiped", () => keyWiped());
  await on<string[]>("deep-link://new-url", (urls) => {
    const url = firstLink(urls);
    if (url) void handleUrl(url);
  });
  await refreshVault();
  const initial = await api.initialLink().catch(() => null);
  if (initial) await handleUrl(initial);
  changed();
  if (!store.info.selftest) {
    // The watched accounts: checked now, and again when the window gets the
    // focus or the app comes back to the foreground.
    syncWatchTexts();
    void checkWatch(true);
    window.addEventListener("focus", () => void checkWatch());
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "visible") void checkWatch();
    });
  }
  if (!store.info.mobile && !store.info.selftest && !store.info.launchedForPing) void firstRun();
}
