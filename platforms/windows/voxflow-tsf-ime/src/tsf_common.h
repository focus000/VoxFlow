#ifndef VOXFLOW_TSF_COMMON_H
#define VOXFLOW_TSF_COMMON_H

#include <windows.h>
#include <ole2.h>
#include <olectl.h>
#include <msctf.h>

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <new>
#include <string>
#include <vector>

// Windows 8+ ITfTextInputProcessorEx and immersive/systray category GUIDs omitted from older MinGW msctf.h snapshots.
#ifndef __ITfTextInputProcessorEx_INTERFACE_DEFINED__
#define __ITfTextInputProcessorEx_INTERFACE_DEFINED__
struct ITfTextInputProcessorEx : public ITfTextInputProcessor {
    virtual HRESULT STDMETHODCALLTYPE ActivateEx(
        ITfThreadMgr *ptim,
        TfClientId tid,
        DWORD dwFlags) = 0;
};
#endif

#ifndef TF_RP_LOCALPROCESS
#define TF_RP_LOCALPROCESS 0x00000004
#endif

#ifndef TF_TMF_SECUREMODE
#define TF_TMF_SECUREMODE 0x00000002
#endif

#ifndef TF_CLIENTID_NULL
#define TF_CLIENTID_NULL (static_cast<TfClientId>(0))
#endif

namespace voxflow::tsf {

inline constexpr GUID kClsidVoxFlowTextService = {
    0x8f4e6b21, 0x5c9a, 0x4d73, {0x9e, 0x1b, 0x2a, 0x7c, 0x40, 0xf8, 0xd1, 0x01}};

inline constexpr GUID kGuidVoxFlowProfile = {
    0x8f4e6b21, 0x5c9a, 0x4d73, {0x9e, 0x1b, 0x2a, 0x7c, 0x40, 0xf8, 0xd1, 0x02}};

inline constexpr GUID kIidITfTextInputProcessorEx = {
    0x6e4e2102, 0xf9cd, 0x433d, {0xb4, 0x96, 0x30, 0x3c, 0xe0, 0x3a, 0x65, 0x07}};

inline constexpr GUID kGuidTfcatTipcapSecureMode = {
    0x49d2f9ce, 0x1f5e, 0x11d7, {0xa6, 0xd3, 0x00, 0x06, 0x5b, 0x84, 0x43, 0x5c}};

inline constexpr GUID kGuidTfcatTipcapUiElementEnabled = {
    0x49d2f9cf, 0x1f5e, 0x11d7, {0xa6, 0xd3, 0x00, 0x06, 0x5b, 0x84, 0x43, 0x5c}};

inline constexpr GUID kGuidTfcatTipcapComless = {
    0x364215d9, 0x75bc, 0x11d7, {0xa6, 0xef, 0x00, 0x06, 0x5b, 0x84, 0x43, 0x5c}};

inline constexpr GUID kGuidTfcatTipcapImmersiveSupport = {
    0x13a016df, 0x560b, 0x46cd, {0x94, 0x7a, 0x4c, 0x3a, 0xf1, 0xe0, 0xe3, 0x5d}};

inline constexpr GUID kGuidTfcatTipcapSystraySupport = {
    0x25504fb4, 0x7bab, 0x4bc1, {0x9c, 0x69, 0xcf, 0x81, 0x89, 0x0f, 0x0e, 0xf5}};

inline constexpr wchar_t kClsidVoxFlowString[] = L"{8F4E6B21-5C9A-4D73-9E1B-2A7C40F8D101}";
inline constexpr wchar_t kServiceDisplayName[] = L"VoxFlow Voice Input";

inline constexpr uint32_t kIpcMagic = 0x53544656u;
inline constexpr uint8_t kIpcVersion = 1u;
inline constexpr uint32_t kIpcMaxPayloadBytes = 65536u;

inline constexpr uint8_t kOpHello = 0x01u;
inline constexpr uint8_t kOpFocus = 0x02u;
inline constexpr uint8_t kOpKeyEvent = 0x03u;
inline constexpr uint8_t kOpSurrounding = 0x04u;
inline constexpr uint8_t kOpObserveEdit = 0x05u;
inline constexpr uint8_t kOpCommitAck = 0x06u;

inline constexpr uint8_t kOpSetPreedit = 0x81u;
inline constexpr uint8_t kOpClearPreedit = 0x82u;
inline constexpr uint8_t kOpCommitText = 0x83u;
inline constexpr uint8_t kOpReplaceLastCommit = 0x84u;
inline constexpr uint8_t kOpPing = 0x85u;

inline constexpr uint16_t kModShift = 0x0001u;
inline constexpr uint16_t kModCtrl = 0x0002u;
inline constexpr uint16_t kModAlt = 0x0004u;
inline constexpr uint16_t kModWin = 0x0008u;

inline constexpr UINT kWmDaemonCommand = WM_APP + 0x41;
inline constexpr ULONGLONG kUndoWindowMs = 4000ull;
inline constexpr ULONGLONG kEditWatchWindowMs = 15000ull;

extern HINSTANCE g_dll_instance;
extern std::atomic<long> g_dll_ref_count;

inline void DllAddRef() noexcept {
    g_dll_ref_count.fetch_add(1, std::memory_order_relaxed);
}

inline void DllRelease() noexcept {
    g_dll_ref_count.fetch_sub(1, std::memory_order_acq_rel);
}

std::string WideToUtf8(const wchar_t *wstr, int wlen) noexcept;
std::wstring Utf8ToWide(const char *utf8, int len) noexcept;

enum class DaemonCmdKind : uint8_t {
    SetPreedit = 1,
    ClearPreedit = 2,
    CommitText = 3,
    ReplaceLastCommit = 4,
};

struct DaemonCommand {
    DaemonCmdKind kind;
    uint64_t session_id;
    bool replace_selection;
    std::wstring primary_text;
    std::wstring secondary_text;
};

class VoxFlowTextService;

class IpcClient {
public:
    IpcClient() noexcept;
    ~IpcClient() noexcept;

