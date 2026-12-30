use core::ffi::{c_char, c_void, CStr};
use core::mem::{offset_of, size_of};
use std::ffi::CString;
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicUsize, Ordering};

use voxflow_ffi::{
    vf_clear_last_error, vf_ffi_abi_version, vf_last_error_copy, vf_last_error_ptr,
    vf_session_cancel, vf_session_create, vf_session_current_id, vf_session_destroy,
    vf_session_double_tap, vf_session_feed_preroll_pcm, vf_session_get_hud_snapshot,
    vf_session_history_count, vf_session_is_mic_active, vf_session_mic_disconnected,
    vf_session_observation_count, vf_session_observe_surrounding_edit,
    vf_session_pop_observation_json, vf_session_push_audio, vf_session_set_hotwords_json,
    vf_session_state_tag, vf_session_tick_timer, vf_session_trigger_down, vf_session_trigger_up,
    vf_session_undo, VfClientCallbacks, VfContextSnapshot, VfHudSnapshot, VfNeuralBackendVTable,
    VfSessionHandle, VF_ABI_VERSION, VF_CONTEXT_CHAT_MESSAGING, VF_CONTEXT_PROSE_DOCUMENT,
    VF_CONTEXT_SELECTED_TEXT_COMMAND, VF_ERR_BUFFER_TOO_SMALL, VF_ERR_INJECTION_REJECTED,
    VF_ERR_INVALID_VALUE, VF_HUD_COMPACT_176X40, VF_HUD_GHOST_380X88, VF_OK,
    VF_STATE_CAPTURING, VF_STATE_COMMITTED_WATCH, VF_STATE_IDLE, VF_STATE_NOTICE,
};

struct MockAneContext {
    samples_pushed: usize,
    resets: usize,
    force_large_output: bool,
    destroy_counter: *const AtomicUsize,
}

unsafe extern "C" fn mock_ane_vad_prob(
    _user_data: *mut c_void,
    pcm_f32: *const f32,
    sample_count: usize,
    _sample_rate_hz: u32,
    out_speech_prob: *mut f32,
) -> i32 {
    let slice = unsafe { slice::from_raw_parts(pcm_f32, sample_count) };
    let energy: f32 = slice.iter().map(|s| s * s).sum::<f32>() / (sample_count.max(1) as f32);
    unsafe {
        *out_speech_prob = if energy > 1e-4 { 0.94 } else { 0.03 };
    }
    VF_OK
}

unsafe extern "C" fn mock_ane_stream_push(
    user_data: *mut c_void,
    _pcm_f32: *const f32,
    sample_count: usize,
    _sample_rate_hz: u32,
    out_partial_utf8: *mut c_char,
    out_cap: usize,
    out_written: *mut usize,
) -> i32 {
    let ctx = unsafe { &mut *user_data.cast::<MockAneContext>() };
    ctx.samples_pushed += sample_count;
    let partial = if ctx.samples_pushed >= 1_600 {
        "uh send vox flow at 3 wait no 4pm"
    } else {
        ""
    };
    let bytes = partial.as_bytes();
    unsafe {
        *out_written = bytes.len();
    }
    if bytes.len() > out_cap {
        return VF_ERR_BUFFER_TOO_SMALL;
    }
    if !bytes.is_empty() {
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out_partial_utf8.cast::<u8>(), bytes.len());
        }
    }
    VF_OK
}

unsafe extern "C" fn mock_ane_stream_reset(user_data: *mut c_void) -> i32 {
    let ctx = unsafe { &mut *user_data.cast::<MockAneContext>() };
    ctx.samples_pushed = 0;
    ctx.resets += 1;
    VF_OK
}

unsafe extern "C" fn mock_ane_final_transcribe(
    user_data: *mut c_void,
    out_final_utf8: *mut c_char,
    out_cap: usize,
    out_written: *mut usize,
) -> i32 {
    let ctx = unsafe { &mut *user_data.cast::<MockAneContext>() };
    let text = if ctx.force_large_output {
        (0..2_500).map(|i| format!("token{i} ")).collect::<String>()
    } else if ctx.samples_pushed > 0 {
        "uh send vox flow tomorrow at 3 wait no 4pm".to_owned()
    } else {
        String::new()
    };
    let bytes = text.as_bytes();
    unsafe {
        *out_written = bytes.len();
    }
    if bytes.len() > out_cap {
        return VF_ERR_BUFFER_TOO_SMALL;
    }
    if !bytes.is_empty() {
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out_final_utf8.cast::<u8>(), bytes.len());
        }
    }
    VF_OK
}

unsafe extern "C" fn mock_ane_neural_polish(
    _user_data: *mut c_void,
    raw_utf8: *const c_char,
    raw_len: usize,
    profile_tag: u32,
    selected_utf8: *const c_char,
    selected_len: usize,
    _is_secure_field: bool,
    out_polished_utf8: *mut c_char,
    out_cap: usize,
    out_written: *mut usize,
) -> i32 {
    let raw = unsafe {
        core::str::from_utf8(slice::from_raw_parts(raw_utf8.cast::<u8>(), raw_len)).unwrap()
    };
    let selected = unsafe {
        core::str::from_utf8(slice::from_raw_parts(
            selected_utf8.cast::<u8>(),
            selected_len,
        ))
        .unwrap()
    };

    let polished = if profile_tag == VF_CONTEXT_SELECTED_TEXT_COMMAND && !selected.is_empty() {
        format!("Rewritten({selected}): {raw}")
    } else if raw.contains("wait no 4pm") {
        "Send Vox Flow tomorrow at 4:00 PM".to_owned()
    } else {
        raw.trim().to_owned()
    };

    let bytes = polished.as_bytes();
    unsafe {
        *out_written = bytes.len();
    }
    if bytes.len() > out_cap {
        return VF_ERR_BUFFER_TOO_SMALL;
    }
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), out_polished_utf8.cast::<u8>(), bytes.len());
    }
    VF_OK
}

unsafe extern "C" fn mock_ane_destroy(user_data: *mut c_void) {
    if !user_data.is_null() {
        let boxed = unsafe { Box::from_raw(user_data.cast::<MockAneContext>()) };
        unsafe {
            (*boxed.destroy_counter).fetch_add(1, Ordering::SeqCst);
        }
    }
}

struct MockHostClient {
    preedit: String,
    editor: String,
    clipboard: String,
    reject_commit: bool,
    commits: Vec<(String, bool)>,
    replacements: Vec<(String, String)>,
    hud_snapshots: Vec<VfHudSnapshot>,
    destroy_counter: *const AtomicUsize,
}

unsafe extern "C" fn host_on_set_preedit(
    user_data: *mut c_void,
    utf8_ptr: *const c_char,
    utf8_len: usize,
) -> i32 {
    let host = unsafe { &mut *user_data.cast::<MockHostClient>() };
    let c_str = unsafe { CStr::from_ptr(utf8_ptr) }.to_str().unwrap();
    let slice_str =
        unsafe { core::str::from_utf8(slice::from_raw_parts(utf8_ptr.cast::<u8>(), utf8_len)) }
            .unwrap();
    assert_eq!(c_str, slice_str);
    host.preedit = slice_str.to_owned();
    VF_OK
}

unsafe extern "C" fn host_on_clear_preedit(user_data: *mut c_void) -> i32 {
    let host = unsafe { &mut *user_data.cast::<MockHostClient>() };
    host.preedit.clear();
    VF_OK
}

unsafe extern "C" fn host_on_commit_text(
    user_data: *mut c_void,
    utf8_ptr: *const c_char,
    utf8_len: usize,
    replace_selection: bool,
) -> i32 {
    let host = unsafe { &mut *user_data.cast::<MockHostClient>() };
    if host.reject_commit {
        return VF_ERR_INJECTION_REJECTED;
    }
    let text =
        unsafe { core::str::from_utf8(slice::from_raw_parts(utf8_ptr.cast::<u8>(), utf8_len)) }
            .unwrap()
            .to_owned();
    if replace_selection {
        host.editor.clone_from(&text);
    } else {
        host.editor.push_str(&text);
    }
    host.commits.push((text, replace_selection));
    VF_OK
}

