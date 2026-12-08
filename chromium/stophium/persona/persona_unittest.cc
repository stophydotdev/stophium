#include "stophium/persona/persona.h"

#include <stdint.h>

#include <optional>
#include <string>
#include <string_view>

#include "base/base64.h"
#include "base/command_line.h"
#include "base/files/file_path.h"
#include "base/files/file_util.h"
#include "base/files/scoped_temp_dir.h"
#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"
#include "base/test/gmock_expected_support.h"
#include "testing/gmock/include/gmock/gmock.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace stophium::persona {
namespace {

using ::base::test::ErrorIs;
using ::testing::AllOf;
using ::testing::ElementsAre;
using ::testing::HasSubstr;
using ::testing::Not;
using ::testing::Optional;
using ::testing::Pair;

constexpr char kFullRecord[] = R"json({
  "id": "linux-nvidia-1080p",
  "capturedFrom": "Desktop, Chrome 158 on Ubuntu 24.04",
  "navigator": {"hardwareConcurrency": 16, "deviceMemory": 8,
                "maxTouchPoints": 0},
  "screen": {"width": 1920, "height": 1080, "availWidth": 1920,
             "availHeight": 1032, "availLeft": 0, "availTop": 0,
             "colorDepth": 24, "pixelDepth": 24, "devicePixelRatio": 1.25},
  "webgl": {"unmaskedVendor": "Google Inc. (NVIDIA Corporation)",
            "unmaskedRenderer": "ANGLE (NVIDIA Corporation, GeForce RTX 3060/PCIe/SSE2, OpenGL 4.5.0)",
            "vendorId": 4318, "deviceId": 9476, "driverVersion": "OpenGL 4.5.0",
            "extensions": ["ANGLE_instanced_arrays", "EXT_blend_minmax"],
            "parameters": {"33902": [1, 1], "3410": [4]}},
  "webgl2": {"extensions": ["EXT_color_buffer_float"],
             "parameters": {"36183": [4]}},
  "webgpu": {"vendor": "nvidia", "architecture": "ampere", "device": "",
             "description": "",
             "features": ["depth-clip-control", "float32-filterable"],
             "limits": {"maxBufferSize": 4294967296,
                        "maxTextureDimension2D": 16384}},
  "storage": {"quotaBytes": 10737418240},
  "platform": {"os": "linux", "platformVersion": "", "architecture": "x86",
               "bitness": "64"},
  "fonts": ["DejaVu Sans", "Liberation Mono"],
  "voices": [
    {"name": "Google US English", "lang": "en-US",
     "voiceURI": "Google US English", "localService": false, "default": true},
    {"name": "eSpeak Français", "lang": "fr-FR", "voiceURI": "eSpeak Français",
     "localService": true, "default": false}
  ]
})json";

