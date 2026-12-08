#include "stophium/fonts/fonts.h"

#include <optional>
#include <string>
#include <vector>

#include "stophium/persona/persona.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace stophium::fonts {
namespace {

constexpr char kFixedPref[] = "webkit.webprefs.fonts.fixed.Zyyy";

persona::Persona WithFonts(std::string os) {
  persona::Persona persona;
  persona.platform_os = os;
  persona.fonts = std::vector<std::string>{"Arial"};
  return persona;
}

TEST(FontsTest, WithoutFontsEverythingStaysStock) {
  persona::Persona persona;
  persona.platform_os = "windows";
  EXPECT_TRUE(IsVisibleMatch(persona, "Liberation Sans", "Arimo"));
  EXPECT_EQ(GetOsDefaults(persona), nullptr);
  EXPECT_EQ(DefaultFamily(persona, kFixedPref), std::nullopt);
}

TEST(FontsTest, OnlyTheRequestedFamilyShows) {
  const persona::Persona persona = WithFonts("windows");
  EXPECT_TRUE(IsVisibleMatch(persona, "arial", "Arial"));
  // Skia takes Arial for its metric twin; Windows has no Liberation Sans.
  EXPECT_FALSE(IsVisibleMatch(persona, "Liberation Sans", "Arial"));
  EXPECT_FALSE(IsVisibleMatch(persona, "monospace", "Consolas"));
  EXPECT_FALSE(IsVisibleMatch(persona, ".fallback", ".fallback"));
}

TEST(FontsTest, LinuxShowsFontconfigsGenericNames) {
  const persona::Persona persona = WithFonts("linux");
  EXPECT_TRUE(IsVisibleMatch(persona, "Monospace", "DejaVu Sans Mono"));
  EXPECT_FALSE(IsVisibleMatch(persona, "Monospace", ".fallback"));
  EXPECT_FALSE(IsVisibleMatch(persona, "Arimo", "Liberation Sans"));
}

TEST(FontsTest, DefaultsFollowTheOs) {
  EXPECT_EQ(DefaultFamily(WithFonts("windows"), kFixedPref), "Consolas");
  EXPECT_EQ(
      DefaultFamily(WithFonts("macos"), "webkit.webprefs.fonts.sansserif.Zyyy"),
      "Helvetica");
  EXPECT_EQ(GetOsDefaults(WithFonts("windows"))->system_ui, "Segoe UI");
  EXPECT_EQ(DefaultFamily(WithFonts("linux"), kFixedPref), std::nullopt);
  EXPECT_EQ(
      DefaultFamily(WithFonts("windows"), "webkit.webprefs.fonts.fixed.Jpan"),
      std::nullopt);
}

}  // namespace
}  // namespace stophium::fonts
