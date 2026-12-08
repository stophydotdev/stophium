#ifndef STOPHIUM_NOISE_NOISE_H_
#define STOPHIUM_NOISE_NOISE_H_

#include <stdint.h>

#include "base/containers/span.h"

namespace stophium::noise {

// --stophium-seed=<uint64 in decimal>. The browser copies it to each renderer.
inline constexpr char kSwitch[] = "stophium-seed";

// Whether this process has a seed. Without one the functions below change
// nothing. CHECKs that the seed is a decimal uint64.
bool Enabled();

// Perturbs the RGBA8 pixels a page reads back. Each pixel's result depends
// only on the seed and that pixel's own value, so every readback of the same
// content agrees whatever its rect or path, and perturbing perturbed pixels
// changes nothing. Only opaque pixels change, and never their alpha, so
// premultiplied and unpremultiplied input give the same result.
void PerturbPixels(base::span<uint8_t> rgba);

// Perturbs the audio samples a page reads back, with the same guarantees.
void PerturbSamples(base::span<float> samples);

}  // namespace stophium::noise

#endif  // STOPHIUM_NOISE_NOISE_H_
