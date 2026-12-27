#include "profile.h"

#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

#include <array>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <stdexcept>
#include <string>
#include <thread>
#include <vector>

#include "file.h"

namespace {
namespace fs = std::filesystem;
using Bytes = std::vector<unsigned char>;

constexpr size_t kKeySize = crypto_secretstream_xchacha20poly1305_KEYBYTES;

void Expect(bool ok, const std::string& what) {
  if (!ok) {
    throw std::logic_error(what);
  }
}

std::string Temporary() {
  std::string path = (fs::temp_directory_path() / "profile-test-XXXXXX").native();
  Expect(mkdtemp(path.data()) != nullptr, "mkdtemp");
  return path;
}

std::string Text(const fs::path& path) {
  std::ifstream file(path, std::ios::binary);
  return {std::istreambuf_iterator<char>(file), {}};
}

void Append(Bytes& out, unsigned char type, const std::string& path, const std::string& contents) {
  out.push_back(type);
  for (size_t i = 0; i < 2; ++i) {
    out.push_back(static_cast<unsigned char>(path.size() >> (8 * i)));
  }
  for (size_t i = 0; i < 8; ++i) {
    out.push_back(static_cast<unsigned char>(uint64_t{contents.size()} >> (8 * i)));
  }
  out.insert(out.end(), path.begin(), path.end());
  out.insert(out.end(), contents.begin(), contents.end());
}

/// Seals entries that Seal would never write, as someone with the key could.
File Forge(const Bytes& entries, const Secret& key) {
  std::string prefix = "stophium-profile\2" + std::string(ProfileId().size(), 'i');
  std::array<unsigned char, crypto_secretstream_xchacha20poly1305_HEADERBYTES> header{};
  crypto_secretstream_xchacha20poly1305_state state{};
  crypto_secretstream_xchacha20poly1305_init_push(&state, header.data(), key.get());
  Bytes sealed(entries.size() + crypto_secretstream_xchacha20poly1305_ABYTES);
  crypto_secretstream_xchacha20poly1305_push(
      &state, sealed.data(), nullptr, entries.data(), entries.size(),
      reinterpret_cast<const unsigned char*>(prefix.data()), prefix.size(),
      crypto_secretstream_xchacha20poly1305_TAG_FINAL);
  File file(Check(memfd_create("forged", MFD_CLOEXEC), "memfd_create"));
  prefix.append(header.begin(), header.end()).append(sealed.begin(), sealed.end());
  Expect(write(file.get(), prefix.data(), prefix.size()) == static_cast<ssize_t>(prefix.size()),
         "write");
  Check(lseek(file.get(), 0, SEEK_SET) < 0 ? -1 : 0, "lseek");
  return file;
}

void Keeps(const fs::path& root, const Secret& key) {
  const fs::path from = root / "from";
  const fs::path to = root / "to";
  fs::create_directories(from / "Default/Cache");
  fs::create_directories(from / "Default/Extensions/Cache");
  fs::create_directory(to);
  const std::string large(200000, 'x');
  std::ofstream(from / "Default/Cookies") << large;
  std::ofstream(from / "Default/Empty") << "";
  std::ofstream(from / "Default/Cache/page") << "again";
  std::ofstream(from / "Default/Extensions/Cache/script") << "kept";
  fs::create_symlink("/etc/passwd", from / "SingletonLock");
  Check(mkfifo((from / "pipe").c_str(), 0600), "mkfifo");

  const fs::path sealed = root / "sealed";
  File file(Check(memfd_create("sealed", MFD_CLOEXEC), "memfd_create"));
  const ProfileId id = MakeId();
  Seal(from, id, {key.get(), kKeySize}, file.get());
  Check(lseek(file.get(), 0, SEEK_SET) < 0 ? -1 : 0, "lseek");
  Expect(ReadId(file.get()) == id, "A sealed profile shows its id");
  std::ofstream(sealed) << "old";
  std::ofstream(root / "sealed.part") << "left by a crash";
  Replace(sealed, file.get());
  Expect(!fs::exists(root / "sealed.part"), "The unfinished file is gone");
  file = File(Check(open(sealed.c_str(), O_RDONLY | O_CLOEXEC), "open"));
  Unseal(file.get(), {key.get(), kKeySize}, to);
  Expect(Text(to / "Default/Cookies") == large, "Large files come back");
  Expect(fs::is_empty(to / "Default/Empty"), "Empty files come back");
  Expect(Text(to / "Default/Extensions/Cache/script") == "kept", "Only the browser's caches go");
  Expect(!fs::exists(to / "Default/Cache"), "Caches stay out");
  Expect(!fs::exists(fs::symlink_status(to / "SingletonLock")) && !fs::exists(to / "pipe"),
         "Links and special files stay out");
}

void Notices(const fs::path& root) {
  const fs::path folder = root / "watched";
  fs::create_directories(folder / "Default/Cache");
  std::ofstream(folder / "Default/Cookies") << "one";
  Expect(!Fingerprint(folder), "A fresh change is not settled");
  const auto settle = [] { std::this_thread::sleep_for(std::chrono::milliseconds(50)); };
  settle();
  const auto before = Fingerprint(folder);
  std::ofstream(folder / "Default/Cache/page") << "again";
  settle();
  Expect(before && Fingerprint(folder) == before, "Caches do not count as a change");
  std::ofstream(folder / "Default/Cookies") << "two";
  settle();
  Expect(Fingerprint(folder) != before, "A change of the same size counts");
}

void Refuses(const fs::path& root, const Secret& key) {
  const fs::path inside = root / "inside";
  const auto refused = [&](const Bytes& entries) {
    fs::remove_all(inside);
    fs::create_directory(inside);
    const File file = Forge(entries, key);
    try {
      Unseal(file.get(), {key.get(), kKeySize}, inside);
    } catch (const std::runtime_error&) {
      return true;
    }
    return false;
  };
  const auto entry = [](unsigned char type, const std::string& path) {
    Bytes entries;
    Append(entries, type, path, type == 2 ? "text" : "");
    Append(entries, 0, "", "");
    return entries;
  };
  Expect(!refused(entry(2, "good")) && Text(inside / "good") == "text",
         "A forged file can be good");
  for (const std::string& path :
       {std::string("../outside"), (root / "outside").native(), std::string("a/../../outside"),
        std::string(".."), std::string("."), std::string("./outside"), std::string(),
        std::string("outside/"), std::string("out\0side", 8), std::string(5000, 'a')}) {
    Expect(refused(entry(2, path)) && refused(entry(1, path)), "Refuses the path " + path);
  }
  Expect(refused(entry(3, "link")), "Refuses unknown entries");
  Bytes twice;
  Append(twice, 2, "same", "one");
  Append(twice, 2, "same", "two");
  Append(twice, 0, "", "");
  Expect(refused(twice), "Refuses to write a file twice");
  Bytes endless;
  Append(endless, 2, "file", "text");
  Expect(refused(endless), "Refuses a list without an end");
  endless.at(3) = 0xff;
  endless.at(10) = 0xff;
  Expect(refused(endless), "Refuses a size beyond the data");
  Bytes extra = entry(2, "file");
  extra.push_back(0);
  Expect(refused(extra), "Refuses data after the end");
  Expect(!fs::exists(root / "outside"), "Nothing is written outside the folder");
}
}

int main() {
  try {
    Expect(sodium_init() >= 0, "sodium_init");
    const Secret key = MakeSecret(kKeySize);
    randombytes_buf(key.get(), kKeySize);
    const fs::path root = Temporary();
    Keeps(root, key);
    Notices(root);
    Refuses(root, key);
    fs::remove_all(root);
  } catch (const std::exception& error) {
    std::fprintf(stderr, "%s\n", error.what());
    return EXIT_FAILURE;
  }
}
