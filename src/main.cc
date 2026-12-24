#include "page.h"

#include <unistd.h>

#include <cstdio>
#include <cstdlib>
#include <string>

[[noreturn]] void Launch(const char* target) {
  execl(STOPHIUM, STOPHIUM, "--headless", "--no-first-run", "--screen-info={1920x1080}",
        "--window-size=1920,1080", "--lang=en-US", "--enable-unsafe-swiftshader",
        "--enable-features=IncreaseIncognitoStorageQuota", "--disable-background-networking",
        "--disable-component-update", "--disable-sync",
        "--disable-component-extensions-with-background-pages",
#ifdef STOPHIUM_NATIVE
        "--dump-dom", "--stophium-block",
#else
        "--remote-debugging-pipe",
#endif
        "--", target, static_cast<char*>(nullptr));
  std::perror("Cannot launch Stophium");
  _exit(EXIT_FAILURE);
}

int main(int argc, char** argv) {
  const std::string url = argc == 2 ? argv[1] : "";
  if (!url.starts_with("https://") && !url.starts_with("http://")) {
    std::fputs("Usage: stophium HTTP(S)-URL\n", stderr);
    return EXIT_FAILURE;
  }
#ifdef STOPHIUM_NATIVE
  Launch(url.c_str());
#else
  return Render(url);
#endif
}
