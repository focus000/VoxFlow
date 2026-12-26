#include "tsf_common.h"

namespace voxflow::tsf {

HINSTANCE g_dll_instance = nullptr;
std::atomic<long> g_dll_ref_count{0};

std::string WideToUtf8(const wchar_t *wstr, int wlen) noexcept {
    if (!wstr || wlen == 0) {
        return {};
    }
    int needed = WideCharToMultiByte(CP_UTF8, 0, wstr, wlen, nullptr, 0, nullptr, nullptr);
    if (needed <= 0) {
        return {};
    }
    std::string out(static_cast<size_t>(needed), '\0');
    WideCharToMultiByte(CP_UTF8, 0, wstr, wlen, out.data(), needed, nullptr, nullptr);
    if (wlen < 0 && !out.empty() && out.back() == '\0') {
        out.pop_back();
    }
    return out;
}

std::wstring Utf8ToWide(const char *utf8, int len) noexcept {
    if (!utf8 || len == 0) {
        return {};
    }
    int needed = MultiByteToWideChar(CP_UTF8, 0, utf8, len, nullptr, 0);
    if (needed <= 0) {
        return {};
    }
    std::wstring out(static_cast<size_t>(needed), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, utf8, len, out.data(), needed);
    if (len < 0 && !out.empty() && out.back() == L'\0') {
        out.pop_back();
    }
    return out;
}

namespace {

class VoxFlowClassFactory final : public IClassFactory {
public:
    VoxFlowClassFactory() noexcept : ref_count_(1) {
        DllAddRef();
    }

    ~VoxFlowClassFactory() noexcept {
        DllRelease();
    }

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void **ppvObj) override {
        if (!ppvObj) {
            return E_INVALIDARG;
        }
        if (IsEqualIID(riid, IID_IUnknown) || IsEqualIID(riid, IID_IClassFactory)) {
            *ppvObj = static_cast<IClassFactory *>(this);
            AddRef();
            return S_OK;
        }
        *ppvObj = nullptr;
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

    HRESULT STDMETHODCALLTYPE CreateInstance(IUnknown *pUnkOuter, REFIID riid, void **ppvObj) override {
        if (!ppvObj) {
            return E_INVALIDARG;
        }
        *ppvObj = nullptr;
        if (pUnkOuter != nullptr) {
            return CLASS_E_NOAGGREGATION;
        }
        auto *service = new (std::nothrow) VoxFlowTextService();
        if (!service) {
            return E_OUTOFMEMORY;
        }
        HRESULT hr = service->QueryInterface(riid, ppvObj);
        service->Release();
        return hr;
    }

    HRESULT STDMETHODCALLTYPE LockServer(WINBOOL fLock) override {
        if (fLock) {
            DllAddRef();
        } else {
            DllRelease();
        }
        return S_OK;
    }

private:
    std::atomic<ULONG> ref_count_;
};

LSTATUS WriteClsidToRoot(HKEY root_hive, const wchar_t *module_path) noexcept {
    wchar_t key_path[128] = {};
    wcscpy(key_path, L"Software\\Classes\\CLSID\\");
    wcscat(key_path, kClsidVoxFlowString);

    HKEY clsid_key = nullptr;
    LSTATUS st = RegCreateKeyExW(
        root_hive,
        key_path,
        0,
        nullptr,
        REG_OPTION_NON_VOLATILE,
        KEY_WRITE,
        nullptr,
        &clsid_key,
        nullptr);
    if (st != ERROR_SUCCESS) {
        return st;
    }

    RegSetValueExW(
        clsid_key,
        nullptr,
        0,
        REG_SZ,
        reinterpret_cast<const BYTE *>(kServiceDisplayName),
        static_cast<DWORD>((wcslen(kServiceDisplayName) + 1) * sizeof(wchar_t)));

    HKEY inproc_key = nullptr;
    st = RegCreateKeyExW(
        clsid_key,
        L"InprocServer32",
        0,
        nullptr,
        REG_OPTION_NON_VOLATILE,
        KEY_WRITE,
        nullptr,
        &inproc_key,
        nullptr);
    if (st == ERROR_SUCCESS) {
        RegSetValueExW(
            inproc_key,
            nullptr,
            0,
            REG_SZ,
            reinterpret_cast<const BYTE *>(module_path),
            static_cast<DWORD>((wcslen(module_path) + 1) * sizeof(wchar_t)));
        const wchar_t kThreadingModel[] = L"Apartment";
        RegSetValueExW(
            inproc_key,
            L"ThreadingModel",
            0,
            REG_SZ,
            reinterpret_cast<const BYTE *>(kThreadingModel),
            static_cast<DWORD>(sizeof(kThreadingModel)));
        RegCloseKey(inproc_key);
    }

    RegCloseKey(clsid_key);
    return st;
}

void DeleteClsidFromRoot(HKEY root_hive) noexcept {
    wchar_t inproc_path[160] = {};
    wcscpy(inproc_path, L"Software\\Classes\\CLSID\\");
    wcscat(inproc_path, kClsidVoxFlowString);
    wcscat(inproc_path, L"\\InprocServer32");
    RegDeleteKeyW(root_hive, inproc_path);

    wchar_t clsid_path[128] = {};
    wcscpy(clsid_path, L"Software\\Classes\\CLSID\\");
    wcscat(clsid_path, kClsidVoxFlowString);
    RegDeleteKeyW(root_hive, clsid_path);
}

const GUID kSupportedCategories[] = {
    GUID_TFCAT_TIP_KEYBOARD,
    kGuidTfcatTipcapImmersiveSupport,
    kGuidTfcatTipcapSystraySupport,
    kGuidTfcatTipcapSecureMode,
    kGuidTfcatTipcapUiElementEnabled,
    kGuidTfcatTipcapComless,
};

inline constexpr LANGID kSupportedLangIds[] = {
    MAKELANGID(LANG_ENGLISH, SUBLANG_ENGLISH_US),
    MAKELANGID(LANG_CHINESE, SUBLANG_CHINESE_SIMPLIFIED),
};

}

}

