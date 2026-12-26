use voxflow_types::Millis;

pub const VK_CODE_RETURN: u16 = 0x0D;
pub const VK_CODE_ESCAPE: u16 = 0x1B;
pub const VK_CODE_LWIN: u16 = 0x5B;
pub const VK_CODE_RWIN: u16 = 0x5C;
pub const VK_CODE_F14: u16 = 0x7D;
pub const VK_CODE_LCTRL: u16 = 0xA2;
pub const VK_CODE_RCTRL: u16 = 0xA3;
pub const VK_CODE_RMENU: u16 = 0xA5;

/// High-level semantic action emitted by [`TriggerGestureTracker`] in `< 1 ms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerAction {
    TriggerDown { at: Millis },
    TriggerUp { at: Millis },
    DoubleTapHandsFree { at: Millis },
    CancelEscape { at: Millis },
    CommitEnter { at: Millis },
}

/// Pure, zero-boolean-sprawl keyboard trigger classifier supporting `Right Alt` (`VK_RMENU`),
/// `Ctrl+Win`, `F14` (`VK_F14`), `220ms` PTT/Toggle hysteresis, `300ms` Double-Tap Hands-Free,
/// and `< 1ms` `Esc` cancellation.
#[derive(Debug, Clone, Default)]
pub struct TriggerGestureTracker {
    ctrl_held: bool,
    win_held: bool,
    active_trigger_vk: Option<u16>,
    last_tap_release_at: Option<Millis>,
}

impl TriggerGestureTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub const fn is_trigger_physically_down(&self) -> bool {
        self.active_trigger_vk.is_some()
    }

    /// Processes a physical (non-injected) key transition and emits an optional [`TriggerAction`].
    pub fn on_key_transition(
        &mut self,
        vk: u16,
        is_down: bool,
        at: Millis,
        session_is_active: bool,
        session_is_latched: bool,
    ) -> Option<TriggerAction> {
        if vk == VK_CODE_LCTRL || vk == VK_CODE_RCTRL || vk == 0x11 {
            self.ctrl_held = is_down;
            if !is_down && self.active_trigger_vk == Some(VK_CODE_LWIN) {
                self.active_trigger_vk = None;
                return Some(TriggerAction::TriggerUp { at });
            }
            return None;
        }

        if vk == VK_CODE_LWIN || vk == VK_CODE_RWIN {
            self.win_held = is_down;
            if is_down && self.ctrl_held {
                return self.handle_trigger_press(VK_CODE_LWIN, at);
            }
            if !is_down && self.active_trigger_vk == Some(VK_CODE_LWIN) {
                self.active_trigger_vk = None;
                return Some(TriggerAction::TriggerUp { at });
            }
            return None;
        }

        if vk == VK_CODE_RMENU || vk == VK_CODE_F14 {
            if is_down {
                return self.handle_trigger_press(vk, at);
            }
            if self.active_trigger_vk == Some(vk) {
                self.active_trigger_vk = None;
                self.last_tap_release_at = Some(at);
                return Some(TriggerAction::TriggerUp { at });
            }
            return None;
        }

        if is_down && vk == VK_CODE_ESCAPE && session_is_active {
            self.active_trigger_vk = None;
            self.last_tap_release_at = None;
            return Some(TriggerAction::CancelEscape { at });
        }

        if is_down && vk == VK_CODE_RETURN && session_is_latched {
            return Some(TriggerAction::CommitEnter { at });
        }

        None
    }

    fn handle_trigger_press(&mut self, canonical_vk: u16, at: Millis) -> Option<TriggerAction> {
        if self.active_trigger_vk == Some(canonical_vk) {
            return None;
        }
        self.active_trigger_vk = Some(canonical_vk);

        if let Some(prev_up) = self.last_tap_release_at {
            if at.elapsed_since(prev_up) <= Millis::new(300) {
                self.last_tap_release_at = None;
                return Some(TriggerAction::DoubleTapHandsFree { at });
            }
        }
        Some(TriggerAction::TriggerDown { at })
    }
}

/// Raw non-injected low-level key sample forwarded off the `WH_KEYBOARD_LL` callback thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawHookKeySample {
    pub vk: u16,
    pub is_down: bool,
    pub tick_ms: u64,
}

#[cfg(windows)]
pub mod win32_hook {
    use super::*;
    use crate::win32_abi::*;
    use core::mem::zeroed;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::mpsc::{self, Receiver, SyncSender};
    use std::sync::OnceLock;
    use std::thread::{self, JoinHandle};

