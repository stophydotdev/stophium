#include "stophium/persona/voices.h"

#include <algorithm>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/functional/callback.h"
#include "base/location.h"
#include "base/no_destructor.h"
#include "base/time/time.h"
#include "base/timer/timer.h"
#include "content/public/browser/tts_controller.h"
#include "content/public/browser/tts_platform.h"
#include "stophium/persona/persona.h"

namespace stophium::persona {
namespace {

constexpr int kNoUtterance = -1;

constexpr base::TimeDelta kSpeechPerCharacter = base::Milliseconds(65);

class SilentTtsPlatform : public content::TtsPlatform {
 public:
  bool PlatformImplSupported() override { return true; }
  bool PlatformImplInitialized() override { return true; }
  void LoadBuiltInTtsEngine(content::BrowserContext* browser_context) override {
  }

  void Speak(int utterance_id,
             const std::string& utterance,
             const std::string& lang,
             const content::VoiceData& voice,
             const content::UtteranceContinuousParameters& params,
             base::OnceCallback<void(bool)> did_start_speaking) override {
    utterance_id_ = utterance_id;
    paused_ = false;
    std::move(did_start_speaking).Run(true);
    Send(content::TTS_EVENT_START);
    end_timer_.Start(FROM_HERE,
                     kSpeechPerCharacter *
                         (static_cast<double>(std::max<size_t>(
                              utterance.size(), 1)) /
                          std::clamp(params.rate, 0.1, 10.0)),
                     this, &SilentTtsPlatform::End);
  }

  bool StopSpeaking() override {
    end_timer_.Stop();
    utterance_id_ = kNoUtterance;
    paused_ = false;
    return true;
  }

  bool IsSpeaking() override { return utterance_id_ != kNoUtterance; }

  void GetVoices(std::vector<content::VoiceData>* out_voices) override {
    for (const Persona::Voice& voice : *Current().voices) {
      content::VoiceData& data = out_voices->emplace_back();
      data.name = voice.name;
      data.lang = voice.lang;
      data.remote = !voice.local_service;
      data.native = true;
      data.events = {content::TTS_EVENT_START, content::TTS_EVENT_END,
                     content::TTS_EVENT_PAUSE, content::TTS_EVENT_RESUME};
    }
  }

  void Pause() override {
    if (!IsSpeaking() || paused_) {
      return;
    }
    paused_ = true;
    remaining_ = end_timer_.desired_run_time() - base::TimeTicks::Now();
    end_timer_.Stop();
    Send(content::TTS_EVENT_PAUSE);
  }

  void Resume() override {
    if (!IsSpeaking() || !paused_) {
      return;
    }
    paused_ = false;
    end_timer_.Start(FROM_HERE, remaining_, this, &SilentTtsPlatform::End);
    Send(content::TTS_EVENT_RESUME);
  }

  void WillSpeakUtteranceWithVoice(content::TtsUtterance* utterance,
                                   const content::VoiceData& voice) override {}
  std::string GetError() override { return error_; }
  void ClearError() override { error_.clear(); }
  void SetError(const std::string& error) override { error_ = error; }
  void Shutdown() override { StopSpeaking(); }
  void FinalizeVoiceOrdering(std::vector<content::VoiceData>& voices) override {
  }
  void RefreshVoices() override {}

 private:
  void Send(content::TtsEventType event) {
    content::TtsController::GetInstance()->OnTtsEvent(
        utterance_id_, event, /*char_index=*/-1, /*length=*/-1, std::string());
  }

  // TtsController may speak the next utterance from inside this event.
  void End() {
    const int utterance_id = std::exchange(utterance_id_, kNoUtterance);
    content::TtsController::GetInstance()->OnTtsEvent(
        utterance_id, content::TTS_EVENT_END, /*char_index=*/-1,
        /*length=*/-1, std::string());
  }

  int utterance_id_ = kNoUtterance;
  bool paused_ = false;
  base::TimeDelta remaining_;
  base::OneShotTimer end_timer_;
  std::string error_;
};

}  // namespace

content::TtsPlatform* GetTtsPlatform() {
  const std::optional<std::vector<Persona::Voice>>& voices = Current().voices;
  if (!voices || voices->empty()) {
    return nullptr;
  }
  static base::NoDestructor<SilentTtsPlatform> platform;
  return platform.get();
}

}  // namespace stophium::persona
