#!/usr/bin/env bash
# thunkgen runs on the build machine. Its outputs target two different ABIs.
set -euo pipefail
src=$WORK/src/fex
mkdir "$WORK/thunks"
cd "$WORK/thunks"
gen=$src/ThunkLibs/Generator
compiler=(clang++-19 -std=c++20 -O1 -g0 -fno-rtti -I"$src/External/fmt/include"
    -isystem /usr/lib/llvm-19/include -DCLANG_RESOURCE_DIR=\"$(clang-19 -print-resource-dir)\")
if [[ -n ${OPENSSL_HEADERS:-} ]]; then
    compiler+=(-I"$OPENSSL_HEADERS" -I"$OPENSSL_HEADERS/x86_64-linux-gnu")
fi
for file in "$gen"/{analysis,data_layout,main}.cpp "$src/External/fmt/src/format.cc" "$gen/gen.cpp"; do
    "${compiler[@]}" -c "$file" -o "$(basename "$file").o"
done
clang++-19 -o thunkgen ./*.o -l:libclang-cpp.so.19.1 -lLLVM-19 -l:libcrypto.so.3

# Only the architecture-neutral graphics headers are shared across the compilers.
mkdir gen headers
for h in GL KHR xcb X11; do ln -s "/usr/include/$h" "headers/$h"; done
flags=(-std=c++20 -isystem "$src/ThunkLibs/include"
    -isystem "$src/External/Vulkan-Headers/include" -isystem "$PWD/headers")
for lib in vulkan GL; do
    for abi in host guest; do
        arch=x86_64-linux-gnu
        if [[ $abi == host ]]; then arch=aarch64-linux-gnu; fi
        ./thunkgen "$src/ThunkLibs/lib$lib/lib${lib}_interface.cpp" "lib$lib" "-$abi" \
            "$PWD/gen/thunkgen_${abi}_lib$lib.inl" / -- "${flags[@]}" --target="$arch"
    done
done

flags+=(-fwrapv -O3 -DNDEBUG -fPIC -shared -Igen "-ffile-prefix-map=$WORK=/usr/src/lunet-fex"
    -Wl,-z,relro,-z,now,--strip-all,--no-undefined)
for lib in vulkan GL; do
    host="$src/ThunkLibs/lib$lib/Host.cpp"
    guest="$src/ThunkLibs/lib$lib/Guest.cpp"
    hostlibs=()
    guestlibs=()
    if [[ $lib == GL ]]; then
        host="$src/ThunkLibs/libGL/libGL_Host.cpp"
        guest="$src/ThunkLibs/libGL/libGL_Guest.cpp"
        hostlibs=("$ARM64_GL")
        guestlibs=(-lX11)
    fi
    clang++-19 --target=aarch64-linux-gnu -DARCHITECTURE_arm64=1 "${flags[@]}" \
        -Wl,-z,max-page-size=65536 "$host" "${hostlibs[@]}" -ldl -o "lib$lib-host.so"
    clang++-19 --target=x86_64-linux-gnu "${flags[@]}" -DGUEST_THUNK_LIBRARY \
        -msse2 -mfpmath=sse -Wl,-soname,"lib$lib.so.1" "$guest" "${guestlibs[@]}" -o "lib$lib-guest.so"
done
