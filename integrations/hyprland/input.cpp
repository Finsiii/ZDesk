#include <algorithm>
#include <array>
#include <bit>
#include <bitset>
#include <charconv>
#include <chrono>
#include <cerrno>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <expected>
#include <filesystem>
#include <memory>
#include <optional>
#include <stdexcept>
#include <string>
#include <string_view>
#include <utility>

#include <linux/input-event-codes.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>
#include <wayland-server-core.h>

#include <hyprland/src/Compositor.hpp>
#include <hyprland/src/desktop/state/FocusState.hpp>
#include <hyprland/src/desktop/view/WLSurface.hpp>
#include <hyprland/src/devices/IKeyboard.hpp>
#include <hyprland/src/devices/IPointer.hpp>
#include <hyprland/src/managers/SeatManager.hpp>
#include <hyprland/src/managers/SessionLockManager.hpp>
#include <hyprland/src/managers/input/InputManager.hpp>
#include <hyprland/src/output/Monitor.hpp>
#include <hyprland/src/plugins/PluginAPI.hpp>
#include <hyprland/src/pointer/PointerManager.hpp>
#include <hyprland/src/protocols/InputCapture.hpp>
#include <hyprland/src/state/MonitorState.hpp>

namespace {

using Clock = std::chrono::steady_clock;
constexpr auto PairingWindow = std::chrono::seconds(3);
constexpr auto GeometryCheckMs = 100;
constexpr std::size_t HelloSize = 68;
constexpr std::size_t InputSize = 9;
constexpr std::array Buttons{BTN_LEFT, BTN_RIGHT, BTN_MIDDLE};

HANDLE pluginHandle = nullptr;

class Keyboard final : public IKeyboard {
  public:
    bool isVirtual() override { return true; }
    SP<Aquamarine::IKeyboard> aq() override { return {}; }

    void key(std::uint32_t code, bool down, std::uint32_t time) {
        if (!updatePressed(code, down))
            return;
        m_keyboardEvents.key.emit(SKeyEvent{
            .timeMs = time,
            .keycode = code,
            .state = down ? WL_KEYBOARD_KEY_STATE_PRESSED : WL_KEYBOARD_KEY_STATE_RELEASED,
        });
        if (m_xkbState)
            updateXkbStateWithKey(code + 8, down);
    }
};

class Mouse final : public IPointer {
  public:
    bool isVirtual() override { return true; }
    SP<Aquamarine::IPointer> aq() override { return {}; }
};

struct Region {
    PHLMONITORREF monitor;
    Vector2D position, size;
    float scale;

