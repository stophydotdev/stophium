#include "stophium/fonts/config.h"

#include <fontconfig/fontconfig.h>
#include <stdio.h>

#include <algorithm>
#include <map>
#include <memory>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/command_line.h"
#include "base/environment.h"
#include "base/files/file_util.h"
#include "base/hash/sha1.h"
#include "base/strings/escape.h"
#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "stophium/fonts/families.h"
#include "stophium/fonts/fonts.h"
#include "stophium/persona/persona.h"

namespace stophium::fonts {
namespace {

// Debian's fonts-wine keeps Wine's Windows-compatible fonts (Tahoma,
// Wingdings, Webdings, Marlett, MS Sans Serif) outside fontconfig's dirs.
constexpr char kWineFonts[] = "/usr/share/wine/fonts";

// Chrome on Windows and Linux draws these in their alternates (Blink's
// AlternateFamilyName()), which a record lists beside them; only macOS ships
// fonts of these names.
constexpr std::pair<std::string_view, std::string_view> kAlternates[] = {
    {"Times", "Times New Roman"},
    {"Helvetica", "Arial"},
    {"Courier", "Courier New"},
};

// content::switches::kSystemFontFamily, which //stophium cannot depend on.
constexpr char kSystemFontFamilySwitch[] = "system-font-family";

bool Lists(const std::vector<std::string>& names, std::string_view name) {
  return std::ranges::any_of(names, [&](const std::string& listed) {
    return base::EqualsCaseInsensitiveASCII(listed, name);
  });
}

// The persona's families that get fonts of their own.
std::vector<std::string> ShownFamilies(const persona::Persona& persona) {
  std::vector<std::string> names = *persona.fonts;
  if (persona.platform_os != "macos") {
    std::erase_if(names, [&](const std::string& name) {
      return std::ranges::any_of(kAlternates, [&](const auto& alternate) {
        return base::EqualsCaseInsensitiveASCII(name, alternate.first) &&
               Lists(*persona.fonts, alternate.second);
      });
    });
  }
  return names;
}

struct Config {
  std::string text;
  // Installed font file, and the name of its link in the fonts dir.
  std::vector<std::pair<std::string, std::string>> links;
};

std::string String(std::string_view value) {
  return base::StrCat({"<string>", base::EscapeForHTML(value), "</string>"});
}

std::string Assign(std::string_view object, std::string_view value) {
  return base::StrCat({"<edit name=\"", object, "\" mode=\"assign_replace\">",
                       String(value), "</edit>"});
}

// Fontconfig answers lookups that fall through to a generic family with
// `family` first. Blink asks for generic families only as a last resort; it
// takes its defaults from Chrome's font prefs (DefaultFamily()).
std::string Alias(std::string_view generic, std::string_view family) {
  return base::StrCat({"  <alias binding=\"same\"><family>", generic,
                       "</family><prefer><family>", base::EscapeForHTML(family),
                       "</family></prefer></alias>\n"});
}

// `root` is where the config lives: fonts/ holds a link to each font file, and
// cache/ the cache fontconfig writes for them.
Config Render(const std::vector<Family>& families,
              const OsDefaults* defaults,
              std::string_view root,
              std::string_view system_config) {
  const std::string fonts = base::StrCat({root, "/fonts"});
  Config config;
  config.text = base::StrCat(
      {"<?xml version=\"1.0\"?>\n"
       "<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n"
       "<fontconfig>\n  <dir>",
       base::EscapeForHTML(fonts), "</dir>\n  <cachedir>",
       base::EscapeForHTML(root), "/cache</cachedir>\n"});
  // Ahead of the system config, so these come before its own preferences.
  if (defaults) {
    base::StrAppend(
        &config.text,
        {Alias("sans-serif", defaults->sans_serif),
         Alias("sans", defaults->sans_serif), Alias("serif", defaults->serif),
         Alias("monospace", defaults->fixed), Alias("mono", defaults->fixed),
         Alias("cursive", defaults->cursive),
         Alias("fantasy", defaults->fantasy), Alias("math", defaults->math),
         Alias("system-ui", defaults->system_ui)});
  }
  // For its rendering settings (hinting, antialiasing) and generic families.
  // Its fonts stay out: <selectfont> below rejects every file but the links.
  if (!system_config.empty()) {
    base::StrAppend(&config.text,
                    {"  <include ignore_missing=\"yes\">",
                     base::EscapeForHTML(system_config), "</include>\n"});
  }

  // A family the persona shows matches by name. The system config asks for a
  // color font when it takes a name for emoji ("Segoe UI Emoji"), and color
  // outranks the family in fontconfig's matching.
  for (const Family& family : families) {
    if (!family.name.starts_with('.')) {
      base::StrAppend(&config.text,
                      {"  <match target=\"pattern\"><test name=\"family\" "
                       "qual=\"first\">",
                       String(family.name),
                       "</test><edit name=\"color\" mode=\"delete_all\"/>"
                       "</match>\n"});
    }
  }

  std::map<std::pair<std::string_view, std::string_view>, std::string> links;
  std::string accept;
  for (const Family& family : families) {
    const bool fallback = family.name.starts_with('.');
    for (const Face& face : family.faces) {
      auto [it, added] = links.try_emplace({family.name, face.file});
      if (added) {
        std::string name =
            base::StrCat({base::NumberToString(links.size()),
                          base::FilePath(face.file).FinalExtension()});
        it->second = base::StrCat({fonts, "/", name});
        config.links.emplace_back(face.file, std::move(name));
      }
      const std::string& link = it->second;
      const std::string index = base::NumberToString(face.index);

      // A variable font's file and index also name its variable pattern,
      // which is not the face FindFaces() found.
      base::StrAppend(
          &accept,
          {"    <acceptfont><pattern><patelt name=\"file\">", String(link),
           "</patelt><patelt name=\"index\"><int>", index,
           "</int></patelt><patelt name=\"variable\"><bool>false</bool>"
           "</patelt></pattern></acceptfont>\n"});

      // Renames the face when fontconfig scans the link, so every lookup
      // (family, full and PostScript name, listing) sees the new names.
      base::StrAppend(
          &config.text,
          {"  <match target=\"scan\"><test name=\"file\">", String(link),
           "</test><test name=\"index\"><int>", index, "</int></test>",
           Assign("family", family.name), Assign("familylang", "en")});
      if (fallback) {
        base::StrAppend(
            &config.text,
            {"<edit name=\"fullname\" mode=\"delete_all\"/>"
             "<edit name=\"postscriptname\" mode=\"delete_all\"/>"});
      } else {
        const bool regular = face.style == "Regular";
        std::string postscript;
        base::RemoveChars(family.name, " ", &postscript);
        if (!regular) {
          std::string style;
          base::RemoveChars(face.style, " ", &style);
          base::StrAppend(&postscript, {"-", style});
        }
        base::StrAppend(
            &config.text,
            {Assign("style", face.style), Assign("stylelang", "en"),
             Assign("fullname",
                    regular ? family.name
                            : base::StrCat({family.name, " ", face.style})),
             Assign("fullnamelang", "en"),
             Assign("postscriptname", postscript)});
      }
      config.text += "</match>\n";
    }
  }

  // Accept rules win over reject rules: only the faces found above remain.
  base::StrAppend(
      &config.text,
      {"  <selectfont>\n    <acceptfont><glob>", base::EscapeForHTML(fonts),
       "</glob><glob>", base::EscapeForHTML(fonts), "/*</glob></acceptfont>\n",
       accept,
       "    <rejectfont><glob>*</glob><pattern/></rejectfont>\n"
       "  </selectfont>\n</fontconfig>\n"});
  return config;
}

}  // namespace

base::expected<base::FilePath, std::string> WriteConfig(
    const persona::Persona& persona,
    const base::FilePath& parent) {
  if (!persona.fonts) {
    return base::unexpected("the persona lists no fonts");
  }

  std::unique_ptr<base::Environment> environment = base::Environment::Create();
  // What fontconfig loads without this config: a relative include searches
  // fontconfig's config dirs. Asking fontconfig instead would create its
  // current config, which must wait for FONTCONFIG_FILE.
  const std::string system_config =
      environment->GetVar("FONTCONFIG_FILE").value_or("fonts.conf");
  FcConfig* system = FcInitLoadConfigAndFonts();
  if (!system) {
    return base::unexpected(
        base::StrCat({"fontconfig cannot load ", system_config}));
  }
  FcConfigAppFontAddDir(system, reinterpret_cast<const FcChar8*>(kWineFonts));
  base::expected<std::vector<Family>, std::string> families =
      FindFamilies(system, ShownFamilies(persona));
  FcConfigDestroy(system);
  if (!families.has_value()) {
    return base::unexpected(families.error());
  }

  const OsDefaults* defaults = GetOsDefaults(persona);
  const std::string key = Render(*families, defaults, "", system_config).text;
  // Named by a digest of its contents, so a later launch with the same record
  // reuses the config and the font cache it holds. (base::FastHash() differs
  // between processes.)
  const base::FilePath root = parent.Append(
      base::StrCat({"stophium-fonts-",
                    base::HexEncode(base::SHA1Hash(base::as_byte_span(key)))}));
  const base::FilePath config_file = root.Append("fonts.conf");
  if (base::PathExists(config_file)) {
    return config_file;
  }

  base::FilePath staging;
  if (!base::CreateTemporaryDirInDir(parent, "stophium-fonts-", &staging)) {
    return base::unexpected(
        base::StrCat({"cannot create a directory in ", parent.value()}));
  }
  const Config config =
      Render(*families, defaults, root.value(), system_config);
  const base::FilePath fonts = staging.Append("fonts");
  bool written = base::CreateDirectory(fonts) &&
                 base::CreateDirectory(staging.Append("cache"));
  for (const auto& [file, name] : config.links) {
    written = written && base::CreateSymbolicLink(base::FilePath(file),
                                                  fonts.Append(name));
  }
  written =
      written && base::WriteFile(staging.Append("fonts.conf"), config.text);
  // rename() fails when another launch has just written the same config;
  // either copy serves.
  if (written && rename(staging.value().c_str(), root.value().c_str()) == 0) {
    return config_file;
  }
  base::DeletePathRecursively(staging);
  if (base::PathExists(config_file)) {
    return config_file;
  }
  return base::unexpected(
      base::StrCat({"cannot write a fontconfig config in ", parent.value()}));
}

base::expected<void, std::string> InitializeBrowserProcess(
    base::CommandLine& command_line) {
  const persona::Persona& persona = persona::Current();
  if (!persona.fonts) {
    return base::ok();
  }
  base::FilePath temp;
  if (!base::GetTempDir(&temp)) {
    return base::unexpected("--stophium-persona: fonts: no temp dir");
  }
  base::expected<base::FilePath, std::string> config =
      WriteConfig(persona, temp);
  if (!config.has_value()) {
    return base::unexpected(
        base::StrCat({"--stophium-persona: fonts: ", config.error()}));
  }
  base::Environment::Create()->SetVar("FONTCONFIG_FILE", config->value());
  if (const OsDefaults* defaults = GetOsDefaults(persona);
      defaults && !command_line.HasSwitch(kSystemFontFamilySwitch)) {
    command_line.AppendSwitchASCII(kSystemFontFamilySwitch,
                                   std::string(defaults->system_ui));
  }
  return base::ok();
}

}  // namespace stophium::fonts
