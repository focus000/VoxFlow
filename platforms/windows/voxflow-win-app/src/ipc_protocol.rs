use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

pub const IPC_MAGIC: u32 = 0x5354_4656;
pub const IPC_VERSION: u8 = 1;
pub const IPC_HEADER_BYTES: usize = 12;
pub const IPC_MAX_PAYLOAD_BYTES: usize = 65_536;

pub const OP_HELLO: u8 = 0x01;
pub const OP_FOCUS: u8 = 0x02;
pub const OP_KEY_EVENT: u8 = 0x03;
pub const OP_SURROUNDING: u8 = 0x04;
pub const OP_OBSERVE_EDIT: u8 = 0x05;
pub const OP_COMMIT_ACK: u8 = 0x06;

pub const OP_SET_PREEDIT: u8 = 0x81;
pub const OP_CLEAR_PREEDIT: u8 = 0x82;
pub const OP_COMMIT_TEXT: u8 = 0x83;
pub const OP_REPLACE_LAST_COMMIT: u8 = 0x84;
pub const OP_PING: u8 = 0x85;

pub const MOD_SHIFT: u16 = 0x0001;
pub const MOD_CTRL: u16 = 0x0002;
pub const MOD_ALT: u16 = 0x0004;
pub const MOD_WIN: u16 = 0x0008;

/// Screen-space caret rectangle reported by `ITfContextView::GetTextExt`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CaretScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl CaretScreenRect {
    pub const fn is_non_empty(self) -> bool {
        self.right > self.left && self.bottom > self.top
    }
}

/// Validated inbound frame sent from `voxflow_tsf.dll` to `voxflow-windows.exe`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TsfToDaemonMsg {
    Hello {
        client_pid: u32,
        win_session_id: u32,
        activate_flags: u32,
    },
    Focus {
        has_focus: bool,
        is_secure: bool,
        caret_rect: CaretScreenRect,
    },
    KeyEvent {
        vk: u16,
        modifiers: u16,
        is_down: bool,
    },
    Surrounding {
        before: String,
        selected: String,
        after: String,
    },
    ObserveEdit {
        edited_surrounding: String,
    },
    CommitAck {
        vox_session_id: u64,
        ok: bool,
    },
}

/// Outbound command frame sent from `voxflow-windows.exe` to `voxflow_tsf.dll`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonToTsfMsg {
    SetPreedit {
        vox_session_id: u64,
        text: String,
    },
    ClearPreedit {
        vox_session_id: u64,
    },
    CommitText {
        vox_session_id: u64,
        replace_selection: bool,
        text: String,
    },
    ReplaceLastCommit {
        vox_session_id: u64,
        old_text: String,
        new_text: String,
    },
    Ping {
        timestamp_ms: u64,
    },
}

/// Boundary parse errors for the `VFTS` Named Pipe wire protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcCodecError {
    IoError(String),
    BadMagic(u32),
    UnsupportedVersion(u8),
    PayloadTooLarge(u32),
    UnknownOpcode(u8),
    TruncatedPayload { opcode: u8, len: usize },
    InvalidUtf8 { opcode: u8 },
}

impl core::fmt::Display for IpcCodecError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::IoError(msg) => write!(f, "pipe I/O error: {msg}"),
            Self::BadMagic(m) => write!(f, "bad VFTS frame magic: 0x{m:08x}"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported VFTS version: {v}"),
            Self::PayloadTooLarge(n) => write!(f, "VFTS payload exceeds 64 KiB cap: {n}"),
            Self::UnknownOpcode(op) => write!(f, "unknown VFTS opcode: 0x{op:02x}"),
            Self::TruncatedPayload { opcode, len } => {
                write!(f, "truncated VFTS payload for opcode 0x{opcode:02x}: {len} bytes")
            }
            Self::InvalidUtf8 { opcode } => {
                write!(f, "invalid UTF-8 in VFTS opcode 0x{opcode:02x}")
            }
        }
    }
}

/// Formats the canonical per-session Named Pipe path `\\.\pipe\VoxFlowTSF_<SessionId>`.
pub fn named_pipe_path_for_session(win_session_id: u32) -> String {
    format!(r"\\.\pipe\VoxFlowTSF_{win_session_id}")
}

