// screenbridge-hid: root helper that turns ScreenBridge's input commands into Karabiner
// virtual HID reports. macOS sees them as real hardware, so Universal Control forwards
// them to the iPad. Everything else (network, session, clipboard) lives in the app.
//
// Listens on a unix stream socket; only the logged-in console user may connect, one at a
// time, and only from ScreenBridge itself (code signature: identifier
// com.matiasvivancob.screenbridge, same team as this helper). Commands, one per line:
//   m <dx> <dy>        relative pointer move
//   b <1-5> <0|1>      button up/down
//   w <v> <h>          wheel ticks
//   k <usage> <0|1>    keyboard usage (page 7) up/down; 0xE0-0xE7 = modifiers
//   C <usage> <0|1>    consumer-page usage (media/volume keys) up/down
//   r                  release everything
// A disconnect releases everything.
#include <pqrs/karabiner/driverkit/virtual_hid_device_driver.hpp>
#include <pqrs/karabiner/driverkit/virtual_hid_device_service.hpp>
#include <Security/Security.h>
#include <mach/mach.h>
#include <mach/mach_time.h>
#include <mach/thread_policy.h>
#include <poll.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <string>

namespace hr = pqrs::karabiner::driverkit::virtual_hid_device_driver::hid_report;
using pqrs::karabiner::driverkit::virtual_hid_device_service::client;

static const char* sock_path = "/var/run/screenbridge-hid.sock";
static std::unique_ptr<client> c;
static hr::pointing_input pointer;
static hr::keyboard_input keyboard;
static hr::consumer_input consumer;

static int8_t clamp8(int v) { return v > 127 ? 127 : (v < -127 ? -127 : v); }

static void release_all() {
  pointer = {};
  keyboard = {};
  consumer = {};
  c->async_post_report(pointer);
  c->async_post_report(keyboard);
  c->async_post_report(consumer);
}

// Strict parse; false = malformed or out of range.
static bool valid(const std::string& s) {
  if (s == "r") return true;
  char op;
  int a, b, n = 0;
  if (sscanf(s.c_str(), "%c %d %d%n", &op, &a, &b, &n) != 3 || n != (int)s.size()) return false;
  switch (op) {
    case 'm': return abs(a) <= 10000 && abs(b) <= 10000;
    case 'b': return a >= 1 && a <= 5 && (b == 0 || b == 1);
    case 'w': return abs(a) <= 127 && abs(b) <= 127;
    case 'k': return a >= 0x04 && a <= 0xE7 && (b == 0 || b == 1);
    case 'C': return a >= 1 && a <= 0x2FF && (b == 0 || b == 1);
  }
  return false;
}

// Only call with valid() commands.
static void apply(const std::string& s) {
  int a = 0, b = 0;
  sscanf(s.c_str() + 1, "%d %d", &a, &b);
  switch (s[0]) {
    case 'm': {
      // Split into <=127 reports along the same direction.
      int steps = (std::max(abs(a), abs(b)) + 126) / 127, sx = 0, sy = 0;
      for (int i = 1; i <= steps; i++) {
        int x = a * i / steps, y = b * i / steps;
        pointer.x = clamp8(x - sx);
        pointer.y = clamp8(y - sy);
        c->async_post_report(pointer);
        sx = x;
        sy = y;
      }
      pointer.x = pointer.y = 0;
      break;
    }
    case 'b':
      b ? pointer.buttons.insert(a) : pointer.buttons.erase(a);
      c->async_post_report(pointer);
      break;
    case 'w':
      pointer.vertical_wheel = clamp8(a);
      pointer.horizontal_wheel = clamp8(b);
      c->async_post_report(pointer);
      pointer.vertical_wheel = pointer.horizontal_wheel = 0;
      break;
    case 'k':
      if (a >= 0xE0) {
        auto m = static_cast<hr::modifier>(1 << (a - 0xE0));
        b ? keyboard.modifiers.insert(m) : keyboard.modifiers.erase(m);
      } else {
        b ? keyboard.keys.insert(a) : keyboard.keys.erase(a);
      }
      c->async_post_report(keyboard);
      break;
    case 'C':
      b ? consumer.keys.insert(a) : consumer.keys.erase(a);
      c->async_post_report(consumer);
      break;
    case 'r':
      release_all();
      break;
  }
}

