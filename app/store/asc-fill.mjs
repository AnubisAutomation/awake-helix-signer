// Fill the App Store listing through the App Store Connect API: names, subtitles,
// texts, categories, screenshots, the build, review notes and the age rating.
// It never submits for review (asc-review.mjs does, when asked).
//
//   APPLE_API_KEY=<key id> APPLE_API_ISSUER=<issuer id> APPLE_API_KEY_PATH=<AuthKey_….p8> \
//     node store/asc-fill.mjs inspect|fill|screenshots <listing dir> <screenshots dir> [build number]
//
// The App Store version is the app's (package.json), started by "fill" when the last one is
// released; the build number defaults to its
// first build, <version code>.1 (as build/scripts/apple.sh numbers it, e.g. 0.9.3 -> 9003.1).
// <listing dir>: store/listing (<language>.json, its "appStore" part).
// <screenshots dir>: <folder>/<language>/<n>-<scene>.png, folders as in SETS (store/shots.mjs
// ios and duo-inner, saved as RGB). "screenshots" replaces only the screenshot sets
// (ASC_DISPLAYS=APP_IPHONE_DUO,… limits it to some; a name that is no set skips them).
// ASC_DEMO_ACCOUNT_FILE: the App Review demo account (see the review notes), never in the repository.
import { createHash } from "node:crypto";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { ApiError, api, findApp, iosVersions, versionState } from "./asc-api.mjs";

// The site's languages and App Store Connect's locales.
const LOCALES = { "zh-Hant": "zh-Hant", "zh-Hans": "zh-Hans", en: "en-US", ja: "ja", ko: "ko", es: "es-ES" };
// Screenshot sets and their folders: iPhone 6.9" (1320 x 2868) goes into the 6.7"/6.9" set;
// iPhone Duo has one set for both displays (outer 1398 x 2034, inner 2007 x 2853): the inner
// display's, which earn the "Made for iPhone Duo" badge.
const SETS = [["APP_IPHONE_67", "ios-iphone-6.9"], ["APP_IPHONE_DUO", "iphone-duo-inner"]];
const COPYRIGHT = "2026 SapculusLab";
const REVIEW_NOTES = `AnubisAutomation Script Signer is the signing tool of https://anubis.sivilization.com. It holds no funds and does not custody assets: it shows exactly what a hosted bot may do (contracts, limits, duration) and signs that limited permission with the user's own key, which never leaves the device. Grants can be revoked at any time in Grant management.

There are no user accounts and no login. The password and private key fields on the Key tab load the user's own signing key on this device; they are not account credentials, and nothing is sent anywhere.

To review with a key, use the demo account: its user name is the address of an empty test account made for App Review, and its password is that account's private key (it holds no funds and is used for nothing else). Open Key, choose Private key, paste the password into "Private key (0x...)" and tap Load. Grant management then shows the account's grants with "Load my grants" (it signs in to the website with a signature only, no password; this test account has none). Settings works without any key.

New grant signs a plan code that the website creates after a user connects a Web3 wallet and sets up a bot; a plan code is single-use and expires after 15 minutes, so the tab shows where to paste or scan one.

Export compliance: only exempt encryption (HTTPS and signatures).`;

// The app's version (package.json) and its version code (major * 1000000 + minor * 1000 + patch).
const APP_VERSION = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")).version;
const VERSION_CODE = APP_VERSION.split(".").map(Number).reduce((code, part, index) => code + part * [1_000_000, 1_000, 1][index], 0);
const [mode, listingDir, shotsDir, buildNumber = `${VERSION_CODE}.1`] = process.argv.slice(2);
if (!["inspect", "fill", "screenshots"].includes(mode) || !listingDir || !shotsDir) {
  throw new Error("usage: node store/asc-fill.mjs inspect|fill|screenshots <listing dir> <screenshots dir> [build number]");
}
const displays = process.env.ASC_DISPLAYS ? process.env.ASC_DISPLAYS.split(",") : SETS.map(([display]) => display);
const say = (text) => console.log(text);
const results = [];
/** Run one step; a failure is reported and the rest goes on. */
async function step(name, run) {
  try {
    const value = await run();
    const detail = typeof value === "string" ? value : "";
    results.push([name, "ok", detail ?? ""]);
    say(`ok    ${name}${detail ? `: ${detail}` : ""}`);
  } catch (error) {
    results.push([name, "FAILED", error.message]);
    say(`FAIL  ${name}: ${error.message}`);
  }
}

