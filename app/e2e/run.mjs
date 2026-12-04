// End-to-end test of the built desktop app on Linux: the real binary (built
// with the dev-constants feature) in WebKitGTK under Xvfb, driven through
// tauri-driver + WebKitWebDriver (W3C WebDriver), against the fake website
// and chain of the signer test fakes (tests/py, served by
// e2e/fake_server.py).
//
//   1. The app starts with an anubisauto://sign plan code (as the OS would
//      start it): it fills New grant and the plan is verified before any key
//      is loaded (Sign disabled); load a private key in Key and remember it
//      with a new password, edit calls/caps/expiry, apply (the website
//      re-plans, the app re-verifies), type AUTHORIZE, sign.
//   1b. A second plan code is pasted: the "how long" slider moves to 30 days
//      and the website re-plans it (the call count follows the days).
//   2. A second instance is started with a legacy awakehelix://grants plan
//      code (clicked while the app runs): single-instance hands it to the
//      running window, which brings Grant management into view and asks for
//      the key; unlock the remembered key with its password: the grants load,
//      revoke one, revoke all.
//   2b. Another platform takes the account (its delegation): the restore plan
//      code is pasted, the plain warning and its box gate Sign, RESTORE signs
//      one type-4 self-call that delegates the account to Anubis Automation's
//      Diamond again.
//   3. Settings, languages, theme, phone width.
//   The fake server's state is checked after each part (transactions,
//   reports, customize requests, revoke confirmations). Screenshots go to
//   $E2E_OUT (default ./test-results).
//
// Usage: node e2e/run.mjs <app binary> <fakes python>   (run by build/scripts/test.sh)
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const [app, python] = process.argv.slice(2).map((item) => resolve(item));
if (!app || !python) throw new Error("usage: node e2e/run.mjs <app binary> <python with eth-account>");
const out = resolve(process.env.E2E_OUT || "test-results");
mkdirSync(out, { recursive: true });
const children = [];
const stop = () => children.forEach((child) => child.kill("SIGTERM"));
process.on("exit", stop);

function start(command, args, options = {}) {
  const child = spawn(command, args, { stdio: ["ignore", "pipe", "pipe"], ...options });
  children.push(child);
  child.stderr.on("data", (data) => process.env.E2E_VERBOSE && process.stderr.write(`[${command}] ${data}`));
  return child;
}

// ---------------------------------------------------------------- fake world
const configFile = join(out, "fake-config.json");
rmSync(configFile, { force: true }); // never read a previous run's config
start(python, ["-I", resolve("e2e/fake_server.py"), configFile]);
for (let i = 0; i < 300 && !existsSync(configFile); i++) await sleep(100);
await sleep(200); // the file is written in one call; give it a moment to be complete
const fake = JSON.parse(readFileSync(configFile, "utf8"));
const state = async () => (await fetch(`${fake.api}/__state`)).json();
console.log(`fake website + RPC at ${fake.api}`);

// The remembered key of this app (desktop: the app data folder); start without one.
const rememberedFile = join(process.env.XDG_DATA_HOME || join(homedir(), ".local/share"), "com.sivilization.anubisauto.signer", "remembered-key.json");
rmSync(rememberedFile, { force: true });

const env = {
  ...process.env,
  AWAKE_HELIX_SIGNER_DEV_CONSTANTS: fake.constants,
  AWAKE_HELIX_SIGNER_RPC: fake.rpc,
  AWAKE_HELIX_SIGNER_API: fake.api,
};

