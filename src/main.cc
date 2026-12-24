#include <unistd.h>

#include <cstdio>
#include <cstdlib>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace {

constexpr char kBlockedHosts[] =
    "--host-resolver-rules="
    "MAP doubleclick.net ~NOTFOUND,MAP *.doubleclick.net ~NOTFOUND,"
    "MAP googlesyndication.com ~NOTFOUND,MAP *.googlesyndication.com ~NOTFOUND,"
    "MAP googleadservices.com ~NOTFOUND,MAP *.googleadservices.com ~NOTFOUND,"
    "MAP google-analytics.com ~NOTFOUND,MAP *.google-analytics.com ~NOTFOUND";

int Run(std::vector<std::string> arguments) {
  std::vector<char*> command;
  command.reserve(arguments.size() + 1);
  for (auto& argument : arguments) {
    command.push_back(argument.data());
  }
  command.push_back(nullptr);
  execv(command.front(), command.data());
  std::perror("Cannot launch Chrome Headless Shell");
  return EXIT_FAILURE;
}

}

int main(int argc, char** argv) {
  const bool full = argc == 3 && std::string_view(argv[1]) == "--full";
  if (argc != 2 && !full) {
    std::fputs("Usage: stophium [--full] URL\n", stderr);
    return EXIT_FAILURE;
  }

  const std::string_view url(argv[argc - 1]);
  if (!url.starts_with("https://") && !url.starts_with("http://")) {
    std::fputs("Expected an HTTP or HTTPS URL\n", stderr);
    return EXIT_FAILURE;
  }

  const char* shell = std::getenv("STOPHIUM_CHROME");
  std::vector<std::string> arguments = {
      shell && *shell ? shell : STOPHIUM_SHELL,
      "--dump-dom",
      "--disable-background-networking",
      "--no-first-run",
      kBlockedHosts,
  };
  if (!full) {
    arguments.emplace_back("--blink-settings=imagesEnabled=false");
  }
  arguments.emplace_back(url);
  return Run(std::move(arguments));
}