const listings = Object.fromEntries(Object.keys(LOCALES).map((language) =>
  [language, JSON.parse(readFileSync(join(listingDir, `${language}.json`), "utf8")).appStore]));

const app = await findApp();
say(`app ${app.id}: ${app.attributes.name} (primary locale ${app.attributes.primaryLocale})`);
const versions = await iosVersions(app);
let version = versions.find((item) => ["PREPARE_FOR_SUBMISSION", "DEVELOPER_REJECTED", "REJECTED", "METADATA_REJECTED"].includes(versionState(item)));
// After a release there is no version to edit: fill starts the next one, which Apple
// fills with the released version's texts and screenshots. Not while one is in review.
if (!version && mode === "fill" && versions.every((item) => ["READY_FOR_SALE", "REPLACED_WITH_NEW_VERSION", "REMOVED_FROM_SALE"].includes(versionState(item)))) {
  version = (await api("POST", "/v1/appStoreVersions", { data: { type: "appStoreVersions",
    attributes: { platform: "IOS", versionString: APP_VERSION, copyright: COPYRIGHT, releaseType: "MANUAL" },
    relationships: { app: { data: { type: "apps", id: app.id } } } } })).data;
  say(`started version ${APP_VERSION}`);
}
if (!version) throw new Error(`no editable iOS version (${versions.map((v) => `${v.attributes.versionString} ${versionState(v)}`).join(", ")}); a version in review is withdrawn with asc-review.mjs withdraw`);
say(`version ${version.id}: ${version.attributes.versionString} ${version.attributes.appStoreState}`);
// Read after the version is started: a new version brings its own editable app info.
const infos = (await api("GET", `/v1/apps/${app.id}/appInfos`)).data;
const info = infos.find((item) => ["PREPARE_FOR_SUBMISSION", "DEVELOPER_REJECTED", "REJECTED", "WAITING_FOR_REVIEW"].includes(item.attributes.state ?? item.attributes.appStoreState)) ?? infos[0];
say(`app info ${info.id}: ${info.attributes.state ?? info.attributes.appStoreState}`);
const builds = (await api("GET", `/v1/builds?filter[app]=${app.id}&filter[version]=${buildNumber}`)).data;
say(`build ${buildNumber}: ${builds.map((b) => `${b.id} ${b.attributes.processingState}`).join(", ") || "not found"}`);

if (mode === "inspect") {
  const infoLocs = (await api("GET", `/v1/appInfos/${info.id}/appInfoLocalizations`)).data;
  say(`app info locales: ${infoLocs.map((l) => `${l.attributes.locale} "${l.attributes.name}"`).join(", ")}`);
  const versionLocs = (await api("GET", `/v1/appStoreVersions/${version.id}/appStoreVersionLocalizations`)).data;
  say(`version locales: ${versionLocs.map((l) => l.attributes.locale).join(", ")}`);
  process.exit(0);
}

