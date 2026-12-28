# Changelog

## 0.10.0 (not released)

- **Signs for the version 3 Diamond.** Version 3 adds one rule kind,
  `burnAilgnsForPower` (27): the bot burns aiLGNS on the PowerLedger for DAI
  Power instead of selling it for DAI first. A grant with that rule names the
  version 3 Diamond; one confirmation moves the account there, and the grants
  stored in it are kept. Every other grant may name version 2 or version 3,
  and an account that needs no burn stays where it is.
- **An account on version 3 is never moved back.** Version 2 cannot read a
  grant with the new rule, so a plan that names version 2 for an account on
  version 3 is refused before anything is signed. Revocations, auto top-up
  and reconnecting work on version 3 as on version 2.
- **The burn is bounded like a sale.** Only on the pinned PowerLedger, with a
  least amount of Power per aiLGNS, a deadline, and per-call and daily caps in
  aiLGNS; the approval that goes with it names the same ledger.
- **The signer says it can.** Plan requests carry `X-Anubisauto-Account: 3`;
  the website serves a version 3 plan only to such a signer. A build in which
  version 3 is not pinned sends `2` and refuses such a plan.

## 0.9.4 (2026-12-20), Android only

- **Android gets the website's push alerts.** The release APK now carries the
  app's Firebase configuration (the release workflow's
  `GOOGLE_SERVICES_JSON_BASE64` secret, written outside the workspace and
  removed after the build; the build fails if the APK lacks it). Earlier
  release APKs had none, so an Android install never received push alerts.
  The app's code is unchanged; install it over 0.9.3 (same signing key, your
  accounts stay). Windows, macOS, Linux and iPhone/iPad stay at 0.9.3.
- **Android-only releases.** `build/release-platforms` at the tag says what
  the release workflow builds: `all` (every platform) or `android` (the APK
  only, as in this release). It goes back to `all` for the next full release.

## 0.9.3 (2026-12-16)

- **Change a running bot's settings with one confirmation.** The website can
  hand over a bundle that also revokes old grants
  (`anubisauto-signer-plan/bundle-2`): a bot's new settings are a new grant
  for the same bot (the same session key and bot ID, a new grant ID), and its
  old grant is revoked right after. The signer installs every new grant
  first, then sends each revocation as its own transaction, reported with the
  grant ID it revokes, so the bot keeps running throughout; one AUTHORIZE (or
  Face ID) covers everything. Each revocation is verified exactly like a
  single revoke plan, for the bundle's owner, never one of the bundle's own
  grants and never twice, and is bound to the account's delegation as it is
  after the grants (a grant moves an account on the version 1 Diamond to
  version 2). An old grant already gone is skipped; a revocation that fails
  says the new grants are installed and the bot keeps running, and that the
  old grant can be revoked on the website.
- **The request shows what is revoked.** Under the bots' blocks a section
  lists each old grant to revoke (its bot and grant ID) and says the new
  settings take over first and the old grant is revoked right after, in the
  same confirmation; the result lists each revocation, and the command line's
  summary shows the same. Changing the length must keep exactly the same
  revocations.
- **The signer says it can.** Plan requests carry `X-Anubisauto-Bundle: 2`;
  the website serves a bundle that revokes only to such a signer (one that
  sends `1` still gets bundles of grants only). A bundle-1 that lists
  revocations is refused.

## 0.9.2 (2026-12-14)

- **The website's API on its own host.** The app calls the official
  website's API at `https://anubis-api.sivilization.com` instead of through
  the main domain, which since 2026-12-08 serves the static pages and
  forwards `/api` only for apps up to 0.9.1: one hop (about 0.3 s) less per
  request, and nothing breaks if that forward is ever removed. The app still
  signs in to and names the official website `https://anubis.sivilization.com`
  (the sign-in message's domain and the `Origin` header are the website's, as
  its own pages send). Links naming either address are the official website;
  any other site (`--allow-api`) is called on itself.

