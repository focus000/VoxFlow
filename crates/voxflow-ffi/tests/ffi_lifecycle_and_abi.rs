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
    let Ok(bundles) = ModelBundlePaths::auto_discover(&profile) else {
        return;
    };

    let mut asr: *mut VfMultilingualAsrHandle = ptr::null_mut();
    assert_eq!(
        unsafe { vf_multilingual_asr_create(ptr::null(), &mut asr) },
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
    let mut saw_zh_partial = false;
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
        if written > 0 {
            saw_zh_partial = true;
        }
    }
    assert!(saw_zh_partial, "expected live Chinese partial from Zipformer");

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
