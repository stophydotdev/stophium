#ifndef STOPHIUM_PERSONA_VOICES_H_
#define STOPHIUM_PERSONA_VOICES_H_

namespace content {
class TtsPlatform;
}

namespace stophium::persona {

// The TTS platform that offers the record's voices to speechSynthesis, or
// nullptr when the record lists none, which leaves Chrome's own. Browser
// process, UI thread.
content::TtsPlatform* GetTtsPlatform();

}  // namespace stophium::persona

#endif  // STOPHIUM_PERSONA_VOICES_H_
