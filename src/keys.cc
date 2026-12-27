#include "keys.h"

#include <fcntl.h>
#include <linux/magic.h>
#include <sys/stat.h>
#include <sys/vfs.h>
#include <sys/wait.h>
#include <unistd.h>

#include <chrono>
#include <csignal>
#include <cstdlib>
#include <cstring>
#include <stdexcept>
#include <string>
#include <thread>
#include <vector>

#include "file.h"

namespace {
namespace fs = std::filesystem;
using std::chrono::milliseconds;
using std::chrono::seconds;

constexpr size_t kKeySize = crypto_secretstream_xchacha20poly1305_KEYBYTES;
constexpr size_t kHexSize = 2 * kKeySize;
// A locked keyring asks the user for a password. A new key does not wait for that.
constexpr auto kStorePatience = seconds(3);
constexpr auto kFindPatience = seconds(20);

std::string Name(const ProfileId& id) {
  std::string text(2 * id.size() + 1, '\0');
  sodium_bin2hex(text.data(), text.size(), id.data(), id.size());
  text.pop_back();
  return text;
}

fs::path KeyFolder() {
  const char* config = std::getenv("XDG_CONFIG_HOME");
  if (config != nullptr && fs::path(config).is_absolute()) {
    return fs::path(config) / "stophium/keys";
  }
  const char* home = std::getenv("HOME");
  if (home == nullptr || !fs::path(home).is_absolute()) {
    throw std::runtime_error(
        "There is no home folder to keep the profile's key in. Set HOME, pass "
        "--stophium-key-file=FILE, or pass --stophium-no-encrypt");
  }
  return fs::path(home) / ".config/stophium/keys";
}

bool KeyringMayAnswer() {
  if (std::getenv("DBUS_SESSION_BUS_ADDRESS") != nullptr) {
    return true;
  }
  const char* runtime = std::getenv("XDG_RUNTIME_DIR");
  return runtime != nullptr && access((fs::path(runtime) / "bus").c_str(), F_OK) == 0;
}

/// Runs secret-tool with input, and returns a pipe with its output if it succeeds in time.
std::optional<File> SecretTool(std::vector<std::string> args,
                               std::span<const unsigned char> input,
                               seconds patience) {
  if (!KeyringMayAnswer()) {
    return std::nullopt;
  }
  args.insert(args.begin(), "secret-tool");
  std::vector<char*> argv;
  argv.reserve(args.size() + 1);
  for (std::string& arg : args) {
    argv.push_back(arg.data());
  }
  argv.push_back(nullptr);
  int in[2];
  int out[2];
  Check(pipe2(in, O_CLOEXEC), "Cannot ask the keyring");
  File in_read(in[0]);
  File in_write(in[1]);
  Check(pipe2(out, O_CLOEXEC), "Cannot ask the keyring");
  File out_read(out[0]);
  File out_write(out[1]);
  const pid_t pid = Check(fork(), "Cannot ask the keyring");
  if (pid == 0) {
    sigset_t none{};
    sigemptyset(&none);
    sigprocmask(SIG_SETMASK, &none, nullptr);
    dup2(in_read.get(), STDIN_FILENO);
    dup2(out_write.get(), STDOUT_FILENO);
    const int null = open("/dev/null", O_WRONLY | O_CLOEXEC);
    dup2(null, STDERR_FILENO);
    // The client's own pipes to the browser are open here and are not marked to close.
    for (int fd = STDERR_FILENO + 1; fd < 1024; ++fd) {
      close(fd);
    }
    execvp(argv[0], argv.data());
    _exit(127);
  }
  in_read = File();
  out_write = File();
  const bool sent =
      write(in_write.get(), input.data(), input.size()) == static_cast<ssize_t>(input.size());
  in_write = File();
  const auto deadline = std::chrono::steady_clock::now() + patience;
  int status = 0;
  while (waitpid(pid, &status, WNOHANG) == 0) {
    if (std::chrono::steady_clock::now() >= deadline) {
      kill(pid, SIGKILL);
      waitpid(pid, &status, 0);
      return std::nullopt;
    }
    std::this_thread::sleep_for(milliseconds(5));
  }
  if (!sent || !WIFEXITED(status) || WEXITSTATUS(status) != 0) {
    return std::nullopt;
  }
  return out_read;
}

std::optional<Secret> FindInKeyring(const ProfileId& id, seconds patience) {
  const auto output =
      SecretTool({"lookup", "application", "stophium", "profile", Name(id)}, {}, patience);
  if (!output) {
    return std::nullopt;
  }
  try {
    return ReadKey(output->get());
  } catch (const std::runtime_error&) {
    return std::nullopt;
  }
}

bool KeepInKeyring(const ProfileId& id, const Secret& key, std::span<const unsigned char> hex) {
  if (!SecretTool(
          {"store", "--label=Stophium profile key", "application", "stophium", "profile", Name(id)},
          hex, kStorePatience)) {
    return false;
  }
  const auto stored = FindInKeyring(id, kStorePatience);
  return stored && sodium_memcmp(stored->get(), key.get(), kKeySize) == 0;
}

/// Whether path is on a file system that a container or a restart throws away.
bool Temporary(const fs::path& path) {
  struct statfs info {};
  Check(statfs(path.c_str(), &info), "Cannot use " + path.native());
  return info.f_type == TMPFS_MAGIC || info.f_type == RAMFS_MAGIC ||
         info.f_type == OVERLAYFS_SUPER_MAGIC;
}

dev_t Device(const fs::path& path) {
  struct stat info {};
  Check(stat(path.c_str(), &info), "Cannot use " + path.native());
  return info.st_dev;
}

void MakePrivate(const fs::path& folder) {
  if (fs::is_directory(folder)) {
    return;
  }
  MakePrivate(folder.parent_path());
  if (mkdir(folder.c_str(), S_IRWXU) != 0 && errno != EEXIST) {
    throw std::runtime_error("Cannot make " + folder.native() +
                             " for the profile's key: " + std::generic_category().message(errno) +
                             ". Pass --stophium-key-file=FILE or --stophium-no-encrypt");
  }
}

void KeepInFile(const ProfileId& id, std::span<const unsigned char> hex, const fs::path& folder) {
  const fs::path keys = KeyFolder();
  MakePrivate(keys);
  const fs::path place = fs::canonical(keys);
  const fs::path profile = fs::canonical(folder);
  if (std::mismatch(profile.begin(), profile.end(), place.begin(), place.end()).first ==
      profile.end()) {
    throw std::runtime_error("The key would be kept in " + place.native() +
                             ", inside the profile. Use another profile folder");
  }
  if (Temporary(place) && Device(place) != Device(profile)) {
    throw std::runtime_error(
        "The profile's key would be lost before the profile: " + place.native() +
        " goes away with this container. Keep that folder in a volume too, pass "
        "--stophium-key-file=FILE, or pass --stophium-no-encrypt");
  }
  const std::string name = place / Name(id);
  const std::string what = "Cannot write " + name;
  const File file(Check(
      open(name.c_str(), O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, S_IRUSR | S_IWUSR),
      what));
  if (write(file.get(), hex.data(), hex.size()) != static_cast<ssize_t>(hex.size()) ||
      write(file.get(), "\n", 1) != 1 || fsync(file.get()) != 0) {
    unlink(name.c_str());
    Fail(what);
  }
  const File parent(Check(open(place.c_str(), O_RDONLY | O_DIRECTORY | O_CLOEXEC), what));
  Check(fsync(parent.get()), what);
}
}

