#include "stophium/network/webrtc.h"

#include <map>
#include <span>
#include <string>
#include <utility>
#include <vector>
#include <ostream>

#include "base/command_line.h"
#include "base/functional/bind.h"
#include "base/logging.h"
#include "base/rand_util.h"
#include "base/task/sequenced_task_runner.h"
#include "base/time/time.h"
#include "base/uuid.h"
#include "third_party/webrtc/api/transport/stun.h"
#include "third_party/webrtc/api/units/timestamp.h"
#include "third_party/webrtc/rtc_base/async_packet_socket.h"
#include "third_party/webrtc/rtc_base/byte_buffer.h"
#include "third_party/webrtc/rtc_base/ip_address.h"
#include "third_party/webrtc/rtc_base/mdns_responder_interface.h"
#include "third_party/webrtc/rtc_base/network.h"
#include "third_party/webrtc/rtc_base/network/received_packet.h"
#include "third_party/webrtc/rtc_base/socket_address.h"

namespace stophium::network {
namespace {

// The ephemeral range Windows and macOS use, cut to where Linux's ends, so a
// port fits whichever desktop the persona claims.
constexpr uint16_t kEphemeralMin = 49152;
constexpr uint16_t kEphemeralMax = 60999;

webrtc::IPAddress LocalIp(int family) {
  webrtc::IPAddress ip;
  webrtc::IPFromString(family == AF_INET6 ? "fd00::2" : "192.168.1.2", &ip);
  return ip;
}

class NetworkManager final : public webrtc::NetworkManagerBase {
 public:
  NetworkManager(const webrtc::IPAddress& public_ip,
                 base::WeakPtr<webrtc::NetworkManager> mdns_provider)
      : mdns_provider_(std::move(mdns_provider)) {
    set_enumeration_permission(ENUMERATION_BLOCKED);
    webrtc::IPAddress local = LocalIp(public_ip.family());
    set_default_local_addresses(local, local);
  }

  void StartUpdating() override {
    // Asynchronous, like IpcNetworkManager: the allocator session subscribes
    // first and then calls this.
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&NetworkManager::NotifyStarted,
                                  weak_factory_.GetWeakPtr()));
  }
  void StopUpdating() override {}

  webrtc::MdnsResponderInterface* GetMdnsResponder() const override {
    return mdns_provider_ ? mdns_provider_->GetMdnsResponder() : nullptr;
  }

 private:
  void NotifyStarted() { NotifyNetworksChanged(); }

  base::WeakPtr<webrtc::NetworkManager> mdns_provider_;
  base::WeakPtrFactory<NetworkManager> weak_factory_{this};
};

class MdnsResponder final : public webrtc::MdnsResponderInterface {
 public:
  void CreateNameForAddress(const webrtc::IPAddress& addr,
                            NameCreatedCallback callback) override {
    auto [it, created] = names_.try_emplace(addr);
    if (created) {
      it->second = base::Uuid::GenerateRandomV4().AsLowercaseString() + ".local";
    }
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(
                       [](NameCreatedCallback callback, webrtc::IPAddress addr,
                          std::string name) { callback(addr, name); },
                       std::move(callback), addr, it->second));
  }

  void RemoveNameForAddress(const webrtc::IPAddress& addr,
                            NameRemovedCallback callback) override {
    bool removed = names_.erase(addr) > 0;
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce([](NameRemovedCallback callback,
                          bool removed) { callback(removed); },
                       std::move(callback), removed));
  }

 private:
  std::map<webrtc::IPAddress, std::string> names_;
};

class UdpSocket final : public webrtc::AsyncPacketSocket {
 public:
  UdpSocket(const webrtc::SocketAddress& local,
            const webrtc::IPAddress& public_ip)
      : local_(local), public_ip_(public_ip) {}

  webrtc::SocketAddress GetLocalAddress() const override { return local_; }
  webrtc::SocketAddress GetRemoteAddress() const override { return {}; }

  int Send(const void* data,
           size_t size,
           const webrtc::AsyncSocketPacketOptions& options) override {
    return static_cast<int>(size);
  }

  int SendTo(const void* data,
             size_t size,
             const webrtc::SocketAddress& to,
             const webrtc::AsyncSocketPacketOptions& options) override {
    MaybeAnswerStun(
        std::span(static_cast<const uint8_t*>(data), size),
        webrtc::SocketAddress(to.ipaddr(), to.port()));
    return static_cast<int>(size);
  }

