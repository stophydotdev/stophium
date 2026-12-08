#include "stophium/noise/noise.h"

#include <stdint.h>

#include <bit>
#include <initializer_list>
#include <optional>
#include <ostream>

#include "base/check.h"
#include "base/command_line.h"
#include "base/containers/span.h"
#include "base/strings/string_number_conversions.h"

namespace stophium::noise {
namespace {

// Read on every call rather than cached: renderers fork from the zygote, which
// has no seed.
std::optional<uint64_t> Seed() {
  const base::CommandLine& command_line =
      *base::CommandLine::ForCurrentProcess();
  if (!command_line.HasSwitch(kSwitch)) {
    return std::nullopt;
  }
  uint64_t seed;
  CHECK(base::StringToUint64(command_line.GetSwitchValueASCII(kSwitch), &seed))
      << "--" << kSwitch << " must be a uint64 in decimal";
  return seed;
}

uint64_t Splitmix64(uint64_t x) {
  x = (x ^ (x >> 30)) * 0xbf58476d1ce4e5b9;
  x = (x ^ (x >> 27)) * 0x94d049bb133111eb;
  return x ^ (x >> 31);
}

std::optional<uint64_t> Pick(uint64_t key, uint32_t value) {
  const uint64_t hash = Splitmix64(key ^ value);
  if (hash % 16 != 0) {
    return std::nullopt;
  }
  return hash;
}

template <bool (*Eligible)(uint32_t), uint32_t (*Step)(uint32_t, uint64_t)>
uint32_t Perturb(uint64_t key, uint32_t value) {
  if (!Eligible(value)) {
    return value;
  }
  const std::optional<uint64_t> hash = Pick(key, value);
  if (!hash) {
    return value;
  }
  const uint32_t moved = Step(value, *hash);
  return Eligible(moved) && Pick(key, moved) ? value : moved;
}

bool OpaqueWithMidtone(uint32_t rgba) {
  if (rgba >> 24 != 0xff) {
    return false;
  }
  for (int shift : {0, 8, 16}) {
    const uint32_t channel = (rgba >> shift) & 0xff;
    if (channel != 0 && channel != 0xff) {
      return true;
    }
  }
  return false;
}

uint32_t PixelStep(uint32_t rgba, uint64_t hash) {
  const int shift = static_cast<int>((hash >> 8) % 3) * 8;
  const uint32_t channel = (rgba >> shift) & 0xff;
  bool up = (hash >> 16) & 1;
  if (channel == (up ? 0xff : 0)) {
    up = !up;
  }
  return up ? rgba + (1u << shift) : rgba - (1u << shift);
}

bool NormalWithLowBits(uint32_t bits) {
  const uint32_t exponent = (bits >> 23) & 0xff;
  return exponent != 0 && exponent != 0xff && (bits & 0xff) != 0;
}

// One ulp away from or toward zero: float bits are sign and magnitude.
uint32_t SampleStep(uint32_t bits, uint64_t hash) {
  const uint32_t away = bits + 1;
  return ((hash >> 8) & 1) && ((away >> 23) & 0xff) != 0xff ? away : bits - 1;
}

}  // namespace

bool Enabled() {
  return Seed().has_value();
}

void PerturbPixels(base::span<uint8_t> rgba) {
  const std::optional<uint64_t> seed = Seed();
  if (!seed) {
    return;
  }
  const uint64_t key = Splitmix64(*seed);
  while (rgba.size() >= 4) {
    base::span<uint8_t, 4> pixel = rgba.take_first<4>();
    const uint32_t value = pixel[0] | pixel[1] << 8 | pixel[2] << 16 |
                           static_cast<uint32_t>(pixel[3]) << 24;
    const uint32_t moved = Perturb<OpaqueWithMidtone, PixelStep>(key, value);
    for (size_t i = 0; i < 3; ++i) {
      pixel[i] = static_cast<uint8_t>(moved >> (8 * i));
    }
  }
}

void PerturbSamples(base::span<float> samples) {
  const std::optional<uint64_t> seed = Seed();
  if (!seed) {
    return;
  }
  const uint64_t key = Splitmix64(*seed);
  for (float& sample : samples) {
    const uint32_t bits = std::bit_cast<uint32_t>(sample);
    const uint32_t moved = Perturb<NormalWithLowBits, SampleStep>(key, bits);
    if (moved != bits) {
      sample = std::bit_cast<float>(moved);
    }
  }
}

}  // namespace stophium::noise
