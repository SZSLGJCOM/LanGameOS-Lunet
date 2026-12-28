#!/bin/bash
# Exercise the real launcher functions, never the full Steam session.
# Only mktemp-owned fixtures are removed. No device, account, or build tools are used.
set -eu
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
SRC="$here/../lunet-steam"
W=$(mktemp -d "${TMPDIR:-/tmp}/lunet-cef-gpu-fallback.XXXXXXXX")
trap 'rm -rf -- "$W"' EXIT

# Copy both function bodies verbatim; fail closed if either boundary is missing/duplicated.
extract_function() {
  awk -v declaration="$1() {" '
    $0 == declaration { found++; active=1 }
    active { print }
    active && $0 == "}" { active=0; closed++ }
    END { if (found != 1 || closed != 1 || active) exit 1 }
  ' "$SRC"
}
extract_function lunet_cef_gpu_wanted > "$W/functions.sh"
extract_function cef_gpu_check >> "$W/functions.sh"
bash -n "$W/functions.sh"
# shellcheck source=/dev/null
source "$W/functions.sh"

run_case() (
  name=$1 mode=$2 existing=$3 log_kind=$4 wanted=$5 expected=$6
  D="$W/$name"
  S="$D/steam"
  CEF_GPU_OPT_OUT="$D/state/steam_cef_gpu"
  CEF_GPU_FAILED="$D/state/steam_cef_gpu_failed"
  mkdir -p "$S/logs" "$D/state" || exit 1
  unset LUNET_STEAM_CEF_GPU
  case "$mode" in
    env) export LUNET_STEAM_CEF_GPU=1 ;;
    file) : > "$CEF_GPU_OPT_OUT" ;;
    both) export LUNET_STEAM_CEF_GPU=1; : > "$CEF_GPU_OPT_OUT" ;;
    zero-file) export LUNET_STEAM_CEF_GPU=0; : > "$CEF_GPU_OPT_OUT" ;;
    off) ;;
    *) echo "FAIL $name: unknown fixture mode"; exit 1 ;;
  esac
  if [ "$existing" = 1 ]; then
    printf 'reason=existing at=17\nSYNTHETIC_PRESERVE\n' > "$CEF_GPU_FAILED"
    cp "$CEF_GPU_FAILED" "$D/marker.before" || exit 1
  fi
  secret=SYNTHETIC_ACCOUNT_BODY_DO_NOT_COPY
  case "$log_kind" in
    missing) ;;
    normal) printf '%s normal startup\n' "$secret" > "$S/logs/steamwebhelper.log" ;;
    lost) printf '%s DEVICE LOST\n' "$secret" > "$S/logs/steamwebhelper.log" ;;
    vk-lost) printf '%s VK_ERROR_DEVICE_LOST\n' "$secret" > "$S/logs/steamwebhelper.log" ;;
    csf) printf '%s kbase: CSF group 7 fatal error\n' "$secret" > "$S/logs/steamwebhelper.log" ;;
    mixed) printf '%s kbase: CSF group 7 fatal error\nDEVICE LOST\n' "$secret" > "$S/logs/steamwebhelper.log" ;;
    *) echo "FAIL $name: unknown log fixture"; exit 1 ;;
  esac
  actual=0
  if lunet_cef_gpu_wanted; then actual=1; fi
  if [ "$actual" != "$wanted" ]; then
    echo "FAIL $name: wanted=$actual expected=$wanted"; exit 1
  fi
  if ! cef_gpu_check > "$D/stdout"; then
    echo "FAIL $name: check returned nonzero"; exit 1
  fi
  output=$(cat "$D/stdout")
  if [[ "$output" == *"$secret"* ]]; then
    echo "FAIL $name: sensitive log body leaked to stdout"; exit 1
  fi
  if [ "$existing" = 1 ]; then
    if ! cmp -s "$D/marker.before" "$CEF_GPU_FAILED"; then
      echo "FAIL $name: existing marker overwritten"; exit 1
    fi
  elif [ "$expected" = none ]; then
    if [ -e "$CEF_GPU_FAILED" ]; then
      echo "FAIL $name: unexpected marker"; exit 1
    fi
  else
    if [ ! -f "$CEF_GPU_FAILED" ]; then
      echo "FAIL $name: missing marker expected=$expected"; exit 1
    fi
    marker=$(cat "$CEF_GPU_FAILED")
    pattern="^reason=$expected at=[0-9]+$"
    if [[ ! "$marker" =~ $pattern ]] || [ "$(wc -l < "$CEF_GPU_FAILED")" -ne 1 ]; then
      echo "FAIL $name: marker is not one reason-only record"; exit 1
    fi
    if [[ "$marker" == *"$secret"* ]]; then
      echo "FAIL $name: sensitive log body leaked to marker"; exit 1
    fi
    cp "$CEF_GPU_FAILED" "$D/marker.before" || exit 1
    if ! cef_gpu_check >> "$D/stdout"; then
      echo "FAIL $name: repeated check returned nonzero"; exit 1
    fi
    if ! cmp -s "$D/marker.before" "$CEF_GPU_FAILED"; then
      echo "FAIL $name: repeated check overwrote marker"; exit 1
    fi
  fi
  if [ -f "$CEF_GPU_FAILED" ] && lunet_cef_gpu_wanted; then
    echo "FAIL $name: failed marker did not disable next-session GPU"; exit 1
  fi
)

passed=0 failed=0
check_case() {
  if run_case "$@"; then
    echo "PASS $1"
    passed=$((passed + 1))
  else
    failed=$((failed + 1))
  fi
}
for mode in env file both; do
  check_case "$mode-device-lost" "$mode" 0 lost 1 device-lost
  check_case "$mode-vk-device-lost" "$mode" 0 vk-lost 1 device-lost
  check_case "$mode-csf-fatal" "$mode" 0 csf 1 csf-fatal
  check_case "$mode-first-error-wins" "$mode" 0 mixed 1 csf-fatal
  check_case "$mode-missing-log" "$mode" 0 missing 1 none
  check_case "$mode-normal-log" "$mode" 0 normal 1 none
  check_case "$mode-failed-priority" "$mode" 1 lost 0 keep
 done
check_case off-error off 0 lost 0 none
check_case off-existing off 1 csf 0 keep
check_case zero-env-file-opt-out zero-file 0 lost 1 device-lost
printf 'RESULT passed=%s failed=%s\n' "$passed" "$failed"
[ "$failed" -eq 0 ]
