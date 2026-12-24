#!/bin/sh
# Local builds only. Do not publish from a developer checkout.
set -eu
cd "$(dirname "$0")/.."
version=$(awk -F '"' '/^version = /{print $2;exit}' Cargo.toml)
test -n "$version"
platform=${1:-linux/$(uname -m)}
case "$platform" in
 linux/x86_64) platform=linux/amd64 ;;
 linux/aarch64) platform=linux/arm64 ;;
 linux/arm64|linux/amd64) ;;
 *) echo "Use linux/arm64 or linux/amd64" >&2; exit 2 ;;
esac
image="kubedog-helper:$version-${platform#linux/}"
docker buildx build --load --provenance=false --sbom=false --platform "$platform" --build-arg VERSION="$version" -t "$image" helper
docker run --platform "$platform" --rm --network none --read-only --cap-drop ALL --security-opt no-new-privileges "$image" sh -ec '
 test "$(id -u)" = 65532
 test "$(cat /etc/kubedog-helper-version)" = "$1"
 for tool in curl openssl dig tcpdump ip ping nc mtr socat jq conntrack nft ethtool iperf3; do command -v "$tool"; done
' sh "$version"
docker image inspect --format '{{.Id}} {{.Size}} bytes' "$image"
docker run --platform "$platform" --rm --network none --user 12345:12345 --read-only --cap-drop ALL --security-opt no-new-privileges "$image" sh -ec '
 test "$(id -u)" = 12345
 printf "GET / HTTP/1.0\r\n\r\n" | base64 | base64 -d | grep -q GET
 test -s /etc/kubedog-packages
'
if [ -n "${2:-}" ]; then
    mkdir -p "$2"
    docker save -o "$2/kubedog-helper-$version-${platform%/*}-${platform#*/}.tar" "$image"
fi
