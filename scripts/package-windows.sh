#!/bin/sh
set -eu
version=$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)
target=x86_64-pc-windows-gnu
output=${CARGO_TARGET_DIR:-target}/$target/release
cargo build --locked --target "$target" --release
mkdir -p dist/win
python3 scripts/runtime.py win_amd64 dist/win
cp "$output"/stampsort.exe README.md CHANGELOG.md LICENSE dist/win/
loader=$(find "$output/build" -path '*/out/x64/WebView2Loader.dll' -print -quit)
cp "$loader" dist/win/
vc=dist/VC_redist.x64.exe
curl -fsSL "https://download.visualstudio.microsoft.com/download/pr/990c720a-46ce-4dc7-87b9-c2eb615d34b9/CC0FF0EB1DC3F5188AE6300FAEF32BF5BEEBA4BDD6E8E445A9184072096B713B/VC_redist.x64.exe" -o "$vc"
echo "cc0ff0eb1dc3f5188ae6300faef32bf5beeba4bdd6e8e445a9184072096b713b  $vc" | sha256sum -c
sh scripts/vcrt.sh "$vc" dist/win
(cd dist/win && python3 -m zipfile -c "../stampsort-rs-v$version-windows-x64.zip" *.dll stampsort.exe LICENSE README.md CHANGELOG.md ORT-*.txt)
makensis -V2 "-DVERSION=$version" "-DOUTFILE=../dist/stampsort-rs-v$version-setup.exe" installer/stampsort.nsi
