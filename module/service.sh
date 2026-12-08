#!/system/bin/sh

MODDIR=${0%/*}
. "$MODDIR/config.sh"

log_message() {
    if command -v log >/dev/null 2>&1; then
        log -t AutoCut "$*"
    else
        printf '%s\n' "AutoCut: $*" >&2
    fi
}

if [ -z "$CHARGE_CONTROL_PATH" ]; then
    log_message "Inactive: set CHARGE_CONTROL_PATH in config.sh to a verified writable charging control."
    exit 0
fi

case "$STOP_LEVEL" in
    [1-9]|[1-9][0-9]|100) ;;
    *) log_message "Invalid STOP_LEVEL in config.sh."; exit 0 ;;
esac
case "$START_LEVEL" in
    0|[1-9]|[1-9][0-9]) ;;
    *) log_message "Invalid START_LEVEL in config.sh."; exit 0 ;;
esac
case "$POLL_INTERVAL" in
    [1-9]|[1-9][0-9]|[1-9][0-9][0-9]) ;;
    *) log_message "Invalid POLL_INTERVAL in config.sh."; exit 0 ;;
esac
case "$STOP_VALUE:$START_VALUE" in
    0:1|1:0) ;;
    *) log_message "STOP_VALUE and START_VALUE must be different values, each 0 or 1."; exit 0 ;;
esac
if [ "$START_LEVEL" -ge "$STOP_LEVEL" ]; then
    log_message "START_LEVEL must be lower than STOP_LEVEL."
    exit 0
fi
if [ ! -r "$BATTERY_CAPACITY_PATH" ]; then
    log_message "Battery capacity is not readable at $BATTERY_CAPACITY_PATH."
    exit 0
fi
if [ ! -w "$CHARGE_CONTROL_PATH" ]; then
    log_message "Charging control is missing or not writable: $CHARGE_CONTROL_PATH."
    exit 0
fi

write_control() {
    printf '%s\n' "$1" > "$CHARGE_CONTROL_PATH"
}

cutoff_applied=0
current_value=$(cat "$CHARGE_CONTROL_PATH" 2>/dev/null)
if [ "$current_value" = "$STOP_VALUE" ]; then
    cutoff_applied=1
fi

stop_service() {
    if [ "$cutoff_applied" -eq 1 ] && write_control "$START_VALUE"; then
        log_message "Charging re-enabled while stopping."
    fi
    exit 0
}
trap stop_service INT TERM HUP

log_message "Monitoring battery; cutoff=${STOP_LEVEL}%, resume=${START_LEVEL}%."
while :; do
    capacity=$(cat "$BATTERY_CAPACITY_PATH" 2>/dev/null)
    case "$capacity" in
        100|[1-9][0-9]|[0-9]) ;;
        *)
            log_message "Invalid battery capacity at $BATTERY_CAPACITY_PATH; skipping this check."
            sleep "$POLL_INTERVAL"
            continue
            ;;
    esac

    if [ "$capacity" -ge "$STOP_LEVEL" ]; then
        current_value=$(cat "$CHARGE_CONTROL_PATH" 2>/dev/null)
        if [ "$current_value" != "$STOP_VALUE" ]; then
            cutoff_applied=1
            if write_control "$STOP_VALUE"; then
                log_message "Charging stopped at ${capacity}%."
            else
                log_message "Failed to stop charging through $CHARGE_CONTROL_PATH."
            fi
        fi
    elif [ "$capacity" -le "$START_LEVEL" ]; then
        current_value=$(cat "$CHARGE_CONTROL_PATH" 2>/dev/null)
        if [ "$current_value" != "$START_VALUE" ]; then
            if write_control "$START_VALUE"; then
                log_message "Charging resumed at ${capacity}%."
                cutoff_applied=0
            else
                log_message "Failed to resume charging through $CHARGE_CONTROL_PATH."
            fi
        fi
    fi

    sleep "$POLL_INTERVAL"
done
