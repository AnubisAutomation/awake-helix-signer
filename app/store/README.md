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
# Android phone (1080 x 2400): Chromium with Roboto and Noto Sans CJK installed
node store/shots.mjs http://127.0.0.1:8731/store out android
```

Needs `playwright-core` 1.63 and its WebKit / Chromium
(`npx playwright-core install webkit chromium`). Scenes: a bundle of three
bots, what a grant allows, how long it lasts, signed, grant management,
account checks. The stores refuse images with an alpha channel: save them as
RGB before uploading.
