#include "page.h"

#include <poll.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>

#include <array>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <iostream>
#include <stdexcept>
#include <string_view>

#include <nlohmann/json.hpp>

extern "C" bool stophium_blocks(const char*, const char*, const char*);

namespace {
using Json = nlohmann::json;

const char* Kind(std::string_view type) {
  if (type == "Image") {
    return "image";
  }
  if (type == "Script") {
    return "script";
  }
  if (type == "Document") {
    return "subdocument";
  }
  if (type == "Stylesheet") {
    return "stylesheet";
  }
  if (type == "Font") {
    return "font";
  }
  if (type == "Media") {
    return "media";
  }
  if (type == "Ping") {
    return "ping";
  }
  if (type == "Fetch" || type == "XHR") {
    return "xmlhttprequest";
  }
  return "other";
}

class Page {
 public:
  explicit Page(int fd) : fd_(fd) {}

  std::string Load(const std::string& url) {
    auto target = Call("Target.createTarget", {{"url", "about:blank"}});
    session_ =
        Call("Target.attachToTarget", {{"targetId", target.at("targetId")}, {"flatten", true}})
            .at("sessionId");
    Call("Page.enable");
    frame_ = Call("Page.getFrameTree").at("frameTree").at("frame").at("id");
    Call("Fetch.enable");
    origin_ = url;
    auto nav = Call("Page.navigate", {{"url", url}});
    if (nav.contains("errorText")) {
      throw std::runtime_error(nav.at("errorText").get<std::string>());
    }
    while (!loaded_) {
      Receive();
    }
    auto doc = Call("DOM.getDocument", {{"depth", 0}});
    std::string html =
        Call("DOM.getOuterHTML", {{"nodeId", doc.at("root").at("nodeId")}}).at("outerHTML");
    session_.clear();
    Call("Browser.close");
    return html;
  }

 private:
  int Send(const char* method, Json params) {
    Json command = {{"id", ++id_}, {"method", method}, {"params", params}};
    if (!session_.empty()) {
      command["sessionId"] = session_;
    }
    std::string data = command.dump();
    data.push_back('\0');
    std::string_view remaining(data);
    while (!remaining.empty()) {
      const auto count = send(fd_, remaining.data(), remaining.size(), MSG_NOSIGNAL);
      if (count <= 0) {
        throw std::runtime_error("Chromium pipe write failed");
      }
      remaining.remove_prefix(static_cast<size_t>(count));
    }
    return id_;
  }

  Json Call(const char* method, Json params = Json::object()) {
    const int id = Send(method, std::move(params));
    for (;;) {
      auto event = Receive();
      if (event.value("id", 0) == id) {
        return event.at("result");
      }
    }
  }

  void Filter(const Json& event) {
    const auto url = event.at("request").at("url").get<std::string>();
    const auto type = event.at("resourceType").get<std::string>();
    const bool main = type == "Document" && event.at("frameId") == frame_;
    if (main) {
      origin_ = url;
    }
    Json params = {{"requestId", event.at("requestId")}};
    if (!main && stophium_blocks(url.c_str(), origin_.c_str(), Kind(type))) {
      params["errorReason"] = "BlockedByClient";
      Send("Fetch.failRequest", std::move(params));
    } else {
      Send("Fetch.continueRequest", std::move(params));
    }
  }

  Json Receive() {
    auto end = buffer_.find('\0');
    while (end == std::string::npos) {
      const auto remaining = std::chrono::duration_cast<std::chrono::milliseconds>(
          deadline_ - std::chrono::steady_clock::now());
      pollfd input{fd_, POLLIN, 0};
      if (remaining.count() <= 0 || poll(&input, 1, static_cast<int>(remaining.count())) <= 0) {
        throw std::runtime_error("Browser response timed out");
      }
      std::array<char, 16384> chunk{};
      auto size = read(fd_, chunk.data(), chunk.size());
      if (size <= 0) {
        throw std::runtime_error("Chromium pipe closed");
      }
      end = buffer_.size();
      buffer_.append(chunk.data(), static_cast<size_t>(size));
      end = buffer_.find('\0', end);
    }
    auto event = Json::parse(buffer_.substr(0, end));
    buffer_.erase(0, end + 1);
    if (event.contains("error")) {
      throw std::runtime_error(event.at("error").dump());
    }
    const auto method = event.value("method", "");
    if (method == "Fetch.requestPaused" && !session_.empty()) {
      Filter(event.at("params"));
    }
    if (method == "Page.loadEventFired" && !origin_.empty()) {
      loaded_ = true;
    }
    return event;
  }

  const std::chrono::steady_clock::time_point deadline_ =
      std::chrono::steady_clock::now() + std::chrono::seconds(30);
  int fd_;
  int id_ = 0;
  bool loaded_ = false;
  std::string buffer_;
  std::string session_;
  std::string frame_;
  std::string origin_;
};
}

int Render(const std::string& url) {
  int pipe[2];
  if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, pipe) != 0) {
    std::perror("socketpair");
    return EXIT_FAILURE;
  }
  const pid_t child = fork();
  if (child == 0) {
    close(pipe[0]);
    if (dup2(pipe[1], 3) < 0 || dup2(3, 4) < 0) {
      _exit(1);
    }
    execl(STOPHIUM_BROWSER, STOPHIUM_BROWSER, "--headless", "--remote-debugging-pipe",
          "--disable-background-networking", "--no-first-run", "about:blank",
          static_cast<char*>(nullptr));
    _exit(1);
  }
  close(pipe[1]);
  if (child < 0) {
    std::perror("fork");
    close(pipe[0]);
    return EXIT_FAILURE;
  }

  int status = 0;
  try {
    const auto html = Page(pipe[0]).Load(url);
    if (waitpid(child, &status, 0) < 0 || !WIFEXITED(status) || WEXITSTATUS(status) != 0) {
      throw std::runtime_error("Chromium failed to shut down");
    }
    std::cout << html << '\n';
  } catch (const std::exception& error) {
    std::cerr << error.what() << '\n';
    close(pipe[0]);
    waitpid(child, nullptr, 0);
    return EXIT_FAILURE;
  }
  close(pipe[0]);
  return EXIT_SUCCESS;
}
