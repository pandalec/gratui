#!/usr/bin/env bash
# Builds the pacman repo for one gratui release: one package per
# architecture, packaged from the prebuilt release tarballs, plus the
# repo-add databases. Runs the packaging inside an archlinux:base-devel
# container so the runner does not need pacman tools installed.
#
# usage: make-arch-repo.sh <tag> <dist-dir> <out-dir>
set -euo pipefail

tag="$1"
dist="$(realpath "$2")"
out="$(realpath -m "$3")"
pkgver="${tag#v}"

build_arch() {
  local arch="$1" binarch="$2"
  local dir="${out}/${arch}"
  local tarball="gratui-${tag}-linux-${binarch}.tar.gz"
  local sum
  sum="$(sha256sum "${dist}/${tarball}" | cut -d' ' -f1)"
  mkdir -p "${dir}"
  cp "${dist}/${tarball}" "${dir}/"

  cat > "${dir}/PKGBUILD" <<EOF
pkgname=gratui
pkgver=${pkgver}
pkgrel=1
pkgdesc="Terminal UI for Gradle tasks"
arch=(${arch})
url="https://github.com/pandalec/gratui"
license=(MIT)
depends=(glibc)
# binaries are already stripped in the release artifacts
options=(!strip)
source=("${tarball}")
sha256sums=('${sum}')

package() {
  install -Dm755 "gratui-${tag}-linux-${binarch}/gratui" "\$pkgdir/usr/bin/gratui"
  install -Dm644 "gratui-${tag}-linux-${binarch}/LICENSE" "\$pkgdir/usr/share/licenses/gratui/LICENSE"
  install -Dm644 "gratui-${tag}-linux-${binarch}/README.md" "\$pkgdir/usr/share/doc/gratui/README.md"
  rm -rf "\$pkgdir/usr/src"
}
EOF

  docker run --rm -v "${dir}":/work -w /work archlinux:base-devel \
    bash -ec "useradd -m builder && chown -R builder:builder /work && runuser -u builder -- makepkg -f -A --nodeps --noconfirm"
  rm -rf "${dir}/pkg" "${dir}/src" "${dir}/${tarball}"

  local pkgfile="gratui-${pkgver}-1-x86_64.pkg.tar.zst"
  if [[ "${arch}" != x86_64 ]]; then
    # makepkg stamps the host arch into the package. The PKGBUILD only
    # repackages a prebuilt binary, so rewrite the metadata instead of
    # cross-building: fix arch fields and regenerate .MTREE checksums.
    local newfile="gratui-${pkgver}-1-${arch}.pkg.tar.zst"
    local tmp
    tmp="$(mktemp -d)"
    tar -I zstd -xf "${dir}/${pkgfile}" -C "${tmp}"
    sed -i "s/^arch = x86_64\$/arch = ${arch}/" "${tmp}/.PKGINFO"
    sed -i "s/^pkgarch = x86_64\$/pkgarch = ${arch}/" "${tmp}/.BUILDINFO"
    (
      cd "${tmp}"
      find . -mindepth 1 -print0 | LC_ALL=C sort -z \
        | LANG=C bsdtar -cnf - --format=mtree \
          --options='!all,use-set,type,uid,gid,mode,time,size,sha256,link' \
          --null --files-from - --exclude .MTREE \
        | gzip -c -f -n > .MTREE
      tar -I zstd -cf "${dir}/${newfile}" .PKGINFO .BUILDINFO .MTREE usr
    )
    rm "${dir}/${pkgfile}"
    rm -rf "${tmp}"
  fi

  docker run --rm -v "${dir}":/work -w /work archlinux:base-devel \
    bash -ec "repo-add gratui.db.tar.gz gratui-*.pkg.tar.zst && rm -f gratui.db.old gratui.files.old"

  # GitHub Pages does not reliably serve git symlinks; store the
  # databases the symlinks point to as regular files.
  cp -L "${dir}/gratui.db" "${dir}/gratui.db.copy"
  mv "${dir}/gratui.db.copy" "${dir}/gratui.db"
  cp -L "${dir}/gratui.files" "${dir}/gratui.files.copy"
  mv "${dir}/gratui.files.copy" "${dir}/gratui.files"
}

build_arch x86_64 amd64
build_arch aarch64 arm64