    IpcClient(const IpcClient &) = delete;
    IpcClient &operator=(const IpcClient &) = delete;

    void Start(HWND marshal_hwnd, DWORD activate_flags) noexcept;
    void Stop() noexcept;

    bool SendHello(DWORD activate_flags) noexcept;
    bool SendFocus(bool has_focus, bool is_secure, const RECT &caret_rect) noexcept;
    bool SendKeyEvent(uint16_t vk, uint16_t modifiers, bool is_down) noexcept;
    bool SendSurrounding(
        const std::wstring &before,
        const std::wstring &selected,
        const std::wstring &after) noexcept;
    bool SendObserveEdit(const std::wstring &edited_surrounding) noexcept;
    bool SendCommitAck(uint64_t session_id, bool ok) noexcept;

private:
    bool EnsureConnected() noexcept;
    void ClosePipeLocked() noexcept;
    bool WriteFrame(uint8_t opcode, const uint8_t *payload, uint32_t len) noexcept;
    static DWORD WINAPI ReaderThreadProc(LPVOID param) noexcept;
    void ReaderLoop() noexcept;

    CRITICAL_SECTION write_lock_;
    HANDLE pipe_handle_;
    HANDLE reader_thread_;
    HWND marshal_hwnd_;
    DWORD win_session_id_;
    DWORD activate_flags_;
    std::atomic<bool> stop_requested_;
};

class VoxFlowTextService final : public ITfTextInputProcessorEx,
                                 public ITfThreadMgrEventSink,
                                 public ITfKeyEventSink,
                                 public ITfCompositionSink,
                                 public ITfTextEditSink {
public:
    VoxFlowTextService() noexcept;
    ~VoxFlowTextService() noexcept;

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void **ppvObj) override;
    ULONG STDMETHODCALLTYPE AddRef() override;
    ULONG STDMETHODCALLTYPE Release() override;

    HRESULT STDMETHODCALLTYPE Activate(ITfThreadMgr *ptim, TfClientId tid) override;
    HRESULT STDMETHODCALLTYPE Deactivate() override;
    HRESULT STDMETHODCALLTYPE ActivateEx(ITfThreadMgr *ptim, TfClientId tid, DWORD dwFlags) override;

