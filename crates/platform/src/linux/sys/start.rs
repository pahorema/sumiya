//! What has to be said before there is a second thread.

/// ONNX Runtime looks for graphics cards on the PCI bus only. Those inside a chip, from
/// Apple, Qualcomm or Arm, are not on one; with this it leaves the search to WebGPU where it
/// found none. That could end up on the processor, so `sumiya-inference` looks first
/// whether there is a real card.
const CARDS_ANYWHERE: &str = "ORT_WEBGPU_EP_ALLOW_SOFTWARE_ADAPTER";

/// Does nothing once there is another thread: it could be reading the environment.
pub fn prepare() {
    let threads = std::fs::read_dir("/proc/self/task").map_or(0, Iterator::count);
    if threads == 1 {
        // SAFETY: this is the only thread.
        unsafe { std::env::set_var(CARDS_ANYWHERE, "1") };
    }
}
