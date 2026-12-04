// Turn a Firebase google-services.json into the string resources Firebase
// reads when the Android app starts (what the google-services Gradle plugin
// would generate), for the app's package only. The JSON stays outside the
// repository (HELIX_GOOGLE_SERVICES_JSON, build.sh); without it the build has
// no Firebase settings and the website's push alerts do not reach the app.
// Usage: node scripts/firebase-values.mjs <google-services.json> <values xml> <package>
import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname } from "node:path";

const [source, target, packageName] = process.argv.slice(2);
const config = JSON.parse(readFileSync(source, "utf8"));
const client = (config.client ?? []).find((item) => item.client_info?.android_client_info?.package_name === packageName);
if (!client) throw new Error(`${source}: no Android app ${packageName}`);
const values = {
  google_app_id: client.client_info.mobilesdk_app_id,
  gcm_defaultSenderId: config.project_info.project_number,
  google_api_key: client.api_key?.[0]?.current_key,
  google_crash_reporting_api_key: client.api_key?.[0]?.current_key,
  project_id: config.project_info.project_id,
  google_storage_bucket: config.project_info.storage_bucket,
};
const escape = (text) => String(text).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, '\\"').replace(/'/g, "\\'");
const lines = Object.entries(values)
  .filter(([, value]) => value)
  .map(([name, value]) => `    <string name="${name}" translatable="false">${escape(value)}</string>`);
mkdirSync(dirname(target), { recursive: true });
writeFileSync(target, `<?xml version="1.0" encoding="utf-8"?>\n<!-- Generated from google-services.json at build time; not in the repository. -->\n<resources>\n${lines.join("\n")}\n</resources>\n`);
console.log(`Firebase settings for ${packageName} (project ${values.project_id}) written to ${target}`);