    HRESULT STDMETHODCALLTYPE OnInitDocumentMgr(ITfDocumentMgr *pdim) override;
    HRESULT STDMETHODCALLTYPE OnUninitDocumentMgr(ITfDocumentMgr *pdim) override;
    HRESULT STDMETHODCALLTYPE OnSetFocus(ITfDocumentMgr *pdimFocus, ITfDocumentMgr *pdimPrevFocus) override;
    HRESULT STDMETHODCALLTYPE OnPushContext(ITfContext *pic) override;
    HRESULT STDMETHODCALLTYPE OnPopContext(ITfContext *pic) override;

    HRESULT STDMETHODCALLTYPE OnSetFocus(WINBOOL fForeground) override;
    HRESULT STDMETHODCALLTYPE OnTestKeyDown(ITfContext *pic, WPARAM wParam, LPARAM lParam, WINBOOL *pfEaten) override;
    HRESULT STDMETHODCALLTYPE OnTestKeyUp(ITfContext *pic, WPARAM wParam, LPARAM lParam, WINBOOL *pfEaten) override;
    HRESULT STDMETHODCALLTYPE OnKeyDown(ITfContext *pic, WPARAM wParam, LPARAM lParam, WINBOOL *pfEaten) override;
    HRESULT STDMETHODCALLTYPE OnKeyUp(ITfContext *pic, WPARAM wParam, LPARAM lParam, WINBOOL *pfEaten) override;
    HRESULT STDMETHODCALLTYPE OnPreservedKey(ITfContext *pic, REFGUID rguid, WINBOOL *pfEaten) override;

    HRESULT STDMETHODCALLTYPE OnCompositionTerminated(TfEditCookie ecWrite, ITfComposition *pComposition) override;

    HRESULT STDMETHODCALLTYPE OnEndEdit(ITfContext *pic, TfEditCookie ecReadOnly, ITfEditRecord *pEditRecord) override;

    void HandleDaemonCommand(DaemonCommand *cmd) noexcept;

    void ExecuteSetPreeditInSession(ITfContext *ctx, TfEditCookie ec, const std::wstring &text) noexcept;
    void ExecuteClearPreeditInSession(ITfContext *ctx, TfEditCookie ec) noexcept;
    bool ExecuteCommitTextInSession(
        ITfContext *ctx,
        TfEditCookie ec,
        const std::wstring &text,
        bool replace_selection) noexcept;
    bool ExecuteReplaceLastCommitInSession(
        ITfContext *ctx,
        TfEditCookie ec,
        const std::wstring &old_text,
        const std::wstring &new_text) noexcept;
    void CaptureSurroundingInSession(ITfContext *ctx, TfEditCookie ec) noexcept;

private:
    bool InitThreadMgrSink() noexcept;
    void UninitThreadMgrSink() noexcept;
    bool InitKeyEventSink() noexcept;
    void UninitKeyEventSink() noexcept;
    void AdviseEditSinkForContext(ITfContext *pic) noexcept;
    void UnadviseEditSink() noexcept;
    bool CreateMarshalWindow() noexcept;
    void DestroyMarshalWindow() noexcept;
    static LRESULT CALLBACK MarshalWndProc(HWND hwnd, UINT msg, WPARAM wparam, LPARAM lparam) noexcept;

    ITfContext *AcquireActiveContext() noexcept;
    bool ShouldInterceptKey(WPARAM vk, bool is_down, uint16_t *out_mods) const noexcept;

    std::atomic<ULONG> ref_count_;
    ITfThreadMgr *thread_mgr_;
    TfClientId client_id_;
    DWORD activate_flags_;
    DWORD thread_mgr_sink_cookie_;
    ITfContext *edit_sink_context_;
    DWORD edit_sink_cookie_;
    ITfComposition *active_composition_;
    HWND marshal_hwnd_;
    IpcClient ipc_;

    bool preedit_active_;
    bool suppress_edit_sink_;
    uint64_t active_vox_session_id_;
    ULONGLONG last_commit_tick_ms_;
    std::wstring last_committed_text_;
    RECT last_caret_rect_;
};

}

#endif