unsafe extern "C" fn host_on_replace_last_commit(
    user_data: *mut c_void,
    old_utf8_ptr: *const c_char,
    old_utf8_len: usize,
    new_utf8_ptr: *const c_char,
    new_utf8_len: usize,
) -> i32 {
    let host = unsafe { &mut *user_data.cast::<MockHostClient>() };
    let old_s = unsafe {
        core::str::from_utf8(slice::from_raw_parts(old_utf8_ptr.cast::<u8>(), old_utf8_len))
    }
    .unwrap();
    let new_s = unsafe {
        core::str::from_utf8(slice::from_raw_parts(new_utf8_ptr.cast::<u8>(), new_utf8_len))
    }
    .unwrap();
    if let Some(idx) = host.editor.rfind(old_s) {
        host.editor.replace_range(idx..idx + old_s.len(), new_s);
    }
    host.replacements.push((old_s.to_owned(), new_s.to_owned()));
    VF_OK
}

unsafe extern "C" fn host_on_hud_update(user_data: *mut c_void, snapshot: *const VfHudSnapshot) {
    let host = unsafe { &mut *user_data.cast::<MockHostClient>() };
    let snap = unsafe { *snapshot };
    assert!(!snap.can_take_focus, "NoFocusSteal violated in VfHudSnapshot");
    host.hud_snapshots.push(snap);
}

unsafe extern "C" fn host_on_clipboard_fallback(
    user_data: *mut c_void,
    utf8_ptr: *const c_char,
    utf8_len: usize,
) -> i32 {
    let host = unsafe { &mut *user_data.cast::<MockHostClient>() };
    let text =
        unsafe { core::str::from_utf8(slice::from_raw_parts(utf8_ptr.cast::<u8>(), utf8_len)) }
            .unwrap();
    host.clipboard = text.to_owned();
    VF_OK
}

unsafe extern "C" fn host_destroy(user_data: *mut c_void) {
    if !user_data.is_null() {
        let _ = unsafe { (*(*user_data.cast::<MockHostClient>()).destroy_counter).fetch_add(1, Ordering::SeqCst) };
    }
}

fn make_ane_vtable(ctx: *mut MockAneContext) -> VfNeuralBackendVTable {
    VfNeuralBackendVTable {
        user_data: ctx.cast::<c_void>(),
        vad_frame_samples: 512,
        vad_sample_rate_hz: 16_000,
        vad_prob: Some(mock_ane_vad_prob),
        stream_push_pcm: Some(mock_ane_stream_push),
        stream_reset: Some(mock_ane_stream_reset),
        final_transcribe: Some(mock_ane_final_transcribe),
        neural_polish: Some(mock_ane_neural_polish),
        destroy: Some(mock_ane_destroy),
    }
}

fn make_client_callbacks(host: *mut MockHostClient) -> VfClientCallbacks {
    VfClientCallbacks {
        user_data: host.cast::<c_void>(),
        on_set_preedit: Some(host_on_set_preedit),
        on_clear_preedit: Some(host_on_clear_preedit),
        on_commit_text: Some(host_on_commit_text),
        on_replace_last_commit: Some(host_on_replace_last_commit),
        on_hud_update: Some(host_on_hud_update),
        on_clipboard_fallback: Some(host_on_clipboard_fallback),
        destroy: Some(host_destroy),
    }
}

#[test]
fn c99_hud_snapshot_struct_layout_has_zero_hidden_padding() {
    assert_eq!(vf_ffi_abi_version(), VF_ABI_VERSION);
    assert_eq!(offset_of!(VfHudSnapshot, visible), 0);
    assert_eq!(offset_of!(VfHudSnapshot, state_tag), 4);
    assert_eq!(offset_of!(VfHudSnapshot, width_pt), 24);
    assert_eq!(offset_of!(VfHudSnapshot, session_id), 32);
    assert_eq!(offset_of!(VfHudSnapshot, rms_dbfs), 48);
    assert_eq!(offset_of!(VfHudSnapshot, bars), 52);
    assert_eq!(offset_of!(VfHudSnapshot, ghost_utf8_len), 88);
    if size_of::<usize>() == 8 {
        assert_eq!(size_of::<VfHudSnapshot>(), 640);
    }
}

#[test]
fn full_c_ffi_apple_ane_vtable_lifecycle_streaming_commit_lexicon_and_two_stage_undo() {
    let ane_destroys = AtomicUsize::new(0);
    let client_destroys = AtomicUsize::new(0);

    let ane_ctx = Box::into_raw(Box::new(MockAneContext {
        samples_pushed: 0,
        resets: 0,
        force_large_output: false,
        destroy_counter: &ane_destroys as *const AtomicUsize,
    }));
    let mut host = Box::new(MockHostClient {
        preedit: String::new(),
        editor: String::new(),
        clipboard: String::new(),
        reject_commit: false,
        commits: Vec::new(),
        replacements: Vec::new(),
        hud_snapshots: Vec::new(),
        destroy_counter: &client_destroys as *const AtomicUsize,
    });

    let vtable = make_ane_vtable(ane_ctx);
    let callbacks = make_client_callbacks(&mut *host as *mut MockHostClient);

    let mut handle: *mut VfSessionHandle = ptr::null_mut();
    let rc = unsafe { vf_session_create(&vtable, &callbacks, &mut handle) };
    assert_eq!(rc, VF_OK);
    assert!(!handle.is_null());
    assert_eq!(unsafe { vf_session_state_tag(handle) }, VF_STATE_IDLE);
    assert!(!unsafe { vf_session_is_mic_active(handle) });

    let hotwords_json = r#"[{"canonical":"VoxFlow","aliases":["vox flow"],"phonetic_keys":[],"pinyin_key":null,"boost_score":3.0,"observation_count":2,"source":"ManualUser"}]"#;
    assert_eq!(
        unsafe {
            vf_session_set_hotwords_json(
                handle,
                hotwords_json.as_ptr().cast::<c_char>(),
                hotwords_json.len(),
            )
        },
        VF_OK
    );

    let preroll = vec![0.08f32; 4_800];
    assert_eq!(
        unsafe { vf_session_feed_preroll_pcm(handle, preroll.as_ptr(), preroll.len(), 16_000) },
        VF_OK
    );

    let app_name = CString::new("WeChat").unwrap();
    let locale = CString::new("en-US").unwrap();
    let ctx_snap = VfContextSnapshot {
        profile_tag: VF_CONTEXT_CHAT_MESSAGING,
        app_name: app_name.as_ptr(),
        locale: locale.as_ptr(),
        supports_inline_preedit: true,
        is_secure_field: false,
        ..VfContextSnapshot::default()
    };

    assert_eq!(
        unsafe { vf_session_trigger_down(handle, 1_000, &ctx_snap) },
        VF_OK
    );
    assert_eq!(unsafe { vf_session_state_tag(handle) }, VF_STATE_CAPTURING);
    assert!(unsafe { vf_session_is_mic_active(handle) });
    assert_eq!(host.preedit, "uh send vox flow at 3 wait no 4pm");

    let frame = vec![0.14f32; 512];
    for i in 1..=10 {
        assert_eq!(
            unsafe {
                vf_session_push_audio(handle, frame.as_ptr(), frame.len(), 16_000, 1_000 + i * 32)
            },
            VF_OK
        );
    }

    let mut hud_snap = VfHudSnapshot::default();
    assert_eq!(
        unsafe { vf_session_get_hud_snapshot(handle, 1_320, &mut hud_snap) },
        VF_OK
    );
    assert!(hud_snap.visible);
    assert!(!hud_snap.can_take_focus);
    assert_eq!(hud_snap.geometry_tag, VF_HUD_COMPACT_176X40);
    assert_eq!((hud_snap.width_pt, hud_snap.height_pt), (176, 40));

    assert_eq!(unsafe { vf_session_trigger_up(handle, 1_450) }, VF_OK);
    assert_eq!(
        unsafe { vf_session_state_tag(handle) },
        VF_STATE_COMMITTED_WATCH
    );
    assert!(!unsafe { vf_session_is_mic_active(handle) });
    assert!(host.preedit.is_empty());
    assert_eq!(host.editor, "Send Vox Flow tomorrow at 4:00 PM");
    assert_eq!(unsafe { vf_session_history_count(handle) }, 1);

    let edited = "Send VoxFlow tomorrow at 4:00 PM";
    assert_eq!(
        unsafe {
            vf_session_observe_surrounding_edit(
                handle,
                2_200,
                edited.as_ptr().cast::<c_char>(),
                edited.len(),
            )
        },
        VF_OK
    );
    assert_eq!(unsafe { vf_session_observation_count(handle) }, 1);

    let mut json_buf = [0 as c_char; 512];
    let mut json_len: usize = 0;
    assert_eq!(
        unsafe {
            vf_session_pop_observation_json(
                handle,
                json_buf.as_mut_ptr(),
                json_buf.len(),
                &mut json_len,
            )
        },
        VF_OK
    );
    let obs_json = unsafe { CStr::from_ptr(json_buf.as_ptr()) }.to_str().unwrap();
    assert!(obs_json.contains("VoxFlow"));
    assert_eq!(unsafe { vf_session_observation_count(handle) }, 0);

    assert_eq!(unsafe { vf_session_undo(handle, 3_000) }, VF_OK);
    assert_eq!(host.editor, "uh send vox flow tomorrow at 3 wait no 4pm");
    assert_eq!(unsafe { vf_session_undo(handle, 3_500) }, VF_OK);
    assert_eq!(host.editor, "");
    assert_eq!(unsafe { vf_session_state_tag(handle) }, VF_STATE_IDLE);

    unsafe {
        vf_session_destroy(handle);
    }
    assert_eq!(ane_destroys.load(Ordering::SeqCst), 1);
    assert_eq!(client_destroys.load(Ordering::SeqCst), 1);
}

