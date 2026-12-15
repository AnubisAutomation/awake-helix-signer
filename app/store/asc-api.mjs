// App Store Connect API client for the store scripts (asc-fill.mjs, asc-review.mjs).
// Tokens are signed with an API key: APPLE_API_KEY (key ID), APPLE_API_ISSUER and
// APPLE_API_KEY_PATH (AuthKey_….p8). The key is only read to sign them; nothing prints it.
import { createPrivateKey, sign } from "node:crypto";
import { readFileSync } from "node:fs";

export const BUNDLE_ID = "com.sivilization.anubisauto.signer";
const API = "https://api.appstoreconnect.apple.com";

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

export class ApiError extends Error {
  constructor(method, path, status, errors) {
    super(`${method} ${path}: ${status} ${errors.map((e) => `${e.code}: ${e.detail ?? e.title}`).join("; ")}`);
    this.status = status;
    this.errors = errors;
  }
}

/** One API call; the parsed body, or null for 204. */
export async function api(method, path, body) {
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

/** The signer's app record. */
export async function findApp() {
  const app = (await api("GET", `/v1/apps?filter[bundleId]=${BUNDLE_ID}`)).data[0];
  if (!app) throw new Error(`no app with bundle ID ${BUNDLE_ID} in App Store Connect`);
  return app;
}

/** The iOS App Store versions, newest first, with their state. */
export async function iosVersions(app) {
  return (await api("GET", `/v1/apps/${app.id}/appStoreVersions?filter[platform]=IOS`)).data;
}

export const versionState = (version) => version.attributes.appStoreState ?? version.attributes.appVersionState;
export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
