#!/usr/bin/env bash
# Install a CortexCode server node on a Linux server (node/README.md). Read it before running it;
# the app shows the same steps one by one.
#
#   sudo bash install.sh '<invitation>'
#
# <invitation>: Settings > Mesh > Make an invitation > Copy, on the person's computer (one hour,
# one computer). The node joins with it on its first start and forgets it after.
#
# What it does, nothing else:
#   1. a system user `cortexcode` (home /var/lib/cortexcode-node), in the `docker` group;
#   2. the released frame for this machine (linux-x64 or linux-arm64) from the catalog, checked
#      against the catalog's SHA-256, into /opt/cortexcode-node;
#   3. the node's plugins (node/plugins.txt) from the catalog, each checked the same way, into
#      /opt/cortexcode-node/packages as <id>@<version>.ccplugin;
#   4. /opt/cortexcode-node/cortex.toml with the invitation, and the systemd unit, started.
set -euo pipefail

repo="${CORTEX_RELEASE_REPO:-agentbusiness/CortexCode}"
catalog_url="https://github.com/$repo/releases/download/catalog/catalog.json"
prefix=/opt/cortexcode-node
home=/var/lib/cortexcode-node
plugins=(memory-irongraph source-manager stats updater tools container mesh preview publish)

die() { echo "install: $*" >&2; exit 1; }

[ "$(id -u)" = 0 ] || die "run it with sudo"
invitation="${1:-}"
[ -n "$invitation" ] || die "give the invitation from Settings > Mesh on your computer: sudo bash install.sh '<invitation>'"
for tool in curl jq tar sha256sum systemctl; do command -v "$tool" >/dev/null || die "$tool is needed"; done
command -v docker >/dev/null || echo "install: Docker is not installed; publishing to this server needs it (https://docs.docker.com/engine/install/)" >&2

case "$(uname -m)" in
  x86_64 | amd64) platform=linux-x64 ;;
  aarch64 | arm64) platform=linux-arm64 ;;
  *) die "$(uname -m) is not a platform CortexCode is released for" ;;
esac

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# fetch <url> <file> <sha256>: download and check.
fetch() {
  curl -fsSL --retry 3 -o "$2" "$1" || die "cannot download $1"
  echo "$3  $2" | sha256sum -c --quiet - || die "$(basename "$2") does not match the catalog's checksum"
}

echo "install: reading the catalog"
curl -fsSL --retry 3 -o "$work/catalog.json" "$catalog_url" || die "cannot read $catalog_url"

echo "install: the user cortexcode"
id cortexcode >/dev/null 2>&1 || useradd --system --home-dir "$home" --create-home --shell /usr/sbin/nologin cortexcode
getent group docker >/dev/null && usermod -aG docker cortexcode
mkdir -p "$prefix/packages" "$home"
chown cortexcode:cortexcode "$home"
# Where publish keeps what it deploys here (the proxy's Caddyfile, sites, the gate): the node's
# user writes it without sudo.
mkdir -p /opt/cortex/caddy /opt/cortex/sites /opt/cortex/bin /opt/cortex/gate/sites
chown -R cortexcode:cortexcode /opt/cortex

echo "install: the frame for $platform"
url="$(jq -r --arg p "$platform" '.frame.files[$p].frame.url // empty' "$work/catalog.json")"
sum="$(jq -r --arg p "$platform" '.frame.files[$p].frame.sha256 // empty' "$work/catalog.json")"
[ -n "$url" ] && [ -n "$sum" ] || die "the catalog has no frame for $platform"
fetch "$url" "$work/frame.tar.gz" "$sum"
mkdir -p "$work/frame"
tar -xzf "$work/frame.tar.gz" -C "$work/frame"
binary="$(find "$work/frame" -type f -name CortexCode | head -n 1)"
[ -n "$binary" ] || die "the frame archive has no CortexCode binary"
install -m 0755 "$binary" "$prefix/CortexCode"

echo "install: the node's plugins"
rm -f "$prefix/packages/"*.ccplugin
for id in "${plugins[@]}"; do
  version="$(jq -r --arg id "$id" '.plugins[$id].version // empty' "$work/catalog.json")"
  url="$(jq -r --arg id "$id" --arg p "$platform" '.plugins[$id].files[$p].url // .plugins[$id].files.any.url // empty' "$work/catalog.json")"
  sum="$(jq -r --arg id "$id" --arg p "$platform" '.plugins[$id].files[$p].sha256 // .plugins[$id].files.any.sha256 // empty' "$work/catalog.json")"
  [ -n "$version" ] && [ -n "$url" ] && [ -n "$sum" ] || die "the catalog has no $id for $platform"
  fetch "$url" "$work/$id.ccplugin" "$sum"
  install -m 0644 "$work/$id.ccplugin" "$prefix/packages/$id@$version.ccplugin"
  echo "install:   $id $version"
done

echo "install: the configuration and the service"
escaped="$(printf '%s' "$invitation" | sed 's/[\\"]/\\&/g')"
cat > "$prefix/cortex.toml" <<EOF
# A server node's frame configuration (node/README.md in the CortexCode repository).
[frame]
port = 0
ui = false
packages = "packages"

[plugin.mesh.config]
join = "$escaped"
serve_members = ["publish.", "container."]
EOF
chmod 0640 "$prefix/cortex.toml"
chown root:cortexcode "$prefix/cortex.toml"
# Docker's group, when Docker is installed (a unit naming a group that does not exist fails).
docker_group=""
getent group docker >/dev/null && docker_group="SupplementaryGroups=docker"
cat > /etc/systemd/system/cortexcode-node.service <<EOF
[Unit]
Description=CortexCode server node (a member of the person's mesh)
After=network-online.target docker.service
Wants=network-online.target

[Service]
Type=simple
User=cortexcode
Group=cortexcode
$docker_group
ExecStart=/opt/cortexcode-node/CortexCode --headless --config /opt/cortexcode-node/cortex.toml --home /var/lib/cortexcode-node
Restart=on-failure
RestartSec=5
TimeoutStopSec=30
AmbientCapabilities=CAP_NET_BIND_SERVICE
NoNewPrivileges=true
ProtectSystem=full
ProtectHome=true
ReadWritePaths=/var/lib/cortexcode-node /opt/cortexcode-node /opt/cortex
Environment=CORTEX_LOG=info
Environment=HOME=/var/lib/cortexcode-node

[Install]
WantedBy=multi-user.target
EOF
systemctl daemon-reload
systemctl enable --now cortexcode-node.service
echo "install: done. In a minute this server shows in Settings > Mesh on your computer."