// ------------------------------------------------------------------ webdriver
const driverPort = 4444;
start("tauri-driver", ["--port", String(driverPort)], { env });
const base = `http://127.0.0.1:${driverPort}`;
async function wd(method, path, body) {
  const response = await fetch(base + path, {
    method,
    headers: { "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const json = await response.json();
  if (!response.ok || json.value?.error) throw new Error(`${method} ${path}: ${JSON.stringify(json.value ?? json)}`);
  return json.value;
}
for (let i = 0; i < 50; i++) {
  try {
    await fetch(`${base}/status`);
    break;
  } catch {
    await sleep(200);
  }
}
const signLink = `anubisauto://sign?plan=${fake.signToken}&api=${encodeURIComponent(fake.api)}`;
const session = await wd("POST", "/session", {
  capabilities: { alwaysMatch: { "tauri:options": { application: app, args: [signLink] } } },
});
const id = session.sessionId;
const s = (path) => `/session/${id}${path}`;

const ELEMENT = "element-6066-11e4-a52f-4a8a2e9e66b6";
async function find(testid, timeout = 20000) {
  const until = Date.now() + timeout;
  for (;;) {
    try {
      const found = await wd("POST", s("/element"), { using: "css selector", value: `[data-testid="${testid}"]` });
      const handle = found[ELEMENT] ?? Object.values(found)[0];
      if (!handle) throw new Error(`no element ${testid}`);
      return handle;
    } catch (error) {
      if (Date.now() > until) throw error;
      await sleep(200);
    }
  }
}
// The page re-renders often: an element found a moment ago may be replaced; find it again.
async function text(testid) {
  for (let attempt = 0; ; attempt++) {
    try {
      // Rendered text: a soft line wrap may come back as a line break; compare words.
      return (await wd("GET", s(`/element/${await find(testid)}/text`))).replace(/\s+/g, " ").trim();
    } catch (error) {
      if (attempt >= 5 || !String(error.message).includes("stale element")) throw error;
      await sleep(100);
    }
  }
}
const click = async (testid) => wd("POST", s(`/element/${await find(testid)}/click`), {});
async function type(testid, value) {
  const element = await find(testid);
  await wd("POST", s(`/element/${element}/clear`), {});
  await wd("POST", s(`/element/${element}/value`), { text: value });
}
const script = (body, args = []) => wd("POST", s("/execute/sync"), { script: body, args });
async function waitFor(what, check, timeout = 60000) {
  const until = Date.now() + timeout;
  let last;
  for (;;) {
    try {
      last = await check();
      if (last) return last;
    } catch (error) {
      last = error.message;
    }
    if (Date.now() > until) {
      await shot(`timeout-${what.replace(/\W+/g, "-")}`);
      throw new Error(`timed out waiting for ${what} (last: ${String(last).slice(0, 400)})`);
    }
    await sleep(300);
  }
}
async function shot(name) {
  const png = await wd("GET", s("/screenshot"));
  writeFileSync(join(out, `${name}.png`), Buffer.from(png, "base64"));
}
const status = () => text("status");
// Switch the page's language as the user does (the select in the header).
const setLanguage = (language) =>
  script(`const select = document.querySelector('[data-testid=language]'); select.value = arguments[0]; select.dispatchEvent(new Event('change'));`, [language]);
// What a few screens must say in the languages the screenshots are taken in.
// `editCalls`: the call limit's name in the plan's detail list; `calls`: the grants list's column.
const LOCALIZED = {
  "zh-Hant": { editCalls: "執行次數上限", calls: "可執行次數", summary: "可執行次數：總共最多 256 次 Bot 操作", refused: "可執行次數必須介於", grants: "授權管理", settings: "設定" },
  ja: { editCalls: "実行回数の上限", calls: "実行可能回数", summary: "実行可能回数：Bot の操作は合計 256 回まで", refused: "実行可能回数は", grants: "権限の管理", settings: "設定" },
  es: { editCalls: "Límite de operaciones", calls: "Operaciones permitidas", summary: "Operaciones permitidas: como máximo 256 operaciones del bot en total", refused: "Las operaciones permitidas deben estar entre", grants: "Gestión de permisos", settings: "Ajustes" },
};
const SHOT_LANGUAGES = Object.keys(LOCALIZED);
// The folded blocks (What you allow, What the bot may do, Details, the former
// editor, Technical details): open them to read or type in them.
const unfold = () => script("document.querySelectorAll('details.section').forEach((section) => { section.open = true; })");

function assert(condition, message) {
  if (!condition) throw new Error(`assertion failed: ${message}`);
  console.log(`  ok - ${message}`);
}

try {
  // ------------------------------------------------------------ 1. authorize
  console.log("1. anubisauto://sign plan code -> verified without a key -> key -> edit -> authorize");
  await waitFor("the plan in New grant", async () => (await text("request-heading")) === "Authorize a hosted bot");
  assert((await script("return document.querySelector('[data-testid=plan-code]').value")).includes(fake.signToken), "the plan code fills the field");
  assert((await text("origin")).includes(new URL(fake.api).host), "the window names the plan's website");
  assert((await text("origin")).includes("NOT the official site"), "and warns it is not the official one");
  await waitFor("the plan verified before any key", async () => {
    await unfold();
    return (await text("plain-summary")).includes(fake.owner);
  });
  assert((await script("return document.querySelector('[data-testid=key-loaded]').hidden")) === true, "no key is loaded yet");
  assert(!(await wd("GET", s(`/element/${await find("sign")}/enabled`))), "Sign is disabled without a key");
  await shot("0-plan-before-key");
  await click("key-source-privateKey");
  await type("key-private", fake.privateKey);
  // Remember this key with a new password (the real backend exports an encrypted keystore).
  await click("key-remember");
  await type("key-new-password", "e2e remembered password");
  await type("key-repeat-password", "e2e remembered password");
  await click("key-load");
  await waitFor("the loaded key", async () => (await text("key-address")).includes(fake.owner));
  await unfold();
  const summary = await waitFor("the verified summary", async () => {
    const value = await text("summary");
    return value.includes(fake.owner) && value;
  });
  assert(summary.includes("at most 256 bot operations"), "summary decoded from the calldata (256 calls)");
  assert((await script("return document.querySelector('[data-testid=key-private]').value")) === "", "the private key field was cleared");
  assert((await text("key-address")).includes(fake.owner), "the key box shows the loaded address");
  assert(await waitFor("the key remembered", async () => (await text("notice")).includes("now remembered")), "the key is remembered");
  const saved = readFileSync(rememberedFile, "utf8");
  assert(JSON.parse(saved).method === "password" && JSON.parse(saved).address.toLowerCase() === fake.owner.toLowerCase(), "the remembered key file names the account");
  assert(!saved.toLowerCase().includes(fake.privateKey.toLowerCase().replace(/^0x/, "")) && !saved.includes("e2e remembered password"), "it holds neither the key nor the password");
  await shot("1-verified");

  // The same verified request in other languages: the summary is rendered from
  // the verified data, the editor and a website refusal follow the switch.
  await type("edit-calls", "99999");
  await click("edit-apply");
  await waitFor("the website's refusal", async () => (await text("edit-error")).includes("between"));
  for (const language of SHOT_LANGUAGES) {
    await setLanguage(language);
    const words = LOCALIZED[language];
    await waitFor(`the ${language} summary`, async () => (await text("summary")).includes(words.summary));
    // The editor's fieldset holds the time zone <datalist>, whose options WebKitWebDriver's
    // "get element text" cannot handle (no enclosing <select>): read the field's label instead.
    const callsLabel = await script("return document.querySelector('[data-testid=edit-calls]').closest('label').querySelector('.field-label').textContent");
    assert(callsLabel === words.editCalls, `${language}: the plan's details name "${words.editCalls}"`);
    assert((await text("edit-calls-help")).length > 20, `${language}: the calls help is shown`);
    assert((await text("edit-error")).includes(words.refused), `${language}: the website's refusal is translated by its code`);
    assert(!(await text("summary")).includes("bot operations"), `${language}: no English left in the summary`);
    await script("document.querySelector('[data-testid=request-heading]').scrollIntoView()");
    await shot(`i18n-${language}-request`);
    await script("document.querySelector('[data-testid=summary]').scrollIntoView()");
    await shot(`i18n-${language}-summary`);
  }
  await setLanguage("en");
  await unfold();
  await click("edit-defaults");
  // The summary said 256 before too: wait until the re-plan is verified and the editor is enabled again.
  await waitFor("the default plan again", async () =>
    script("const calls = document.querySelector('[data-testid=edit-calls]'); return !calls.disabled && calls.value === '256' && !document.querySelector('[data-testid=edit-error]').textContent;"),
  );
  assert((await text("summary")).includes("at most 256 bot operations"), "back to the website's default plan");

  await type("edit-calls", "200");
  await type("edit-call-0", "15");
  await type("edit-day-0", "30");
  await type("confirm-word", "AUTHORIZE");
  assert(!(await wd("GET", s(`/element/${await find("sign")}/enabled`))), "Sign is disabled while edits are not applied");
  await click("edit-apply");
  await waitFor("the re-verified summary", async () => (await text("summary")).includes("at most 200 bot operations"));
  assert((await text("summary")).includes("15 DAI per call"), "the new cap is in the verified summary");
  await shot("2-edited");
  await type("confirm-word", "AUTHORIZE");
  await click("sign");
  const result = await waitFor("the transaction", async () => {
    const value = await text("result");
    return value.startsWith("Done") && value;
  });
  assert(/block \d+/.test(result) && result.includes("The website was notified."), `signed and reported: ${result.slice(0, 90)}…`);
  await shot("3-signed");
  let world = await state();
  assert(world.sent.length === 1, "one transaction reached the chain");
  assert(world.reports.length === 1 && world.reports[0][0] === fake.signToken, "the website got the report");
  // The refused edit (99999), the defaults ({}) and the signed edit (200).
  assert(world.customized.length === 3 && world.customized[0].remainingCalls === 99999, "the website got the refused edit");
  assert(world.customized.at(-1).remainingCalls === 200, "the website got the edit");
  assert((await script("return document.querySelector('[data-testid=key-loaded]').hidden")) === true, "the key was wiped after signing");
  await click("done-close");

  // ------------------------------------------------------ 1b. how long (slider)
  console.log("1b. a pasted plan code -> the how-long slider -> 30 days -> the website re-plans the calls");
  const sliderToken = (await (await fetch(`${fake.api}/__plan`, { method: "POST" })).json()).token;
  await type("plan-code", `anubisauto://sign?plan=${sliderToken}&api=${encodeURIComponent(fake.api)}`);
  await click("plan-open");
  await waitFor("the slider plan verified", async () => (await text("duration-days")) === "Authorize for 7 days");
  assert((await text("duration-until")).startsWith("The bot can run on its own until"), "the slider says until when the bot runs");
  assert((await text("duration-runs")) === "It runs about 14 times in this period", "and about how often");
  // The slider first; What you allow, What the bot may do and Details under it, folded (a new plan starts as the owner left them).
  const layout = await script(`
    const ids = ['duration', 'fold-allowed', 'fold-rules', 'fold-details'];
    const step = document.querySelector('[data-testid=duration]').parentElement;
    return { order: ids.map((id) => [...step.children].indexOf(document.querySelector('[data-testid=' + id + ']'))), open: ids.slice(1).map((id) => document.querySelector('[data-testid=' + id + ']').open) };`);
  assert(layout.order.every((index, i) => index >= 0 && (i === 0 || index > layout.order[i - 1])) && layout.open.every((open) => !open), `slider on top, the rest folded ${JSON.stringify(layout)}`);
  const sliderRange = await script("const s = document.querySelector('[data-testid=duration-slider]'); return [s.min, s.max, s.value]");
  assert(sliderRange[0] === "1" && ["89", "90"].includes(sliderRange[1]) && sliderRange[2] === "7", `whole days from the website's range ${JSON.stringify(sliderRange)}`);
  await script("const s = document.querySelector('[data-testid=duration-slider]'); s.value = '30'; s.dispatchEvent(new Event('input'))");
  assert((await text("duration-days")) === "Authorize for 30 days", "the days follow the slider at once");
  await waitFor("the re-planned 30 days", async () => (await text("summary")).includes("at most 124 bot operations"));
  const sliderEdit = (await state()).customized.at(-1);
  assert(typeof sliderEdit.validUntil === "number" && !("remainingCalls" in sliderEdit), "the slider sent the expiry and left the calls to the website");
  assert((await text("duration-runs")) === "It runs about 60 times in this period", "the estimate follows the days");
  await setLanguage("zh-Hant");
  await waitFor("the zh-Hant slider", async () => (await text("duration-days")) === "授權 30 天");
  await script("document.querySelector('[data-testid=duration]').scrollIntoView()");
  await shot("1b-slider-zh-Hant");
  // A phone: the slider and one detail per line, nothing wider than the screen.
  const wide = await wd("GET", s("/window/rect"));
  await wd("POST", s("/window/rect"), { width: 390, height: 844 });
  await sleep(500);
  const narrow = await script(`
    const width = document.documentElement.clientWidth;
    const block = document.querySelector('[data-testid=duration]');
    const over = [...block.querySelectorAll('*')].filter((element) => element.getClientRects().length && element.getBoundingClientRect().right > width + 1)
      .map((element) => element.tagName + '.' + element.className + '#' + (element.getAttribute('data-testid') || ''));
    return { scroll: document.documentElement.scrollWidth, width, over: over.slice(0, 8) };`);
  assert(narrow.scroll <= narrow.width + 1 && narrow.over.length === 0, `the slider block fits a 390 px phone ${JSON.stringify(narrow)}`);
  await unfold();
  await script("document.querySelector('[data-testid=details]').scrollIntoView()");
  await shot("1b-slider-phone-zh-Hant");
  await wd("POST", s("/window/rect"), { width: wide.width, height: wide.height });
  await sleep(300);
  await setLanguage("en");
  await click("request-close");

  // ------------------------------------------------------------ 2. my grants
  console.log("2. second instance with a legacy awakehelix://grants plan code -> remembered key -> grants load -> revoke one -> revoke all");
  const second = spawn(app, [`awakehelix://grants?api=${encodeURIComponent(fake.api)}`], { env, stdio: "ignore" });
  const code = await new Promise((done) => second.on("exit", done));
  assert(code === 0, "the second instance handed the link over and exited");
  await waitFor("grant management asking for the key", async () => (await status()).includes("Load your key"));
  assert((await script("return document.querySelector('[data-testid=page-grants]').contains(document.querySelector('[data-testid=status]'))")) === true, "said in Grant management");
  assert((await script("return document.querySelector('[data-testid=key-remembered]').hidden")) === false, "the remembered key is offered");
  await type("key-remembered-password", "wrong password");
  await click("key-load");
  await waitFor("the wrong password refused", async () => (await status()).includes("password"));
  await type("key-remembered-password", "e2e remembered password");
  await click("key-load");
  await waitFor("the grant list", async () => (await status()).includes("4 grant(s) on"));
  const rows = await script("return [...document.querySelectorAll('[data-testid=grant-row]')].map((row) => row.dataset.grant + ' ' + row.className)");
  assert(rows.length === 4, `four grants listed (${rows.map((row) => row.split(" ").pop()).join(", ")})`);
  await shot("4-grants");
  for (const language of SHOT_LANGUAGES) {
    await setLanguage(language);
    await waitFor(`the ${language} grants page`, async () => (await text("grants-heading")) === LOCALIZED[language].grants);
    const column = await script("return document.querySelector('[data-testid=grants-calls-help] strong').textContent");
    assert(column === LOCALIZED[language].calls, `${language}: the grants list names "${LOCALIZED[language].calls}"`);
    await shot(`i18n-${language}-grants`);
  }
  await setLanguage("en");
  await click(`grant-select-${fake.grants[0]}`);
  await click("grants-revoke-selected");
  await waitFor("the verified revocation", async () => (await text("grants-confirm-step")).includes("type REVOKE"));
  await type("grants-word", "REVOKE");
  await click("grants-confirm");
  await waitFor("the revocation", async () => (await status()) === "Revoked 1 of 1 grant(s).");
  assert(
    (await script(`return document.querySelector('[data-grant="${fake.grants[0]}"]').className`)).includes("status-revoked"),
    "the revoked grant shows as revoked",
  );
  await click("grants-revoke-all");
  await waitFor("the verified revocations", async () => (await text("grants-confirm-step")).includes("type REVOKE"));
  await type("grants-word", "REVOKE");
  await click("grants-confirm");
  await waitFor("revoke all", async () => (await status()) === "Revoked 1 of 1 grant(s).");
  await shot("5-revoked");
  world = await state();
  assert(world.confirmations.length === 2, "the website confirmed both revocations");
  const left = world.policy[fake.owner.toLowerCase()] ?? [];
  assert(!left.includes(fake.grants[0]) && !left.includes(fake.grants[1]), "both active grants are gone from the chain");
  assert(left.includes(fake.grants[2]) && left.length === 2, "left on chain: the expired grant and the one authorized in part 1");

  // ------------------------------------- 2b. another platform took the account
  console.log("2b. another platform takes the account -> restore plan code pasted -> warning and box -> RESTORE");
  const takeover = await (await fetch(`${fake.api}/__takeover`, { method: "POST" })).json();
  await type("plan-code", `anubisauto://restore?plan=${takeover.token}&api=${encodeURIComponent(fake.api)}`);
  await click("plan-open");
  await waitFor("the restore request", async () => (await text("request-heading")) === "Restore Anubis Automation's connection");
  await waitFor("the restore verified", async () => {
    await unfold();
    return (await text("plain-summary")).includes(fake.owner);
  });
  assert((await text("request-lead")).includes("so your bots stopped"), "it says why the bots stopped");
  assert((await text("foreign")).includes("This account is being used by another platform"), "the plain warning about the other platform");
  assert((await text("foreign-body")).includes("0xd313…852a"), "naming its contract by its short address");
  const enabled = async (testid) => wd("GET", s(`/element/${await find(testid)}/enabled`));
  await type("confirm-word", "RESTORE");
  assert(!(await enabled("sign")), "Sign stays disabled until the box is ticked");
  await click("foreign-confirm");
  await waitFor("Sign enabled by the box", () => enabled("sign"));
  await shot("5b-restore");
  await click("sign");
  const restored = await waitFor("the restore transaction", async () => {
    const value = await text("result");
    return value.startsWith("Done") && value;
  });
  assert(restored.includes("The website was notified."), "restored and reported");
  assert((await text("done-restored")).includes("connected to Anubis Automation again"), "the done screen says the bots run again");
  world = await state();
  const sent = world.sent.at(-1);
  const v2 = "0xa37ebf54868c76b52a35741859d9835609d48695";
  assert(sent.type === 4 && sent.authorities.length === 1 && sent.authorities[0].address === v2, "one type-4 self-call authorizing the version 2 Diamond");
  assert(world.code[fake.owner.toLowerCase()] === `0xef0100${v2.slice(2)}`, "the account is delegated to Anubis Automation again");
  assert(world.reports.some(([token]) => token === takeover.token), "the website got the restore report");
  await click("done-close");

  // ------------------------------------------------- 3. settings, languages, theme
  await click("settings-open");
  assert((await text("settings-remembered")).toLowerCase().includes(fake.owner.toLowerCase()), "settings names the remembered key");
  for (const language of SHOT_LANGUAGES) {
    await setLanguage(language);
    await waitFor(`the ${language} settings`, async () => (await text("settings-title")) === LOCALIZED[language].settings);
    await shot(`i18n-${language}-settings`);
  }
  await setLanguage("en");
  await click("settings-close");
  await script("document.querySelector('[data-testid=language]').value = 'zh-Hant'; document.querySelector('[data-testid=language]').dispatchEvent(new Event('change'))");
  assert((await text("grants-heading")) === "授權管理", "language switch (zh-Hant)");
  await script("document.querySelector('[data-testid=theme]').value = 'dark'; document.querySelector('[data-testid=theme]').dispatchEvent(new Event('change'))");
  assert((await script("return document.documentElement.getAttribute('data-theme')")) === "dark", "theme switch (dark)");
  await shot("6-zh-Hant-dark");
  // Phone width: one column, the grant table becomes cards.
  await wd("POST", s("/window/rect"), { width: 390, height: 844 });
  await sleep(500);
  const overflow = await script(`
    const width = document.documentElement.clientWidth;
    const name = (element) => element.tagName + "." + element.className + "#" + (element.getAttribute("data-testid") || "");
    const wide = [...document.querySelectorAll("body *")]
      .filter((element) => element.getClientRects().length && (element.getBoundingClientRect().right > width + 1 || element.scrollWidth > element.clientWidth + 1))
      .map((element) => name(element) + " right=" + Math.round(element.getBoundingClientRect().right) + " sw=" + element.scrollWidth + " cw=" + element.clientWidth);
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    const texts = [];
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const range = document.createRange();
      range.selectNodeContents(node);
      const rect = range.getBoundingClientRect();
      if (rect.width && rect.right > width + 1) texts.push(name(node.parentElement) + " " + Math.round(rect.right) + " " + node.textContent.slice(0, 30));
    }
    return { scroll: document.documentElement.scrollWidth, body: document.body.scrollWidth, width, wide: wide.slice(0, 10), texts: texts.slice(0, 6) };`);
  assert(overflow.scroll <= overflow.width + 1, `no horizontal scrolling at 390 px ${JSON.stringify(overflow)}`);
  await shot("7-phone-width-grants");
  await script("window.scrollTo(0, 0)");
  await shot("8-phone-width-top");
  console.log("e2e ok");
} finally {
  await wd("DELETE", s("")).catch(() => undefined);
  stop();
}
process.exit(0);
