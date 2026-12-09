#!/usr/bin/env bash
set -euo pipefail

project="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
vendor="$project/src-tauri/vendor/nginx"
version="1.30.8"
expected="f867314ada32e717b949930859656c48a72dc6657aec598db58af2f98a40e1c1"

mkdir -p "$vendor/conf" "$vendor/licenses"

case "$(uname -s)" in
  Darwin) asset="nginx-$version.tar.gz" ;;
  Linux) asset="nginx-$version.tar.gz" ;;
  *) echo "Unsupported platform" >&2; exit 1 ;;
esac

archive="$project/.tooling/$asset"
mkdir -p "$(dirname "$archive")"
if [ ! -f "$archive" ]; then
  curl -fLsS --retry 3 "https://nginx.org/download/$asset" -o "$archive"
fi
actual="$(shasum -a 256 "$archive" | awk '{print $1}')"
if [ "$actual" != "$expected" ]; then
  echo "Unexpected nginx archive checksum: $actual" >&2
  exit 1
fi

workdir="$project/.tooling/nginx-$version-source"
mkdir -p "$workdir"
tar -xzf "$archive" -C "$workdir" --strip-components=1

case "$(uname -s)" in
  Darwin) prefix="/opt/homebrew" ;;
  Linux) prefix="/usr" ;;
esac

cd "$workdir"
./configure \
  --prefix="$vendor" \
  --sbin-path="$vendor/nginx" \
  --conf-path="$vendor/conf/nginx.conf" \
  --pid-path="$vendor/logs/nginx.pid" \
  --error-log-path="$vendor/logs/error.log" \
  --http-log-path="$vendor/logs/access.log" \
  --with-http_ssl_module \
  --with-cc-opt="-I$prefix/include" \
  --with-ld-opt="-L$prefix/lib"
make -j"$(getconf _NPROCESSORS_ONLN)"
make install
chmod +x "$vendor/nginx"

cp "$vendor/conf/mime.types" "$vendor/conf/mime.types"
for license in LICENSE OpenSSL.LICENSE PCRE.LICENCE zlib.LICENSE; do
  if [ -f "$workdir/docs/$license" ]; then
    cp "$workdir/docs/$license" "$vendor/licenses/$license"
  fi
done
curl -fLsS --retry 3 https://curl.se/ca/cacert.pem -o "$vendor/conf/cacert.pem"
grep -q -- '-----BEGIN CERTIFICATE-----' "$vendor/conf/cacert.pem"

"$vendor/nginx" -v
