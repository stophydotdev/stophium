#include <cstdio>
#include <cstdlib>
#include <string>

#ifdef STOPHIUM_NATIVE
#include <unistd.h>
#else
#include "page.h"
#endif

int main(int argc, char** argv) {
  const std::string url = argc == 2 ? argv[1] : "";
  if (!url.starts_with("https://") && !url.starts_with("http://")) {
    std::fputs("Usage: stophium HTTP(S)-URL\n", stderr);
    return EXIT_FAILURE;
  }
#ifdef STOPHIUM_NATIVE
  execl(STOPHIUM_BROWSER, STOPHIUM_BROWSER, "--headless", "--dump-dom", "--stophium-block",
        "--disable-background-networking", "--no-first-run", "--", url.c_str(),
        static_cast<char*>(nullptr));
  std::perror("Cannot launch Stophium");
  return EXIT_FAILURE;
#else
  return Render(url);
#endif
}