#[test]
fn ffi_password_field_suppression_mic_disconnect_rescue_and_rapid_hotkey_cancel() {
    let ane_destroys = AtomicUsize::new(0);
    let client_destroys = AtomicUsize::new(0);

    let ane_ctx = Box::into_raw(Box::new(MockAneContext {
        samples_pushed: 0,
        resets: 0,
        force_large_output: false,
        destroy_counter: &ane_destroys as *const AtomicUsize,
    }));
    let mut host = Box::new(MockHostClient {
        preedit: String::new(),
        editor: String::new(),
        clipboard: String::new(),
        reject_commit: false,
        commits: Vec::new(),
        replacements: Vec::new(),
        hud_snapshots: Vec::new(),
        destroy_counter: &client_destroys as *const AtomicUsize,
    });

    let vtable = make_ane_vtable(ane_ctx);
    let callbacks = make_client_callbacks(&mut *host as *mut MockHostClient);
    let mut handle: *mut VfSessionHandle = ptr::null_mut();
    assert_eq!(
        unsafe { vf_session_create(&vtable, &callbacks, &mut handle) },
        VF_OK
    );

    let secure_ctx = VfContextSnapshot {
        profile_tag: VF_CONTEXT_PROSE_DOCUMENT,
        is_secure_field: true,
        supports_inline_preedit: false,
        ..VfContextSnapshot::default()
    };
    assert_eq!(
        unsafe { vf_session_trigger_down(handle, 100, &secure_ctx) },
        VF_OK
    );
    let speech_pcm = vec![0.15f32; 2_048];
    assert_eq!(
        unsafe {
            vf_session_push_audio(handle, speech_pcm.as_ptr(), speech_pcm.len(), 16_000, 180)
        },
        VF_OK
    );

    let mut snap = VfHudSnapshot::default();
    assert_eq!(
        unsafe { vf_session_get_hud_snapshot(handle, 200, &mut snap) },
        VF_OK
    );
    assert!(snap.secure_lock);
    assert_eq!(snap.geometry_tag, VF_HUD_GHOST_380X88);
    assert_eq!((snap.width_pt, snap.height_pt), (380, 88));

    assert_eq!(unsafe { vf_session_trigger_up(handle, 500) }, VF_OK);
    assert_eq!(
        unsafe { vf_session_history_count(handle) },
        0,
        "password dictation must never be logged to history"
    );
    let sec_edit = "modified-secret";
    assert_eq!(
        unsafe {
            vf_session_observe_surrounding_edit(
                handle,
                900,
                sec_edit.as_ptr().cast::<c_char>(),
                sec_edit.len(),
            )
        },
        VF_OK
    );
    assert_eq!(
        unsafe { vf_session_observation_count(handle) },
        0,
        "password dictation must never emit lexicon observations"
    );

    host.editor.clear();
    let normal_ctx = VfContextSnapshot::default();
    assert_eq!(
        unsafe { vf_session_trigger_down(handle, 2_000, &normal_ctx) },
        VF_OK
    );
    assert_eq!(
        unsafe {
            vf_session_push_audio(handle, speech_pcm.as_ptr(), speech_pcm.len(), 16_000, 2_100)
        },
        VF_OK
    );
    assert_eq!(
        unsafe { vf_session_mic_disconnected(handle, 2_250) },
        VF_OK
    );
    assert_eq!(unsafe { vf_session_state_tag(handle) }, VF_STATE_NOTICE);
    assert!(!unsafe { vf_session_is_mic_active(handle) });
    assert_eq!(host.editor, "Send Vox Flow tomorrow at 4:00 PM");

    assert_eq!(unsafe { vf_session_tick_timer(handle, 6_300) }, VF_OK);
    assert_eq!(unsafe { vf_session_state_tag(handle) }, VF_STATE_IDLE);

    let mut prev_sid = 0u64;
    for round in 0..6u64 {
        let base_t = 10_000 + round * 120;
        assert_eq!(
            unsafe { vf_session_trigger_down(handle, base_t, &normal_ctx) },
            VF_OK
        );
        let cur_sid = unsafe { vf_session_current_id(handle) };
        assert!(cur_sid > prev_sid);
        prev_sid = cur_sid;
        assert_eq!(
            unsafe {
                vf_session_push_audio(
                    handle,
                    speech_pcm.as_ptr(),
                    speech_pcm.len(),
                    16_000,
                    base_t + 30,
                )
            },
            VF_OK
        );
        assert_eq!(unsafe { vf_session_cancel(handle, base_t + 60) }, VF_OK);
        assert_eq!(unsafe { vf_session_state_tag(handle) }, VF_STATE_IDLE);
        assert!(!unsafe { vf_session_is_mic_active(handle) });
        assert!(host.preedit.is_empty());
    }

    assert_eq!(unsafe { vf_session_double_tap(handle, 20_000) }, VF_OK);
    assert_eq!(unsafe { vf_session_state_tag(handle) }, VF_STATE_CAPTURING);
    assert_eq!(unsafe { vf_session_cancel(handle, 20_050) }, VF_OK);
    assert_eq!(unsafe { vf_session_state_tag(handle) }, VF_STATE_IDLE);

    unsafe {
        vf_session_destroy(handle);
        vf_session_destroy(ptr::null_mut());
    }
    assert_eq!(ane_destroys.load(Ordering::SeqCst), 1);
}

#[test]
fn ffi_boundary_validation_large_buffer_growth_and_clipboard_fallback() {
    vf_clear_last_error();
    assert_eq!(
        unsafe { vf_session_create(ptr::null(), ptr::null(), ptr::null_mut()) },
        VF_ERR_INVALID_VALUE
    );
    let err_msg = unsafe { CStr::from_ptr(vf_last_error_ptr()) }
        .to_str()
        .unwrap();
    assert!(err_msg.contains("out_handle"));

    let mut err_buf = [0 as c_char; 64];
    let copied = unsafe { vf_last_error_copy(err_buf.as_mut_ptr(), err_buf.len()) };
    assert!(copied > 0);

    let ane_destroys = AtomicUsize::new(0);
    let client_destroys = AtomicUsize::new(0);
    let ane_ctx = Box::into_raw(Box::new(MockAneContext {
        samples_pushed: 0,
        resets: 0,
        force_large_output: true,
        destroy_counter: &ane_destroys as *const AtomicUsize,
    }));
    let mut host = Box::new(MockHostClient {
        preedit: String::new(),
        editor: String::new(),
        clipboard: String::new(),
        reject_commit: true,
        commits: Vec::new(),
        replacements: Vec::new(),
        hud_snapshots: Vec::new(),
        destroy_counter: &client_destroys as *const AtomicUsize,
    });

    let vtable = make_ane_vtable(ane_ctx);
    let callbacks = make_client_callbacks(&mut *host as *mut MockHostClient);
    let mut handle: *mut VfSessionHandle = ptr::null_mut();
    assert_eq!(
        unsafe { vf_session_create(&vtable, &callbacks, &mut handle) },
        VF_OK
    );

    assert_eq!(
        unsafe { vf_session_push_audio(handle, ptr::null(), 512, 16_000, 10) },
        VF_ERR_INVALID_VALUE
    );
    let sample = [0.1f32; 16];
    assert_eq!(
        unsafe { vf_session_push_audio(handle, sample.as_ptr(), sample.len(), 0, 10) },
        VF_ERR_INVALID_VALUE
    );

    let bad_utf8 = [0xFFu8, 0xFEu8, 0x00u8];
    let bad_ctx = VfContextSnapshot {
        app_name: bad_utf8.as_ptr().cast::<c_char>(),
        ..VfContextSnapshot::default()
    };
    assert_eq!(
        unsafe { vf_session_trigger_down(handle, 50, &bad_ctx) },
        VF_ERR_INVALID_VALUE
    );

    assert_eq!(
        unsafe { vf_session_trigger_down(handle, 100, ptr::null()) },
        VF_OK
    );
    let speech_pcm = vec![0.2f32; 2_048];
    assert_eq!(
        unsafe {
            vf_session_push_audio(handle, speech_pcm.as_ptr(), speech_pcm.len(), 16_000, 160)
        },
        VF_OK
    );
    assert_eq!(unsafe { vf_session_trigger_up(handle, 400) }, VF_OK);
    assert_eq!(unsafe { vf_session_state_tag(handle) }, VF_STATE_NOTICE);
    assert!(
        host.clipboard.len() > 10_000,
        "expected dynamic callback buffer resize + clipboard fallback for >8KB ANE transcript"
    );

    unsafe {
        vf_session_destroy(handle);
    }
}

