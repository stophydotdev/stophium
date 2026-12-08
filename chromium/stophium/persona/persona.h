#ifndef STOPHIUM_PERSONA_PERSONA_H_
#define STOPHIUM_PERSONA_PERSONA_H_

#include <stdint.h>

#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/types/expected.h"

namespace base {
class CommandLine;
}

namespace stophium::persona {

// --stophium-persona=<path to a record>, read by the browser process only.
inline constexpr char kSwitch[] = "stophium-persona";

// The validated record as minified, base64 JSON. The browser adds it to its
// own command line and copies it to each renderer's, so every process reads it
// the same way.
inline constexpr char kRecordSwitch[] = "stophium-persona-record";

// A device identity from a record (crates/browser/chromium/personas/
// schema.json). A field the record leaves out stays nullopt, and the surface
// that shows it stays stock.
struct Persona {
  Persona();
  Persona(const Persona&);
  Persona& operator=(const Persona&);
  Persona(Persona&&);
  Persona& operator=(Persona&&);
  ~Persona();

  std::string id;
  std::string captured_from;

  std::optional<uint32_t> hardware_concurrency;
  std::optional<float> device_memory;
  std::optional<int> max_touch_points;

  std::optional<int> screen_width;
  std::optional<int> screen_height;
  std::optional<int> screen_avail_width;
  std::optional<int> screen_avail_height;
  std::optional<int> screen_avail_left;
  std::optional<int> screen_avail_top;
  // screen.colorDepth and screen.pixelDepth, which Chrome derives from one
  // value.
  std::optional<int> screen_color_depth;
  std::optional<float> screen_device_pixel_ratio;

  std::optional<std::string> webgl_unmasked_vendor;
  std::optional<std::string> webgl_unmasked_renderer;
  std::optional<uint32_t> webgl_vendor_id;
  std::optional<uint32_t> webgl_device_id;
  std::optional<std::string> webgl_driver_version;

  std::optional<std::string> webgpu_vendor;
  std::optional<std::string> webgpu_architecture;
  std::optional<std::string> webgpu_device;
  std::optional<std::string> webgpu_description;

  // navigator.storage.estimate() quota minus usage: Chrome reports usage plus
  // this.
  std::optional<int64_t> storage_quota_bytes;

  std::optional<std::string> platform_os;            // "windows" | "macos" | "linux"
  std::optional<std::string> platform_version;       // userAgentData platformVersion
  std::optional<std::string> platform_architecture;  // "x86" | "arm"
  std::optional<std::string> platform_bitness;       // "64" | "32"

  std::optional<std::vector<std::string>> fonts;  // families pages may see

  struct Voice {
    Voice();
    Voice(const Voice&);
    Voice& operator=(const Voice&);
    Voice(Voice&&);
    Voice& operator=(Voice&&);
    ~Voice();

    std::string name, lang, voice_uri;
    bool local_service = true;
    bool is_default = false;
  };
  std::optional<std::vector<Voice>> voices;

  std::optional<std::vector<std::string>> webgl_extensions;
  std::optional<std::vector<std::string>> webgl2_extensions;
  // GL enum to the numbers getParameter returns for it.
  std::optional<std::vector<std::pair<uint32_t, std::vector<double>>>>
      webgl_parameters;
  std::optional<std::vector<std::pair<uint32_t, std::vector<double>>>>
      webgl2_parameters;

  std::optional<std::vector<std::string>> webgpu_features;
  std::optional<std::vector<std::pair<std::string, uint64_t>>> webgpu_limits;
};

// Parses and validates a record. The error lists every field that fails.
base::expected<Persona, std::string> Parse(std::string_view json);

// Browser process only, before anything calls Current(): reads and validates
// the record named by --stophium-persona and adds kRecordSwitch to
// `command_line`. Does nothing without --stophium-persona.
base::expected<void, std::string> InitializeBrowserProcess(
    base::CommandLine& command_line);

// The persona in `command_line`'s kRecordSwitch, or an empty Persona without
// one. CHECKs that the record is valid, since the browser validated it.
Persona FromCommandLine(const base::CommandLine& command_line);

// The persona this process presents: an empty Persona when Chrome runs without
// --stophium-persona. A renderer process serves a single browser context, so in
// renderers this is that context's persona; a per-context record only changes
// which record the browser copies to each renderer.
const Persona& Current();

}  // namespace stophium::persona

#endif  // STOPHIUM_PERSONA_PERSONA_H_
