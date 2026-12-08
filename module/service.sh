#!/system/bin/sh
# AutoCut Charger - KernelSU late_start service script
MODDIR="${0%/*}"

# Wait for Android boot completion (max ~120s)
WAIT_COUNT=0
while [ "$(getprop sys.boot_completed 2>/dev/null)" != "1" ]; do
  WAIT_COUNT=$((WAIT_COUNT + 1))
  if [ "$WAIT_COUNT" -ge 60 ]; then
    break
  fi
  sleep 2
done

# Bootloop safety delay
sleep 10

if [ -f "$MODDIR/disable" ] || [ -f "$MODDIR/remove" ]; then
  exit 0
fi

# Ensure symlinks exist
[ -e "$MODDIR/bin/autocutd" ] || ln -sf autocut "$MODDIR/bin/autocutd"
[ -e "$MODDIR/bin/autocutctl" ] || ln -sf autocut "$MODDIR/bin/autocutctl"

mkdir -p /data/adb/autocut

# Start event-driven Rust daemon
"$MODDIR/bin/autocutd" >/dev/null 2>&1 &
