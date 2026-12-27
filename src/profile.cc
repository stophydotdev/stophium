#include "profile.h"

#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

#include <algorithm>
#include <array>
#include <cstdint>
#include <cstring>
#include <ctime>
#include <stdexcept>
#include <string>
#include <string_view>
#include <tuple>

#include "file.h"

namespace {
namespace fs = std::filesystem;
using Bytes = std::span<const unsigned char>;

// A sealed profile is kMagic, the version, the id, the header of a libsodium secretstream, then its
// messages. Every message holds kChunk bytes, except the last one, which is marked final.
// The decrypted stream is a list of entries: type, path size, file size, path, contents.
constexpr std::string_view kMagic = "stophium-profile";
constexpr unsigned char kVersion = 2;
constexpr size_t kPrefix = kMagic.size() + 1 + std::tuple_size_v<ProfileId>;
constexpr size_t kChunk = 65536;
constexpr size_t kTag = crypto_secretstream_xchacha20poly1305_ABYTES;
constexpr size_t kEntry = 1 + 2 + 8;
constexpr size_t kMaxPath = 4096;

enum Type : unsigned char { kEnd, kFolder, kFile };

constexpr auto kSkippedAtTop = std::to_array<std::string_view>(
    {"BrowserMetrics", "BrowserMetrics-spare.pma", "Crash Reports", "Crashpad",
     "DevToolsActivePort", "GPUPersistentCache", "GrShaderCache", "GraphiteDawnCache",
     "ShaderCache", "component_crx_cache", "extensions_crx_cache", "NativeMessagingHosts",
     kOpenMarker});
constexpr auto kSkippedInProfile = std::to_array<std::string_view>(
    {"Cache", "Code Cache", "DawnCache", "DawnGraphiteCache", "DawnWebGPUCache", "GPUCache",
     "Shared Dictionary", "blob_storage"});

bool Skipped(const fs::path& path) {
  const auto depth = std::distance(path.begin(), path.end());
  const std::string name = path.filename();
  return (depth == 1 && std::ranges::find(kSkippedAtTop, name) != kSkippedAtTop.end()) ||
         (depth == 2 && std::ranges::find(kSkippedInProfile, name) != kSkippedInProfile.end());
}

size_t ReadFull(int fd, std::span<unsigned char> out, const char* what) {
  size_t size = 0;
  while (size < out.size()) {
    const ssize_t count = read(fd, out.data() + size, out.size() - size);
    if (count < 0 && errno == EINTR) {
      continue;
    }
    if (count < 0) {
      Fail(what);
    }
    if (count == 0) {
      break;
    }
    size += static_cast<size_t>(count);
  }
  return size;
}

void WriteFull(int fd, Bytes data, const char* what) {
  while (!data.empty()) {
    const ssize_t count = write(fd, data.data(), data.size());
    if (count < 0 && errno == EINTR) {
      continue;
    }
    if (count < 0) {
      Fail(what);
    }
    data = data.subspan(static_cast<size_t>(count));
  }
}

using Prefix = std::array<unsigned char, kPrefix>;

Prefix MakePrefix(const ProfileId& id) {
  Prefix prefix{};
  std::ranges::copy(kMagic, prefix.begin());
  prefix.at(kMagic.size()) = kVersion;
  std::ranges::copy(id, prefix.begin() + kMagic.size() + 1);
  return prefix;
}

Prefix ReadPrefix(int fd) {
  Prefix prefix{};
  const size_t size = ReadFull(fd, prefix, "Cannot read the encrypted profile");
  if (!std::equal(kMagic.begin(), kMagic.end(), prefix.begin())) {
    throw std::runtime_error("This is not an encrypted Stophium profile");
  }
  if (const int version = prefix.at(kMagic.size()); version != kVersion) {
    throw std::runtime_error("The encrypted profile has format " + std::to_string(version) +
                             ", but this Stophium reads format " + std::to_string(kVersion));
  }
  if (size != prefix.size()) {
    throw std::runtime_error("The encrypted profile is cut off");
  }
  return prefix;
}

class Stream {
 public:
  explicit Stream(const Prefix& prefix)
      : state_(MakeSecret(sizeof(State))), plain_(MakeSecret(kChunk)), prefix_(prefix) {}

