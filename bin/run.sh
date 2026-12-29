#!/bin/sh
# Gizlet Runtime 1 entry point. User-supplied packs remain outside the app.
set -eu
root=$(CDPATH='' cd "$(dirname "$0")/.." && pwd)
runner=''
for r in /run/gizlet-ota-runtime/bin/gizlet-run /data/device/runtime/1-current/bin/gizlet-run /data/device/runtime/1/bin/gizlet-run; do
    if [ -x "$r" ]; then runner=$r; break; fi
done

has_pack() {
    for p in "$1/.opend3" "$1"/act[1-5]/.opend3; do
        if [ -f "$p/pack.json" ] && [ -f "$p/catalog.od3cat" ] && [ -f "$p/world.od3pak" ] && [ -f "$p/textures.od3tex" ]; then
            return 0
        fi
    done
    return 1
}

data=${OPEND3_DATA:-}
if [ -z "$data" ]; then
    for d in "$root/Data" /data/opend3-data /media/tf1/opend3-data /media/tf2/opend3-data "${GIZLET_SAVE_DIR:-$root}/Data"; do
        if has_pack "$d"; then data=$d; break; fi
    done
fi
export SDL_VIDEODRIVER=${SDL_VIDEODRIVER:-kmsdrm} SDL_AUDIODRIVER=${SDL_AUDIODRIVER:-alsa}
export GIZLET_LANG=${GIZLET_LANG:-zh-CN}

if [ -n "${GIZLET_SAVE_DIR:-}" ]; then
    mkdir -p "$GIZLET_SAVE_DIR"
    set -- --save-dir "$GIZLET_SAVE_DIR" "$@"
fi
if [ -n "${OPEND3_AREA:-}" ]; then set -- --area "$OPEND3_AREA" "$@"; fi
if [ -n "${OPEND3_ACT:-}" ]; then set -- --act "$OPEND3_ACT" "$@"; fi
case " $* " in
    *' --test-'*|*' --screenshot '*) ;;
    *) set -- --title "$@" ;;
esac
set -- "$root/bin/opend3" world --data "${data:-$root/Data}" --width 640 --height 480 \
    --render-width "${OPEND3_RENDER_WIDTH:-448}" --render-height "${OPEND3_RENDER_HEIGHT:-336}" "$@"
if [ -n "$runner" ]; then exec "$runner" "$@"; fi
exec "$@"
