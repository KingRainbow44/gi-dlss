#!/usr/bin/env bash
# Builds the GitHub release: dist/gidlss-<version>.zip, dist/gidlss-<version>-symbols.zip, dist/SHA256SUMS.txt.
set -euo pipefail

die() {
    echo "error: $*" >&2
    rm -f "$dist"/gidlss-*.zip.tmp "$dist/SHA256SUMS.txt.tmp" "$dist"/*.mtree
    exit 1
}

case "$(uname -s)" in
    MINGW* | MSYS* | CYGWIN*) ;;
    *)
        echo "error: build.sh runs in Git Bash on Windows; gi-dlss needs MSVC and the Windows SDK" >&2
        exit 1
        ;;
esac

dist=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$dist")
stage="$dist/release"
triple=x86_64-pc-windows-msvc
# Own target dir: the release RUSTFLAGS would otherwise force full rebuilds of dev builds.
target_dir="$root/target/dist"
bin="$target_dir/$triple/release"
streamline=(sl.interposer.dll sl.common.dll sl.dlss_g.dll sl.reflex.dll sl.pcl.dll nvngx_dlssg.dll nis.license.txt nvngx_dlss.license.txt reflex.license.txt)
# Windows' bsdtar, not Git's GNU tar: it writes zips, the same ones build.bat makes.
tar_exe="$(cygpath -u "${SYSTEMROOT:-C:\\Windows}")/System32/tar.exe"

# Old outputs go first, so a failed run never leaves a stale zip to upload.
rm -f "$dist"/gidlss-*.zip "$dist"/gidlss-*.zip.tmp "$dist/SHA256SUMS.txt" "$dist/SHA256SUMS.txt.tmp" "$dist"/*.mtree

[ -x "$tar_exe" ] || die "$tar_exe not found, Windows 10 1803 or later ships it"
for file in third_party/ngx/lib/nvsdk_ngx_d.lib third_party/ngx/bin/nvngx_dlss.dll third_party/streamline/LICENSE-streamline.txt "${streamline[@]/#/third_party/streamline/bin/}"; do
    [ -f "$root/$file" ] || die "$file is missing, run scripts/fetch_sdks.ps1 first"
done
[ -f "$root/scripts/linux/install.sh" ] || die "scripts/linux/install.sh is missing, the release zip ships it for Linux users"
# A CR anywhere breaks the script under bash with "$'\r': command not found".
! grep -q $'\r' "$root/scripts/linux/install.sh" || die "scripts/linux/install.sh has CRLF line endings, convert it to LF"

# Later remaps win, so the narrower ones come last; keeps the builder's username out of panic strings.
us=$'\x1f'
flags="--remap-path-prefix=$USERPROFILE=~"
[ -z "${CARGO_HOME:-}" ] || flags+="$us--remap-path-prefix=$CARGO_HOME=cargo"
[ -z "${RUSTUP_HOME:-}" ] || flags+="$us--remap-path-prefix=$RUSTUP_HOME=rustup"
export CARGO_ENCODED_RUSTFLAGS="$flags$us--remap-path-prefix=$(cygpath -w "$root")=gi-dlss$us-Clink-arg=/PDBALTPATH:%_PDB%"
unset CARGO_BUILD_TARGET CARGO_TARGET_DIR

cd "$root"
cargo build --release --locked --workspace --target "$triple" --target-dir "$(cygpath -w "$target_dir")" || die "cargo build failed"
pkgid=$(cargo pkgid -p gi_dlss) || die "cargo pkgid -p gi_dlss failed"
# pkgid ends in #<version> or #<name>@<version>.
version=${pkgid##*[#@]}
[ -n "$version" ] && [ "$version" != "$pkgid" ] || die "no version in cargo pkgid output $pkgid"
zip="gidlss-$version.zip"
symbols="gidlss-$version-symbols.zip"

for file in gi_dlss.dll gidlss-installer.exe; do
    for profile in "$USERPROFILE" "${USERPROFILE//\\//}"; do
        ! grep -aiqF "$profile" "$bin/$file" || die "$file still holds $profile, check the --remap-path-prefix flags"
    done
done

rm -rf "$stage"
[ ! -e "$stage" ] || die "could not clear $stage, close whatever holds files in it"
mkdir -p "$stage/ngx" "$stage/streamline" "$stage/licenses"
cp "$bin/gidlss-installer.exe" "$stage/"
cp "$bin/gi_dlss.dll" "$stage/Astrolabe.dll"
cp scripts/linux/install.sh "$stage/"
cp third_party/ngx/bin/nvngx_dlss.dll "$stage/ngx/"
cp "${streamline[@]/#/third_party/streamline/bin/}" "$stage/streamline/"
cp third_party/streamline/LICENSE-streamline.txt "$stage/licenses/"
find third_party/licenses -maxdepth 1 -type f -exec cp {} "$stage/licenses/" \;

# mtree sets Unix modes NTFS cannot carry; without it unzip leaves every file world-writable.
mtree="$dist/release.mtree"
{
    echo '#mtree'
    echo 'gidlss-installer.exe type=file mode=0755 contents=gidlss-installer.exe'
    echo 'Astrolabe.dll type=file mode=0644 contents=Astrolabe.dll'
    echo 'install.sh type=file mode=0755 contents=install.sh'
    for dir in ngx streamline licenses; do
        echo "$dir/ type=dir mode=0755"
        (cd "$stage/$dir" && find . -maxdepth 1 -type f -printf '%f\n' | LC_ALL=C sort -f) | while read -r name; do
            echo "$dir/$name type=file mode=0644 contents=$dir/$name"
        done
    done
} > "$mtree"
(cd "$stage" && "$tar_exe" --format zip -c -f "$(cygpath -w "$dist/$zip.tmp")" "@$(cygpath -w "$mtree")") || die "tar could not write $zip"

printf '#mtree\ngi_dlss.pdb type=file mode=0644 contents=gi_dlss.pdb\ngidlss_installer.pdb type=file mode=0644 contents=gidlss_installer.pdb\n' > "$mtree"
(cd "$bin" && "$tar_exe" --format zip -c -f "$(cygpath -w "$dist/$symbols.tmp")" "@$(cygpath -w "$mtree")") || die "tar could not write $symbols"
rm -f "$mtree"

# Two spaces and LF, the format sha256sum -c reads; the same file build.bat writes.
(cd "$dist" && for name in "$zip" "$symbols"; do
    echo "$(sha256sum < "$name.tmp" | cut -d' ' -f1)  $name"
done > SHA256SUMS.txt.tmp) || die "could not hash the zips"
mv -f "$dist/$zip.tmp" "$dist/$zip"
mv -f "$dist/$symbols.tmp" "$dist/$symbols"
mv -f "$dist/SHA256SUMS.txt.tmp" "$dist/SHA256SUMS.txt"

echo
echo "$dist/$zip:"
"$tar_exe" -t -f "$dist/$zip"
echo
cat "$dist/SHA256SUMS.txt"
