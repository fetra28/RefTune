#!/usr/bin/env bash
# Membuat installer Windows di target/installer/. Jalankan dari Git Bash setelah scripts/siapkan-libmpv.sh.
# Butuh cargo-about dan Inno Setup 6; bila tidak di tempat biasa, isi ISCC dengan letak ISCC.exe.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
iscc=${ISCC:-"/c/Program Files (x86)/Inno Setup 6/ISCC.exe"}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
out=$root/target/installer
stage=$out/stage
rm -rf "$stage" && mkdir -p "$stage/licenses"

vulkan=1.4.370.0
curl -fsSL -o "$out/vulkan.zip" "https://sdk.lunarg.com/sdk/download/$vulkan/windows/vulkan-runtime-components.zip"
(cd "$out" && echo "c6da9e9a9cd77302e93fa4d1c5e1bbe7587abad80108d5dbebebe0d9ee9dd82f  vulkan.zip" | sha256sum -c)
/c/Windows/System32/tar.exe -xf "$(cygpath -w "$out/vulkan.zip")" -C "$(cygpath -w "$out")"
cp "$out/VulkanRT-X64-$vulkan-Components/x64/vulkan-1.dll" "$stage/"
cp "$out/VulkanRT-X64-$vulkan-Components/VulkanRT-License.txt" "$stage/licenses/vulkan.txt"

cargo build --release --locked -p reftune-app -p reftune-login
cp target/release/reftune.exe target/release/reftune-login.exe .libmpv/libmpv-2.dll "$stage/"
cp LICENSE-MIT LICENSE-APACHE installer/licenses/*.txt "$stage/licenses/"
cargo about generate --locked --fail -c installer/about.toml -m crates/reftune-app/Cargo.toml installer/about.hbs -o "$stage/licenses/THIRD-PARTY.html"
cargo about generate --locked --fail -c installer/about.toml -m crates/reftune-login/Cargo.toml installer/about.hbs -o "$stage/licenses/THIRD-PARTY-login.html"

export MSYS2_ARG_CONV_EXCL='*'
"$iscc" /Qp "/DVersion=$version" "/DStage=$(cygpath -w "$stage")" "/DOut=$(cygpath -w "$out")" "$(cygpath -w installer/reftune.iss)"
cd "$out"
sha256sum "RefTune-$version-windows-x64-setup.exe" | tee "RefTune-$version-windows-x64-setup.exe.sha256"
