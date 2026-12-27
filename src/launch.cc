#include <fcntl.h>
#include <linux/magic.h>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/vfs.h>
#include <sys/wait.h>
#include <unistd.h>

#include <algorithm>
#include <charconv>
#include <chrono>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <optional>
#include <span>
#include <sstream>
#include <stdexcept>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#include "file.h"
#include "profile.h"

namespace {
namespace fs = std::filesystem;
using Clock = std::chrono::steady_clock;
using std::chrono::milliseconds;
using std::chrono::seconds;

constexpr const char* kMemory = "/dev/shm";
constexpr std::string_view kFolderPrefix = "stophium-";
constexpr auto kPatience = seconds(5);
constexpr size_t kKeySize = crypto_secretstream_xchacha20poly1305_KEYBYTES;

struct Options {
  std::string profile;
  std::string key_file;
  std::string new_key_file;
  std::string import;
  int key_fd = -1;
  int save_every = 0;
  std::string user_data_dir;
  bool cache_size = false;
  std::vector<std::string> rest;
};

void Say(const std::string& message) {
  std::fprintf(stderr, "Stophium: %s\n", message.c_str());
}

int Number(std::string_view text, const char* option) {
  int number = -1;
  const auto [end, error] = std::from_chars(text.data(), text.data() + text.size(), number);
  if (error != std::errc() || end != text.data() + text.size() || number < 0) {
    throw std::runtime_error(std::string(option) + " needs a number");
  }
  return number;
}

std::optional<Options> Parse(std::span<char*> args) {
  Options options;
  bool found = false;
  bool positional = false;
  for (const std::string_view arg : args) {
    positional = positional || arg == "--";
    std::string value;
    // Chromium also takes switches with one dash.
    const auto is = [&](std::string_view name) {
      const size_t dashes = std::min<size_t>(arg.find_first_not_of('-'), 2);
      if (positional || dashes == 0 || arg.size() < dashes ||
          !arg.substr(dashes).starts_with(name)) {
        return false;
      }
      const std::string_view rest = arg.substr(dashes + name.size());
      if (!rest.empty() && rest[0] != '=') {
        return false;
      }
      value = rest.empty() ? rest : rest.substr(1);
      return true;
    };
    const auto own = [&](std::string_view name) {
      if (!is(name)) {
        return false;
      }
      if (value.empty()) {
        throw std::runtime_error("--" + std::string(name) + " needs a value after =");
      }
      return found = true;
    };
    if (own("stophium-profile")) {
      options.profile = value;
    } else if (own("stophium-key-file")) {
      options.key_file = value;
    } else if (own("stophium-key-fd")) {
      options.key_fd = Number(value, "--stophium-key-fd");
    } else if (own("stophium-save-every")) {
      options.save_every = Number(value, "--stophium-save-every");
    } else if (own("stophium-import")) {
      options.import = value;
    } else if (own("stophium-new-key-file")) {
      options.new_key_file = value;
    } else if (is("user-data-dir")) {
      options.user_data_dir = value;
    } else {
      options.cache_size = options.cache_size || is("disk-cache-size");
      options.rest.emplace_back(arg);
    }
  }
  if (!found) {
    return std::nullopt;
  }
  if (options.profile.empty()) {
    throw std::runtime_error("Name the encrypted profile with --stophium-profile=FILE");
  }
  if (options.key_file.empty() == (options.key_fd < 0)) {
    throw std::runtime_error("Give one key, with --stophium-key-file=FILE or --stophium-key-fd=N");
  }
  if (options.key_fd >= 0 && options.key_fd < 3) {
    throw std::runtime_error("--stophium-key-fd cannot be standard input, output or error");
  }
  return options;
}

Secret LoadKey(const std::string& path) {
  return ReadKey(
      File(Check(open(path.c_str(), O_RDONLY | O_CLOEXEC), "Cannot open " + path)).get());
}

bool Lock(int fd, seconds patience) {
  const auto deadline = Clock::now() + patience;
  while (flock(fd, LOCK_EX | LOCK_NB) != 0) {
    if (errno != EWOULDBLOCK) {
      Fail("Cannot lock the profile");
    }
    if (Clock::now() >= deadline) {
      return false;
    }
    std::this_thread::sleep_for(milliseconds(50));
  }
  return true;
}

File OpenFolder(const fs::path& path) {
  return File(open(path.c_str(), O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC));
}

/// A private folder in memory. It is locked while in use, so that another start can remove it
/// after this process was killed.
class Folder {
 public:
  Folder() {
    struct statfs info {};
    if (statfs(kMemory, &info) != 0 || info.f_type != TMPFS_MAGIC) {
      throw std::runtime_error(std::string(kMemory) + " is not in memory");
    }
    RemoveOld();
    struct stat here {};
    struct stat locked {};
    do {
      std::string name = (fs::path(kMemory) / kFolderPrefix).native() + "XXXXXX";
      if (mkdtemp(name.data()) == nullptr) {
        Fail("Cannot make a folder in " + std::string(kMemory));
      }
      path_ = name;
      lock_ = OpenFolder(path_);
    } while (lock_.get() < 0 || flock(lock_.get(), LOCK_EX | LOCK_NB) != 0 ||
             fstat(lock_.get(), &locked) != 0 || lstat(path_.c_str(), &here) != 0 ||
             here.st_ino != locked.st_ino);
  }
  Folder(const Folder&) = delete;
  Folder& operator=(const Folder&) = delete;
  ~Folder() {
    std::error_code error;
    fs::remove_all(path_, error);
    if (error) {
      Say("Cannot remove " + path_.native() + ": " + error.message());
    }
  }
  const fs::path& path() const { return path_; }