  int Close() override {
    state_ = STATE_CLOSED;
    return 0;
  }
  State GetState() const override { return state_; }
  int GetOption(webrtc::Socket::Option option, int* value) override {
    return -1;
  }
  int SetOption(webrtc::Socket::Option option, int value) override {
    return 0;
  }
  int GetError() const override { return 0; }
  void SetError(int error) override {}

 private:
  // ICE connectivity checks carry USERNAME; a port's request to its STUN
  // server does not. Only the latter gets an answer, so a check never
  // succeeds against a peer that received nothing.
  void MaybeAnswerStun(std::span<const uint8_t> packet,
                       const webrtc::SocketAddress& server) {
    webrtc::StunMessage request;
    webrtc::ByteBufferReader reader(packet);
    if (state_ != STATE_BOUND || !request.Read(&reader) ||
        request.type() != webrtc::STUN_BINDING_REQUEST ||
        request.GetByteString(webrtc::STUN_ATTR_USERNAME)) {
      return;
    }
    webrtc::StunMessage response(webrtc::STUN_BINDING_RESPONSE,
                                 request.transaction_id());
    response.AddAttribute(std::make_unique<webrtc::StunXorAddressAttribute>(
        webrtc::STUN_ATTR_XOR_MAPPED_ADDRESS,
        webrtc::SocketAddress(public_ip_, local_.port())));
    webrtc::ByteBufferWriter writer;
    response.Write(&writer);
    base::SequencedTaskRunner::GetCurrentDefault()->PostDelayedTask(
        FROM_HERE,
        base::BindOnce(&UdpSocket::Receive, weak_factory_.GetWeakPtr(),
                       std::vector<uint8_t>(writer.Data(),
                                            writer.Data() + writer.Length()),
                       server),
        base::Milliseconds(base::RandIntInclusive(20, 60)));
  }

  void Receive(std::vector<uint8_t> packet, webrtc::SocketAddress from) {
    if (state_ != STATE_BOUND) {
      return;
    }
    NotifyPacketReceived(webrtc::ReceivedIpPacket(
        packet, from,
        webrtc::Timestamp::Micros(
            base::TimeTicks::Now().since_origin().InMicroseconds())));
  }

  const webrtc::SocketAddress local_;
  const webrtc::IPAddress public_ip_;
  State state_ = STATE_BOUND;
  base::WeakPtrFactory<UdpSocket> weak_factory_{this};
};

}  // namespace

std::optional<webrtc::IPAddress> WebRtcIp() {
  const base::CommandLine& command_line =
      *base::CommandLine::ForCurrentProcess();
  if (!command_line.HasSwitch(kWebRtcIpSwitch)) {
    return std::nullopt;
  }
  std::string value = command_line.GetSwitchValueASCII(kWebRtcIpSwitch);
  webrtc::IPAddress ip;
  if (!webrtc::IPFromString(value, &ip)) {
    LOG(ERROR) << "--" << kWebRtcIpSwitch << " is not an IP address: " << value;
    return std::nullopt;
  }
  return ip;
}

std::unique_ptr<webrtc::NetworkManager> CreateNetworkManager(
    const webrtc::IPAddress& public_ip,
    base::WeakPtr<webrtc::NetworkManager> mdns_provider) {
  return std::make_unique<NetworkManager>(public_ip, std::move(mdns_provider));
}

std::unique_ptr<webrtc::MdnsResponderInterface> CreateMdnsResponder() {
  return std::make_unique<MdnsResponder>();
}

std::unique_ptr<webrtc::AsyncPacketSocket> CreateUdpSocket(
    const webrtc::IPAddress& public_ip,
    const webrtc::SocketAddress& local,
    uint16_t min_port,
    uint16_t max_port) {
  if (local.family() != public_ip.family()) {
    return nullptr;
  }
  if (min_port == 0 || min_port > max_port) {
    min_port = kEphemeralMin;
    max_port = kEphemeralMax;
  }
  return std::make_unique<UdpSocket>(
      webrtc::SocketAddress(local.ipaddr(),
                            base::RandIntInclusive(min_port, max_port)),
      public_ip);
}

}  // namespace stophium::network
