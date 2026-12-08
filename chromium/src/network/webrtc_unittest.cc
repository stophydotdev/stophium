#include "stophium/network/webrtc.h"

#include <optional>
#include <string>
#include <vector>

#include "base/test/scoped_command_line.h"
#include "base/test/task_environment.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "third_party/webrtc/api/transport/stun.h"
#include "third_party/webrtc/rtc_base/async_packet_socket.h"
#include "third_party/webrtc/rtc_base/byte_buffer.h"
#include "third_party/webrtc/rtc_base/mdns_responder_interface.h"
#include "third_party/webrtc/rtc_base/network.h"
#include "third_party/webrtc/rtc_base/network/received_packet.h"
#include "third_party/webrtc/rtc_base/socket_address.h"

namespace stophium::network {
namespace {

webrtc::IPAddress Ip(const char* text) {
  webrtc::IPAddress ip;
  EXPECT_TRUE(webrtc::IPFromString(text, &ip));
  return ip;
}

std::vector<uint8_t> Bytes(const webrtc::StunMessage& message) {
  webrtc::ByteBufferWriter writer;
  message.Write(&writer);
  return {writer.Data(), writer.Data() + writer.Length()};
}

class StophiumWebRtcTest : public testing::Test {
 protected:
  std::vector<std::pair<webrtc::SocketAddress, std::vector<uint8_t>>> Exchange(
      webrtc::AsyncPacketSocket& socket,
      const webrtc::StunMessage& request,
      const webrtc::SocketAddress& server) {
    std::vector<std::pair<webrtc::SocketAddress, std::vector<uint8_t>>> heard;
    socket.RegisterReceivedPacketCallback(
        [&](webrtc::AsyncPacketSocket*, const webrtc::ReceivedIpPacket& p) {
          heard.emplace_back(p.source_address(),
                             std::vector<uint8_t>(p.payload().begin(),
                                                  p.payload().end()));
        });
    std::vector<uint8_t> bytes = Bytes(request);
    EXPECT_EQ(static_cast<int>(bytes.size()),
              socket.SendTo(bytes, server, webrtc::AsyncSocketPacketOptions()));
    task_environment_.FastForwardBy(base::Seconds(1));
    socket.DeregisterReceivedPacketCallback();
    return heard;
  }

