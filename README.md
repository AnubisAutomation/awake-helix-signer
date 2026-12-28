# Anubis Automation Script Signer

The Anubis Automation Script Signer authorizes and revokes the policy grants
that let an [Anubis Automation](https://anubis.sivilization.com) hosted bot act
for your account on Anubis Chain (chain ID 6714). Mainstream wallets refuse to
sign an EIP-7702 delegation to a contract chosen by a website, so this small
program does it on your own device, after checking every value itself.

Version 0.7.0 renamed the app: it installs as a new app (identifier
`com.sivilization.anubisauto.signer`), so set it up again; links made for
older versions (`awakehelix://`) still open it, and grants made with them can
still be revoked. See the [CHANGELOG](CHANGELOG.md).

- `crates/helix-signer-core`: plan verification, keys, EIP-7702 signing, chain
  and website client, the local companion (API: [`API.md`](crates/helix-signer-core/API.md)).
- `crates/helix-signer-cli`: the `anubisauto-signer` command line.
- `app/`: the Tauri 2 app for Windows, macOS, Linux, Android and iOS (six
  languages, light and dark).

## Security model

- **Keys never leave the device.** A keystore or private key (and, on the
  command line only, a mnemonic) is read from a hidden prompt or password field, decrypted in memory and wiped after
  signing, on *Forget*, after 10 idle minutes and on exit. Nothing secret is
  sent or logged, and nothing is written unless you save an encrypted keystore
  (command line) or tick *Remember this key on this device* (app).
- **Remember this key (optional, off by default, one key per device).** Only an
  encrypted V3 keystore is written, to the app's own data folder
  (`remembered-key.json`, mode 0600 on Unix). On desktop it is the keystore you
  unlocked, as it was, or the key encrypted with a new password of at least 8
  characters; the next request asks only for that password. On Android and iOS
  the key is encrypted with a random 256-bit password that is sealed behind the
  device's biometrics: an Android Keystore AES key usable only after a strong
  biometric check, or an iOS Keychain item with `.biometryCurrentSet`; biometrics
  only (no PIN or passcode fallback), and enrolling a new finger or face
  invalidates it, so the key must be entered again. The sealed password goes
  from the native code to the Rust backend only (`tauri-plugin-keyvault` has no
  command or permission the page could use). An unlocked remembered key is
  wiped from memory exactly like a typed one; *Settings → Forget the remembered
  key* deletes the file and the seal. Use it only for a dedicated bot account.
- **The website is not trusted.** A plan from the website is signed only when
  it matches constants compiled into the program
  ([`constants.rs`](crates/helix-signer-core/src/constants.rs)): chain 6714,
  the pinned EIP-7702 delegates and their runtime code hashes (the version 2
  or 3 Diamond for every grant, version 3 for one that burns aiLGNS; the
  version 1 Diamond only for accounts still on it), the EntryPoint, an allow-list of HELIX and Origin contracts and
  methods, and bounds on lifetime (10 years since 0.7.6, 90 days before),
  call count and caps. The calldata is decoded and re-encoded byte for byte.
- **Session keys are attested.** Each bot's session key must carry an EIP-712
  attestation recovering to the platform attestation address pinned at build
  time ([`attestation_address.txt`](attestation_address.txt)); release builds
  refuse the placeholder.
- **What it signs:** one EIP-7702 type-4 transaction (delegation plus the
  `installPolicyGrant` self-call; an account on an older Diamond moves to the
  one the plan names the same way and keeps its grants, never from version 3
  back to 2) or a plain self-call when already delegated to it, revocations (`revokePolicyGrant` / `revokeGrant`), and a
  `personal_sign` login message for listing the account's grants (Grant management). Each
  authorization shows a summary decoded from the calldata and needs you to
  type `AUTHORIZE` (`REVOKE` for revocations). Since 0.8.0 the website may ask
  for several bots at once (a bundle of at most 8 grants): each grant is
  verified like a single one, all for the same account with one shared expiry,
  shown one block per bot, confirmed once, and sent as one transaction each.
  Since 0.9.3 such a bundle may also change a running bot's settings: its new
  grant is installed first, then the old grant it lists is revoked (each
  revocation verified like a single one and shown before signing), all with
  the same one confirmation.
- **Wrong chain or RPC is refused** (`eth_chainId`, delegate code hash), remote
  RPC and API must use HTTPS, and `anubisauto://` links (or legacy
  `awakehelix://` ones) naming another website are rejected. Use a dedicated
  bot account.

Report vulnerabilities privately: see [SECURITY.md](SECURITY.md).

## Download

- Website: <https://anubis.sivilization.com/downloads/signer>
- GitHub Releases: <https://github.com/AnubisAutomation/awake-helix-signer/releases>

| System | File |
|---|---|
| Windows x64 | `anubisauto-signer-<version>-windows-x64-setup.exe` (CLI only: `-windows-x64-cli.exe`) |
| macOS (universal) | `anubisauto-signer-<version>-macos-universal.dmg` (CLI: `-macos-universal-cli.tar.gz`) |
| Linux x86_64 | `.deb` or `.AppImage` (CLI: `-linux-x86_64-cli.tar.gz`) |
| Android | `anubisauto-signer-<version>-android-universal.apk` |

Release files are built by GitHub Actions from the tagged commit
([`release.yml`](.github/workflows/release.yml)). iOS has only a test build:
the unsigned IPA from `build.sh ios --release` on a Mac, installed with
SideStore or AltStore; the website may offer it next to the release files, but
it is not built by GitHub Actions and has no build provenance
([docs/BUILD.md](docs/BUILD.md)).

### Verify a download

Download `SHA256SUMS` from the same release next to the file, then:

```sh
sha256sum -c SHA256SUMS --ignore-missing          # Linux
shasum -a 256 -c SHA256SUMS --ignore-missing      # macOS
```

```powershell
# Windows: the printed hash must equal the file's line in SHA256SUMS
Get-FileHash .\anubisauto-signer-0.7.0-windows-x64-setup.exe -Algorithm SHA256
```

Check that the file was built by this repository's release workflow
([GitHub artifact attestations](https://docs.github.com/actions/security-for-github-actions/using-artifact-attestations)):

```sh
gh attestation verify anubisauto-signer-0.7.0-windows-x64-setup.exe --repo AnubisAutomation/awake-helix-signer
```

The Windows installer is not code-signed and the macOS app is ad-hoc signed
(not notarized); see [First launch](docs/BUILD.md#first-launch).

## Build from source

Linux, Windows and Android build in containers (Docker with Buildx); macOS and
iOS build natively on a Mac with Xcode. One script does everything:

```sh
./build.sh linux --release        # .deb + AppImage + CLI tarball
./build.sh windows --release      # NSIS setup .exe + CLI .exe (cross-compiled)
./build.sh android --release      # signed universal APK
./build.sh macos --release        # on a Mac: .dmg + CLI
./build.sh all --release          # every platform this computer can build
```

On Windows use `.\build.ps1 all -Release` (Docker Desktop). Results go to
`dist/<platform>/` with a `.sha256` per file and `SHA256SUMS`. Every build
removes its caches when it ends (`--keep-cache` keeps them). Full guide:
[docs/BUILD.md](docs/BUILD.md).

Just the CLI with a local Rust toolchain (pinned in `rust-toolchain.toml`):

```sh
cargo build --release -p helix-signer-cli   # target/release/anubisauto-signer
```

## Tests

```sh
# Core and CLI: unit tests, known-answer vectors, in-process flows and companion,
# and the replay of the former Python signer's recorded answers
cargo clippy -p helix-signer-core -p helix-signer-cli --all-targets -- -D warnings
cargo test -p helix-signer-core -p helix-signer-cli

# The release CLI against the HTTP fakes of the website and chain (tests/py)
cargo build --release -p helix-signer-cli
uv run --no-project --python 3.12 --with eth-account==0.13.7 \
  python -m unittest discover -s tests/py -p 'test_*.py'

# Release tools (tools/release_manifest.py, tools/check_attestation_address.py)
uv run --no-project --python 3.12 --with eth-account==0.13.7 \
  python -m unittest discover -s tools -p 'test_*.py'

# The app: unit, frontend and desktop end-to-end tests (Linux container)
./build.sh test
```

Without uv, any Python 3.12 with `eth-account` works. `HELIX_SIGNER_BIN`
points the CLI tests at another binary. CI runs all of the above
([`ci.yml`](.github/workflows/ci.yml)).

## License

Apache License 2.0: see [LICENSE](LICENSE) and [NOTICE](NOTICE). The BIP-39
wordlists come from the bitcoin/bips repository (MIT).