    bool contains(const Vector2D& point) const {
        const auto relative = point - position;
        return relative.x >= 0 && relative.y >= 0 && relative.x < size.x && relative.y < size.y;
    }
};

enum class Reply : std::uint8_t {
    Ready = 0,
    InvalidHello = 1,
    InvalidOutput = 2,
    MirrorDestination = 3,
    InputDenied = 4,
    SessionUnavailable = 5,
};

std::expected<Region, Reply> regionFor(std::string_view name) {
    for (const auto& monitor : State::monitorState()->allMonitors()) {
        if (monitor->m_name == name && monitor->isMirror())
            return std::unexpected(Reply::MirrorDestination);
    }
    const auto& monitors = State::monitorState()->monitors();
    for (const auto& monitor : monitors) {
        if (monitor->m_name == name && monitor->m_enabled && monitor->m_dpmsStatus &&
            !monitor->isMirror() &&
            monitor->m_transform == WL_OUTPUT_TRANSFORM_NORMAL &&
            std::isfinite(monitor->m_position.x) && std::isfinite(monitor->m_position.y) &&
            std::isfinite(monitor->m_size.x) && std::isfinite(monitor->m_size.y) &&
            monitor->m_size.x >= 2 && monitor->m_size.y >= 2) {
            const auto end = monitor->m_position + monitor->m_size;
            for (const auto& other : monitors) {
                if (other == monitor || !other->m_enabled || other->isMirror())
                    continue;
                const auto otherEnd = other->m_position + other->m_size;
                if (monitor->m_position.x < otherEnd.x && other->m_position.x < end.x &&
                    monitor->m_position.y < otherEnd.y && other->m_position.y < end.y)
                    return std::unexpected(Reply::InvalidOutput);
            }
            return Region{monitor, monitor->m_position, monitor->m_size, monitor->m_scale};
        }
    }
    return std::unexpected(Reply::InvalidOutput);
}

bool sessionAvailable() {
    return g_pCompositor && g_pCompositor->m_sessionActive && !g_pCompositor->m_isShuttingDown &&
           g_pSessionLockManager && !g_pSessionLockManager->isSessionLocked() &&
           PROTO::inputCapture && !PROTO::inputCapture->isCaptured();
}

std::uint32_t timestamp() {
    return static_cast<std::uint32_t>(Time::millis(Time::steadyNow()));
}

std::int32_t readI32(const std::uint8_t* bytes) {
    const auto n = std::uint32_t{bytes[0]} | (std::uint32_t{bytes[1]} << 8) |
                   (std::uint32_t{bytes[2]} << 16) | (std::uint32_t{bytes[3]} << 24);
    return std::bit_cast<std::int32_t>(n);
}

bool inRange(int number, int minimum, int maximum) {
    return number >= minimum && number <= maximum;
}

bool monitorCharacter(std::uint8_t c) {
    return inRange(c, 'a', 'z') || inRange(c, 'A', 'Z') || inRange(c, '0', '9') ||
           c == '.' || c == '_' || c == '-';
}

void releaseSource(wl_event_source*& source) {
    if (source)
        wl_event_source_remove(std::exchange(source, nullptr));
}

class InputBridge {
  public:
    ~InputBridge() {
        lockListener.reset();
        layoutListener.reset();
        removeListener.reset();
        exitListener.reset();
        releaseSource(timer);
        releaseSource(listenerSource);
        disconnect();
        if (listener >= 0)
            close(listener);
        if (bound) {
            struct stat current {};
            if (lstat(path.c_str(), &current) == 0 && current.st_dev == socketId.st_dev &&
                current.st_ino == socketId.st_ino)
                unlink(path.c_str());
        }
    }

    bool start() {
        const auto* runtime = std::getenv("XDG_RUNTIME_DIR");
        const auto* signature = std::getenv("HYPRLAND_INSTANCE_SIGNATURE");
        if (!runtime || !signature || !runtime[0] || !signature[0] ||
            !std::ranges::all_of(std::string_view(signature), monitorCharacter))
            return false;

        const auto directory = std::filesystem::path(runtime) / "hypr" / signature;
        struct stat directoryInfo {};
        if (!directory.is_absolute() || stat(directory.c_str(), &directoryInfo) != 0 ||
            !S_ISDIR(directoryInfo.st_mode) || directoryInfo.st_uid != geteuid() ||
            (directoryInfo.st_mode & (S_IRWXG | S_IRWXO)) != 0)
            return false;

        path = directory / "zdesk-input.sock";
        sockaddr_un address{};
        address.sun_family = AF_UNIX;
        const auto addressText = path.string();
        if (addressText.size() >= sizeof(address.sun_path))
            return false;
        std::memcpy(address.sun_path, addressText.c_str(), addressText.size() + 1);

        listener = socket(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
        if (listener < 0 || bind(listener, reinterpret_cast<const sockaddr*>(&address), sizeof(address)) != 0)
            return false;
        bound = lstat(path.c_str(), &socketId) == 0;
        if (!bound || chmod(path.c_str(), S_IRUSR | S_IWUSR) != 0 || listen(listener, 4) != 0)
            return false;

        auto* loop = g_pCompositor->m_wlEventLoop;
        listenerSource = wl_event_loop_add_fd(loop, listener, WL_EVENT_READABLE, acceptReady, this);
        timer = wl_event_loop_add_timer(loop, timerReady, this);
        if (!listenerSource || !timer)
            return false;

        lockListener = g_pSessionLockManager->m_events.lock.listen([this] { stop(); });
        layoutListener = Event::bus()->m_events.monitor.layoutChanged.listen([this] { checkGeometry(); });
        removeListener = Event::bus()->m_events.monitor.preRemoved.listen([this](const auto& monitor) {
            if (region && region->monitor.lock() == monitor)
                stop();
        });
        exitListener = Event::bus()->m_events.exit.listen([this] { stop(); });
        return true;
    }

    bool arm(std::string_view arg) {
        if (client >= 0 || !sessionAvailable() || (armedPid != 0 && Clock::now() < deadline))
            return false;
        pid_t pid = 0;
        const auto* end = arg.data() + arg.size();
        const auto parsed = std::from_chars(arg.data(), end, pid);
        if (parsed.ec != std::errc() || parsed.ptr != end || pid <= 1)
            return false;
        armedPid = pid;
        deadline = Clock::now() + PairingWindow;
        scheduleCheck();
        return true;
    }

    void stop() {
        armedPid = 0;
        disconnect();
    }

  private:
    static int acceptReady(int, std::uint32_t, void* data) {
        static_cast<InputBridge*>(data)->acceptClient();
        return 0;
    }

    static int clientReady(int, std::uint32_t flags, void* data) {
        auto& bridge = *static_cast<InputBridge*>(data);
        if ((flags & (WL_EVENT_HANGUP | WL_EVENT_ERROR)) != 0 || !bridge.consume())
            bridge.disconnect();
        return 0;
    }

    static int timerReady(void* data) {
        auto& bridge = *static_cast<InputBridge*>(data);
        if (!sessionAvailable() || (!bridge.region && Clock::now() >= bridge.deadline))
            bridge.stop();
        bridge.checkGeometry();
        bridge.scheduleCheck();
        return 0;
    }

    void scheduleCheck() {
        if (armedPid != 0 || client >= 0)
            wl_event_source_timer_update(timer, GeometryCheckMs);
    }

    void acceptClient() {
        for (int count = 0; count < 8; ++count) {
            const auto fd = accept4(listener, nullptr, nullptr, SOCK_NONBLOCK | SOCK_CLOEXEC);
            if (fd < 0)
                return;
            struct ucred credentials {};
            socklen_t size = sizeof(credentials);
            if (client < 0 && armedPid != 0 && sessionAvailable() && Clock::now() < deadline &&
                getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &credentials, &size) == 0 &&
                size == sizeof(credentials) && credentials.uid == geteuid() && credentials.pid == armedPid) {
                armedPid = 0;
                client = fd;
                clientSource = wl_event_loop_add_fd(g_pCompositor->m_wlEventLoop, client, WL_EVENT_READABLE,
                                                    clientReady, this);
                if (!clientSource)
                    disconnect();
                return;
            }
            close(fd);
        }
    }