extern "C" WINBOOL WINAPI DllMain(HINSTANCE instance, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH) {
        voxflow::tsf::g_dll_instance = instance;
        DisableThreadLibraryCalls(instance);
    }
    return TRUE;
}

extern "C" HRESULT STDAPICALLTYPE DllGetClassObject(REFCLSID rclsid, REFIID riid, LPVOID *ppv) {
    if (!ppv) {
        return E_INVALIDARG;
    }
    *ppv = nullptr;
    if (!IsEqualCLSID(rclsid, voxflow::tsf::kClsidVoxFlowTextService)) {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    auto *factory = new (std::nothrow) voxflow::tsf::VoxFlowClassFactory();
    if (!factory) {
        return E_OUTOFMEMORY;
    }
    HRESULT hr = factory->QueryInterface(riid, ppv);
    factory->Release();
    return hr;
}

extern "C" HRESULT STDAPICALLTYPE DllCanUnloadNow(void) {
    return voxflow::tsf::g_dll_ref_count.load(std::memory_order_acquire) == 0 ? S_OK : S_FALSE;
}

extern "C" HRESULT STDAPICALLTYPE DllRegisterServer(void) {
    using namespace voxflow::tsf;

    wchar_t module_path[MAX_PATH] = {};
    DWORD path_len = GetModuleFileNameW(g_dll_instance, module_path, MAX_PATH);
    if (path_len == 0 || path_len >= MAX_PATH) {
        return E_FAIL;
    }

    LSTATUS reg_status = WriteClsidToRoot(HKEY_LOCAL_MACHINE, module_path);
    if (reg_status != ERROR_SUCCESS) {
        reg_status = WriteClsidToRoot(HKEY_CURRENT_USER, module_path);
        if (reg_status != ERROR_SUCCESS) {
            return SELFREG_E_CLASS;
        }
    }

    HRESULT co_hr = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    bool should_uninit = SUCCEEDED(co_hr);

    ITfInputProcessorProfileMgr *profile_mgr = nullptr;
    HRESULT hr = CoCreateInstance(
        CLSID_TF_InputProcessorProfiles,
        nullptr,
        CLSCTX_INPROC_SERVER,
        IID_ITfInputProcessorProfileMgr,
        reinterpret_cast<void **>(&profile_mgr));

    if (SUCCEEDED(hr) && profile_mgr) {
        const ULONG desc_len = static_cast<ULONG>(wcslen(kServiceDisplayName));
        const ULONG icon_len = static_cast<ULONG>(wcslen(module_path));
        for (LANGID lang : kSupportedLangIds) {
            HRESULT phr = profile_mgr->RegisterProfile(
                kClsidVoxFlowTextService,
                lang,
                kGuidVoxFlowProfile,
                kServiceDisplayName,
                desc_len,
                module_path,
                icon_len,
                0,
                nullptr,
                0,
                TRUE,
                0);
            if (FAILED(phr)) {
                phr = profile_mgr->RegisterProfile(
                    kClsidVoxFlowTextService,
                    lang,
                    kGuidVoxFlowProfile,
                    kServiceDisplayName,
                    desc_len,
                    module_path,
                    icon_len,
                    0,
                    nullptr,
                    0,
                    TRUE,
                    TF_RP_LOCALPROCESS);
            }
            if (FAILED(phr)) {
                hr = phr;
            }
        }
        profile_mgr->Release();
    }

    ITfCategoryMgr *cat_mgr = nullptr;
    if (SUCCEEDED(CoCreateInstance(
            CLSID_TF_CategoryMgr,
            nullptr,
            CLSCTX_INPROC_SERVER,
            IID_ITfCategoryMgr,
            reinterpret_cast<void **>(&cat_mgr))) &&
        cat_mgr) {
        for (const GUID &cat : kSupportedCategories) {
            cat_mgr->RegisterCategory(kClsidVoxFlowTextService, cat, kClsidVoxFlowTextService);
        }
        cat_mgr->Release();
    }

    if (should_uninit) {
        CoUninitialize();
    }
    return hr;
}

extern "C" HRESULT STDAPICALLTYPE DllUnregisterServer(void) {
    using namespace voxflow::tsf;

    HRESULT co_hr = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    bool should_uninit = SUCCEEDED(co_hr);

    ITfCategoryMgr *cat_mgr = nullptr;
    if (SUCCEEDED(CoCreateInstance(
            CLSID_TF_CategoryMgr,
            nullptr,
            CLSCTX_INPROC_SERVER,
            IID_ITfCategoryMgr,
            reinterpret_cast<void **>(&cat_mgr))) &&
        cat_mgr) {
        for (const GUID &cat : kSupportedCategories) {
            cat_mgr->UnregisterCategory(kClsidVoxFlowTextService, cat, kClsidVoxFlowTextService);
        }
        cat_mgr->Release();
    }

    ITfInputProcessorProfileMgr *profile_mgr = nullptr;
    if (SUCCEEDED(CoCreateInstance(
            CLSID_TF_InputProcessorProfiles,
            nullptr,
            CLSCTX_INPROC_SERVER,
            IID_ITfInputProcessorProfileMgr,
            reinterpret_cast<void **>(&profile_mgr))) &&
        profile_mgr) {
        for (LANGID lang : kSupportedLangIds) {
            profile_mgr->UnregisterProfile(kClsidVoxFlowTextService, lang, kGuidVoxFlowProfile, 0);
        }
        profile_mgr->Release();
    }

    if (should_uninit) {
        CoUninitialize();
    }

    DeleteClsidFromRoot(HKEY_LOCAL_MACHINE);
    DeleteClsidFromRoot(HKEY_CURRENT_USER);
    return S_OK;
}
