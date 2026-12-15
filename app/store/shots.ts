// The app's real page for the store screenshots (store/shots.mjs drives it):
// the phone's backend is the page tests' scripted fake (tests/fixtures.ts),
// so every screen shows sample data and nothing is fetched, signed or sent.
// Query: ?lang=<language>&os=ios|android&theme=dark|light[&bio=face|fingerprint]
import "../src/style.css";
import { setTransport } from "../src/api";
import { closeRequest, handleUrl, openSettings, start, store } from "../src/app";
import { LANGUAGES, initLanguage, setLanguage, type Language } from "../src/i18n";
import { applyTheme, type Theme } from "../src/theme";
import { Shell } from "../src/views/shell";
import type { RuleSummary, SessionView } from "../src/api";
import { FakeBackend, OWNER, bundleSession, sliderSession } from "../tests/fixtures";

const params = new URLSearchParams(location.search);
const os = params.get("os") === "android" ? "android" : "ios";
const backend = new FakeBackend();
const info = backend.answers.app_info;
backend.answers.app_info = () => ({ ...(info({}) as object), version: "0.9.2", os, arch: "arm64", mobile: true });
backend.answers.setup_status = () => ({ os, mobile: true, handler: "", command: null, canRegister: false, canInstallCli: false, cliPlaces: [], firstRun: false });
// ?bio=fingerprint: an iPhone with Touch ID (iPhone Duo), shown as the app shows it there.
const biometry = params.get("bio") ?? (os === "ios" ? "face" : "fingerprint");
backend.vault = { method: "biometric", biometry, remembered: { address: OWNER, method: "biometric" } };
backend.watch = { enabled: true, background: true, entries: [{ address: OWNER, state: "ours", target: "", checked: Math.floor(Date.now() / 1000) - 120 }] };

// Sample plans (dates follow today): a Burn claim bot's grant, or the bot
// board's bundle of several bots signed at once.
const now = Math.floor(Date.now() / 1000);
const day = 86400;
const claim = (index: number, target: string, name: string): RuleSummary => ({
  index, kind: 18, method: "claim", target, targetName: name, spender: null, spenderName: "", swap: null, floor: null, counted: true,
  activationDai: null, deadlineSeconds: null, paysOwner: false, unit: "calls", decimals: 0, maxPerCall: "1", maxPerDay: "24",
});
function burnPlan(): SessionView {
  const view = sliderSession(now, now + 90 * day, 4320, [], 3653);
  const grant = { ...view.summaryData.grant!, botScript: "origin-burn-claim", botId: "3f9c2a71-5e0b-4d1c-9a8e-6b2f1c7d4e90", validAfter: now, rules: [
    claim(1, "0x11b10C9827c5B7071E96fcAa143B4e6E86b17c69", "Burn Bond"),
    claim(2, "0x3f403751975e1EB06d95901f7FF246513444E71F", "Burn Fixed"),
  ] };
  return { ...view, summaryData: { ...view.summaryData, balance: "86.4 DAI", grant }, editor: { ...view.editor!, rules: [
    { index: 0, kind: 18, method: "claim", targetName: "Burn Bond", counted: true, unit: "calls", decimals: 0, maxPerCall: "1", maxPerDay: "24" },
    { index: 1, kind: 18, method: "claim", targetName: "Burn Fixed", counted: true, unit: "calls", decimals: 0, maxPerCall: "1", maxPerDay: "24" },
  ] } };
}
const plan = params.get("plan") === "bundle"
  ? () => { const view = bundleSession(now, now + 180 * day, ["origin-burn-claim", "lgns-power", "origin-new-turbo"]); view.summaryData.balance = "86.4 DAI"; return view; }
  : burnPlan;
backend.answers.grants_load = () => {
  const row = (grantId: string, script: string, name: string, number: string, days: number, calls: number) => ({
    grantId, kind: "policy", status: days > 0 ? "active" : "expired", key: "0x70f6c48e3afc7e499ff2329d698474fd293626bc", keyOrigin: "hosted",
    bot: `${name} #${number}${days > 0 ? " (running)" : ""}`, botState: days > 0 ? "running" : "", botScript: script, botId: number,
    validUntil: now + days * day, remainingCalls: calls, revocable: days > 0, active: days > 0, delegation: "helix", notRevocableReason: "",
  });
  return { owner: OWNER.toLowerCase(), scanComplete: true, scanPercent: 100, truncated: false, rows: [
    row("0x" + "a1".repeat(32), "origin-burn-claim", "origin-burn-claim", "120", 90, 4180),
    row("0x" + "b2".repeat(32), "lgns-power", "lgns-power", "106", 180, 52),
    row("0x" + "c3".repeat(32), "origin-new-turbo", "origin-new-turbo", "121", -3, 0),
  ] };
};
backend.answers.prepare_request = () => plan();
backend.answers.customize = () => plan();
setTransport(backend);

applyTheme((params.get("theme") as Theme) ?? "dark");
initLanguage();
const language = params.get("lang") as Language | null;
if (language && (LANGUAGES as readonly string[]).includes(language)) setLanguage(language);
const shell = new Shell();
document.getElementById("app")!.replaceChildren(shell.root);
await start();

// The driver (store/shots.mjs) reaches the app through this object.
Object.assign(window, { shots: { backend, store, handleUrl, openSettings, closeRequest } });
document.body.dataset.shots = "ready";