fn write_raw_frame<W: Write>(writer: &mut W, opcode: u8, payload: &[u8]) -> Result<(), IpcCodecError> {
    if payload.len() > IPC_MAX_PAYLOAD_BYTES {
        return Err(IpcCodecError::PayloadTooLarge(payload.len() as u32));
    }
    let mut header = [0_u8; IPC_HEADER_BYTES];
    header[0..4].copy_from_slice(&IPC_MAGIC.to_le_bytes());
    header[4] = IPC_VERSION;
    header[5] = opcode;
    header[6..8].copy_from_slice(&0_u16.to_le_bytes());
    header[8..12].copy_from_slice(&(payload.len() as u32).to_le_bytes());

    writer
        .write_all(&header)
        .and_then(|()| writer.write_all(payload))
        .map_err(|e| IpcCodecError::IoError(e.to_string()))
}

fn read_raw_frame<R: Read>(reader: &mut R) -> Result<(u8, Vec<u8>), IpcCodecError> {
    let mut header = [0_u8; IPC_HEADER_BYTES];
    reader
        .read_exact(&mut header)
        .map_err(|e| IpcCodecError::IoError(e.to_string()))?;

    let magic = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    if magic != IPC_MAGIC {
        return Err(IpcCodecError::BadMagic(magic));
    }
    let version = header[4];
    if version != IPC_VERSION {
        return Err(IpcCodecError::UnsupportedVersion(version));
    }
    let opcode = header[5];
    let len = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    if (len as usize) > IPC_MAX_PAYLOAD_BYTES {
        return Err(IpcCodecError::PayloadTooLarge(len));
    }

    let mut payload = vec![0_u8; len as usize];
    if len > 0 {
        reader
            .read_exact(&mut payload)
            .map_err(|e| IpcCodecError::IoError(e.to_string()))?;
    }
    Ok((opcode, payload))
}

fn truncate_utf8_at_char_boundary(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    &s[..idx]
}

/// Encodes a [`TsfToDaemonMsg`] frame into `writer`.
pub fn encode_tsf_to_daemon<W: Write>(
    writer: &mut W,
    msg: &TsfToDaemonMsg,
) -> Result<(), IpcCodecError> {
    match msg {
        TsfToDaemonMsg::Hello {
            client_pid,
            win_session_id,
            activate_flags,
        } => {
            let mut buf = [0_u8; 12];
            buf[0..4].copy_from_slice(&client_pid.to_le_bytes());
            buf[4..8].copy_from_slice(&win_session_id.to_le_bytes());
            buf[8..12].copy_from_slice(&activate_flags.to_le_bytes());
            write_raw_frame(writer, OP_HELLO, &buf)
        }
        TsfToDaemonMsg::Focus {
            has_focus,
            is_secure,
            caret_rect,
        } => {
            let mut buf = [0_u8; 20];
            buf[0] = u8::from(*has_focus);
            buf[1] = u8::from(*is_secure);
            buf[4..8].copy_from_slice(&caret_rect.left.to_le_bytes());
            buf[8..12].copy_from_slice(&caret_rect.top.to_le_bytes());
            buf[12..16].copy_from_slice(&caret_rect.right.to_le_bytes());
            buf[16..20].copy_from_slice(&caret_rect.bottom.to_le_bytes());
            write_raw_frame(writer, OP_FOCUS, &buf)
        }
        TsfToDaemonMsg::KeyEvent {
            vk,
            modifiers,
            is_down,
        } => {
            let mut buf = [0_u8; 8];
            buf[0..2].copy_from_slice(&vk.to_le_bytes());
            buf[2..4].copy_from_slice(&modifiers.to_le_bytes());
            buf[4] = u8::from(*is_down);
            write_raw_frame(writer, OP_KEY_EVENT, &buf)
        }
        TsfToDaemonMsg::Surrounding {
            before,
            selected,
            after,
        } => {
            let b = truncate_utf8_at_char_boundary(before, 16_384).as_bytes();
            let s = truncate_utf8_at_char_boundary(selected, 16_384).as_bytes();
            let a = truncate_utf8_at_char_boundary(after, 8_192).as_bytes();
            let mut buf = Vec::with_capacity(6 + b.len() + s.len() + a.len());
            buf.extend_from_slice(&(b.len() as u16).to_le_bytes());
            buf.extend_from_slice(&(s.len() as u16).to_le_bytes());
            buf.extend_from_slice(&(a.len() as u16).to_le_bytes());
            buf.extend_from_slice(b);
            buf.extend_from_slice(s);
            buf.extend_from_slice(a);
            write_raw_frame(writer, OP_SURROUNDING, &buf)
        }
        TsfToDaemonMsg::ObserveEdit { edited_surrounding } => {
            let bytes = truncate_utf8_at_char_boundary(edited_surrounding, 16_384).as_bytes();
            let mut buf = Vec::with_capacity(2 + bytes.len());
            buf.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
            buf.extend_from_slice(bytes);
            write_raw_frame(writer, OP_OBSERVE_EDIT, &buf)
        }
        TsfToDaemonMsg::CommitAck { vox_session_id, ok } => {
            let mut buf = [0_u8; 9];
            buf[0..8].copy_from_slice(&vox_session_id.to_le_bytes());
            buf[8] = u8::from(*ok);
            write_raw_frame(writer, OP_COMMIT_ACK, &buf)
        }
    }
}

