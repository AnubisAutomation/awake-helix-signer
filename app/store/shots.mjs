// Store screenshots of the app's real page (store/shots.html) with sample
// data, every scene in every language, at the stores' sizes.
//
//   node store/shots.mjs <base url of store/dist> <output dir> ios|duo-outer|duo-inner|android [languages...]
//
// iOS: WebKit at 440 x 956 CSS px x 3 = 1320 x 2868 (App Store iPhone 6.9").
// iPhone Duo: outer display 466 x 678 x 3 = 1398 x 2034, inner display
// 669 x 951 x 3 = 2007 x 2853 (App Store iPhone Duo sizes); it has Touch ID.
// Run these on a Mac: WebKit there draws with Apple's system fonts, as the phone does.
// Android: Chromium at 360 x 800 x 3 = 1080 x 2400 (Google Play phone, 9:20).
// Needs playwright-core 1.63 and its browsers (npx playwright install webkit chromium).
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { chromium, webkit } from "playwright-core";

const [base, out, platform = "ios", ...wanted] = process.argv.slice(2);
const DEVICES = {
  ios: { engine: webkit, viewport: { width: 440, height: 956 }, os: "ios", bio: "face" },
  "duo-outer": { engine: webkit, viewport: { width: 466, height: 678 }, os: "ios", bio: "fingerprint" },
  "duo-inner": { engine: webkit, viewport: { width: 669, height: 951 }, os: "ios", bio: "fingerprint" },
  android: { engine: chromium, viewport: { width: 360, height: 800 }, os: "android", bio: "fingerprint" },
};
const DEVICE = DEVICES[platform];
if (!base || !out || !DEVICE) throw new Error(`usage: node store/shots.mjs <base url> <output dir> ${Object.keys(DEVICES).join("|")} [languages...]`);
const LANGUAGES = wanted.length ? wanted : ["zh-Hant", "zh-Hans", "en", "ja", "ko", "es"];
const PLAN = `anubisauto://sign?plan=${"I".repeat(32)}`;
// Noto Sans CJK variant per language (Android's own fallback fonts).
const CJK = { "zh-Hant": "TC", "zh-Hans": "SC", ja: "JP", ko: "KR" };

/** Put an element near the top of the screen. */
async function top(page, testid, margin = 16) {
  await page.evaluate(([id, gap]) => {
    const element = document.querySelector(`[data-testid="${id}"]`);
    element.scrollIntoView({ block: "start" });
    window.scrollBy(0, -gap);
  }, [testid, margin]);
  await page.waitForTimeout(250);
}

async function unlock(page) {
  await page.click('[data-testid="key-load"]');
  await page.waitForSelector('[data-testid="key-loaded"]');
}

async function openPlan(page) {
  await page.evaluate((plan) => window.shots.handleUrl(plan), PLAN);
  await page.waitForFunction(() => ["verified", "ready"].includes(window.shots.store.request.phase));
}

async function fold(page, name) {
  const details = page.locator(`[data-testid="fold-${name}"]`);
  if (!(await details.evaluate((element) => element.open))) await details.locator("summary").click();
}

// Each scene starts on a fresh page with its sample plan (store/shots.ts
// `plan`); `shoot` leaves it where the picture is taken.
const SCENES = [
  ["1-bundle", "bundle", async (page) => { await unlock(page); await openPlan(page); await top(page, "origin", 20); }],
  ["2-allowed", "burn", async (page) => { await unlock(page); await openPlan(page); await fold(page, "allowed"); await fold(page, "rules"); await top(page, "origin", 20); }],
  ["3-duration", "burn", async (page) => { await unlock(page); await openPlan(page); await top(page, "duration", 24); }],
  ["4-done", "burn", async (page) => {
    await unlock(page); await openPlan(page);
    await page.click('[data-testid="sign-biometric"]');
    await page.waitForSelector('[data-testid="done"]');
    await top(page, "done", 160);
  }],
  ["5-grants", "burn", async (page) => {
    await unlock(page);
    await page.evaluate(() => window.shots.handleUrl("anubisauto://grants"));
    await page.waitForSelector('[data-testid="grants-table"]');
    await top(page, "page-grants", 24);
  }],
  ["6-watch", "burn", async (page) => {
    await page.click('[data-testid="settings-open"]');
    await page.waitForSelector('[data-testid="settings-watch"]');
    await page.evaluate(() => document.querySelector('[data-testid="settings-watch"]').scrollIntoView({ block: "start" }));
    await page.waitForTimeout(250);
  }],
];

const browser = await DEVICE.engine.launch();
let failures = 0;
for (const language of LANGUAGES) {
  const dir = join(out, platform, language);
  mkdirSync(dir, { recursive: true });
  for (const [name, plan, shoot] of SCENES) {
    const context = await browser.newContext({ viewport: DEVICE.viewport, deviceScaleFactor: 3, isMobile: DEVICE.os === "android", hasTouch: true, locale: language });
    const page = await context.newPage();
    page.on("pageerror", (error) => console.error(`${language} ${name}: ${error.message}`));
    try {
      await page.goto(`${base}/shots.html?lang=${language}&os=${DEVICE.os}&bio=${DEVICE.bio}&theme=dark&plan=${plan}`);
      await page.waitForSelector("body[data-shots=ready]");
      // Android draws system-ui with Roboto and Noto Sans CJK for the language; a
      // desktop Chromium would fall back to whatever sans-serif font it has.
      if (DEVICE.os === "android") await page.addStyleTag({ content: `body { font-family: Roboto, "Noto Sans CJK ${CJK[language] ?? "TC"}", sans-serif; }` });
      await shoot(page);
      await page.screenshot({ path: join(dir, `${name}.png`) });
      console.log(`${platform} ${language} ${name}`);
    } catch (error) {
      failures += 1;
      console.error(`${platform} ${language} ${name} failed: ${error.message.split("\n")[0]}`);
    } finally {
      await context.close();
    }
  }
}
await browser.close();
process.exit(failures ? 1 : 0);