TEST(PersonaParseTest, ReadsEveryField) {
  ASSERT_OK_AND_ASSIGN(Persona record, Parse(kFullRecord));

  EXPECT_EQ(record.id, "linux-nvidia-1080p");
  EXPECT_EQ(record.captured_from, "Desktop, Chrome 158 on Ubuntu 24.04");
  EXPECT_EQ(record.hardware_concurrency, 16u);
  EXPECT_EQ(record.device_memory, 8.0f);
  EXPECT_EQ(record.max_touch_points, 0);
  EXPECT_EQ(record.screen_width, 1920);
  EXPECT_EQ(record.screen_height, 1080);
  EXPECT_EQ(record.screen_avail_width, 1920);
  EXPECT_EQ(record.screen_avail_height, 1032);
  EXPECT_EQ(record.screen_avail_left, 0);
  EXPECT_EQ(record.screen_avail_top, 0);
  EXPECT_EQ(record.screen_color_depth, 24);
  EXPECT_EQ(record.screen_device_pixel_ratio, 1.25f);
  EXPECT_EQ(record.webgl_unmasked_vendor, "Google Inc. (NVIDIA Corporation)");
  EXPECT_EQ(
      record.webgl_unmasked_renderer,
      "ANGLE (NVIDIA Corporation, GeForce RTX 3060/PCIe/SSE2, OpenGL 4.5.0)");
  EXPECT_EQ(record.webgl_vendor_id, 4318u);
  EXPECT_EQ(record.webgl_device_id, 9476u);
  EXPECT_EQ(record.webgl_driver_version, "OpenGL 4.5.0");
  EXPECT_EQ(record.webgpu_vendor, "nvidia");
  EXPECT_EQ(record.webgpu_architecture, "ampere");
  EXPECT_EQ(record.webgpu_device, "");
  EXPECT_EQ(record.webgpu_description, "");
  // Past INT_MAX, where base::JSONReader yields a double.
  EXPECT_EQ(record.storage_quota_bytes, int64_t{10737418240});

  EXPECT_EQ(record.platform_os, "linux");
  EXPECT_EQ(record.platform_version, "");
  EXPECT_EQ(record.platform_architecture, "x86");
  EXPECT_EQ(record.platform_bitness, "64");
  EXPECT_THAT(record.fonts,
              Optional(ElementsAre("DejaVu Sans", "Liberation Mono")));
  ASSERT_TRUE(record.voices);
  ASSERT_EQ(record.voices->size(), 2u);
  const Persona::Voice& google = (*record.voices)[0];
  EXPECT_EQ(google.name, "Google US English");
  EXPECT_EQ(google.lang, "en-US");
  EXPECT_EQ(google.voice_uri, "Google US English");
  EXPECT_FALSE(google.local_service);
  EXPECT_TRUE(google.is_default);
  const Persona::Voice& espeak = (*record.voices)[1];
  EXPECT_EQ(espeak.name, "eSpeak Français");
  EXPECT_EQ(espeak.lang, "fr-FR");
  EXPECT_TRUE(espeak.local_service);
  EXPECT_FALSE(espeak.is_default);
  EXPECT_THAT(record.webgl_extensions,
              Optional(ElementsAre("ANGLE_instanced_arrays", "EXT_blend_minmax")));
  EXPECT_THAT(record.webgl_parameters,
              Optional(ElementsAre(Pair(3410u, ElementsAre(4.0)),
                                   Pair(33902u, ElementsAre(1.0, 1.0)))));
  EXPECT_THAT(record.webgl2_extensions,
              Optional(ElementsAre("EXT_color_buffer_float")));
  EXPECT_THAT(record.webgl2_parameters,
              Optional(ElementsAre(Pair(36183u, ElementsAre(4.0)))));
  EXPECT_THAT(record.webgpu_features,
              Optional(ElementsAre("depth-clip-control", "float32-filterable")));
  EXPECT_THAT(record.webgpu_limits,
              Optional(ElementsAre(Pair("maxBufferSize", uint64_t{4294967296}),
                                   Pair("maxTextureDimension2D", 16384u))));
}

TEST(PersonaParseTest, ReadsEachOs) {
  ASSERT_OK_AND_ASSIGN(
      Persona windows,
      Parse(R"json({"id": "x", "platform": {"os": "windows",
          "platformVersion": "15.0.0", "architecture": "x86",
          "bitness": "64"}})json"));
  EXPECT_EQ(windows.platform_os, "windows");
  EXPECT_EQ(windows.platform_version, "15.0.0");

  ASSERT_OK_AND_ASSIGN(
      Persona mac,
      Parse(R"json({"id": "x", "platform": {"os": "macos",
          "platformVersion": "26.1.0", "architecture": "arm",
          "bitness": "64"}})json"));
  EXPECT_EQ(mac.platform_os, "macos");
  EXPECT_EQ(mac.platform_architecture, "arm");
}

