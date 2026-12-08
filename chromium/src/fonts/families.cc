#include "stophium/fonts/families.h"

#include <fontconfig/fontconfig.h>

#include <algorithm>
#include <cmath>
#include <iterator>
#include <optional>
#include <string>
#include <string_view>
#include <tuple>
#include <utility>
#include <vector>

#include "base/compiler_specific.h"
#include "base/containers/span.h"
#include "base/strings/strcat.h"
#include "base/strings/string_split.h"
#include "base/strings/string_util.h"

namespace stophium::fonts {
namespace {

// Open fonts that render a Windows or macOS family under its name, best first.
// Each list starts with fonts that share the family's advance widths, so text
// measures as it does on the real OS; fontconfig's 30-metric-aliases.conf and
// Microsoft (Selawik) document those. Consolas, Verdana, Comic Sans MS and the
// CJK families have no such font, so theirs are the closest open designs.
constexpr std::pair<std::string_view, std::string_view> kStandIns[] = {
    {"Arial", "Liberation Sans,Arimo"},
    {"Arial Narrow", "Liberation Sans Narrow,Nimbus Sans Narrow"},
    {"Times New Roman", "Liberation Serif,Tinos"},
    {"Courier New", "Liberation Mono,Cousine"},
    {"Calibri", "Carlito"},
    {"Cambria", "Caladea"},
    {"Georgia", "Gelasio"},
    {"Segoe UI", "Selawik"},
    {"Segoe UI Light", "Selawik Light"},
    {"Segoe UI Semilight", "Selawik Semilight"},
    {"Segoe UI Semibold", "Selawik Semibold"},
    {"Segoe UI Emoji", "Selawik"},
    {"Segoe UI Symbol", "Selawik"},
    {"Segoe UI Historic", "Selawik"},
    {"Tahoma", "Tahoma,DejaVu Sans Condensed"},
    {"Microsoft Sans Serif", "MS Sans Serif"},
    // Wine's Webdings maps only the symbol code page, through which Skia does
    // not look up ASCII, so pages would not see it; the last resort shows.
    {"Webdings", ""},
    {"Lucida Console", "Liberation Mono,Cousine"},
    {"Andale Mono", "Liberation Mono,Cousine"},
    {"Symbol", "Standard Symbols PS,Symbol"},
    {"Helvetica", "Nimbus Sans,TeX Gyre Heros,Liberation Sans"},
    {"Helvetica Neue", "Nimbus Sans,TeX Gyre Heros,Liberation Sans"},
    {"Helvetica Narrow", "Nimbus Sans Narrow"},
    {"Times", "Nimbus Roman,TeX Gyre Termes,Liberation Serif"},
    {"Courier", "Nimbus Mono PS,TeX Gyre Cursor,Liberation Mono"},
    {"Palatino", "P052,TeX Gyre Pagella"},
    {"Palatino Linotype", "P052,TeX Gyre Pagella"},
    {"Book Antiqua", "P052,TeX Gyre Pagella"},
    {"Bookman", "URW Bookman,TeX Gyre Bonum"},
    {"Bookman Old Style", "URW Bookman,TeX Gyre Bonum"},
    {"ITC Bookman", "URW Bookman,TeX Gyre Bonum"},
    {"Avant Garde", "URW Gothic,TeX Gyre Adventor"},
    {"ITC Avant Garde Gothic", "URW Gothic,TeX Gyre Adventor"},
    {"Century Gothic", "URW Gothic,TeX Gyre Adventor"},
    {"New Century Schoolbook", "C059,TeX Gyre Schola"},
    {"Century Schoolbook", "C059,TeX Gyre Schola"},
    {"Zapf Chancery", "Z003,TeX Gyre Chorus"},
    {"ITC Zapf Chancery", "Z003,TeX Gyre Chorus"},
    {"Monotype Corsiva", "Z003,TeX Gyre Chorus"},
    {"Zapf Dingbats", "D050000L"},
    {"ITC Zapf Dingbats", "D050000L"},
    {"Menlo", "DejaVu Sans Mono"},
    {"Monaco", "DejaVu Sans Mono"},
    {"Consolas", "Cascadia Mono"},
    {"Verdana", "DejaVu Sans"},
    {"Geneva", "DejaVu Sans"},
    {"Lucida Grande", "DejaVu Sans"},
    {"Lucida Sans Unicode", "DejaVu Sans"},
    {"Comic Sans MS", "Comic Neue"},
    {"Microsoft YaHei", "Noto Sans CJK SC"},
    {"Microsoft YaHei UI", "Noto Sans CJK SC"},
    {"SimHei", "Noto Sans CJK SC"},
    {"DengXian", "Noto Sans CJK SC"},
    {"PingFang SC", "Noto Sans CJK SC"},
    {"Heiti SC", "Noto Sans CJK SC"},
    {"SimSun", "Noto Serif CJK SC"},
    {"NSimSun", "Noto Serif CJK SC"},
    {"Songti SC", "Noto Serif CJK SC"},
    {"Microsoft JhengHei", "Noto Sans CJK TC"},
    {"Microsoft JhengHei UI", "Noto Sans CJK TC"},
    {"PingFang TC", "Noto Sans CJK TC"},
    {"Heiti TC", "Noto Sans CJK TC"},
    {"PingFang HK", "Noto Sans CJK HK"},
    {"MingLiU", "Noto Serif CJK TC"},
    {"PMingLiU", "Noto Serif CJK TC"},
    {"MingLiU-ExtB", "Noto Serif CJK TC"},
    {"PMingLiU-ExtB", "Noto Serif CJK TC"},
    {"Songti TC", "Noto Serif CJK TC"},
    {"Yu Gothic", "Noto Sans CJK JP"},
    {"Yu Gothic UI", "Noto Sans CJK JP"},
    {"Meiryo", "Noto Sans CJK JP"},
    {"Meiryo UI", "Noto Sans CJK JP"},
    {"MS PGothic", "Noto Sans CJK JP"},
    {"MS UI Gothic", "Noto Sans CJK JP"},
    {"Hiragino Sans", "Noto Sans CJK JP"},
    {"Hiragino Kaku Gothic ProN", "Noto Sans CJK JP"},
    {"MS Gothic", "Noto Sans Mono CJK JP"},
    {"BIZ UDGothic", "Noto Sans Mono CJK JP"},
    {"MS Mincho", "Noto Serif CJK JP"},
    {"MS PMincho", "Noto Serif CJK JP"},
    {"Yu Mincho", "Noto Serif CJK JP"},
    {"Hiragino Mincho ProN", "Noto Serif CJK JP"},
    {"Malgun Gothic", "Noto Sans CJK KR"},
    {"Gulim", "Noto Sans CJK KR"},
    {"Dotum", "Noto Sans CJK KR"},
    {"Apple SD Gothic Neo", "Noto Sans CJK KR"},
    {"Batang", "Noto Serif CJK KR"},
    {"AppleMyungjo", "Noto Serif CJK KR"},
};

// For a family that neither has a font of its name nor a stand-in above. Its
// widths differ from every OS's default families, so width probing still
// finds the family.
constexpr std::string_view kLastResort = "Noto Sans,DejaVu Sans";

// Text no persona family covers falls back to these, so emoji and other
// scripts still render.
constexpr std::string_view kFallbackFonts =
    "Noto Color Emoji,Noto Sans CJK JP,Noto Sans CJK KR,Noto Sans CJK SC,"
    "Noto Sans CJK TC,Noto Sans CJK HK,Noto Sans Arabic,Noto Sans Hebrew,"
    "Noto Sans Armenian,Noto Sans Georgian,Noto Sans Ethiopic,"
    "Noto Sans Devanagari,Noto Sans Bengali,Noto Sans Gujarati,"
    "Noto Sans Gurmukhi,Noto Sans Kannada,Noto Sans Malayalam,Noto Sans Oriya,"
    "Noto Sans Tamil,Noto Sans Telugu,Noto Sans Sinhala,Noto Sans Thai,"
    "Noto Sans Lao,Noto Sans Khmer,Noto Sans Myanmar,Noto Sans Symbols,"
    "Noto Sans Symbols2,Noto Sans Math,DejaVu Sans";

// Fontconfig answers these generic names itself, so a record that lists one
// gets no font of that name.
constexpr std::string_view kGenericFamilies[] = {
    "sans-serif", "sans",    "serif",     "monospace", "mono",
    "cursive",    "fantasy", "system-ui", "emoji",     "math",
};

std::vector<std::string_view> SplitList(std::string_view list) {
  return base::SplitStringPiece(list, ",", base::TRIM_WHITESPACE,
                                base::SPLIT_WANT_NONEMPTY);
}

std::optional<double> GetNumber(FcPattern* pattern, const char* object) {
  FcValue value;
  if (FcPatternGet(pattern, object, 0, &value) != FcResultMatch) {
    return std::nullopt;
  }
  if (value.type == FcTypeInteger) {
    return value.u.i;
  }
  if (value.type == FcTypeDouble) {
    return value.u.d;
  }
  return std::nullopt;
}

// Windows' style names, which Local Font Access reports there.
std::string StyleName(double weight, bool italic) {
  static constexpr std::pair<int, std::string_view> kWeights[] = {
      {FC_WEIGHT_THIN, "Thin"},           {FC_WEIGHT_EXTRALIGHT, "ExtraLight"},
      {FC_WEIGHT_LIGHT, "Light"},         {FC_WEIGHT_SEMILIGHT, "Semilight"},
      {FC_WEIGHT_REGULAR, "Regular"},     {FC_WEIGHT_MEDIUM, "Medium"},
      {FC_WEIGHT_SEMIBOLD, "Semibold"},   {FC_WEIGHT_BOLD, "Bold"},
      {FC_WEIGHT_EXTRABOLD, "ExtraBold"}, {FC_WEIGHT_BLACK, "Black"},
  };
  std::string_view name =
      std::ranges::min_element(kWeights, {}, [&](const auto& w) {
        return std::abs(w.first - weight);
      })->second;
  if (!italic) {
    return std::string(name);
  }
  return name == "Regular" ? "Italic" : base::StrCat({name, " Italic"});
}

// The installed faces of `family` Skia can render: SFNT, static, and of
// normal width when the family has any. One face per style, so each gets its
// own full and PostScript names.
std::vector<Face> FindFaces(FcConfig* config, std::string_view family) {
  const std::string name(family);
  FcPattern* pattern = FcPatternCreate();
  FcPatternAddString(pattern, FC_FAMILY,
                     reinterpret_cast<const FcChar8*>(name.c_str()));
  FcPatternAddBool(pattern, FC_SCALABLE, FcTrue);
  FcPatternAddBool(pattern, FC_VARIABLE, FcFalse);
  FcObjectSet* objects = FcObjectSetBuild(
      FC_FILE, FC_INDEX, FC_WEIGHT, FC_SLANT, FC_WIDTH, FC_FONTFORMAT, nullptr);
  FcFontSet* set = FcFontList(config, pattern, objects);
  FcObjectSetDestroy(objects);
  FcPatternDestroy(pattern);
  if (!set) {
    return {};
  }

  struct Found {
    Face face;
    double weight;
    double width;
  };
  std::vector<Found> found;
  // SAFETY: FcFontList returns `nfont` patterns at `fonts`.
  for (FcPattern* font : UNSAFE_BUFFERS(
           base::span(set->fonts, static_cast<size_t>(set->nfont)))) {
    FcChar8* file = nullptr;
    FcChar8* format = nullptr;
    int index = 0;
    if (FcPatternGetString(font, FC_FILE, 0, &file) != FcResultMatch ||
        FcPatternGetString(font, FC_FONTFORMAT, 0, &format) != FcResultMatch ||
        FcPatternGetInteger(font, FC_INDEX, 0, &index) != FcResultMatch) {
      continue;
    }
    const std::string_view font_format = reinterpret_cast<const char*>(format);
    if (font_format != "TrueType" && font_format != "CFF") {
      continue;
    }
    const double weight =
        GetNumber(font, FC_WEIGHT).value_or(FC_WEIGHT_REGULAR);
    found.push_back(
        {{reinterpret_cast<const char*>(file), index,
          StyleName(weight,
                    GetNumber(font, FC_SLANT).value_or(FC_SLANT_ROMAN) !=
                        FC_SLANT_ROMAN)},
         weight,
         GetNumber(font, FC_WIDTH).value_or(FC_WIDTH_NORMAL)});
  }
  FcFontSetDestroy(set);

  std::ranges::sort(found, {}, [](const Found& f) {
    return std::tie(f.face.file, f.face.index);
  });
  const bool has_normal_width = std::ranges::any_of(
      found, [](const Found& f) { return f.width == FC_WIDTH_NORMAL; });
  std::vector<Found> kept;
  for (Found& f : found) {
    if ((has_normal_width && f.width != FC_WIDTH_NORMAL) ||
        std::ranges::any_of(kept, [&](const Found& k) {
          return k.face.style == f.face.style;
        })) {
      continue;
    }
    kept.push_back(std::move(f));
  }
  // A family without a regular face (URW Bookman starts at Light) shows its
  // nearest one as regular, whose full name is the family's, as local()
  // expects.
  if (!kept.empty() && std::ranges::none_of(kept, [](const Found& f) {
        return f.face.style == "Regular";
      })) {
    std::ranges::min_element(kept, {}, [](const Found& f) {
      return std::pair(f.face.style.ends_with("Italic"),
                       std::abs(f.weight - FC_WEIGHT_REGULAR));
    })->face.style = "Regular";
  }
  std::vector<Face> faces;
  for (Found& f : kept) {
    faces.push_back(std::move(f.face));
  }
  return faces;
}

std::string_view StandInsFor(std::string_view family) {
  for (const auto& [name, stand_ins] : kStandIns) {
    if (base::EqualsCaseInsensitiveASCII(name, family)) {
      return stand_ins;
    }
  }
  return family;
}

}  // namespace

base::expected<std::vector<Family>, std::string> FindFamilies(
    FcConfig* config,
    const std::vector<std::string>& names) {
  std::vector<Family> families;
  std::vector<std::string_view> unbacked;
  for (const std::string& name : names) {
    if (std::ranges::any_of(kGenericFamilies,
                            [&](std::string_view generic) {
                              return base::EqualsCaseInsensitiveASCII(generic,
                                                                      name);
                            }) ||
        std::ranges::any_of(families, [&](const Family& family) {
          return base::EqualsCaseInsensitiveASCII(family.name, name);
        })) {
      continue;
    }
    std::vector<std::string_view> candidates = SplitList(StandInsFor(name));
    std::ranges::copy(SplitList(kLastResort), std::back_inserter(candidates));
    std::vector<Face> faces;
    for (std::string_view candidate : candidates) {
      faces = FindFaces(config, candidate);
      if (!faces.empty()) {
        break;
      }
    }
    if (faces.empty()) {
      unbacked.push_back(name);
      continue;
    }
    families.push_back({name, std::move(faces)});
  }
  if (!unbacked.empty()) {
    return base::unexpected(base::StrCat({"no installed font can show ",
                                          base::JoinString(unbacked, ", "),
                                          "; install fonts-dejavu-core"}));
  }

  Family fallback{kFallbackFamily, {}};
  for (std::string_view family : SplitList(kFallbackFonts)) {
    std::ranges::move(FindFaces(config, family),
                      std::back_inserter(fallback.faces));
  }
  if (!fallback.faces.empty()) {
    families.push_back(std::move(fallback));
  }
  return families;
}

}  // namespace stophium::fonts
