#ifndef STOPHIUM_NETWORK_WEBRTC_H_
#define STOPHIUM_NETWORK_WEBRTC_H_

#include <stdint.h>

#include <memory>
#include <optional>

#include "base/memory/weak_ptr.h"
#include "third_party/webrtc/rtc_base/ip_address.h"

namespace webrtc {
class AsyncPacketSocket;
class MdnsResponderInterface;
class NetworkManager;
class SocketAddress;
}  // namespace webrtc

namespace stophium::network {

// --stophium-webrtc-ip=<ip>: the public address a page's WebRTC reports in
// server-reflexive candidates. With it, WebRTC sends no UDP at all: the
// pieces below stand in for the network of a desktop that has not granted
// camera or microphone access.
inline constexpr char kWebRtcIpSwitch[] = "stophium-webrtc-ip";

// The address --stophium-webrtc-ip gives this process, if any and valid.
std::optional<webrtc::IPAddress> WebRtcIp();

// One default route whose address a host candidate hides behind an mDNS name
// from `mdns_provider`'s responder, as Chrome's FilteringNetworkManager does
// without media permission.
std::unique_ptr<webrtc::NetworkManager> CreateNetworkManager(
    const webrtc::IPAddress& public_ip,
    base::WeakPtr<webrtc::NetworkManager> mdns_provider);

// Names addresses <uuid>.local like the network service's responder, without
// announcing or answering them on the network.
std::unique_ptr<webrtc::MdnsResponderInterface> CreateMdnsResponder();

// A socket bound to `local` that sends nothing. It answers each STUN binding
// request a port sends its STUN server with `public_ip` and its own port, as a
// port-preserving NAT would. Null for an address family `public_ip` lacks.
std::unique_ptr<webrtc::AsyncPacketSocket> CreateUdpSocket(
    const webrtc::IPAddress& public_ip,
    const webrtc::SocketAddress& local,
    uint16_t min_port,
    uint16_t max_port);

}  // namespace stophium::network

#endif  // STOPHIUM_NETWORK_WEBRTC_H_