TEST(PersonaParseTest, ReadsEmptyLists) {
  ASSERT_OK_AND_ASSIGN(
      Persona record,
      Parse(R"json({"id": "x", "fonts": [], "voices": [],
                    "webgl": {"extensions": [], "parameters": {}}})json"));

  EXPECT_THAT(record.fonts, Optional(ElementsAre()));
  EXPECT_THAT(record.voices, Optional(ElementsAre()));
  EXPECT_THAT(record.webgl_extensions, Optional(ElementsAre()));
  EXPECT_THAT(record.webgl_parameters, Optional(ElementsAre()));
}

TEST(PersonaParseTest, LeavesAbsentFieldsStock) {
  ASSERT_OK_AND_ASSIGN(Persona record,
                       Parse(R"json({"id": "x", "screen": {"width": 1440}})json"));

  EXPECT_EQ(record.screen_width, 1440);
  EXPECT_EQ(record.screen_height, std::nullopt);
  EXPECT_EQ(record.hardware_concurrency, std::nullopt);
  EXPECT_EQ(record.device_memory, std::nullopt);
  EXPECT_EQ(record.screen_device_pixel_ratio, std::nullopt);
  EXPECT_EQ(record.webgl_unmasked_renderer, std::nullopt);
  EXPECT_EQ(record.storage_quota_bytes, std::nullopt);
  EXPECT_EQ(record.platform_os, std::nullopt);
  EXPECT_EQ(record.fonts, std::nullopt);
  EXPECT_FALSE(record.voices);
  EXPECT_EQ(record.webgl_extensions, std::nullopt);
  EXPECT_EQ(record.webgl_parameters, std::nullopt);
  EXPECT_EQ(record.webgl2_extensions, std::nullopt);
  EXPECT_EQ(record.webgl2_parameters, std::nullopt);
  EXPECT_EQ(record.webgpu_features, std::nullopt);
  EXPECT_EQ(record.webgpu_limits, std::nullopt);
}

TEST(PersonaParseTest, PixelDepthAloneSetsColorDepth) {
  ASSERT_OK_AND_ASSIGN(Persona record,
                       Parse(R"json({"id": "x", "screen": {"pixelDepth": 30}})json"));

  EXPECT_EQ(record.screen_color_depth, 30);
}