 private:
  static void RemoveOld() {
    std::error_code error;
    for (const auto& entry : fs::directory_iterator(kMemory, error)) {
      if (!entry.path().filename().native().starts_with(kFolderPrefix)) {
        continue;
      }
      const File folder = OpenFolder(entry.path());
      struct stat info {};
      if (folder.get() >= 0 && fstat(folder.get(), &info) == 0 && info.st_uid == geteuid() &&
          flock(folder.get(), LOCK_EX | LOCK_NB) == 0) {
        fs::remove_all(entry.path(), error);
      }
    }
  }

  fs::path path_;
  File lock_;
};

/// The encrypted file, locked against other browsers, and its profile opened in memory.
class Profile {
 public:
  Profile(const std::string& path, Secret key)
      : file_(fs::weakly_canonical(fs::absolute(path))), key_(std::move(key)) {
    if (fs::is_directory(file_)) {
      throw std::runtime_error(file_.native() + " is a folder");
    }
    const std::string name = file_.native() + ".lock";
    lock_ = File(Check(open(name.c_str(), O_RDWR | O_CREAT | O_NOFOLLOW | O_CLOEXEC, 0600),
                       "Cannot open " + name));
    if (!Lock(lock_.get(), kPatience)) {
      throw std::runtime_error("Another browser is using " + file_.native());
    }
  }

  bool Exists() const { return fs::symlink_status(file_).type() != fs::file_type::not_found; }

  void Open() {
    const File file(Check(open(file_.c_str(), O_RDONLY | O_NOFOLLOW | O_CLOEXEC),
                          "Cannot open " + file_.native()));
    Unseal(file.get(), {key_.get(), kKeySize}, folder_.path());
  }

  void Mark() const {
    File(Check(
        open((folder_.path() / kOpenMarker).c_str(), O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600),
        "Cannot write to memory"));
  }

  /// Encrypts a folder that nothing changes. The result is not saved yet.
  File Pack(const fs::path& folder) const {
    File packed(Check(memfd_create("stophium", MFD_CLOEXEC), "Cannot use memory"));
    Seal(folder, {key_.get(), kKeySize}, packed.get());
    return packed;
  }

  File Pack() const {
    if (access((folder_.path() / kOpenMarker).c_str(), F_OK) != 0) {
      throw std::runtime_error("Something emptied " + folder_.path().native() +
                               ". Kept the last saved profile");
    }
    return Pack(folder_.path());
  }

  void Save(const File& packed) const { Replace(file_, packed.get()); }
  void SetKey(Secret key) { key_ = std::move(key); }
  const fs::path& file() const { return file_; }
  const fs::path& folder() const { return folder_.path(); }

