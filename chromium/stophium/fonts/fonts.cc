#include "stophium/fonts/fonts.h"

#include <array>
#include <optional>
#include <string_view>
#include <utility>

#include "base/strings/string_util.h"
#include "stophium/persona/persona.h"

namespace stophium::fonts {
namespace {

// Chrome's own defaults on each OS: chrome/app/resources/locale_settings_*.grd,
// with Windows' ClearType default (Consolas) and the family Blink resolves
// system-ui to there.
constexpr OsDefaults kWindows = {
    .standard = "Times New Roman",
    .serif = "Times New Roman",
    .sans_serif = "Arial",
    .fixed = "Consolas",
    .cursive = "Comic Sans MS",
    .fantasy = "Impact",
    .math = "Cambria Math",
    .system_ui = "Segoe UI",
    // Windows' menu, caption and status fonts at default settings: 9pt.
    .menu = "Segoe UI",
    .menu_size = 12,
};

// macOS draws system-ui in San Francisco, which pages cannot name; Helvetica
// Neue held that role before it, and every Mac has it.
constexpr OsDefaults kMacos = {
    .standard = "Times",
    .serif = "Times",
    .sans_serif = "Helvetica",
    .fixed = "Menlo",
    .cursive = "Apple Chancery",
    .fantasy = "Papyrus",
    .math = "STIX Two Math",
    .system_ui = "Helvetica Neue",
};

constexpr std::
    array<std::pair<std::string_view, std::string_view OsDefaults::*>, 7>
        kPrefs = {{
            {"webkit.webprefs.fonts.standard.Zyyy", &OsDefaults::standard},
            {"webkit.webprefs.fonts.serif.Zyyy", &OsDefaults::serif},
            {"webkit.webprefs.fonts.sansserif.Zyyy", &OsDefaults::sans_serif},
            {"webkit.webprefs.fonts.fixed.Zyyy", &OsDefaults::fixed},
            {"webkit.webprefs.fonts.cursive.Zyyy", &OsDefaults::cursive},
            {"webkit.webprefs.fonts.fantasy.Zyyy", &OsDefaults::fantasy},
            {"webkit.webprefs.fonts.math.Zyyy", &OsDefaults::math},
        }};

bool IsLinux(const persona::Persona& persona) {
  return persona.platform_os.value_or("linux") == "linux";
}

}  // namespace

const OsDefaults* GetOsDefaults(const persona::Persona& persona) {
  if (!persona.fonts || !persona.platform_os) {
    return nullptr;
  }
  if (*persona.platform_os == "windows") {
    return &kWindows;
  }
  if (*persona.platform_os == "macos") {
    return &kMacos;
  }
  return nullptr;
}

const OsDefaults* GetOsDefaults() {
  return GetOsDefaults(persona::Current());
}

bool IsVisibleMatch(const persona::Persona& persona,
                    std::string_view requested,
                    std::string_view matched) {
  if (!persona.fonts || requested.empty()) {
    return true;
  }
  if (matched.starts_with('.')) {
    return false;
  }
  if (base::EqualsCaseInsensitiveASCII(requested, matched)) {
    return true;
  }
  // Fontconfig answers these with its default fonts, and Chrome on Linux shows
  // them (its fixed-width default is "Monospace"); Windows and macOS have no
  // such families.
  return IsLinux(persona) &&
         (base::EqualsCaseInsensitiveASCII(requested, "sans") ||
          base::EqualsCaseInsensitiveASCII(requested, "serif") ||
          base::EqualsCaseInsensitiveASCII(requested, "monospace"));
}

bool IsVisibleMatch(std::string_view requested, std::string_view matched) {
  return IsVisibleMatch(persona::Current(), requested, matched);
}

std::optional<std::string_view> DefaultFamily(const persona::Persona& persona,
                                              std::string_view pref_name) {
  const OsDefaults* defaults = GetOsDefaults(persona);
  if (!defaults) {
    return std::nullopt;
  }
  for (const auto& [name, field] : kPrefs) {
    if (name == pref_name) {
      return defaults->*field;
    }
  }
  return std::nullopt;
}

std::optional<std::string_view> DefaultFamily(std::string_view pref_name) {
  return DefaultFamily(persona::Current(), pref_name);
}

}  // namespace stophium::fonts