TEST(PersonaParseTest, RejectsBadRecords) {
  struct Case {
    const char* json;
    const char* error;
  };
  const Case kCases[] = {
      {"[]", "must be a JSON object"},
      {"{", "not JSON"},
      {R"json({})json", "id: required"},
      {R"json({"id": ""})json", "id: must be a non-empty string"},
      {R"json({"id": "x", "platfrom": {}})json", "platfrom: not a record field"},
      {R"json({"id": "x", "screen": {"widht": 1}})json",
       "screen.widht: not a record field"},
      {R"json({"id": "x", "screen": 1920})json", "screen: must be an object"},
      {R"json({"id": "x", "navigator": {"hardwareConcurrency": 0}})json",
       "navigator.hardwareConcurrency: must be an integer from 1 to 1024"},
      {R"json({"id": "x", "navigator": {"hardwareConcurrency": "8"}})json",
       "navigator.hardwareConcurrency: must be an integer"},
      {R"json({"id": "x", "navigator": {"hardwareConcurrency": 7.5}})json",
       "navigator.hardwareConcurrency: must be an integer"},
      {R"json({"id": "x", "navigator": {"deviceMemory": 0.5}})json",
       "navigator.deviceMemory: must be one of 2, 4, 8, 16, 32"},
      {R"json({"id": "x", "navigator": {"maxTouchPoints": -1}})json",
       "navigator.maxTouchPoints: must be an integer from 0 to 256"},
      {R"json({"id": "x", "screen": {"colorDepth": 32}})json",
       "screen.colorDepth: must be one of 24, 30"},
      {R"json({"id": "x", "screen": {"colorDepth": 24, "pixelDepth": 30}})json",
       "screen.pixelDepth: must equal screen.colorDepth"},
      {R"json({"id": "x", "screen": {"devicePixelRatio": 0}})json",
       "screen.devicePixelRatio: must be a number from 0.5 to 8"},
      {R"json({"id": "x", "screen": {"width": 1920, "availWidth": 1921}})json",
       "screen.availLeft + screen.availWidth: must not exceed screen.width"},
      {R"json({"id": "x", "screen": {"height": 1080, "availHeight": 1040,
                                 "availTop": 41}})json",
       "screen.availTop + screen.availHeight: must not exceed screen.height"},
      {R"json({"id": "x", "webgl": {"unmaskedRenderer": ""}})json",
       "webgl.unmaskedRenderer: must be a non-empty string"},
      {R"json({"id": "x", "webgpu": {"vendor": null}})json",
       "webgpu.vendor: must be a string"},
      {R"json({"id": "x", "storage": {"quotaBytes": 0}})json",
       "storage.quotaBytes: must be an integer from 1 to 9007199254740991"},
      {R"json({"id": "x", "platform": "Win32"})json",
       "platform: must be an object"},
      {R"json({"id": "x", "platform": {"os": "windows"}})json",
       "platform.platformVersion: required"},
      {R"json({"id": "x", "platform": {"os": "android", "platformVersion": "",
          "architecture": "x86", "bitness": "64"}})json",
       R"(platform.os: must be one of "windows", "macos", "linux")"},
      {R"json({"id": "x", "platform": {"os": "linux",
          "platformVersion": "6.8.0", "architecture": "x86",
          "bitness": "64"}})json",
       "platform.platformVersion: must be empty for linux"},
      {R"json({"id": "x", "platform": {"os": "windows",
          "platformVersion": "10.0", "architecture": "x86",
          "bitness": "64"}})json",
       "platform.platformVersion: must be major.minor.patch for windows"},
      {R"json({"id": "x", "platform": {"os": "macos",
          "platformVersion": "15.a.0", "architecture": "x86",
          "bitness": "64"}})json",
       "platform.platformVersion: must be major.minor.patch for macos"},
      {R"json({"id": "x", "platform": {"os": "macos",
          "platformVersion": "15.1.0", "architecture": "arm64",
          "bitness": "64"}})json",
       R"(platform.architecture: must be one of "x86", "arm")"},
      {R"json({"id": "x", "platform": {"os": "macos",
          "platformVersion": "15.1.0", "architecture": "arm",
          "bitness": 64}})json",
       R"(platform.bitness: must be one of "64", "32")"},
      {R"json({"id": "x", "fonts": "Arial"})json",
       "fonts: must be an array of strings"},
      {R"json({"id": "x", "fonts": ["Arial", ""]})json",
       "fonts: must hold only non-empty strings"},
      {R"json({"id": "x", "fonts": ["Arial", "Arial"]})json",
       R"(fonts: lists "Arial" twice)"},
      {R"json({"id": "x", "voices": {}})json", "voices: must be an array"},
      {R"json({"id": "x", "voices": [1]})json", "voices[0]: must be an object"},
      {R"json({"id": "x", "voices": [{"name": "A"}]})json",
       "voices[0].lang: required"},
      {R"json({"id": "x", "voices": [{"name": "A", "lang": "en",
          "voiceURI": "A", "localService": true, "default": true,
          "gender": "f"}]})json",
       "voices[0].gender: not a record field"},
      {R"json({"id": "x", "voices": [{"name": "", "lang": "en",
          "voiceURI": "", "localService": true, "default": true}]})json",
       "voices[0].name: must be a non-empty string"},
      {R"json({"id": "x", "voices": [{"name": "A", "lang": "en",
          "voiceURI": "urn:a", "localService": true, "default": true}]})json",
       "voices[0].voiceURI: must equal name"},
      {R"json({"id": "x", "voices": [{"name": "A", "lang": "en",
          "voiceURI": "A", "localService": "yes", "default": true}]})json",
       "voices[0].localService: must be true or false"},
      {R"json({"id": "x", "voices": [{"name": "A", "lang": "en",
          "voiceURI": "A", "localService": true, "default": false}]})json",
       "voices[0].default: must be true for the first voice only"},
      {R"json({"id": "x", "voices": [
          {"name": "A", "lang": "en", "voiceURI": "A", "localService": true,
           "default": true},
          {"name": "B", "lang": "en", "voiceURI": "B", "localService": true,
           "default": true}]})json",
       "voices[1].default: must be true for the first voice only"},
      {R"json({"id": "x", "webgl": {"extensions": [1]}})json",
       "webgl.extensions: must hold only non-empty strings"},
      {R"json({"id": "x", "webgl": {"parameters": [3379]}})json",
       "webgl.parameters: must be an object"},
      {R"json({"id": "x", "webgl": {"parameters": {"0x0D33": [1]}}})json",
       "webgl.parameters.0x0D33: key must be a GL enum in decimal"},
      {R"json({"id": "x", "webgl": {"parameters": {"03379": [1]}}})json",
       "webgl.parameters.03379: key must be a GL enum in decimal"},
      {R"json({"id": "x", "webgl": {"parameters": {"4294967296": [1]}}})json",
       "webgl.parameters.4294967296: key must be a GL enum in decimal"},
      {R"json({"id": "x", "webgl": {"parameters": {"3379": 16384}}})json",
       "webgl.parameters.3379: must be a non-empty array of numbers"},
      {R"json({"id": "x", "webgl": {"parameters": {"3379": []}}})json",
       "webgl.parameters.3379: must be a non-empty array of numbers"},
      {R"json({"id": "x", "webgl2": {"parameters": {"3379": [1, true]}}})json",
       "webgl2.parameters.3379: must be a non-empty array of numbers"},
      {R"json({"id": "x", "webgl2": {"unmaskedVendor": "x"}})json",
       "webgl2.unmaskedVendor: not a record field"},
      {R"json({"id": "x", "webgpu": {"features": ["a", "a"]}})json",
       R"(webgpu.features: lists "a" twice)"},
      {R"json({"id": "x", "webgpu": {"limits": 1}})json",
       "webgpu.limits: must be an object"},
      {R"json({"id": "x", "webgpu": {"limits": {"maxBufferSize": -1}}})json",
       "webgpu.limits.maxBufferSize: must be an integer from 0 to "
       "9007199254740991"},
  };
  for (const Case& test_case : kCases) {
    SCOPED_TRACE(test_case.json);
    EXPECT_THAT(Parse(test_case.json), ErrorIs(HasSubstr(test_case.error)));
  }
}

