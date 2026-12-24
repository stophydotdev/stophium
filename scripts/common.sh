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
