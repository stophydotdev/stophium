#ifndef STOPHIUM_FONTS_FONTS_H_
#define STOPHIUM_FONTS_FONTS_H_

#include <optional>
#include <string_view>

namespace stophium::persona {
struct Persona;
}

namespace stophium::fonts {

// The families a desktop OS gives the CSS generic families and system-ui.
struct OsDefaults {
  std::string_view standard;
  std::string_view serif;
  std::string_view sans_serif;
  std::string_view fixed;
  std::string_view cursive;
  std::string_view fantasy;
  std::string_view math;
  std::string_view system_ui;
  // The CSS system fonts menu, small-caption and status-bar, and their pixel
  // size; empty where they are Blink's default (16px Arial) on the OS too.
  std::string_view menu;
  float menu_size = 0;
};

// The defaults of the persona's OS when it lists fonts and claims Windows or
// macOS, else nullptr: Linux defaults are the ones Chrome already uses.
const OsDefaults* GetOsDefaults(const persona::Persona& persona);
const OsDefaults* GetOsDefaults();

// Whether a font fontconfig matched under family `matched` may answer a
// lookup for family `requested`. With a persona that lists fonts, fontconfig
// offers exactly those families, each under its own name, plus fallback fonts
// under names starting with '.'. Skia still accepts some stand-ins (Arial when
// asked for "Liberation Sans") and answers the generic names, so only an exact
// match keeps families the persona lacks hidden. Always true without such a
// persona.
bool IsVisibleMatch(const persona::Persona& persona,
                    std::string_view requested,
                    std::string_view matched);
bool IsVisibleMatch(std::string_view requested, std::string_view matched);

// The family a CSS generic font pref ("webkit.webprefs.fonts.<generic>.Zyyy")
// defaults to on the persona's OS, or nullopt to keep Chrome's default.
std::optional<std::string_view> DefaultFamily(const persona::Persona& persona,
                                              std::string_view pref_name);
std::optional<std::string_view> DefaultFamily(std::string_view pref_name);

}  // namespace stophium::fonts

#endif  // STOPHIUM_FONTS_FONTS_H_
