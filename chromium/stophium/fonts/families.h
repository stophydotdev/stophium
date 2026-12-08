#ifndef STOPHIUM_FONTS_FAMILIES_H_
#define STOPHIUM_FONTS_FAMILIES_H_

#include <fontconfig/fontconfig.h>

#include <string>
#include <vector>

#include "base/types/expected.h"

namespace stophium::fonts {

// An installed font face: its file, its index in the file, and the style name
// it shows under its new family.
struct Face {
  std::string file;
  int index = 0;
  std::string style;
};

// A family the generated config shows, and the installed faces renamed to it.
struct Family {
  std::string name;
  std::vector<Face> faces;
};

// The family the fallback fonts share. IsVisibleMatch() never shows a family
// starting with '.', and without full or PostScript names neither local() nor
// Local Font Access lists them.
inline constexpr char kFallbackFamily[] = ".fallback";

// The installed faces, found through `config`, that show each of `names`: an
// installed font of that name, else an open, metric-compatible stand-in, else
// a last-resort font. Then the fallback fonts for emoji, CJK and other scripts
// under kFallbackFamily. Fails naming the families no installed font can show.
base::expected<std::vector<Family>, std::string> FindFamilies(
    FcConfig* config,
    const std::vector<std::string>& names);

}  // namespace stophium::fonts

#endif  // STOPHIUM_FONTS_FAMILIES_H_
