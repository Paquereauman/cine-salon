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

mkdir -p "$bin_dir" "$applications_dir"

# Programme déjà compilé à côté du script, sinon la dernière version publiée sur GitHub.
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
if [ -f "$script_dir/cine-salon-linux" ]; then
  cp "$script_dir/cine-salon-linux" "$tmp/cine-salon"
else
  echo "Téléchargement de Ciné Salon…"
  curl -fL --retry 3 --progress-bar -o "$tmp/cine-salon" "https://github.com/Paquereauman/cine-salon/releases/latest/download/cine-salon-linux"
fi
chmod 0755 "$tmp/cine-salon"
if ! ldconfig -p | grep -q 'libasound\.so\.2'; then sudo dnf install -y alsa-lib; fi   # sons des menus
"$tmp/cine-salon" --version >/dev/null   # un fichier abîmé n'est pas installé
install -m 0755 "$tmp/cine-salon" "$app_bin.new"
mv -f "$app_bin.new" "$app_bin"          # fonctionne même si Ciné Salon est ouvert

echo "Lecteur et codecs vidéo : installation et mise à jour…"
"$app_bin" --codecs || echo "Les codecs sont incomplets : réessaie plus tard dans Réglages, Codecs vidéo." >&2

"$app_bin" --install-icon || true

cat > "$desktop_file" <<EOF
[Desktop Entry]
Type=Application
Name=Ciné Salon
Exec=$app_bin
Icon=cine-salon
StartupWMClass=cine-salon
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

echo "Ciné Salon est installé. Ouvre-le depuis le menu des applications."
