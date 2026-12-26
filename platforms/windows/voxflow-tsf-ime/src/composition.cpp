#include "tsf_common.h"

namespace voxflow::tsf {

namespace {

class CommandEditSession final : public ITfEditSession {
public:
    CommandEditSession(VoxFlowTextService *owner, ITfContext *ctx, const DaemonCommand &cmd) noexcept
        : ref_count_(1), owner_(owner), ctx_(ctx), cmd_(cmd), succeeded_(false) {
        owner_->AddRef();
        ctx_->AddRef();
    }

    ~CommandEditSession() noexcept {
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
        switch (cmd_.kind) {
            case DaemonCmdKind::SetPreedit:
                owner_->ExecuteSetPreeditInSession(ctx_, ec, cmd_.primary_text);
                succeeded_ = true;
                break;
            case DaemonCmdKind::ClearPreedit:
                owner_->ExecuteClearPreeditInSession(ctx_, ec);
                succeeded_ = true;
                break;
            case DaemonCmdKind::CommitText:
                succeeded_ = owner_->ExecuteCommitTextInSession(
                    ctx_,
                    ec,
                    cmd_.primary_text,
                    cmd_.replace_selection);
                break;
            case DaemonCmdKind::ReplaceLastCommit:
                succeeded_ = owner_->ExecuteReplaceLastCommitInSession(
                    ctx_,
                    ec,
                    cmd_.primary_text,
                    cmd_.secondary_text);
                break;
        }
        return S_OK;
    }