TEST(PersonaParseTest, ReportsEveryBadField) {
  EXPECT_THAT(
      Parse(R"json({"navigator": {"hardwareConcurrency": 0}, "bogus": 1})json"),
      ErrorIs(AllOf(HasSubstr("id: required"),
                    HasSubstr("navigator.hardwareConcurrency"),
                    HasSubstr("bogus: not a record field"))));
}

class PersonaBrowserProcessTest : public testing::Test {
 protected:
  void SetUp() override { ASSERT_TRUE(temp_dir_.CreateUniqueTempDir()); }

  base::FilePath WriteRecord(std::string_view json) {
    base::FilePath path = temp_dir_.GetPath().AppendASCII("persona.json");
    EXPECT_TRUE(base::WriteFile(path, json));
    return path;
  }

  base::ScopedTempDir temp_dir_;
  base::CommandLine command_line_{base::CommandLine::NO_PROGRAM};
};

TEST_F(PersonaBrowserProcessTest, WithoutSwitchChangesNothing) {
  EXPECT_OK(InitializeBrowserProcess(command_line_));

  EXPECT_FALSE(command_line_.HasSwitch(kRecordSwitch));
  EXPECT_EQ(FromCommandLine(command_line_).id, "");
}

TEST_F(PersonaBrowserProcessTest, HandsTheRecordToChildren) {
  command_line_.AppendSwitchPath(kSwitch, WriteRecord(kFullRecord));

  ASSERT_OK(InitializeBrowserProcess(command_line_));

  base::CommandLine renderer(base::CommandLine::NO_PROGRAM);
  const char* const kCopied[] = {kRecordSwitch};
  renderer.CopySwitchesFrom(command_line_, kCopied);
  Persona record = FromCommandLine(renderer);
  EXPECT_EQ(record.id, "linux-nvidia-1080p");
  EXPECT_EQ(record.storage_quota_bytes, int64_t{10737418240});
  EXPECT_EQ(record.platform_os, "linux");
  ASSERT_TRUE(record.voices);
  EXPECT_EQ((*record.voices)[1].name, "eSpeak Français");
  EXPECT_THAT(record.webgpu_limits,
              Optional(ElementsAre(Pair("maxBufferSize", uint64_t{4294967296}),
                                   Pair("maxTextureDimension2D", 16384u))));

  std::string json;
  ASSERT_TRUE(base::Base64Decode(
      command_line_.GetSwitchValueASCII(kRecordSwitch), &json));
  EXPECT_THAT(json, Not(HasSubstr("\n")));
  EXPECT_THAT(json, HasSubstr(R"("quotaBytes":10737418240)"));
}

