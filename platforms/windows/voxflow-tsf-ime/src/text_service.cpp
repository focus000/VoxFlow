#include "tsf_common.h"

namespace voxflow::tsf {

namespace {

inline constexpr wchar_t kMarshalWndClass[] = L"VoxFlowTsfMarshalWindow";

uint16_t QueryModifierFlags() noexcept {
    uint16_t mods = 0;
    if ((GetKeyState(VK_SHIFT) & 0x8000) != 0) {
        mods |= kModShift;
    }
    if ((GetKeyState(VK_CONTROL) & 0x8000) != 0) {
        mods |= kModCtrl;
    }
    if ((GetKeyState(VK_MENU) & 0x8000) != 0) {
        mods |= kModAlt;
    }
    if ((GetKeyState(VK_LWIN) & 0x8000) != 0 || (GetKeyState(VK_RWIN) & 0x8000) != 0) {
        mods |= kModWin;
    }
    return mods;
}

class SurroundingQueryEditSession final : public ITfEditSession {
public:
    SurroundingQueryEditSession(VoxFlowTextService *owner, ITfContext *ctx) noexcept
        : ref_count_(1), owner_(owner), ctx_(ctx) {
        owner_->AddRef();
        ctx_->AddRef();
    }

    ~SurroundingQueryEditSession() noexcept {
        ctx_->Release();
        owner_->Release();
    }

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void **ppv) override {
        if (!ppv) {
            return E_INVALIDARG;
        }
        if (IsEqualIID(riid, IID_IUnknown) || IsEqualIID(riid, IID_ITfEditSession)) {
            *ppv = static_cast<ITfEditSession *>(this);
            AddRef();
            return S_OK;
        }
        *ppv = nullptr;
        return E_NOINTERFACE;
    }

    ULONG STDMETHODCALLTYPE AddRef() override {
        return ref_count_.fetch_add(1, std::memory_order_relaxed) + 1;
    }

    ULONG STDMETHODCALLTYPE Release() override {
        ULONG next = ref_count_.fetch_sub(1, std::memory_order_acq_rel) - 1;
        if (next == 0) {
            delete this;
        }
        return next;
    }

    HRESULT STDMETHODCALLTYPE DoEditSession(TfEditCookie ec) override {
        owner_->CaptureSurroundingInSession(ctx_, ec);
        return S_OK;
    }

private:
    std::atomic<ULONG> ref_count_;
    VoxFlowTextService *owner_;
    ITfContext *ctx_;
};

}

VoxFlowTextService::VoxFlowTextService() noexcept
    : ref_count_(1),
      thread_mgr_(nullptr),
      client_id_(TF_CLIENTID_NULL),
      activate_flags_(0),
      thread_mgr_sink_cookie_(TF_INVALID_COOKIE),
      edit_sink_context_(nullptr),
      edit_sink_cookie_(TF_INVALID_COOKIE),
      active_composition_(nullptr),
      marshal_hwnd_(nullptr),
      preedit_active_(false),
      suppress_edit_sink_(false),
      active_vox_session_id_(0),
      last_commit_tick_ms_(0),
      last_caret_rect_{0, 0, 0, 0} {
    DllAddRef();
}