  base::test::TaskEnvironment task_environment_{
      base::test::TaskEnvironment::TimeSource::MOCK_TIME};
};

TEST_F(StophiumWebRtcTest, ReadsTheSwitch) {
  base::test::ScopedCommandLine command_line;
  EXPECT_EQ(std::nullopt, WebRtcIp());
  command_line.GetProcessCommandLine()->AppendSwitchASCII(kWebRtcIpSwitch,
                                                          "203.0.113.7");
  EXPECT_EQ(Ip("203.0.113.7"), WebRtcIp());
}

TEST_F(StophiumWebRtcTest, RejectsAnInvalidSwitch) {
  base::test::ScopedCommandLine command_line;
  command_line.GetProcessCommandLine()->AppendSwitchASCII(kWebRtcIpSwitch,
                                                          "exit.example");
  EXPECT_EQ(std::nullopt, WebRtcIp());
}

TEST_F(StophiumWebRtcTest, AStunServerSeesThePublicAddressAndOwnPort) {
  std::unique_ptr<webrtc::AsyncPacketSocket> socket =
      CreateUdpSocket(Ip("203.0.113.7"), webrtc::SocketAddress("0.0.0.0", 0),
                      0, 0);
  ASSERT_TRUE(socket);
  uint16_t port = socket->GetLocalAddress().port();
  EXPECT_GE(port, 49152);
  EXPECT_LE(port, 60999);

  webrtc::StunMessage request(webrtc::STUN_BINDING_REQUEST);
  webrtc::SocketAddress server(Ip("74.125.250.129"), 19302);
  auto heard = Exchange(*socket, request, server);

  ASSERT_EQ(1u, heard.size());
  EXPECT_EQ(server, heard[0].first);
  webrtc::StunMessage response;
  webrtc::ByteBufferReader reader(heard[0].second);
  ASSERT_TRUE(response.Read(&reader));
  EXPECT_EQ(webrtc::STUN_BINDING_RESPONSE, response.type());
  EXPECT_EQ(request.transaction_id(), response.transaction_id());
  const webrtc::StunAddressAttribute* mapped =
      response.GetAddress(webrtc::STUN_ATTR_XOR_MAPPED_ADDRESS);
  ASSERT_TRUE(mapped);
  EXPECT_EQ(webrtc::SocketAddress(Ip("203.0.113.7"), port),
            webrtc::SocketAddress(mapped->ipaddr(), mapped->port()));
}

TEST_F(StophiumWebRtcTest, AConnectivityCheckGetsNoAnswer) {
  std::unique_ptr<webrtc::AsyncPacketSocket> socket =
      CreateUdpSocket(Ip("203.0.113.7"), webrtc::SocketAddress("0.0.0.0", 0),
                      0, 0);
  webrtc::StunMessage check(webrtc::STUN_BINDING_REQUEST);
  check.AddAttribute(std::make_unique<webrtc::StunByteStringAttribute>(
      webrtc::STUN_ATTR_USERNAME, "remote:local"));
  EXPECT_TRUE(
      Exchange(*socket, check,
               webrtc::SocketAddress(Ip("198.51.100.9"), 50000))
          .empty());
}

TEST_F(StophiumWebRtcTest, NoSocketForTheOtherFamily) {
  EXPECT_FALSE(CreateUdpSocket(Ip("203.0.113.7"),
                               webrtc::SocketAddress("::", 0), 0, 0));
}

TEST_F(StophiumWebRtcTest, HonorsAPortRange) {
  std::unique_ptr<webrtc::AsyncPacketSocket> socket =
      CreateUdpSocket(Ip("203.0.113.7"), webrtc::SocketAddress("0.0.0.0", 0),
                      40000, 40000);
  EXPECT_EQ(40000, socket->GetLocalAddress().port());
}

TEST_F(StophiumWebRtcTest, OneMdnsNamePerAddress) {
  std::unique_ptr<webrtc::MdnsResponderInterface> responder =
      CreateMdnsResponder();
  std::vector<std::string> names;
  auto record = [&](const webrtc::IPAddress&, absl::string_view name) {
    names.emplace_back(name);
  };
  responder->CreateNameForAddress(Ip("192.168.1.2"), record);
  responder->CreateNameForAddress(Ip("192.168.1.2"), record);
  responder->CreateNameForAddress(Ip("192.168.1.3"), record);
  task_environment_.RunUntilIdle();

  ASSERT_EQ(3u, names.size());
  EXPECT_EQ(names[0], names[1]);
  EXPECT_NE(names[0], names[2]);
  EXPECT_EQ(42u, names[0].size());
  EXPECT_TRUE(names[0].ends_with(".local"));
}

TEST_F(StophiumWebRtcTest, NetworkIsTheDefaultRouteBehindMdns) {
  std::unique_ptr<webrtc::NetworkManager> manager =
      CreateNetworkManager(Ip("203.0.113.7"), nullptr);
  EXPECT_EQ(webrtc::NetworkManager::ENUMERATION_BLOCKED,
            manager->enumeration_permission());
  webrtc::IPAddress local;
  EXPECT_TRUE(manager->GetDefaultLocalAddress(AF_INET, &local));
  EXPECT_TRUE(webrtc::IPIsPrivate(local));
  EXPECT_FALSE(manager->GetDefaultLocalAddress(AF_INET6, &local));

  bool changed = false;
  manager->SubscribeNetworksChanged(&changed, [&] { changed = true; });
  manager->StartUpdating();
  EXPECT_FALSE(changed);
  task_environment_.RunUntilIdle();
  EXPECT_TRUE(changed);
  manager->UnsubscribeNetworksChanged(&changed);
}

}  // namespace
}  // namespace stophium::network
