#include "stophium/persona/persona.h"

#include <optional>
#include <string>
#include <utility>
#include <ostream>

#include "base/base64.h"
#include "base/check.h"
#include "base/command_line.h"
#include "base/containers/span.h"
#include "base/files/file_path.h"
#include "base/files/file_util.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/no_destructor.h"
#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"

namespace stophium::persona {
namespace {

constexpr size_t kMaxRecordBytes = 256 * 1024;

// The minified record as base64 rides on every renderer's command line, which
// the browser sends to the zygote in one message of at most 64 KiB
// (content/common/zygote/zygote_commands_linux.h). The rest of a renderer's
// command line fits in what this leaves.
constexpr size_t kMaxRecordSwitchBytes = 48 * 1024;

}  // namespace

Persona::Persona() = default;
Persona::Persona(const Persona&) = default;
Persona& Persona::operator=(const Persona&) = default;
Persona::Persona(Persona&&) = default;
Persona& Persona::operator=(Persona&&) = default;
Persona::~Persona() = default;

Persona::Voice::Voice() = default;
Persona::Voice::Voice(const Voice&) = default;
Persona::Voice& Persona::Voice::operator=(const Voice&) = default;
Persona::Voice::Voice(Voice&&) = default;
Persona::Voice& Persona::Voice::operator=(Voice&&) = default;
Persona::Voice::~Voice() = default;

base::expected<void, std::string> InitializeBrowserProcess(
    base::CommandLine& command_line) {
  if (command_line.HasSwitch(kRecordSwitch)) {
    return base::unexpected(base::StrCat({"--", kRecordSwitch,
                                          " is internal; pass --", kSwitch,
                                          "=<record path> instead"}));
  }
  if (!command_line.HasSwitch(kSwitch)) {
    return base::ok();
  }
  const base::FilePath path = command_line.GetSwitchValuePath(kSwitch);
  std::string json;
  if (!base::ReadFileToStringWithMaxSize(path, &json, kMaxRecordBytes)) {
    return base::unexpected(base::StrCat(
        {"--", kSwitch, ": cannot read '", path.AsUTF8Unsafe(),
         "' as a record of at most ", base::NumberToString(kMaxRecordBytes),
         " bytes"}));
  }
  if (base::expected<Persona, std::string> persona = Parse(json);
      !persona.has_value()) {
    return base::unexpected(base::StrCat(
        {"--", kSwitch, ": '", path.AsUTF8Unsafe(), "': ", persona.error()}));
  }
  std::optional<std::string> minified = base::WriteJsonWithOptions(
      *base::JSONReader::Read(json, base::JSON_PARSE_RFC),
      base::OPTIONS_OMIT_DOUBLE_TYPE_PRESERVATION);
  // Base64EncodeEarlyStartup: this runs before base::FeatureList exists.
  std::string record =
      base::Base64EncodeEarlyStartup(base::as_byte_span(*minified));
  if (record.size() > kMaxRecordSwitchBytes) {
    return base::unexpected(base::StrCat(
        {"--", kSwitch, ": '", path.AsUTF8Unsafe(), "': ",
         base::NumberToString(record.size()),
         " bytes once minified and base64-encoded; renderers take at most ",
         base::NumberToString(kMaxRecordSwitchBytes)}));
  }
  command_line.AppendSwitchASCII(kRecordSwitch, record);
  return base::ok();
}

Persona FromCommandLine(const base::CommandLine& command_line) {
  if (!command_line.HasSwitch(kRecordSwitch)) {
    return Persona();
  }
  std::string json;
  CHECK(base::Base64Decode(command_line.GetSwitchValueASCII(kRecordSwitch),
                           &json))
      << "--" << kRecordSwitch << " is not base64";
  base::expected<Persona, std::string> persona = Parse(json);
  CHECK(persona.has_value()) << "--" << kRecordSwitch << ": "
                             << persona.error();
  return std::move(persona).value();
}

const Persona& Current() {
  const base::CommandLine& command_line =
      *base::CommandLine::ForCurrentProcess();
  // Checked on every call rather than cached: renderers fork from the zygote,
  // which has no record, and a Persona cached there would survive the fork and
  // hide the renderer's own record.
  if (!command_line.HasSwitch(kRecordSwitch)) {
    static const base::NoDestructor<Persona> kNoPersona;
    return *kNoPersona;
  }
  static const base::NoDestructor<Persona> persona(
      FromCommandLine(command_line));
  return *persona;
}

}  // namespace stophium::persona
