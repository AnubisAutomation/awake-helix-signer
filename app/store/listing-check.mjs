// Check the store texts (store/listing/<language>.json) against the stores'
// limits: App Store name/subtitle 30, promotional text 170, keywords 100,
// description and what's new 4000; Google Play title 30, short description
// 80, full description 4000, release notes 500.   node store/listing-check.mjs
import { readdirSync, readFileSync } from "node:fs";

const LIMITS = {
  appStore: { name: 30, subtitle: 30, promotionalText: 170, keywords: 100, description: 4000, whatsNew: 4000 },
  googlePlay: { title: 30, shortDescription: 80, fullDescription: 4000, releaseNotes: 500 },
};
const dir = new URL("./listing/", import.meta.url);
let problems = 0;
for (const file of readdirSync(dir).filter((name) => name.endsWith(".json")).sort()) {
  const listing = JSON.parse(readFileSync(new URL(file, dir), "utf8"));
  for (const [store, fields] of Object.entries(LIMITS)) {
    for (const [field, limit] of Object.entries(fields)) {
      const text = listing[store]?.[field];
      const length = typeof text === "string" ? [...text].length : -1;
      if (length < 1 || length > limit) {
        problems += 1;
        console.error(`${file} ${store}.${field}: ${length < 0 ? "missing" : `${length} > ${limit}`}`);
      }
    }
  }
}
console.log(problems ? `${problems} problem(s)` : "store texts within the limits");
process.exit(problems ? 1 : 0);