## 0.9.1 (test build, 2026-12-05; not a GitHub release)

- **Auto top-up can come first.** An account not connected to Anubis
  Automation yet (no delegation, or the version 1 Diamond) is connected in
  the same signature that turns auto top-up on: one type-4 transaction
  delegates it to the version 2 Diamond, then adds the facet. An account on
  another platform's contract is handled like a grant: the app shows the
  replacement and signs only after the box is ticked. An account that kept
  its auto top-up from an earlier connection is changed, not added again
  (its routes are read from storage). Turning it off still needs the
  connection.
- **One waiting transaction at a time.** Before signing, the app checks
  that the account has no earlier transaction still waiting in the pool
  (pending nonce above the mined one): it waits about 30 seconds, then says
  so instead of signing; nodes accept only one waiting transaction from a
  delegated account. The node's own refusal ("in-flight transaction limit
  reached for delegated accounts") is explained the same way instead of
  being shown as a network failure, and a transaction the node already
  holds ("already known") is waited for.
- **Clearer texts.** A receipt that does not come within 5 minutes says the
  transaction may still be mined and the website then picks it up, so not
  to sign again with a new plan code; a cancelled signing says a plan code
  works once.

## 0.9.0 (test build, 2026-12-05; not a GitHub release)

- **Auto top-up of the gas wallet** (a new plan kind, `topup`). When the gas
  wallet holds less than the owner's threshold, the platform may move a set
  amount of DAI from the account to it, never more than the limits the owner
  signed: per rolling 24 hours, per rolling 168 hours, at most 8 times a week,
  and a total that only goes down as it is used. The account adds the
  reviewed HelixAutoTopUp facet (its code hash is pinned here) to its own
  Diamond; the app rebuilds every call from the plan and compares it byte
  for byte before signing, and the recipient must be the gas wallet the
  platform attested for this account. Each change is one plan with one
  signature (never in a bundle), confirmed with AUTHORIZE (REVOKE to turn it
  off).
- **The total is the owner's.** A website plan may name the total only to
  turn auto top-up on (also again after it was turned off); while it is on,
  a website plan that names a total is refused, and its recipient can never
  change. The app raises or lowers the total itself.
- **An Auto top-up section**, shown only while it is on: what remains of the
  total, the weekly and daily limits with what the last 168 and 24 hours
  used, and "when the gas wallet has less than [n] DAI, top up [m] DAI".
  "Sign the change" signs a new configuration here, without the website;
  raising a limit warns first.