if (mode === "fill") {
  // 1. Categories.
  await step("categories Finance / Utilities", () => api("PATCH", `/v1/appInfos/${info.id}`, {
    data: { type: "appInfos", id: info.id, relationships: {
      primaryCategory: { data: { type: "appCategories", id: "FINANCE" } },
      secondaryCategory: { data: { type: "appCategories", id: "UTILITIES" } },
    } },
  }));

  // 2. Name, subtitle and privacy policy per locale.
  const infoLocs = (await api("GET", `/v1/appInfos/${info.id}/appInfoLocalizations`)).data;
  for (const [language, locale] of Object.entries(LOCALES)) {
    const text = listings[language];
    const attributes = { name: text.name, subtitle: text.subtitle, privacyPolicyUrl: text.privacyPolicyUrl };
    const existing = infoLocs.find((l) => l.attributes.locale === locale);
    await step(`app info ${locale}`, () => existing
      ? api("PATCH", `/v1/appInfoLocalizations/${existing.id}`, { data: { type: "appInfoLocalizations", id: existing.id, attributes } })
      : api("POST", "/v1/appInfoLocalizations", { data: { type: "appInfoLocalizations", attributes: { locale, ...attributes },
        relationships: { appInfo: { data: { type: "appInfos", id: info.id } } } } }));
  }

  // 3. The version: number, copyright, manual release, the build.
  await step(`version ${version.attributes.versionString} -> ${APP_VERSION}, copyright, manual release`, () => api("PATCH", `/v1/appStoreVersions/${version.id}`, {
    data: { type: "appStoreVersions", id: version.id, attributes: { versionString: APP_VERSION, copyright: COPYRIGHT, releaseType: "MANUAL" } },
  }));
  if (builds[0]) {
    await step(`build ${buildNumber}`, () => api("PATCH", `/v1/appStoreVersions/${version.id}/relationships/build`, { data: { type: "builds", id: builds[0].id } }));
  }

  // 4. Texts per locale ("What's New" is not editable on a first version: retried without it).
  const textLocs = (await api("GET", `/v1/appStoreVersions/${version.id}/appStoreVersionLocalizations`)).data;
  for (const [language, locale] of Object.entries(LOCALES)) {
    const text = listings[language];
    const full = { description: text.description, keywords: text.keywords, promotionalText: text.promotionalText,
      supportUrl: text.supportUrl, marketingUrl: text.marketingUrl, whatsNew: text.whatsNew };
    const existing = textLocs.find((l) => l.attributes.locale === locale);
    const send = (attributes) => existing
      ? api("PATCH", `/v1/appStoreVersionLocalizations/${existing.id}`, { data: { type: "appStoreVersionLocalizations", id: existing.id, attributes } })
      : api("POST", "/v1/appStoreVersionLocalizations", { data: { type: "appStoreVersionLocalizations", attributes: { locale, ...attributes },
        relationships: { appStoreVersion: { data: { type: "appStoreVersions", id: version.id } } } } });
    await step(`texts ${locale}`, async () => {
      try {
        await send(full);
        return "";
      } catch (error) {
        if (!(error instanceof ApiError) || !error.message.includes("whatsNew")) throw error;
        const { whatsNew: _skipped, ...rest } = full;
        await send(rest);
        return "without What's New (first version)";
      }
    });
  }
}
const versionLocs = (await api("GET", `/v1/appStoreVersions/${version.id}/appStoreVersionLocalizations`)).data;

// 5. Screenshots: each set (SETS) of each locale is replaced by its six files in order.
async function uploadScreenshot(setId, file) {
  const bytes = readFileSync(file);
  const fileName = file.split("/").pop();
  const created = (await api("POST", "/v1/appScreenshots", { data: { type: "appScreenshots",
    attributes: { fileName, fileSize: bytes.length },
    relationships: { appScreenshotSet: { data: { type: "appScreenshotSets", id: setId } } } } })).data;
  for (const operation of created.attributes.uploadOperations) {
    const headers = Object.fromEntries(operation.requestHeaders.map((h) => [h.name, h.value]));
    const response = await fetch(operation.url, { method: operation.method, headers,
      body: bytes.subarray(operation.offset, operation.offset + operation.length) });
    if (!response.ok) throw new Error(`upload of ${fileName}: ${response.status}`);
  }
  await api("PATCH", `/v1/appScreenshots/${created.id}`, { data: { type: "appScreenshots", id: created.id,
    attributes: { uploaded: true, sourceFileChecksum: createHash("md5").update(bytes).digest("hex") } } });
  return created.id;
}

const uploaded = [];
for (const [display, folder] of SETS.filter(([name]) => displays.includes(name))) {
  for (const [language, locale] of Object.entries(LOCALES)) {
    const localization = versionLocs.find((l) => l.attributes.locale === locale);
    if (!localization) { results.push([`${display} ${locale}`, "FAILED", "no localization"]); continue; }
    await step(`${display} ${locale}`, async () => {
      const dir = join(shotsDir, folder, language);
      const files = readdirSync(dir).filter((f) => /^\d-.*\.png$/.test(f)).sort().map((f) => join(dir, f));
      if (files.length !== 6) throw new Error(`${dir} has ${files.length} screenshots, not 6`);
      const sets = (await api("GET", `/v1/appStoreVersionLocalizations/${localization.id}/appScreenshotSets`)).data;
      let set = sets.find((s) => s.attributes.screenshotDisplayType === display);
      if (set) {
        for (const old of (await api("GET", `/v1/appScreenshotSets/${set.id}/appScreenshots`)).data) await api("DELETE", `/v1/appScreenshots/${old.id}`);
      } else {
        set = (await api("POST", "/v1/appScreenshotSets", { data: { type: "appScreenshotSets", attributes: { screenshotDisplayType: display },
          relationships: { appStoreVersionLocalization: { data: { type: "appStoreVersionLocalizations", id: localization.id } } } } })).data;
      }
      for (const file of files) uploaded.push([`${display} ${locale}`, file.split("/").pop(), await uploadScreenshot(set.id, file), statSync(file).size]);
      return `${files.length} uploaded`;
    });
  }
}
// Apple checks each file after the upload: wait for every one to be COMPLETE (or FAILED).
if (uploaded.length) {
  await step("screenshots processed", async () => {
    const pending = new Map(uploaded.map(([locale, name, id]) => [id, `${locale}/${name}`]));
    const failed = [];
    for (let round = 0; round < 40 && pending.size; round += 1) {
      await new Promise((resolve) => setTimeout(resolve, 6000));
      for (const [id, label] of [...pending]) {
        const state = (await api("GET", `/v1/appScreenshots/${id}`)).data.attributes.assetDeliveryState;
        if (state?.state === "COMPLETE") pending.delete(id);
        else if (state?.state === "FAILED") { pending.delete(id); failed.push(`${label}: ${(state.errors ?? []).map((e) => e.description ?? e.code).join("; ")}`); }
      }
    }
    if (failed.length || pending.size) throw new Error([...failed, ...[...pending.values()].map((l) => `${l}: still processing`)].join(" | "));
    return `${uploaded.length} complete`;
  });
}

