#!/usr/bin/env bash
source /repo/scripts/shared.sh
setup_paths
fetch_sources false false ""
apply_patches
languages=$_main_repo/patches/extra/ungoogled-chromium/enable-extra-locales.patch
if ! patch -d "$_src_dir" --dry-run -sfp1 < "$languages" >/dev/null; then
  patch -d "$_src_dir" -Rsfp1 < "$languages"
  rm -rf "$_out_dir/locales"
fi
apply_domsub
/stophium/apply.sh "$_src_dir"
if [[ ! -f "$_out_dir/build.ninja" ]]; then
  install_rustup
  write_gn_args
  sed -i "s/^chrome_pgo_phase=0$/chrome_pgo_phase=2/" "$_out_dir/args.gn"
  sed -i "s/^enable_mdns=false$/enable_mdns=true/" "$_out_dir/args.gn"
  fix_tool_downloading
  setup_toolchain
  gn_gen
fi
export RUSTC_BOOTSTRAP=1
export RUSTFLAGS='-Clink-args=-Wl,-z,origin -Clink-args=-Wl,-rpath,$ORIGIN/../lib'
mapfile -t patched < <(sed -n '/\.h\(pp\)\?$/!s|^+++ b/\(.*\)|../../\1^|p' /stophium/*.patch)
ninja -C "$_out_dir" -j "$JOBS" -k 0 "${patched[@]}"
ninja -C "$_out_dir" -j "$JOBS" chrome
