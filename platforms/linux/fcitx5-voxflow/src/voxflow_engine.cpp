#include "voxflow_engine.hpp"
#include "ipc_json.hpp"
#include "voxflow.h"

#include <algorithm>
#include <cerrno>
#include <cstdlib>
#include <cstring>
#include <ctime>

#include <fcntl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

#include <fcitx-utils/capabilityflags.h>
#include <fcitx-utils/keysym.h>
#include <fcitx-utils/textformatflags.h>
#include <fcitx/inputpanel.h>
#include <fcitx/surroundingtext.h>
#include <fcitx/text.h>

namespace voxflow {

namespace {
constexpr uint64_t kUndoWindowMs = 4000;
constexpr uint64_t kLexiconWatchWindowMs = 15000;
}

VoxFlowEngine::VoxFlowEngine(fcitx::Instance *instance) : instance_(instance) {
    if (const char *trig_env = std::getenv("VOXFLOW_TRIGGER_KEY")) {
        if (trig_env[0] != '\0') {
            custom_trigger_key_ = fcitx::Key(trig_env);
        }
    }
    if (const char *ralt_env = std::getenv("VOXFLOW_FCITX5_GLOBAL_RALT")) {
        global_ralt_enabled_ = (std::strcmp(ralt_env, "1") == 0 || std::strcmp(ralt_env, "true") == 0);
    }

    if (instance_) {
        surrounding_watch_ = instance_->watchEvent(
            fcitx::EventType::InputContextSurroundingTextUpdated,
            fcitx::EventWatcherPhase::PostInputMethod,
            [this](fcitx::Event &event) {
                auto &ic_event = static_cast<fcitx::InputContextEvent &>(event);
                onSurroundingTextUpdated(ic_event.inputContext());
            }
        );
        focus_in_watch_ = instance_->watchEvent(
            fcitx::EventType::InputContextFocusIn,
            fcitx::EventWatcherPhase::PostInputMethod,
            [this](fcitx::Event &event) {
                auto &ic_event = static_cast<fcitx::InputContextEvent &>(event);
                if (auto *ic = ic_event.inputContext()) {
                    active_ic_ = ic->watch();
                    (void)sendJsonLine("{\"op\":\"focus_in\"}");
                }
            }
        );
        focus_out_watch_ = instance_->watchEvent(
            fcitx::EventType::InputContextFocusOut,
            fcitx::EventWatcherPhase::PostInputMethod,
            [this](fcitx::Event &event) {
                auto &ic_event = static_cast<fcitx::InputContextEvent &>(event);
                auto *ic = ic_event.inputContext();
                if (ic && active_ic_.get() == ic) {
                    clearClientPreedit(ic);
                    active_ic_.unwatch();
                    (void)sendJsonLine("{\"op\":\"focus_out\"}");
                }
            }
        );
        global_key_watch_ = instance_->watchEvent(
            fcitx::EventType::InputContextKeyEvent,
            fcitx::EventWatcherPhase::PreInputMethod,
            [this](fcitx::Event &event) {
                auto &key_event = static_cast<fcitx::KeyEvent &>(event);
                onGlobalKeyEvent(key_event);
            }
        );
    }

    (void)ensureConnected();
}

VoxFlowEngine::~VoxFlowEngine() {
    disconnectSocket();
}

std::vector<fcitx::InputMethodEntry> VoxFlowEngine::listInputMethods() {
    std::vector<fcitx::InputMethodEntry> entries;
    fcitx::InputMethodEntry entry("voxflow", "VoxFlow", "*", "voxflow");
    entry.setNativeName("VoxFlow Voice")
        .setIcon("audio-input-microphone")
        .setLabel("VF")
        .setConfigurable(false);
    entries.push_back(std::move(entry));
    return entries;
}

uint64_t VoxFlowEngine::monotonicMillis() {
    struct timespec ts {};
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return static_cast<uint64_t>(ts.tv_sec) * 1000ull +
           static_cast<uint64_t>(ts.tv_nsec / 1000000L);
}

std::string VoxFlowEngine::resolveSocketPath() {
    if (const char *override_sock = std::getenv("VOXFLOW_SOCKET")) {
        if (override_sock[0] != '\0') {
            return std::string(override_sock);
        }
    }
    if (const char *xdg_rt = std::getenv("XDG_RUNTIME_DIR")) {
        struct stat st {};
        if (xdg_rt[0] != '\0' && ::stat(xdg_rt, &st) == 0 && S_ISDIR(st.st_mode)) {
            return std::string(xdg_rt) + "/voxflow.sock";
        }
    }
    return "/tmp/voxflow-" + std::to_string(static_cast<unsigned int>(::geteuid())) + ".sock";
}

bool VoxFlowEngine::ensureConnected() {
    if (sock_fd_ >= 0) {
        return true;
    }

    const std::string sock_path = resolveSocketPath();
    if (sock_path.size() >= sizeof(sockaddr_un::sun_path)) {
        return false;
    }

    int fd = ::socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    if (fd < 0) {
        return false;
    }

    struct sockaddr_un addr {};
    addr.sun_family = AF_UNIX;
    std::memcpy(addr.sun_path, sock_path.data(), sock_path.size());
    addr.sun_path[sock_path.size()] = '\0';

    if (::connect(fd, reinterpret_cast<const struct sockaddr *>(&addr), sizeof(addr)) < 0) {
        if (errno != EINPROGRESS) {
            ::close(fd);
            return false;
        }
    }

    sock_fd_ = fd;
    read_buffer_.clear();

    if (instance_) {
        io_watch_ = instance_->eventLoop().addIOEvent(
            sock_fd_,
            fcitx::IOEventFlags{fcitx::IOEventFlag::In, fcitx::IOEventFlag::Err, fcitx::IOEventFlag::Hup},
            [this](fcitx::EventSourceIO *, int, fcitx::IOEventFlags flags) {
                onSocketReadable(flags);
                return true;
            }
        );
    }

    std::string hello =
        "{\"op\":\"hello\",\"client_kind\":\"fcitx5\",\"client_id\":\"fcitx5-voxflow\",\"pid\":" +
        std::to_string(static_cast<unsigned int>(::getpid())) + "}";
    return sendJsonLine(hello);
}

void VoxFlowEngine::disconnectSocket() {
    io_watch_.reset();
    if (sock_fd_ >= 0) {
        ::close(sock_fd_);
        sock_fd_ = -1;
    }
    read_buffer_.clear();
    trigger_held_ = false;
    ui_phase_ = UiPhase::Idle;
}

bool VoxFlowEngine::sendJsonLine(std::string_view json_line) {
    if (sock_fd_ < 0 && !ensureConnected()) {
        return false;
    }

    std::string framed;
    framed.reserve(json_line.size() + 1);
    framed.append(json_line);
    framed.push_back('\n');

    const char *ptr = framed.data();
    size_t remaining = framed.size();
    while (remaining > 0) {
        ssize_t written = ::send(sock_fd_, ptr, remaining, MSG_NOSIGNAL);
        if (written > 0) {
            ptr += written;
            remaining -= static_cast<size_t>(written);
            continue;
        }
        if (written < 0 && errno == EINTR) {
            continue;
        }
        disconnectSocket();
        return false;
    }
    return true;
}

void VoxFlowEngine::onSocketReadable(fcitx::IOEventFlags flags) {
    if (sock_fd_ < 0) {
        return;
    }

    char buf[4096];
    for (;;) {
        ssize_t n = ::recv(sock_fd_, buf, sizeof(buf), 0);
        if (n > 0) {
            read_buffer_.append(buf, static_cast<size_t>(n));
            for (;;) {
                size_t nl = read_buffer_.find('\n');
                if (nl == std::string::npos) {
                    break;
                }
                std::string line = read_buffer_.substr(0, nl);
                read_buffer_.erase(0, nl + 1);
                if (!line.empty() && line.back() == '\r') {
                    line.pop_back();
                }
                if (!line.empty()) {
                    handleDaemonEventLine(line);
                }
            }
            continue;
        }
        if (n == 0) {
            if (auto *ic = active_ic_.get()) {
                clearClientPreedit(ic);
            }
            disconnectSocket();
            return;
        }
        if (errno == EINTR) {
            continue;
        }
        if (errno == EAGAIN || errno == EWOULDBLOCK) {
            break;
        }
        disconnectSocket();
        return;
    }

    if (flags.test(fcitx::IOEventFlag::Err) || flags.test(fcitx::IOEventFlag::Hup)) {
        if (auto *ic = active_ic_.get()) {
            clearClientPreedit(ic);
        }
        disconnectSocket();
    }
}

void VoxFlowEngine::clearClientPreedit(fcitx::InputContext *ic) {
    if (!ic) {
        return;
    }
    ic->inputPanel().reset();
    ic->updatePreedit();
}

void VoxFlowEngine::handleDaemonEventLine(std::string_view line) {
    auto ev_opt = json::extract_string(line, "event");
    if (!ev_opt) {
        return;
    }
    const std::string &ev = *ev_opt;
    fcitx::InputContext *ic = active_ic_.get();

    if (ev == "set_preedit") {
        if (!ic) {
            return;
        }
        std::string text = json::extract_string(line, "text").value_or("");
        if (text.empty()) {
            clearClientPreedit(ic);
            return;
        }
        fcitx::Text preedit;
        preedit.append(text, fcitx::TextFormatFlag::Underline);
        preedit.setCursor(static_cast<int>(text.size()));
        ic->inputPanel().setClientPreedit(preedit);
        ic->updatePreedit();
        return;
    }

    if (ev == "clear_preedit") {
        clearClientPreedit(ic);
        return;
    }

    if (ev == "commit_text") {
        ui_phase_ = UiPhase::Idle;
        if (!ic) {
            return;
        }
        std::string text = json::extract_string(line, "text").value_or("");
        clearClientPreedit(ic);
        if (!text.empty()) {
            ic->commitString(text);
            const uint64_t now = monotonicMillis();
            last_commit_ms_ = now;
            undo_stages_remaining_ = 2;
            watch_until_ms_ = now + kLexiconWatchWindowMs;
            watch_is_secure_ = active_is_secure_;
            last_observed_surrounding_.clear();
        }
        return;
    }

    if (ev == "replace_commit") {
        if (!ic) {
            return;
        }
        uint64_t del_chars = json::extract_u64(line, "delete_chars").value_or(0);
        std::string new_text = json::extract_string(line, "new_text").value_or("");
        if (del_chars > 0) {
            ic->deleteSurroundingText(
                -static_cast<int>(del_chars),
                static_cast<unsigned int>(del_chars)
            );
        }
        if (!new_text.empty()) {
            ic->commitString(new_text);
        }
        return;
    }

    if (ev == "hud_snapshot") {
        bool visible = json::extract_bool(line, "visible").value_or(false);
        if (!visible) {
            ui_phase_ = UiPhase::Idle;
            return;
        }
        std::string signal = json::extract_string(line, "signal").value_or("");
        if (signal == "PolishingCerulean") {
            ui_phase_ = UiPhase::Polishing;
        } else if (signal == "LatchedAmber") {
            ui_phase_ = UiPhase::Latched;
        } else {
            ui_phase_ = UiPhase::Capturing;
        }
    }
}

bool VoxFlowEngine::isTriggerKey(const fcitx::KeyEvent &keyEvent, bool allow_ralt_default) const {
    const fcitx::KeySym orig_sym = keyEvent.origKey().sym();
    const fcitx::KeySym norm_sym = keyEvent.key().sym();

    if (custom_trigger_key_.isValid()) {
        if (keyEvent.key().check(custom_trigger_key_) ||
            keyEvent.origKey().check(custom_trigger_key_) ||
            (keyEvent.isRelease() && keyEvent.key().isReleaseOfModifier(custom_trigger_key_))) {
            return true;
        }
    }

    if (orig_sym == FcitxKey_F14 || norm_sym == FcitxKey_F14) {
        return true;
    }

    /* Physical Right Alt maps to Alt_R on US layouts and ISO_Level3_Shift (AltGr) on international XKB layouts. */
    if (allow_ralt_default &&
        (orig_sym == FcitxKey_Alt_R || orig_sym == FcitxKey_ISO_Level3_Shift ||
         norm_sym == FcitxKey_Alt_R || norm_sym == FcitxKey_ISO_Level3_Shift)) {
        return true;
    }

    return false;
}

void VoxFlowEngine::onGlobalKeyEvent(fcitx::KeyEvent &keyEvent) {
    fcitx::InputContext *ic = keyEvent.inputContext();
    if (!ic || keyEvent.filtered()) {
        return;
    }
    if (instance_) {
        const std::string current_im = instance_->inputMethod(ic);
        if (current_im == "voxflow") {
            return;
        }
    }
    (void)handleSessionKeyEvent(ic, keyEvent, global_ralt_enabled_);
}

void VoxFlowEngine::keyEvent(const fcitx::InputMethodEntry &entry, fcitx::KeyEvent &keyEvent) {
    FCITX_UNUSED(entry);
    fcitx::InputContext *ic = keyEvent.inputContext();
    if (!ic) {
        return;
    }
    (void)handleSessionKeyEvent(ic, keyEvent, true);
}

bool VoxFlowEngine::handleSessionKeyEvent(
    fcitx::InputContext *ic,
    fcitx::KeyEvent &keyEvent,
    bool allow_ralt_default
) {
    const uint64_t now_ms = monotonicMillis();

    if (isTriggerKey(keyEvent, allow_ralt_default)) {
        if (!keyEvent.isRelease()) {
            if (trigger_held_) {
                keyEvent.filterAndAccept();
                return true;
            }
            trigger_held_ = true;
            active_ic_ = ic->watch();

            const fcitx::CapabilityFlags caps = ic->capabilityFlags();
            const bool is_password = caps.test(fcitx::CapabilityFlag::Password) ||
                                     caps.test(fcitx::CapabilityFlag::Sensitive);
            const bool is_terminal = caps.test(fcitx::CapabilityFlag::Terminal);
            const bool is_email = caps.test(fcitx::CapabilityFlag::Email);
            const bool supports_preedit = caps.test(fcitx::CapabilityFlag::Preedit) &&
                                          ic->isPreeditEnabled();
            active_is_secure_ = is_password;

            std::string cursor_before;
            std::string cursor_after;
            std::string selected_text;

            const fcitx::SurroundingText &surr = ic->surroundingText();
            if (surr.isValid() && !is_password) {
                const std::string &full = surr.text();
                const unsigned int cur = surr.cursor();
                const unsigned int anc = surr.anchor();
                const unsigned int lo = std::min(cur, anc);
                const unsigned int hi = std::max(cur, anc);
                const size_t lo_b = json::utf8_char_to_byte_offset(full, lo);
                const size_t hi_b = json::utf8_char_to_byte_offset(full, hi);
                cursor_before = full.substr(0, lo_b);
                cursor_after = full.substr(hi_b);
                if (hi_b > lo_b) {
                    selected_text = full.substr(lo_b, hi_b - lo_b);
                }
            }

            const std::string prog = ic->program();
            std::string payload = "{\"op\":\"trigger_down\",\"timestamp_ms\":" +
                                  std::to_string(now_ms) +
                                  ",\"context\":{\"app_name\":\"" + json::escape(prog) +
                                  "\",\"app_id\":\"" + json::escape(prog) +
                                  "\",\"cursor_before\":\"" + json::escape(cursor_before) +
                                  "\",\"cursor_after\":\"" + json::escape(cursor_after) +
                                  "\",\"selected_text\":" +
                                  (selected_text.empty() ? "null" : ("\"" + json::escape(selected_text) + "\"")) +
                                  ",\"is_password\":" + (is_password ? "true" : "false") +
                                  ",\"is_terminal\":" + (is_terminal ? "true" : "false") +
                                  ",\"is_email\":" + (is_email ? "true" : "false") +
                                  ",\"supports_preedit\":" + (supports_preedit ? "true" : "false") +
                                  ",\"fcitx_capability_flags\":" +
                                  std::to_string(static_cast<uint64_t>(caps)) +
                                  "}}";
            if (sendJsonLine(payload)) {
                ui_phase_ = UiPhase::Capturing;
                keyEvent.filterAndAccept();
                return true;
            }
            trigger_held_ = false;
            return false;
        }

        trigger_held_ = false;
        std::string payload =
            "{\"op\":\"trigger_up\",\"timestamp_ms\":" + std::to_string(now_ms) + "}";
        if (sendJsonLine(payload)) {
            keyEvent.filterAndAccept();
            return true;
        }
        return false;
    }

    if (keyEvent.isRelease()) {
        return false;
    }

    if (keyEvent.key().check(FcitxKey_Escape) &&
        (ui_phase_ != UiPhase::Idle || !ic->inputPanel().empty())) {
        trigger_held_ = false;
        ui_phase_ = UiPhase::Idle;
        clearClientPreedit(ic);
        std::string payload =
            "{\"op\":\"cancel\",\"timestamp_ms\":" + std::to_string(now_ms) + "}";
        (void)sendJsonLine(payload);
        keyEvent.filterAndAccept();
        return true;
    }

    if ((keyEvent.key().check(FcitxKey_Return) || keyEvent.key().check(FcitxKey_KP_Enter)) &&
        ui_phase_ == UiPhase::Latched) {
        std::string payload =
            "{\"op\":\"enter\",\"timestamp_ms\":" + std::to_string(now_ms) + "}";
        if (sendJsonLine(payload)) {
            keyEvent.filterAndAccept();
            return true;
        }
        return false;
    }

    if (keyEvent.key().check(FcitxKey_z, fcitx::KeyState::Ctrl) &&
        undo_stages_remaining_ > 0 &&
        now_ms >= last_commit_ms_ &&
        (now_ms - last_commit_ms_) <= kUndoWindowMs) {
        --undo_stages_remaining_;
        active_ic_ = ic->watch();
        std::string payload =
            "{\"op\":\"undo\",\"timestamp_ms\":" + std::to_string(now_ms) + "}";
        if (sendJsonLine(payload)) {
            keyEvent.filterAndAccept();
            return true;
        }
        return false;
    }

    return false;
}

void VoxFlowEngine::activate(
    const fcitx::InputMethodEntry &entry,
    fcitx::InputContextEvent &event
) {
    FCITX_UNUSED(entry);
    if (auto *ic = event.inputContext()) {
        active_ic_ = ic->watch();
        (void)sendJsonLine("{\"op\":\"focus_in\"}");
    }
}

void VoxFlowEngine::deactivate(
    const fcitx::InputMethodEntry &entry,
    fcitx::InputContextEvent &event
) {
    reset(entry, event);
    (void)sendJsonLine("{\"op\":\"focus_out\"}");
}

void VoxFlowEngine::reset(
    const fcitx::InputMethodEntry &entry,
    fcitx::InputContextEvent &event
) {
    FCITX_UNUSED(entry);
    trigger_held_ = false;
    if (auto *ic = event.inputContext()) {
        clearClientPreedit(ic);
    }
    if (ui_phase_ != UiPhase::Idle) {
        ui_phase_ = UiPhase::Idle;
        std::string payload =
            "{\"op\":\"cancel\",\"timestamp_ms\":" + std::to_string(monotonicMillis()) + "}";
        (void)sendJsonLine(payload);
    }
}

void VoxFlowEngine::onSurroundingTextUpdated(fcitx::InputContext *ic) {
    if (!ic || watch_is_secure_ || ui_phase_ != UiPhase::Idle) {
        return;
    }
    const uint64_t now_ms = monotonicMillis();
    if (now_ms > watch_until_ms_) {
        return;
    }
    if (ic->capabilityFlags().test(fcitx::CapabilityFlag::Password) ||
        ic->capabilityFlags().test(fcitx::CapabilityFlag::Sensitive)) {
        return;
    }
    const fcitx::SurroundingText &surr = ic->surroundingText();
    if (!surr.isValid()) {
        return;
    }
    const std::string &txt = surr.text();
    if (txt.empty() || txt == last_observed_surrounding_) {
        return;
    }
    last_observed_surrounding_ = txt;
    std::string payload = "{\"op\":\"observe_edit\",\"timestamp_ms\":" +
                          std::to_string(now_ms) +
                          ",\"surrounding_text\":\"" + json::escape(txt) + "\"}";
    (void)sendJsonLine(payload);
}

std::string VoxFlowEngine::subModeIconImpl(
    const fcitx::InputMethodEntry &entry,
    fcitx::InputContext &ic
) {
    FCITX_UNUSED(entry);
    FCITX_UNUSED(ic);
    switch (ui_phase_) {
        case UiPhase::Capturing:
            return "media-record-symbolic";
        case UiPhase::Latched:
            return "microphone-sensitivity-high-symbolic";
        case UiPhase::Polishing:
            return "system-run-symbolic";
        case UiPhase::Idle:
        default:
            return "audio-input-microphone";
    }
}

std::string VoxFlowEngine::subModeLabelImpl(
    const fcitx::InputMethodEntry &entry,
    fcitx::InputContext &ic
) {
    FCITX_UNUSED(entry);
    FCITX_UNUSED(ic);
    switch (ui_phase_) {
        case UiPhase::Capturing:
            return "REC";
        case UiPhase::Latched:
            return "LOCK";
        case UiPhase::Polishing:
            return "AI";
        case UiPhase::Idle:
        default:
            return "VF";
    }
}

}

FCITX_ADDON_FACTORY(voxflow::VoxFlowAddonFactory)