 protected:
  using State = crypto_secretstream_xchacha20poly1305_state;
  State* state() { return reinterpret_cast<State*>(state_.get()); }

  Secret state_;
  Secret plain_;
  std::array<unsigned char, kChunk + kTag> sealed_{};
  Prefix prefix_;
  size_t used_ = 0;
};

class Writer : Stream {
 public:
  Writer(int fd, const ProfileId& id, Bytes key) : Stream(MakePrefix(id)), fd_(fd) {
    std::array<unsigned char, crypto_secretstream_xchacha20poly1305_HEADERBYTES> header{};
    crypto_secretstream_xchacha20poly1305_init_push(state(), header.data(), key.data());
    WriteFull(fd_, prefix_, kError);
    WriteFull(fd_, header, kError);
  }

  void Write(Bytes data) {
    while (!data.empty()) {
      if (used_ == kChunk) {
        Flush(crypto_secretstream_xchacha20poly1305_TAG_MESSAGE);
      }
      const size_t count = std::min(data.size(), kChunk - used_);
      std::memcpy(plain_.get() + used_, data.data(), count);
      used_ += count;
      data = data.subspan(count);
    }
  }

  void Finish() { Flush(crypto_secretstream_xchacha20poly1305_TAG_FINAL); }

 private:
  static constexpr const char* kError = "Cannot write the encrypted profile";

  void Flush(unsigned char tag) {
    crypto_secretstream_xchacha20poly1305_push(state(), sealed_.data(), nullptr, plain_.get(),
                                               used_, prefix_.data(), prefix_.size(), tag);
    WriteFull(fd_, Bytes(sealed_).first(used_ + kTag), kError);
    used_ = 0;
  }

  int fd_;
};

class Reader : Stream {
 public:
  Reader(int fd, Bytes key) : Stream(ReadPrefix(fd)), fd_(fd) {
    std::array<unsigned char, crypto_secretstream_xchacha20poly1305_HEADERBYTES> header{};
    if (ReadFull(fd_, header, kError) != header.size()) {
      throw std::runtime_error(kCutOff);
    }
    crypto_secretstream_xchacha20poly1305_init_pull(state(), header.data(), key.data());
  }

  void Read(std::span<unsigned char> out) {
    while (!out.empty()) {
      if (used_ == size_) {
        Next();
      }
      const size_t count = std::min(out.size(), size_ - used_);
      std::memcpy(out.data(), plain_.get() + used_, count);
      used_ += count;
      out = out.subspan(count);
    }
  }

  void Finish() {
    unsigned char extra = 0;
    if (!final_ || used_ != size_ || ReadFull(fd_, {&extra, 1}, kError) != 0) {
      throw std::runtime_error("The encrypted profile has data after its end");
    }
  }

 private:
  static constexpr const char* kError = "Cannot read the encrypted profile";
  static constexpr const char* kCutOff = "The encrypted profile is cut off";

  void Next() {
    const size_t count = ReadFull(fd_, sealed_, kError);
    if (final_ || count < kTag) {
      throw std::runtime_error(kCutOff);
    }
    unsigned char tag = 0;
    if (crypto_secretstream_xchacha20poly1305_pull(state(), plain_.get(), nullptr, &tag,
                                                   sealed_.data(), count, prefix_.data(),
                                                   prefix_.size()) != 0) {
      throw std::runtime_error(first_ ? "The key is wrong, or the encrypted profile was changed"
                                      : "The encrypted profile was changed or is cut off");
    }
    first_ = false;
    final_ = tag == crypto_secretstream_xchacha20poly1305_TAG_FINAL;
    size_ = count - kTag;
    used_ = 0;
  }