#[cfg(panic = "unwind")]
#[test]
fn ffi_catches_internal_rust_panic_at_extern_c_boundary() {
    use voxflow_core::{LexiconEntry, RawTranscript, SampleRateHz, SpeechEngine, VoxOrchestrator, VoxResult};

    struct PanickingRustSpeech;
    impl SpeechEngine for PanickingRustSpeech {
        fn set_hotwords(&mut self, _entries: &[LexiconEntry]) -> VoxResult<()> {
            Ok(())
        }
        fn reset_stream(&mut self) -> VoxResult<()> {
            panic!("simulated internal engine panic");
        }
        fn push_audio(
            &mut self,
            _pcm_f32: &[f32],
            _sample_rate: SampleRateHz,
        ) -> VoxResult<Option<RawTranscript>> {
            Ok(None)
        }
        fn finish_utterance(&mut self) -> VoxResult<RawTranscript> {
            Ok(RawTranscript::default())
        }
    }

    let orch = VoxOrchestrator::builder()
        .speech_engine(Box::new(PanickingRustSpeech))
        .build();
    let handle = VfSessionHandle::into_raw(orch);

    let rc = unsafe { vf_session_trigger_down(handle, 10, ptr::null()) };
    assert_eq!(rc, voxflow_ffi::VF_ERR_PANIC);
    let msg = unsafe { CStr::from_ptr(vf_last_error_ptr()) }
        .to_str()
        .unwrap();
    assert!(msg.contains("simulated internal engine panic"));
    unsafe {
        vf_session_destroy(handle);
    }
}

#[test]
fn ffi_fast_polish_lexicon_snapping_and_safety_validator_fallback() {
    struct CustomTranscriptAne {
        transcript: String,
        neural_override: Option<String>,
    }

    unsafe extern "C" fn custom_final_transcribe(
        user_data: *mut c_void,
        out_final_utf8: *mut c_char,
        out_cap: usize,
        out_written: *mut usize,
    ) -> i32 {
        let ctx = unsafe { &*user_data.cast::<CustomTranscriptAne>() };
        let bytes = ctx.transcript.as_bytes();
        unsafe {
            *out_written = bytes.len();
        }
        if bytes.len() >= out_cap {
            return VF_ERR_BUFFER_TOO_SMALL;
        }
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out_final_utf8.cast::<u8>(), bytes.len());
            *out_final_utf8.add(bytes.len()) = 0;
        }
        VF_OK
    }

    unsafe extern "C" fn custom_neural_polish(
        user_data: *mut c_void,
        raw_utf8: *const c_char,
        raw_len: usize,
        _profile_tag: u32,
        _selected_utf8: *const c_char,
        _selected_len: usize,
        _is_secure_field: bool,
        out_polished_utf8: *mut c_char,
        out_cap: usize,
        out_written: *mut usize,
    ) -> i32 {
        let ctx = unsafe { &*user_data.cast::<CustomTranscriptAne>() };
        let raw = unsafe {
            core::str::from_utf8(slice::from_raw_parts(raw_utf8.cast::<u8>(), raw_len)).unwrap()
        };
        let out_str = ctx.neural_override.as_deref().unwrap_or(raw);
        let bytes = out_str.as_bytes();
        unsafe {
            *out_written = bytes.len();
        }
        if bytes.len() >= out_cap {
            return VF_ERR_BUFFER_TOO_SMALL;
        }
        if !bytes.is_empty() {
            unsafe {
                ptr::copy_nonoverlapping(
                    bytes.as_ptr(),
                    out_polished_utf8.cast::<u8>(),
                    bytes.len(),
                );
            }
        }
        unsafe {
            *out_polished_utf8.add(bytes.len()) = 0;
        }
        VF_OK
    }

    let client_destroys = AtomicUsize::new(0);
    let mut ane = CustomTranscriptAne {
        transcript: "uh please send vox flow slides tomorrow at 3 wait no 4 pm".to_owned(),
        neural_override: None,
    };
    let mut host = Box::new(MockHostClient {
        preedit: String::new(),
        editor: String::new(),
        clipboard: String::new(),
        reject_commit: false,
        commits: Vec::new(),
        replacements: Vec::new(),
        hud_snapshots: Vec::new(),
        destroy_counter: &client_destroys as *const AtomicUsize,
    });

    let vtable_null_polish = VfNeuralBackendVTable {
        user_data: (&mut ane as *mut CustomTranscriptAne).cast::<c_void>(),
        vad_frame_samples: 512,
        vad_sample_rate_hz: 16_000,
        vad_prob: Some(mock_ane_vad_prob),
        stream_push_pcm: None,
        stream_reset: None,
        final_transcribe: Some(custom_final_transcribe),
        neural_polish: None,
        destroy: None,
    };
    let callbacks = make_client_callbacks(&mut *host as *mut MockHostClient);

    let mut handle: *mut VfSessionHandle = ptr::null_mut();
    assert_eq!(
        unsafe { vf_session_create(&vtable_null_polish, &callbacks, &mut handle) },
        VF_OK
    );

    let hotwords_json = r#"[{"canonical":"VoxFlow","aliases":["vox flow"],"boost_score":3.5,"observation_count":2}]"#;
    assert_eq!(
        unsafe {
            vf_session_set_hotwords_json(
                handle,
                hotwords_json.as_ptr().cast::<c_char>(),
                hotwords_json.len(),
            )
        },
        VF_OK
    );

    let locale = CString::new("en-US").unwrap();
    let ctx_snap = VfContextSnapshot {
        profile_tag: VF_CONTEXT_PROSE_DOCUMENT,
        locale: locale.as_ptr(),
        ..VfContextSnapshot::default()
    };
    let speech_pcm = vec![0.2f32; 1_024];

    assert_eq!(
        unsafe { vf_session_trigger_down(handle, 1_000, &ctx_snap) },
        VF_OK
    );
    assert_eq!(
        unsafe {
            vf_session_push_audio(handle, speech_pcm.as_ptr(), speech_pcm.len(), 16_000, 1_100)
        },
        VF_OK
    );
    assert_eq!(unsafe { vf_session_trigger_up(handle, 1_400) }, VF_OK);
    assert_eq!(
        host.editor,
        "Please send VoxFlow slides tomorrow at 4:00 PM."
    );
    unsafe {
        vf_session_destroy(handle);
    }

    host.editor.clear();
    ane.transcript = "call order 849201 for vox flow".to_owned();
    ane.neural_override = Some("Call order 849999 for VoxFlow.".to_owned());

    let vtable_with_polish = VfNeuralBackendVTable {
        neural_polish: Some(custom_neural_polish),
        ..vtable_null_polish
    };
    let mut handle2: *mut VfSessionHandle = ptr::null_mut();
    assert_eq!(
        unsafe { vf_session_create(&vtable_with_polish, &callbacks, &mut handle2) },
        VF_OK
    );
    assert_eq!(
        unsafe {
            vf_session_set_hotwords_json(
                handle2,
                hotwords_json.as_ptr().cast::<c_char>(),
                hotwords_json.len(),
            )
        },
        VF_OK
    );
    assert_eq!(
        unsafe { vf_session_trigger_down(handle2, 2_000, &ctx_snap) },
        VF_OK
    );
    assert_eq!(
        unsafe {
            vf_session_push_audio(
                handle2,
                speech_pcm.as_ptr(),
                speech_pcm.len(),
                16_000,
                2_100,
            )
        },
        VF_OK
    );
    assert_eq!(unsafe { vf_session_trigger_up(handle2, 2_400) }, VF_OK);
    assert_eq!(
        host.editor, "Call order 849201 for VoxFlow.",
        "12-rule SafetyValidator must reject mutated digit run 849999 and revert to FastPolishEngine output"
    );
    unsafe {
        vf_session_destroy(handle2);
    }
}

