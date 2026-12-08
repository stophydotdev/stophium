#include "stophium/fonts/config.h"

#include <fontconfig/fontconfig.h>

#include <set>
#include <string>
#include <vector>

#include "base/compiler_specific.h"
#include "base/containers/span.h"
#include "base/files/file_path.h"
#include "base/files/scoped_temp_dir.h"
#include "base/scoped_environment_variable_override.h"
#include "stophium/persona/persona.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace stophium::fonts {
namespace {

std::string Get(FcPattern* pattern, const char* object) {
  FcChar8* value = nullptr;
  return FcPatternGetString(pattern, object, 0, &value) == FcResultMatch
             ? reinterpret_cast<const char*>(value)
             : "";
}

std::vector<FcPattern*> Fonts(FcFontSet* set) {
  // SAFETY: FcFontList returns `nfont` patterns at `fonts`.
  return UNSAFE_BUFFERS(
      std::vector(set->fonts, set->fonts + static_cast<size_t>(set->nfont)));
}

std::string Match(FcConfig* config, const char* family) {
  FcPattern* pattern = FcPatternCreate();
  FcPatternAddString(pattern, FC_FAMILY,
                     reinterpret_cast<const FcChar8*>(family));
  FcConfigSubstitute(config, pattern, FcMatchPattern);
  FcDefaultSubstitute(pattern);
  FcResult result;
  FcPattern* match = FcFontMatch(config, pattern, &result);
  FcPatternDestroy(pattern);
  std::string name = match ? Get(match, FC_FAMILY) : "";
  if (match) {
    FcPatternDestroy(match);
  }
  return name;
}

// Runs fontconfig on the config, with the fonts installed here: the build box
// and the browser image have DejaVu, which backs any family as a last resort.
TEST(FontsConfigTest, ShowsExactlyThePersonaFamilies) {
  // The test launcher points fontconfig at fonts next to the test binary.
  base::ScopedEnvironmentVariableOverride sysroot("FONTCONFIG_SYSROOT");
  base::ScopedTempDir dir;
  ASSERT_TRUE(dir.CreateUniqueTempDir());
  persona::Persona persona;
  persona.platform_os = "windows";
  // Chrome on Windows draws Helvetica in Arial, and there is no font of
  // that name.
  persona.fonts = std::vector<std::string>{"Arial", "Helvetica", "Segoe UI",
                                           "No Such Family", "arial"};
  base::expected<base::FilePath, std::string> path =
      WriteConfig(persona, dir.GetPath());
  ASSERT_TRUE(path.has_value()) << path.error();
  EXPECT_EQ(WriteConfig(persona, dir.GetPath()), path);

  FcConfig* config = FcConfigCreate();
  ASSERT_TRUE(FcConfigParseAndLoad(
      config, reinterpret_cast<const FcChar8*>(path->value().c_str()), FcTrue));
  ASSERT_TRUE(FcConfigBuildFonts(config));
  FcPattern* any = FcPatternCreate();
  FcObjectSet* objects =
      FcObjectSetBuild(FC_FAMILY, FC_STYLE, FC_FULLNAME, FC_POSTSCRIPT_NAME,
                       FC_FILE, FC_INDEX, nullptr);
  FcFontSet* set = FcFontList(config, any, objects);
  ASSERT_TRUE(set);

  std::set<std::string> families;
  std::set<std::string> arial;
  for (FcPattern* font : Fonts(set)) {
    const std::string family = Get(font, FC_FAMILY);
    if (family.starts_with('.')) {
      EXPECT_EQ(Get(font, FC_FULLNAME), "");
      EXPECT_EQ(Get(font, FC_POSTSCRIPT_NAME), "");
      continue;
    }
    families.insert(family);
    if (family == "Arial") {
      arial.insert(Get(font, FC_STYLE) + "|" + Get(font, FC_FULLNAME) + "|" +
                   Get(font, FC_POSTSCRIPT_NAME));
    }
  }
  EXPECT_EQ(families,
            (std::set<std::string>{"Arial", "No Such Family", "Segoe UI"}));
  EXPECT_TRUE(arial.contains("Regular|Arial|Arial"));
  EXPECT_EQ(Match(config, "sans-serif"), "Arial");
  EXPECT_EQ(Match(config, "system-ui"), "Segoe UI");

  FcFontSetDestroy(set);
  FcObjectSetDestroy(objects);
  FcPatternDestroy(any);
  FcConfigDestroy(config);
}

}  // namespace
}  // namespace stophium::fonts