fs::path KeyFile(const ProfileId& id) {
  return KeyFolder() / Name(id);
}

Secret MakeKey(const ProfileId& id, const fs::path& folder) {
  Secret key = MakeSecret(kKeySize);
  crypto_secretstream_xchacha20poly1305_keygen(key.get());
  const Secret text = MakeSecret(kHexSize + 1);
  sodium_bin2hex(reinterpret_cast<char*>(text.get()), kHexSize + 1, key.get(), kKeySize);
  const std::span<const unsigned char> hex(text.get(), kHexSize);
  if (!KeepInKeyring(id, key, hex)) {
    KeepInFile(id, hex, folder);
  }
  return key;
}

std::optional<Secret> FindKey(const ProfileId& id) {
  const std::string name = KeyFile(id);
  const File file(open(name.c_str(), O_RDONLY | O_CLOEXEC));
  if (file.get() >= 0) {
    return ReadKey(file.get());
  }
  if (errno != ENOENT) {
    Fail("Cannot open the profile's key " + name);
  }
  return FindInKeyring(id, kFindPatience);
}

std::string DescribeKey(const ProfileId& id) {
  if (fs::exists(KeyFile(id))) {
    return KeyFile(id);
  }
  if (FindInKeyring(id, kFindPatience)) {
    return "secret-tool lookup application stophium profile " + Name(id);
  }
  return "";
}

void ForgetKey(const ProfileId& id) {
  if (unlink(KeyFile(id).c_str()) != 0) {
    SecretTool({"clear", "application", "stophium", "profile", Name(id)}, {}, kStorePatience);
  }
}