/// Decodes and validates a [`TsfToDaemonMsg`] frame from `reader` at the IPC boundary.
pub fn decode_tsf_to_daemon<R: Read>(reader: &mut R) -> Result<TsfToDaemonMsg, IpcCodecError> {
    let (opcode, p) = read_raw_frame(reader)?;
    match opcode {
        OP_HELLO => {
            if p.len() < 12 {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            Ok(TsfToDaemonMsg::Hello {
                client_pid: u32::from_le_bytes([p[0], p[1], p[2], p[3]]),
                win_session_id: u32::from_le_bytes([p[4], p[5], p[6], p[7]]),
                activate_flags: u32::from_le_bytes([p[8], p[9], p[10], p[11]]),
            })
        }
        OP_FOCUS => {
            if p.len() < 20 {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            Ok(TsfToDaemonMsg::Focus {
                has_focus: p[0] != 0,
                is_secure: p[1] != 0,
                caret_rect: CaretScreenRect {
                    left: i32::from_le_bytes([p[4], p[5], p[6], p[7]]),
                    top: i32::from_le_bytes([p[8], p[9], p[10], p[11]]),
                    right: i32::from_le_bytes([p[12], p[13], p[14], p[15]]),
                    bottom: i32::from_le_bytes([p[16], p[17], p[18], p[19]]),
                },
            })
        }
        OP_KEY_EVENT => {
            if p.len() < 8 {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            Ok(TsfToDaemonMsg::KeyEvent {
                vk: u16::from_le_bytes([p[0], p[1]]),
                modifiers: u16::from_le_bytes([p[2], p[3]]),
                is_down: p[4] != 0,
            })
        }
        OP_SURROUNDING => {
            if p.len() < 6 {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            let b_len = u16::from_le_bytes([p[0], p[1]]) as usize;
            let s_len = u16::from_le_bytes([p[2], p[3]]) as usize;
            let a_len = u16::from_le_bytes([p[4], p[5]]) as usize;
            if 6 + b_len + s_len + a_len > p.len() {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            let b_end = 6 + b_len;
            let s_end = b_end + s_len;
            let a_end = s_end + a_len;
            let before = std::str::from_utf8(&p[6..b_end])
                .map_err(|_| IpcCodecError::InvalidUtf8 { opcode })?
                .to_owned();
            let selected = std::str::from_utf8(&p[b_end..s_end])
                .map_err(|_| IpcCodecError::InvalidUtf8 { opcode })?
                .to_owned();
            let after = std::str::from_utf8(&p[s_end..a_end])
                .map_err(|_| IpcCodecError::InvalidUtf8 { opcode })?
                .to_owned();
            Ok(TsfToDaemonMsg::Surrounding {
                before,
                selected,
                after,
            })
        }
        OP_OBSERVE_EDIT => {
            if p.len() < 2 {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            let u_len = u16::from_le_bytes([p[0], p[1]]) as usize;
            if 2 + u_len > p.len() {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            let edited_surrounding = std::str::from_utf8(&p[2..2 + u_len])
                .map_err(|_| IpcCodecError::InvalidUtf8 { opcode })?
                .to_owned();
            Ok(TsfToDaemonMsg::ObserveEdit { edited_surrounding })
        }
        OP_COMMIT_ACK => {
            if p.len() < 9 {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            Ok(TsfToDaemonMsg::CommitAck {
                vox_session_id: u64::from_le_bytes([
                    p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7],
                ]),
                ok: p[8] != 0,
            })
        }
        other => Err(IpcCodecError::UnknownOpcode(other)),
    }
}

/// Encodes a [`DaemonToTsfMsg`] command frame into `writer`.
pub fn encode_daemon_to_tsf<W: Write>(
    writer: &mut W,
    msg: &DaemonToTsfMsg,
) -> Result<(), IpcCodecError> {
    match msg {
        DaemonToTsfMsg::SetPreedit {
            vox_session_id,
            text,
        } => {
            let bytes = truncate_utf8_at_char_boundary(text, 32_768).as_bytes();
            let mut buf = Vec::with_capacity(10 + bytes.len());
            buf.extend_from_slice(&vox_session_id.to_le_bytes());
            buf.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
            buf.extend_from_slice(bytes);
            write_raw_frame(writer, OP_SET_PREEDIT, &buf)
        }
        DaemonToTsfMsg::ClearPreedit { vox_session_id } => {
            write_raw_frame(writer, OP_CLEAR_PREEDIT, &vox_session_id.to_le_bytes())
        }
        DaemonToTsfMsg::CommitText {
            vox_session_id,
            replace_selection,
            text,
        } => {
            let bytes = truncate_utf8_at_char_boundary(text, 32_768).as_bytes();
            let mut buf = Vec::with_capacity(11 + bytes.len());
            buf.extend_from_slice(&vox_session_id.to_le_bytes());
            buf.push(u8::from(*replace_selection));
            buf.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
            buf.extend_from_slice(bytes);
            write_raw_frame(writer, OP_COMMIT_TEXT, &buf)
        }
        DaemonToTsfMsg::ReplaceLastCommit {
            vox_session_id,
            old_text,
            new_text,
        } => {
            let old_b = truncate_utf8_at_char_boundary(old_text, 16_384).as_bytes();
            let new_b = truncate_utf8_at_char_boundary(new_text, 16_384).as_bytes();
            let mut buf = Vec::with_capacity(12 + old_b.len() + new_b.len());
            buf.extend_from_slice(&vox_session_id.to_le_bytes());
            buf.extend_from_slice(&(old_b.len() as u16).to_le_bytes());
            buf.extend_from_slice(&(new_b.len() as u16).to_le_bytes());
            buf.extend_from_slice(old_b);
            buf.extend_from_slice(new_b);
            write_raw_frame(writer, OP_REPLACE_LAST_COMMIT, &buf)
        }
        DaemonToTsfMsg::Ping { timestamp_ms } => {
            write_raw_frame(writer, OP_PING, &timestamp_ms.to_le_bytes())
        }
    }
}

/// Decodes and validates a [`DaemonToTsfMsg`] command frame from `reader`.
pub fn decode_daemon_to_tsf<R: Read>(reader: &mut R) -> Result<DaemonToTsfMsg, IpcCodecError> {
    let (opcode, p) = read_raw_frame(reader)?;
    match opcode {
        OP_SET_PREEDIT => {
            if p.len() < 10 {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            let vox_session_id =
                u64::from_le_bytes([p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]]);
            let t_len = u16::from_le_bytes([p[8], p[9]]) as usize;
            if 10 + t_len > p.len() {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            let text = std::str::from_utf8(&p[10..10 + t_len])
                .map_err(|_| IpcCodecError::InvalidUtf8 { opcode })?
                .to_owned();
            Ok(DaemonToTsfMsg::SetPreedit {
                vox_session_id,
                text,
            })
        }
        OP_CLEAR_PREEDIT => {
            if p.len() < 8 {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            let vox_session_id =
                u64::from_le_bytes([p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]]);
            Ok(DaemonToTsfMsg::ClearPreedit { vox_session_id })
        }
        OP_COMMIT_TEXT => {
            if p.len() < 11 {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            let vox_session_id =
                u64::from_le_bytes([p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]]);
            let replace_selection = p[8] != 0;
            let t_len = u16::from_le_bytes([p[9], p[10]]) as usize;
            if 11 + t_len > p.len() {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            let text = std::str::from_utf8(&p[11..11 + t_len])
                .map_err(|_| IpcCodecError::InvalidUtf8 { opcode })?
                .to_owned();
            Ok(DaemonToTsfMsg::CommitText {
                vox_session_id,
                replace_selection,
                text,
            })
        }
        OP_REPLACE_LAST_COMMIT => {
            if p.len() < 12 {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            let vox_session_id =
                u64::from_le_bytes([p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]]);
            let old_len = u16::from_le_bytes([p[8], p[9]]) as usize;
            let new_len = u16::from_le_bytes([p[10], p[11]]) as usize;
            if 12 + old_len + new_len > p.len() {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            let old_end = 12 + old_len;
            let new_end = old_end + new_len;
            let old_text = std::str::from_utf8(&p[12..old_end])
                .map_err(|_| IpcCodecError::InvalidUtf8 { opcode })?
                .to_owned();
            let new_text = std::str::from_utf8(&p[old_end..new_end])
                .map_err(|_| IpcCodecError::InvalidUtf8 { opcode })?
                .to_owned();
            Ok(DaemonToTsfMsg::ReplaceLastCommit {
                vox_session_id,
                old_text,
                new_text,
            })
        }
        OP_PING => {
            if p.len() < 8 {
                return Err(IpcCodecError::TruncatedPayload {
                    opcode,
                    len: p.len(),
                });
            }
            let timestamp_ms =
                u64::from_le_bytes([p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]]);
            Ok(DaemonToTsfMsg::Ping { timestamp_ms })
        }
        other => Err(IpcCodecError::UnknownOpcode(other)),
    }
}

/// Shared state tracking connected TSF clients and their latest focus/surrounding editor snapshots.
#[derive(Default)]
pub struct TsfServerState {
    pub active_client_id: Option<u64>,
    pub active_is_secure: bool,
    pub active_caret_rect: CaretScreenRect,
    pub before_text: String,
    pub selected_text: String,
    pub after_text: String,
    writers: Vec<(u64, Arc<Mutex<Box<dyn Write + Send>>>)>,
}

impl TsfServerState {
    pub fn has_focused_tsf_client(&self) -> bool {
        self.active_client_id.is_some()
    }

    pub fn register_writer(&mut self, client_id: u64, writer: Arc<Mutex<Box<dyn Write + Send>>>) {
        self.writers.push((client_id, writer));
    }

    pub fn unregister_client(&mut self, client_id: u64) {
        self.writers.retain(|(id, _)| *id != client_id);
        if self.active_client_id == Some(client_id) {
            self.active_client_id = None;
            self.before_text.clear();
            self.selected_text.clear();
            self.after_text.clear();
        }
    }

    pub fn send_to_focused(&mut self, msg: &DaemonToTsfMsg) -> io::Result<bool> {
        let Some(target_id) = self.active_client_id else {
            return Ok(false);
        };
        let Some((_, writer_arc)) = self.writers.iter().find(|(id, _)| *id == target_id).cloned() else {
            self.active_client_id = None;
            return Ok(false);
        };
        let mut guard = writer_arc.lock().expect("TSF pipe writer mutex poisoned");
        match encode_daemon_to_tsf(&mut *guard, msg) {
            Ok(()) => {
                let _ = guard.flush();
                Ok(true)
            }
            Err(err) => {
                self.unregister_client(target_id);
                Err(io::Error::new(io::ErrorKind::BrokenPipe, err.to_string()))
            }
        }
    }
}

#[cfg(windows)]
pub mod win32_pipe {
    use super::*;
    use crate::win32_abi::*;
    use core::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc::Sender;
    use std::thread;

    struct Win32PipeHandle(HANDLE);
    unsafe impl Send for Win32PipeHandle {}
    unsafe impl Sync for Win32PipeHandle {}

    impl Drop for Win32PipeHandle {
        fn drop(&mut self) {
            unsafe {
                if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                    let _ = DisconnectNamedPipe(self.0);
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    struct PipeReader {
        handle: Arc<Win32PipeHandle>,
    }

    impl Read for PipeReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let mut got: DWORD = 0;
            let ok = unsafe {
                ReadFile(
                    self.handle.0,
                    buf.as_mut_ptr().cast::<c_void>(),
                    buf.len().min(u32::MAX as usize) as DWORD,
                    &mut got,
                    core::ptr::null_mut(),
                )
            };
            if ok == FALSE {
                return Err(io::Error::last_os_error());
            }
            if got == 0 && !buf.is_empty() {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "TSF pipe closed"));
            }
            Ok(got as usize)
        }
    }

    struct PipeWriter {
        handle: Arc<Win32PipeHandle>,
    }

    impl Write for PipeWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let mut written: DWORD = 0;
            let ok = unsafe {
                WriteFile(
                    self.handle.0,
                    buf.as_ptr().cast::<c_void>(),
                    buf.len().min(u32::MAX as usize) as DWORD,
                    &mut written,
                    core::ptr::null_mut(),
                )
            };
            if ok == FALSE {
                return Err(io::Error::last_os_error());
            }
            Ok(written as usize)
        }

        fn flush(&mut self) -> io::Result<()> {
            let _ = unsafe { FlushFileBuffers(self.handle.0) };
            Ok(())
        }
    }

    pub fn current_windows_session_id() -> u32 {
        let mut sid: DWORD = 0;
        unsafe {
            let pid = GetCurrentProcessId();
            let _ = ProcessIdToSessionId(pid, &mut sid);
        }
        sid
    }

    pub struct TsfNamedPipeServer {
        pipe_path: String,
        stop: Arc<AtomicBool>,
    }

    impl TsfNamedPipeServer {
        pub fn spawn(
            state: Arc<Mutex<TsfServerState>>,
            inbound_tx: Sender<(u64, TsfToDaemonMsg)>,
        ) -> Self {
            let pipe_path = named_pipe_path_for_session(current_windows_session_id());
            let stop = Arc::new(AtomicBool::new(false));
            let stop_acceptor = Arc::clone(&stop);
            let path_clone = pipe_path.clone();

            thread::spawn(move || {
                static NEXT_CLIENT_ID: AtomicU64 = AtomicU64::new(1);
                let wide_name = to_wide_nul(&path_clone);

                while !stop_acceptor.load(Ordering::Acquire) {
                    let raw_pipe = unsafe {
                        CreateNamedPipeW(
                            wide_name.as_ptr(),
                            PIPE_ACCESS_DUPLEX,
                            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                            PIPE_UNLIMITED_INSTANCES,
                            65_536,
                            65_536,
                            50,
                            core::ptr::null_mut(),
                        )
                    };
                    if raw_pipe.is_null() || raw_pipe == INVALID_HANDLE_VALUE {
                        unsafe { Sleep(250) };
                        continue;
                    }

                    let connected = unsafe {
                        ConnectNamedPipe(raw_pipe, core::ptr::null_mut()) != FALSE
                            || GetLastError() == ERROR_PIPE_CONNECTED
                    };
                    if !connected || stop_acceptor.load(Ordering::Acquire) {
                        unsafe {
                            let _ = CloseHandle(raw_pipe);
                        }
                        continue;
                    }

                    let client_id = NEXT_CLIENT_ID.fetch_add(1, Ordering::Relaxed);
                    let shared_handle = Arc::new(Win32PipeHandle(raw_pipe));
                    let writer: Box<dyn Write + Send> = Box::new(PipeWriter {
                        handle: Arc::clone(&shared_handle),
                    });
                    if let Ok(mut guard) = state.lock() {
                        guard.register_writer(client_id, Arc::new(Mutex::new(writer)));
                    }

                    let state_client = Arc::clone(&state);
                    let tx_client = inbound_tx.clone();
                    let stop_client = Arc::clone(&stop_acceptor);
                    thread::spawn(move || {
                        let mut reader = PipeReader {
                            handle: shared_handle,
                        };
                        while !stop_client.load(Ordering::Acquire) {
                            match decode_tsf_to_daemon(&mut reader) {
                                Ok(msg) => {
                                    if let Ok(mut st) = state_client.lock() {
                                        match &msg {
                                            TsfToDaemonMsg::Hello { .. } => {
                                                if st.active_client_id.is_none() {
                                                    st.active_client_id = Some(client_id);
                                                }
                                            }
                                            TsfToDaemonMsg::Focus {
                                                has_focus,
                                                is_secure,
                                                caret_rect,
                                            } => {
                                                if *has_focus {
                                                    st.active_client_id = Some(client_id);
                                                    st.active_is_secure = *is_secure;
                                                    if caret_rect.is_non_empty() {
                                                        st.active_caret_rect = *caret_rect;
                                                    }
                                                } else if st.active_client_id == Some(client_id) {
                                                    st.active_client_id = None;
                                                }
                                            }
                                            TsfToDaemonMsg::Surrounding {
                                                before,
                                                selected,
                                                after,
                                            } => {
                                                st.active_client_id = Some(client_id);
                                                st.before_text = before.clone();
                                                st.selected_text = selected.clone();
                                                st.after_text = after.clone();
                                            }
                                            _ => {}
                                        }
                                    }
                                    if tx_client.send((client_id, msg)).is_err() {
                                        break;
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                        if let Ok(mut st) = state_client.lock() {
                            st.unregister_client(client_id);
                        }
                    });
                }
            });

            Self { pipe_path, stop }
        }

        pub fn pipe_path(&self) -> &str {
            &self.pipe_path
        }

        pub fn request_stop(&self) {
            self.stop.store(true, Ordering::Release);
        }
    }
}
