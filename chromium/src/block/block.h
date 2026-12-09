#ifndef STOPHIUM_BLOCK_BLOCK_H_
#define STOPHIUM_BLOCK_BLOCK_H_

namespace network {
class URLLoaderFactoryBuilder;
}  // namespace network

namespace stophium::block {

// --stophium-block=<file>: the adblock-rust engine `stophium --block`
// compiled. libstophium_block, built from the CLI's workspace beside the
// chrome binary, reads it. Every request a page, frame or worker makes then
// passes the engine first, and a blocked one fails with
// net::ERR_BLOCKED_BY_CLIENT, as under a content blocker.
inline constexpr char kBlockSwitch[] = "stophium-block";

// Puts the engine in front of the factory being built, when the switch names
// an engine that loads. Call it before other interceptors, so a blocked
// request reaches none of them.
void MaybeProxy(::network::URLLoaderFactoryBuilder& factory_builder);

}  // namespace stophium::block

#endif  // STOPHIUM_BLOCK_BLOCK_H_