VoxFlowTextService::~VoxFlowTextService() noexcept {
    Deactivate();
    DllRelease();
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::QueryInterface(REFIID riid, void **ppvObj) {
    if (!ppvObj) {
        return E_INVALIDARG;
    }
    if (IsEqualIID(riid, IID_IUnknown) ||
        IsEqualIID(riid, IID_ITfTextInputProcessor) ||
        IsEqualIID(riid, kIidITfTextInputProcessorEx)) {
        *ppvObj = static_cast<ITfTextInputProcessorEx *>(this);
    } else if (IsEqualIID(riid, IID_ITfThreadMgrEventSink)) {
        *ppvObj = static_cast<ITfThreadMgrEventSink *>(this);
    } else if (IsEqualIID(riid, IID_ITfKeyEventSink)) {
        *ppvObj = static_cast<ITfKeyEventSink *>(this);
    } else if (IsEqualIID(riid, IID_ITfCompositionSink)) {
        *ppvObj = static_cast<ITfCompositionSink *>(this);
    } else if (IsEqualIID(riid, IID_ITfTextEditSink)) {
        *ppvObj = static_cast<ITfTextEditSink *>(this);
    } else {
        *ppvObj = nullptr;
        return E_NOINTERFACE;
    }
    AddRef();
    return S_OK;
}

ULONG STDMETHODCALLTYPE VoxFlowTextService::AddRef() {
    return ref_count_.fetch_add(1, std::memory_order_relaxed) + 1;
}

ULONG STDMETHODCALLTYPE VoxFlowTextService::Release() {
    ULONG next = ref_count_.fetch_sub(1, std::memory_order_acq_rel) - 1;
    if (next == 0) {
        delete this;
    }
    return next;
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::Activate(ITfThreadMgr *ptim, TfClientId tid) {
    return ActivateEx(ptim, tid, 0);
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::ActivateEx(
    ITfThreadMgr *ptim,
    TfClientId tid,
    DWORD dwFlags) {
    if (!ptim) {
        return E_INVALIDARG;
    }
    if (thread_mgr_) {
        Deactivate();
    }

    thread_mgr_ = ptim;
    thread_mgr_->AddRef();
    client_id_ = tid;
    activate_flags_ = dwFlags;

    CreateMarshalWindow();
    InitThreadMgrSink();
    InitKeyEventSink();

    ITfDocumentMgr *focus_doc = nullptr;
    if (SUCCEEDED(thread_mgr_->GetFocus(&focus_doc)) && focus_doc) {
        ITfContext *top_ctx = nullptr;
        if (SUCCEEDED(focus_doc->GetTop(&top_ctx)) && top_ctx) {
            AdviseEditSinkForContext(top_ctx);
            top_ctx->Release();
        }
        focus_doc->Release();
    }

    if (marshal_hwnd_) {
        ipc_.Start(marshal_hwnd_, activate_flags_);
        bool is_secure = (activate_flags_ & TF_TMF_SECUREMODE) != 0;
        ipc_.SendFocus(true, is_secure, last_caret_rect_);
    }
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::Deactivate() {
    ipc_.Stop();
    DestroyMarshalWindow();

    if (active_composition_) {
        active_composition_->Release();
        active_composition_ = nullptr;
    }
    preedit_active_ = false;

    UnadviseEditSink();
    UninitKeyEventSink();
    UninitThreadMgrSink();

    if (thread_mgr_) {
        thread_mgr_->Release();
        thread_mgr_ = nullptr;
    }
    client_id_ = TF_CLIENTID_NULL;
    activate_flags_ = 0;
    return S_OK;
}

bool VoxFlowTextService::InitThreadMgrSink() noexcept {
    if (!thread_mgr_) {
        return false;
    }
    ITfSource *source = nullptr;
    if (FAILED(thread_mgr_->QueryInterface(IID_ITfSource, reinterpret_cast<void **>(&source))) || !source) {
        return false;
    }
    HRESULT hr = source->AdviseSink(
        IID_ITfThreadMgrEventSink,
        static_cast<ITfThreadMgrEventSink *>(this),
        &thread_mgr_sink_cookie_);
    source->Release();
    if (FAILED(hr)) {
        thread_mgr_sink_cookie_ = TF_INVALID_COOKIE;
        return false;
    }
    return true;
}

void VoxFlowTextService::UninitThreadMgrSink() noexcept {
    if (!thread_mgr_ || thread_mgr_sink_cookie_ == TF_INVALID_COOKIE) {
        return;
    }
    ITfSource *source = nullptr;
    if (SUCCEEDED(thread_mgr_->QueryInterface(IID_ITfSource, reinterpret_cast<void **>(&source))) && source) {
        source->UnadviseSink(thread_mgr_sink_cookie_);
        source->Release();
    }
    thread_mgr_sink_cookie_ = TF_INVALID_COOKIE;
}

bool VoxFlowTextService::InitKeyEventSink() noexcept {
    if (!thread_mgr_) {
        return false;
    }
    ITfKeystrokeMgr *key_mgr = nullptr;
    if (FAILED(thread_mgr_->QueryInterface(IID_ITfKeystrokeMgr, reinterpret_cast<void **>(&key_mgr))) || !key_mgr) {
        return false;
    }
    HRESULT hr = key_mgr->AdviseKeyEventSink(
        client_id_,
        static_cast<ITfKeyEventSink *>(this),
        TRUE);
    key_mgr->Release();
    return SUCCEEDED(hr);
}

void VoxFlowTextService::UninitKeyEventSink() noexcept {
    if (!thread_mgr_) {
        return;
    }
    ITfKeystrokeMgr *key_mgr = nullptr;
    if (SUCCEEDED(thread_mgr_->QueryInterface(IID_ITfKeystrokeMgr, reinterpret_cast<void **>(&key_mgr))) && key_mgr) {
        key_mgr->UnadviseKeyEventSink(client_id_);
        key_mgr->Release();
    }
}

bool VoxFlowTextService::CreateMarshalWindow() noexcept {
    WNDCLASSEXW wc = {};
    wc.cbSize = sizeof(wc);
    wc.lpfnWndProc = &VoxFlowTextService::MarshalWndProc;
    wc.hInstance = g_dll_instance;
    wc.lpszClassName = kMarshalWndClass;
    RegisterClassExW(&wc);

    marshal_hwnd_ = CreateWindowExW(
        0,
        kMarshalWndClass,
        L"",
        0,
        0,
        0,
        0,
        0,
        HWND_MESSAGE,
        nullptr,
        g_dll_instance,
        this);
    return marshal_hwnd_ != nullptr;
}

void VoxFlowTextService::DestroyMarshalWindow() noexcept {
    if (marshal_hwnd_) {
        SetWindowLongPtrW(marshal_hwnd_, GWLP_USERDATA, 0);
        DestroyWindow(marshal_hwnd_);
        marshal_hwnd_ = nullptr;
    }
}

LRESULT CALLBACK VoxFlowTextService::MarshalWndProc(
    HWND hwnd,
    UINT msg,
    WPARAM wparam,
    LPARAM lparam) noexcept {
    if (msg == WM_NCCREATE) {
        auto *cs = reinterpret_cast<CREATESTRUCTW *>(lparam);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(cs->lpCreateParams));
        return TRUE;
    }
    if (msg == kWmDaemonCommand) {
        auto *cmd = reinterpret_cast<DaemonCommand *>(lparam);
        auto *self = reinterpret_cast<VoxFlowTextService *>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
        if (self && cmd) {
            self->HandleDaemonCommand(cmd);
        }
        delete cmd;
        return 0;
    }
    return DefWindowProcW(hwnd, msg, wparam, lparam);
}

ITfContext *VoxFlowTextService::AcquireActiveContext() noexcept {
    if (!thread_mgr_) {
        return nullptr;
    }
    ITfDocumentMgr *doc_mgr = nullptr;
    if (FAILED(thread_mgr_->GetFocus(&doc_mgr)) || !doc_mgr) {
        return nullptr;
    }
    ITfContext *ctx = nullptr;
    doc_mgr->GetTop(&ctx);
    doc_mgr->Release();
    return ctx;
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::OnInitDocumentMgr(ITfDocumentMgr *) {
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::OnUninitDocumentMgr(ITfDocumentMgr *) {
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::OnSetFocus(
    ITfDocumentMgr *pdimFocus,
    ITfDocumentMgr *) {
    UnadviseEditSink();
    bool has_focus = (pdimFocus != nullptr);
    if (pdimFocus) {
        ITfContext *top_ctx = nullptr;
        if (SUCCEEDED(pdimFocus->GetTop(&top_ctx)) && top_ctx) {
            AdviseEditSinkForContext(top_ctx);

            auto *query = new (std::nothrow) SurroundingQueryEditSession(this, top_ctx);
            if (query) {
                HRESULT session_hr = S_OK;
                top_ctx->RequestEditSession(
                    client_id_,
                    query,
                    TF_ES_ASYNCDONTCARE | TF_ES_READ,
                    &session_hr);
                query->Release();
            }
            top_ctx->Release();
        }
    }
    bool is_secure = (activate_flags_ & TF_TMF_SECUREMODE) != 0;
    ipc_.SendFocus(has_focus, is_secure, last_caret_rect_);
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::OnPushContext(ITfContext *pic) {
    if (pic) {
        AdviseEditSinkForContext(pic);
    }
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::OnPopContext(ITfContext *pic) {
    if (pic && pic == edit_sink_context_) {
        UnadviseEditSink();
    }
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::OnSetFocus(WINBOOL fForeground) {
    bool is_secure = (activate_flags_ & TF_TMF_SECUREMODE) != 0;
    ipc_.SendFocus(fForeground != FALSE, is_secure, last_caret_rect_);
    return S_OK;
}

bool VoxFlowTextService::ShouldInterceptKey(
    WPARAM vk,
    bool is_down,
    uint16_t *out_mods) const noexcept {
    uint16_t mods = QueryModifierFlags();
    if (out_mods) {
        *out_mods = mods;
    }

    if (vk == VK_F14 || vk == VK_RMENU) {
        return true;
    }
    if ((vk == VK_LWIN || vk == VK_RWIN) && (mods & kModCtrl) != 0) {
        return true;
    }
    if (vk == VK_ESCAPE && preedit_active_) {
        return true;
    }
    if (is_down && vk == 'Z' && (mods & kModCtrl) != 0 && (mods & (kModAlt | kModShift)) == 0) {
        ULONGLONG now = GetTickCount64();
        if (last_commit_tick_ms_ != 0 && (now - last_commit_tick_ms_) <= kUndoWindowMs) {
            return true;
        }
    }
    return false;
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::OnTestKeyDown(
    ITfContext *,
    WPARAM wParam,
    LPARAM,
    WINBOOL *pfEaten) {
    if (!pfEaten) {
        return E_INVALIDARG;
    }
    *pfEaten = ShouldInterceptKey(wParam, true, nullptr) ? TRUE : FALSE;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::OnTestKeyUp(
    ITfContext *,
    WPARAM wParam,
    LPARAM,
    WINBOOL *pfEaten) {
    if (!pfEaten) {
        return E_INVALIDARG;
    }
    *pfEaten = ShouldInterceptKey(wParam, false, nullptr) ? TRUE : FALSE;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::OnKeyDown(
    ITfContext *pic,
    WPARAM wParam,
    LPARAM,
    WINBOOL *pfEaten) {
    if (!pfEaten) {
        return E_INVALIDARG;
    }
    uint16_t mods = 0;
    if (!ShouldInterceptKey(wParam, true, &mods)) {
        *pfEaten = FALSE;
        return S_OK;
    }

    if (pic && (wParam == VK_F14 || wParam == VK_RMENU || wParam == VK_LWIN || wParam == VK_RWIN)) {
        auto *query = new (std::nothrow) SurroundingQueryEditSession(this, pic);
        if (query) {
            HRESULT session_hr = S_OK;
            pic->RequestEditSession(
                client_id_,
                query,
                TF_ES_ASYNCDONTCARE | TF_ES_READ,
                &session_hr);
            query->Release();
        }
    }

    bool sent = ipc_.SendKeyEvent(static_cast<uint16_t>(wParam), mods, true);
    *pfEaten = sent ? TRUE : FALSE;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::OnKeyUp(
    ITfContext *,
    WPARAM wParam,
    LPARAM,
    WINBOOL *pfEaten) {
    if (!pfEaten) {
        return E_INVALIDARG;
    }
    uint16_t mods = 0;
    if (!ShouldInterceptKey(wParam, false, &mods)) {
        *pfEaten = FALSE;
        return S_OK;
    }
    bool sent = ipc_.SendKeyEvent(static_cast<uint16_t>(wParam), mods, false);
    *pfEaten = sent ? TRUE : FALSE;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::OnPreservedKey(
    ITfContext *,
    REFGUID,
    WINBOOL *pfEaten) {
    if (pfEaten) {
        *pfEaten = FALSE;
    }
    return S_OK;
}

}
