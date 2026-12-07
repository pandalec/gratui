#!/usr/bin/env bash
# Builds the gratui packages for the general pandale pacman repo:
# one package per architecture, packaged from the prebuilt release
# tarballs, merged additively into the existing repo state (other
# packages and the databases are kept, older gratui versions are
# dropped). All pacman tooling runs inside an archlinux:base-devel
# container; the host only needs docker (the CI runner has neither
# bsdtar nor repo-add, and its uid differs from the container's
# builder user).
#
# usage: make-arch-repo.sh <tag> <dist-dir> <out-dir> [seckey] [keyid]
#
# <out-dir>/<arch> may already contain the published repo state;
# the new packages are added to it and the pandale databases are
# updated in place. With <seckey> (path to an armored secret signing
# key) every package file gets a detached .sig and the databases are
# signed via repo-add, so the repo works with SigLevel = Required.
# <keyid> is only needed when <seckey> holds more than one key.
# SIGN_PASS gives the key's passphrase (passphrase-less keys need
# nothing).
set -euo pipefail

tag="$1"
dist="$(realpath "$2")"
out="$(realpath -m "$3")"
seckey="${4:-}"
if [[ -n "${seckey}" ]]; then
  seckey="$(realpath "${seckey}")"
  [[ -f "${seckey}" ]] || { echo "signing key not found: ${seckey}" >&2; exit 1; }
fi
keyid="${5:-}"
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

  cat > "${dir}/.build.sh" <<EOF
set -euo pipefail
ARCH='${arch}'
TARBALL='${tarball}'
PKGVER='${pkgver}'
HOST_UID='$(id -u)'
HOST_GID='$(id -g)'
SIGN_KEY='${seckey:+/seckey.asc}'
SIGN_KEYID='${keyid}'
SIGN_PASS='${SIGN_PASS:-}'
EOF
  cat >> "${dir}/.build.sh" <<'EOF'
useradd -m builder
chown -R builder:builder /work
runuser -u builder -- makepkg -f -A --nodeps --noconfirm
rm -rf /work/pkg /work/src "/work/${TARBALL}"

if [[ "${ARCH}" != x86_64 ]]; then
  # makepkg stamps the host arch into the package. The PKGBUILD only
  # repackages a prebuilt binary, so rewrite the metadata instead of
  # cross-building: fix arch fields and regenerate .MTREE checksums.
  pkgfile="gratui-${PKGVER}-1-x86_64.pkg.tar.zst"
  newfile="gratui-${PKGVER}-1-${ARCH}.pkg.tar.zst"
  tmp="$(mktemp -d)"
  bsdtar -xf "/work/${pkgfile}" -C "${tmp}"
  sed -i "s/^arch = x86_64$/arch = ${ARCH}/" "${tmp}/.PKGINFO"
  sed -i "s/^pkgarch = x86_64$/pkgarch = ${ARCH}/" "${tmp}/.BUILDINFO"
  (
    cd "${tmp}"
    find . -mindepth 1 -print0 | LC_ALL=C sort -z \
      | LANG=C bsdtar -cnf - --format=mtree \
        --options='!all,use-set,type,uid,gid,mode,time,size,sha256,link' \
        --null --files-from - --exclude .MTREE \
      | gzip -c -f -n > .MTREE
    bsdtar -caf "/work/${newfile}" .PKGINFO .BUILDINFO .MTREE usr
  )
  rm "/work/${pkgfile}"
  rm -rf "${tmp}"
fi

# The work dir may carry the published repo state. Drop older gratui
# versions from it: repo-add replaces their db entries, but the stale
# package files would linger on the server.
newpkg="gratui-${PKGVER}-1-${ARCH}.pkg.tar.zst"
find . -maxdepth 1 -name 'gratui-*.pkg.tar.zst*' ! -name "${newpkg}*" -delete

if [[ -n "${SIGN_KEY}" ]]; then
  # /tmp, not /work: the gnupg home must not leak into the published
  # repo directory.
  export GNUPGHOME=/tmp/gnupg
  mkdir -p "${GNUPGHOME}"
  chmod 700 "${GNUPGHOME}"
  gpg --batch --import /seckey.asc
  sign=(--batch --yes --detach-sign)
  if [[ -n "${SIGN_KEYID}" ]]; then
    sign+=(--local-user "${SIGN_KEYID}")
  fi
  if [[ -n "${SIGN_PASS}" ]]; then
    # Loopback for our own calls; this also leaves the key unlocked in
    # the agent so repo-add's gpgme signing below succeeds.
    sign+=(--pinentry-mode loopback --passphrase "${SIGN_PASS}")
  fi
  for pkg in gratui-*.pkg.tar.zst; do
    gpg "${sign[@]}" --output "${pkg}.sig" "${pkg}"
  done
  repo_add=(--sign)
  if [[ -n "${SIGN_KEYID}" ]]; then
    repo_add+=(--key "${SIGN_KEYID}")
  fi
  repo-add "${repo_add[@]}" pandale.db.tar.gz gratui-*.pkg.tar.zst
else
  repo-add pandale.db.tar.gz gratui-*.pkg.tar.zst
fi

rm -f pandale.db.old pandale.files.old
# GitHub Pages does not reliably serve git symlinks; store the
# databases the symlinks point to as regular files.
for db in pandale.db pandale.files; do
  cp -L "${db}" "${db}.copy" && mv "${db}.copy" "${db}"
done
if [[ -n "${SIGN_KEY}" ]]; then
  for db in pandale.db.sig pandale.files.sig; do
    cp -L "${db}" "${db}.copy" && mv "${db}.copy" "${db}"
  done
fi
chown -R "${HOST_UID}:${HOST_GID}" /work
rm /work/.build.sh
EOF

  local -a run_args=(--rm -v "${dir}":/work -w /work)
  if [[ -n "${seckey}" ]]; then
    run_args+=(-v "${seckey}":/seckey.asc:ro -e SIGN_PASS="${SIGN_PASS:-}")
  fi
  docker run "${run_args[@]}" archlinux:base-devel bash /work/.build.sh
}

build_arch x86_64 amd64
build_arch aarch64 arm64