// Code requirement for the peer: ScreenBridge signed by this helper's own team. An ad-hoc
// signed helper has no team, so only the identifier is checked (logged once).
static SecRequirementRef peer_requirement() {
  std::string req = "identifier \"com.matiasvivancob.screenbridge\"";
  SecCodeRef self = nullptr;
  SecStaticCodeRef st = nullptr;
  CFDictionaryRef info = nullptr;
  if (SecCodeCopySelf(kSecCSDefaultFlags, &self) == errSecSuccess &&
      SecCodeCopyStaticCode(self, kSecCSDefaultFlags, &st) == errSecSuccess &&
      SecCodeCopySigningInformation(st, kSecCSSigningInformation, &info) == errSecSuccess) {
    auto team = (CFStringRef)CFDictionaryGetValue(info, kSecCodeInfoTeamIdentifier);
    char t[64];
    if (team && CFStringGetCString(team, t, sizeof(t), kCFStringEncodingUTF8))
      req += std::string(" and anchor apple generic and certificate leaf[subject.OU] = \"") + t + "\"";
  }
  if (info) CFRelease(info);
  if (st) CFRelease(st);
  if (self) CFRelease(self);
  if (req.find("anchor") == std::string::npos) std::cerr << "warning: helper has no team id; peer check is identifier-only\n";
  CFStringRef s = CFStringCreateWithCString(nullptr, req.c_str(), kCFStringEncodingUTF8);
  SecRequirementRef r = nullptr;
  if (SecRequirementCreateWithString(s, kSecCSDefaultFlags, &r) != errSecSuccess) r = nullptr;
  CFRelease(s);
  return r;
}

