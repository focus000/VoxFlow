#include "tsf_common.h"

#include <cstdio>

namespace voxflow::tsf {

namespace {

void WriteLe16(uint8_t *dst, uint16_t val) noexcept {
    dst[0] = static_cast<uint8_t>(val & 0xFFu);
    dst[1] = static_cast<uint8_t>((val >> 8) & 0xFFu);
}

void WriteLe32(uint8_t *dst, uint32_t val) noexcept {
    dst[0] = static_cast<uint8_t>(val & 0xFFu);
    dst[1] = static_cast<uint8_t>((val >> 8) & 0xFFu);
    dst[2] = static_cast<uint8_t>((val >> 16) & 0xFFu);
    dst[3] = static_cast<uint8_t>((val >> 24) & 0xFFu);
}

void WriteLe64(uint8_t *dst, uint64_t val) noexcept {
    WriteLe32(dst, static_cast<uint32_t>(val & 0xFFFFFFFFull));
    WriteLe32(dst + 4, static_cast<uint32_t>((val >> 32) & 0xFFFFFFFFull));
}

uint16_t ReadLe16(const uint8_t *src) noexcept {
    return static_cast<uint16_t>(src[0]) | (static_cast<uint16_t>(src[1]) << 8);
}

uint32_t ReadLe32(const uint8_t *src) noexcept {
    return static_cast<uint32_t>(src[0]) |
           (static_cast<uint32_t>(src[1]) << 8) |
           (static_cast<uint32_t>(src[2]) << 16) |
           (static_cast<uint32_t>(src[3]) << 24);
}

uint64_t ReadLe64(const uint8_t *src) noexcept {
    return static_cast<uint64_t>(ReadLe32(src)) |
           (static_cast<uint64_t>(ReadLe32(src + 4)) << 32);
}

bool ReadExactBytes(HANDLE pipe, uint8_t *buf, uint32_t total) noexcept {
    uint32_t offset = 0;
    while (offset < total) {
        DWORD got = 0;
        if (!ReadFile(pipe, buf + offset, total - offset, &got, nullptr) || got == 0) {
            return false;
        }
        offset += got;
    }
    return true;
}

bool WriteExactBytes(HANDLE pipe, const uint8_t *buf, uint32_t total) noexcept {
    uint32_t offset = 0;
    while (offset < total) {
        DWORD written = 0;
        if (!WriteFile(pipe, buf + offset, total - offset, &written, nullptr) || written == 0) {
            return false;
        }
        offset += written;
    }
    return true;
}

}

IpcClient::IpcClient() noexcept
    : pipe_handle_(INVALID_HANDLE_VALUE),
      reader_thread_(nullptr),
      marshal_hwnd_(nullptr),
      win_session_id_(0),
      activate_flags_(0),
      stop_requested_(false) {
    InitializeCriticalSection(&write_lock_);
    ProcessIdToSessionId(GetCurrentProcessId(), &win_session_id_);
}

IpcClient::~IpcClient() noexcept {
    Stop();
    DeleteCriticalSection(&write_lock_);
}

void IpcClient::Start(HWND marshal_hwnd, DWORD activate_flags) noexcept {
    Stop();
    marshal_hwnd_ = marshal_hwnd;
    activate_flags_ = activate_flags;
    stop_requested_.store(false, std::memory_order_release);
    reader_thread_ = CreateThread(nullptr, 65536, &IpcClient::ReaderThreadProc, this, 0, nullptr);
}

void IpcClient::Stop() noexcept {
    stop_requested_.store(true, std::memory_order_release);

    EnterCriticalSection(&write_lock_);
    HANDLE to_cancel = pipe_handle_;
    ClosePipeLocked();
    LeaveCriticalSection(&write_lock_);

    if (reader_thread_) {
        if (to_cancel != INVALID_HANDLE_VALUE) {
            CancelSynchronousIo(reader_thread_);
        }
        WaitForSingleObject(reader_thread_, 150);
        CloseHandle(reader_thread_);
        reader_thread_ = nullptr;
    }
    marshal_hwnd_ = nullptr;
}

void IpcClient::ClosePipeLocked() noexcept {
    if (pipe_handle_ != INVALID_HANDLE_VALUE) {
        CloseHandle(pipe_handle_);
        pipe_handle_ = INVALID_HANDLE_VALUE;
    }
}

bool IpcClient::EnsureConnected() noexcept {
    if (pipe_handle_ != INVALID_HANDLE_VALUE) {
        return true;
    }
    if (stop_requested_.load(std::memory_order_acquire)) {
        return false;
    }

    wchar_t pipe_name[96] = {};
    _snwprintf(
        pipe_name,
        sizeof(pipe_name) / sizeof(pipe_name[0]) - 1,
        L"\\\\.\\pipe\\VoxFlowTSF_%lu",
        static_cast<unsigned long>(win_session_id_));

    HANDLE h = CreateFileW(
        pipe_name,
        GENERIC_READ | GENERIC_WRITE,
        0,
        nullptr,
        OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL,
        nullptr);
    if (h == INVALID_HANDLE_VALUE) {
        return false;
    }

    pipe_handle_ = h;

    uint8_t hello[12] = {};
    WriteLe32(hello, GetCurrentProcessId());
    WriteLe32(hello + 4, win_session_id_);
    WriteLe32(hello + 8, activate_flags_);

    uint8_t header[12] = {};
    WriteLe32(header, kIpcMagic);
    header[4] = kIpcVersion;
    header[5] = kOpHello;
    WriteLe16(header + 6, 0);
    WriteLe32(header + 8, sizeof(hello));

    if (!WriteExactBytes(pipe_handle_, header, sizeof(header)) ||
        !WriteExactBytes(pipe_handle_, hello, sizeof(hello))) {
        ClosePipeLocked();
        return false;
    }
    return true;
}

bool IpcClient::WriteFrame(uint8_t opcode, const uint8_t *payload, uint32_t len) noexcept {
    if (len > kIpcMaxPayloadBytes) {
        return false;
    }

    EnterCriticalSection(&write_lock_);
    if (!EnsureConnected()) {
        LeaveCriticalSection(&write_lock_);
        return false;
    }

    uint8_t header[12] = {};
    WriteLe32(header, kIpcMagic);
    header[4] = kIpcVersion;
    header[5] = opcode;
    WriteLe16(header + 6, 0);
    WriteLe32(header + 8, len);

    bool ok = WriteExactBytes(pipe_handle_, header, sizeof(header));
    if (ok && len > 0 && payload != nullptr) {
        ok = WriteExactBytes(pipe_handle_, payload, len);
    }
    if (!ok) {
        ClosePipeLocked();
    }
    LeaveCriticalSection(&write_lock_);
    return ok;
}

bool IpcClient::SendHello(DWORD activate_flags) noexcept {
    uint8_t buf[12] = {};
    WriteLe32(buf, GetCurrentProcessId());
    WriteLe32(buf + 4, win_session_id_);
    WriteLe32(buf + 8, activate_flags);
    return WriteFrame(kOpHello, buf, sizeof(buf));
}

bool IpcClient::SendFocus(bool has_focus, bool is_secure, const RECT &caret_rect) noexcept {
    uint8_t buf[20] = {};
    buf[0] = has_focus ? 1u : 0u;
    buf[1] = is_secure ? 1u : 0u;
    WriteLe32(buf + 4, static_cast<uint32_t>(caret_rect.left));
    WriteLe32(buf + 8, static_cast<uint32_t>(caret_rect.top));
    WriteLe32(buf + 12, static_cast<uint32_t>(caret_rect.right));
    WriteLe32(buf + 16, static_cast<uint32_t>(caret_rect.bottom));
    return WriteFrame(kOpFocus, buf, sizeof(buf));
}

bool IpcClient::SendKeyEvent(uint16_t vk, uint16_t modifiers, bool is_down) noexcept {
    uint8_t buf[8] = {};
    WriteLe16(buf, vk);
    WriteLe16(buf + 2, modifiers);
    buf[4] = is_down ? 1u : 0u;
    return WriteFrame(kOpKeyEvent, buf, sizeof(buf));
}

bool IpcClient::SendSurrounding(
    const std::wstring &before,
    const std::wstring &selected,
    const std::wstring &after) noexcept {
    std::string b8 = WideToUtf8(before.data(), static_cast<int>(before.size()));
    std::string s8 = WideToUtf8(selected.data(), static_cast<int>(selected.size()));
    std::string a8 = WideToUtf8(after.data(), static_cast<int>(after.size()));

    if (b8.size() > 16384) {
        b8.erase(0, b8.size() - 16384);
    }
    if (s8.size() > 16384) {
        s8.resize(16384);
    }
    if (a8.size() > 8192) {
        a8.resize(8192);
    }

    const size_t total = 6 + b8.size() + s8.size() + a8.size();
    std::vector<uint8_t> payload(total, 0);
    WriteLe16(payload.data(), static_cast<uint16_t>(b8.size()));
    WriteLe16(payload.data() + 2, static_cast<uint16_t>(s8.size()));
    WriteLe16(payload.data() + 4, static_cast<uint16_t>(a8.size()));
    size_t cursor = 6;
    if (!b8.empty()) {
        std::memcpy(payload.data() + cursor, b8.data(), b8.size());
        cursor += b8.size();
    }
    if (!s8.empty()) {
        std::memcpy(payload.data() + cursor, s8.data(), s8.size());
        cursor += s8.size();
    }
    if (!a8.empty()) {
        std::memcpy(payload.data() + cursor, a8.data(), a8.size());
    }
    return WriteFrame(kOpSurrounding, payload.data(), static_cast<uint32_t>(payload.size()));
}

bool IpcClient::SendObserveEdit(const std::wstring &edited_surrounding) noexcept {
    std::string utf8 = WideToUtf8(
        edited_surrounding.data(),
        static_cast<int>(edited_surrounding.size()));
    if (utf8.empty()) {
        return false;
    }
    if (utf8.size() > 16384) {
        utf8.resize(16384);
    }
    std::vector<uint8_t> payload(2 + utf8.size(), 0);
    WriteLe16(payload.data(), static_cast<uint16_t>(utf8.size()));
    std::memcpy(payload.data() + 2, utf8.data(), utf8.size());
    return WriteFrame(kOpObserveEdit, payload.data(), static_cast<uint32_t>(payload.size()));
}

bool IpcClient::SendCommitAck(uint64_t session_id, bool ok) noexcept {
    uint8_t buf[9] = {};
    WriteLe64(buf, session_id);
    buf[8] = ok ? 1u : 0u;
    return WriteFrame(kOpCommitAck, buf, sizeof(buf));
}

DWORD WINAPI IpcClient::ReaderThreadProc(LPVOID param) noexcept {
    auto *self = static_cast<IpcClient *>(param);
    self->ReaderLoop();
    return 0;
}

void IpcClient::ReaderLoop() noexcept {
    std::vector<uint8_t> payload;
    payload.reserve(1024);

    while (!stop_requested_.load(std::memory_order_acquire)) {
        HANDLE local_pipe = INVALID_HANDLE_VALUE;
        EnterCriticalSection(&write_lock_);
        if (EnsureConnected()) {
            local_pipe = pipe_handle_;
        }
        LeaveCriticalSection(&write_lock_);

        if (local_pipe == INVALID_HANDLE_VALUE) {
            Sleep(250);
            continue;
        }

        uint8_t header[12] = {};
        if (!ReadExactBytes(local_pipe, header, sizeof(header))) {
            EnterCriticalSection(&write_lock_);
            if (pipe_handle_ == local_pipe) {
                ClosePipeLocked();
            }
            LeaveCriticalSection(&write_lock_);
            Sleep(120);
            continue;
        }

        uint32_t magic = ReadLe32(header);
        uint8_t version = header[4];
        uint8_t opcode = header[5];
        uint32_t len = ReadLe32(header + 8);
        if (magic != kIpcMagic || version != kIpcVersion || len > kIpcMaxPayloadBytes) {
            EnterCriticalSection(&write_lock_);
            if (pipe_handle_ == local_pipe) {
                ClosePipeLocked();
            }
            LeaveCriticalSection(&write_lock_);
            continue;
        }

        payload.resize(len);
        if (len > 0 && !ReadExactBytes(local_pipe, payload.data(), len)) {
            EnterCriticalSection(&write_lock_);
            if (pipe_handle_ == local_pipe) {
                ClosePipeLocked();
            }
            LeaveCriticalSection(&write_lock_);
            continue;
        }

        HWND target_hwnd = marshal_hwnd_;
        if (!target_hwnd || opcode == kOpPing) {
            continue;
        }

        auto *cmd = new (std::nothrow) DaemonCommand();
        if (!cmd) {
            continue;
        }

        bool valid = false;
        if (opcode == kOpSetPreedit && len >= 10) {
            cmd->kind = DaemonCmdKind::SetPreedit;
            cmd->session_id = ReadLe64(payload.data());
            uint16_t text_len = ReadLe16(payload.data() + 8);
            if (static_cast<uint32_t>(10 + text_len) <= len) {
                cmd->primary_text = Utf8ToWide(
                    reinterpret_cast<const char *>(payload.data() + 10),
                    static_cast<int>(text_len));
                valid = true;
            }
        } else if (opcode == kOpClearPreedit && len >= 8) {
            cmd->kind = DaemonCmdKind::ClearPreedit;
            cmd->session_id = ReadLe64(payload.data());
            valid = true;
        } else if (opcode == kOpCommitText && len >= 11) {
            cmd->kind = DaemonCmdKind::CommitText;
            cmd->session_id = ReadLe64(payload.data());
            cmd->replace_selection = payload[8] != 0;
            uint16_t text_len = ReadLe16(payload.data() + 9);
            if (static_cast<uint32_t>(11 + text_len) <= len) {
                cmd->primary_text = Utf8ToWide(
                    reinterpret_cast<const char *>(payload.data() + 11),
                    static_cast<int>(text_len));
                valid = true;
            }
        } else if (opcode == kOpReplaceLastCommit && len >= 12) {
            cmd->kind = DaemonCmdKind::ReplaceLastCommit;
            cmd->session_id = ReadLe64(payload.data());
            uint16_t old_len = ReadLe16(payload.data() + 8);
            uint16_t new_len = ReadLe16(payload.data() + 10);
            if (static_cast<uint32_t>(12 + old_len + new_len) <= len) {
                cmd->primary_text = Utf8ToWide(
                    reinterpret_cast<const char *>(payload.data() + 12),
                    static_cast<int>(old_len));
                cmd->secondary_text = Utf8ToWide(
                    reinterpret_cast<const char *>(payload.data() + 12 + old_len),
                    static_cast<int>(new_len));
                valid = true;
            }
        }

        // TSF ITfContext objects live in the application's UI STA; marshal pipe commands via HWND_MESSAGE.
        if (!valid || !PostMessageW(target_hwnd, kWmDaemonCommand, 0, reinterpret_cast<LPARAM>(cmd))) {
            delete cmd;
        }
    }
}

}