 private:
  fs::path file_;
  Secret key_;
  File lock_;
  Folder folder_;
};

/// The state and process group that /proc shows for a process or thread.
std::pair<char, pid_t> StateAndGroup(const fs::path& path) {
  std::ifstream file(path / "stat");
  std::string text;
  std::getline(file, text);
  const size_t name = text.rfind(')');
  if (name == std::string::npos) {
    return {0, 0};
  }
  std::istringstream fields(text.substr(name + 1));
  char state = 0;
  pid_t parent = 0;
  pid_t group = 0;
  fields >> state >> parent >> group;
  return {state, group};
}

bool Paused(pid_t group) {
  if (StateAndGroup("/proc/" + std::to_string(group)).first != 'T') {
    return false;
  }
  for (const auto& process : fs::directory_iterator("/proc")) {
    if (process.path().filename().native().find_first_not_of("0123456789") != std::string::npos ||
        StateAndGroup(process.path()).second != group) {
      continue;
    }
    std::error_code exited;
    for (const auto& thread : fs::directory_iterator(process.path() / "task", exited)) {
      const char state = StateAndGroup(thread.path()).first;
      if (state != 'T' && state != 'Z' && state != 'X' && state != 0) {
        return false;
      }
    }
  }
  return true;
}

class Browser {
 public:
  Browser(const std::string& chrome,
          std::vector<std::string> args,
          const sigset_t& mask,
          const fs::path& folder) {
    std::vector<char*> argv;
    argv.reserve(args.size() + 1);
    for (std::string& arg : args) {
      argv.push_back(arg.data());
    }
    argv.push_back(nullptr);
    const pid_t parent = getpid();
    pid_ = Check(fork(), "Cannot start the browser");
    if (pid_ == 0) {
      setpgid(0, 0);
      prctl(PR_SET_PDEATHSIG, SIGKILL);
      if (getppid() != parent) {
        _exit(EXIT_FAILURE);
      }
      setenv("BREAKPAD_DUMP_LOCATION", (folder / "Crash Reports").c_str(), 1);
      sigprocmask(SIG_SETMASK, &mask, nullptr);
      execv(chrome.c_str(), argv.data());
      std::perror(chrome.c_str());
      _exit(127);
    }
    setpgid(pid_, pid_);
  }

  /// Collects exited processes. True once the browser itself has exited.
  bool Reap() {
    int status = 0;
    while (true) {
      const pid_t pid = waitpid(-1, &status, WNOHANG);
      if (pid <= 0) {
        return status_.has_value();
      }
      if (pid == pid_) {
        status_ = status;
      }
    }
  }

  /// Waits for the processes the browser left, which may still write to the profile.
  void Finish() const {
    const auto deadline = Clock::now() + kPatience;
    bool killed = false;
    while (true) {
      const pid_t pid = waitpid(-1, nullptr, WNOHANG);
      if (pid < 0) {
        return;
      }
      if (pid > 0) {
        continue;
      }
      if (Clock::now() >= deadline) {
        if (killed) {
          return;
        }
        kill(-pid_, SIGKILL);
        killed = true;
      }
      std::this_thread::sleep_for(milliseconds(5));
    }
  }

  void Kill() const { kill(pid_, SIGKILL); }

  /// The browser stops at the first signal of a kind and dies at the second. A signal to a whole
  /// container or service reaches it directly, so this first looks whether it is already stopping.
  void Forward(int signal) {
    if (!forwarded_) {
      forwarded_ = true;
      std::this_thread::sleep_for(milliseconds(100));
      const uint64_t caught = Caught();
      const auto has = [caught](int number) { return (caught >> (number - 1) & 1) != 0; };
      if (!has(signal) && (has(SIGHUP) || has(SIGINT) || has(SIGTERM))) {
        return;
      }
    }
    kill(pid_, signal);
  }

  /// Runs work while no browser process can write. The files are then as after a sudden kill,
  /// which SQLite and LevelDB recover from.
  template <typename Work>
  auto WhilePaused(Work work) const {
    struct Pause {
      explicit Pause(pid_t group) : group(group) { kill(-group, SIGSTOP); }
      ~Pause() { kill(-group, SIGCONT); }
      Pause(const Pause&) = delete;
      Pause& operator=(const Pause&) = delete;
      pid_t group;
    };
    const Pause pause(pid_);
    const auto deadline = Clock::now() + seconds(1);
    while (!Paused(pid_)) {
      if (Clock::now() >= deadline) {
        throw std::runtime_error("The browser is too busy to save now");
      }
      std::this_thread::sleep_for(milliseconds(1));
    }
    return work();
  }

