#!/bin/sh
# install.sh must refuse a download it cannot verify. Uses a fake curl, so no network.
set -eu
installer="$(cd "$(dirname "$0")/.." && pwd)/install.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir "$work/fake"
printf '#!/bin/sh\necho fake\n' > "$work/iosforge"
chmod +x "$work/iosforge"
tar czf "$work/release.tgz" -C "$work" iosforge
cat > "$work/fake/curl" <<EOF
#!/bin/sh
case "\$3" in
  *SHA256SUMS) cp "$work/sums" "\$3" ;;
  *) cp "$work/release.tgz" "\$3" ;;
esac
EOF
chmod +x "$work/fake/curl"
good="$(sha256sum "$work/release.tgz" | cut -d ' ' -f 1)"

try() {
  rm -rf "$work/bin"
  echo "$2" > "$work/sums"
  PATH="$work/fake:$PATH" IOSFORGE_BIN_DIR="$work/bin" sh < "$installer" > "$work/log" 2>&1 || true
  if [ -e "$work/bin/iosforge" ]; then got=installed; else got=refused; fi
  [ "$got" = "$1" ] || { echo "FAIL: $3: $got, expected $1"; cat "$work/log"; exit 1; }
  echo "PASS: $3: $got"
}
try installed "$good  iosforge-linux-x86_64.tar.gz" "matching checksum"
try refused "0000  iosforge-linux-x86_64.tar.gz" "wrong checksum"
try refused "$good  another-file.tar.gz" "missing checksum"
