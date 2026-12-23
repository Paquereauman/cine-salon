#!/usr/bin/env bash
set -euo pipefail

if [ "$(id -u)" -eq 0 ]; then
  echo "Lance ce script en utilisateur normal, pas en root." >&2
  exit 1
fi

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
bin_dir="$HOME/.local/bin"
applications_dir="$HOME/.local/share/applications"
desktop_file="$applications_dir/cine-salon.desktop"
app_bin="$bin_dir/cine-salon"

packages=(mpv)
# Sans programme déjà compilé à côté du script, il faut de quoi le compiler.
if [ ! -f "$script_dir/cine-salon-linux" ]; then
  packages+=(gcc pkgconf-pkg-config systemd-devel)
fi
missing=()
for package in "${packages[@]}"; do
  rpm -q "$package" >/dev/null 2>&1 || missing+=("$package")
done
if [ ! -f "$script_dir/cine-salon-linux" ] && ! command -v cargo >/dev/null 2>&1; then
  missing+=(cargo)
fi
if ((${#missing[@]} > 0)); then
  echo "Installation des paquets manquants : ${missing[*]}"
  sudo dnf install -y "${missing[@]}"
fi

mkdir -p "$bin_dir" "$applications_dir"

if [ -f "$script_dir/cine-salon-linux" ]; then
  source_bin="$script_dir/cine-salon-linux"
else
  build_dir="$HOME/.cache/cine-salon-build"
  CARGO_TARGET_DIR="$build_dir" cargo build --release --manifest-path "$script_dir/Cargo.toml"
  source_bin="$build_dir/release/cine-salon"
fi

install -m 0755 "$source_bin" "$app_bin"

cat > "$desktop_file" <<EOF
[Desktop Entry]
Type=Application
Name=Ciné Salon
Exec=$app_bin
Categories=AudioVideo;Video;
Terminal=false
EOF

if command -v firewall-cmd >/dev/null 2>&1 && [ "$(firewall-cmd --state 2>/dev/null || true)" = "running" ]; then
  # Hypothèse : si plusieurs zones sont actives, on retient la première renvoyée par firewalld.
  zone="$(firewall-cmd --get-active-zones 2>/dev/null | awk '/^[^[:space:]]/ { print $1; exit }')"
  if [ -n "$zone" ] && ! (sudo firewall-cmd --zone="$zone" --permanent --query-port=8790/tcp >/dev/null 2>&1 && sudo firewall-cmd --zone="$zone" --query-port=8790/tcp >/dev/null 2>&1); then
    read -r -p "Ouvrir le port 8790/tcp dans la zone firewalld « $zone » ? [o/N] " answer || answer=""
    case "${answer,,}" in
      o|oui)
        sudo firewall-cmd --zone="$zone" --add-port=8790/tcp
        sudo firewall-cmd --zone="$zone" --permanent --add-port=8790/tcp
        ;;
    esac
  fi
fi

echo "Ciné Salon est installé : $app_bin"