    bool consume() {
        for (int count = 0; count < 32; ++count) {
            if (!sessionAvailable()) {
                if (!region)
                    respond(Reply::SessionUnavailable);
                return false;
            }
            const std::size_t needed = region ? InputSize : HelloSize;
            const auto got = recv(client, buffer.data() + buffered, needed - buffered, MSG_DONTWAIT);
            if (got < 0)
                return errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR;
            if (got == 0)
                return false;
            buffered += static_cast<std::size_t>(got);
            if (buffered != needed)
                continue;
            buffered = 0;
            if (region ? !apply() : !openSession())
                return false;
        }
        return true;
    }

    bool openSession() {
        if (Clock::now() >= deadline || !std::equal(buffer.begin(), buffer.begin() + 4, "ZDI1"))
            return reject(Reply::InvalidHello);
        const auto begin = buffer.begin() + 4;
        const auto end = std::find(begin, buffer.end(), 0);
        if (end == begin || end == buffer.end() ||
            !std::all_of(begin, end, monitorCharacter) ||
            !std::all_of(end, buffer.end(), [](auto c) { return c == 0; }))
            return reject(Reply::InvalidHello);
        const std::string_view name{reinterpret_cast<const char*>(&*begin), static_cast<std::size_t>(end - begin)};
        const auto selected = regionFor(name);
        if (!selected)
            return reject(selected.error());

        keyboard = makeShared<Keyboard>();
        keyboard->m_self = keyboard;
        keyboard->m_deviceName = "zdesk-remote-keyboard";
        g_pInputManager->newKeyboard(keyboard);
        if (!keyboard->m_allowed || !keyboard->m_enabled || !keyboard->m_xkbState)
            return reject(Reply::InputDenied);

        mouse = makeShared<Mouse>();
        mouse->m_self = mouse;
        mouse->m_deviceName = "zdesk-remote-pointer";
        g_pInputManager->newMouse(mouse);
        g_pInputManager->updateCapabilities();
        if (!mouse->m_connected)
            return reject(Reply::InputDenied);

        region = *selected;
        inputWindow = Clock::now();
        inputRecords = 0;
        if (!respond(Reply::Ready))
            return false;
        HyprlandAPI::addNotification(pluginHandle, "ZDesk remote control started", CHyprColor{0.3, 0.8, 0.6, 1.0}, 4500);
        active = true;
        return true;
    }