  int status() const { return status_.value_or(0); }

 private:
  uint64_t Caught() const {
    std::ifstream file("/proc/" + std::to_string(pid_) + "/status");
    std::string line;
    while (std::getline(file, line)) {
      if (line.starts_with("SigCgt:")) {
        return std::strtoull(line.c_str() + 7, nullptr, 16);
      }
    }
    return 0;
  }

  pid_t pid_;
  std::optional<int> status_;
  bool forwarded_ = false;
};

/// Dies as a process with this wait status did.
[[noreturn]] void ExitLike(int status) {
  if (WIFSIGNALED(status)) {
    const int number = WTERMSIG(status);
    std::signal(number, SIG_DFL);
    sigset_t only{};
    sigemptyset(&only);
    sigaddset(&only, number);
    raise(number);
    sigprocmask(SIG_UNBLOCK, &only, nullptr);
  }
  _exit(WIFEXITED(status) ? WEXITSTATUS(status) : EXIT_FAILURE);
}

/// One byte stops core files, and is the only limit that also stops a core_pattern program.
void StopCoreDumps() {
  rlimit limit{};
  getrlimit(RLIMIT_CORE, &limit);
  limit.rlim_max = std::min<rlim_t>(limit.rlim_max, 1);
  limit.rlim_cur = limit.rlim_max;
  setrlimit(RLIMIT_CORE, &limit);
}

void WarnAboutSwap() {
  std::ifstream file("/proc/swaps");
  std::string line;
  std::getline(file, line);
  while (std::getline(file, line)) {
    if (line.find("zram") == std::string::npos) {
      Say("Swap is on, so the system may write the open profile to disk");
      return;
    }
  }
}

void Import(Profile& profile, const std::string& source) {
  if (profile.Exists()) {
    throw std::runtime_error(profile.file().native() + " already exists");
  }
  if (!fs::exists(fs::path(source) / "Local State")) {
    throw std::runtime_error(source + " is not a profile folder");
  }
  std::error_code error;
  const std::string owner = fs::read_symlink(fs::path(source) / "SingletonLock", error);
  if (!error) {
    const int pid = std::atoi(owner.substr(owner.rfind('-') + 1).c_str());
    if (pid > 0 && (kill(pid, 0) == 0 || errno == EPERM)) {
      throw std::runtime_error("Close the browser that uses " + source + " first");
    }
  }
  profile.Save(profile.Pack(source));
  Say("Saved " + profile.file().native() + ". " + source +
      " still holds the logins unencrypted: delete it");
}

void ChangeKey(Profile& profile, const std::string& key_file) {
  profile.Open();
  profile.SetKey(LoadKey(key_file));
  profile.Save(profile.Pack(profile.folder()));
  Say("Changed the key of " + profile.file().native() +
      ". Older copies still open with the old key");
}

void SaveWhileOpen(const Profile& profile, const Browser& browser) {
  try {
    profile.Save(browser.WhilePaused([&profile] { return profile.Pack(); }));
  } catch (const std::exception& error) {
    Say(error.what());
  }
}

int Watch(const Options& options,
          const Profile& profile,
          Browser& browser,
          const sigset_t& signals) {
  const auto pause = seconds(options.save_every);
  auto next = Clock::now() + pause;
  while (true) {
    siginfo_t info{};
    int number = 0;
    if (options.save_every == 0) {
      number = sigwaitinfo(&signals, &info);
    } else {
      const auto left =
          std::max(milliseconds(0), std::chrono::duration_cast<milliseconds>(next - Clock::now()));
      const timespec timeout{left.count() / 1000, left.count() % 1000 * 1000000};
      number = sigtimedwait(&signals, &info, &timeout);
      if (number < 0 && errno == EAGAIN) {
        SaveWhileOpen(profile, browser);
        next = Clock::now() + pause;
      }
    }
    if (number == SIGCHLD) {
      if (browser.Reap()) {
        browser.Finish();
        return browser.status();
      }
    } else if (number == SIGRTMIN) {
      browser.Kill();
    } else if (number > 0) {
      browser.Forward(number);
    }
  }
}

int Run(const Options& options,
        const std::string& chrome,
        const sigset_t& mask,
        const sigset_t& signals,
        std::vector<int> inherited) {
  Secret key = options.key_fd >= 0 ? ReadKey(options.key_fd) : LoadKey(options.key_file);
  if (options.key_fd >= 0) {
    close(options.key_fd);
    std::erase(inherited, options.key_fd);
  }
  if (!options.user_data_dir.empty() &&
      fs::exists(fs::path(options.user_data_dir) / "Local State")) {
    throw std::runtime_error(
        options.user_data_dir +
        " holds an unencrypted profile. Use --stophium-import, or another folder");
  }
  WarnAboutSwap();
  Profile profile(options.profile, std::move(key));
  if (!options.import.empty()) {
    Import(profile, options.import);
    return 0;
  }
  if (!options.new_key_file.empty()) {
    ChangeKey(profile, options.new_key_file);
    return 0;
  }
  if (profile.Exists()) {
    profile.Open();
  } else {
    Say("Starting a new profile for " + profile.file().native());
  }
  profile.Mark();

  std::vector<std::string> args = options.rest;
  args.insert(args.begin() + 1, "--user-data-dir=" + profile.folder().native());
  if (!options.cache_size) {
    args.insert(args.begin() + 1, "--disk-cache-size=67108864");
  }
  Browser browser(chrome, std::move(args), mask, profile.folder());
  for (const int fd : inherited) {
    close(fd);
  }
  const File null(open("/dev/null", O_RDWR | O_CLOEXEC));
  dup2(null.get(), STDIN_FILENO);
  dup2(null.get(), STDOUT_FILENO);

  const int status = Watch(options, profile, browser, signals);
  try {
    profile.Save(profile.Pack());
  } catch (const std::exception& error) {
    Say(error.what());
    return status == 0 ? W_EXITCODE(EXIT_FAILURE, 0) : status;
  }
  return status;
}

/// The first process only passes signals on and exits like the browser, so that the second one
/// can still save and clean up when a client kills the first.
int Supervise(const Options& options, const std::string& chrome) {
  std::vector<int> inherited;
  for (const auto& entry : fs::directory_iterator("/proc/self/fd")) {
    const int fd = std::atoi(entry.path().filename().c_str());
    if (fd > STDERR_FILENO) {
      inherited.push_back(fd);
    }
  }
  std::erase_if(inherited, [](int fd) { return fcntl(fd, F_GETFD) < 0; });

  std::signal(SIGCHLD, SIG_DFL);
  sigset_t signals{};
  sigemptyset(&signals);
  for (const int number : {SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGUSR1, SIGUSR2, SIGCHLD, SIGRTMIN}) {
    sigaddset(&signals, number);
  }
  sigset_t blocked = signals;
  sigaddset(&blocked, SIGPIPE);
  sigset_t mask{};
  sigprocmask(SIG_BLOCK, &blocked, &mask);
  StopCoreDumps();

  const pid_t parent = getpid();
  const pid_t child = Check(fork(), "Cannot start");
  if (child == 0) {
    setpgid(0, 0);
    prctl(PR_SET_DUMPABLE, 0);
    prctl(PR_SET_CHILD_SUBREAPER, 1);
    prctl(PR_SET_PDEATHSIG, SIGRTMIN);
    if (getppid() != parent) {
      _exit(EXIT_FAILURE);
    }
    int status = W_EXITCODE(EXIT_FAILURE, 0);
    try {
      status = Run(options, chrome, mask, signals, inherited);
    } catch (const std::exception& error) {
      Say(error.what());
    }
    ExitLike(status);
  }
  for (const int fd : inherited) {
    close(fd);
  }
  while (true) {
    const int number = sigwaitinfo(&signals, nullptr);
    int status = 0;
    if (number == SIGCHLD) {
      if (waitpid(child, &status, WNOHANG) == child) {
        ExitLike(status);
      }
    } else if (number > 0) {
      kill(child, number);
    }
  }
}
}

int main(int argc, char** argv) {
  try {
    const std::string chrome = fs::read_symlink("/proc/self/exe").replace_filename("chrome");
    const auto options = Parse({argv, static_cast<size_t>(argc)});
    if (!options) {
      execv(chrome.c_str(), argv);
      std::perror(chrome.c_str());
      return 127;
    }
    if (sodium_init() < 0) {
      throw std::runtime_error("Cannot start the encryption library");
    }
    return Supervise(*options, chrome);
  } catch (const std::exception& error) {
    Say(error.what());
    return EXIT_FAILURE;
  }
}
