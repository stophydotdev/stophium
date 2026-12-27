#ifndef STOPHIUM_SRC_FILE_H_
#define STOPHIUM_SRC_FILE_H_

#include <unistd.h>

#include <cerrno>
#include <string>
#include <system_error>
#include <utility>

class File {
 public:
  explicit File(int fd = -1) : fd_(fd) {}
  File(File&& other) noexcept : fd_(std::exchange(other.fd_, -1)) {}
  File& operator=(File&& other) noexcept {
    std::swap(fd_, other.fd_);
    return *this;
  }
  ~File() {
    if (fd_ >= 0) {
      close(fd_);
    }
  }
  int get() const { return fd_; }

 private:
  int fd_;
};

[[noreturn]] inline void Fail(const std::string& what) {
  throw std::system_error(errno, std::generic_category(), what);
}

inline int Check(int result, const std::string& what) {
  if (result < 0) {
    Fail(what);
  }
  return result;
}

#endif