    bool Succeeded() const noexcept {
        return succeeded_;
    }

private:
    std::atomic<ULONG> ref_count_;
    VoxFlowTextService *owner_;
    ITfContext *ctx_;
    DaemonCommand cmd_;
    bool succeeded_;
};

void CollapseSelectionToRangeEnd(ITfContext *ctx, TfEditCookie ec, ITfRange *range) noexcept {
    ITfRange *caret = nullptr;
    if (SUCCEEDED(range->Clone(&caret)) && caret) {
        caret->Collapse(ec, TF_ANCHOR_END);
        TF_SELECTION sel = {};
        sel.range = caret;
        sel.style.ase = TF_AE_NONE;
        sel.style.fInterimChar = FALSE;
        ctx->SetSelection(ec, 1, &sel);
        caret->Release();
    }
}

bool QueryCaretScreenRect(ITfContext *ctx, TfEditCookie ec, ITfRange *range, RECT *out_rect) noexcept {
    ITfContextView *view = nullptr;
    if (FAILED(ctx->GetActiveView(&view)) || !view) {
        return false;
    }
    RECT rc = {};
    WINBOOL clipped = FALSE;
    HRESULT hr = view->GetTextExt(ec, range, &rc, &clipped);
    view->Release();
    if (SUCCEEDED(hr)) {
        *out_rect = rc;
        return true;
    }
    return false;
}

}

void VoxFlowTextService::HandleDaemonCommand(DaemonCommand *cmd) noexcept {
    ITfContext *ctx = AcquireActiveContext();
    if (!ctx) {
        if (cmd->kind == DaemonCmdKind::CommitText) {
            ipc_.SendCommitAck(cmd->session_id, false);
        }
        return;
    }

    active_vox_session_id_ = cmd->session_id;
    auto *edit_session = new (std::nothrow) CommandEditSession(this, ctx, *cmd);
    if (!edit_session) {
        ctx->Release();
        return;
    }

    HRESULT session_hr = E_FAIL;
    HRESULT req_hr = ctx->RequestEditSession(
        client_id_,
        edit_session,
        TF_ES_ASYNCDONTCARE | TF_ES_READWRITE,
        &session_hr);

    if (cmd->kind == DaemonCmdKind::CommitText) {
        bool ok = SUCCEEDED(req_hr) && SUCCEEDED(session_hr) && edit_session->Succeeded();
        ipc_.SendCommitAck(cmd->session_id, ok);
    }

    edit_session->Release();
    ctx->Release();
}

void VoxFlowTextService::ExecuteSetPreeditInSession(
    ITfContext *ctx,
    TfEditCookie ec,
    const std::wstring &text) noexcept {
    if (text.empty()) {
        ExecuteClearPreeditInSession(ctx, ec);
        return;
    }

    suppress_edit_sink_ = true;

    if (!active_composition_) {
        TF_SELECTION sel = {};
        ULONG fetched = 0;
        if (FAILED(ctx->GetSelection(ec, TF_DEFAULT_SELECTION, 1, &sel, &fetched)) ||
            fetched == 0 ||
            !sel.range) {
            suppress_edit_sink_ = false;
            return;
        }
        sel.range->Collapse(ec, TF_ANCHOR_END);

        ITfContextComposition *ctx_comp = nullptr;
        if (SUCCEEDED(ctx->QueryInterface(
                IID_ITfContextComposition,
                reinterpret_cast<void **>(&ctx_comp))) &&
            ctx_comp) {
            ctx_comp->StartComposition(
                ec,
                sel.range,
                static_cast<ITfCompositionSink *>(this),
                &active_composition_);
            ctx_comp->Release();
        }
        sel.range->Release();
    }

    if (!active_composition_) {
        suppress_edit_sink_ = false;
        return;
    }

    ITfRange *comp_range = nullptr;
    if (SUCCEEDED(active_composition_->GetRange(&comp_range)) && comp_range) {
        comp_range->SetText(
            ec,
            0,
            text.data(),
            static_cast<LONG>(text.size()));
        preedit_active_ = true;

        CollapseSelectionToRangeEnd(ctx, ec, comp_range);
        if (QueryCaretScreenRect(ctx, ec, comp_range, &last_caret_rect_)) {
            bool is_secure = (activate_flags_ & TF_TMF_SECUREMODE) != 0;
            ipc_.SendFocus(true, is_secure, last_caret_rect_);
        }
        comp_range->Release();
    }

    suppress_edit_sink_ = false;
}

void VoxFlowTextService::ExecuteClearPreeditInSession(
    ITfContext *ctx,
    TfEditCookie ec) noexcept {
    suppress_edit_sink_ = true;
    if (active_composition_) {
        ITfRange *comp_range = nullptr;
        if (SUCCEEDED(active_composition_->GetRange(&comp_range)) && comp_range) {
            comp_range->SetText(ec, 0, L"", 0);
            CollapseSelectionToRangeEnd(ctx, ec, comp_range);
            comp_range->Release();
        }
        active_composition_->EndComposition(ec);
        active_composition_->Release();
        active_composition_ = nullptr;
    }
    preedit_active_ = false;
    suppress_edit_sink_ = false;
}

bool VoxFlowTextService::ExecuteCommitTextInSession(
    ITfContext *ctx,
    TfEditCookie ec,
    const std::wstring &text,
    bool replace_selection) noexcept {
    suppress_edit_sink_ = true;

    ITfRange *target_range = nullptr;
    if (active_composition_) {
        active_composition_->GetRange(&target_range);
    } else {
        TF_SELECTION sel = {};
        ULONG fetched = 0;
        if (SUCCEEDED(ctx->GetSelection(ec, TF_DEFAULT_SELECTION, 1, &sel, &fetched)) &&
            fetched > 0 &&
            sel.range) {
            if (!replace_selection) {
                sel.range->Collapse(ec, TF_ANCHOR_END);
            }
            target_range = sel.range;
        }
    }

    if (!target_range) {
        suppress_edit_sink_ = false;
        return false;
    }

    HRESULT hr = target_range->SetText(
        ec,
        0,
        text.data(),
        static_cast<LONG>(text.size()));
    if (SUCCEEDED(hr)) {
        QueryCaretScreenRect(ctx, ec, target_range, &last_caret_rect_);
        CollapseSelectionToRangeEnd(ctx, ec, target_range);
    }
    target_range->Release();

    if (active_composition_) {
        active_composition_->EndComposition(ec);
        active_composition_->Release();
        active_composition_ = nullptr;
    }
    preedit_active_ = false;

    if (SUCCEEDED(hr)) {
        last_committed_text_ = text;
        last_commit_tick_ms_ = GetTickCount64();
    }

    suppress_edit_sink_ = false;
    return SUCCEEDED(hr);
}

bool VoxFlowTextService::ExecuteReplaceLastCommitInSession(
    ITfContext *ctx,
    TfEditCookie ec,
    const std::wstring &old_text,
    const std::wstring &new_text) noexcept {
    if (old_text.empty()) {
        return false;
    }

    TF_SELECTION sel = {};
    ULONG fetched = 0;
    if (FAILED(ctx->GetSelection(ec, TF_DEFAULT_SELECTION, 1, &sel, &fetched)) ||
        fetched == 0 ||
        !sel.range) {
        return false;
    }

    suppress_edit_sink_ = true;

    ITfRange *scan_range = nullptr;
    bool ok = false;
    if (SUCCEEDED(sel.range->Clone(&scan_range)) && scan_range) {
        scan_range->Collapse(ec, TF_ANCHOR_START);
        LONG shifted = 0;
        const LONG want = static_cast<LONG>(old_text.size());
        if (SUCCEEDED(scan_range->ShiftStart(ec, -want, &shifted, nullptr)) && shifted == -want) {
            std::wstring actual(static_cast<size_t>(want), L'\0');
            ULONG got = 0;
            if (SUCCEEDED(scan_range->GetText(ec, 0, actual.data(), static_cast<ULONG>(want), &got)) &&
                got == static_cast<ULONG>(want) &&
                actual == old_text) {
                if (SUCCEEDED(scan_range->SetText(
                        ec,
                        0,
                        new_text.data(),
                        static_cast<LONG>(new_text.size())))) {
                    CollapseSelectionToRangeEnd(ctx, ec, scan_range);
                    last_committed_text_ = new_text;
                    last_commit_tick_ms_ = new_text.empty() ? 0 : GetTickCount64();
                    ok = true;
                }
            }
        }
        scan_range->Release();
    }

    sel.range->Release();
    suppress_edit_sink_ = false;
    return ok;
}

void VoxFlowTextService::CaptureSurroundingInSession(
    ITfContext *ctx,
    TfEditCookie ec) noexcept {
    TF_SELECTION sel = {};
    ULONG fetched = 0;
    if (FAILED(ctx->GetSelection(ec, TF_DEFAULT_SELECTION, 1, &sel, &fetched)) ||
        fetched == 0 ||
        !sel.range) {
        return;
    }

    if (QueryCaretScreenRect(ctx, ec, sel.range, &last_caret_rect_)) {
        bool is_secure = (activate_flags_ & TF_TMF_SECUREMODE) != 0;
        ipc_.SendFocus(true, is_secure, last_caret_rect_);
    }

    std::wstring selected_buf(512, L'\0');
    ULONG sel_len = 0;
    if (SUCCEEDED(sel.range->GetText(ec, 0, selected_buf.data(), 512, &sel_len))) {
        selected_buf.resize(sel_len);
    } else {
        selected_buf.clear();
    }

    std::wstring before_buf;
    ITfRange *before_range = nullptr;
    if (SUCCEEDED(sel.range->Clone(&before_range)) && before_range) {
        before_range->Collapse(ec, TF_ANCHOR_START);
        LONG shifted = 0;
        if (SUCCEEDED(before_range->ShiftStart(ec, -256, &shifted, nullptr)) && shifted < 0) {
            before_buf.resize(static_cast<size_t>(-shifted), L'\0');
            ULONG got = 0;
            if (SUCCEEDED(before_range->GetText(
                    ec,
                    0,
                    before_buf.data(),
                    static_cast<ULONG>(-shifted),
                    &got))) {
                before_buf.resize(got);
            } else {
                before_buf.clear();
            }
        }
        before_range->Release();
    }

    std::wstring after_buf;
    ITfRange *after_range = nullptr;
    if (SUCCEEDED(sel.range->Clone(&after_range)) && after_range) {
        after_range->Collapse(ec, TF_ANCHOR_END);
        LONG shifted = 0;
        if (SUCCEEDED(after_range->ShiftEnd(ec, 128, &shifted, nullptr)) && shifted > 0) {
            after_buf.resize(static_cast<size_t>(shifted), L'\0');
            ULONG got = 0;
            if (SUCCEEDED(after_range->GetText(
                    ec,
                    0,
                    after_buf.data(),
                    static_cast<ULONG>(shifted),
                    &got))) {
                after_buf.resize(got);
            } else {
                after_buf.clear();
            }
        }
        after_range->Release();
    }

    sel.range->Release();

    if ((activate_flags_ & TF_TMF_SECUREMODE) == 0) {
        ipc_.SendSurrounding(before_buf, selected_buf, after_buf);
    }
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::OnCompositionTerminated(
    TfEditCookie,
    ITfComposition *) {
    if (active_composition_) {
        active_composition_->Release();
        active_composition_ = nullptr;
    }
    preedit_active_ = false;
    return S_OK;
}

}
