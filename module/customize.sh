#!/system/bin/sh
# AutoCut Charger - KernelSU customize.sh (Advan X1 / MediaTek MT6789)

SKIPUNZIP=0

if [ "$ARCH" != "arm64" ]; then
  abort "! AutoCut Charger untuk Advan X1 membutuhkan arsitektur ARM64 (terdeteksi: $ARCH)."
fi

MODEL="$(getprop ro.product.model 2>/dev/null)"
DEVICE="$(getprop ro.product.device 2>/dev/null)"
PRODUCT="$(getprop ro.product.name 2>/dev/null)"
HARDWARE="$(getprop ro.hardware 2>/dev/null)"
PLATFORM="$(getprop ro.board.platform 2>/dev/null)"

ui_print "================================================"
ui_print "  AutoCut Charger v1.0.0 - Advan X1 (MT6789)"
ui_print "================================================"
ui_print "- Model    : ${MODEL:-Unknown}"
ui_print "- Device   : ${DEVICE:-Unknown} (${PRODUCT:-Unknown})"
ui_print "- Hardware : ${HARDWARE:-Unknown} / ${PLATFORM:-Unknown}"

case "${MODEL}${DEVICE}${PRODUCT}${HARDWARE}${PLATFORM}" in
  *ADVAN*|*Advan*|*advan*|*X1*|*6781*|*mt6789*|*MT6789*)
    ui_print "- Target perangkat Advan X1 / MT6789 terdeteksi!"
    ;;
  *)
    ui_print "! Peringatan: Perangkat bukan Advan X1 stock (${MODEL:-?} / ${HARDWARE:-?})."
    ui_print "! Melanjutkan instalasi dengan deteksi node kernel otomatis..."
    ;;
esac

ui_print "- Mengatur hak akses modul..."
set_perm_recursive "$MODPATH" 0 0 0755 0644
set_perm "$MODPATH/bin/autocut" 0 0 0755
set_perm "$MODPATH/system/bin/autocut" 0 0 0755
set_perm "$MODPATH/service.sh" 0 0 0755
set_perm "$MODPATH/action.sh" 0 0 0755
set_perm "$MODPATH/uninstall.sh" 0 0 0755

ln -sf autocut "$MODPATH/bin/autocutd"
ln -sf autocut "$MODPATH/bin/autocutctl"

if [ -d /data/adb/ksu/bin ]; then
  ln -sf /data/adb/modules/autocut_advan_x1/bin/autocut /data/adb/ksu/bin/autocut
  ui_print "- CLI shortcut terpasang di /data/adb/ksu/bin/autocut"
fi

DATA_DIR="/data/adb/autocut"
mkdir -p "$DATA_DIR"
chmod 0755 "$DATA_DIR"

if [ -f "$DATA_DIR/config.conf" ]; then
  ui_print "- Mempertahankan konfigurasi lama di $DATA_DIR/config.conf"
else
  AUTOCUT_DATA_DIR="$DATA_DIR" "$MODPATH/bin/autocut" config >/dev/null 2>&1 || true
  ui_print "- Konfigurasi default dibuat di $DATA_DIR/config.conf (Stop 80% / Resume 75%)"
fi

ui_print "- Memindai node kontrol charger kernel..."
PROBE_OUT="$(AUTOCUT_DATA_DIR="$DATA_DIR" "$MODPATH/bin/autocut" probe 2>&1 || true)"
printf '%s\n' "$PROBE_OUT" | while IFS= read -r line; do
  ui_print "  $line"
done

ui_print "- Instalasi selesai! Reboot perangkat untuk menjalankan autocutd."
ui_print "- Buka WebUI di KernelSU Manager atau jalankan 'su -c autocut' untuk kontrol."
