#!/usr/bin/env bash
set -euo pipefail

: "${SSAL_SIGNING_KEYSTORE_BASE64:?Set the SSAL_SIGNING_KEYSTORE_BASE64 repository secret}"
: "${SSAL_SIGNING_STORE_PASSWORD:?Set the SSAL_SIGNING_STORE_PASSWORD repository secret}"

keystore=$(mktemp "$RUNNER_TEMP/ssal-signing.XXXXXX")
trap 'rm -f -- "$keystore"' EXIT

printf '%s' "$SSAL_SIGNING_KEYSTORE_BASE64" | base64 --decode > "$keystore"
unset SSAL_SIGNING_KEYSTORE_BASE64

docker run --rm \
  --env CI=true \
  --env SSAL_BUILD_VARIANT \
  --env SSAL_SIGNING_KEYSTORE=/signing.p12 \
  --env SSAL_SIGNING_STORE_PASSWORD \
  --mount "type=bind,source=$keystore,target=/signing.p12,readonly" \
  --volume "$GITHUB_WORKSPACE:/src" \
  "$SSAL_BUILDER_IMAGE" bash -euo pipefail -c '
    variant=$SSAL_BUILD_VARIANT
    bun run build:raw ":app:assemble${variant^}"

    cp "android-app/app/build/outputs/apk/$variant/app-$variant.apk" out/ssal-surface.apk
    cp "android-app/guest-app/build/outputs/apk/$variant/guest-app-$variant.apk" out/ssal-guest.apk

    apksigner="$ANDROID_HOME/build-tools/36.0.0/apksigner"
    signing_digest=$(keytool -exportcert -keystore "$SSAL_SIGNING_KEYSTORE" \
      -storetype PKCS12 -alias ssal -storepass:env SSAL_SIGNING_STORE_PASSWORD | sha256sum | cut -d" " -f1)
    for apk in out/ssal-surface.apk out/ssal-guest.apk; do
      apk_digest=$("$apksigner" verify --print-certs "$apk" | sed -n "s/^Signer #1 certificate SHA-256 digest: //p")
      if [[ "$apk_digest" != "$signing_digest" ]]; then
        echo "Unexpected signing certificate for $apk" >&2
        exit 1
      fi
    done
  '

unzip -tq out/ssal-module.zip
unzip -p out/ssal-module.zip bin/ssal-guest.apk |
  cmp out/ssal-guest.apk -
unzip -p out/ssal-surface.apk assets/ssal-module.zip |
  cmp out/ssal-module.zip -
