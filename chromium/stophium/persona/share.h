#ifndef STOPHIUM_PERSONA_SHARE_H_
#define STOPHIUM_PERSONA_SHARE_H_

#include "mojo/public/cpp/bindings/pending_receiver.h"
#include "third_party/blink/public/mojom/webshare/webshare.mojom.h"

namespace content {
class RenderFrameHost;
}

namespace stophium::persona {

// Answers navigator.share() where Chrome has no share sheet, for a record
// whose OS has one: every share ends as if the person closed the sheet.
void BindShareService(
    content::RenderFrameHost* frame,
    mojo::PendingReceiver<blink::mojom::ShareService> receiver);

}  // namespace stophium::persona

#endif  // STOPHIUM_PERSONA_SHARE_H_
