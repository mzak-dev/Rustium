#!/usr/bin/env bash
# Downloads Intel Open Image Denoise (Apache 2.0) for one target and lays out what ships with the editor:
#
#   scripts/fetch-oidn.sh <target> <out-dir>
#
# `<out-dir>` gets the runtime libraries (in `lib/`, or flat on Windows; CPU, and the CUDA, HIP, SYCL and Metal devices that the archive has for the
# platform, plus oneTBB) and `doc/` with the licences. `scripts/package.sh` copies it next to the binary as `oidn/`
# when `OIDN_DIR` points here, and the editor finds the library there (crates/rustium-render/src/oidn.rs).
# Archives are pinned by version and SHA-256; to move to a newer OIDN change both below.
set -euo pipefail

if [[ $# -ne 2 ]]; then
  echo "usage: $0 <target> <out-dir>" >&2
  exit 2
fi
target=$1
version=2.3.1

case $target in
  x86_64-pc-windows-msvc)
    archive=oidn-$version.x64.windows.zip
    sha256=61f579986d5b5c0e2f3f96db46869a77191f45bc001e558c3d91450b053894f0 ;;
  x86_64-unknown-linux-gnu)
    archive=oidn-$version.x86_64.linux.tar.gz
    sha256=379c6879880d856d354b99afe73d7e92eac0350df1be7a2046263e43ad040049 ;;
  aarch64-apple-darwin)
    archive=oidn-$version.arm64.macos.tar.gz
    sha256=4174eaa3c26251a50922596ef6417ef3b7227139e332ce169f75768cdb4050fb ;;
  x86_64-apple-darwin)
    archive=oidn-$version.x86_64.macos.tar.gz
    sha256=04f0f428de3a9926ca9ad1919e49e3b50c96931f92c129bfafd2b2304da00b53 ;;
  *)
    echo "error: no Open Image Denoise archive for $target" >&2
    exit 1 ;;
esac

mkdir -p "$2"
out=$(cd "$2" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

curl --fail --silent --show-error --location --retry 3 \
  --output "$work/$archive" "https://github.com/RenderKit/oidn/releases/download/v$version/$archive"
if command -v sha256sum >/dev/null; then
  actual=$(sha256sum "$work/$archive" | cut -d' ' -f1)
else
  actual=$(shasum -a 256 "$work/$archive" | cut -d' ' -f1)
fi
if [[ $actual != "$sha256" ]]; then
  echo "error: $archive has SHA-256 $actual, expected $sha256" >&2
  exit 1
fi

mkdir "$work/x"
if [[ $archive == *.zip ]]; then
  7z x -bso0 -bsp0 -o"$work/x" "$work/$archive"
else
  tar -xzf "$work/$archive" -C "$work/x"
fi
root=$(echo "$work"/x/oidn-*)

rm -rf "$out"
mkdir -p "$out/doc"
if [[ $target == *windows* ]]; then
  cp "$root"/bin/*.dll "$out/"
else
  # The versioned files and the names the loader asks for; symlinks stay symlinks (the packages are tar.gz on these platforms).
  # They stay in a `lib/` folder: the libraries find each other through an rpath of `$ORIGIN/../lib` (`@loader_path/../lib`).
  mkdir "$out/lib"
  find "$root/lib" -maxdepth 1 \( -name '*.so*' -o -name '*.dylib' \) -exec cp -P {} "$out/lib/" \;
fi
cp "$root"/doc/LICENSE.txt "$root"/doc/third-party-programs*.txt "$out/doc/"
echo "$out"
