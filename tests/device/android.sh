#!/usr/bin/env bash
set -uo pipefail

apk=$1
package=dev.supernsh.share.device
activity=$package/com.longbridge.nsh.AppActivity
failures=0

fail() {
  echo "::error::$1"
  failures=$((failures + 1))
  adb logcat -d | grep -E "SHARETEST|[WE] nsh|shared file|SecurityException|Permission Denial" | tail -n 30
}

log() {
  adb logcat -d | grep SHARETEST
}

wait_log() {
  local pattern=$1 seconds=${2:-60} i
  for ((i = 0; i < seconds; i++)); do
    if log | grep -qE "$pattern"; then
      echo "ok: $pattern"
      return 0
    fi
    sleep 1
  done
  fail "no log line matched: $pattern"
  return 1
}

resumed() {
  adb shell dumpsys activity activities | grep -E "ResumedActivity" | head -n 3
}

wait_chooser() {
  local i
  for ((i = 0; i < 30; i++)); do
    if resumed | grep -qiE "chooser|resolver"; then
      echo "ok: the share sheet is up"
      sleep 2
      return 0
    fi
    sleep 1
  done
  fail "no share sheet appeared: $(resumed)"
  return 1
}

send_text() {
  adb shell am start -a android.intent.action.SEND -t text/plain --es android.intent.extra.TEXT "$1" -n "$activity" > /dev/null
}

send_stream() {
  adb shell am start -a android.intent.action.SEND -t "$1" --eu android.intent.extra.STREAM "$2" --grant-read-uri-permission -n "$activity" 2>&1
}

# why: am does not copy EXTRA_STREAM into the clip data as apps do, so only a data URI carries the grant.
send_media() {
  adb shell am start -a android.intent.action.SEND -t image/png -d "$1" --eu android.intent.extra.STREAM "$1" --grant-read-uri-permission -n "$activity" 2>&1
}

tap_text() {
  local bounds x1 y1 x2 y2 i width height
  read -r width height <<< "$(adb shell wm size | grep -oE '[0-9]+x[0-9]+' | tail -n 1 | tr 'x' ' ')"
  for ((i = 0; i < 6; i++)); do
    adb shell uiautomator dump /sdcard/ui.xml > /dev/null 2>&1
    bounds=$(adb shell cat /sdcard/ui.xml | tr '>' '\n' | grep -F "text=\"$1\"" | head -n 1 | grep -oE 'bounds="\[[0-9]+,[0-9]+\]\[[0-9]+,[0-9]+\]"')
    if [ -n "$bounds" ]; then
      read -r x1 y1 x2 y2 <<< "$(echo "$bounds" | grep -oE '[0-9]+' | tr '\n' ' ')"
      adb shell input tap $(((x1 + x2) / 2)) $(((y1 + y2) / 2))
      return 0
    fi
    adb shell input swipe $((width / 2)) $((height * 9 / 10)) $((width / 2)) $((height * 3 / 10)) 300
    sleep 2
  done
  fail "no entry called $1 in the share sheet"
  adb shell cat /sdcard/ui.xml | grep -oE '(text|content-desc)="[^"]+"' | head -n 60
  adb shell input keyevent KEYCODE_BACK
  return 1
}

media_image() {
  local name=$1 path=/sdcard/Pictures/$1 id="" i
  echo "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==" | base64 -d > "/tmp/$name"
  adb push "/tmp/$name" "$path" > /dev/null || return 1
  adb shell am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d "file://$path" > /dev/null
  for ((i = 0; i < 30; i++)); do
    id=$(adb shell content query --uri content://media/external/images/media --projection _id:_display_name:_size | grep -E "_display_name=$name, _size=[1-9]" | head -n 1 | grep -oE '_id=[0-9]+' | cut -d= -f2)
    if [ -n "$id" ]; then
      echo "content://media/external/images/media/$id"
      return 0
    fi
    sleep 1
  done
  return 1
}

cleanup() {
  adb shell am force-stop "$package"
  adb uninstall "$package" > /dev/null
  adb shell content delete --uri content://media/external/images/media --where "\"_display_name LIKE 'supershare-probe-%'\""
  adb shell rm -f /sdcard/ui.xml "/sdcard/Pictures/supershare-probe-*.png"
}
trap cleanup EXIT

adb install -r "$apk" || exit 1
adb shell input keyevent KEYCODE_WAKEUP
adb shell wm dismiss-keyguard
image=$(media_image supershare-probe-1.png) || { echo "::error::the first test image did not reach the media store"; exit 1; }
second=$(media_image supershare-probe-2.png) || { echo "::error::the second test image did not reach the media store"; exit 1; }
if [ "$(adb shell getprop ro.boot.qemu)" = 1 ]; then adb logcat -G 16M; fi
adb logcat -c

send_text cold-hello
wait_log "SHARETEST available true" 120
wait_log "SHARETEST can-receive true" 10
wait_log "SHARETEST initial .*cold-hello" 60

send_text warm-hello
wait_log "SHARETEST received .*warm-hello" 30

send_media "$image"
wait_log 'SHARETEST received .*"kind":"image"' 30

send_stream image/png "file:///data/data/$package/files/probe-private.png"
send_stream image/png "content://$package.files/%2Fdata%2Fdata%2F$package%2Ffiles%2Fprobe-private.png"
send_text after-hostile
wait_log "SHARETEST received .*after-hostile" 30
if log | grep -q "probe-private"; then fail "a file: or own-provider stream reached the app"; fi

send_text cmd:share-text
if wait_chooser; then
  adb shell input keyevent KEYCODE_BACK
  wait_log "SHARETEST share-text dismissed" 30
fi

adb logcat -c
send_text cmd:share-text
if wait_chooser && tap_text SupershareProbe; then
  wait_log "SHARETEST share-text success" 30
  wait_log "SHARETEST share-text raw .*$package" 10
  wait_log "SHARETEST received .*from-share" 30
fi

adb logcat -c
send_text cmd:share-files
if wait_chooser; then
  adb shell input keyevent KEYCODE_BACK
  wait_log "SHARETEST share-files dismissed" 30
fi

adb shell am force-stop "$package"
adb logcat -c
send_media "$second"
wait_log 'SHARETEST initial .*"kind":"image"' 120

if adb logcat -d | grep -E "FATAL EXCEPTION|SIGSEGV|panicked at" ; then fail "the app crashed"; fi
if [ "$failures" -ne 0 ]; then
  adb logcat -d | grep -E "nsh|AndroidRuntime|ActivityTaskManager" | tail -n 300
  exit 1
fi
