#include "stophium/noise/noise.h"

#include <stdint.h>

#include <bit>
#include <cmath>
#include <cstdlib>
#include <limits>
#include <string_view>
#include <type_traits>
#include <vector>

#include "base/command_line.h"
#include "base/test/gtest_util.h"
#include "base/test/scoped_command_line.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace stophium::noise {
namespace {

class NoiseTest : public testing::Test {
 protected:
  void SetSeed(std::string_view seed) {
    command_line_.GetProcessCommandLine()->AppendSwitchASCII(kSwitch, seed);
  }

 private:
  base::test::ScopedCommandLine command_line_;
};

std::vector<uint8_t> RichPixels() {
  std::vector<uint8_t> rgba;
  for (int i = 0; i < 4096; ++i) {
    rgba.insert(rgba.end(), {static_cast<uint8_t>((i % 64) * 4 + 1),
                             static_cast<uint8_t>((i / 64) * 4 + 1), 77, 255});
  }
  return rgba;
}

std::vector<float> RichSamples() {
  std::vector<float> samples;
  for (int i = 1; i <= 4096; ++i) {
    samples.push_back(0.8f * std::sin(0.01f * static_cast<float>(i)));
  }
  return samples;
}

template <typename T>
std::vector<T> Perturbed(std::vector<T> values) {
  if constexpr (std::is_same_v<T, float>) {
    PerturbSamples(values);
  } else {
    PerturbPixels(values);
  }
  return values;
}

TEST_F(NoiseTest, WithoutSeedChangesNothing) {
  EXPECT_FALSE(Enabled());
  EXPECT_EQ(Perturbed(RichPixels()), RichPixels());
  EXPECT_EQ(Perturbed(RichSamples()), RichSamples());
}

TEST_F(NoiseTest, RejectsMalformedSeed) {
  SetSeed("12x");
  EXPECT_CHECK_DEATH(Enabled());
}

TEST_F(NoiseTest, PixelsAreStableAndSettled) {
  SetSeed("1");
  EXPECT_TRUE(Enabled());
  const std::vector<uint8_t> once = Perturbed(RichPixels());
  EXPECT_NE(once, RichPixels());
  EXPECT_EQ(Perturbed(RichPixels()), once);
  EXPECT_EQ(Perturbed(once), once);
}

TEST_F(NoiseTest, PixelsMoveFewOneChannelOneStep) {
  SetSeed("1");
  const std::vector<uint8_t> before = RichPixels();
  const std::vector<uint8_t> after = Perturbed(before);
  int moved = 0;
  for (size_t i = 0; i < before.size(); i += 4) {
    int changed_channels = 0;
    for (size_t c = 0; c < 3; ++c) {
      const int delta = after[i + c] - before[i + c];
      EXPECT_LE(std::abs(delta), 1);
      changed_channels += delta != 0;
    }
    EXPECT_EQ(after[i + 3], before[i + 3]);
    EXPECT_LE(changed_channels, 1);
    moved += changed_channels;
  }
  EXPECT_GT(moved, 4096 * 4 / 100);
  EXPECT_LT(moved, 4096 * 8 / 100);
}

TEST_F(NoiseTest, PixelsLeaveTranslucentAndPureAlone) {
  SetSeed("1");
  std::vector<uint8_t> rgba;
  for (int alpha : {0, 1, 128, 254}) {
    for (int i = 0; i < 4096; ++i) {
      rgba.insert(rgba.end(), {static_cast<uint8_t>((i % 64) * 4 + 1),
                               static_cast<uint8_t>((i / 64) * 4 + 1), 77,
                               static_cast<uint8_t>(alpha)});
    }
  }
  for (int i = 0; i < 8; ++i) {
    rgba.insert(rgba.end(), {static_cast<uint8_t>(i & 1 ? 255 : 0),
                             static_cast<uint8_t>(i & 2 ? 255 : 0),
                             static_cast<uint8_t>(i & 4 ? 255 : 0), 255});
  }
  EXPECT_EQ(Perturbed(rgba), rgba);
}

TEST_F(NoiseTest, EachPixelDependsOnlyOnItself) {
  SetSeed("1");
  const std::vector<uint8_t> all = Perturbed(RichPixels());
  const std::vector<uint8_t> rich = RichPixels();
  for (size_t i = 0; i < rich.size(); i += 4) {
    const std::vector<uint8_t> one(rich.begin() + i, rich.begin() + i + 4);
    ASSERT_EQ(Perturbed(one),
              std::vector<uint8_t>(all.begin() + i, all.begin() + i + 4));
    std::vector<uint8_t> uniform;
    for (int n = 0; n < 16; ++n) {
      uniform.insert(uniform.end(), one.begin(), one.end());
    }
    const std::vector<uint8_t> out = Perturbed(uniform);
    for (size_t n = 0; n < out.size(); n += 4) {
      ASSERT_EQ(std::vector<uint8_t>(out.begin() + n, out.begin() + n + 4),
                Perturbed(one));
    }
  }
}

TEST_F(NoiseTest, SeedsDisagree) {
  SetSeed("1");
  const std::vector<uint8_t> pixels = Perturbed(RichPixels());
  const std::vector<float> samples = Perturbed(RichSamples());
  SetSeed("18446744073709551615");
  EXPECT_NE(Perturbed(RichPixels()), pixels);
  EXPECT_NE(Perturbed(RichSamples()), samples);
}

TEST_F(NoiseTest, SamplesAreStableAndSettled) {
  SetSeed("7");
  const std::vector<float> once = Perturbed(RichSamples());
  EXPECT_NE(once, RichSamples());
  EXPECT_EQ(Perturbed(RichSamples()), once);
  EXPECT_EQ(Perturbed(once), once);
}

TEST_F(NoiseTest, SamplesMoveFewByOneUlp) {
  SetSeed("7");
  const std::vector<float> before = RichSamples();
  const std::vector<float> after = Perturbed(before);
  int moved = 0;
  for (size_t i = 0; i < before.size(); ++i) {
    if (after[i] == before[i]) {
      continue;
    }
    ++moved;
    EXPECT_TRUE(after[i] == std::nextafter(before[i], 2.0f) ||
                after[i] == std::nextafter(before[i], -2.0f))
        << before[i] << " -> " << after[i];
  }
  EXPECT_GT(moved, 4096 * 4 / 100);
  EXPECT_LT(moved, 4096 * 8 / 100);
}

TEST_F(NoiseTest, SamplesLeaveExactValuesAlone) {
  SetSeed("7");
  const std::vector<float> exact = {
      0.0f,
      -0.0f,
      1.0f,
      -1.0f,
      0.5f,
      0.75f,
      std::numeric_limits<float>::denorm_min(),
      std::numeric_limits<float>::infinity(),
      std::numeric_limits<float>::quiet_NaN(),
  };
  const std::vector<float> out = Perturbed(exact);
  for (size_t i = 0; i < exact.size(); ++i) {
    EXPECT_EQ(std::bit_cast<uint32_t>(out[i]), std::bit_cast<uint32_t>(exact[i]));
  }
}

}  // namespace
}  // namespace stophium::noise
