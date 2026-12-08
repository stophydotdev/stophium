#ifndef STOPHIUM_FONTS_CONFIG_H_
#define STOPHIUM_FONTS_CONFIG_H_

#include <string>

#include "base/files/file_path.h"
#include "base/types/expected.h"

namespace base {
class CommandLine;
}

namespace stophium::persona {
struct Persona;
}

namespace stophium::fonts {

// Writes, under `parent`, a fontconfig config that shows exactly the persona's
// font families: each one an installed font of that name, else an open,
// metric-compatible stand-in renamed to it, else a last-resort font renamed to
// it. On Windows and Linux, Times, Helvetica and Courier stay with the
// alternates Blink draws them in. Fallback fonts for emoji, CJK and other
// scripts join under a name starting with '.', which IsVisibleMatch() never
// shows. Returns the config's path. Reuses an identical config a previous
// launch wrote, with its cache.
base::expected<base::FilePath, std::string> WriteConfig(
    const persona::Persona& persona,
    const base::FilePath& parent);

// Browser process only, after persona::InitializeBrowserProcess() and before
// anything loads a font. With a persona that lists fonts: writes its config to
// the temp dir, points FONTCONFIG_FILE at it for this process and its
// children, and gives system-ui the family of the persona's OS. Does nothing
// otherwise.
base::expected<void, std::string> InitializeBrowserProcess(
    base::CommandLine& command_line);

}  // namespace stophium::fonts

#endif  // STOPHIUM_FONTS_CONFIG_H_