// True when the process on the other end of fd satisfies the requirement.
static bool signed_peer(int fd, SecRequirementRef req) {
  audit_token_t tok;
  socklen_t len = sizeof(tok);
  if (!req || getsockopt(fd, SOL_LOCAL, LOCAL_PEERTOKEN, &tok, &len) != 0) return false;
  CFDataRef d = CFDataCreate(nullptr, (const UInt8*)&tok, sizeof(tok));
  const void* k[] = {kSecGuestAttributeAudit};
  const void* v[] = {d};
  CFDictionaryRef attrs = CFDictionaryCreate(nullptr, k, v, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
  SecCodeRef code = nullptr;
  bool ok = SecCodeCopyGuestWithAttributes(nullptr, attrs, kSecCSDefaultFlags, &code) == errSecSuccess &&
            SecCodeCheckValidity(code, kSecCSDefaultFlags, req) == errSecSuccess;
  if (code) CFRelease(code);
  CFRelease(attrs);
  CFRelease(d);
  return ok;
}

// The user at the login window / console; root (0) when nobody is logged in.
static uid_t console_uid() {
  struct stat st;
  return stat("/dev/console", &st) == 0 ? st.st_uid : 0;
}

// Real-time priority for every thread here, the Karabiner client's included: each mouse move passes through them.
// macOS holds a daemon's threads at low priority (20) whatever QoS they ask for, so a busy Mac made the pointer
// stutter. The threads sleep between moves; macOS demotes a real-time thread that runs too long.
static void raise_priority() {
  mach_timebase_info_data_t tb;
  mach_timebase_info(&tb);
  auto ticks = [&](double ms) { return (uint32_t)(ms * 1e6 * tb.denom / tb.numer); };
  thread_time_constraint_policy_data_t policy{0, ticks(0.5), ticks(2), 1};
  thread_act_array_t threads = nullptr;
  mach_msg_type_number_t n = 0;
  kern_return_t r = task_threads(mach_task_self(), &threads, &n);
  for (mach_msg_type_number_t i = 0; r == KERN_SUCCESS && i < n; i++)
    r = thread_policy_set(threads[i], THREAD_TIME_CONSTRAINT_POLICY, (thread_policy_t)&policy, THREAD_TIME_CONSTRAINT_POLICY_COUNT);
  if (r != KERN_SUCCESS) std::cerr << "can't raise the priority: " << mach_error_string(r) << "\n";
  for (mach_msg_type_number_t i = 0; i < n; i++) mach_port_deallocate(mach_task_self(), threads[i]);
  if (threads) vm_deallocate(mach_task_self(), (vm_address_t)threads, n * sizeof(*threads));
}

int main() {
  setvbuf(stderr, nullptr, _IOLBF, 0);
  pqrs::dispatcher::extra::initialize_shared_dispatcher();
  c = std::make_unique<client>();
  c->connected.connect([] {
    std::cerr << "connected to vhidd\n";
    raise_priority();  // again on each connection: the client may have new threads
    // Apple vendor/product (as Karabiner-Elements uses): Universal Control ignores
    // keyboards with the default pqrs 0x16c0:0x27db ids.
    pqrs::karabiner::driverkit::virtual_hid_device_service::virtual_hid_keyboard_parameters p(
        pqrs::hid::vendor_id::value_t(0x05ac), pqrs::hid::product_id::value_t(0x0250), pqrs::hid::country_code::us);
    c->async_virtual_hid_keyboard_initialize(p);
    c->async_virtual_hid_pointing_initialize();
    release_all();  // after a driver restart: forget held keys/buttons
  });
  c->connect_failed.connect([](auto&& e) { std::cerr << "connect_failed " << e << "\n"; });
  c->error_occurred.connect([](auto&& e) { std::cerr << "error " << e << "\n"; });
  c->async_start();

  unlink(sock_path);
  int lfd = socket(AF_UNIX, SOCK_STREAM, 0);
  sockaddr_un ua{};
  ua.sun_family = AF_UNIX;
  strncpy(ua.sun_path, sock_path, sizeof(ua.sun_path) - 1);
  if (bind(lfd, (sockaddr*)&ua, sizeof(ua)) != 0 || listen(lfd, 2) != 0) {
    perror("bind");
    return 1;
  }
  // Anyone may connect; the peer uid check below decides who is served.
  chmod(sock_path, 0666);

  SecRequirementRef req = peer_requirement();
  raise_priority();
  int cfd = -1;
  std::string line;
  static char buf[16384];
  for (;;) {
    pollfd p[2] = {{lfd, POLLIN, 0}, {cfd, POLLIN, 0}};
    if (poll(p, cfd >= 0 ? 2 : 1, -1) <= 0) continue;
    if (p[0].revents & POLLIN) {
      int fd = accept(lfd, nullptr, nullptr);
      uid_t u = (uid_t)-1;
      gid_t g;
      if (fd >= 0 && (getpeereid(fd, &u, &g) != 0 || u == 0 || u != console_uid())) {
        std::cerr << "refused uid " << u << "\n";
        close(fd);
      } else if (fd >= 0 && !signed_peer(fd, req)) {
        std::cerr << "refused: peer is not ScreenBridge (code signature)\n";
        close(fd);
      } else if (fd >= 0) {
        if (cfd >= 0) close(cfd);
        cfd = fd;
        line.clear();
        int one = 1;
        setsockopt(cfd, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof(one));
        release_all();
        std::cerr << "app connected (uid " << u << ")\n";
      }
    }
    if (cfd >= 0 && (p[1].revents & (POLLIN | POLLHUP | POLLERR))) {
      ssize_t n = recv(cfd, buf, sizeof(buf), 0);
      // A burst of complete lines may exceed 4096; only an unterminated line that long is refused.
      if (n <= 0 || line.size() + (size_t)n > 4096 + sizeof(buf)) {
        std::cerr << "app disconnected\n";
        close(cfd);
        cfd = -1;
        release_all();
        continue;
      }
      line.append(buf, n);
      size_t pos;
      while ((pos = line.find('\n')) != std::string::npos) {
        std::string cmd = line.substr(0, pos);
        line.erase(0, pos + 1);
        if (valid(cmd)) apply(cmd);
      }
    }
  }
}
