#include "tsf_common.h"

namespace voxflow::tsf {

void VoxFlowTextService::AdviseEditSinkForContext(ITfContext *pic) noexcept {
    if (!pic || pic == edit_sink_context_) {
        return;
    }
    UnadviseEditSink();

    ITfSource *source = nullptr;
    if (FAILED(pic->QueryInterface(IID_ITfSource, reinterpret_cast<void **>(&source))) || !source) {
        return;
    }

    DWORD cookie = TF_INVALID_COOKIE;
    HRESULT hr = source->AdviseSink(
        IID_ITfTextEditSink,
        static_cast<ITfTextEditSink *>(this),
        &cookie);
    source->Release();

    if (SUCCEEDED(hr) && cookie != TF_INVALID_COOKIE) {
        edit_sink_context_ = pic;
        edit_sink_context_->AddRef();
        edit_sink_cookie_ = cookie;
    }
}

void VoxFlowTextService::UnadviseEditSink() noexcept {
    if (!edit_sink_context_) {
        return;
    }
    if (edit_sink_cookie_ != TF_INVALID_COOKIE) {
        ITfSource *source = nullptr;
        if (SUCCEEDED(edit_sink_context_->QueryInterface(
                IID_ITfSource,
                reinterpret_cast<void **>(&source))) &&
            source) {
            source->UnadviseSink(edit_sink_cookie_);
            source->Release();
        }
        edit_sink_cookie_ = TF_INVALID_COOKIE;
    }
    edit_sink_context_->Release();
    edit_sink_context_ = nullptr;
}

HRESULT STDMETHODCALLTYPE VoxFlowTextService::OnEndEdit(
    ITfContext *pic,
    TfEditCookie ecReadOnly,
    ITfEditRecord *pEditRecord) {
    if (!pic || !pEditRecord || suppress_edit_sink_ || preedit_active_) {
        return S_OK;
    }
    if ((activate_flags_ & TF_TMF_SECUREMODE) != 0) {
        return S_OK;
    }
    if (last_commit_tick_ms_ == 0 || last_committed_text_.empty()) {
        return S_OK;
    }

    ULONGLONG now = GetTickCount64();
    if ((now - last_commit_tick_ms_) > kEditWatchWindowMs) {
        last_commit_tick_ms_ = 0;
        last_committed_text_.clear();
        return S_OK;
    }

    TF_SELECTION sel = {};
    ULONG fetched = 0;
    if (FAILED(pic->GetSelection(ecReadOnly, TF_DEFAULT_SELECTION, 1, &sel, &fetched)) ||
        fetched == 0 ||
        !sel.range) {
        return S_OK;
    }

    ITfRange *window_range = nullptr;
    if (SUCCEEDED(sel.range->Clone(&window_range)) && window_range) {
        LONG radius = static_cast<LONG>(last_committed_text_.size() + 96);
        if (radius > 512) {
            radius = 512;
        }
        LONG shifted_back = 0;
        LONG shifted_fwd = 0;
        window_range->ShiftStart(ecReadOnly, -radius, &shifted_back, nullptr);
        window_range->ShiftEnd(ecReadOnly, 64, &shifted_fwd, nullptr);

        ULONG max_chars = static_cast<ULONG>((-shifted_back) + shifted_fwd + 64);
        if (max_chars > 1024) {
            max_chars = 1024;
        }
        std::wstring snapshot(max_chars, L'\0');
        ULONG got = 0;
        if (SUCCEEDED(window_range->GetText(ecReadOnly, 0, snapshot.data(), max_chars, &got)) &&
            got > 0) {
            snapshot.resize(got);
            if (snapshot != last_committed_text_) {
                ipc_.SendObserveEdit(snapshot);
            }
        }
        window_range->Release();
    }

    sel.range->Release();
    return S_OK;
}

}
