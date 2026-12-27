version=159.0.8154.112-1

fetch() {
  local file=$1 digest=$2 url=$3
  if echo "$digest  $file" | sha256sum --check --status 2>/dev/null; then
    return
  fi
  mkdir -p "$(dirname "$file")"
  curl -fsSL --retry 2 "$url" -o "$file.part"
  echo "$digest  $file.part" | sha256sum -c -
  mv "$file.part" "$file"
}

json() {
  fetch .tools/include/nlohmann/json.hpp aaf127c04cb31c406e5b04a63f1ae89369fccde6d8fa7cdda1ed4f32dfc5de63 \
    https://raw.githubusercontent.com/nlohmann/json/v3.12.0/single_include/nlohmann/json.hpp
}

# Builds the static library into .tools/sodium/<name>. The rest goes to its configure script.
sodium() {
  local out=$PWD/.tools/sodium/$1 build
  shift
  fetch .tools/libsodium.tar.gz 7a43b97568d3a6b6dbfe1ccef8f13a7a0a04d8ec06499c0353014d5bfe47adf4 \
    https://github.com/jedisct1/libsodium/releases/download/1.0.23-RELEASE/libsodium-1.0.23.tar.gz
  [[ ! -f $out/lib/libsodium.a ]] || return 0
  build=$(mktemp -d "$PWD/.tools/sodium.XXXXXX")
  tar -xzf .tools/libsodium.tar.gz -C "$build" --strip-components=1
  ( cd "$build"
    ./configure --quiet --disable-shared --prefix="$out" "$@"
    make -s -j "$(nproc)" install >/dev/null
  )
  rm -rf "$build"
}