  int fd_;
  size_t size_ = 0;
  bool first_ = true;
  bool final_ = false;
};

void WriteEntry(Writer& out, Type type, std::string_view path, uint64_t size) {
  std::array<unsigned char, kEntry> entry{type};
  for (size_t i = 0; i < 2; ++i) {
    entry.at(1 + i) = static_cast<unsigned char>(path.size() >> (8 * i));
  }
  for (size_t i = 0; i < 8; ++i) {
    entry.at(3 + i) = static_cast<unsigned char>(size >> (8 * i));
  }
  out.Write(entry);
  out.Write({reinterpret_cast<const unsigned char*>(path.data()), path.size()});
}

void WriteFile(Writer& out, const fs::path& source, const std::string& path) {
  const std::string what = "Cannot read " + path;
  const File file(
      Check(open(source.c_str(), O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC), what));
  struct stat info {};
  Check(fstat(file.get(), &info), what);
  if (!S_ISREG(info.st_mode)) {
    return;
  }
  auto left = static_cast<uint64_t>(info.st_size);
  WriteEntry(out, kFile, path, left);
  const Secret buffer = MakeSecret(kChunk);
  while (left > 0) {
    const std::span part(buffer.get(), static_cast<size_t>(std::min<uint64_t>(left, kChunk)));
    if (ReadFull(file.get(), part, what.c_str()) != part.size()) {
      throw std::runtime_error(path + " changed while it was read");
    }
    out.Write(part);
    left -= part.size();
  }
}

bool Safe(const std::string& path) {
  return !path.empty() && path.find('\0') == std::string::npos && fs::path(path).is_relative() &&
         std::ranges::none_of(fs::path(path), [](const fs::path& part) {
           return part.empty() || part == "." || part == "..";
         });
}
}

Secret MakeSecret(size_t size) {
  Secret memory(static_cast<unsigned char*>(sodium_malloc(size)));
  if (!memory) {
    throw std::bad_alloc();
  }
  return memory;
}

Secret ReadKey(int fd) {
  constexpr size_t kDigits = size_t{2} * crypto_secretstream_xchacha20poly1305_KEYBYTES;
  constexpr size_t kLimit = kDigits + 8;
  const Secret text = MakeSecret(kLimit);
  const size_t size = ReadFull(fd, {text.get(), kLimit}, "Cannot read the key");
  Secret key = MakeSecret(crypto_secretstream_xchacha20poly1305_KEYBYTES);
  size_t count = 0;
  const char* end = nullptr;
  const auto* digits = reinterpret_cast<const char*>(text.get());
  if (size < kDigits ||
      sodium_hex2bin(key.get(), kDigits / 2, digits, kDigits, nullptr, &count, &end) != 0 ||
      count != kDigits / 2 || size == kLimit ||
      !std::all_of(digits + kDigits, digits + size,
                   [](char c) { return c == '\n' || c == '\r'; })) {
    throw std::runtime_error(
        "The key must be 64 hexadecimal digits, as from: openssl rand -hex 32");
  }
  return key;
}

ProfileId MakeId() {
  ProfileId id{};
  randombytes_buf(id.data(), id.size());
  return id;
}

ProfileId ReadId(int fd) {
  const Prefix prefix = ReadPrefix(fd);
  Check(lseek(fd, 0, SEEK_SET) < 0 ? -1 : 0, "Cannot read the encrypted profile");
  ProfileId id{};
  std::copy(prefix.begin() + kMagic.size() + 1, prefix.end(), id.begin());
  return id;
}

void Seal(const fs::path& folder,
          const ProfileId& id,
          std::span<const unsigned char> key,
          int fd,
          const std::function<bool(const fs::path&)>& keep) {
  Writer out(fd, id, key);
  for (auto entry = fs::recursive_directory_iterator(folder);
       entry != fs::recursive_directory_iterator(); ++entry) {
    const fs::path path = entry->path().lexically_relative(folder);
    if (Skipped(path) || (keep && entry.depth() == 0 && !keep(entry->path()))) {
      entry.disable_recursion_pending();
      continue;
    }
    if (path.native().size() > kMaxPath) {
      throw std::runtime_error("The profile has a path that is too long");
    }
    const fs::file_status status = entry->symlink_status();
    if (fs::is_directory(status)) {
      WriteEntry(out, kFolder, path.native(), 0);
    } else if (fs::is_regular_file(status)) {
      WriteFile(out, entry->path(), path);
    }
  }
  WriteEntry(out, kEnd, "", 0);
  out.Finish();
}

