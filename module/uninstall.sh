#!/system/bin/sh
# AutoCut Charger - KernelSU module uninstall cleanup
MODDIR="${0%/*}"
CTL="$MODDIR/bin/autocutctl"
[ -x "$CTL" ] || CTL="$MODDIR/bin/autocut"

if [ -x "$CTL" ]; then
  "$CTL" daemon stop >/dev/null 2>&1 || true
  # Extra failsafe: ensure charging switch is restored even if daemon wasn't running
  "$CTL" disable >/dev/null 2>&1 || true
fi

if [ -L /data/adb/ksu/bin/autocut ]; then
  TARGET="$(readlink /data/adb/ksu/bin/autocut 2>/dev/null || true)"
  case "$TARGET" in
    *autocut_advan_x1*)
      rm -f /data/adb/ksu/bin/autocut
      ;;
  esac
fi

rm -rf /data/adb/autocut