    bool respond(Reply reply) const {
        const auto code = static_cast<std::uint8_t>(reply);
        return send(client, &code, 1, MSG_NOSIGNAL) == 1;
    }

    bool reject(Reply reply) const {
        respond(reply);
        return false;
    }

    bool validRegion() const {
        if (!region || !sessionAvailable())
            return false;
        const auto monitor = region->monitor.lock();
        if (!monitor)
            return false;
        const auto current = regionFor(monitor->m_name);
        return current && current->monitor.lock() == monitor && current->position == region->position &&
               current->size == region->size && current->scale == region->scale;
    }

    void checkGeometry() {
        if (region && !validRegion())
            stop();
    }

    bool surfaceInRegion(const SP<CWLSurfaceResource>& resource) const {
        if (!resource)
            return false;
        const auto surface = Desktop::View::CWLSurface::fromResource(resource);
        const auto box = surface ? surface->getSurfaceBoxGlobal() : std::nullopt;
        return box && region->contains(box->pos() + box->size() / 2);
    }

    bool pointerInRegion() const {
        return region->contains(Pointer::mgr()->position()) &&
               surfaceInRegion(g_pSeatManager->m_state.pointerFocus.lock());
    }

    void moveTo(Vector2D position, bool relative) {
        const bool scoped = pointerInRegion();
        if (g_pInputManager->isConstrained() || (!scoped && g_pInputManager->hasHeldButtons()))
            return;
        position.x = std::clamp(position.x, region->position.x, region->position.x + region->size.x - 1);
        position.y = std::clamp(position.y, region->position.y, region->position.y + region->size.y - 1);
        if (scoped && relative) {
            const auto delta = position - Pointer::mgr()->position();
            g_pInputManager->onMouseMoved(IPointer::SMotionEvent{
                .timeMs = timestamp(), .delta = delta, .unaccel = delta, .mouse = false, .device = mouse,
            });
        } else {
            Pointer::mgr()->warpTo(position);
            g_pInputManager->simulateMouseMovement();
        }
        g_pInputManager->onPointerFrame();
    }

    void button(std::size_t number, bool down) {
        if (heldButtons[number] == down)
            return;
        heldButtons[number] = down;
        g_pInputManager->onMouseButton(IPointer::SButtonEvent{
            .timeMs = timestamp(),
            .button = static_cast<std::uint32_t>(Buttons[number]),
            .state = down ? WL_POINTER_BUTTON_STATE_PRESSED : WL_POINTER_BUTTON_STATE_RELEASED,
        }, mouse);
    }

    void scroll(wl_pointer_axis axis, int steps) {
        if (steps == 0)
            return;
        g_pInputManager->onMouseWheel(IPointer::SAxisEvent{
            .timeMs = timestamp(),
            .axis = axis,
            .delta = 15.0 * steps,
            .deltaDiscrete = 120 * steps,
        }, mouse);
    }

    bool apply() {
        if (!validRegion() || !keyboard->m_allowed || !keyboard->m_enabled || !mouse->m_connected)
            return false;
        const auto now = Clock::now();
        if (now - inputWindow >= std::chrono::seconds(1)) {
            inputWindow = now;
            inputRecords = 0;
        }
        if (++inputRecords > 512)
            return false;
        const auto a = readI32(buffer.data() + 1);
        const auto b = readI32(buffer.data() + 5);
        switch (buffer.front()) {
            case 1:
                if (!inRange(a, 0, 65535) || !inRange(b, 0, 65535)) return false;
                moveTo(region->position + Vector2D{(region->size.x - 1) * a / 65535.0,
                                                    (region->size.y - 1) * b / 65535.0}, false);
                return true;
            case 2:
                if (!inRange(a, -2048, 2048) || !inRange(b, -2048, 2048)) return false;
                moveTo(Pointer::mgr()->position() + Vector2D{a, b}, true);
                return true;
            case 3:
                if (!inRange(a, 1, Buttons.size()) || !inRange(b, 0, 1)) return false;
                if (b == 0 || (pointerInRegion() && g_pInputManager->getClickMode() == CLICKMODE_DEFAULT &&
                               (heldButtons.any() || !g_pInputManager->hasHeldButtons())))
                    button(static_cast<std::size_t>(a - 1), b != 0);
                return true;
            case 4:
                if (!inRange(a, -8, 8) || !inRange(b, -8, 8)) return false;
                if (pointerInRegion()) {
                    scroll(WL_POINTER_AXIS_HORIZONTAL_SCROLL, a);
                    scroll(WL_POINTER_AXIS_VERTICAL_SCROLL, b);
                    g_pInputManager->onPointerFrame();
                }
                return true;
            case 5:
                if (!inRange(a, 1, 255) || !inRange(b, 0, 1)) return false;
                if (b == 0 || surfaceInRegion(Desktop::focusState()->surface())) {
                    heldKeys[a] = b != 0;
                    keyboard->key(a, b != 0, timestamp());
                }
                return true;
            case 6:
                if (a != 0 || b != 0) return false;
                releaseInput();
                return true;
            default:
                return false;
        }
    }

