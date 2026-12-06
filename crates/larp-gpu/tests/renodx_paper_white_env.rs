//! Verifies in an isolated process that `LARP_HDR_PAPER_WHITE` survives
//! RenoDX default initialization and off-mode resets instead of falling back
//! to the built-in 150-nit default.

#[test]
fn off_mode_and_reset_preserve_explicit_hdr_paper_white_env() {
    // SAFETY: isolated integration-test process with a single test; no other
    // thread reads the environment concurrently before `hdr`/`renodx` init.
    unsafe { std::env::set_var("LARP_HDR_PAPER_WHITE", "120") };

    assert!((larp_gpu::hdr::paper_white() - 120.0).abs() < 1e-4);

    larp_gpu::renodx::ask_mode(None);
    larp_gpu::renodx::ask_paper_white(None);
    assert!((larp_gpu::hdr::paper_white() - 120.0).abs() < 1e-4);

    larp_gpu::renodx::ask_mode(Some(1));
    assert!((larp_gpu::hdr::paper_white() - 203.0).abs() < 1e-4);

    larp_gpu::renodx::ask_mode(Some(0));
    assert!((larp_gpu::hdr::paper_white() - 120.0).abs() < 1e-4);

    larp_gpu::renodx::ask_paper_white(Some(250.0));
    assert!((larp_gpu::hdr::paper_white() - 250.0).abs() < 1e-4);

    larp_gpu::renodx::ask_paper_white(None);
    assert!((larp_gpu::hdr::paper_white() - 120.0).abs() < 1e-4);
}