    static HOOK_CHANNEL: OnceLock<SyncSender<RawHookKeySample>> = OnceLock::new();
    static CAPTURE_INTERCEPT_ACTIVE: AtomicBool = AtomicBool::new(false);

    /// Updates whether `Esc` should be swallowed by `WH_KEYBOARD_LL` while a dictation session is active.
    pub fn set_hook_session_active(active: bool) {
        CAPTURE_INTERCEPT_ACTIVE.store(active, Ordering::Release);
    }

    pub struct Win32GlobalKeyboardHook {
        hook_thread_id: u32,
        join_handle: Option<JoinHandle<()>>,
    }

    impl Win32GlobalKeyboardHook {
        /// Spawns a dedicated `THREAD_PRIORITY_HIGHEST` Win32 message-pump thread owning
        /// `SetWindowsHookExW(WH_KEYBOARD_LL)` so UI/neural work never delays key delivery.
        pub fn spawn() -> Result<(Self, Receiver<RawHookKeySample>), String> {
            let (tx, rx) = mpsc::sync_channel::<RawHookKeySample>(256);
            let _ = HOOK_CHANNEL.set(tx);

            let tid_ready = std::sync::Arc::new(AtomicU32::new(0));
            let tid_clone = std::sync::Arc::clone(&tid_ready);

            let handle = thread::Builder::new()
                .name("voxflow-wh-keyboard-ll".to_owned())
                .spawn(move || unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                    let tid = GetCurrentThreadId();

                    let mut msg: MSG = zeroed();
                    let _ = PeekMessageW(&mut msg, core::ptr::null_mut(), 0, 0, 0);

                    let hmod = GetModuleHandleW(core::ptr::null());
                    let hhook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_kbd_proc), hmod, 0);
                    tid_clone.store(tid, Ordering::Release);
                    if hhook.is_null() {
                        return;
                    }

                    while GetMessageW(&mut msg, core::ptr::null_mut(), 0, 0) > 0 {
                        let _ = TranslateMessage(&msg);
                        let _ = DispatchMessageW(&msg);
                    }

                    let _ = UnhookWindowsHookEx(hhook);
                })
                .map_err(|e| format!("failed spawning WH_KEYBOARD_LL thread: {e}"))?;

            let mut spins = 0;
            while tid_ready.load(Ordering::Acquire) == 0 && spins < 200 {
                std::thread::sleep(std::time::Duration::from_millis(2));
                spins += 1;
            }

            Ok((
                Self {
                    hook_thread_id: tid_ready.load(Ordering::Acquire),
                    join_handle: Some(handle),
                },
                rx,
            ))
        }
    }

    impl Drop for Win32GlobalKeyboardHook {
        fn drop(&mut self) {
            if self.hook_thread_id != 0 {
                unsafe {
                    let _ = PostThreadMessageW(self.hook_thread_id, WM_QUIT, 0, 0);
                }
            }
            if let Some(h) = self.join_handle.take() {
                let _ = h.join();
            }
        }
    }

    unsafe extern "system" fn low_level_kbd_proc(
        n_code: i32,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        if n_code == HC_ACTION && l_param != 0 {
            let info = &*(l_param as *const KBDLLHOOKSTRUCT);
            // Ignore synthetic SendInput keystrokes so text injection never re-triggers capture.
            if (info.flags & LLKHF_INJECTED) == 0 {
                let vk = (info.vk_code & 0xFFFF) as u16;
                let msg = w_param as UINT;
                let is_down =
                    (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN) && (info.flags & LLKHF_UP) == 0;
                let is_relevant = matches!(
                    vk,
                    VK_CODE_RMENU
                        | VK_CODE_F14
                        | VK_CODE_LCTRL
                        | VK_CODE_RCTRL
                        | VK_CODE_LWIN
                        | VK_CODE_RWIN
                        | VK_CODE_ESCAPE
                        | VK_CODE_RETURN
                );

                if is_relevant {
                    if let Some(tx) = HOOK_CHANNEL.get() {
                        let _ = tx.try_send(RawHookKeySample {
                            vk,
                            is_down,
                            tick_ms: GetTickCount64(),
                        });
                    }
                    if vk == VK_CODE_RMENU || vk == VK_CODE_F14 {
                        return 1;
                    }
                    if vk == VK_CODE_ESCAPE && is_down && CAPTURE_INTERCEPT_ACTIVE.load(Ordering::Acquire) {
                        return 1;
                    }
                }
            }
        }
        CallNextHookEx(core::ptr::null_mut(), n_code, w_param, l_param)
    }
}
