#include "stophium/persona/persona.h"

#include "stophium/persona/fields.h"

#include <stdint.h>

#include <algorithm>
#include <cmath>
#include <initializer_list>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "base/json/json_reader.h"
#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_split.h"
#include "base/strings/string_util.h"
#include "base/values.h"

namespace stophium::persona {
namespace {

constexpr int64_t kMaxSafeInteger = (int64_t{1} << 53) - 1;

constexpr int kMaxScreenSize = 16384;

std::optional<std::vector<std::string>> ReadNames(const base::DictValue* object,
                                                  std::string_view path,
                                                  std::string_view key,
                                                  Errors& errors) {
  const base::Value* value = FindField(object, key);
  if (!value) {
    return std::nullopt;
  }
  const std::string field = FieldPath(path, key);
  const base::ListValue* list = value->GetIfList();
  if (!list) {
    errors.push_back(base::StrCat({field, ": must be an array of strings"}));
    return std::nullopt;
  }
  std::vector<std::string> names;
  for (const base::Value& item : *list) {
    const std::string* name = item.GetIfString();
    if (!name || name->empty()) {
      errors.push_back(
          base::StrCat({field, ": must hold only non-empty strings"}));
      return std::nullopt;
    }
    if (std::ranges::contains(names, *name)) {
      errors.push_back(base::StrCat({field, ": lists \"", *name, "\" twice"}));
      return std::nullopt;
    }
    names.push_back(*name);
  }
  return names;
}

std::optional<std::vector<std::pair<uint32_t, std::vector<double>>>>
ReadGlParameters(const base::DictValue* object,
                 std::string_view path,
                 Errors& errors) {
  const base::Value* value = FindField(object, "parameters");
  if (!value) {
    return std::nullopt;
  }
  const std::string field = FieldPath(path, "parameters");
  const base::DictValue* dict = value->GetIfDict();
  if (!dict) {
    errors.push_back(base::StrCat({field, ": must be an object"}));
    return std::nullopt;
  }
  const size_t errors_before = errors.size();
  std::vector<std::pair<uint32_t, std::vector<double>>> parameters;
  for (const auto& entry : *dict) {
    const std::string& key = entry.first;
    uint32_t gl_enum = 0;
    if (!base::StringToUint(key, &gl_enum) || gl_enum == 0 ||
        base::NumberToString(gl_enum) != key) {
      errors.push_back(base::StrCat(
          {FieldPath(field, key), ": key must be a GL enum in decimal"}));
      continue;
    }
    const base::ListValue* list = entry.second.GetIfList();
    std::vector<double> numbers;
    if (list) {
      for (const base::Value& item : *list) {
        if (std::optional<double> number = item.GetIfDouble()) {
          numbers.push_back(*number);
        }
      }
    }
    if (!list || list->empty() || numbers.size() != list->size()) {
      errors.push_back(base::StrCat(
          {FieldPath(field, key), ": must be a non-empty array of numbers"}));
      continue;
    }
    parameters.emplace_back(gl_enum, std::move(numbers));
  }
  if (errors.size() != errors_before) {
    return std::nullopt;
  }
  std::ranges::sort(parameters, {}, [](const auto& parameter) {
    return parameter.first;
  });
  return parameters;
}

std::optional<std::vector<std::pair<std::string, uint64_t>>> ReadGpuLimits(
    const base::DictValue* webgpu,
    Errors& errors) {
  const base::Value* value = FindField(webgpu, "limits");
  if (!value) {
    return std::nullopt;
  }
  const base::DictValue* dict = value->GetIfDict();
  if (!dict) {
    errors.push_back("webgpu.limits: must be an object");
    return std::nullopt;
  }
  const size_t errors_before = errors.size();
  std::vector<std::pair<std::string, uint64_t>> limits;
  for (const auto& entry : *dict) {
    if (std::optional<uint64_t> limit =
            ReadInteger<uint64_t>(dict, "webgpu.limits", entry.first, 0,
                                  uint64_t{kMaxSafeInteger}, errors)) {
      limits.emplace_back(entry.first, *limit);
    }
  }
  if (errors.size() != errors_before) {
    return std::nullopt;
  }
  return limits;
}

std::optional<std::vector<Persona::Voice>> ReadVoices(
    const base::DictValue& root,
    Errors& errors) {
  const base::Value* value = root.Find("voices");
  if (!value) {
    return std::nullopt;
  }
  const base::ListValue* list = value->GetIfList();
  if (!list) {
    errors.push_back("voices: must be an array");
    return std::nullopt;
  }
  std::vector<Persona::Voice> voices;
  for (size_t i = 0; i < list->size(); ++i) {
    const std::string path =
        base::StrCat({"voices[", base::NumberToString(i), "]"});
    const base::DictValue* object = (*list)[i].GetIfDict();
    if (!object) {
      errors.push_back(base::StrCat({path, ": must be an object"}));
      continue;
    }
    RejectUnknownKeys(*object, path,
                      {"name", "lang", "voiceURI", "localService", "default"},
                      errors);
    RequireFields(*object, path,
                  {"name", "lang", "voiceURI", "localService", "default"},
                  errors);
    Persona::Voice& voice = voices.emplace_back();
    voice.name = ReadString(object, path, "name", /*allow_empty=*/false, errors)
                     .value_or("");
    voice.lang = ReadString(object, path, "lang", /*allow_empty=*/true, errors)
                     .value_or("");
    voice.voice_uri =
        ReadString(object, path, "voiceURI", /*allow_empty=*/true, errors)
            .value_or("");
    voice.local_service =
        ReadBool(object, path, "localService", errors).value_or(true);
    voice.is_default = ReadBool(object, path, "default", errors).value_or(false);
    if (object->Find("voiceURI") && voice.voice_uri != voice.name) {
      errors.push_back(base::StrCat(
          {path, ".voiceURI: must equal name, since Chrome reports the name"}));
    }
    if (object->Find("default") && voice.is_default != (i == 0)) {
      errors.push_back(base::StrCat(
          {path, ".default: must be true for the first voice only, as in "
                 "Chrome"}));
    }
  }
  return voices;
}

void CheckPlatformVersion(const std::optional<std::string>& os,
                          const std::optional<std::string>& version,
                          Errors& errors) {
  if (!os || !version) {
    return;
  }
  if (*os == "linux") {
    if (!version->empty()) {
      errors.push_back(
          "platform.platformVersion: must be empty for linux, since Chrome on "
          "Linux reports none");
    }
    return;
  }
  std::vector<std::string_view> parts = base::SplitStringPiece(
      *version, ".", base::KEEP_WHITESPACE, base::SPLIT_WANT_ALL);
  if (parts.size() != 3 ||
      !std::ranges::all_of(parts, [](std::string_view part) {
        return !part.empty() &&
               std::ranges::all_of(part, base::IsAsciiDigit<char>);
      })) {
    errors.push_back(base::StrCat({"platform.platformVersion: must be "
                                   "major.minor.patch for ",
                                   *os, ", like 15.0.0"}));
  }
}

void CheckWorkArea(std::optional<int> size,
                   std::optional<int> avail_size,
                   std::optional<int> avail_offset,
                   std::string_view size_key,
                   std::string_view avail_size_key,
                   std::string_view avail_offset_key,
                   Errors& errors) {
  if (size && avail_size && avail_offset.value_or(0) + *avail_size > *size) {
    errors.push_back(base::StrCat({"screen.", avail_offset_key, " + screen.",
                                   avail_size_key, ": must not exceed screen.",
                                   size_key}));
  }
}

}  // namespace

base::expected<Persona, std::string> Parse(std::string_view json) {
  base::JSONReader::Result value =
      base::JSONReader::ReadAndReturnValueWithError(json, base::JSON_PARSE_RFC);
  if (!value.has_value()) {
    return base::unexpected(
        base::StrCat({"not JSON: ", value.error().ToString()}));
  }
  const base::DictValue* root = value->GetIfDict();
  if (!root) {
    return base::unexpected("must be a JSON object");
  }

  Errors errors;
  RejectUnknownKeys(*root, "",
                    {"id", "capturedFrom", "navigator", "screen", "webgl",
                     "webgpu", "storage", "platform", "fonts", "voices",
                     "webgl2"},
                    errors);

  Persona persona;
  if (std::optional<std::string> id =
          ReadString(root, "", "id", /*allow_empty=*/false, errors)) {
    persona.id = std::move(*id);
  } else if (!root->Find("id")) {
    errors.push_back("id: required");
  }
  persona.captured_from =
      ReadString(root, "", "capturedFrom", /*allow_empty=*/true, errors)
          .value_or("");

  const base::DictValue* navigator = ReadObject(
      *root, "navigator",
      {"hardwareConcurrency", "deviceMemory", "maxTouchPoints"}, errors);
  persona.hardware_concurrency = ReadInteger<uint32_t>(
      navigator, "navigator", "hardwareConcurrency", 1, 1024, errors);
  persona.device_memory = ReadOneOf<float>(navigator, "navigator",
                                           "deviceMemory", {2, 4, 8, 16, 32},
                                           errors);
  persona.max_touch_points = ReadInteger<int>(navigator, "navigator",
                                              "maxTouchPoints", 0, 256, errors);

  const base::DictValue* screen =
      ReadObject(*root, "screen",
                 {"width", "height", "availWidth", "availHeight", "availLeft",
                  "availTop", "colorDepth", "pixelDepth", "devicePixelRatio"},
                 errors);
  persona.screen_width =
      ReadInteger<int>(screen, "screen", "width", 1, kMaxScreenSize, errors);
  persona.screen_height =
      ReadInteger<int>(screen, "screen", "height", 1, kMaxScreenSize, errors);
  persona.screen_avail_width = ReadInteger<int>(screen, "screen", "availWidth",
                                                1, kMaxScreenSize, errors);
  persona.screen_avail_height = ReadInteger<int>(
      screen, "screen", "availHeight", 1, kMaxScreenSize, errors);
  persona.screen_avail_left = ReadInteger<int>(screen, "screen", "availLeft", 0,
                                               kMaxScreenSize - 1, errors);
  persona.screen_avail_top = ReadInteger<int>(screen, "screen", "availTop", 0,
                                              kMaxScreenSize - 1, errors);
  std::optional<int> color_depth =
      ReadOneOf<int>(screen, "screen", "colorDepth", {24, 30}, errors);
  std::optional<int> pixel_depth =
      ReadOneOf<int>(screen, "screen", "pixelDepth", {24, 30}, errors);
  if (color_depth && pixel_depth && *color_depth != *pixel_depth) {
    errors.push_back(
        "screen.pixelDepth: must equal screen.colorDepth, since Chrome "
        "reports one value for both");
  }
  persona.screen_color_depth = color_depth ? color_depth : pixel_depth;
  // display::Display never goes below a scale of 0.5.
  if (std::optional<double> ratio = ReadNumber(
          screen, "screen", "devicePixelRatio", 0.5, 8, errors)) {
    persona.screen_device_pixel_ratio = static_cast<float>(*ratio);
  }
  CheckWorkArea(persona.screen_width, persona.screen_avail_width,
                persona.screen_avail_left, "width", "availWidth", "availLeft",
                errors);
  CheckWorkArea(persona.screen_height, persona.screen_avail_height,
                persona.screen_avail_top, "height", "availHeight", "availTop",
                errors);

  const base::DictValue* webgl = ReadObject(
      *root, "webgl",
      {"unmaskedVendor", "unmaskedRenderer", "vendorId", "deviceId",
       "driverVersion", "extensions", "parameters"},
      errors);
  persona.webgl_unmasked_vendor = ReadString(
      webgl, "webgl", "unmaskedVendor", /*allow_empty=*/false, errors);
  persona.webgl_unmasked_renderer = ReadString(
      webgl, "webgl", "unmaskedRenderer", /*allow_empty=*/false, errors);
  persona.webgl_vendor_id =
      ReadInteger<uint32_t>(webgl, "webgl", "vendorId", 1, 0xffff, errors);
  persona.webgl_device_id =
      ReadInteger<uint32_t>(webgl, "webgl", "deviceId", 1, 0xffff, errors);
  persona.webgl_driver_version = ReadString(
      webgl, "webgl", "driverVersion", /*allow_empty=*/true, errors);
  persona.webgl_extensions = ReadNames(webgl, "webgl", "extensions", errors);
  persona.webgl_parameters = ReadGlParameters(webgl, "webgl", errors);

  const base::DictValue* webgl2 =
      ReadObject(*root, "webgl2", {"extensions", "parameters"}, errors);
  persona.webgl2_extensions = ReadNames(webgl2, "webgl2", "extensions", errors);
  persona.webgl2_parameters = ReadGlParameters(webgl2, "webgl2", errors);

  const base::DictValue* webgpu = ReadObject(
      *root, "webgpu",
      {"vendor", "architecture", "device", "description", "features", "limits"},
      errors);
  persona.webgpu_vendor =
      ReadString(webgpu, "webgpu", "vendor", /*allow_empty=*/true, errors);
  persona.webgpu_architecture = ReadString(webgpu, "webgpu", "architecture",
                                           /*allow_empty=*/true, errors);
  persona.webgpu_device =
      ReadString(webgpu, "webgpu", "device", /*allow_empty=*/true, errors);
  persona.webgpu_description = ReadString(webgpu, "webgpu", "description",
                                          /*allow_empty=*/true, errors);
  persona.webgpu_features = ReadNames(webgpu, "webgpu", "features", errors);
  persona.webgpu_limits = ReadGpuLimits(webgpu, errors);

  const base::DictValue* storage =
      ReadObject(*root, "storage", {"quotaBytes"}, errors);
  persona.storage_quota_bytes = ReadInteger<int64_t>(
      storage, "storage", "quotaBytes", 1, kMaxSafeInteger, errors);

  const base::DictValue* platform =
      ReadObject(*root, "platform",
                 {"os", "platformVersion", "architecture", "bitness"}, errors);
  if (platform) {
    RequireFields(*platform, "platform",
                  {"os", "platformVersion", "architecture", "bitness"},
                  errors);
  }
  persona.platform_os = ReadStringOneOf(platform, "platform", "os",
                                        {"windows", "macos", "linux"}, errors);
  persona.platform_version = ReadString(platform, "platform", "platformVersion",
                                        /*allow_empty=*/true, errors);
  CheckPlatformVersion(persona.platform_os, persona.platform_version, errors);
  persona.platform_architecture = ReadStringOneOf(
      platform, "platform", "architecture", {"x86", "arm"}, errors);
  persona.platform_bitness =
      ReadStringOneOf(platform, "platform", "bitness", {"64", "32"}, errors);

  persona.fonts = ReadNames(root, "", "fonts", errors);
  persona.voices = ReadVoices(*root, errors);

  if (!errors.empty()) {
    return base::unexpected(base::JoinString(errors, "; "));
  }
  return persona;
}

}  // namespace stophium::persona
