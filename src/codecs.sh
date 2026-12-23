# Composants vidéo pour Fedora et Nobara. Lancé en administrateur par « cine-salon --codecs » ou par Réglages.
# Arguments : « sw » s'il manque des décodeurs, « hw » si la carte graphique ne décode pas.
# N'enlève aucune application : pas de --allowerasing, et une étape ratée n'arrête pas les autres.
export LC_ALL=C.UTF-8
if ! command -v dnf >/dev/null 2>&1; then
  echo "Installation automatique prévue pour Nobara et Fedora seulement."
  exit 3
fi
say() { echo "== $*"; }
# Un dépôt tiers en panne ne doit pas bloquer le reste.
opts=(-y '--setopt=*.skip_if_unavailable=1')
if dnf -q repolist --enabled 2>/dev/null | grep -qi '^brave'; then opts+=('--disablerepo=*brave*'); fi
run() { dnf "${opts[@]}" "$@"; }
has() { rpm -q "$1" >/dev/null 2>&1; }
available() { [ -n "$(run -q repoquery --available "$1" 2>/dev/null | grep "^$1")" ]; }
id="$(. /etc/os-release; echo "$ID")"

# RPM Fusion porte les codecs complets sur Fedora ; Nobara a déjà ses propres dépôts.
rpmfusion() {
  available "$1" && return 0
  [ "$id" = fedora ] || return 1
  say "Ajout du dépôt RPM Fusion"
  run install "https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-$(rpm -E %fedora).noarch.rpm" \
              "https://mirrors.rpmfusion.org/nonfree/fedora/rpmfusion-nonfree-release-$(rpm -E %fedora).noarch.rpm"
  available "$1"
}

if ! command -v mpv >/dev/null 2>&1; then say "Installation de mpv"; run install mpv; fi

say "Mise à jour du lecteur et des pilotes vidéo"
mapfile -t names < <(rpm -qa --qf '%{NAME}\n' | grep -E '^(mpv|mpv-libs|ffmpeg.*|libav(codec|format|util|filter|device).*|libsw(scale|resample).*|libplacebo|libdav1d|mesa-.*|libva|libva-.*|intel-media-driver)$' | sort -u)
[ "${#names[@]}" -eq 0 ] || run upgrade "${names[@]}"

for need in "$@"; do
  case "$need" in
    sw)
      say "Décodeurs complets (HEVC, H.264, AC3, DTS…)"
      if has libavcodec-free || ! has ffmpeg-libs; then
        if rpmfusion libavcodec-freeworld; then run install libavcodec-freeworld
        else run install ffmpeg-libs; fi
      fi ;;
    hw)
      vendors="$(cat /sys/class/drm/card*/device/vendor 2>/dev/null)"
      case "$vendors" in *0x1002*)
        say "Décodage par la carte AMD"
        if ! has mesa-va-drivers-freeworld && rpmfusion mesa-va-drivers-freeworld; then
          run install mesa-va-drivers-freeworld || run swap mesa-va-drivers mesa-va-drivers-freeworld
        fi ;;
      esac
      case "$vendors" in *0x8086*)
        say "Décodage par la carte Intel"
        if ! has intel-media-driver && rpmfusion intel-media-driver; then run install intel-media-driver; fi ;;
      esac ;;
  esac
done
say "Terminé"
exit 0
