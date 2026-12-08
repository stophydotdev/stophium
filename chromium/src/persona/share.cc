#include "stophium/persona/share.h"

#include <memory>
#include <string>
#include <utility>
#include <vector>

#include "mojo/public/cpp/bindings/self_owned_receiver.h"
#include "third_party/blink/public/mojom/webshare/share_error.mojom.h"
#include "url/gurl.h"

namespace stophium::persona {
namespace {

class ClosedShareSheet : public blink::mojom::ShareService {
 public:
  void Share(const std::string& title,
             const std::string& text,
             const GURL& url,
             std::vector<blink::mojom::SharedFilePtr> files,
             ShareCallback callback) override {
    std::move(callback).Run(blink::mojom::ShareError::CANCELED);
  }
};

}  // namespace

void BindShareService(
    content::RenderFrameHost* frame,
    mojo::PendingReceiver<blink::mojom::ShareService> receiver) {
  mojo::MakeSelfOwnedReceiver(std::make_unique<ClosedShareSheet>(),
                              std::move(receiver));
}

}  // namespace stophium::persona
