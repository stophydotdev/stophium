#ifndef STOPHIUM_PERSONA_FIELDS_H_
#define STOPHIUM_PERSONA_FIELDS_H_

#include <stdint.h>

#include <cmath>
#include <initializer_list>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

#include "base/strings/strcat.h"
#include "base/strings/string_number_conversions.h"
#include "base/strings/string_util.h"
#include "base/values.h"

namespace stophium::persona {

using Errors = std::vector<std::string>;

std::string FieldPath(std::string_view object, std::string_view key);

const base::Value* FindField(const base::DictValue* object,
                             std::string_view key);

void RejectUnknownKeys(const base::DictValue& object,
                       std::string_view path,
                       std::initializer_list<std::string_view> keys,
                       Errors& errors);

void RequireFields(const base::DictValue& object,
                   std::string_view path,
                   std::initializer_list<std::string_view> keys,
                   Errors& errors);

const base::DictValue* ReadObject(const base::DictValue& root,
                                  std::string_view key,
                                  std::initializer_list<std::string_view> keys,
                                  Errors& errors);

// JSON Schema's "integer": any number without a fraction, so 8 and 8.0 both
// pass, and integers past INT_MAX, which base::JSONReader reads as doubles.
template <typename T>
std::optional<T> ReadInteger(const base::DictValue* object,
                             std::string_view path,
                             std::string_view key,
                             T min,
                             T max,
                             Errors& errors) {
  const base::Value* value = FindField(object, key);
  if (!value) {
    return std::nullopt;
  }
  std::optional<double> number = value->GetIfDouble();
  if (number && std::trunc(*number) == *number &&
      *number >= static_cast<double>(min) &&
      *number <= static_cast<double>(max)) {
    return static_cast<T>(*number);
  }
  errors.push_back(base::StrCat({FieldPath(path, key),
                                 ": must be an integer from ",
                                 base::NumberToString(min), " to ",
                                 base::NumberToString(max)}));
  return std::nullopt;
}

std::optional<double> ReadNumber(const base::DictValue* object,
                                 std::string_view path,
                                 std::string_view key,
                                 double min,
                                 double max,
                                 Errors& errors);

std::optional<std::string> ReadString(const base::DictValue* object,
                                      std::string_view path,
                                      std::string_view key,
                                      bool allow_empty,
                                      Errors& errors);

std::optional<std::string> ReadStringOneOf(
    const base::DictValue* object,
    std::string_view path,
    std::string_view key,
    std::initializer_list<std::string_view> allowed,
    Errors& errors);

std::optional<bool> ReadBool(const base::DictValue* object,
                             std::string_view path,
                             std::string_view key,
                             Errors& errors);

template <typename T>
std::optional<T> ReadOneOf(const base::DictValue* object,
                           std::string_view path,
                           std::string_view key,
                           std::initializer_list<T> allowed,
                           Errors& errors) {
  const base::Value* value = FindField(object, key);
  if (!value) {
    return std::nullopt;
  }
  std::optional<double> number = value->GetIfDouble();
  for (T candidate : allowed) {
    if (number == static_cast<double>(candidate)) {
      return candidate;
    }
  }
  std::vector<std::string> names;
  for (T candidate : allowed) {
    names.push_back(base::NumberToString(candidate));
  }
  errors.push_back(base::StrCat({FieldPath(path, key), ": must be one of ",
                                 base::JoinString(names, ", ")}));
  return std::nullopt;
}

}  // namespace stophium::persona

#endif  // STOPHIUM_PERSONA_FIELDS_H_
