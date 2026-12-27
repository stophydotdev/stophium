#include "folder.h"

#include <unistd.h>

#include <algorithm>
#include <array>
#include <cerrno>
#include <csignal>
#include <cstdlib>
#include <fstream>
#include <stdexcept>
#include <string_view>
#include <utility>

#include <nlohmann/json.hpp>

namespace {
namespace fs = std::filesystem;
using Json = nlohmann::json;

// Playwright, Puppeteer, ChromeDriver and browser-use.
constexpr auto kThrowawayNames = std::to_array<std::string_view>(
    {"playwright_chromiumdev_profile-", "puppeteer_dev_chrome_profile-", "org.chromium.Chromium.",
     ".org.chromium.Chromium.", "com.google.Chrome.", ".com.google.Chrome.",
     "browser-use-chrome-"});
constexpr auto kUsed = std::to_array<const char*>(
    {"Cookies", "Network/Cookies", "Login Data", "Local Storage", "History", "Web Data"});
constexpr auto kTopLevel = std::to_array<std::string_view>(
    {"BrowserMetrics", "BrowserMetrics-spare.pma", "Crash Reports", "Crashpad",
     "DevToolsActivePort", "First Run", "GPUPersistentCache", "GrShaderCache", "GraphiteDawnCache",
     "Last Version", "Local State", "ShaderCache", "SingletonCookie", "SingletonLock",
     "SingletonSocket", "Variations", "component_crx_cache", "extensions_crx_cache",
     "segmentation_platform"});

bool Used(const fs::path& profile) {
  return std::ranges::any_of(kUsed, [&](const char* name) { return fs::exists(profile / name); });
}

/// The folders directly in folder.
std::vector<fs::path> Folders(const fs::path& folder) {
  std::vector<fs::path> found;
  std::error_code error;
  for (const auto& entry : fs::directory_iterator(folder, error)) {
    if (entry.is_directory(error) && !entry.is_symlink(error)) {
      found.push_back(entry.path());
    }
  }
  return found;
}

/// Skips files that are not valid JSON, as the browser does.
bool Merge(const fs::path& from, const fs::path& to) {
  const auto read = [](const fs::path& path) {
    std::ifstream file(path);
    return Json::parse(file, nullptr, false);
  };
  const Json settings = read(from);
  if (!settings.is_object()) {
    return false;
  }
  Json all = read(to);
  if (!all.is_object()) {
    all = Json::object();
  }
  all.merge_patch(settings);
  fs::create_directories(to.parent_path());
  std::ofstream file(to, std::ios::trunc);
  file << all.dump(-1, ' ', false, Json::error_handler_t::replace);
  if (!file.flush()) {
    throw std::runtime_error("Cannot write to memory");
  }
  return true;
}
}

bool Throwaway(const fs::path& folder) {
  std::error_code error;
  const fs::path path = fs::weakly_canonical(fs::absolute(folder), error);
  for (const char* name : {"TMPDIR", "TMP", "TEMP", "/tmp", "/var/tmp"}) {
    const char* value = name[0] == '/' ? name : std::getenv(name);
    if (value == nullptr || !fs::path(value).is_absolute()) {
      continue;
    }
    const fs::path temporary = fs::weakly_canonical(value, error);
    const fs::path inside = path.lexically_relative(temporary);
    const std::string first = inside.empty() ? "" : inside.begin()->native();
    if (std::ranges::any_of(kThrowawayNames,
                            [&](std::string_view prefix) { return first.starts_with(prefix); })) {
      return true;
    }
  }
  return false;
}

bool HasPlainProfile(const fs::path& folder) {
  return std::ranges::any_of(Folders(folder), Used);
}

bool InUse(const fs::path& folder) {
  std::error_code error;
  const std::string owner = fs::read_symlink(folder / "SingletonLock", error);
  if (error) {
    return false;
  }
  const int pid = std::atoi(owner.substr(owner.rfind('-') + 1).c_str());
  return pid > 0 && (kill(pid, 0) == 0 || errno == EPERM);
}

bool BrowserOwns(const fs::path& path) {
  return std::ranges::find(kTopLevel, path.filename().native()) != kTopLevel.end() ||
         (fs::is_directory(fs::symlink_status(path)) && fs::exists(path / "Preferences") &&
          Used(path));
}

std::vector<fs::path> TakeSettings(const fs::path& folder, const fs::path& memory) {
  std::vector<fs::path> taken;
  const auto take = [&](const fs::path& path) {
    if (fs::is_regular_file(folder / path) && Merge(folder / path, memory / path)) {
      taken.push_back(folder / path);
    }
  };
  take("Local State");
  for (const fs::path& profile : Folders(folder)) {
    const std::string name = profile.filename();
    if (name == "Default" || name.starts_with("Profile ")) {
      take(fs::path(name) / "Preferences");
    }
  }
  if (fs::exists(folder / "First Run")) {
    std::ofstream(memory / "First Run") << "";
  }
  if (fs::is_directory(folder / "NativeMessagingHosts")) {
    fs::copy(folder / "NativeMessagingHosts", memory / "NativeMessagingHosts",
             fs::copy_options::recursive | fs::copy_options::overwrite_existing);
  }
  return taken;
}