    void releaseInput() {
        if (keyboard) {
            const auto time = timestamp();
            for (std::size_t code = 1; code < heldKeys.size(); ++code)
                if (heldKeys[code])
                    keyboard->key(code, false, time);
            heldKeys.reset();
        }
        if (mouse) {
            for (std::size_t index = 0; index < Buttons.size(); ++index)
                if (heldButtons[index])
                    button(index, false);
        }
    }

    void disconnect() {
        releaseSource(clientSource);
        if (client >= 0)
            close(std::exchange(client, -1));
        buffered = 0;
        region.reset();
        releaseInput();
        if (mouse) {
            if (mouse->m_connected) {
                Pointer::mgr()->detachPointer(mouse);
                mouse->m_connected = false;
            }
            g_pInputManager->destroyPointer(mouse);
            mouse.reset();
        }
        if (keyboard) {
            g_pInputManager->destroyKeyboard(keyboard);
            keyboard.reset();
        }
        if (g_pInputManager)
            g_pInputManager->updateCapabilities();
        if (std::exchange(active, false))
            HyprlandAPI::addNotification(pluginHandle, "ZDesk remote control ended", CHyprColor{0.6, 0.7, 0.8, 1.0}, 3500);
    }

    std::filesystem::path path;
    struct stat socketId {};
    bool bound = false, active = false;
    int listener = -1, client = -1;
    wl_event_source *listenerSource = nullptr, *clientSource = nullptr, *timer = nullptr;
    pid_t armedPid = 0;
    Clock::time_point deadline, inputWindow;
    unsigned int inputRecords = 0;
    std::array<std::uint8_t, HelloSize> buffer{};
    std::size_t buffered = 0;
    std::optional<Region> region;
    SP<Keyboard> keyboard;
    SP<Mouse> mouse;
    std::bitset<256> heldKeys;
    std::bitset<Buttons.size()> heldButtons;
    CHyprSignalListener lockListener, layoutListener, removeListener, exitListener;
};

std::unique_ptr<InputBridge> bridge;

} // namespace

APICALL EXPORT std::string PLUGIN_API_VERSION() { return HYPRLAND_API_VERSION; }

APICALL EXPORT PLUGIN_DESCRIPTION_INFO PLUGIN_INIT(HANDLE handle) {
    if (std::string_view(__hyprland_api_get_hash()) != __hyprland_api_get_client_hash())
        throw std::runtime_error("ZDesk input plugin does not match the running Hyprland ABI");
    pluginHandle = handle;
    auto input = std::make_unique<InputBridge>();
    if (!input->start())
        throw std::runtime_error("Could not start the ZDesk input socket");
    if (!HyprlandAPI::addDispatcherV2(handle, "zdesk-arm", [](std::string arg) -> SDispatchResult {
            if (bridge && bridge->arm(arg))
                return {};
            return {.success = false, .error = "ZDesk input cannot be armed"};
        }) ||
        !HyprlandAPI::addDispatcherV2(handle, "zdesk-stop", [](std::string) -> SDispatchResult {
            if (bridge)
                bridge->stop();
            return {};
        }))
        throw std::runtime_error("Could not register the ZDesk local input dispatchers");
    bridge = std::move(input);
    return {"zdesk-input", "Authorized, monitor-scoped remote input for ZDesk", "ZDesk", "0.1"};
}

APICALL EXPORT void PLUGIN_EXIT() {
    bridge.reset();
}
