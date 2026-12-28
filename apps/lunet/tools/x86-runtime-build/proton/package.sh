#!/usr/bin/env bash
package_proton() (
  local tmp dest out="$WORK/out" tool="$PROTON_TOOL"
  [[ -s "$PROTON_ROOT/wine/current" && -s "$PROTON_ROOT/media/current" ]] ||
    die "build proton-media and proton-wine before packaging"
  check_media
  local built
  read -r built < "$PROTON_ROOT/wine/current"
  cmp -s "$built/inputs" <(wine_inputs) && cmp -s "$built/digest" <(tree_digest "$built/install") ||
    die "Wine stage changed or missing, rerun proton-wine"
  LLVM_READOBJ="$TOOLS/llvm-mingw/bin/llvm-readobj" python3 -B "$RECIPE/mobile/verify.py" "$MOBILE_ROOT"
  tmp=$(mktemp -d "$out/.proton-package.XXXXXXXX")
  dest="$tmp/$tool"
  trap 'rm -rf -- "$tmp"' EXIT
  PYTHONHASHSEED=0 python3.12 -B "$PROTON_RECIPE/package.py" "$PROTON_ROOT" "$MOBILE_ROOT" "$dest"
  python3.12 -B "$PROTON_RECIPE/check-launcher.py" "$dest"
  local tar_flags=(--sort=name --mtime="@$SOURCE_DATE_EPOCH" --owner=0 --group=0 --numeric-owner --format=gnu)
  tar -C "$tmp" "${tar_flags[@]}" -cf - "$tool" | gzip -n -6 > "$tmp/tool.tar.gz"
  # The component store expects the entry directly at the root of the tar.
  (cd "$dest" && tar "${tar_flags[@]}" -cf - -- *) | zstd -q -T1 -12 -c > "$tmp/tool.tar.zst"
  python3 -B "$PROTON_RECIPE/verify.py" "$tmp/tool.tar.zst" > "$tmp/receipt"
  gzip -t "$tmp/tool.tar.gz"
  mv -fT "$tmp/tool.tar.gz" "$out/$tool.tar.gz"
  mv -fT "$tmp/tool.tar.zst" "$out/$tool.tar.zst"
  mv -fT "$tmp/receipt" "$out/$tool.lock"
  cat "$out/$tool.lock"
  log "Steam tool: $out/$tool.tar.gz / component: $out/$tool.tar.zst"
)