void Unseal(int fd, std::span<const unsigned char> key, const fs::path& folder) {
  Reader in(fd, key);
  const Secret buffer = MakeSecret(kChunk);
  while (true) {
    std::array<unsigned char, kEntry> entry{};
    in.Read(entry);
    size_t length = 0;
    for (size_t i = 0; i < 2; ++i) {
      length |= static_cast<size_t>(entry.at(1 + i)) << (8 * i);
    }
    uint64_t left = 0;
    for (size_t i = 0; i < 8; ++i) {
      left |= static_cast<uint64_t>(entry.at(3 + i)) << (8 * i);
    }
    if (entry[0] == kEnd) {
      break;
    }
    std::string path(std::min(length, kMaxPath), '\0');
    in.Read({reinterpret_cast<unsigned char*>(path.data()), path.size()});
    if (length > kMaxPath || !Safe(path)) {
      throw std::runtime_error("The encrypted profile has an unsafe path");
    }
    const std::string target = folder / path;
    if (entry[0] == kFolder) {
      Check(mkdir(target.c_str(), S_IRWXU), "Cannot open the profile in memory");
      continue;
    }
    if (entry[0] != kFile) {
      throw std::runtime_error("The encrypted profile has an unknown entry");
    }
    const File file(Check(open(target.c_str(), O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC,
                               S_IRUSR | S_IWUSR),
                          "Cannot open the profile in memory"));
    while (left > 0) {
      const std::span part(buffer.get(), static_cast<size_t>(std::min<uint64_t>(left, kChunk)));
      in.Read(part);
      WriteFull(file.get(), part, "Cannot open the profile in memory");
      left -= part.size();
    }
  }
  in.Finish();
}

std::optional<uint64_t> Fingerprint(const fs::path& folder) {
  // The kernel stamps changes with a clock that moves every few milliseconds.
  constexpr int64_t kSettled = 20'000'000;
  const auto nanoseconds = [](const timespec& time) {
    return int64_t{time.tv_sec} * 1'000'000'000 + time.tv_nsec;
  };
  timespec now{};
  clock_gettime(CLOCK_REALTIME, &now);
  uint64_t sum = 0;
  for (auto entry = fs::recursive_directory_iterator(folder);
       entry != fs::recursive_directory_iterator(); ++entry) {
    const fs::path path = entry->path().lexically_relative(folder);
    if (Skipped(path)) {
      entry.disable_recursion_pending();
      continue;
    }
    struct stat info {};
    if (lstat(entry->path().c_str(), &info) != 0 || !S_ISREG(info.st_mode)) {
      continue;
    }
    const int64_t changed = nanoseconds(info.st_ctim);
    if (changed > nanoseconds(now) - kSettled) {
      return std::nullopt;
    }
    const std::string line = path.native() + '\0' + std::to_string(info.st_ino) + ' ' +
                             std::to_string(info.st_size) + ' ' + std::to_string(changed);
    uint64_t hash = 0;
    static_assert(sizeof(hash) == crypto_shorthash_BYTES);
    constexpr std::array<unsigned char, crypto_shorthash_KEYBYTES> kNoKey{};
    crypto_shorthash(reinterpret_cast<unsigned char*>(&hash),
                     reinterpret_cast<const unsigned char*>(line.data()), line.size(),
                     kNoKey.data());
    sum += hash;
  }
  return sum;
}

void Replace(const fs::path& file, int fd) {
  const std::string part = file.native() + ".part";
  const std::string what = "Cannot save " + file.native();
  unlink(part.c_str());
  try {
    const File out(Check(
        open(part.c_str(), O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, S_IRUSR | S_IWUSR),
        what));
    Check(lseek(fd, 0, SEEK_SET) < 0 ? -1 : 0, what);
    std::array<unsigned char, kChunk> buffer{};
    while (const size_t count = ReadFull(fd, buffer, what.c_str())) {
      WriteFull(out.get(), Bytes(buffer).first(count), what.c_str());
    }
    Check(fsync(out.get()), what);
    Check(rename(part.c_str(), file.c_str()), what);
  } catch (...) {
    unlink(part.c_str());
    throw;
  }
  const File parent(
      Check(open(file.parent_path().c_str(), O_RDONLY | O_DIRECTORY | O_CLOEXEC), what));
  Check(fsync(parent.get()), what);
}
