#!/usr/bin/env bash
# Cross-build the KGSL Linux ICD and its Lunet vulkanDriver component.
set -euo pipefail
# Mesa's Freedreno generators iterate Python sets when emitting register and ISA tables.
export LC_ALL=C PYTHONHASHSEED=0
work=${1:?usage: build-turnip.sh <new-work-directory>}
here=$(cd -- "$(dirname -- "$0")" && pwd)
panvk="$here/../lunet-panvk"
pin=5a07217f034b3e50d8c7c7794f97a2df1742613b
jobs=${LUNET_BUILD_JOBS:-4}
[[ "$jobs" =~ ^[1-9][0-9]*$ ]] || { echo "LUNET_BUILD_JOBS must be positive" >&2; exit 2; }
cross=$(realpath -e -- "${LUNET_MESON_CROSS_FILE:-$panvk/aarch64-gnu.ini}")
machine=(--cross-file "$cross")
if [[ -n ${LUNET_MESON_NATIVE_FILE:-} ]]; then
  machine+=(--native-file "$(realpath -e -- "$LUNET_MESON_NATIVE_FILE")")
fi
source_repo=${LUNET_MESA_REPO:-https://gitlab.freedesktop.org/mesa/mesa.git}
if [[ -d "$source_repo" ]]; then source_repo=$(realpath -e -- "$source_repo"); fi
mkdir -- "$work"
work=$(cd -- "$work" && pwd)
src="$work/mesa"
build="$work/build"
git init -q "$src"
if [[ -d "$source_repo" ]]; then
  # Read only the pinned tree, even when the local repository has other refs
  # with unavailable objects (e.g. a partial clone).
  git -C "$source_repo" archive "$pin" | tar -xf - -C "$src"
  SOURCE_DATE_EPOCH=$(git -C "$source_repo" show -s --format=%ct "$pin")
else
  git -C "$src" fetch --quiet --depth=1 --no-tags "$source_repo" "$pin"
  git -C "$src" checkout -q --detach "$pin"
  SOURCE_DATE_EPOCH=$(git -C "$src" show -s --format=%ct HEAD)
fi
export SOURCE_DATE_EPOCH MESA_GIT_SHA1_OVERRIDE="$pin"
printf '%s\n' "$pin" > "$work/mesa_commit.txt"
while read -r tree patch _; do
  [[ $tree == mesa && $patch == hostexport/* ]] || continue
  # Only these two patches modify Mali-specific physical image layout/backend code.
  case "$patch" in hostexport/0004-*|hostexport/0005-*) continue ;; esac
  git -C "$src" apply --whitespace=nowarn "$panvk/patches/$patch"
  (cd "$panvk/patches" && sha256sum "$patch") >> "$work/patches.sha256"
done < "$panvk/patches/series"

meson setup "$build" "$src" "${machine[@]}" --buildtype=release --prefix=/usr --libdir=lib \
  -Dvulkan-drivers=freedreno -Dfreedreno-kmds=msm,kgsl -Dplatforms=wayland,x11 \
  -Dgallium-drivers= -Dopengl=false -Dgbm=disabled -Dglx=disabled -Degl=disabled \
  -Dllvm=disabled -Dvulkan-layers= -Dtools= -Dxmlconfig=disabled
# Mesa names the manifest after host_machine.cpu() (armv8-a in our cross file).
meson compile -C "$build" -j "$jobs" vulkan_freedreno freedreno_icd
bash "$here/pack-turnip.sh" "$work"
