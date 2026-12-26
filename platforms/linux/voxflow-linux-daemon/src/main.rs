fn main() {
    let initial_state = voxflow_core::VoxSessionState::Idle;
    let sample_rate = voxflow_types::SampleRateHz::PCM_16KHZ;
    let abi = voxflow_ffi::vf_ffi_abi_version();
    println!("voxflow-linux-daemon scaffold ready (state={initial_state:?}, rate={sample_rate}, abi=v{abi})");
}
