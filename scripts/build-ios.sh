#!/usr/bin/env bash
# Builds the Rust core for iOS, generates the UniFFI Swift bindings and
# packages everything as ios/Generated/VelvetCoreFFI.xcframework.
#
# Usage: scripts/build-ios.sh [--debug] [--device-only]
# Requires macOS with Xcode and rustup (targets are installed automatically).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PROFILE="release"
CARGO_PROFILE_FLAG="--release"
DEVICE_ONLY=0
for arg in "$@"; do
  case "$arg" in
    --debug) PROFILE="debug"; CARGO_PROFILE_FLAG="" ;;
    --device-only) DEVICE_ONLY=1 ;;
    *) echo "unknown argument: $arg" >&2; exit 2 ;;
  esac
done

LIB="libvelvet_core.a"
OUT="$ROOT/ios/Generated"
BUILD="$ROOT/build/ios"
export IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET:-16.0}"

DEVICE_TARGET="aarch64-apple-ios"
SIM_TARGETS=("aarch64-apple-ios-sim" "x86_64-apple-ios")
TARGETS=("$DEVICE_TARGET")
if [[ "$DEVICE_ONLY" -eq 0 ]]; then TARGETS+=("${SIM_TARGETS[@]}"); fi

# Resolve both executables from the same toolchain. The runner's PATH may
# contain non-rustup Cargo/Rust binaries, so do not rely on Cargo finding rustc.
RUST_TOOLCHAIN="stable"
rustup target add --toolchain "$RUST_TOOLCHAIN" "${TARGETS[@]}"
RUSTC_BIN="$(rustup which --toolchain "$RUST_TOOLCHAIN" rustc)"
CARGO_BIN="$(rustup which --toolchain "$RUST_TOOLCHAIN" cargo)"
RUSTDOC_BIN="$(rustup which --toolchain "$RUST_TOOLCHAIN" rustdoc)"
export RUSTC="$RUSTC_BIN"
export RUSTDOC="$RUSTDOC_BIN"

echo "==> Rust toolchain: $("$RUSTC_BIN" --version)"
echo "==> Cargo: $("$CARGO_BIN" --version)"
echo "==> rustc: $RUSTC_BIN"

PROBE_DIR="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/velvet-rust-probe.XXXXXX")"
trap 'rm -rf "$PROBE_DIR"' EXIT

for t in "${TARGETS[@]}"; do
  target_libdir="$("$RUSTC_BIN" --print target-libdir --target "$t")"
  core_rlib="$(find "$target_libdir" -maxdepth 1 -name 'libcore-*.rlib' -print -quit)"
  if [[ -z "$core_rlib" ]]; then
    echo "error: Rust standard library for $t is missing from $target_libdir" >&2
    rustup target list --toolchain "$RUST_TOOLCHAIN" --installed >&2
    exit 1
  fi

  # Compile a tiny crate before invoking Cargo, proving this rustc can load
  # the target's core library (a directory/file existence check is insufficient).
  printf 'pub fn target_probe() {}\n' |
    "$RUSTC_BIN" --crate-name velvet_target_probe --crate-type lib \
      --target "$t" --emit metadata -o "$PROBE_DIR/$t.rmeta" -
  echo "==> verified Rust std for $t ($core_rlib)"
done

sdk_path() { xcrun --sdk "$1" --show-sdk-path; }

for t in "${TARGETS[@]}"; do
  echo "==> cargo build ($t, $PROFILE)"
  case "$t" in
    aarch64-apple-ios) sdk="$(sdk_path iphoneos)" ;;
    *) sdk="$(sdk_path iphonesimulator)" ;;
  esac
  env_t="${t//-/_}"

  # bindgen 0.69.5 emits a Rust-only target triple that Apple Clang 17 rejects.
  # Override only bindgen's clang target; Cargo still builds the Rust target below.
  if [[ "$t" == "aarch64-apple-ios-sim" ]]; then
    export "BINDGEN_EXTRA_CLANG_ARGS_${env_t}=--target=arm64-apple-ios-simulator --sysroot=${sdk} -isysroot ${sdk}"
  else
    # rquickjs has no pre-generated bindings for iOS, so bindgen needs the SDK sysroot.
    export "BINDGEN_EXTRA_CLANG_ARGS_${env_t}=--sysroot=${sdk} -isysroot ${sdk}"
  fi

  # shellcheck disable=SC2086
  "$CARGO_BIN" build -p velvet-core --features bindgen $CARGO_PROFILE_FLAG --target "$t"
done

echo "==> generating Swift bindings"
rm -rf "$BUILD" "$OUT"
mkdir -p "$BUILD/bindings" "$BUILD/headers" "$OUT"
"$CARGO_BIN" run -q -p uniffi-bindgen -- generate \
  --library "target/$DEVICE_TARGET/$PROFILE/$LIB" \
  --language swift \
  --out-dir "$BUILD/bindings"

cp "$BUILD/bindings/velvet_core.swift" "$OUT/velvet_core.swift"
cp "$BUILD/bindings/velvet_coreFFI.h" "$BUILD/headers/"
cp "$BUILD/bindings/velvet_coreFFI.modulemap" "$BUILD/headers/module.modulemap"

echo "==> creating XCFramework"
XC_ARGS=(-library "target/$DEVICE_TARGET/$PROFILE/$LIB" -headers "$BUILD/headers")
if [[ "$DEVICE_ONLY" -eq 0 ]]; then
  mkdir -p "$BUILD/sim"
  lipo -create \
    "target/aarch64-apple-ios-sim/$PROFILE/$LIB" \
    "target/x86_64-apple-ios/$PROFILE/$LIB" \
    -output "$BUILD/sim/$LIB"
  XC_ARGS+=(-library "$BUILD/sim/$LIB" -headers "$BUILD/headers")
fi
xcodebuild -create-xcframework "${XC_ARGS[@]}" -output "$OUT/VelvetCoreFFI.xcframework"

echo "Done:"
echo "  $OUT/velvet_core.swift"
echo "  $OUT/VelvetCoreFFI.xcframework"
