#ifndef STOPHIUM_SRC_PROFILE_H_
#define STOPHIUM_SRC_PROFILE_H_

#include <sodium.h>

#include <filesystem>
#include <memory>
#include <span>

/// A file that shows the open folder is whole. It is never part of a sealed profile.
inline constexpr const char* kOpenMarker = "stophium-open";

struct SodiumFree {
  void operator()(void* memory) const { sodium_free(memory); }
};

/// Memory that is wiped when freed, and kept out of swap and core dumps where the system allows it.
using Secret = std::unique_ptr<unsigned char[], SodiumFree>;

Secret MakeSecret(size_t size);

/// Reads a key of 64 hexadecimal digits up to the end of fd.
Secret ReadKey(int fd);

/// Writes the profile in folder to fd, encrypted. Leaves out caches, links and special files.
/// Nothing may change the folder meanwhile.
void Seal(const std::filesystem::path& folder, std::span<const unsigned char> key, int fd);

/// Decrypts the profile in fd into an empty folder. When it throws, the folder is incomplete.
void Unseal(int fd, std::span<const unsigned char> key, const std::filesystem::path& folder);

/// Replaces file with the contents of fd in one step. A crash or error leaves the old or the new
/// file.
void Replace(const std::filesystem::path& file, int fd);

#endif
