#ifndef STOPHIUM_SRC_FOLDER_H_
#define STOPHIUM_SRC_FOLDER_H_

#include <filesystem>
#include <string>
#include <vector>

/// What a client's --user-data-dir holds.

/// Whether a client made this folder for one run and deletes it afterwards.
bool Throwaway(const std::filesystem::path& folder);

/// Whether folder holds an unencrypted profile that a browser used. Settings alone do not count:
/// ChromeDriver and others write those before the first start.
bool HasPlainProfile(const std::filesystem::path& folder);

/// Whether a running browser uses folder directly.
bool InUse(const std::filesystem::path& folder);

/// Whether path, directly in a --user-data-dir, belongs to the browser rather than to the user.
bool BrowserOwns(const std::filesystem::path& path);

/// Adds the settings that a client wrote into folder to the profile opened in memory. Returns
/// the files to remove once the profile is saved, so that they apply once.
std::vector<std::filesystem::path> TakeSettings(const std::filesystem::path& folder,
                                                const std::filesystem::path& memory);

#endif
