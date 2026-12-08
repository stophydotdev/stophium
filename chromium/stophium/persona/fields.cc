#include "stophium/persona/fields.h"

#include <algorithm>
#include <initializer_list>
#include <optional>
#include <string>
#include <string_view>

#include "base/strings/strcat.h"
#include "base/strings/string_util.h"
#include "base/values.h"

namespace stophium::persona {

std::string FieldPath(std::string_view object, std::string_view key) {
  return object.empty() ? std::string(key) : base::StrCat({object, ".", key});
}

const base::Value* FindField(const base::DictValue* object,
                             std::string_view key) {
  return object ? object->Find(key) : nullptr;
}

void RejectUnknownKeys(const base::DictValue& object,
                       std::string_view path,
                       std::initializer_list<std::string_view> keys,
                       Errors& errors) {
  for (const auto& entry : object) {
    std::string_view key = entry.first;
    if (!std::ranges::contains(keys, key)) {
      errors.push_back(
          base::StrCat({FieldPath(path, key), ": not a record field"}));
    }
  }
}

void RequireFields(const base::DictValue& object,
                   std::string_view path,
                   std::initializer_list<std::string_view> keys,
                   Errors& errors) {
  for (std::string_view key : keys) {
    if (!object.Find(key)) {
      errors.push_back(base::StrCat({FieldPath(path, key), ": required"}));
    }
  }
}

const base::DictValue* ReadObject(const base::DictValue& root,
                                  std::string_view key,
                                  std::initializer_list<std::string_view> keys,
                                  Errors& errors) {
  const base::Value* value = root.Find(key);
  if (!value) {
    return nullptr;
  }
  const base::DictValue* object = value->GetIfDict();
  if (!object) {
    errors.push_back(base::StrCat({key, ": must be an object"}));
    return nullptr;
  }
  RejectUnknownKeys(*object, key, keys, errors);
  return object;
}

std::optional<double> ReadNumber(const base::DictValue* object,
                                 std::string_view path,
                                 std::string_view key,
                                 double min,
                                 double max,
                                 Errors& errors) {
  const base::Value* value = FindField(object, key);
  if (!value) {
    return std::nullopt;
  }
  std::optional<double> number = value->GetIfDouble();
  if (number && *number >= min && *number <= max) {
    return number;
  }
  errors.push_back(base::StrCat({FieldPath(path, key),
                                 ": must be a number from ",
                                 base::NumberToString(min), " to ",
                                 base::NumberToString(max)}));
  return std::nullopt;
}

std::optional<std::string> ReadString(const base::DictValue* object,
                                      std::string_view path,
                                      std::string_view key,
                                      bool allow_empty,
                                      Errors& errors) {
  const base::Value* value = FindField(object, key);
  if (!value) {
    return std::nullopt;
  }
  const std::string* string = value->GetIfString();
  if (string && (allow_empty || !string->empty())) {
    return *string;
  }
  errors.push_back(base::StrCat(
      {FieldPath(path, key),
       allow_empty ? ": must be a string" : ": must be a non-empty string"}));
  return std::nullopt;
}

std::optional<std::string> ReadStringOneOf(
    const base::DictValue* object,
    std::string_view path,
    std::string_view key,
    std::initializer_list<std::string_view> allowed,
    Errors& errors) {
  const base::Value* value = FindField(object, key);
  if (!value) {
    return std::nullopt;
  }
  const std::string* string = value->GetIfString();
  if (string && std::ranges::contains(allowed, *string)) {
    return *string;
  }
  errors.push_back(base::StrCat({FieldPath(path, key), ": must be one of \"",
                                 base::JoinString(allowed, "\", \""), "\""}));
  return std::nullopt;
}

std::optional<bool> ReadBool(const base::DictValue* object,
                             std::string_view path,
                             std::string_view key,
                             Errors& errors) {
  const base::Value* value = FindField(object, key);
  if (!value) {
    return std::nullopt;
  }
  if (std::optional<bool> boolean = value->GetIfBool()) {
    return boolean;
  }
  errors.push_back(
      base::StrCat({FieldPath(path, key), ": must be true or false"}));
  return std::nullopt;
}

}  // namespace stophium::persona
