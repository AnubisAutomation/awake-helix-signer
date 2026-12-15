# Store screenshots

The App Store and Google Play screenshots are the app's real page
(`shots.html`, the same views and styles as the app) with the page tests'
scripted backend (`../tests/fixtures.ts`) and sample plans, so nothing is
fetched, signed or sent. Dates follow the day they are taken.

```sh
npx vite build --config store/vite.config.ts            # -> store/dist/store/shots.html
python3 -m http.server 8731 --directory store/dist &    # any static server
# iPhone 6.9" (1320 x 2868): run on a Mac, whose WebKit draws Apple's system fonts
node store/shots.mjs http://127.0.0.1:8731/store out ios
# iPhone Duo (Touch ID): outer display 1398 x 2034, inner display 2007 x 2853
node store/shots.mjs http://127.0.0.1:8731/store out duo-outer
node store/shots.mjs http://127.0.0.1:8731/store out duo-inner
# Android phone (1080 x 2400): Chromium with Roboto and Noto Sans CJK installed
node store/shots.mjs http://127.0.0.1:8731/store out android
```

Needs `playwright-core` 1.63 and its WebKit / Chromium
(`npx playwright-core install webkit chromium`). Scenes: a bundle of three
bots, what a grant allows, how long it lasts, signed, grant management,
account checks. The stores refuse images with an alpha channel: save them as
RGB before uploading.

`asc-fill.mjs` puts the texts (`listing/`), the iPhone 6.9" and iPhone Duo
(inner display) screenshots, the build and the age rating into App Store Connect
through its API, while the version is being prepared or after a rejection. It
never submits for review.
