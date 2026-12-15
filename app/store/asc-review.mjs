// The App Store review of the iOS version, through the App Store Connect API.
//
//   APPLE_API_KEY=… APPLE_API_ISSUER=… APPLE_API_KEY_PATH=… node store/asc-review.mjs status|withdraw|submit
//
// status:   the iOS versions and review submissions.
// withdraw: takes the version waiting for review out of it, so its page can be edited
//           (it goes back to the end of the queue when submitted again).
// submit:   submits the version being prepared (or withdrawn, or rejected) for review; a
//           rejected version is submitted again in the submission that holds it.
import { api, findApp, iosVersions, sleep, versionState } from "./asc-api.mjs";

const EDITABLE = ["PREPARE_FOR_SUBMISSION", "DEVELOPER_REJECTED", "REJECTED", "METADATA_REJECTED"];
const mode = process.argv[2];
if (!["status", "withdraw", "submit"].includes(mode)) throw new Error("usage: node store/asc-review.mjs status|withdraw|submit");

const app = await findApp();
const submissions = async () => (await api("GET", `/v1/reviewSubmissions?filter[app]=${app.id}&filter[platform]=IOS&limit=20`)).data;
const versionsText = async () => (await iosVersions(app)).map((v) => `${v.attributes.versionString} ${versionState(v)}`).join(", ");

async function status() {
  console.log(`app ${app.id}: ${app.attributes.name}`);
  console.log(`iOS versions: ${await versionsText()}`);
  for (const submission of await submissions()) {
    console.log(`review submission ${submission.id}: ${submission.attributes.state} (submitted ${submission.attributes.submittedDate ?? "-"})`);
  }
}

if (mode === "status") await status();

if (mode === "withdraw") {
  const waiting = (await submissions()).filter((s) => ["WAITING_FOR_REVIEW", "IN_REVIEW", "UNRESOLVED_ISSUES"].includes(s.attributes.state));
  if (!waiting.length) throw new Error(`nothing in review (${await versionsText()})`);
  for (const submission of waiting) {
    await api("PATCH", `/v1/reviewSubmissions/${submission.id}`, { data: { type: "reviewSubmissions", id: submission.id, attributes: { canceled: true } } });
    console.log(`withdrawing review submission ${submission.id} (${submission.attributes.state})`);
  }
  // Apple takes a moment: wait until the version can be edited again.
  for (let round = 0; round < 30; round += 1) {
    if ((await iosVersions(app)).some((v) => EDITABLE.includes(versionState(v)))) break;
    await sleep(5000);
  }
  await status();
}

if (mode === "submit") {
  const version = (await iosVersions(app)).find((v) => EDITABLE.includes(versionState(v)));
  if (!version) throw new Error(`no version to submit (${await versionsText()})`);
  // The submission that already holds this version is submitted again (after a rejection its
  // state is UNRESOLVED_ISSUES; Apple refuses to add the version to another one); else a
  // submission still being put together is reused; otherwise a new one.
  const all = await submissions();
  let submission = null;
  for (const candidate of all.filter((s) => ["UNRESOLVED_ISSUES", "READY_FOR_REVIEW"].includes(s.attributes.state))) {
    const held = (await api("GET", `/v1/reviewSubmissions/${candidate.id}/items?include=appStoreVersion`)).data;
    if (held.some((item) => item.relationships?.appStoreVersion?.data?.id === version.id)) {
      submission = candidate;
      break;
    }
  }
  submission ??= all.find((s) => s.attributes.state === "READY_FOR_REVIEW");
  if (!submission) {
    submission = (await api("POST", "/v1/reviewSubmissions", { data: { type: "reviewSubmissions", attributes: { platform: "IOS" },
      relationships: { app: { data: { type: "apps", id: app.id } } } } })).data;
  }
  const items = (await api("GET", `/v1/reviewSubmissions/${submission.id}/items?include=appStoreVersion`)).data;
  if (!items.some((item) => item.relationships?.appStoreVersion?.data?.id === version.id)) {
    await api("POST", "/v1/reviewSubmissionItems", { data: { type: "reviewSubmissionItems", relationships: {
      reviewSubmission: { data: { type: "reviewSubmissions", id: submission.id } },
      appStoreVersion: { data: { type: "appStoreVersions", id: version.id } },
    } } });
  }
  // After a rejection the submission's items stay REJECTED: marked resolved, it can be submitted again
  // (until then Apple answers "Version is not ready to be submitted yet").
  if (submission.attributes.state === "UNRESOLVED_ISSUES") {
    for (const item of (await api("GET", `/v1/reviewSubmissions/${submission.id}/items`)).data) {
      if (item.attributes.state === "REJECTED") {
        await api("PATCH", `/v1/reviewSubmissionItems/${item.id}`, { data: { type: "reviewSubmissionItems", id: item.id, attributes: { resolved: true } } });
      }
    }
  }
  await api("PATCH", `/v1/reviewSubmissions/${submission.id}`, { data: { type: "reviewSubmissions", id: submission.id, attributes: { submitted: true } } });
  console.log(`submitted ${version.attributes.versionString} for review (submission ${submission.id})`);
  await sleep(5000);
  await status();
}