#[cfg(not(target_os = "ios"))]
#[test]
fn ffi_multilingual_asr_transcribes_real_mandarin_and_english_wavs() {
    use voxflow_asr::PcmWav;
    use voxflow_ffi::{
        vf_multilingual_asr_create, vf_multilingual_asr_destroy, vf_multilingual_asr_finalize,
        vf_multilingual_asr_push_pcm, vf_multilingual_asr_reset,
        vf_multilingual_asr_set_hotwords_json, vf_multilingual_asr_vad_prob,
        VfMultilingualAsrHandle,
    };
    use voxflow_hw::{auto_profile, ModelBundlePaths};

    let (_, profile) = auto_profile().expect("auto_profile");
    let workspace_models = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
    let Ok(bundles) = (if workspace_models.join("sense-voice-int8").is_dir() {
        Ok(ModelBundlePaths::resolve(&workspace_models, &profile))
    } else {
        ModelBundlePaths::auto_discover(&profile)
    }) else {
        return;
    };
    let root_c = CString::new(bundles.models_root.to_str().unwrap()).unwrap();

    let mut asr: *mut VfMultilingualAsrHandle = ptr::null_mut();
    assert_eq!(
        unsafe { vf_multilingual_asr_create(root_c.as_ptr(), &mut asr) },
        VF_OK
    );
    assert!(!asr.is_null());

    let hotwords = r#"[{"canonical":"VoxFlow","aliases":[],"boost_score":3.5,"observation_count":1}]"#;
    assert_eq!(
        unsafe {
            vf_multilingual_asr_set_hotwords_json(
                asr,
                hotwords.as_ptr().cast::<c_char>(),
                hotwords.len(),
            )
        },
        VF_OK
    );

    let silence = [0.0_f32; 512];
    let mut prob: f32 = 1.0;
    assert_eq!(
        unsafe {
            vf_multilingual_asr_vad_prob(asr, silence.as_ptr(), silence.len(), 16_000, &mut prob)
        },
        VF_OK
    );
    assert!(prob < 0.15, "expected low silence VAD prob, got {prob}");

    let zh_wav = PcmWav::read_from_path(&bundles.models_root.join("sense-voice-int8/test_wavs/zh.wav"))
        .expect("read zh.wav");
    assert_eq!(unsafe { vf_multilingual_asr_reset(asr) }, VF_OK);

    let mut partial_buf = vec![0u8; 4096];
    for chunk in zh_wav.samples.chunks(1_600) {
        let mut written = 0usize;
        assert_eq!(
            unsafe {
                vf_multilingual_asr_push_pcm(
                    asr,
                    chunk.as_ptr(),
                    chunk.len(),
                    zh_wav.sample_rate.as_u32(),
                    partial_buf.as_mut_ptr().cast::<c_char>(),
                    partial_buf.len(),
                    &mut written,
                )
            },
            VF_OK
        );
        assert_eq!(
            written, 0,
            "pure non-streaming Auto ASR must emit zero live partial preedits"
        );
    }

    let mut tiny_buf = [0u8; 4];
    let mut needed = 0usize;
    assert_eq!(
        unsafe {
            vf_multilingual_asr_finalize(
                asr,
                tiny_buf.as_mut_ptr().cast::<c_char>(),
                tiny_buf.len(),
                &mut needed,
            )
        },
        VF_ERR_BUFFER_TOO_SMALL
    );
    assert!(needed > 4);

    let mut final_buf = vec![0u8; needed + 2];
    let mut written = 0usize;
    assert_eq!(
        unsafe {
            vf_multilingual_asr_finalize(
                asr,
                final_buf.as_mut_ptr().cast::<c_char>(),
                final_buf.len(),
                &mut written,
            )
        },
        VF_OK
    );
    let zh_text = std::str::from_utf8(&final_buf[..written]).expect("valid utf8");
    println!("[FFI ZH] '{zh_text}'");
    assert!(
        zh_text.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
        "expected Chinese Hanzi in '{zh_text}'"
    );

    let obama_wav = PcmWav::read_from_path(&bundles.models_root.join("test-wavs/Obama.wav"))
        .expect("read Obama.wav");
    let obama_start = 36 * 16_000;
    let obama_end = (obama_start + 7 * 16_000).min(obama_wav.samples.len());
    let obama_slice = &obama_wav.samples[obama_start..obama_end];

    assert_eq!(unsafe { vf_multilingual_asr_reset(asr) }, VF_OK);
    for chunk in obama_slice.chunks(1_600) {
        let mut w = 0usize;
        assert_eq!(
            unsafe {
                vf_multilingual_asr_push_pcm(
                    asr,
                    chunk.as_ptr(),
                    chunk.len(),
                    16_000,
                    partial_buf.as_mut_ptr().cast::<c_char>(),
                    partial_buf.len(),
                    &mut w,
                )
            },
            VF_OK
        );
    }
    let mut obama_buf = vec![0u8; 4096];
    let mut obama_written = 0usize;
    assert_eq!(
        unsafe {
            vf_multilingual_asr_finalize(
                asr,
                obama_buf.as_mut_ptr().cast::<c_char>(),
                obama_buf.len(),
                &mut obama_written,
            )
        },
        VF_OK
    );
    let obama_text = std::str::from_utf8(&obama_buf[..obama_written]).expect("valid utf8");
    println!("[FFI OBAMA @36s..43s] '{obama_text}'");
    assert!(
        obama_text.chars().filter(|c| c.is_ascii_alphabetic()).count() >= 10,
        "expected English words in Obama transcript, got '{obama_text}'"
    );

    unsafe {
        vf_multilingual_asr_destroy(asr);
    }
}

#[cfg(not(target_os = "ios"))]
#[test]
fn ffi_slm_polish_router_gates_clean_speech_and_runs_real_qwen3_selection_command() {
    use voxflow_ffi::vf_should_invoke_slm_polish;
    use voxflow_hw::{auto_profile, ModelBundlePaths};

    let clean = "今天下午三点在305会议室开会";
    assert!(!unsafe {
        vf_should_invoke_slm_polish(
            clean.as_ptr().cast::<c_char>(),
            clean.len(),
            VF_CONTEXT_PROSE_DOCUMENT,
            false,
        )
    });

    let explicit_backtrack = "uh send vox flow tomorrow at 3 wait no 4pm";
    assert!(!unsafe {
        vf_should_invoke_slm_polish(
            explicit_backtrack.as_ptr().cast::<c_char>(),
            explicit_backtrack.len(),
            VF_CONTEXT_CHAT_MESSAGING,
            false,
        )
    });

    let implicit_repair = "呃我们下午三点开会吧，我是说四点在305会议室";
    assert!(unsafe {
        vf_should_invoke_slm_polish(
            implicit_repair.as_ptr().cast::<c_char>(),
            implicit_repair.len(),
            VF_CONTEXT_PROSE_DOCUMENT,
            false,
        )
    });
    assert!(!unsafe {
        vf_should_invoke_slm_polish(
            implicit_repair.as_ptr().cast::<c_char>(),
            implicit_repair.len(),
            VF_CONTEXT_PROSE_DOCUMENT,
            true,
        )
    });

    let cmd = "translate this into Chinese";
    assert!(unsafe {
        vf_should_invoke_slm_polish(
            cmd.as_ptr().cast::<c_char>(),
            cmd.len(),
            VF_CONTEXT_SELECTED_TEXT_COMMAND,
            false,
        )
    });

    let (_, profile) = auto_profile().expect("auto_profile");
    let Ok(bundles) = ModelBundlePaths::auto_discover(&profile) else {
        return;
    };
    if !bundles.has_qwen3_slm() {
        return;
    }

    struct CmdTranscriptCtx {
        spoken: String,
    }
    unsafe extern "C" fn cmd_final_transcribe(
        user_data: *mut c_void,
        out_final_utf8: *mut c_char,
        out_cap: usize,
        out_written: *mut usize,
    ) -> i32 {
        let ctx = unsafe { &*user_data.cast::<CmdTranscriptCtx>() };
        let bytes = ctx.spoken.as_bytes();
        unsafe {
            *out_written = bytes.len();
        }
        if bytes.len() >= out_cap {
            return VF_ERR_BUFFER_TOO_SMALL;
        }
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out_final_utf8.cast::<u8>(), bytes.len());
            *out_final_utf8.add(bytes.len()) = 0;
        }
        VF_OK
    }

    let client_destroys = AtomicUsize::new(0);
    let mut cmd_ctx = CmdTranscriptCtx {
        spoken: "translate this into Simplified Chinese".to_owned(),
    };
    let mut host = Box::new(MockHostClient {
        preedit: String::new(),
        editor: String::new(),
        clipboard: String::new(),
        reject_commit: false,
        commits: Vec::new(),
        replacements: Vec::new(),
        hud_snapshots: Vec::new(),
        destroy_counter: &client_destroys as *const AtomicUsize,
    });
    let vtable = VfNeuralBackendVTable {
        user_data: (&mut cmd_ctx as *mut CmdTranscriptCtx).cast::<c_void>(),
        vad_frame_samples: 512,
        vad_sample_rate_hz: 16_000,
        vad_prob: Some(mock_ane_vad_prob),
        stream_push_pcm: None,
        stream_reset: None,
        final_transcribe: Some(cmd_final_transcribe),
        neural_polish: None,
        destroy: None,
    };
    let callbacks = make_client_callbacks(&mut *host as *mut MockHostClient);
    let mut handle: *mut VfSessionHandle = ptr::null_mut();
    assert_eq!(
        unsafe { vf_session_create(&vtable, &callbacks, &mut handle) },
        VF_OK
    );

    let selected = CString::new("Zero-configuration local voice input keeps every word private.").unwrap();
    let locale = CString::new("zh-CN").unwrap();
    let snap = VfContextSnapshot {
        profile_tag: VF_CONTEXT_SELECTED_TEXT_COMMAND,
        selected_text: selected.as_ptr(),
        locale: locale.as_ptr(),
        ..VfContextSnapshot::default()
    };
    let pcm = vec![0.2f32; 1_024];
    assert_eq!(unsafe { vf_session_trigger_down(handle, 100, &snap) }, VF_OK);
    assert_eq!(
        unsafe { vf_session_push_audio(handle, pcm.as_ptr(), pcm.len(), 16_000, 150) },
        VF_OK
    );
    assert_eq!(unsafe { vf_session_trigger_up(handle, 400) }, VF_OK);
    println!("[FFI-SLM-SELECTION] '{}'", host.editor);
    assert!(
        host.editor.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
        "expected Chinese translation from Qwen3-0.6B fallback, got '{}'",
        host.editor
    );
    assert_eq!(
        host.commits.last().map(|(_, replace_sel)| *replace_sel),
        Some(true)
    );

    unsafe {
        vf_session_destroy(handle);
    }
}