- **Every top-up is told from the chain**, never from the website: the
  account check compares the facet's cumulative total with its last reading
  (a notice on the desktop, a notification on phones, in the app's language).

## 0.8.2 (test build, 2026-12-04; not a GitHub release)

- **The website's alerts reach the app.** After a grant, a bundle or a
  restore, the app gives the website this device's push token with the plan
  it just signed; a changed connection or a grant ending soon or ended is
  then pushed to the phone (Firebase on Android with Google Play services,
  APNs on a signed iPhone/iPad build), next to the app's own background
  check. Turning the check off forgets the token on the website. Android
  builds carry Firebase's settings only when built with
  HELIX_GOOGLE_SERVICES_JSON (never in the repository).
- **A bundle's account is watched too** (it was not in 0.8.0 and 0.8.1).
- **A spinner and Cancel while signing.** A signing that hangs (a slow chain
  or website) no longer locks the app: Cancel stops it when the current step
  ends (at most about 30 s). Cancelled before the broadcast, nothing is sent;
  after it, the app stops waiting and says the transaction may still be
  confirmed (with its hash). Grants' Cancel stops the revocation in flight
  the same way. The core's `Session.cancel` (shared by its clones) does it.
- **No "load the key" while signing.** The key is in use while a plan is
  signed (and wiped afterwards), so the signing and grants panels no longer
  ask for it then; Grants waits for the signing instead of refusing "wait
  for the current request", and afterwards says the key was wiped.

## 0.8.1 (test build, 2026-12-04; not a GitHub release)

- **The app is a signing tool, not a wallet** (before the app stores). It no
  longer takes a mnemonic (recovery phrase): a keystore file or one account's
  private key only; the command line still takes `--mnemonic`. Its texts say
  "account" instead of "wallet" in every language (the account connection
  check in Settings, the restore and other-platform notices, the Android
  notification). A key remembered from a mnemonic before still unlocks: it
  was stored as that account's key.
- **No "wallet" in the app's own names either.** The background check is
  the `accountwatch` plugin (was `walletwatch`); its storage moves over by
  itself the first time the new version runs: the desktop list file
  (`watched-wallets.json` → `watched-accounts.json`), Android's preferences,
  periodic work and notification channel, iOS's keys and background task
  (the old task stays permitted and registered so a request 0.8.0 made ends
  quietly). Remove that migration once no 0.8.0 or older app is left.
- **Signing in to the website says `account`.** The app and the CLI send
  `{"account"}` to /api/auth/challenge and /api/auth/verify and read
  `account` / `pendingAccount` (the website still takes and answers `wallet`
  for itself and older signers). Needs the website from 2026-12-04 or later:
  publish after it.
- **Android: scanning a QR code no longer crashes the app.** R8's full mode
  stripped what ML Kit builds by reflection (a NullPointerException in
  mlkit_vision_common on the first camera frame); the release build now
  keeps ML Kit (`app/android/proguard-anubisauto.pro`).

## 0.8.0 (test build, 2026-12-04; not a GitHub release)

- **Several bots at once.** The website's bot board can hand over one
  request for several bots (a bundle, `anubisauto-signer-plan/bundle-1`, at
  most 8). Every grant in it is verified exactly like a single grant plan;
  the bundle must name one owner and the pinned delegate, repeat no grant or
  bot, and end every grant at the same time.
- **One length, one confirmation, one transaction per bot.** The slider sets
  the length of every grant (the website re-plans each one's call count for
  it); calls and caps are not edited in a bundle. Under it each bot has its
  own blocks ("What you allow", "What the bot may do"). After one AUTHORIZE
  (or Face ID) the signer sends the grants in order, each as its own
  transaction (only the first delegates the account when needed), and reports
  each with its grant ID, so each bot starts as soon as its grant is proven.
  The first failure stops the rest and says how many were authorized; the
  website lets the owner sign the others again.
- **The signer says it can.** Plan requests carry `X-Anubisauto-Bundle: 1`;
  the website serves a bundle only to such a signer and tells older ones to
  update (they can still authorize one bot at a time). The command line signs
  bundles too (`--expires` is the only change it accepts for them).

## 0.7.6 (test build, 2026-12-03; not a GitHub release)

- **Half a year to 10 years.** After its 90 days the slider steps to half a
  year, 1, 3, 5 and 10 years, and the same five sit under it as buttons. A
  year or more says the bot keeps running within its per-call and daily caps
  without asking again, and that Grant management revokes it any time.
- **Longer grants pass the checks.** The pinned maximum lifetime is 3653 days
  plus an hour (90 days before) and the call count may reach the contract's
  uint32 maximum (65536 before): the count follows the days, and 10 years of
  two hourly Burn claim pools is about 1.75 million. The per-call and daily
  caps, not the length, bound what a grant can spend. The constants hash
  changes with them.
- **The signer says what it accepts.** Plan requests carry
  `X-Anubisauto-Grant-Days: 3653`; the website offers more than 90 days only
  to a signer that sends it, so older signers never get a plan they refuse.

## 0.7.5 (test build, 2026-12-03; not a GitHub release)

- **The slider first.** A plan opens with how long to authorize (the days
  slider) on top. Under it, "What you allow" (the facts), "What the bot may
  do" (the calls and caps) and "Details" (every editable value) are folded
  until opened. Warnings are never folded.
- **The folds remember.** Whatever the owner last opened or closed is how
  every new plan starts on this device. Folded, Details still says how many
  values differ from the website's recommendation. It opens by itself when
  the website lowered a hand-set call count or refused a value.
- **Face ID or fingerprint instead of the typed word (phones).** With strong
  biometrics set up, a button signs after the system prompt instead of
  typing ACTIVATE / AUTHORIZE / RESTORE, and REVOKE in grant management.
  Typing the word still works.
  - The check is in the app's Rust side: a confirmed prompt lets exactly
    one signature through within 60 seconds.
  - A cancelled prompt signs nothing and keeps the plan.
  - A biometric confirmation never ticks the box that replaces another
    platform's connection.
  - Nothing is sealed or read for it: no remembered key is needed.
- **A wallet without a website account is told so.** Since 2026-12-03 the
  website creates an account only with the first gas deposit. Loading grants
  with such a wallet said "The website signed in another account"; it now
  says the wallet has no account yet, so there are no grants to manage.

## 0.7.4 (test build, 2026-12-02; not a GitHub release)

- **Android: the app opens again.** 0.7.2 and 0.7.3 closed at once on every
  Android phone: WorkManager (the wallet check's background job) starts with
  the app and creates its database class by reflection, and the release
  build's R8 had removed that constructor ("Failed to create an instance of
  class androidx.work.impl.WorkDatabase"). The walletwatch plugin's R8 rules
  now keep the constructors WorkManager and Room call by reflection.
- **No plugin call on the main thread at start.** The wallet check's
  configuration is handed to the plugin from a worker thread: on Android a
  plugin call waits for the main thread, which setup itself runs on.

## 0.7.3 (test build, 2026-12-02; not a GitHub release)

Owners are not technical: how long to authorize is a number of days, and
every other value follows it.

- **How long to authorize.** A grant plan from a website that sends its clock
  and recommendations (`bounds.now`, `validUntil.defaultDays` /
  `fullCallsUntil`, `remainingCalls.default`, `runsPerDay`, `oneRun`) opens with
  one always-visible block: the days in large type (「授權 30 天」) over a slider
  that is easy to drag on a phone, until when the bot runs (UTC and local),
  about how often it runs (or, for a one-run bot, that the days are how long it
  may keep trying), a warning when the days are longer than the recommended
  call count covers, and what happens at the expiry (the website notifies 7, 3
  and 1 days before). Days count from the website's clock, not the device's.
  Moving the slider re-plans the grant 400 ms after it rests (the website sets
  the recommended call count for the new expiry); Sign stays disabled until
  the new plan is verified, so what is signed is what is shown. Every
  confirmation (the typed word, the other platform's box) stays.
- **The detailed values stay editable, in the same block.** Exact expiry,
  operation limit and each rule's per-call and per-day caps, one
  "name: value" line each, with the website's ranges and messages as before.
  A typed expiry moves the slider, the slider moves the expiry. A call count
  set by hand stays when the days change (lowered to the new maximum if
  needed, and said so) and returns to automatic with 「恢復建議值」; caps set by
  hand never change with the days. 「已自訂」 marks each value the website says
  differs from its recommendation; 「全部恢復建議值」 puts them all back. A
  website without the new fields gets the former folded editor.
- **Up to 65536 calls per grant** (was 4096), like the website: the call count
  is rules x runs per day x days, so a long hourly grant fits (the contract
  stores a uint32). Per-call and per-day caps and the 90-day expiry limit are
  unchanged.

## 0.7.2 (test build, 2026-12-02; not a GitHub release)

For owners whose wallet another platform took over (for example a "gasless
swap" app on Anubis Chain that delegated it with EIP-7702): the bots stopped,
and the signer refused to touch that delegation.

- **Replace another platform's connection, after a clear warning (owner
  decision).** A grant plan for a wallet delegated to another platform's
  contract is no longer refused outright: New grant shows *This wallet is being
  used by another platform*, the platform's short address, what replacing it
  means (that platform's features on Anubis Chain stop; using it again may
  switch the wallet back and stop the bots), and a box *I understand: remove
  the other platform's connection and use Anubis Automation*. Sign stays
  disabled until the box is ticked, in addition to the typed word. The core
  signs only with that confirmation (`Session::confirm_replace_foreign`), reads
  the chain again when it signs and replaces only the delegation the owner saw;
  the account is then handled like a plain one (one type-4 transaction, the
  owner's authorization for the pinned version 2 Diamond at nonce + 1). The
  command line refuses it as before unless `--replace-other-delegation` is
  given (`sign`, `restore`, `open`); the background signer (`serve`) keeps
  refusing it. Revocations never replace a foreign delegation; a contract is
  refused. The pinned constants, the code-hash check, the calldata decoding and
  the typed words are unchanged.
- **Restore (new request).** `anubisauto://restore?plan=<token>&api=<website>`
  (and the paste / QR plan code, `anubisauto-signer restore --plan`, `open`,
  and the companion's `POST /restore {restoreToken}`) re-connects a wallet
  another platform took: the plan (`anubisauto-signer-plan/restore-1`: kind
  `restore`, chain 6714, `implementation` = the pinned version 2 Diamond,
  `to` = owner, `data` `0x`, value 0, `expiresAt` not passed) is checked like
  the others, then one type-4 self-call with no data carries the owner's
  authorization for the version 2 Diamond; the grants stored in the account act
  again. Typed word `RESTORE`; another platform's delegation needs the same box;
  a wallet already on version 2 shows *already connected, nothing to sign*. The
  transaction hash is reported like the other kinds.
- **Check wallet connections (new).** A wallet the app authorized a bot for or
  restored is kept on a small list (its address only, never a key). Android:
  WorkManager reads each wallet's code every 15 minutes (network required) and,
  when it was connected to a reviewed Diamond and no longer is, posts one local
  notification per change (tapping it opens the website's My bots); Android
  13+ asks for the notification permission after the first authorization, not
  at start. iOS: the same check as a background app refresh when iOS allows it
  (`BGTaskSchedulerPermittedIdentifiers`, background mode `fetch`) with a local
  notification, and on every return to the foreground. Desktop: the app checks
  when it starts and when its window gets the focus. A notice in the window
  names the wallet with *Open the website* and *Stop checking this wallet*;
  Settings has *Check wallet connections in the background* and the list. New
  `tauri-plugin-walletwatch` (Kotlin + Swift, no push service, no Firebase) in
  `app/src-tauri/plugins/walletwatch`.

## 0.7.1 (test build, 2026-12-02; not a GitHub release)

The app is three sections, always shown top to bottom; everything a request
needs starts on the website. What it verifies and signs does not change.

- **1. Key.** The key source (keystore file, private key or mnemonic, or the
  remembered key: its password on desktop, fingerprint / Face ID on phones)
  and **Load**. Once loaded: the address and Forget. The key is loaded on its
  own now; a refused plan code no longer wipes it (it was not used), while
  signing still wipes it, signed or refused, and after 10 idle minutes.
- **2. New grant.** A **plan code** field: a plan code opened from the website
  fills it (deep link, second instance), or paste it, or on Android / iOS scan
  its QR code with the camera (official `tauri-plugin-barcode-scanner`; iOS
  declares `NSCameraUsageDescription`, Android gets the `CAMERA` permission from
  the plugin; the button is hidden on desktop). The plan is fetched and verified
  at once, **before** a key is loaded (the core checks the key against the
  plan's account again when it signs); Sign stays disabled until the key is
  loaded, and says so when the key belongs to another account. The plain
  summary, *Adjust this grant*, *Technical details*, the typed `AUTHORIZE` /
  `REVOKE` and the done screen are in this section. Revoke plan codes work the
  same way.
- **3. Grant management.** Enabled once the key is loaded: load the account's
  grants, tick one or several (or all active ones), type `REVOKE`. The
  website's grant-management plan code (`anubisauto://grants`) brings this
  section into view and loads the grants as soon as the key is loaded; an open
  plan in New grant stays.
- **One name: plan code** (計畫代碼, 计划代码, プランコード, 플랜 코드, código del plan).
  The app never says link, URL, token or `anubisauto://` to the user (texts,
  errors, settings: "Open plan codes from the website in this app"); a test
  keeps it that way. The field accepts the full code or the bare one, as before.
- **Settings** (the gear) holds language, theme, the remembered key, the key
  in memory, opening plan codes from the website, the terminal command, the
  install check and the website / chain / RPC in use (formerly the *This
  computer* tab).
- **Remember this key (new, optional).** See the security model in the
  README: desktop asks only the password next time; Android and iOS unlock it
  with fingerprint or Face ID (biometrics only, invalidated by a new
  enrolment). New `tauri-plugin-keyvault` (Kotlin + Swift) in
  `app/src-tauri/plugins/keyvault`; iOS declares `NSFaceIDUsageDescription`.
- **Removed:** the idle screen and the separate revoke-grants screen; *Save as
  encrypted keystore…* in the app (the command line keeps its export), and with
  it the app's file-save and file-write permissions; the window reads only the
  keystore file you pick.

## 0.7.0

The signer is renamed **Anubis Automation Script Signer** (formerly the
Awake Helix Signer). What it verifies and signs does not change.

- **It is a new app.** The app identifier is now
  `com.sivilization.anubisauto.signer` (was `com.sivilization.awakehelix.signer`):
  the Android package and the iOS / macOS bundle identifier change, so 0.7.0
  installs next to the old app instead of updating it, and nothing the old
  app or the old command line stored carries over (its app data, settings
  folder, paired browsers, remembered language and theme, link registration
  and terminal command). Set it up again: load your key, pair the dashboard,
  register links, install the terminal command; then uninstall the old app.
  Keystore files you saved yourself stay where they are, and grants on chain
  are unaffected: grants made with the old app are revoked from the new one.
- Links: everything the app and the command line make uses `anubisauto://`
  (`anubisauto://sign`, `://revoke`, `://grants`, `://ping`). The old
  `awakehelix://` links still open the app, so old links and QR codes keep
  working; both schemes are registered on every platform (Windows registry,
  Linux desktop file, macOS and iOS `Info.plist`, Android intent filter) and
  parsed alike. Any other scheme or look-alike is refused as before.
- Names: the command is `anubisauto-signer` (installer PATH, `.deb`
  `/usr/bin/anubisauto-signer`, `install-cli` symlink), the app binary
  `anubisauto-signer-app`, the desktop entry `anubisauto-signer.desktop`, the
  settings folder `AnubisAutoSigner` (Windows, macOS) or
  `~/.config/anubisauto-signer` (Linux), the HTTP User-Agent
  `anubisauto-signer/<version>` and the companion's `name`. Release files are
  `anubisauto-signer-<version>-<platform>…` (with `SHA256SUMS` and
  `manifest.json` naming them). The window title, the texts in all six
  languages, the install check ("… is installed and linked") and the
  summaries use the new name.
- Protocol: grant plans must name the schema `anubisauto-signer-plan/2`;
  revocation plans may name `anubisauto-signer-plan/1` or `/2`, or the former
  `awake-helix-signer-plan/1` or `/2`, so grants made with the old app can
  still be revoked. The session key attestation's EIP-712 domain name is
  "Anubis Automation Session Key Attestation" (version "1"); an attestation
  under the former name is refused. The website changes to match.
- Builds: the Docker images, volumes and BuildKit builder of `build.sh` /
  `build.ps1` are named `anubisauto-signer-*` (`clean` no longer sees the
  caches of earlier versions). The Android release keystore keeps its folder
  (`~/.awake-helix-signing/`); without `HELIX_ANDROID_KEY_ALIAS` its only key
  is used, and a release build checks that the APK is signed with that key's
  certificate. A `src-tauri/gen` Android or Xcode project generated for the
  former identifier is generated again.

## 0.6.0

- The pinned delegate is the version 2 Helix7702 Diamond
  `0xA37eBF54868c76B52A35741859d9835609d48695` (runtime code hash
  `0x59e8a793…64c9f2`, same EntryPoint). Its account facet is version 1 with
  the Origin rule kinds 10-26 appended; storage, structs and selectors are
  unchanged, so a wallet keeps its grants when it moves.
- Wallets on the version 1 Diamond (`0xdaFCb6c6…8ff56A`, still pinned with its
  code hash as `IMPLEMENTATION_V1`):
  - a new grant is one type-4 transaction that re-delegates the wallet to
    version 2 and installs the grant; the summary says "move the account from
    the version 1 to the version 2 Helix Diamond" and "Moves from: …";
  - a revocation is a plain self-call on version 1 (its code hash is checked)
    and leaves the delegation as it is.
  A plain wallet is delegated to version 2 (grants, and revocations of a
  dormant grant). After a grant the wallet must be on version 2; after a
  revocation on version 1 or 2.
- Grant plans must name the version 2 Diamond (naming version 1 is refused
  with its own message); revocation plans may name either, and must name the
  one the wallet uses. `--dev-constants` takes `implementationV1` and
  `implementationV1CodeHash`.
- Origin (origindefi) rules: New Turbo 2.5x / 4x / Community participate,
  activate, sell and stakeAgain; Community Distributor claim; Long Staking
  360 / 600 and Energy Staking stake, claimInterest, unstakePrincipal and
  turbineExtraInterest; Burn Fixed and Burn Bond claim / claimAll, Burn Bond
  depositDAI / depositLGNS, Energy Burner burn, Burn Bond Ranking Reward
  claimReward, Origin Turbine silence / redeemSilence, and their DAI / LGNS
  approvals. The allow-list is the version 1 list plus exactly the website's
  `ORIGIN_RULE_ALLOWLIST`. Each rule is checked like the contract: price
  floor and deadline (1 s to 1 hour) for participate, activate and sell,
  deadline only for silence, the activation DAI cap for activate, one call
  per call for the claim kinds (their daily cap counts calls), no token or
  counterparty.
- Method names repeat across kinds (participate 1/10, activate 5/11, claim
  14/18): the website's rule preview is matched by kind as well, messages
  name the kind ("participate (kind 10)"), and `--cap` accepts
  `method@kind` or `method@contract` (`claim@18=,4`).
- The summary (command line and app, six languages) shows units per kind
  (LGNS with 9 decimals, "at most N calls per UTC day" for the claim kinds),
  the Origin contract names, the floors ("at least 10 LGNS per 1 DAI",
  "at least 0.9 DAI back per 1 DAI paid", "at least 0.5 DAI per 1 LGNS"),
  the activation DAI cap of New Turbo activate, and that silence and
  redeemSilence always pay your own account. The app's editor names each
  rule with its contract and keeps a claim rule's per-call cap at 1.

## 0.5.4

- Website calls wait at most 10 s to connect and then 30 s for the answer
  (sign-in steps, the grant list, the revocation calls; logout 10 s), instead
  of one 30 s limit for the whole request. Every other HTTPS/JSON-RPC request
  also connects within 10 s and keeps its former answer timeout.
- A slow or overloaded website is told apart from one that cannot be reached:
  - "The website is busy and did not answer in time; try again in a moment"
    (`website.busy`) when the answer did not come in time after connecting,
    for HTTP 502/503/504, and for the website's new `server.busy` answer;
  - "Cannot reach the website; check the internet connection" (`website.unreachable`)
    for DNS failures, refused connections, connect timeouts and TLS failures.
  Both are translated in all six languages. A failed sign-in still says
  "Signing in to the website failed" (登入網站失敗…), now followed by the
  translated cause instead of an English "Cannot reach …: timed out". Other
  requests without an answer in time say so (`network.busy`), and the
  website's own `server.busy` text is translated where it shows.
- GET requests to the website (`/api/csrf`, `/api/grants`) are sent once more
  after a 1.5 s pause when the website was busy or a timeout hit. POST
  requests (sign-in challenge and verification, revocation call and
  confirmation) are never repeated.
- The grant list may come from the website's cached copy while it re-reads
  the chain (`refreshing`, with `generatedAt`): the app shows that list at
  once with a note "Updating the statuses from the chain…" and reads it again
  every 3 s, up to 5 times; the command line reads it again the same way
  before printing and says when statuses may be a few seconds old.
  Revocation does not depend on it: the revocation call is always read fresh.

## 0.5.3

- Typing AUTHORIZE / REVOKE in the app works with any input method: the word
  is compared after Unicode NFKC normalization (full-width letters such as
  ＡＵＴＨＯＲＩＺＥ from a Chinese/Japanese/Korean input method count as
  ASCII), ignoring case, spaces and invisible characters, in both the page
  and the app backend (`flow::confirm_word_matches`). Look-alike letters from
  other scripts are still refused. The command line keeps its exact prompt.
- An Enter that only commits an input method's composition (Zhuyin, Pinyin,
  kana…) no longer submits the word before it is in the field.
- Sign and Confirm are enabled once the typed word matches; a refused word
  stays in the field so it can be corrected instead of being cleared.

## 0.5.2

- The app now shows everything in the selected language (繁體中文, 简体中文,
  English, 日本語, 한국어, Español), and switching the language re-renders
  what is already on screen:
  - the verified summary is rendered from the data the core decoded from the
    calldata, not from the command line's English text;
  - progress lines, refusals and errors of the core and the app backend carry
    a stable code with their values (`Message`, `msg!`), so the app translates
    them; a message without a code of its own shows a translated headline and
    its English text apart;
  - the website's error answers are shown by their code (`code`/`params`, sent
    by the website since this release), else in the website's own Chinese or
    English text, marked as untranslated;
  - the grants list (linked bot, counts, dates), the editor, dialogs, the file
    dialogs' titles, the window title and the header labels; dates and counts
    use the language's format.
- The editor's "Calls" field is now "Calls allowed" (可執行次數, 可执行次数,
  実行可能回数, 실행 가능 횟수, Operaciones permitidas) with a line explaining
  it: how many on-chain operations the bot may perform with the grant (one per
  rule a run touches); at 0 the grant stops working even before it expires.
  The grants list and the summary use the same words.
- The command line's output is unchanged (English).

## 0.5.1

- My grants (app), `grants list` and `grants revoke` (CLI) show the new grant
  statuses of the website: `inactive` (the grant is still stored, but the
  account is not delegated to Helix7702Account; it becomes active again if the
  account re-delegates), `missing` as "not installed", and `unavailable` only
  for a temporary chain read failure, with a retry hint. An unknown status is
  shown as it is, and Revoke is only offered when the website says the grant is
  revocable.
- Revoking a dormant grant of an account whose EIP-7702 delegation was cleared
  now works: the signer reads the grant from the account's storage, sends one
  type-4 transaction whose authorization (nonce + 1) re-delegates the account
  to the pinned implementation and revokes the grant, then verifies the
  delegation and the cleared key on chain. A grant under another contract's
  delegation is still refused, with an explanation.
- "Revoke all active" includes dormant (`inactive`) grants the signer can revoke.

## 0.5.0

- Initial open-source release.
