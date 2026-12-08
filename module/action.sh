#!/system/bin/sh
# AutoCut Charger - KernelSU Action Button quick controller
MODDIR="${0%/*}"
CTL="$MODDIR/bin/autocutctl"
[ -x "$CTL" ] || CTL="$MODDIR/bin/autocut"

"$CTL" status || true
echo ""
echo "------------------------------------------------"
echo "Kontrol Cepat Tombol Volume (6 detik):"
echo "  [Volume +] Putar preset batas (75/80/85/90/95%)"
echo "  [Volume -] Aktifkan / Nonaktifkan AutoCut"
echo "------------------------------------------------"

EVT_TMP="/data/adb/autocut/.action_evt.tmp"
rm -f "$EVT_TMP"

KEY_PRESSED=""
if command -v getevent >/dev/null 2>&1; then
  getevent -lq > "$EVT_TMP" 2>/dev/null &
  GPID=$!
  i=0
  while [ "$i" -lt 6 ]; do
    sleep 1
    if grep -qE "KEY_VOLUMEUP[[:space:]]+DOWN|0073[[:space:]]+00000001" "$EVT_TMP" 2>/dev/null; then
      KEY_PRESSED="UP"
      break
    fi
    if grep -qE "KEY_VOLUMEDOWN[[:space:]]+DOWN|0072[[:space:]]+00000001" "$EVT_TMP" 2>/dev/null; then
      KEY_PRESSED="DOWN"
      break
    fi
    i=$((i + 1))
  done
  kill "$GPID" 2>/dev/null || true
  wait "$GPID" 2>/dev/null || true
fi
rm -f "$EVT_TMP"

case "$KEY_PRESSED" in
  UP)
    CUR_STOP="$("$CTL" config 2>/dev/null | sed -n 's/^stop_level=//p' | head -n 1)"
    case "$CUR_STOP" in
      75) NEXT_STOP=80 ;;
      80) NEXT_STOP=85 ;;
      85) NEXT_STOP=90 ;;
      90) NEXT_STOP=95 ;;
      *) NEXT_STOP=75 ;;
    esac
    echo "[Volume +] Mengatur batas AutoCut ke ${NEXT_STOP}%..."
    "$CTL" set "$NEXT_STOP"
    ;;
  DOWN)
    CUR_EN="$("$CTL" config 2>/dev/null | sed -n 's/^enabled=//p' | head -n 1)"
    if [ "$CUR_EN" = "true" ]; then
      echo "[Volume -] Menonaktifkan AutoCut..."
      "$CTL" disable
    else
      echo "[Volume -] Mengaktifkan AutoCut..."
      "$CTL" enable
    fi
    ;;
  *)
    echo "Tidak ada tombol ditekan."
    echo "Tips: Buka WebUI di KernelSU Manager atau jalankan 'su -c autocut' untuk kontrol penuh."
    ;;
esac

exit 0
