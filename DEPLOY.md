## GitHub Releases

Push a new tag on a commit that includes the release workflow. GitHub Actions
uses the `ci` target of `containers/builder/Containerfile` to build the module ZIP
and the release APK. It signs and verifies the APK before publishing
`ssal-surface.apk` and `ssal-module.zip`. Version tags with a suffix such as
`v0.1.0-dev2` are published as prereleases.

Before pushing the first release tag, configure these repository Actions secrets.

- `SSAL_SIGNING_KEYSTORE_BASE64` contains the Base64-encoded PKCS#12 keystore with
  the signing key under alias `ssal`.
- `SSAL_SIGNING_STORE_PASSWORD` contains the password shared by the keystore and
  its private key.

To preserve updates for an existing release, use its original signing key. For a
new signing key, run this once in PowerShell from the repository after signing in
with `gh auth login`.

```powershell
$keystore = Join-Path $env:USERPROFILE 'ssal-release.p12'
keytool -genkeypair -storetype PKCS12 -keystore $keystore -alias ssal -keyalg RSA -keysize 3072 -validity 10000
[Convert]::ToBase64String([IO.File]::ReadAllBytes($keystore)) | gh secret set SSAL_SIGNING_KEYSTORE_BASE64
gh secret set SSAL_SIGNING_STORE_PASSWORD
```

Back up the keystore and password outside the repository. Keep the same signing
key and increase `Cargo.toml`'s package version for each update, which determines
the APK's Android version code. An existing installation signed with a different
key requires a fresh install.