if (mode === "fill") {
  // 6. Review notes (the contact person is left to the owner).
  await step("review notes", async () => {
    // The demo account (ASC_DEMO_ACCOUNT_FILE, JSON {"name", "password"}, kept outside the repository):
    // an empty test account's address and private key, for the reviewer to load on the Key tab.
    const demo = process.env.ASC_DEMO_ACCOUNT_FILE ? JSON.parse(readFileSync(process.env.ASC_DEMO_ACCOUNT_FILE, "utf8")) : null;
    const attributes = demo
      ? { demoAccountRequired: true, demoAccountName: demo.name, demoAccountPassword: demo.password, notes: REVIEW_NOTES }
      : { demoAccountRequired: false, notes: REVIEW_NOTES };
    const existing = await api("GET", `/v1/appStoreVersions/${version.id}/appStoreReviewDetail`).catch((error) => {
      if (error instanceof ApiError && error.status === 404) return null;
      throw error;
    });
    // Apple takes the notes only together with the contact person (name, email, +country phone),
    // which the owner enters in App Store Connect: until then the notes are pasted there too.
    if (existing?.data && !existing.data.attributes.contactEmail) throw new Error("fill the App Review contact in App Store Connect first (the notes are sent only with it)");
    if (existing?.data) return api("PATCH", `/v1/appStoreReviewDetails/${existing.data.id}`, { data: { type: "appStoreReviewDetails", id: existing.data.id, attributes } });
    return api("POST", "/v1/appStoreReviewDetails", { data: { type: "appStoreReviewDetails", attributes,
      relationships: { appStoreVersion: { data: { type: "appStoreVersions", id: version.id } } } } });
  });

  // 7. Age rating: no mature content of any kind, no web browsing, no ads, no chat.
  await step("age rating", async () => {
    const declaration = (await api("GET", `/v1/appInfos/${info.id}/ageRatingDeclaration`)).data;
    const levels = ["alcoholTobaccoOrDrugUseOrReferences", "contests", "gamblingSimulated", "gunsOrOtherWeapons", "horrorOrFearThemes",
      "matureOrSuggestiveThemes", "medicalOrTreatmentInformation", "profanityOrCrudeHumor", "sexualContentGraphicAndNudity",
      "sexualContentOrNudity", "violenceCartoonOrFantasy", "violenceRealistic", "violenceRealisticProlongedGraphicOrSadistic"];
    const flags = ["gambling", "unrestrictedWebAccess", "lootBox", "advertising", "messagingAndChat", "userGeneratedContent",
      "healthOrWellnessTopics", "parentalControls", "ageAssurance"];
    const present = Object.keys(declaration.attributes);
    const attributes = {};
    for (const name of levels) if (present.includes(name)) attributes[name] = "NONE";
    for (const name of flags) if (present.includes(name)) attributes[name] = false;
    await api("PATCH", `/v1/ageRatingDeclarations/${declaration.id}`, { data: { type: "ageRatingDeclarations", id: declaration.id, attributes } });
    const unknown = present.filter((name) => !levels.includes(name) && !flags.includes(name));
    return `${Object.keys(attributes).length} answered${unknown.length ? `; left as is: ${unknown.join(", ")}` : ""}`;
  });

}

say("\nsummary");
for (const [name, status, detail] of results) say(`${status === "ok" ? "ok    " : "FAILED"} ${name}${detail ? ` (${detail})` : ""}`);
process.exit(results.some(([, status]) => status !== "ok") ? 1 : 0);
