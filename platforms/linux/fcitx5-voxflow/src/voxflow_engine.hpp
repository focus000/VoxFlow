#ifndef FCITX5_VOXFLOW_ENGINE_HPP
#define FCITX5_VOXFLOW_ENGINE_HPP

#include <cstdint>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include <fcitx-utils/event.h>
#include <fcitx-utils/handlertable.h>
#include <fcitx-utils/key.h>
#include <fcitx-utils/trackableobject.h>
#include <fcitx/addonfactory.h>
#include <fcitx/addonmanager.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputmethodengine.h>
#include <fcitx/instance.h>

namespace voxflow {

class VoxFlowEngine final : public fcitx::InputMethodEngineV2 {
public:
    explicit VoxFlowEngine(fcitx::Instance *instance);
    ~VoxFlowEngine() override;

    std::vector<fcitx::InputMethodEntry> listInputMethods() override;
    void keyEvent(const fcitx::InputMethodEntry &entry, fcitx::KeyEvent &keyEvent) override;
    void activate(const fcitx::InputMethodEntry &entry, fcitx::InputContextEvent &event) override;
    void deactivate(const fcitx::InputMethodEntry &entry, fcitx::InputContextEvent &event) override;
    void reset(const fcitx::InputMethodEntry &entry, fcitx::InputContextEvent &event) override;
    std::string subModeIconImpl(const fcitx::InputMethodEntry &entry, fcitx::InputContext &ic) override;
    std::string subModeLabelImpl(const fcitx::InputMethodEntry &entry, fcitx::InputContext &ic) override;

private:
    enum class UiPhase : uint8_t {
        Idle,
        Capturing,
        Latched,
        Polishing
    };

    bool ensureConnected();
    void disconnectSocket();
    bool sendJsonLine(std::string_view json_line);
    void onSocketReadable(fcitx::IOEventFlags flags);
    void handleDaemonEventLine(std::string_view line);
    void onSurroundingTextUpdated(fcitx::InputContext *ic);
    void onGlobalKeyEvent(fcitx::KeyEvent &keyEvent);
    bool handleSessionKeyEvent(fcitx::InputContext *ic, fcitx::KeyEvent &keyEvent, bool allow_ralt_default);
    bool isTriggerKey(const fcitx::KeyEvent &keyEvent, bool allow_ralt_default) const;
    void clearClientPreedit(fcitx::InputContext *ic);
    static uint64_t monotonicMillis();
    static std::string resolveSocketPath();

    fcitx::Instance *instance_ = nullptr;
    int sock_fd_ = -1;
    std::string read_buffer_;
    std::unique_ptr<fcitx::EventSourceIO> io_watch_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> surrounding_watch_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> focus_in_watch_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> focus_out_watch_;
    std::unique_ptr<fcitx::HandlerTableEntry<fcitx::EventHandler>> global_key_watch_;
    fcitx::TrackableObjectReference<fcitx::InputContext> active_ic_;
    fcitx::Key custom_trigger_key_;
    bool global_ralt_enabled_ = false;
    bool trigger_held_ = false;
    bool active_is_secure_ = false;
    UiPhase ui_phase_ = UiPhase::Idle;
    uint64_t last_commit_ms_ = 0;
    uint8_t undo_stages_remaining_ = 0;
    uint64_t watch_until_ms_ = 0;
    bool watch_is_secure_ = false;
    std::string last_observed_surrounding_;
};

class VoxFlowAddonFactory final : public fcitx::AddonFactory {
public:
    fcitx::AddonInstance *create(fcitx::AddonManager *manager) override {
        return new VoxFlowEngine(manager ? manager->instance() : nullptr);
    }
};

}

#endif
