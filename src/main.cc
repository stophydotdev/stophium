#include <unistd.h>

#include <cstdio>
#include <cstdlib>
#include <string>
#include <string_view>

int main(int argc, char** argv) {
  const bool full = argc == 3 && std::string_view(argv[1]) == "--full";
  if (argc != 2 && !full) {
    std::fputs("Usage: stophium [--full] URL\n", stderr);
    return EXIT_FAILURE;
  }

  const std::string url(argv[argc - 1]);
  if (!url.starts_with("https://") && !url.starts_with("http://")) {
    std::fputs("Expected an HTTP or HTTPS URL\n", stderr);
    return EXIT_FAILURE;
  }

  constexpr char kBlockedHosts[] =
      "--host-resolver-rules="
      "MAP doubleclick.net ~NOTFOUND,MAP *.doubleclick.net ~NOTFOUND,"
      "MAP googlesyndication.com ~NOTFOUND,MAP *.googlesyndication.com ~NOTFOUND,"
      "MAP googleadservices.com ~NOTFOUND,MAP *.googleadservices.com ~NOTFOUND,"
      "MAP google-analytics.com ~NOTFOUND,MAP *.google-analytics.com ~NOTFOUND";
  execl(STOPHIUM_BROWSER, STOPHIUM_BROWSER, "--headless", "--dump-dom",
        "--disable-background-networking", "--no-first-run", kBlockedHosts,
        full ? "--blink-settings=imagesEnabled=true" : "--blink-settings=imagesEnabled=false", "--",
        url.c_str(), static_cast<char*>(nullptr));
  std::perror("Cannot launch ungoogled-chromium");
  return EXIT_FAILURE;
}
