#!/usr/bin/env bash
# Menandatangani installer supaya RefTune mau memasangnya sebagai update. Dijalankan di komputer sendiri, sebelum draf rilis diterbitkan:
#   bash scripts/tanda-tangan.sh 1.1.0         mengunduh installer dari draf v1.1.0, lalu mengunggah tanda tangannya
#   bash scripts/tanda-tangan.sh 1.1.0 FILE    hanya membuat FILE.sig
# Kuncinya ~/.reftune/update-key.pem dan tidak boleh diunggah ke mana pun. Bila hilang, pengguna harus memasang versi berikutnya sendiri.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$1
file=${2:-}
key=${REFTUNE_KEY:-$HOME/.reftune/update-key.pem}
public=${REFTUNE_PUBLIC:-installer/update-key.der}
work=$(mktemp -d)
trap 'rm -r "${work:?}"' EXIT

if [ -z "$file" ]; then
  # Installer harus dibuat dari tag yang sama dengan yang ada di komputer ini.
  remote=$(git ls-remote origin "refs/tags/v$version^{}" "refs/tags/v$version" | sort -rk2 | head -1 | cut -f1)
  [ -n "$remote" ] && [ "$remote" = "$(git rev-parse "v$version^{commit}")" ] || { echo "Tag v$version di GitHub berbeda dengan yang di sini." >&2; exit 1; }
  gh release download "v$version" --dir "$work" --pattern "RefTune-$version-windows-x64-setup.exe"
  file=$work/RefTune-$version-windows-x64-setup.exe
fi

printf 'RefTune %s %s\n' "$version" "$(sha256sum < "$file" | cut -d' ' -f1)" > "$work/message"
openssl pkeyutl -sign -rawin -inkey "$key" -in "$work/message" -out "$file.sig"
# Kunci yang salah ketahuan di sini, bukan di komputer pengguna.
openssl pkeyutl -verify -rawin -pubin -keyform DER -inkey "$public" -in "$work/message" -sigfile "$file.sig"
cat "$work/message"
[ -n "${2:-}" ] || gh release upload "v$version" "$file.sig" --clobber
