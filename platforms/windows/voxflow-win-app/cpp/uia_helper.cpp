#include <windows.h>
#include <ole2.h>
#include <oleauto.h>
#include <uiautomation.h>

#include <cstdint>
#include <cwchar>

extern "C" int32_t vf_win32_query_uia_focus(
    uint8_t *out_is_password,
    wchar_t *out_selection,
    uint32_t max_chars,
    uint32_t *out_selection_len) noexcept {
    if (out_is_password) {
        *out_is_password = 0;
    }
    if (out_selection_len) {
        *out_selection_len = 0;
    }
    if (out_selection && max_chars > 0) {
        out_selection[0] = L'\0';
    }

    HRESULT co_hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    bool should_uninit = SUCCEEDED(co_hr);

    IUIAutomation *uia = nullptr;
    HRESULT hr = CoCreateInstance(
        CLSID_CUIAutomation,
        nullptr,
        CLSCTX_INPROC_SERVER,
        IID_IUIAutomation,
        reinterpret_cast<void **>(&uia));
    if (FAILED(hr) || !uia) {
        if (should_uninit) {
            CoUninitialize();
        }
        return -1;
    }

    IUIAutomationElement *focused = nullptr;
    hr = uia->GetFocusedElement(&focused);
    if (SUCCEEDED(hr) && focused) {
        WINBOOL is_pw = FALSE;
        if (SUCCEEDED(focused->get_CurrentIsPassword(&is_pw)) && is_pw != FALSE) {
            if (out_is_password) {
                *out_is_password = 1;
            }
        }

        if (out_selection && max_chars > 1 && (!out_is_password || *out_is_password == 0)) {
            IUnknown *pat_unk = nullptr;
            if (SUCCEEDED(focused->GetCurrentPattern(UIA_TextPatternId, &pat_unk)) && pat_unk) {
                IUIAutomationTextPattern *text_pat = nullptr;
                if (SUCCEEDED(pat_unk->QueryInterface(
                        IID_IUIAutomationTextPattern,
                        reinterpret_cast<void **>(&text_pat))) &&
                    text_pat) {
                    IUIAutomationTextRangeArray *ranges = nullptr;
                    if (SUCCEEDED(text_pat->GetSelection(&ranges)) && ranges) {
                        int count = 0;
                        if (SUCCEEDED(ranges->get_Length(&count)) && count > 0) {
                            IUIAutomationTextRange *first_range = nullptr;
                            if (SUCCEEDED(ranges->GetElement(0, &first_range)) && first_range) {
                                BSTR bstr = nullptr;
                                if (SUCCEEDED(first_range->GetText(
                                        static_cast<int>(max_chars - 1),
                                        &bstr)) &&
                                    bstr) {
                                    UINT blen = SysStringLen(bstr);
                                    if (blen >= max_chars) {
                                        blen = max_chars - 1;
                                    }
                                    std::wmemcpy(out_selection, bstr, blen);
                                    out_selection[blen] = L'\0';
                                    if (out_selection_len) {
                                        *out_selection_len = static_cast<uint32_t>(blen);
                                    }
                                    SysFreeString(bstr);
                                }
                                first_range->Release();
                            }
                        }
                        ranges->Release();
                    }
                    text_pat->Release();
                }
                pat_unk->Release();
            }
        }
        focused->Release();
    }

    uia->Release();
    if (should_uninit) {
        CoUninitialize();
    }
    return SUCCEEDED(hr) ? 0 : -2;
}