TEST_F(PersonaBrowserProcessTest, RejectsInvalidRecord) {
  command_line_.AppendSwitchPath(
      kSwitch, WriteRecord(R"json({"id": "x", "navigator": {"deviceMemory": 3}})json"));

  EXPECT_THAT(InitializeBrowserProcess(command_line_),
              ErrorIs(AllOf(HasSubstr("persona.json"),
                            HasSubstr("navigator.deviceMemory"))));
  EXPECT_FALSE(command_line_.HasSwitch(kRecordSwitch));
}

TEST_F(PersonaBrowserProcessTest, RejectsMissingFile) {
  command_line_.AppendSwitchPath(
      kSwitch, temp_dir_.GetPath().AppendASCII("missing.json"));

  EXPECT_THAT(InitializeBrowserProcess(command_line_),
              ErrorIs(HasSubstr("cannot read")));
}

TEST_F(PersonaBrowserProcessTest, RejectsOversizedFile) {
  command_line_.AppendSwitchPath(
      kSwitch, WriteRecord(std::string(257 * 1024, ' ') + R"json({"id": "x"})json"));

  EXPECT_THAT(InitializeBrowserProcess(command_line_),
              ErrorIs(HasSubstr("at most 262144 bytes")));
}

TEST_F(PersonaBrowserProcessTest, RejectsRecordTooLargeForRenderers) {
  std::string fonts;
  for (int i = 0; i < 3000; ++i) {
    base::StrAppend(&fonts, {i ? "," : "", "\"Font Family ",
                             base::NumberToString(i), "\""});
  }
  command_line_.AppendSwitchPath(
      kSwitch,
      WriteRecord(base::StrCat({R"json({"id": "x", "fonts": [)json", fonts,
                                "]}"})));

  EXPECT_THAT(InitializeBrowserProcess(command_line_),
              ErrorIs(HasSubstr("renderers take at most 49152")));
  EXPECT_FALSE(command_line_.HasSwitch(kRecordSwitch));
}

TEST_F(PersonaBrowserProcessTest, RejectsRecordSwitchFromOutside) {
  command_line_.AppendSwitchASCII(kRecordSwitch, "e30=");

  EXPECT_THAT(InitializeBrowserProcess(command_line_),
              ErrorIs(HasSubstr("is internal")));
}

}  // namespace
}  // namespace stophium::persona
