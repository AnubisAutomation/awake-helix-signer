// Fill the App Store listing through the App Store Connect API: names, subtitles,
// texts, categories, screenshots, the build, review notes and the age rating.
// It never submits for review; the owner checks the page and submits.
//
//   APPLE_API_KEY=<key id> APPLE_API_ISSUER=<issuer id> APPLE_API_KEY_PATH=<AuthKey_….p8> \
//     node store/asc-fill.mjs inspect|fill|screenshots <listing dir> <screenshots dir> [build number]
//
// <listing dir>: store/listing (<language>.json, its "appStore" part).
// <screenshots dir>: <folder>/<language>/<n>-<scene>.png, folders as in SETS (store/shots.mjs
// ios and duo-inner, saved as RGB). "screenshots" replaces only the screenshot sets
// (ASC_DISPLAYS=APP_IPHONE_DUO,… limits it to some).
// The key is only read to sign the API tokens; nothing prints it.
import { createHash, createPrivateKey, sign } from "node:crypto";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";

const BUNDLE_ID = "com.sivilization.anubisauto.signer";
const API = "https://api.appstoreconnect.apple.com";
// The site's languages and App Store Connect's locales.
const LOCALES = { "zh-Hant": "zh-Hant", "zh-Hans": "zh-Hans", en: "en-US", ja: "ja", ko: "ko", es: "es-ES" };
// Screenshot sets and their folders: iPhone 6.9" (1320 x 2868) goes into the 6.7"/6.9" set;
// iPhone Duo has one set for both displays (outer 1398 x 2034, inner 2007 x 2853): the inner
// display's, which earn the "Made for iPhone Duo" badge.
const SETS = [["APP_IPHONE_67", "ios-iphone-6.9"], ["APP_IPHONE_DUO", "iphone-duo-inner"]];
const COPYRIGHT = "2026 SapculusLab";
const REVIEW_NOTES = `AnubisAutomation Script Signer is the signing tool of https://anubis.sivilization.com. It holds no funds and does not custody assets: it shows exactly what a hosted bot may do (contracts, limits, duration) and signs that limited permission with the user's own key, which never leaves the device. Grants can be revoked at any time in Grant management.
The app has no login: Key, New grant, Grant management and Settings open without any account. Signing needs a plan code that the website creates after you connect a Web3 wallet and set up a bot; paste it into New grant > Plan code, or scan its QR code.
Export compliance: only exempt encryption (HTTPS and signatures).`;

const [mode, listingDir, shotsDir, buildNumber = "9002.1"] = process.argv.slice(2);
if (!["inspect", "fill", "screenshots"].includes(mode) || !listingDir || !shotsDir) {
  throw new Error("usage: node store/asc-fill.mjs inspect|fill|screenshots <listing dir> <screenshots dir> [build number]");
}
const displays = process.env.ASC_DISPLAYS ? process.env.ASC_DISPLAYS.split(",") : SETS.map(([display]) => display);
const { APPLE_API_KEY: keyId, APPLE_API_ISSUER: issuer, APPLE_API_KEY_PATH: keyPath } = process.env;
if (!keyId || !issuer || !keyPath) throw new Error("set APPLE_API_KEY, APPLE_API_ISSUER and APPLE_API_KEY_PATH");
const privateKey = createPrivateKey(readFileSync(keyPath));

const b64 = (value) => Buffer.from(value).toString("base64url");
let token = { value: "", until: 0 };
/** A token for the next 15 minutes (Apple allows 20). */
function bearer() {
  const now = Math.floor(Date.now() / 1000);
  if (token.until > now + 60) return token.value;
  const head = b64(JSON.stringify({ alg: "ES256", kid: keyId, typ: "JWT" }));
  const body = b64(JSON.stringify({ iss: issuer, iat: now, exp: now + 900, aud: "appstoreconnect-v1" }));
  const signature = sign("sha256", Buffer.from(`${head}.${body}`), { key: privateKey, dsaEncoding: "ieee-p1363" });
  token = { value: `${head}.${body}.${b64(signature)}`, until: now + 900 };
  return token.value;
}

class ApiError extends Error {
  constructor(method, path, status, errors) {
    super(`${method} ${path}: ${status} ${errors.map((e) => `${e.code}: ${e.detail ?? e.title}`).join("; ")}`);
    this.status = status;
    this.errors = errors;
  }
}

async function api(method, path, body) {
  const response = await fetch(`${API}${path}`, {
    method,
    headers: { Authorization: `Bearer ${bearer()}`, ...(body ? { "Content-Type": "application/json" } : {}) },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (response.status === 204) return null;
  const json = await response.json().catch(() => ({}));
  if (!response.ok) throw new ApiError(method, path, response.status, json.errors ?? []);
  return json;
}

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

const app = (await api("GET", `/v1/apps?filter[bundleId]=${BUNDLE_ID}`)).data[0];
if (!app) throw new Error(`no app with bundle ID ${BUNDLE_ID} in App Store Connect`);
say(`app ${app.id}: ${app.attributes.name} (primary locale ${app.attributes.primaryLocale})`);
const infos = (await api("GET", `/v1/apps/${app.id}/appInfos`)).data;
const info = infos.find((item) => ["PREPARE_FOR_SUBMISSION", "DEVELOPER_REJECTED", "REJECTED", "WAITING_FOR_REVIEW"].includes(item.attributes.state ?? item.attributes.appStoreState)) ?? infos[0];
say(`app info ${info.id}: ${info.attributes.state ?? info.attributes.appStoreState}`);
const versions = (await api("GET", `/v1/apps/${app.id}/appStoreVersions?filter[platform]=IOS`)).data;
const version = versions.find((item) => ["PREPARE_FOR_SUBMISSION", "DEVELOPER_REJECTED", "REJECTED"].includes(item.attributes.appStoreState ?? item.attributes.appVersionState));
if (!version) throw new Error(`no editable iOS version (${versions.map((v) => `${v.attributes.versionString} ${v.attributes.appStoreState}`).join(", ")})`);
say(`version ${version.id}: ${version.attributes.versionString} ${version.attributes.appStoreState}`);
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
  await step(`version ${version.attributes.versionString} -> 0.9.2, copyright, manual release`, () => api("PATCH", `/v1/appStoreVersions/${version.id}`, {
    data: { type: "appStoreVersions", id: version.id, attributes: { versionString: "0.9.2", copyright: COPYRIGHT, releaseType: "MANUAL" } },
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
    const attributes = { demoAccountRequired: false, notes: REVIEW_NOTES };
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
