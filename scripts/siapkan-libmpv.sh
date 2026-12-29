#!/usr/bin/env bash
# Mengunduh libmpv build LGPL untuk Windows dan membuat import library MSVC di .libmpv/. Jalankan dari Git Bash.
set -euo pipefail
cd "$(dirname "$0")/.." && mkdir -p .libmpv && cd .libmpv
tag=2026-12-28-ec8b33a694
file=mpv-dev-lgpl-x86_64-20261228-git-ec8b33a694.7z
# Rilis hari yang sama bisa dibangun ulang dan menimpa file lama. Bila hash tidak cocok, bandingkan dengan sha256.txt di rilisnya.
# shortcut: mpv-winbuild hanya menyimpan sekitar 30 hari rilis; simpan salinan sendiri sebelum 27 Januari 2027.
sha=4cca8ed32be9eafc1228598416f5f3826aa14dabca00c9bf6d05da16b3d62423
curl -fsSL -o mpv.7z "https://github.com/zhongfly/mpv-winbuild/releases/download/$tag/$file"
echo "$sha  mpv.7z" | sha256sum -c
/c/Windows/System32/tar.exe -xf mpv.7z
# Tanggal dari arsip lebih tua daripada build terakhir, sehingga cargo tidak menyalin DLL yang baru.
touch libmpv-2.dll

vs=$("/c/Program Files (x86)/Microsoft Visual Studio/Installer/vswhere.exe" -latest -products '*' -property installationPath)
bin=$(ls -d "$(cygpath "$vs")"/VC/Tools/MSVC/*/bin/Hostx64/x64 | tail -1)
export MSYS2_ARG_CONV_EXCL='*'
{
  echo "LIBRARY libmpv-2.dll"
  echo EXPORTS
  "$bin/dumpbin.exe" /nologo /exports libmpv-2.dll | awk '/^ +[0-9]+ +[0-9A-F]+ +[0-9A-F]+ +mpv_/{print $4}'
} > mpv.def
"$bin/lib.exe" /nologo /def:mpv.def /out:mpv.lib /machine:x64
