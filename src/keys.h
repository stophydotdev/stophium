#ifndef STOPHIUM_SRC_KEYS_H_
#define STOPHIUM_SRC_KEYS_H_

#include <filesystem>
#include <optional>
#include <string>

#include "profile.h"

/// The user's keys, one per profile. They live in the system keyring when the secret-tool program
/// reaches one that answers, and otherwise in private files under ~/.config/stophium/keys.

/// Makes and stores the key of a new profile in folder. Throws when the key would lie inside
/// folder, or would be lost before it.
Secret MakeKey(const ProfileId& id, const std::filesystem::path& folder);

/// Finds a stored key. Empty when neither place has it.
std::optional<Secret> FindKey(const ProfileId& id);

/// Says how to read a stored key: the path of its file, or a command. Empty when there is none.
std::string DescribeKey(const ProfileId& id);

/// Where the key's file is, or would be.
std::filesystem::path KeyFile(const ProfileId& id);

/// Removes the key of a profile that was never saved.
void ForgetKey(const ProfileId& id);

#endif
