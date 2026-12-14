#include "stophium/block/block.h"

#include <string>
#include <utility>

#include "base/base_paths.h"
#include "base/command_line.h"
#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/memory/raw_ptr_exclusion.h"
#include "base/memory/self_deleting.h"
#include "base/native_library.h"
#include "base/path_service.h"
#include "build/build_config.h"
#include "mojo/public/cpp/bindings/pending_receiver.h"
#include "mojo/public/cpp/bindings/pending_remote.h"
#include "mojo/public/cpp/bindings/remote.h"
#include "net/base/net_errors.h"
#include "services/network/public/cpp/resource_request.h"
#include "services/network/public/cpp/self_deleting_url_loader_factory.h"
#include "services/network/public/cpp/url_loader_completion_status.h"
#include "services/network/public/cpp/url_loader_factory_builder.h"
#include "services/network/public/mojom/fetch_api.mojom.h"
#include "services/network/public/mojom/url_loader.mojom.h"

namespace stophium::block {
namespace {

#if BUILDFLAG(IS_LINUX)
extern "C" const void* stophium_block_open(const char* path);
extern "C" bool stophium_block_matches(const void* engine,
                                       const char* url,
                                       const char* source,
                                       const char* kind);
#else
using Open = const void* (*)(const char* path);
#endif
using Matches = bool (*)(const void* engine,
                         const char* url,
                         const char* source,
                         const char* kind);

struct Engine {
  // Owned by libstophium_block for the life of the process, outside
  // PartitionAlloc.
  RAW_PTR_EXCLUSION const void* engine = nullptr;
  Matches matches = nullptr;
};

Engine Load() {
  const base::CommandLine& command_line =
      *base::CommandLine::ForCurrentProcess();
  if (!command_line.HasSwitch(kBlockSwitch)) {
    return {};
  }
  base::FilePath path = command_line.GetSwitchValuePath(kBlockSwitch);
#if BUILDFLAG(IS_LINUX)
  const void* engine = stophium_block_open(path.value().c_str());
  auto matches = &stophium_block_matches;
#else
  base::FilePath dir;
  base::PathService::Get(base::DIR_MODULE, &dir);
  base::NativeLibraryLoadError error;
  base::NativeLibrary library = base::LoadNativeLibrary(
      dir.AppendASCII(base::GetNativeLibraryName("stophium_block")), &error);
  if (!library) {
    LOG(ERROR) << "--stophium-block: " << error.ToString();
    return {};
  }
  auto open = reinterpret_cast<Open>(
      base::GetFunctionPointerFromNativeLibrary(library, "stophium_block_open"));
  auto matches = reinterpret_cast<Matches>(base::GetFunctionPointerFromNativeLibrary(
      library, "stophium_block_matches"));
  const void* engine = open && matches ? open(path.value().c_str()) : nullptr;
#endif
  if (!engine) {
    LOG(ERROR) << "--stophium-block: " << path
               << " is missing or was compiled by another adblock version";
    return {};
  }
  return {engine, matches};
}

const Engine& TheEngine() {
  static const Engine engine = Load();
  return engine;
}

// The request type in filter-list terms, or null for a top-level document,
// which the engine never blocks.
const char* KindOf(const ::network::ResourceRequest& request) {
  using Destination = ::network::mojom::RequestDestination;
  switch (request.destination) {
    case Destination::kDocument:
      return nullptr;
    case Destination::kFrame:
    case Destination::kIframe:
    case Destination::kFencedframe:
      return "subdocument";
    case Destination::kScript:
    case Destination::kWorker:
    case Destination::kSharedWorker:
    case Destination::kServiceWorker:
    case Destination::kAudioWorklet:
    case Destination::kPaintWorklet:
      return "script";
    case Destination::kStyle:
    case Destination::kXslt:
      return "stylesheet";
    case Destination::kImage:
      return "image";
    case Destination::kFont:
      return "font";
    case Destination::kAudio:
    case Destination::kVideo:
    case Destination::kTrack:
      return "media";
    case Destination::kObject:
    case Destination::kEmbed:
      return "object";
    case Destination::kReport:
      return "csp_report";
    case Destination::kEmpty:
    case Destination::kJson:
      return request.keepalive ? "ping" : "xmlhttprequest";
    default:
      return "other";
  }
}

bool Blocks(const ::network::ResourceRequest& request) {
  const char* kind = KindOf(request);
  if (!kind) {
    return false;
  }
  const Engine& engine = TheEngine();
  std::string url = request.url.spec();
  std::string source = request.request_initiator
                           ? request.request_initiator->GetURL().spec()
                           : url;
  return engine.matches(engine.engine, url.c_str(), source.c_str(), kind);
}

class Proxy : public ::network::SelfDeletingURLLoaderFactory {
 public:
  Proxy(mojo::PendingReceiver<::network::mojom::URLLoaderFactory> receiver,
        mojo::PendingRemote<::network::mojom::URLLoaderFactory> target,
        base::SelfDeletingPassKey key)
      : SelfDeletingURLLoaderFactory(std::move(receiver), key),
        target_(std::move(target)) {
    target_.set_disconnect_handler(base::BindOnce(
        &Proxy::DisconnectReceiversAndDestroy, base::Unretained(this)));
  }

  void CreateLoaderAndStart(
      mojo::PendingReceiver<::network::mojom::URLLoader> loader,
      int32_t request_id,
      uint32_t options,
      const ::network::ResourceRequest& request,
      mojo::PendingRemote<::network::mojom::URLLoaderClient> client,
      const net::MutableNetworkTrafficAnnotationTag& traffic_annotation)
      override {
    if (Blocks(request)) {
      mojo::Remote<::network::mojom::URLLoaderClient>(std::move(client))
          ->OnComplete(
              ::network::URLLoaderCompletionStatus(net::ERR_BLOCKED_BY_CLIENT));
      return;
    }
    target_->CreateLoaderAndStart(std::move(loader), request_id, options,
                                  request, std::move(client),
                                  traffic_annotation);
  }

 private:
  ~Proxy() override = default;

  mojo::Remote<::network::mojom::URLLoaderFactory> target_;
};

}  // namespace

void MaybeProxy(::network::URLLoaderFactoryBuilder& factory_builder) {
  if (!TheEngine().engine) {
    return;
  }
  auto [receiver, target] = factory_builder.Append();
  base::MakeSelfDeleting<Proxy>(std::move(receiver), std::move(target));
}

}  // namespace stophium::block