#[test]
fn ffi_debug_inspector_qwen_modes_polish_preview_asr_switcher_and_bean_raw_audio() {
    use voxflow_ffi::{
        vf_bean_clear_raw_utterance, vf_bean_create, vf_bean_destroy, vf_bean_drive_session,
        vf_bean_get_debug_stats, vf_bean_on_connected, vf_bean_on_gatt_notify,
        vf_bean_poll_transport_cmd, vf_bean_raw_utterance_len, vf_bean_set_raw_capture_enabled,
        vf_bean_take_raw_utterance_pcm, vf_ncnn_polish_preview, vf_session_get_qwen_polish_mode,
        vf_session_set_qwen_polish_mode, VfBeanDebugStats, VfBeanDriveOutcome, VfBeanHandle,
        VfBeanTransportCmd, VF_POLISH_TIER_1_DETERMINISTIC, VF_POLISH_TIER_2_EDIT_TAGGER,
        VF_POLISH_TIER_3_SLM, VF_POLISH_TIER_BYPASS, VF_QWEN_MODE_AUTO, VF_QWEN_MODE_BYPASS_RAW,
        VF_QWEN_MODE_FORCE_ON, VF_QWEN_MODE_OFF_DETERMINISTIC,
    };

    struct ModeProbeCtx {
        spoken: String,
        neural_calls: usize,
    }

    unsafe extern "C" fn probe_final_transcribe(
        user_data: *mut c_void,
        out_final_utf8: *mut c_char,
        out_cap: usize,
        out_written: *mut usize,
    ) -> i32 {
        let ctx = unsafe { &*user_data.cast::<ModeProbeCtx>() };
        let bytes = ctx.spoken.as_bytes();
        unsafe {
            *out_written = bytes.len();
        }
        if bytes.len() >= out_cap {
            return VF_ERR_BUFFER_TOO_SMALL;
        }
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out_final_utf8.cast::<u8>(), bytes.len());
            *out_final_utf8.add(bytes.len()) = 0;
        }
        VF_OK
    }

    unsafe extern "C" fn probe_neural_polish(
        user_data: *mut c_void,
        _raw_utf8: *const c_char,
        _raw_len: usize,
        _profile_tag: u32,
        _selected_utf8: *const c_char,
        _selected_len: usize,
        _is_secure_field: bool,
        out_polished_utf8: *mut c_char,
        out_cap: usize,
        out_written: *mut usize,
    ) -> i32 {
        let ctx = unsafe { &mut *user_data.cast::<ModeProbeCtx>() };
        ctx.neural_calls += 1;
        let reply = "Ship VoxFlow right away.";
        let bytes = reply.as_bytes();
        unsafe {
            *out_written = bytes.len();
        }
        if bytes.len() >= out_cap {
            return VF_ERR_BUFFER_TOO_SMALL;
        }
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out_polished_utf8.cast::<u8>(), bytes.len());
            *out_polished_utf8.add(bytes.len()) = 0;
        }
        VF_OK
    }

    let client_destroys = AtomicUsize::new(0);
    let mut probe_ctx = ModeProbeCtx {
        spoken: "um ship voxflow today".to_owned(),
        neural_calls: 0,
    };
    let mut host = Box::new(MockHostClient {
        preedit: String::new(),
        editor: String::new(),
        clipboard: String::new(),
        reject_commit: false,
        commits: Vec::new(),
        replacements: Vec::new(),
        hud_snapshots: Vec::new(),
        destroy_counter: &client_destroys as *const AtomicUsize,
    });
    let vt = VfNeuralBackendVTable {
        user_data: (&mut probe_ctx as *mut ModeProbeCtx).cast::<c_void>(),
        vad_frame_samples: 512,
        vad_sample_rate_hz: 16_000,
        vad_prob: Some(mock_ane_vad_prob),
        stream_push_pcm: None,
        stream_reset: None,
        final_transcribe: Some(probe_final_transcribe),
        neural_polish: Some(probe_neural_polish),
        destroy: None,
    };
    let cbs = make_client_callbacks(&mut *host as *mut MockHostClient);
    let mut session: *mut VfSessionHandle = ptr::null_mut();
    assert_eq!(unsafe { vf_session_create(&vt, &cbs, &mut session) }, VF_OK);
    assert_eq!(
        unsafe { vf_session_get_qwen_polish_mode(session) },
        VF_QWEN_MODE_AUTO
    );
    assert_eq!(
        unsafe { vf_session_set_qwen_polish_mode(session, 99) },
        VF_ERR_INVALID_VALUE
    );

    let pcm = vec![0.2f32; 1_024];
    assert_eq!(
        unsafe { vf_session_set_qwen_polish_mode(session, VF_QWEN_MODE_BYPASS_RAW) },
        VF_OK
    );
    assert_eq!(
        unsafe { vf_session_get_qwen_polish_mode(session) },
        VF_QWEN_MODE_BYPASS_RAW
    );
    assert_eq!(
        unsafe { vf_session_trigger_down(session, 100, ptr::null()) },
        VF_OK
    );
    assert_eq!(
        unsafe { vf_session_push_audio(session, pcm.as_ptr(), pcm.len(), 16_000, 150) },
        VF_OK
    );
    assert_eq!(unsafe { vf_session_trigger_up(session, 400) }, VF_OK);
    assert_eq!(host.editor, "um ship voxflow today");
    assert_eq!(probe_ctx.neural_calls, 0);

    host.editor.clear();
    assert_eq!(
        unsafe { vf_session_set_qwen_polish_mode(session, VF_QWEN_MODE_OFF_DETERMINISTIC) },
        VF_OK
    );
    assert_eq!(
        unsafe { vf_session_trigger_down(session, 600, ptr::null()) },
        VF_OK
    );
    assert_eq!(
        unsafe { vf_session_push_audio(session, pcm.as_ptr(), pcm.len(), 16_000, 650) },
        VF_OK
    );
    assert_eq!(unsafe { vf_session_trigger_up(session, 900) }, VF_OK);
    assert_eq!(host.editor, "Ship voxflow today.");
    assert_eq!(probe_ctx.neural_calls, 0);

    host.editor.clear();
    assert_eq!(
        unsafe { vf_session_set_qwen_polish_mode(session, VF_QWEN_MODE_FORCE_ON) },
        VF_OK
    );
    assert_eq!(
        unsafe { vf_session_trigger_down(session, 1_100, ptr::null()) },
        VF_OK
    );
    assert_eq!(
        unsafe { vf_session_push_audio(session, pcm.as_ptr(), pcm.len(), 16_000, 1_150) },
        VF_OK
    );
    assert_eq!(unsafe { vf_session_trigger_up(session, 1_400) }, VF_OK);
    assert_eq!(host.editor, "Ship VoxFlow right away.");
    assert_eq!(probe_ctx.neural_calls, 1);

    let raw_sample = "um send it at 3 wait no 4 pm";
    let mut tiny_out = [0 as c_char; 4];
    let mut needed = 0usize;
    let mut tier_tag = 99u32;
    let mut latency_ms = 0u64;
    assert_eq!(
        unsafe {
            vf_ncnn_polish_preview(
                ptr::null(),
                raw_sample.as_ptr().cast::<c_char>(),
                raw_sample.len(),
                VF_CONTEXT_PROSE_DOCUMENT,
                ptr::null(),
                0,
                VF_QWEN_MODE_OFF_DETERMINISTIC,
                tiny_out.as_mut_ptr(),
                tiny_out.len(),
                &mut needed,
                &mut tier_tag,
                &mut latency_ms,
            )
        },
        VF_ERR_BUFFER_TOO_SMALL
    );
    assert!(needed > 4);

    let mut preview_buf = vec![0 as c_char; needed + 2];
    let mut written = 0usize;
    assert_eq!(
        unsafe {
            vf_ncnn_polish_preview(
                ptr::null(),
                raw_sample.as_ptr().cast::<c_char>(),
                raw_sample.len(),
                VF_CONTEXT_PROSE_DOCUMENT,
                ptr::null(),
                0,
                VF_QWEN_MODE_OFF_DETERMINISTIC,
                preview_buf.as_mut_ptr(),
                preview_buf.len(),
                &mut written,
                &mut tier_tag,
                &mut latency_ms,
            )
        },
        VF_OK
    );
    assert_eq!(written, needed);
    assert_eq!(tier_tag, VF_POLISH_TIER_2_EDIT_TAGGER);
    let preview_str = unsafe { CStr::from_ptr(preview_buf.as_ptr()) }
        .to_str()
        .unwrap();
    assert_eq!(preview_str, "Send it at 4:00 PM.");

    let mut bypass_buf = [0 as c_char; 128];
    assert_eq!(
        unsafe {
            vf_ncnn_polish_preview(
                ptr::null(),
                raw_sample.as_ptr().cast::<c_char>(),
                raw_sample.len(),
                VF_CONTEXT_PROSE_DOCUMENT,
                ptr::null(),
                0,
                VF_QWEN_MODE_BYPASS_RAW,
                bypass_buf.as_mut_ptr(),
                bypass_buf.len(),
                &mut written,
                &mut tier_tag,
                &mut latency_ms,
            )
        },
        VF_OK
    );
    assert_eq!(tier_tag, VF_POLISH_TIER_BYPASS);
    assert_eq!(
        unsafe { CStr::from_ptr(bypass_buf.as_ptr()) }
            .to_str()
            .unwrap(),
        raw_sample
    );

    #[cfg(not(target_os = "ios"))]
    {
        use voxflow_asr::PcmWav;
        use voxflow_ffi::{
            vf_multilingual_asr_create, vf_multilingual_asr_destroy, vf_multilingual_asr_finalize,
            vf_multilingual_asr_get_model_choice, vf_multilingual_asr_push_pcm,
            vf_multilingual_asr_reset, vf_multilingual_asr_set_model_choice,
            VfMultilingualAsrHandle, VF_ASR_MODEL_AUTO, VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8,
            VF_ASR_MODEL_NCNN_ZIPFORMER_BILINGUAL,
        };
        use voxflow_hw::{auto_profile, ModelBundlePaths};

        if let Ok((_, profile)) = auto_profile() {
            let workspace_models =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models");
            let discovered = if workspace_models.join("sense-voice-int8").is_dir() {
                Ok(ModelBundlePaths::resolve(&workspace_models, &profile))
            } else {
                ModelBundlePaths::auto_discover(&profile)
            };
            if let Ok(bundles) = discovered {
                let root_c = CString::new(bundles.models_root.to_str().unwrap()).unwrap();
                if bundles.has_qwen3_slm() {
                    let short_clean = "um ship local voice input";
                    let mut slm_buf = [0 as c_char; 256];
                    assert_eq!(
                        unsafe {
                            vf_ncnn_polish_preview(
                                root_c.as_ptr(),
                                short_clean.as_ptr().cast::<c_char>(),
                                short_clean.len(),
                                VF_CONTEXT_PROSE_DOCUMENT,
                                ptr::null(),
                                0,
                                VF_QWEN_MODE_AUTO,
                                slm_buf.as_mut_ptr(),
                                slm_buf.len(),
                                &mut written,
                                &mut tier_tag,
                                &mut latency_ms,
                            )
                        },
                        VF_OK
                    );
                    assert_eq!(tier_tag, VF_POLISH_TIER_1_DETERMINISTIC);

                    assert_eq!(
                        unsafe {
                            vf_ncnn_polish_preview(
                                root_c.as_ptr(),
                                short_clean.as_ptr().cast::<c_char>(),
                                short_clean.len(),
                                VF_CONTEXT_PROSE_DOCUMENT,
                                ptr::null(),
                                0,
                                VF_QWEN_MODE_FORCE_ON,
                                slm_buf.as_mut_ptr(),
                                slm_buf.len(),
                                &mut written,
                                &mut tier_tag,
                                &mut latency_ms,
                            )
                        },
                        VF_OK
                    );
                    assert_eq!(tier_tag, VF_POLISH_TIER_3_SLM);
                    assert!(written > 0);
                }

                let mut asr: *mut VfMultilingualAsrHandle = ptr::null_mut();
                assert_eq!(
                    unsafe { vf_multilingual_asr_create(root_c.as_ptr(), &mut asr) },
                    VF_OK
                );
                assert_eq!(
                    unsafe { vf_multilingual_asr_get_model_choice(asr) },
                    VF_ASR_MODEL_AUTO
                );
                assert_eq!(
                    unsafe { vf_multilingual_asr_set_model_choice(asr, 99) },
                    VF_ERR_INVALID_VALUE
                );
                if bundles.has_streaming_zipformer() {
                    assert_eq!(
                        unsafe {
                            vf_multilingual_asr_set_model_choice(
                                asr,
                                VF_ASR_MODEL_NCNN_ZIPFORMER_BILINGUAL,
                            )
                        },
                        VF_OK
                    );
                    assert_eq!(
                        unsafe { vf_multilingual_asr_get_model_choice(asr) },
                        VF_ASR_MODEL_NCNN_ZIPFORMER_BILINGUAL
                    );
                } else {
                    assert_eq!(
                        unsafe {
                            vf_multilingual_asr_set_model_choice(
                                asr,
                                VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8,
                            )
                        },
                        VF_OK
                    );
                    assert_eq!(
                        unsafe { vf_multilingual_asr_get_model_choice(asr) },
                        VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8
                    );
                }

                let en_wav = PcmWav::read_from_path(
                    &bundles.models_root.join("sense-voice-int8/test_wavs/en.wav"),
                )
                .unwrap();
                let mut p_buf = [0 as c_char; 512];
                for chunk in en_wav.samples.chunks(1_600) {
                    let mut pw = 0usize;
                    assert_eq!(
                        unsafe {
                            vf_multilingual_asr_push_pcm(
                                asr,
                                chunk.as_ptr(),
                                chunk.len(),
                                en_wav.sample_rate.as_u32(),
                                p_buf.as_mut_ptr(),
                                p_buf.len(),
                                &mut pw,
                            )
                        },
                        VF_OK
                    );
                }
                let mut zf_out = [0 as c_char; 1024];
                let mut zf_len = 0usize;
                assert_eq!(
                    unsafe {
                        vf_multilingual_asr_finalize(
                            asr,
                            zf_out.as_mut_ptr(),
                            zf_out.len(),
                            &mut zf_len,
                        )
                    },
                    VF_OK
                );
                let zf_str = unsafe { CStr::from_ptr(zf_out.as_ptr()) }
                    .to_str()
                    .unwrap()
                    .to_lowercase();
                assert!(zf_str.contains("chief"));

                assert_eq!(
                    unsafe {
                        vf_multilingual_asr_set_model_choice(
                            asr,
                            VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8,
                        )
                    },
                    VF_OK
                );
                assert_eq!(
                    unsafe { vf_multilingual_asr_get_model_choice(asr) },
                    VF_ASR_MODEL_NCNN_SENSE_VOICE_INT8
                );
                assert_eq!(unsafe { vf_multilingual_asr_reset(asr) }, VF_OK);
                unsafe {
                    vf_multilingual_asr_destroy(asr);
                }
            }
        }
    }

    let bean_dir = std::env::temp_dir().join(format!("vf_debug_bean_ffi_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bean_dir);
    std::fs::create_dir_all(&bean_dir).unwrap();
    let bean_dir_c = CString::new(bean_dir.to_str().unwrap()).unwrap();
    let mut bean: *mut VfBeanHandle = ptr::null_mut();
    assert_eq!(unsafe { vf_bean_create(bean_dir_c.as_ptr(), &mut bean) }, VF_OK);

    let mut stats = VfBeanDebugStats::default();
    assert_eq!(unsafe { vf_bean_get_debug_stats(bean, &mut stats) }, VF_OK);
    assert!(!stats.has_active_file);
    assert!(!stats.has_last_sequence);
    assert_eq!(stats.opus_packets_decoded, 0);
    assert_eq!(unsafe { vf_bean_raw_utterance_len(bean) }, 0);

    let decode_hex = |hex: &str| -> Vec<u8> {
        hex.as_bytes()
            .chunks_exact(2)
            .map(|p| u8::from_str_radix(core::str::from_utf8(p).unwrap(), 16).unwrap())
            .collect()
    };
    let rx_frame = |status: u8, cmd_type: u8, cmd_id: u8, payload: &[u8]| -> Vec<u8> {
        let total = 10 + payload.len();
        let mut raw = Vec::with_capacity(total);
        raw.extend_from_slice(&voxflow_bean::RX_MAGIC);
        raw.push(status);
        raw.push(cmd_type);
        raw.push(cmd_id);
        raw.extend_from_slice(&(total as u16).to_le_bytes());
        raw.extend_from_slice(payload);
        raw.push(voxflow_bean::additive_checksum(&raw));
        raw
    };

    let periph_c = CString::new("DBG-BEAN-1").unwrap();
    let mut cmd = VfBeanTransportCmd::default();
    let mut payload = [0_u8; 512];
    unsafe {
        assert_eq!(vf_bean_on_connected(bean, periph_c.as_ptr(), 247, 1_000), VF_OK);
        assert_eq!(
            vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len()),
            VF_OK
        );
        let info = decode_hex(concat!(
            "09FF00000101014B00",
            "01090130342E383833323030303037663164336539663466",
            "00F1A3030070A30300312E322E3207212121212121320001",
            "00000030332E303601000000000000000021"
        ));
        assert_eq!(vf_bean_on_gatt_notify(bean, info.as_ptr(), info.len(), 1_020), VF_OK);
        assert_eq!(
            vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len()),
            VF_OK
        );
    }

    let mut dev_scalar = [0_u8; 32];
    dev_scalar[31] = 0x0B;
    let dev_kp = voxflow_bean::P256KeyPair::from_secret_bytes(&dev_scalar).unwrap();
    let dev_pub = dev_kp.public_key_bytes();
    let shared = dev_kp.diffie_hellman_raw(&payload[9..74]).unwrap();
    let session_key = voxflow_bean::derive_hkdf_key(&shared);

    unsafe {
        let hs = rx_frame(0x01, 0x2E, 0x01, &[dev_pub.as_slice(), &*shared].concat());
        assert_eq!(vf_bean_on_gatt_notify(bean, hs.as_ptr(), hs.len(), 1_040), VF_OK);
        let _ = vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len());
        let e1 = rx_frame(0x01, 0x1B, 0x0E, &[]);
        assert_eq!(vf_bean_on_gatt_notify(bean, e1.as_ptr(), e1.len(), 1_060), VF_OK);
        let _ = vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len());
        let e2 = rx_frame(0x01, 0x1A, 0x0E, &[]);
        assert_eq!(vf_bean_on_gatt_notify(bean, e2.as_ptr(), e2.len(), 1_080), VF_OK);

        let mut outcome = VfBeanDriveOutcome::default();
        assert_eq!(vf_session_trigger_down(session, 2_000, ptr::null()), VF_OK);
        assert_eq!(
            vf_bean_drive_session(bean, session, true, 2_000, &mut outcome),
            VF_OK
        );
        let _ = vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len());

        let fid: u32 = 1_736_222_333;
        let rec = rx_frame(0x01, 0x1A, 0x06, &fid.to_le_bytes());
        assert_eq!(vf_bean_on_gatt_notify(bean, rec.as_ptr(), rec.len(), 2_020), VF_OK);
        let _ = vf_bean_poll_transport_cmd(bean, &mut cmd, payload.as_mut_ptr(), payload.len());

        let file_key = [0xAA_u8; 32];
        let file_nonce = [0xBB_u8; 16];
        let session_nonce = [0xCC_u8; 16];
        let mut mat = Vec::from(&b"soundcored3200"[..]);
        mat.extend_from_slice(&file_key);
        let wrapped = voxflow_bean::aes_256_ctr_apply(&session_key, &session_nonce, &mat);
        let mut head = Vec::with_capacity(87);
        head.extend_from_slice(&fid.to_le_bytes());
        head.extend_from_slice(&u32::MAX.to_le_bytes());
        head.extend_from_slice(&file_nonce);
        head.extend_from_slice(&wrapped);
        head.extend_from_slice(&session_nonce);
        head.push(0);
        let head_rx = rx_frame(0x01, 0x1A, 0x07, &head);
        assert_eq!(
            vf_bean_on_gatt_notify(bean, head_rx.as_ptr(), head_rx.len(), 2_040),
            VF_OK
        );

        let opus_plain = decode_hex(concat!(
            "bc8969551dfbfc0e91c70d123c75e36ca7ca01d7a25152ea21b963e663f3fa4e",
            "abcb21a6b16c4592bad85620995e55437f8f6b2bc6c1cdd60b77e85c5eae846d",
            "e3585a664fa86144290ed9ee9978ff6c4c637b108ee6b5e017f94a01715731d1",
            "f291ee86d07cec90bf115d8b009cc79214592bc61f864df06fe99d66e23427d4",
            "cd6ff47197e78b0586a3c876fd475eac5cf33959121bedba0696b055f77f81cf"
        ));
        for seq in 0..2_u32 {
            let iv = voxflow_bean::audio_slice_iv(&file_nonce, seq).unwrap();
            let ct = voxflow_bean::aes_256_ctr_apply(&file_key, &iv, &opus_plain);
            let mut unit = Vec::with_capacity(166);
            unit.extend_from_slice(&seq.to_le_bytes());
            unit.push(0x02);
            unit.extend_from_slice(&ct);
            unit.push(0);
            let srx = rx_frame(0x01, 0x1A, 0x08, &unit);
            assert_eq!(
                vf_bean_on_gatt_notify(bean, srx.as_ptr(), srx.len(), 2_060 + u64::from(seq) * 20),
                VF_OK
            );
        }

        assert_eq!(
            vf_bean_drive_session(bean, session, true, 2_100, &mut outcome),
            VF_OK
        );
        assert_eq!(vf_bean_raw_utterance_len(bean), 640);
        assert_eq!(vf_bean_get_debug_stats(bean, &mut stats), VF_OK);
        assert!(stats.has_active_file);
        assert_eq!(stats.active_file_id, fid);
        assert!(stats.has_last_sequence);
        assert_eq!(stats.last_sequence, 1);
        assert_eq!(stats.opus_packets_decoded, 2);
        assert_eq!(stats.buffered_raw_samples, 640);

        let mut raw_out = [0.0_f32; 320];
        let mut raw_written = 0usize;
        assert_eq!(
            vf_bean_take_raw_utterance_pcm(
                bean,
                raw_out.as_mut_ptr(),
                raw_out.len(),
                &mut raw_written
            ),
            VF_OK
        );
        assert_eq!(raw_written, 320);
        assert!(raw_out.iter().any(|s| s.abs() > 1.0e-5));
        assert_eq!(vf_bean_raw_utterance_len(bean), 320);

        assert_eq!(vf_bean_clear_raw_utterance(bean), VF_OK);
        assert_eq!(vf_bean_raw_utterance_len(bean), 0);
        assert_eq!(vf_bean_set_raw_capture_enabled(bean, false), VF_OK);

        vf_bean_destroy(bean);
        vf_session_destroy(session);
    }
    let _ = std::fs::remove_dir_all(&bean_dir);
}
